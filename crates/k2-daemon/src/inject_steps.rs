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
    /// Return was sent. `done`: steps after the text that went in.
    TypedAtPrompt { done: u32 },
    /// Nothing of the text went in: the input was full. Retry it whole.
    Stalled,
    /// The text went in, a later step was refused (the input was full).
    /// Retry from that step only: `done` steps after the text went in.
    TypedStalled { done: u32 },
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

/// The steps a flow owes once its text was accepted: everything after its
/// first text step (the Returns). The text itself is never in them.
/// `done`: how many of those steps went in already; they are not sent
/// again (a custom flow's Space or Esc after the text runs once).
pub(crate) fn submit_steps(flow: &[k2_core::inject_flow::InjectStep], done: u32) -> Vec<InjectAction> {
    let mut a = k2_core::inject_flow::compile_inject_flow(flow, TEXT_MARK);
    if let Some(i) = a.iter().position(|x| matches!(x, InjectAction::Write(w) if w == TEXT_MARK)) {
        a.drain(..=i);
    }
    // Drop the steps already taken: each is its write and what follows it
    // up to the next write.
    let mut skip = done;
    while skip > 0 {
        let Some(first) = a.iter().position(|x| matches!(x, InjectAction::Write(_))) else { break };
        a.drain(..=first);
        let next = a.iter().position(|x| matches!(x, InjectAction::Write(_))).unwrap_or(a.len());
        a.drain(..next);
        skip -= 1;
    }
    a
}

/// What stands for the text when a flow is compiled for its submit steps.
pub(crate) const TEXT_MARK: &[u8] = b"\x00kessel-text\x00";

/// How a held message is retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retry {
    /// Its text was accepted and only its Return is owed: the Return
    /// steps, whatever the screen shows and whatever the hold setting.
    SubmitOnly,
    /// 0357 off: as before 0.47.5.
    HoldOff,
    /// Typed in under the hold, the screen deciding where an earlier
    /// text went (a prompt may have swallowed it).
    Framed,
}

/// The retry for a message: a submit-only one never depends on the hold
/// setting or the screen.
pub(crate) fn retry(submit_only: bool, hold_on: bool) -> Retry {
    if submit_only {
        Retry::SubmitOnly
    } else if !hold_on {
        Retry::HoldOff
    } else {
        Retry::Framed
    }
}

/// Run `actions` (a compiled inject flow whose text step writes `body`).
/// `text_in`: the text is already in (a retry of what follows it): the
/// paste and the `done` steps already taken were left out of `actions` by
/// [`submit_steps`].
pub(crate) fn run(actions: Vec<InjectAction>, body: &[u8], mut text_in: bool, mut done: u32, t: &mut impl Terminal) -> StepsEnd {
    let mut entered = false;
    for action in actions {
        match action {
            InjectAction::Write(bytes) => {
                // After the text, each key is checked: a prompt that opened
                // since never gets our Enter.
                if text_in && t.prompt_open() {
                    return if entered { StepsEnd::Delivered } else { StepsEnd::TypedAtPrompt { done } };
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
                        StepsEnd::TypedStalled { done }
                    } else {
                        StepsEnd::Stalled
                    };
                }
                if is_text {
                    text_in = true;
                    t.text_accepted();
                } else if text_in {
                    done += 1;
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
                    // Submitted before it ended: delivered, never sent
                    // anywhere again.
                    return if entered { StepsEnd::Delivered } else { StepsEnd::PtyDied };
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


    const BODY: &[u8] = b"\x1b[200~hello\x1b[201~";

    #[test]
    fn a_refused_paste_writes_nothing_and_is_retried_whole() {
        let mut t = Fake::refusing(0, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::Stalled);
        assert!(t.got.is_empty());
        assert_eq!(t.accepted_text, 0, "nothing recorded for text that didn't go in");
        // The retry: whole, once.
        let mut t2 = Fake::open();
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t2), StepsEnd::Delivered);
        assert_eq!(t2.got.windows(BODY.len()).filter(|w| *w == BODY).count(), 1);
    }

    #[test]
    fn an_accepted_paste_with_a_refused_return_is_retried_with_the_return_only() {
        let mut t = Fake::refusing(1, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::TypedStalled { done: 0 });
        assert_eq!(t.got, BODY, "the paste went in, no Return");
        assert_eq!(t.accepted_text, 1);
        // The retry types the Return, never the paste again: the steps the
        // production retry uses, whatever the hold setting.
        for hold_on in [true, false] {
            assert_eq!(retry(true, hold_on), Retry::SubmitOnly);
        }
        let mut t2 = Fake::open();
        assert_eq!(run(submit_steps(&k2_core::inject_flow::default_inject_flow(), 0), TEXT_MARK, true, 0, &mut t2), StepsEnd::Delivered);
        assert!(!t2.got.windows(BODY.len()).any(|w| w == BODY), "the paste was sent twice: {:?}", t2.got);
        assert!(t2.got.starts_with(b"\r"));
        assert_eq!(t2.accepted_text, 0);
    }

    #[test]
    fn a_refused_extra_return_after_the_submit_is_still_delivered() {
        let mut t = Fake::refusing(2, io::ErrorKind::WouldBlock);
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::Delivered);
        let mut want = BODY.to_vec();
        want.push(b'\r');
        assert_eq!(t.got, want);
    }

    /// The submit steps hold no text step for any flow, so a submit-only
    /// retry can't paste.
    #[test]
    fn submit_steps_never_hold_the_text() {
        for flow in [k2_core::inject_flow::default_inject_flow(), k2_core::inject_flow::grok_inject_flow()] {
            let steps = submit_steps(&flow, 0);
            assert!(steps.iter().all(|a| !matches!(a, InjectAction::Write(w) if w == TEXT_MARK)));
            assert!(steps.iter().any(|a| matches!(a, InjectAction::Write(w) if w.as_slice() == b"\r")), "{flow:?}");
        }
        assert_eq!(retry(false, true), Retry::Framed);
        assert_eq!(retry(false, false), Retry::HoldOff);
    }

    /// A child that ends after the submit: the message was delivered.
    #[test]
    fn an_exit_after_the_submit_is_still_delivered() {
        struct Dies(Fake, usize);
        impl Terminal for Dies {
            fn write(&mut self, b: &[u8]) -> io::Result<()> {
                self.0.write(b)
            }
            fn prompt_open(&mut self) -> bool {
                false
            }
            fn alive(&mut self) -> bool {
                self.1 += 1;
                self.1 < 2 // alive after the paste, gone after the first Return
            }
            fn sleep(&mut self, _: u64) {}
            fn text_accepted(&mut self) {}
        }
        let mut t = Dies(Fake::open(), 0);
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::Delivered);
    }

    /// A custom flow with a Space between the text and the Return: the
    /// Space went in, the Return was refused. The retry sends the Return
    /// only, never the Space again.
    #[test]
    fn a_custom_flows_steps_after_the_text_run_once() {
        use k2_core::inject_flow::{InjectKey, InjectStep};
        let custom = vec![
            InjectStep { key: InjectKey::Paste, wait_ms: 0 },
            InjectStep { key: InjectKey::Space, wait_ms: 0 },
            InjectStep { key: InjectKey::Return, wait_ms: 0 },
        ];
        let actions = k2_core::inject_flow::compile_inject_flow(&custom, BODY);
        let mut t = Fake::refusing(2, io::ErrorKind::WouldBlock);
        assert_eq!(run(actions, BODY, false, 0, &mut t), StepsEnd::TypedStalled { done: 1 });
        let mut want = BODY.to_vec();
        want.push(b' ');
        assert_eq!(t.got, want);
        let mut t2 = Fake::open();
        assert_eq!(run(submit_steps(&custom, 1), TEXT_MARK, true, 1, &mut t2), StepsEnd::Delivered);
        assert_eq!(t2.got, b"\r", "the retry repeated a step that had gone in");
        // A refusal on the retry keeps counting from where it started.
        let mut t3 = Fake::refusing(0, io::ErrorKind::WouldBlock);
        assert_eq!(run(submit_steps(&custom, 1), TEXT_MARK, true, 1, &mut t3), StepsEnd::TypedStalled { done: 1 });
    }

    #[test]
    fn everything_accepted_is_delivered_once() {
        let mut t = Fake::open();
        assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::Delivered);
        assert_eq!(t.got.windows(BODY.len()).filter(|w| *w == BODY).count(), 1);
        assert_eq!(t.accepted_text, 1);
    }

    #[test]
    fn a_closed_terminal_is_a_dead_session_at_any_step_before_the_submit() {
        for at in [0, 1] {
            let mut t = Fake::refusing(at, io::ErrorKind::BrokenPipe);
            assert_eq!(run(flow(BODY), BODY, false, 0, &mut t), StepsEnd::PtyDied, "refused at step {at}");
            // What the session read is recorded only for text that went in.
            assert_eq!(t.accepted_text, at, "refused at step {at}");
        }
    }
}
