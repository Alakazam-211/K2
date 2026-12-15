//! A program's side: matching replies, dropping stale and unsolicited
//! notices, and keeping presence and repaint apart (spec §3 to §5).

use crate::message::{AttachEvent, Features, Loss, Message, Nonce};

/// What a program did with a message from the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verdict {
    /// Taken: the state changed.
    Accepted,
    /// An event whose counter (`gen`, `pseq`, `rseq`) is not above the last
    /// one accepted: a repeat or out of order. Ignored.
    Stale,
    /// A `capabilities` or `subscribed` that answers no request this program
    /// has waiting (or carries the wrong nonce). Ignored.
    Unsolicited,
    /// An event for a feature the program is not subscribed to. Ignored.
    Unsubscribed,
    /// A program-to-host verb. Ignored, and never echoed.
    WrongDirection,
    /// A message the parser would have rejected ([`Message::validate`]):
    /// only reachable by building one directly. Ignored.
    Invalid,
}

/// The latest viewer state a program has accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PresenceState {
    /// Attached viewers; 0 means none.
    pub viewers: u32,
    /// True when a viewer holds focus or control.
    pub active: bool,
}

/// What a program should do after an accepted `attached`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AttachedNotice {
    /// What happened to the terminal's host.
    pub event: AttachEvent,
    /// Whether output was lost. With [`Loss::Gap`] a full repaint is also
    /// pending ([`ProgramState::take_repaint`]).
    pub loss: Loss,
    /// The terminal's size, columns then rows.
    pub size: (u16, u16),
}

/// A program's OSC 5377 state, fed the messages a
/// [`Scanner`](crate::Scanner) finds on its input (with
/// [`Direction::ToProgram`](crate::Direction::ToProgram)) and told what the
/// program sent. No I/O and no clock: the program times its own probe and
/// calls [`probe_timed_out`](ProgramState::probe_timed_out) after
/// [`PROBE_WINDOW_MS`](crate::PROBE_WINDOW_MS) without a reply.
///
/// Presence and repaint are kept apart: a `repaint` never hides a
/// `presence` that came before it in the same read, and several `repaint`s
/// make one redraw.
///
/// ```
/// use osc_5377::{Features, Message, ProgramState, Verdict};
///
/// let mut program = ProgramState::new();
/// let subscribe = Message::Subscribe { features: Features::PRESENCE | Features::REPAINT, nonce: None };
/// program.sent(&subscribe);
/// let reply = Message::Subscribed { features: Features::PRESENCE, nonce: None };
/// assert_eq!(program.receive(&reply), Verdict::Accepted);
///
/// let presence = Message::Presence { viewers: 0, active: false, pseq: 1, reason: None };
/// assert_eq!(program.receive(&presence), Verdict::Accepted);
/// assert_eq!(program.receive(&presence), Verdict::Stale);
/// // Not granted: ignored.
/// let repaint = Message::Repaint { rseq: 1, reason: None };
/// assert_eq!(program.receive(&repaint), Verdict::Unsubscribed);
/// assert_eq!(program.presence().map(|p| p.viewers), Some(0));
/// ```
#[derive(Clone, Debug, Default)]
pub struct ProgramState {
    query_waiting: Option<Option<Nonce>>,
    subscribe_waiting: Option<(Features, Option<Nonce>)>,
    host_features: Option<Features>,
    subscribed: Features,
    last_gen: u64,
    last_pseq: u64,
    last_rseq: u64,
    presence: Option<PresenceState>,
    attached: Option<AttachedNotice>,
    repaint: bool,
}

impl ProgramState {
    /// A program that has sent nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a message the program wrote: a `query` or `subscribe` now
    /// waits for its reply; `unsubscribe` stops accepting events at once.
    pub fn sent(&mut self, msg: &Message) {
        match *msg {
            Message::Query { nonce } => self.query_waiting = Some(nonce),
            Message::Subscribe { features, nonce } => {
                self.subscribe_waiting = Some((features, nonce));
            }
            Message::Unsubscribe { nonce } => {
                self.subscribed = Features::NONE;
                self.subscribe_waiting = Some((Features::NONE, nonce));
            }
            _ => {}
        }
    }

    /// No reply came within the probe window: stop waiting. The program
    /// carries on without OSC 5377 and does not retry in a tight loop.
    pub fn probe_timed_out(&mut self) {
        self.query_waiting = None;
        self.subscribe_waiting = None;
    }

    /// Handles one message from the host.
    pub fn receive(&mut self, msg: &Message) -> Verdict {
        if msg.validate().is_err() {
            return Verdict::Invalid;
        }
        match *msg {
            Message::Query { .. } | Message::Subscribe { .. } | Message::Unsubscribe { .. } => {
                Verdict::WrongDirection
            }
            Message::Capabilities { features, nonce } => match self.query_waiting {
                Some(waiting) if waiting == nonce => {
                    self.query_waiting = None;
                    self.host_features = Some(features);
                    Verdict::Accepted
                }
                _ => Verdict::Unsolicited,
            },
            Message::Subscribed { features, nonce } => match self.subscribe_waiting {
                Some((asked, waiting)) if waiting == nonce => {
                    self.subscribe_waiting = None;
                    // Never more than was asked for.
                    self.subscribed = features & asked;
                    Verdict::Accepted
                }
                _ => Verdict::Unsolicited,
            },
            Message::Attached {
                event,
                gen,
                loss,
                cols,
                rows,
            } => {
                if !self.subscribed.contains(Features::ATTACHED) {
                    return Verdict::Unsubscribed;
                }
                if gen <= self.last_gen {
                    return Verdict::Stale;
                }
                self.last_gen = gen;
                // A gap not yet taken stays: the newest event and size win,
                // but the modes must still be re-asserted.
                let loss = match self.attached {
                    Some(AttachedNotice {
                        loss: Loss::Gap, ..
                    }) => Loss::Gap,
                    _ => loss,
                };
                self.attached = Some(AttachedNotice {
                    event,
                    loss,
                    size: (cols, rows),
                });
                if loss == Loss::Gap {
                    self.repaint = true;
                }
                Verdict::Accepted
            }
            Message::Presence {
                viewers,
                active,
                pseq,
                ..
            } => {
                if !self.subscribed.contains(Features::PRESENCE) {
                    return Verdict::Unsubscribed;
                }
                if pseq <= self.last_pseq {
                    return Verdict::Stale;
                }
                self.last_pseq = pseq;
                self.presence = Some(PresenceState { viewers, active });
                Verdict::Accepted
            }
            Message::Repaint { rseq, .. } => {
                if !self.subscribed.contains(Features::REPAINT) {
                    return Verdict::Unsubscribed;
                }
                if rseq <= self.last_rseq {
                    return Verdict::Stale;
                }
                self.last_rseq = rseq;
                self.repaint = true;
                Verdict::Accepted
            }
        }
    }

    /// The features granted by the last `subscribed`.
    pub const fn subscribed(&self) -> Features {
        self.subscribed
    }

    /// The features the host listed in `capabilities`, once one arrived.
    pub const fn host_features(&self) -> Option<Features> {
        self.host_features
    }

    /// True while a `query` or `subscribe` waits for its reply.
    pub const fn waiting(&self) -> bool {
        self.query_waiting.is_some() || self.subscribe_waiting.is_some()
    }

    /// The latest accepted viewer state. A program may slow cosmetic
    /// animation while `viewers` is 0, but must not pause real work, and
    /// must not read a person's attention or any authority into it.
    pub const fn presence(&self) -> Option<PresenceState> {
        self.presence
    }

    /// The last accepted `attached`, once: re-send the state the host keeps
    /// for display (title, working directory, status), and with
    /// [`Loss::Gap`] re-assert terminal modes too. When several arrived
    /// since the last call, this is the newest, with `Loss::Gap` if any of
    /// them had it.
    pub fn take_attached(&mut self) -> Option<AttachedNotice> {
        self.attached.take()
    }

    /// True once for any number of `repaint`s (and `attached` with
    /// [`Loss::Gap`]) since the last call: redraw the whole screen once.
    pub fn take_repaint(&mut self) -> bool {
        core::mem::take(&mut self.repaint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attached(gen: u64, loss: Loss, cols: u16) -> Message {
        Message::Attached {
            event: AttachEvent::Upgrade,
            gen,
            loss,
            cols,
            rows: 24,
        }
    }

    fn subscribed() -> ProgramState {
        let mut program = ProgramState::new();
        program.sent(&Message::Subscribe {
            features: Features::ATTACHED,
            nonce: None,
        });
        let reply = Message::Subscribed {
            features: Features::ATTACHED,
            nonce: None,
        };
        assert_eq!(program.receive(&reply), Verdict::Accepted);
        program
    }

    #[test]
    fn a_gap_not_yet_taken_survives_a_newer_clean_attached() {
        let mut program = subscribed();
        assert_eq!(
            program.receive(&attached(1, Loss::Gap, 80)),
            Verdict::Accepted
        );
        assert_eq!(
            program.receive(&attached(2, Loss::None, 100)),
            Verdict::Accepted
        );
        let notice = program.take_attached().expect("a notice");
        assert_eq!(notice.loss, Loss::Gap);
        assert_eq!(notice.size, (100, 24));
        assert!(program.take_repaint());
        // Taken: the next clean one is clean, and a stale gap does nothing.
        assert_eq!(
            program.receive(&attached(3, Loss::None, 100)),
            Verdict::Accepted
        );
        assert_eq!(program.receive(&attached(2, Loss::Gap, 1)), Verdict::Stale);
        assert_eq!(program.take_attached().map(|n| n.loss), Some(Loss::None));
        assert!(!program.take_repaint());
    }
}
