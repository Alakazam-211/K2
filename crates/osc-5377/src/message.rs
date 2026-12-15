//! The typed messages of OSC 5377 and their parts.

use crate::error::Error;
use crate::grammar;

/// Which way a frame travels. Every verb has exactly one direction, and a
/// receiver rejects a verb that arrives from the wrong side
/// ([`Error::WrongDirection`]): a host never answers a host-to-program verb
/// printed on the terminal's output, and a program never acts on a
/// program-to-host verb read from its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Program to host: the program writes it to the terminal's output and
    /// the host reads it there (`query`, `subscribe`, `unsubscribe`).
    ToHost,
    /// Host to program: the host writes it to the program's input
    /// (`capabilities`, `subscribed`, `attached`, `presence`, `repaint`).
    ToProgram,
}

/// How a frame ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Terminator {
    /// The 7-bit string terminator, `ESC \` (`0x1b 0x5c`). Required on frames
    /// from the host; accepted on frames from the program.
    St,
    /// `BEL` (`0x07`). Accepted only on frames from the program.
    Bel,
}

impl Terminator {
    /// The terminator's bytes.
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Terminator::St => b"\x1b\\",
            Terminator::Bel => b"\x07",
        }
    }
}

/// A set of OSC 5377 features, as carried by the `features` field.
///
/// The wire form is a comma-separated list in the order `attached`,
/// `presence`, `repaint`, or `none` for the empty set. Unknown tokens in a
/// received list are ignored, so they never appear in a parsed set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Features(u8);

impl Features {
    /// The empty set (`features=none`).
    pub const NONE: Features = Features(0);
    /// `attached`: survival and re-attach notices.
    pub const ATTACHED: Features = Features(1);
    /// `presence`: viewer count and focus.
    pub const PRESENCE: Features = Features(2);
    /// `repaint`: explicit redraw requests.
    pub const REPAINT: Features = Features(4);
    /// Every feature this version of the protocol defines.
    pub const ALL: Features = Features(7);

    /// The known features, in wire order, with their tokens.
    pub(crate) const TOKENS: [(Features, &'static str); 3] = [
        (Features::ATTACHED, "attached"),
        (Features::PRESENCE, "presence"),
        (Features::REPAINT, "repaint"),
    ];

    /// True when every feature in `other` is in `self`.
    pub const fn contains(self, other: Features) -> bool {
        self.0 & other.0 == other.0
    }

    /// The position of a single feature (0 `attached`, 1 `presence`,
    /// 2 `repaint`); `None` for any other set.
    pub(crate) const fn slot(self) -> Option<usize> {
        match self.0 {
            1 => Some(0),
            2 => Some(1),
            4 => Some(2),
            _ => None,
        }
    }

    /// True for the empty set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The features in both sets: what a host grants for a `subscribe`.
    pub const fn intersection(self, other: Features) -> Features {
        Features(self.0 & other.0)
    }

    /// The features in either set.
    pub const fn union(self, other: Features) -> Features {
        Features(self.0 | other.0)
    }

    /// The feature named by a wire token, if this version knows it.
    pub fn from_token(token: &str) -> Option<Features> {
        Self::TOKENS
            .iter()
            .find(|(_, t)| *t == token)
            .map(|(f, _)| *f)
    }

    /// The wire tokens of the features in the set, in wire order.
    pub fn tokens(self) -> impl Iterator<Item = &'static str> {
        Self::TOKENS
            .into_iter()
            .filter(move |(f, _)| self.contains(*f))
            .map(|(_, t)| t)
    }
}

impl core::ops::BitOr for Features {
    type Output = Features;
    fn bitor(self, rhs: Features) -> Features {
        self.union(rhs)
    }
}

impl core::ops::BitAnd for Features {
    type Output = Features;
    fn bitand(self, rhs: Features) -> Features {
        self.intersection(rhs)
    }
}

/// A correlation id a program may attach to `query`, `subscribe` and
/// `unsubscribe`; the host echoes it in its reply. 1 to 32 characters from
/// `A-Z a-z 0-9 . _ -`.
///
/// A nonce only matches a reply to a request. It authenticates nothing: any
/// program that can write to the terminal can print a frame with any nonce.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Nonce {
    bytes: [u8; grammar::MAX_NONCE_LEN],
    len: u8,
}

impl Nonce {
    /// A nonce from its text, or [`Error::InvalidValue`] when the text is
    /// empty, longer than 32 bytes or holds a character outside
    /// `A-Z a-z 0-9 . _ -`.
    pub fn new(text: &str) -> Result<Nonce, Error> {
        Self::from_bytes(text.as_bytes())
    }

    pub(crate) fn from_bytes(text: &[u8]) -> Result<Nonce, Error> {
        if text.is_empty()
            || text.len() > grammar::MAX_NONCE_LEN
            || !text.iter().all(|&b| grammar::is_nonce_byte(b))
        {
            return Err(Error::InvalidValue("nonce"));
        }
        let mut bytes = [0u8; grammar::MAX_NONCE_LEN];
        bytes[..text.len()].copy_from_slice(text);
        Ok(Nonce {
            bytes,
            // At most 32: checked above.
            len: text.len() as u8,
        })
    }

    /// The nonce's text.
    pub fn as_str(&self) -> &str {
        // Only ASCII bytes are ever stored (checked in `from_bytes`).
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl core::fmt::Debug for Nonce {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Nonce").field(&self.as_str()).finish()
    }
}

/// Why the host sent `attached`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttachEvent {
    /// A new server adopted the surviving terminal (`adopt`).
    Adopt,
    /// The terminal's host was upgraded in place (`upgrade`).
    Upgrade,
    /// The transport to the terminal was re-established after a drop
    /// (`reconnect`).
    Reconnect,
}

/// Whether output was lost across the event `attached` reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Loss {
    /// The host verified that output continuity was unbroken (`none`).
    None,
    /// Output may have been dropped, overwritten or replayed without a
    /// matching screen (`gap`): the program should re-assert its terminal
    /// modes and repaint the whole screen.
    Gap,
}

/// Why the host sent `presence` (optional, informational: an unknown reason
/// is ignored, never a reason to drop the notice).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresenceReason {
    /// A viewer attached (`attach`).
    Attach,
    /// A viewer detached (`detach`).
    Detach,
    /// Focus or control moved between viewers (`switch`).
    Switch,
    /// The host re-attached to the terminal (`reconnect`).
    Reconnect,
}

/// Why the host sent `repaint` (optional, informational: an unknown reason
/// is ignored, never a reason to drop the notice).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RepaintReason {
    /// A viewer took over at the same size (`switch`).
    Switch,
    /// A viewer asked to be brought back in step (`resync`).
    Resync,
    /// A new server adopted the terminal (`adopt`).
    Adopt,
}

macro_rules! wire_enum {
    ($ty:ty, $field:literal, [$(($variant:path, $token:literal)),+ $(,)?]) => {
        impl $ty {
            /// The value's wire token.
            pub const fn token(self) -> &'static str {
                match self {
                    $($variant => $token,)+
                }
            }

            pub(crate) fn from_wire(value: &[u8]) -> Result<Self, Error> {
                match value {
                    $(v if v == $token.as_bytes() => Ok($variant),)+
                    _ => Err(Error::InvalidValue($field)),
                }
            }
        }
    };
}

wire_enum!(
    AttachEvent,
    "event",
    [
        (AttachEvent::Adopt, "adopt"),
        (AttachEvent::Upgrade, "upgrade"),
        (AttachEvent::Reconnect, "reconnect"),
    ]
);
wire_enum!(Loss, "loss", [(Loss::None, "none"), (Loss::Gap, "gap")]);
wire_enum!(
    PresenceReason,
    "reason",
    [
        (PresenceReason::Attach, "attach"),
        (PresenceReason::Detach, "detach"),
        (PresenceReason::Switch, "switch"),
        (PresenceReason::Reconnect, "reconnect"),
    ]
);
wire_enum!(
    RepaintReason,
    "reason",
    [
        (RepaintReason::Switch, "switch"),
        (RepaintReason::Resync, "resync"),
        (RepaintReason::Adopt, "adopt"),
    ]
);

/// One OSC 5377 message: the verb and its known fields.
///
/// Every message is protocol version 1 ([`crate::PROTOCOL_VERSION`]): a
/// received `v` other than 1 is rejected, and the encoder writes `v=1` on the
/// four negotiation verbs that carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Message {
    /// Program to host: which version and features does the host support?
    /// Does not subscribe.
    Query {
        /// Echoed in the host's `capabilities` reply.
        nonce: Option<Nonce>,
    },
    /// Program to host: replace the whole subscription with these features.
    Subscribe {
        /// The features asked for. Unknown tokens were dropped when parsing.
        features: Features,
        /// Echoed in the host's `subscribed` reply.
        nonce: Option<Nonce>,
    },
    /// Program to host: clear every subscription.
    Unsubscribe {
        /// Echoed in the host's `subscribed` reply.
        nonce: Option<Nonce>,
    },
    /// Host to program: the reply to `query`.
    Capabilities {
        /// The features the host supports (and is willing to offer).
        features: Features,
        /// The `query`'s nonce, if it had one.
        nonce: Option<Nonce>,
    },
    /// Host to program: the reply to `subscribe` or `unsubscribe`.
    Subscribed {
        /// The features now granted: what was asked for and the host
        /// supports. Empty means no subscription is active.
        features: Features,
        /// The request's nonce, if it had one.
        nonce: Option<Nonce>,
    },
    /// Host to program: the terminal survived a restart, upgrade or
    /// reconnect of its host.
    Attached {
        /// What happened.
        event: AttachEvent,
        /// The terminal's generation, starting at 1 and rising with each
        /// event. A program ignores a `gen` it has already seen or passed.
        gen: u64,
        /// Whether output was lost.
        loss: Loss,
        /// The terminal's width in columns.
        cols: u16,
        /// The terminal's height in rows.
        rows: u16,
    },
    /// Host to program: how many viewers are attached, and whether one is
    /// active.
    Presence {
        /// Attached viewers; 0 means none (headless).
        viewers: u32,
        /// True when at least one viewer holds focus or control. Never true
        /// when `viewers` is 0.
        active: bool,
        /// The presence counter, starting at 1. A program ignores a `pseq`
        /// it has already seen or passed.
        pseq: u64,
        /// Why it was sent, if the host said. A reason this version does not
        /// know is ignored when parsing (`None`).
        reason: Option<PresenceReason>,
    },
    /// Host to program: please redraw the whole screen once.
    Repaint {
        /// The repaint counter, starting at 1. A program ignores an `rseq`
        /// it has already seen or passed.
        rseq: u64,
        /// Why it was sent, if the host said. A reason this version does not
        /// know is ignored when parsing (`None`).
        reason: Option<RepaintReason>,
    },
}

impl Message {
    /// The message's verb as it appears on the wire.
    pub const fn verb(&self) -> &'static str {
        match self {
            Message::Query { .. } => "query",
            Message::Subscribe { .. } => "subscribe",
            Message::Unsubscribe { .. } => "unsubscribe",
            Message::Capabilities { .. } => "capabilities",
            Message::Subscribed { .. } => "subscribed",
            Message::Attached { .. } => "attached",
            Message::Presence { .. } => "presence",
            Message::Repaint { .. } => "repaint",
        }
    }

    /// Which way the message travels.
    pub const fn direction(&self) -> Direction {
        match self {
            Message::Query { .. } | Message::Subscribe { .. } | Message::Unsubscribe { .. } => {
                Direction::ToHost
            }
            _ => Direction::ToProgram,
        }
    }

    /// The feature an event belongs to: `attached`, `presence` or `repaint`.
    /// `None` for the negotiation verbs, which need no subscription.
    pub const fn feature(&self) -> Option<Features> {
        match self {
            Message::Attached { .. } => Some(Features::ATTACHED),
            Message::Presence { .. } => Some(Features::PRESENCE),
            Message::Repaint { .. } => Some(Features::REPAINT),
            _ => None,
        }
    }

    /// Checks what the type allows but the protocol does not: `gen`, `pseq`
    /// and `rseq` start at 1, and a presence with no viewers has none
    /// active. The encoder, [`NoticeQueue`](crate::NoticeQueue) and
    /// [`ProgramState`](crate::ProgramState) refuse a message that fails
    /// this, so nothing the parser would reject is ever written or taken.
    pub const fn validate(&self) -> Result<(), Error> {
        match *self {
            Message::Attached { gen: 0, .. } => Err(Error::InvalidValue("gen")),
            Message::Presence { pseq: 0, .. } => Err(Error::InvalidValue("pseq")),
            Message::Presence {
                viewers: 0,
                active: true,
                ..
            } => Err(Error::InvalidValue("active")),
            Message::Repaint { rseq: 0, .. } => Err(Error::InvalidValue("rseq")),
            _ => Ok(()),
        }
    }

    /// The direction a verb travels, if this version knows the verb.
    pub fn verb_direction(verb: &str) -> Option<Direction> {
        match verb {
            "query" | "subscribe" | "unsubscribe" => Some(Direction::ToHost),
            "capabilities" | "subscribed" | "attached" | "presence" | "repaint" => {
                Some(Direction::ToProgram)
            }
            _ => None,
        }
    }
}
