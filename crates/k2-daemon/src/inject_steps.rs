//! Typing a message's steps (paste, then its Returns) into a terminal, with
//! each step's refusal kept apart.
//!
//! A session refuses input it can't hold (its program isn't reading:
//! `WouldBlock`) or any more (`BrokenPipe`). What was already accepted is
//! never sent again: a refused paste is retried whole later; an accepted
//! paste whose Return was refused is retried with the Return only; once a
//! Return went in after the text, the message is delivered, and a refused
//! extra ("insurance") Return changes nothing.

use std::io;

use k2_core::inject_flow::InjectAction;

/// How a run of steps ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepsEnd {
    /// The text and a Return after it went in.
    Delivered,
    /// A prompt opened after the text went in and before its Return: no
    /// Return was sent.
    TypedAtPrompt,
    /// Nothing of the text went in: the input was full. Retry it whole.
    Stalled,
    /// The text went in, its Return was refused (the input was full).
    /// Retry the Return only.
    TypedStalled,
    /// The session's terminal ended.
    PtyDied,
}

/// What a run needs from its terminal.
pub(crate) trait Terminal {
    /// Write one step's bytes, all or nothing.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// A prompt is open on the screen now.
    fn prompt_open(&mut self) -> bool;
    /// The child still runs.
    fn alive(&mut self) -> bool;
    /// Wait between steps.
    fn sleep(&mut self, ms: u64);
    /// The text itself was accepted (the place to record what the session
    /// read: only once it really went in).
    fn text_accepted(&mut self);
}

/// Run `actions` (a compiled inject flow whose text step writes `body`).
/// `text_in`: the text is already in (a retry of its Return): the paste
/// steps were taken out of `actions` by the caller.
pub(crate) fn run(actions: Vec<InjectAction>, body: &[u8], mut text_in: bool, t: &mut impl Terminal) -> StepsEnd {
    let mut entered = false;
    for action in actions {
        match action {
            InjectAction::Write(bytes) => {
                // After the text, each key is checked: a prompt that opened
                // since never gets our Enter.
                if text_in && t.prompt_open() {
                    return if entered { StepsEnd::Delivered } else { StepsEnd::TypedAtPrompt };
                }
                let is_text = bytes == body;
                if let Err(e) = t.write(&bytes) {
                    return if entered {
                        // Submitted already: an extra Return that didn't go
                        // in changes nothing.
                        StepsEnd::Delivered
                    } else if e.kind() != io::ErrorKind::WouldBlock {
                        StepsEnd::PtyDied
                    } else if text_in {
                        StepsEnd::TypedStalled
                    } else {
                        StepsEnd::Stalled
                    };
                }
                if is_text {
                    text_in = true;
                    t.text_accepted();
                }
                entered |= bytes.as_slice() == b"\r" && text_in;
            }
            InjectAction::Sleep(ms) => {
                if ms > 0 {
                    t.sleep(ms);
                }
            }
            InjectAction::CheckAlive => {
                if !t.alive() {
                    return StepsEnd::PtyDied;
                }
            }
        }
    }
    StepsEnd::Delivered
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal that refuses the `refuse`-th write (0-based) with `kind`
    /// and keeps every byte it accepted.
    struct Fake {
        refuse: Option<(usize, io::ErrorKind)>,
        writes: usize,
        got: Vec<u8>,
        accepted_text: usize,
    }

    impl Fake {
        fn refusing(n: usize, kind: io::ErrorKind) -> Fake {
            Fake { refuse: Some((n, kind)), writes: 0, got: Vec::new(), accepted_text: 0 }
        }
        fn open() -> Fake {
            Fake { refuse: None, writes: 0, got: Vec::new(), accepted_text: 0 }
        }
    }

    impl Terminal for Fake {
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            let n = self.writes;
            self.writes += 1;
            if let Some((at, kind)) = self.refuse {
                if at == n {
                    return Err(io::Error::from(kind));
                }
            }
            self.got.extend_from_slice(bytes);
            Ok(())
        }
        fn prompt_open(&mut self) -> bool {
            false
        }
        fn alive(&mut self) -> bool {
            true
        }
        fn sleep(&mut self, _: u64) {}
        fn text_accepted(&mut self) {
            self.accepted_text += 1;
        }
    }

    fn flow(body: &[u8]) -> Vec<InjectAction> {
        k2_core::inject_flow::compile_inject_flow(&k2_core::inject_flow::default_inject_flow(), body)
    }

    /// The steps after the paste: a retry of the Return.
    fn after_paste(body: &[u8]) -> Vec<InjectAction> {
        let mut a = flow(body);
        let i = a.iter().position(|x| matches!(x, InjectAction::Write(w) if w == body)).expect("a paste step");
        a.drain(..=i);
        a
    }

    const BODY: &[u8] = b"\x1b[200~hello\x1b[201~";

    #[test]
    fn a_refused_paste_writes_nothing_and_is_retried_whole() {
        let mut t = Fake::refusing(0, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, &mut t), StepsEnd::Stalled);
        assert!(t.got.is_empty());
        assert_eq!(t.accepted_text, 0, "nothing recorded for text that didn't go in");
        // The retry: whole, once.
        let mut t2 = Fake::open();
        assert_eq!(run(flow(BODY), BODY, false, &mut t2), StepsEnd::Delivered);
        assert_eq!(t2.got.windows(BODY.len()).filter(|w| *w == BODY).count(), 1);
    }

    #[test]
    fn an_accepted_paste_with_a_refused_return_is_retried_with_the_return_only() {
        let mut t = Fake::refusing(1, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, &mut t), StepsEnd::TypedStalled);
        assert_eq!(t.got, BODY, "the paste went in, no Return");
        assert_eq!(t.accepted_text, 1);
        // The retry types the Return, never the paste again.
        let mut t2 = Fake::open();
        assert_eq!(run(after_paste(BODY), BODY, true, &mut t2), StepsEnd::Delivered);
        assert!(!t2.got.windows(BODY.len()).any(|w| w == BODY), "the paste was sent twice: {:?}", t2.got);
        assert!(t2.got.starts_with(b"\r"));
        assert_eq!(t2.accepted_text, 0);
    }

    #[test]
    fn a_refused_extra_return_after_the_submit_is_still_delivered() {
        let mut t = Fake::refusing(2, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, &mut t), StepsEnd::Delivered);
        let mut want = BODY.to_vec();
        want.push(b'\r');
        assert_eq!(t.got, want);
    }

    #[test]
    fn everything_accepted_is_delivered_once() {
        let mut t = Fake::open();
        assert_eq!(run(flow(BODY), BODY, false, &mut t), StepsEnd::Delivered);
        assert_eq!(t.got.windows(BODY.len()).filter(|w| *w == BODY).count(), 1);
        assert_eq!(t.accepted_text, 1);
    }

    #[test]
    fn a_closed_terminal_is_a_dead_session_at_any_step_before_the_submit() {
        for at in [0, 1] {
            let mut t = Fake::refusing(at, io::ErrorKind::BrokenPipe);
            assert_eq!(run(flow(BODY), BODY, false, &mut t), StepsEnd::PtyDied, "refused at step {at}");
            // What the session read is recorded only for text that went in.
            assert_eq!(t.accepted_text, at, "refused at step {at}");
        }
    }
}
