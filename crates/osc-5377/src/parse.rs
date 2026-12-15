//! Parsing one complete frame, or the body of one (spec §2 to §5).
//!
//! Validation is atomic: the whole body is checked before a message is
//! returned, and a rejected frame yields only an [`Error`].

use crate::error::Error;
use crate::grammar::{self, MAX_FRAME_LEN, PREFIX};
use crate::message::{
    AttachEvent, Direction, Features, Loss, Message, Nonce, PresenceReason, RepaintReason,
    Terminator,
};

/// Parses a whole frame, `ESC ] 5377 ; <body>` then `ESC \` or `BEL`,
/// received from `direction`'s sender.
///
/// The frame must be exactly one frame: anything before the prefix or after
/// the terminator, or bytes that are not an OSC 5377 frame at all, is
/// [`Error::Malformed`]. To find frames in a stream of terminal bytes, use
/// [`Scanner`](crate::Scanner).
///
/// ```
/// use osc_5377::{parse_frame, Direction, Features, Message};
///
/// let msg = parse_frame(b"\x1b]5377;subscribe:v=1:features=presence\x1b\\", Direction::ToHost)?;
/// assert_eq!(msg, Message::Subscribe { features: Features::PRESENCE, nonce: None });
///
/// // A host never answers a host-to-program verb printed on the output.
/// let echoed = parse_frame(b"\x1b]5377;capabilities:v=1:features=presence\x1b\\", Direction::ToHost);
/// assert_eq!(echoed, Err(osc_5377::Error::WrongDirection));
/// # Ok::<(), osc_5377::Error>(())
/// ```
pub fn parse_frame(frame: &[u8], direction: Direction) -> Result<Message, Error> {
    if frame.len() > MAX_FRAME_LEN {
        return Err(Error::Overlong);
    }
    let rest = frame.strip_prefix(PREFIX).ok_or(Error::Malformed)?;
    let (body, terminator) = if let Some(body) = rest.strip_suffix(Terminator::St.as_bytes()) {
        (body, Terminator::St)
    } else if let Some(body) = rest.strip_suffix(Terminator::Bel.as_bytes()) {
        (body, Terminator::Bel)
    } else {
        return Err(Error::Malformed);
    };
    parse_body(body, terminator, direction)
}

/// Parses a frame's body: the bytes between `ESC ] 5377 ;` and the
/// terminator, which was `terminator`, received from `direction`'s sender.
///
/// The 1,024-byte cap holds here too: a body longer than the cap leaves room
/// for, with the prefix and this terminator, is [`Error::Overlong`].
pub fn parse_body(
    body: &[u8],
    terminator: Terminator,
    direction: Direction,
) -> Result<Message, Error> {
    if body.len() > MAX_FRAME_LEN - PREFIX.len() - terminator.as_bytes().len() {
        return Err(Error::Overlong);
    }
    let (verb, fields) = check_syntax(body)?;
    let verb = Verb::from_wire(verb).ok_or(Error::UnknownVerb)?;
    if verb.direction() != direction {
        return Err(Error::WrongDirection);
    }
    if direction == Direction::ToProgram && terminator == Terminator::Bel {
        return Err(Error::WrongTerminator);
    }
    check_unique_keys(fields)?;
    check_version(fields)?;
    build(verb, fields)
}

/// The fields after the verb: `:key=value` repeated. Only built over bytes
/// [`check_syntax`] accepted.
#[derive(Clone, Copy)]
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn iter(self) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
        // The leading ':' makes the first split empty; skip it.
        self.0.split(|&b| b == b':').skip(1).map(|field| {
            let eq = field.iter().position(|&b| b == b'=').unwrap_or(field.len());
            (&field[..eq], field.get(eq + 1..).unwrap_or_default())
        })
    }
}

/// The grammar: `verb *( ":" key "=" value )`, with each part's character
/// class and length.
fn check_syntax(body: &[u8]) -> Result<(&[u8], Fields<'_>), Error> {
    let verb_end = body.iter().position(|&b| b == b':').unwrap_or(body.len());
    let (verb, rest) = body.split_at(verb_end);
    if !is_name(verb, grammar::MAX_VERB_LEN) {
        return Err(Error::Malformed);
    }
    if !rest.is_empty() {
        for field in rest[1..].split(|&b| b == b':') {
            let eq = field
                .iter()
                .position(|&b| b == b'=')
                .ok_or(Error::Malformed)?;
            let (key, value) = (&field[..eq], &field[eq + 1..]);
            if !is_name(key, grammar::MAX_KEY_LEN)
                || value.is_empty()
                || value.len() > grammar::MAX_VALUE_LEN
                || !value.iter().all(|&b| grammar::is_value_byte(b))
            {
                return Err(Error::Malformed);
            }
        }
    }
    Ok((verb, Fields(rest)))
}

fn is_name(name: &[u8], max: usize) -> bool {
    !name.is_empty() && name.len() <= max && name.iter().all(|&b| grammar::is_name_byte(b))
}

/// Duplicate keys reject the frame, known or not. A frame holds at most a few
/// hundred fields (1,024 bytes, 4 bytes each at least), so the quadratic
/// check is bounded.
fn check_unique_keys(fields: Fields<'_>) -> Result<(), Error> {
    for (i, (key, _)) in fields.iter().enumerate() {
        if fields.iter().skip(i + 1).any(|(other, _)| other == key) {
            return Err(Error::DuplicateKey);
        }
    }
    Ok(())
}

/// `v`, on any verb, defaults to 1 and must be 1. A canonical decimal other
/// than 1 (however large) is a version we don't support; anything else is
/// not a version at all.
fn check_version(fields: Fields<'_>) -> Result<(), Error> {
    for (key, value) in fields.iter() {
        if key == b"v" {
            if !grammar::is_canonical_decimal(value) {
                return Err(Error::InvalidValue("v"));
            }
            if value != b"1" {
                return Err(Error::UnsupportedVersion);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    Query,
    Subscribe,
    Unsubscribe,
    Capabilities,
    Subscribed,
    Attached,
    Presence,
    Repaint,
}

impl Verb {
    fn from_wire(verb: &[u8]) -> Option<Verb> {
        Some(match verb {
            b"query" => Verb::Query,
            b"subscribe" => Verb::Subscribe,
            b"unsubscribe" => Verb::Unsubscribe,
            b"capabilities" => Verb::Capabilities,
            b"subscribed" => Verb::Subscribed,
            b"attached" => Verb::Attached,
            b"presence" => Verb::Presence,
            b"repaint" => Verb::Repaint,
            _ => return None,
        })
    }

    fn direction(self) -> Direction {
        match self {
            Verb::Query | Verb::Subscribe | Verb::Unsubscribe => Direction::ToHost,
            _ => Direction::ToProgram,
        }
    }

    fn has_nonce(self) -> bool {
        matches!(
            self,
            Verb::Query
                | Verb::Subscribe
                | Verb::Unsubscribe
                | Verb::Capabilities
                | Verb::Subscribed
        )
    }

    fn has_features(self) -> bool {
        matches!(
            self,
            Verb::Subscribe | Verb::Capabilities | Verb::Subscribed
        )
    }
}

/// The known fields of one frame, as found.
#[derive(Default)]
struct Found {
    nonce: Option<Nonce>,
    features: Option<Features>,
    event: Option<AttachEvent>,
    gen: Option<u64>,
    loss: Option<Loss>,
    cols: Option<u16>,
    rows: Option<u16>,
    viewers: Option<u32>,
    active: Option<bool>,
    pseq: Option<u64>,
    rseq: Option<u64>,
    presence_reason: Option<PresenceReason>,
    repaint_reason: Option<RepaintReason>,
}

fn build(verb: Verb, fields: Fields<'_>) -> Result<Message, Error> {
    let mut f = Found::default();
    for (key, value) in fields.iter() {
        match key {
            b"nonce" if verb.has_nonce() => f.nonce = Some(Nonce::from_bytes(value)?),
            b"features" if verb.has_features() => f.features = Some(parse_features(value)?),
            b"event" if verb == Verb::Attached => f.event = Some(AttachEvent::from_wire(value)?),
            b"gen" if verb == Verb::Attached => f.gen = Some(counter(value, "gen")?),
            b"loss" if verb == Verb::Attached => f.loss = Some(Loss::from_wire(value)?),
            b"cols" if verb == Verb::Attached => f.cols = Some(number(value, "cols")?),
            b"rows" if verb == Verb::Attached => f.rows = Some(number(value, "rows")?),
            b"viewers" if verb == Verb::Presence => f.viewers = Some(number(value, "viewers")?),
            b"active" if verb == Verb::Presence => {
                f.active = Some(match value {
                    b"0" => false,
                    b"1" => true,
                    _ => return Err(Error::InvalidValue("active")),
                })
            }
            b"pseq" if verb == Verb::Presence => f.pseq = Some(counter(value, "pseq")?),
            b"rseq" if verb == Verb::Repaint => f.rseq = Some(counter(value, "rseq")?),
            // `reason` is informational: one this version does not know is
            // ignored (treated as absent), so a newer host's reasons never
            // drop a notice. `event` and `loss` stay strict.
            b"reason" if verb == Verb::Presence => {
                f.presence_reason = PresenceReason::from_wire(value).ok()
            }
            b"reason" if verb == Verb::Repaint => {
                f.repaint_reason = RepaintReason::from_wire(value).ok()
            }
            // `v` was checked already; any other key is unknown to this
            // verb and ignored (forward compatibility).
            _ => {}
        }
    }
    Ok(match verb {
        Verb::Query => Message::Query { nonce: f.nonce },
        Verb::Subscribe => Message::Subscribe {
            features: required(f.features, "features")?,
            nonce: f.nonce,
        },
        Verb::Unsubscribe => Message::Unsubscribe { nonce: f.nonce },
        Verb::Capabilities => Message::Capabilities {
            features: required(f.features, "features")?,
            nonce: f.nonce,
        },
        Verb::Subscribed => Message::Subscribed {
            features: required(f.features, "features")?,
            nonce: f.nonce,
        },
        Verb::Attached => Message::Attached {
            event: required(f.event, "event")?,
            gen: required(f.gen, "gen")?,
            loss: required(f.loss, "loss")?,
            cols: required(f.cols, "cols")?,
            rows: required(f.rows, "rows")?,
        },
        Verb::Presence => {
            let viewers = required(f.viewers, "viewers")?;
            let active = required(f.active, "active")?;
            if viewers == 0 && active {
                // A focused viewer is a viewer.
                return Err(Error::InvalidValue("active"));
            }
            Message::Presence {
                viewers,
                active,
                pseq: required(f.pseq, "pseq")?,
                reason: f.presence_reason,
            }
        }
        Verb::Repaint => Message::Repaint {
            rseq: required(f.rseq, "rseq")?,
            reason: f.repaint_reason,
        },
    })
}

fn required<T>(value: Option<T>, key: &'static str) -> Result<T, Error> {
    value.ok_or(Error::MissingField(key))
}

/// A canonical decimal that fits `T`.
fn number<T: TryFrom<u64>>(value: &[u8], key: &'static str) -> Result<T, Error> {
    grammar::parse_decimal(value)
        .and_then(|n| T::try_from(n).ok())
        .ok_or(Error::InvalidValue(key))
}

/// `gen`, `pseq` and `rseq` start at 1.
fn counter(value: &[u8], key: &'static str) -> Result<u64, Error> {
    match number::<u64>(value, key)? {
        0 => Err(Error::InvalidValue(key)),
        n => Ok(n),
    }
}

/// `none` alone, or tokens separated by commas. Unknown tokens are ignored;
/// an empty token, or `none` beside other tokens, rejects the frame.
fn parse_features(value: &[u8]) -> Result<Features, Error> {
    if value == b"none" {
        return Ok(Features::NONE);
    }
    let mut set = Features::NONE;
    for token in value.split(|&b| b == b',') {
        if token.is_empty() || token == b"none" {
            return Err(Error::InvalidValue("features"));
        }
        if let Some(f) = core::str::from_utf8(token)
            .ok()
            .and_then(Features::from_token)
        {
            set = set | f;
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::{format, vec::Vec};

    fn to_host(body: &str) -> Result<Message, Error> {
        parse_body(body.as_bytes(), Terminator::St, Direction::ToHost)
    }

    fn to_program(body: &str) -> Result<Message, Error> {
        parse_body(body.as_bytes(), Terminator::St, Direction::ToProgram)
    }

    #[test]
    fn query_defaults_and_nonce() {
        assert_eq!(to_host("query"), Ok(Message::Query { nonce: None }));
        assert_eq!(
            to_host("query:v=1:nonce=a.b_c-9"),
            Ok(Message::Query {
                nonce: Some(Nonce::new("a.b_c-9").unwrap())
            })
        );
    }

    #[test]
    fn each_fault_has_its_code() {
        assert_eq!(to_host("query:"), Err(Error::Malformed));
        assert_eq!(to_host("Query"), Err(Error::Malformed));
        assert_eq!(to_host("ping"), Err(Error::UnknownVerb));
        assert_eq!(
            to_host("presence:viewers=1:active=1:pseq=1"),
            Err(Error::WrongDirection)
        );
        assert_eq!(to_host("query:v=1:v=1"), Err(Error::DuplicateKey));
        assert_eq!(to_host("query:v=2"), Err(Error::UnsupportedVersion));
        assert_eq!(to_host("query:v=01"), Err(Error::InvalidValue("v")));
        assert_eq!(to_host("subscribe"), Err(Error::MissingField("features")));
        assert_eq!(
            parse_body(b"repaint:rseq=1", Terminator::Bel, Direction::ToProgram),
            Err(Error::WrongTerminator)
        );
        assert_eq!(
            to_program("repaint:rseq=0"),
            Err(Error::InvalidValue("rseq"))
        );
    }

    /// A query body of exactly `len` bytes: distinct unknown fields.
    fn query_body(len: usize) -> Vec<u8> {
        let mut body = b"query".to_vec();
        let mut i = 0;
        while body.len() < len {
            let head = format!(":k{i}=");
            let room = len - body.len() - head.len();
            let take = if room > 64 { 64.min(room - 8) } else { room };
            body.extend_from_slice(head.as_bytes());
            body.extend(core::iter::repeat(b'a').take(take));
            i += 1;
        }
        assert_eq!(body.len(), len);
        body
    }

    #[test]
    fn parse_body_holds_the_cap_for_each_terminator() {
        for terminator in [Terminator::St, Terminator::Bel] {
            // The longest body for this terminator makes a 1,024-byte frame.
            let longest = MAX_FRAME_LEN - PREFIX.len() - terminator.as_bytes().len();
            let ok = query_body(longest);
            assert_eq!(
                parse_body(&ok, terminator, Direction::ToHost),
                Ok(Message::Query { nonce: None }),
                "{terminator:?}"
            );
            let over = query_body(longest + 1);
            assert_eq!(
                parse_body(&over, terminator, Direction::ToHost),
                Err(Error::Overlong),
                "{terminator:?}"
            );
            // The same through the frame parser.
            for (body, want) in [
                (&ok, Ok(Message::Query { nonce: None })),
                (&over, Err(Error::Overlong)),
            ] {
                let mut frame = PREFIX.to_vec();
                frame.extend_from_slice(body);
                frame.extend_from_slice(terminator.as_bytes());
                assert_eq!(
                    parse_frame(&frame, Direction::ToHost),
                    want,
                    "{terminator:?}"
                );
            }
        }
        // Far over, still bounded.
        let huge = query_body(1108 - PREFIX.len() - 2);
        assert_eq!(
            parse_body(&huge, Terminator::St, Direction::ToHost),
            Err(Error::Overlong)
        );
    }

    #[test]
    fn unknown_keys_and_tokens_are_ignored() {
        assert_eq!(
            to_host("subscribe:features=presence,Fancy,x.y/z:colour=blue"),
            Ok(Message::Subscribe {
                features: Features::PRESENCE,
                nonce: None
            })
        );
    }
}
