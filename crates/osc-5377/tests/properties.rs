//! Property tests over generated messages and streams. A small seeded
//! generator keeps them dependency-free and reproducible: a failure prints
//! the seed and the case number, and the same seed replays it.

use osc_5377::{
    parse_body, parse_frame, AttachEvent, Direction, Error, Features, Loss, Message, Nonce,
    PresenceReason, RepaintReason, Scanner, Terminator, MAX_ENCODED_LEN, MAX_FRAME_LEN,
};

/// xorshift64*: plenty for test inputs.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    /// Small numbers often, the extremes sometimes.
    fn number(&mut self, max: u64) -> u64 {
        match self.below(4) {
            0 => max,
            1 => self.next_u64() % 4,
            _ => self.next_u64() % max.saturating_add(1).max(1),
        }
    }

    fn counter(&mut self) -> u64 {
        self.number(u64::MAX).max(1)
    }
}

const NONCE_CHARS: &[u8] = b"ABCXYZabcxyz0189._-";

fn nonce(rng: &mut Rng) -> Option<Nonce> {
    if rng.chance(2) {
        return None;
    }
    let len = 1 + rng.below(32);
    let text: String = (0..len)
        .map(|_| char::from(rng.pick(NONCE_CHARS)))
        .collect();
    Some(Nonce::new(&text).expect("generated nonce is valid"))
}

fn features(rng: &mut Rng) -> Features {
    let mut f = Features::NONE;
    for one in [Features::ATTACHED, Features::PRESENCE, Features::REPAINT] {
        if rng.chance(2) {
            f = f | one;
        }
    }
    f
}

fn message(rng: &mut Rng) -> Message {
    match rng.below(8) {
        0 => Message::Query { nonce: nonce(rng) },
        1 => Message::Subscribe {
            features: features(rng),
            nonce: nonce(rng),
        },
        2 => Message::Unsubscribe { nonce: nonce(rng) },
        3 => Message::Capabilities {
            features: features(rng),
            nonce: nonce(rng),
        },
        4 => Message::Subscribed {
            features: features(rng),
            nonce: nonce(rng),
        },
        5 => Message::Attached {
            event: rng.pick(&[
                AttachEvent::Adopt,
                AttachEvent::Upgrade,
                AttachEvent::Reconnect,
            ]),
            gen: rng.counter(),
            loss: rng.pick(&[Loss::None, Loss::Gap]),
            cols: rng.number(u64::from(u16::MAX)) as u16,
            rows: rng.number(u64::from(u16::MAX)) as u16,
        },
        6 => {
            let viewers = rng.number(u64::from(u32::MAX)) as u32;
            Message::Presence {
                viewers,
                active: viewers > 0 && rng.chance(2),
                pseq: rng.counter(),
                reason: rng.pick(&[
                    None,
                    Some(PresenceReason::Attach),
                    Some(PresenceReason::Detach),
                    Some(PresenceReason::Switch),
                    Some(PresenceReason::Reconnect),
                ]),
            }
        }
        _ => Message::Repaint {
            rseq: rng.counter(),
            reason: rng.pick(&[
                None,
                Some(RepaintReason::Switch),
                Some(RepaintReason::Resync),
                Some(RepaintReason::Adopt),
            ]),
        },
    }
}

fn other(direction: Direction) -> Direction {
    match direction {
        Direction::ToHost => Direction::ToProgram,
        Direction::ToProgram => Direction::ToHost,
    }
}

/// One piece of a generated stream: frames (good, damaged, cut short),
/// text, other sequences, and stray controls.
fn fragment(rng: &mut Rng, out: &mut Vec<u8>) {
    match rng.below(10) {
        0..=2 => out.extend_from_slice(
            message(rng)
                .encoded()
                .expect("generated messages are valid")
                .as_bytes(),
        ),
        3 => {
            // A frame with one byte changed.
            let mut f = message(rng)
                .encoded()
                .expect("generated messages are valid")
                .as_bytes()
                .to_vec();
            let at = rng.below(f.len());
            f[at] = rng.next_u64() as u8;
            out.extend_from_slice(&f);
        }
        4 => {
            // A frame cut short.
            let f = message(rng)
                .encoded()
                .expect("generated messages are valid")
                .as_bytes()
                .to_vec();
            out.extend_from_slice(&f[..rng.below(f.len())]);
        }
        5 => {
            let n = rng.below(40);
            out.extend((0..n).map(|_| b' ' + (rng.next_u64() % 95) as u8));
        }
        6 => {
            // Another OSC, sometimes long.
            let num = rng.pick(&["0", "2", "52", "9999", "53770", "537", "5378"]);
            out.extend_from_slice(b"\x1b]");
            out.extend_from_slice(num.as_bytes());
            out.push(b';');
            let n = if rng.chance(8) { 3000 } else { rng.below(30) };
            out.extend((0..n).map(|_| b'a' + (rng.next_u64() % 26) as u8));
            out.extend_from_slice(rng.pick(&[&b"\x07"[..], b"\x1b\\"]));
        }
        7 => out.extend_from_slice(rng.pick(&[
            &b"\x1b[0m"[..],
            b"\x1b[?2026h",
            b"\x1bP1$r",
            b"\x1b",
            b"\x07",
            b"\x18",
            b"\x1a",
            b"\x1b]",
            b"\x1b]5377",
            b"\x1b]5377;",
        ])),
        8 => {
            // An overlong frame.
            out.extend_from_slice(b"\x1b]5377;query:x=");
            let n = MAX_FRAME_LEN + rng.below(200);
            out.extend(std::iter::repeat(b'a').take(n));
            out.extend_from_slice(b"\x1b\\");
        }
        _ => {
            let n = rng.below(12);
            out.extend((0..n).map(|_| rng.next_u64() as u8));
        }
    }
}

fn stream(rng: &mut Rng) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..1 + rng.below(16) {
        fragment(rng, &mut out);
    }
    out
}

fn scan_reads(
    direction: Direction,
    reads: &[(&[u8], bool)],
) -> (Vec<Result<Message, Error>>, bool) {
    let mut scanner = Scanner::new(direction);
    let mut out = Vec::new();
    for (bytes, live) in reads {
        scanner.feed(bytes, *live, |o| out.push(o));
    }
    (out, scanner.in_frame())
}

fn random_splits<'a>(rng: &mut Rng, bytes: &'a [u8]) -> Vec<(&'a [u8], bool)> {
    let mut reads = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let n = 1 + rng.below(rest.len().min(64));
        let (head, tail) = rest.split_at(n);
        reads.push((head, true));
        rest = tail;
    }
    reads
}

const SEED: u64 = 5377;

#[test]
fn every_message_round_trips() {
    let mut rng = Rng::new(SEED);
    for case in 0..20_000 {
        let msg = message(&mut rng);
        let frame = msg.encoded().expect("generated messages are valid");
        let bytes = frame.as_bytes();
        assert!(bytes.len() <= MAX_ENCODED_LEN, "case {case}: {msg:?}");
        assert_eq!(bytes.len(), msg.encoded_len(), "case {case}");
        assert!(bytes.ends_with(b"\x1b\\"), "case {case}: always ST");
        let dir = msg.direction();
        assert_eq!(parse_frame(bytes, dir), Ok(msg), "case {case}: {frame:?}");
        // From the other side it is never acted on.
        assert_eq!(
            parse_frame(bytes, other(dir)),
            Err(Error::WrongDirection),
            "case {case}: {frame:?}"
        );
        // Found once, in any surrounding text.
        let mut wrapped = b"before\x1b[1m".to_vec();
        wrapped.extend_from_slice(bytes);
        wrapped.extend_from_slice(b"after\x1b]0;t\x07");
        let (got, open) = scan_reads(dir, &[(&wrapped[..], true)]);
        assert_eq!(got, vec![Ok(msg)], "case {case}");
        assert!(!open);
    }
}

#[test]
fn how_a_stream_is_split_does_not_matter() {
    let mut rng = Rng::new(SEED + 1);
    for case in 0..3_000 {
        let bytes = stream(&mut rng);
        let dir = if rng.chance(2) {
            Direction::ToHost
        } else {
            Direction::ToProgram
        };
        let whole = scan_reads(dir, &[(&bytes[..], true)]);
        let split = scan_reads(dir, &random_splits(&mut rng, &bytes));
        assert_eq!(split, whole, "seed {SEED}+1 case {case}");
        let bytewise: Vec<(&[u8], bool)> = bytes.chunks(1).map(|b| (b, true)).collect();
        assert_eq!(
            scan_reads(dir, &bytewise),
            whole,
            "seed {SEED}+1 case {case}"
        );
    }
}

#[test]
fn outcomes_are_bounded_and_canonical() {
    let mut rng = Rng::new(SEED + 2);
    for case in 0..3_000 {
        let bytes = stream(&mut rng);
        let dir = if rng.chance(2) {
            Direction::ToHost
        } else {
            Direction::ToProgram
        };
        let (got, _) = scan_reads(dir, &[(&bytes[..], true)]);
        // Each outcome is one frame, and each frame starts at an ESC.
        let escs = bytes.iter().filter(|&&b| b == 0x1b).count();
        assert!(
            got.len() <= escs,
            "case {case}: {} outcomes, {escs} ESCs",
            got.len()
        );
        for o in got.iter().flatten() {
            assert_eq!(o.direction(), dir, "case {case}");
            assert_eq!(
                parse_frame(
                    o.encoded().expect("accepted messages are valid").as_bytes(),
                    dir
                ),
                Ok(*o),
                "case {case}"
            );
        }
    }
}

#[test]
fn nothing_replayed_is_ever_accepted() {
    let mut rng = Rng::new(SEED + 3);
    for case in 0..2_000 {
        let bytes = stream(&mut rng);
        let reads: Vec<(&[u8], bool)> = random_splits(&mut rng, &bytes)
            .into_iter()
            .map(|(b, _)| (b, false))
            .collect();
        for dir in [Direction::ToHost, Direction::ToProgram] {
            let (got, _) = scan_reads(dir, &reads);
            assert!(got.iter().all(Result::is_err), "case {case}: {got:?}");
        }
    }
}

#[test]
fn a_gap_resets_to_plain_text() {
    let mut rng = Rng::new(SEED + 4);
    for case in 0..2_000 {
        let before = stream(&mut rng);
        let after = stream(&mut rng);
        let dir = Direction::ToHost;

        let mut scanner = Scanner::new(dir);
        let mut got = Vec::new();
        scanner.feed(&before, true, |o| got.push(o));
        let was_in_frame = scanner.in_frame();
        let cut = scanner.gap();
        assert_eq!(cut.is_some(), was_in_frame, "case {case}");
        assert!(
            matches!(cut, None | Some(Error::Interrupted | Error::Overlong)),
            "case {case}: {cut:?}"
        );
        got.extend(cut.map(Err));
        scanner.feed(&after, true, |o| got.push(o));

        let (mut want, _) = scan_reads(dir, &[(&before[..], true)]);
        want.extend(cut.map(Err));
        want.extend(scan_reads(dir, &[(&after[..], true)]).0);
        assert_eq!(got, want, "case {case}");
    }
}

#[test]
fn any_frame_over_the_cap_is_overlong() {
    let mut rng = Rng::new(SEED + 5);
    for case in 0..500 {
        let mut frame = b"\x1b]5377;query".to_vec();
        let mut i = 0;
        // Distinct unknown fields until past the cap.
        while frame.len() + 2 <= MAX_FRAME_LEN + rng.below(64) {
            frame.extend_from_slice(format!(":k{i}=").as_bytes());
            let n = 1 + rng.below(64);
            frame.extend(std::iter::repeat(b'v').take(n));
            i += 1;
        }
        let terminator: &[u8] = if rng.chance(2) { b"\x07" } else { b"\x1b\\" };
        frame.extend_from_slice(terminator);
        let want = if frame.len() > MAX_FRAME_LEN {
            Err(Error::Overlong)
        } else {
            Ok(Message::Query { nonce: None })
        };
        assert_eq!(parse_frame(&frame, Direction::ToHost), want, "case {case}");
        // The body parser holds the same cap on its own.
        let term = if terminator == b"\x07" {
            Terminator::Bel
        } else {
            Terminator::St
        };
        let body = &frame[7..frame.len() - terminator.len()];
        assert_eq!(
            parse_body(body, term, Direction::ToHost),
            want,
            "case {case}: body"
        );
        let (got, _) = scan_reads(Direction::ToHost, &random_splits(&mut rng, &frame));
        assert_eq!(got, vec![want], "case {case}: len {}", frame.len());
    }
}
