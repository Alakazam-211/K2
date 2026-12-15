//! Finding OSC 5377 frames in a stream of terminal bytes.

use crate::error::Error;
use crate::grammar::{BEL, CAN, ESC, MAX_BODY_LEN, MAX_FRAME_LEN, PREFIX, SUB};
use crate::message::{Direction, Message, Terminator};
use crate::parse::parse_body;

/// What the scanner is in the middle of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Outside any escape sequence.
    Ground,
    /// After an `ESC`.
    Esc,
    /// After `ESC ]` and this many of the digits `5377`.
    Number(u8),
    /// Inside some other OSC: skipped without storing.
    OtherOsc,
    /// Inside an OSC 5377 frame's body.
    Body,
    /// After an `ESC` inside a body: `\` ends the frame, anything else
    /// aborts it.
    BodyEsc,
}

/// A streaming OSC 5377 scanner: feed it terminal bytes in reads of any
/// size, and it reports each OSC 5377 frame once, when the frame ends, as a
/// [`Message`] or the [`Error`] that rejected it.
///
/// - **Bounded.** It holds at most one frame's body in a fixed buffer
///   ([`MAX_BODY_LEN`] bytes, inline: no allocation). A frame that grows past
///   the 1,024-byte cap stops being stored at once and is reported as
///   [`Error::Overlong`] when it ends.
/// - **Other sequences pass by.** Text, other escape sequences and other
///   OSCs (of any length) are skipped without being stored. The scanner only
///   observes: it never removes or changes bytes, so the terminal still
///   parses the stream as before.
/// - **Ends like a terminal's parser.** A frame ends at `ESC \` or `BEL`;
///   `CAN`, `SUB`, or an `ESC` followed by anything but `\` aborts it
///   ([`Error::Aborted`]), and that `ESC` begins the next sequence. Bytes in
///   the C1 range (`0x80`-`0x9f`) are not controls here (7-bit framing only).
/// - **Liveness.** Each read is fed as live or not (replayed scrollback, or
///   output while shutting down). A frame with any byte that was not live is
///   [`Error::NotLive`], however it ends.
/// - **Gaps.** [`Scanner::gap`] discards a partial frame when the stream has
///   a hole in it (a dropped read, a ring that wrapped).
/// - **Direction.** A host scans the program's output with
///   [`Direction::ToHost`]; a program scans its input with
///   [`Direction::ToProgram`]. Verbs from the other side are rejected
///   ([`Error::WrongDirection`]).
///
/// ```
/// use osc_5377::{Direction, Message, Scanner};
///
/// let mut scanner = Scanner::new(Direction::ToHost);
/// let mut found = Vec::new();
/// // A frame split across two reads, between the bytes of its terminator.
/// scanner.feed(b"ls\r\n\x1b]5377;query:v=1:nonce=7\x1b", true, |m| found.push(m));
/// assert!(found.is_empty());
/// scanner.feed(b"\\more output", true, |m| found.push(m));
/// assert_eq!(found.len(), 1);
/// assert!(matches!(found[0], Ok(Message::Query { nonce: Some(_) })));
/// ```
#[derive(Clone)]
pub struct Scanner {
    direction: Direction,
    state: State,
    buf: [u8; MAX_BODY_LEN],
    len: usize,
    /// Bytes of the current frame so far, from its `ESC`.
    frame_len: usize,
    /// The frame passed the cap: nothing more is stored.
    overlong: bool,
    /// `ESC ] 5377` was followed by neither `;` nor a digit.
    bad_head: bool,
    /// Every byte of the current sequence so far was fed live.
    live: bool,
    /// Whether the `ESC` that put us in `BodyEsc` was fed live.
    esc_live: bool,
}

impl Scanner {
    /// A scanner for frames sent toward `direction`'s receiver.
    pub const fn new(direction: Direction) -> Scanner {
        Scanner {
            direction,
            state: State::Ground,
            buf: [0; MAX_BODY_LEN],
            len: 0,
            frame_len: 0,
            overlong: false,
            bad_head: false,
            live: true,
            esc_live: true,
        }
    }

    /// The direction this scanner accepts frames from.
    pub const fn direction(&self) -> Direction {
        self.direction
    }

    /// True while the scanner is inside an OSC 5377 frame's body (after
    /// `ESC ] 5377`), waiting for its end.
    pub const fn in_frame(&self) -> bool {
        matches!(self.state, State::Body | State::BodyEsc)
    }

    /// Feeds `bytes`, all live or all not, and calls `on_frame` with each
    /// frame that ends in them, in order.
    pub fn feed<F>(&mut self, bytes: &[u8], live: bool, mut on_frame: F)
    where
        F: FnMut(Result<Message, Error>),
    {
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.state == State::Ground {
                // Nothing can start but at an ESC.
                match rest.iter().position(|&b| b == ESC) {
                    Some(at) => rest = &rest[at..],
                    None => return,
                }
            }
            if let Some(outcome) = self.push(rest[0], live) {
                on_frame(outcome);
            }
            rest = &rest[1..];
        }
    }

    /// Feeds one byte. Returns the frame that this byte ends, if any.
    pub fn push(&mut self, byte: u8, live: bool) -> Option<Result<Message, Error>> {
        match self.state {
            State::Ground => {
                if byte == ESC {
                    self.state = State::Esc;
                    self.live = live;
                }
                None
            }
            State::Esc => {
                self.esc(byte, live);
                None
            }
            State::Number(seen) => self.number(seen, byte, live),
            State::OtherOsc => {
                self.other_osc(byte, live);
                None
            }
            State::Body => self.body(byte, live),
            State::BodyEsc => self.body_esc(byte, live),
        }
    }

    /// The stream has a gap here (bytes were lost, or the source changed):
    /// any partial frame is discarded, reported as [`Error::Interrupted`]
    /// (or [`Error::Overlong`] if it had already passed the cap), and the
    /// scanner starts again from plain text.
    pub fn gap(&mut self) -> Option<Error> {
        let outcome = self.in_frame().then(|| self.cut(Error::Interrupted));
        self.state = State::Ground;
        outcome
    }

    fn esc(&mut self, byte: u8, live: bool) {
        match byte {
            b']' => {
                self.live &= live;
                self.state = State::Number(0);
            }
            ESC => {
                self.live = live;
                self.state = State::Esc;
            }
            _ => self.state = State::Ground,
        }
    }

    fn other_osc(&mut self, byte: u8, live: bool) {
        match byte {
            BEL | CAN | SUB => self.state = State::Ground,
            ESC => {
                self.live = live;
                self.state = State::Esc;
            }
            _ => self.state = State::OtherOsc,
        }
    }

    fn number(&mut self, seen: u8, byte: u8, live: bool) -> Option<Result<Message, Error>> {
        const DIGITS: &[u8] = b"5377";
        self.live &= live;
        if let Some(&want) = DIGITS.get(usize::from(seen)) {
            if byte == want {
                self.state = State::Number(seen + 1);
            } else {
                // Some other OSC (or an incomplete number): this byte is its.
                self.other_osc(byte, live);
            }
            return None;
        }
        match byte {
            b';' => {
                self.start_body(PREFIX.len(), false);
                None
            }
            // 53770 and up: another number.
            b'0'..=b'9' => {
                self.state = State::OtherOsc;
                None
            }
            // `ESC ] 5377` then anything else: addressed to us, but not a
            // frame. Read it to its end and reject it.
            _ => {
                self.start_body(PREFIX.len() - 1, true);
                self.body(byte, live)
            }
        }
    }

    fn start_body(&mut self, frame_len: usize, bad_head: bool) {
        self.state = State::Body;
        self.len = 0;
        self.frame_len = frame_len;
        self.overlong = false;
        self.bad_head = bad_head;
    }

    fn body(&mut self, byte: u8, live: bool) -> Option<Result<Message, Error>> {
        match byte {
            BEL => {
                self.live &= live;
                self.finish(Terminator::Bel)
            }
            ESC => {
                self.esc_live = live;
                self.state = State::BodyEsc;
                None
            }
            CAN | SUB => {
                self.state = State::Ground;
                Some(Err(self.cut(Error::Aborted)))
            }
            _ => {
                self.live &= live;
                if self.overlong {
                    // Past the cap: consume to the end, count nothing.
                    return None;
                }
                // Room for this byte and at least the one-byte terminator?
                // Otherwise the frame is too long: stop storing before the
                // cap is passed. frame_len never exceeds the cap.
                if self.frame_len >= MAX_FRAME_LEN - 1 {
                    self.overlong = true;
                } else {
                    self.frame_len += 1;
                    if let Some(slot) = self.buf.get_mut(self.len) {
                        *slot = byte;
                        self.len += 1;
                    }
                }
                None
            }
        }
    }

    fn body_esc(&mut self, byte: u8, live: bool) -> Option<Result<Message, Error>> {
        if byte == b'\\' {
            self.live &= self.esc_live && live;
            return self.finish(Terminator::St);
        }
        let outcome = self.cut(Error::Aborted);
        // That ESC begins the next sequence, and this byte follows it.
        self.live = self.esc_live;
        self.state = State::Esc;
        self.esc(byte, live);
        Some(Err(outcome))
    }

    /// Why a frame that did not reach its terminator was discarded.
    fn cut(&self, reason: Error) -> Error {
        if self.overlong {
            Error::Overlong
        } else {
            reason
        }
    }

    fn finish(&mut self, terminator: Terminator) -> Option<Result<Message, Error>> {
        self.state = State::Ground;
        self.frame_len = self.frame_len.saturating_add(terminator.as_bytes().len());
        let outcome = if self.overlong || self.frame_len > MAX_FRAME_LEN {
            Err(Error::Overlong)
        } else if !self.live {
            Err(Error::NotLive)
        } else if self.bad_head {
            Err(Error::Malformed)
        } else {
            parse_body(&self.buf[..self.len], terminator, self.direction)
        };
        Some(outcome)
    }
}

impl core::fmt::Debug for Scanner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // The buffered body is left out: it may hold anything a program
        // printed.
        f.debug_struct("Scanner")
            .field("direction", &self.direction)
            .field("state", &self.state)
            .field("buffered", &self.len)
            .field("overlong", &self.overlong)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(direction: Direction, bytes: &[u8]) -> ([Option<Result<Message, Error>>; 4], usize) {
        let mut s = Scanner::new(direction);
        let mut out = [None; 4];
        let mut n = 0;
        s.feed(bytes, true, |m| {
            out[n] = Some(m);
            n += 1;
        });
        (out, n)
    }

    #[test]
    fn a_frame_inside_text_is_found() {
        let (out, n) = scan(Direction::ToHost, b"a\x1b[1mb\x1b]5377;query\x07c");
        assert_eq!(n, 1);
        assert_eq!(out[0], Some(Ok(Message::Query { nonce: None })));
    }

    #[test]
    fn an_esc_inside_a_frame_aborts_it_and_starts_the_next() {
        let (out, n) = scan(
            Direction::ToHost,
            b"\x1b]5377;query\x1b]5377;unsubscribe\x1b\\",
        );
        assert_eq!(n, 2);
        assert_eq!(out[0], Some(Err(Error::Aborted)));
        assert_eq!(out[1], Some(Ok(Message::Unsubscribe { nonce: None })));
    }

    #[test]
    fn other_numbers_are_skipped() {
        let (_, n) = scan(
            Direction::ToHost,
            b"\x1b]53770;query\x07\x1b]537;x\x07\x1b]0;t\x07",
        );
        assert_eq!(n, 0);
    }

    #[test]
    fn a_length_near_saturation_never_overflows() {
        let mut s = Scanner::new(Direction::ToHost);
        s.feed(b"\x1b]5377;query", true, |_| panic!("no frame yet"));
        // As if an unterminated frame had run on for most of the address space.
        s.frame_len = usize::MAX - 1;
        for _ in 0..4 {
            assert_eq!(s.push(b'a', true), None);
        }
        assert_eq!(s.push(0x07, true), Some(Err(Error::Overlong)));
        assert!(!s.in_frame());
    }

    #[test]
    fn an_overlong_frame_stops_counting_at_the_cap() {
        let mut s = Scanner::new(Direction::ToHost);
        s.feed(b"\x1b]5377;query:x=", true, |_| panic!("no frame yet"));
        for _ in 0..5000 {
            assert_eq!(s.push(b'a', true), None);
        }
        assert!(s.frame_len <= MAX_FRAME_LEN, "{}", s.frame_len);
        assert_eq!(s.push(0x18, true), Some(Err(Error::Overlong)));
    }

    #[test]
    fn a_gap_interrupts_a_partial_frame() {
        let mut s = Scanner::new(Direction::ToHost);
        s.feed(b"\x1b]5377;qu", true, |_| panic!("no frame yet"));
        assert!(s.in_frame());
        assert_eq!(s.gap(), Some(Error::Interrupted));
        assert!(!s.in_frame());
        assert_eq!(s.gap(), None);
    }
}
