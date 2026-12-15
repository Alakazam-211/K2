//! A host's side of negotiation for one terminal (spec §4 and §6.1).

use crate::limits::RateLimit;
use crate::message::{Features, Message};

/// A host's negotiation state for one terminal: whether a reader has
/// consented, what the program subscribed to, and how many replies it may
/// still send. No I/O: feed it the program's messages (from a
/// [`Scanner`](crate::Scanner) reading the terminal's output with
/// [`Direction::ToHost`](crate::Direction::ToHost)) and write the replies it
/// returns to the program's input.
///
/// **Reader consent comes from the host, never from the stream.** Anything
/// can print a `query` or `subscribe` on the terminal's output (`cat` of a
/// file, a build log), and the terminal's modes do not show who will read
/// the reply. Until [`grant_consent`](HostSession::grant_consent) is called
/// (for example for a program the host launched itself and knows speaks
/// OSC 5377), the session answers nothing and changes nothing. Call
/// [`revoke_consent`](HostSession::revoke_consent) whenever the reader may
/// have changed (the program exec'd or exited, a shell took over, an
/// `unsubscribe` may have been missed): it drops the subscription.
///
/// **Replies are limited** to 4 in any second. A request over the limit gets
/// no reply and adds nothing, but anything it takes away (an `unsubscribe`,
/// `features=none`, a narrower replacement) is taken away at once: a mixed
/// replacement leaves the intersection of the current grant, the request
/// and the supported features.
///
/// ```
/// use osc_5377::{Features, HostSession, Message};
///
/// let mut host = HostSession::new(Features::ALL);
/// let subscribe = Message::Subscribe { features: Features::PRESENCE, nonce: None };
/// // No consent: silent.
/// assert_eq!(host.receive(&subscribe, 0), None);
/// host.grant_consent();
/// assert_eq!(
///     host.receive(&subscribe, 0),
///     Some(Message::Subscribed { features: Features::PRESENCE, nonce: None })
/// );
/// assert!(host.may_send(Features::PRESENCE));
/// ```
#[derive(Clone, Debug)]
pub struct HostSession {
    supported: Features,
    consent: bool,
    subscribed: Features,
    replies: RateLimit<{ crate::limits::REPLIES_PER_SECOND }>,
    /// Per feature (attached, presence, repaint): how many times its grant
    /// has ended. A notice queued under one grant is never written under a
    /// later one.
    epochs: [u64; 3],
}

impl HostSession {
    /// A session for a host offering `supported`, with no consent yet. A
    /// host that withholds `presence` for privacy leaves it out here: it is
    /// then never advertised or granted.
    pub const fn new(supported: Features) -> Self {
        HostSession {
            supported,
            consent: false,
            subscribed: Features::NONE,
            replies: RateLimit::replies(),
            epochs: [0; 3],
        }
    }

    /// The features this host offers.
    pub const fn supported(&self) -> Features {
        self.supported
    }

    /// True while a reader's consent is active.
    pub const fn has_consent(&self) -> bool {
        self.consent
    }

    /// A reader has consented, established by the host itself.
    pub fn grant_consent(&mut self) {
        self.consent = true;
    }

    /// The reader's consent ended or became uncertain: answer nothing more
    /// and drop the subscription.
    pub fn revoke_consent(&mut self) {
        self.consent = false;
        self.set_subscribed(Features::NONE);
    }

    /// Replaces the grant; every feature that leaves it starts a new grant
    /// epoch, so notices queued under the old grant are never written.
    fn set_subscribed(&mut self, granted: Features) {
        for (f, _) in Features::TOKENS {
            if self.subscribed.contains(f) && !granted.contains(f) {
                if let Some(i) = f.slot() {
                    self.epochs[i] = self.epochs[i].wrapping_add(1);
                }
            }
        }
        self.subscribed = granted;
    }

    /// The grant a notice for `feature` is queued under: `Some` only while
    /// it may be sent ([`may_send`](HostSession::may_send)), and different
    /// after every time that grant ended (unsubscribe, a narrower
    /// subscribe, consent revoked), even if the feature is granted again.
    pub fn grant_epoch(&self, feature: Features) -> Option<u64> {
        if !self.may_send(feature) {
            return None;
        }
        feature.slot().map(|i| self.epochs[i])
    }

    /// The features currently subscribed.
    pub const fn subscribed(&self) -> Features {
        self.subscribed
    }

    /// True when the host may send the notice for `feature` now: consent is
    /// active and the program subscribed to it.
    pub const fn may_send(&self, feature: Features) -> bool {
        self.consent && !feature.is_empty() && self.subscribed.contains(feature)
    }

    /// Handles one message read from the program at `now_ms` and returns the
    /// reply to write, if any.
    ///
    /// - `query`: `capabilities` with the supported features.
    /// - `subscribe`: replaces the subscription with the features asked for
    ///   that the host supports, and replies `subscribed` with them
    ///   (`features=none` when nothing is left).
    /// - `unsubscribe`: clears the subscription; replies `features=none`.
    ///
    /// Replies echo the request's nonce. When `presence` is granted, the
    /// host should follow the reply with a current `presence` notice
    /// (through its [`NoticeQueue`](crate::NoticeQueue)), unless its policy
    /// withholds it.
    ///
    /// Without consent, or for a host-to-program verb, it returns `None` and
    /// changes nothing. Over the reply limit it returns `None` and adds
    /// nothing, but the subscription loses whatever the request drops.
    pub fn receive(&mut self, msg: &Message, now_ms: u64) -> Option<Message> {
        if !self.consent {
            return None;
        }
        let (reply, asked) = match *msg {
            Message::Query { nonce } => (
                Message::Capabilities {
                    features: self.supported,
                    nonce,
                },
                None,
            ),
            Message::Subscribe { features, nonce } => {
                let granted = features & self.supported;
                (
                    Message::Subscribed {
                        features: granted,
                        nonce,
                    },
                    Some(granted),
                )
            }
            Message::Unsubscribe { nonce } => (
                Message::Subscribed {
                    features: Features::NONE,
                    nonce,
                },
                Some(Features::NONE),
            ),
            // A host-to-program verb: never answered or acted on.
            _ => return None,
        };
        if self.replies.try_acquire(now_ms) {
            if let Some(granted) = asked {
                self.set_subscribed(granted);
            }
            return Some(reply);
        }
        // Over the limit: no reply, and nothing is added, but whatever the
        // request drops is dropped now. A burst of requests can never keep
        // notices flowing after an unsubscribe.
        if let Some(granted) = asked {
            self.set_subscribed(self.subscribed & granted);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session with `granted` subscribed at 0 ms and the reply budget then
    /// spent by three queries, so the next request is over the limit.
    fn spent(granted: Features) -> HostSession {
        let mut host = HostSession::new(Features::ALL);
        host.grant_consent();
        let subscribe = Message::Subscribe {
            features: granted,
            nonce: None,
        };
        assert!(host.receive(&subscribe, 0).is_some());
        for t in 1..=3 {
            assert!(host.receive(&Message::Query { nonce: None }, t).is_some());
        }
        assert_eq!(host.subscribed(), granted);
        host
    }

    #[test]
    fn an_unsubscribe_over_the_limit_still_clears() {
        let mut host = spent(Features::PRESENCE);
        assert_eq!(host.receive(&Message::Unsubscribe { nonce: None }, 4), None);
        assert_eq!(host.subscribed(), Features::NONE);
        assert!(!host.may_send(Features::PRESENCE));
    }

    #[test]
    fn features_none_over_the_limit_still_clears() {
        let mut host = spent(Features::ATTACHED | Features::REPAINT);
        let none = Message::Subscribe {
            features: Features::NONE,
            nonce: None,
        };
        assert_eq!(host.receive(&none, 4), None);
        assert_eq!(host.subscribed(), Features::NONE);
    }

    #[test]
    fn a_replacement_over_the_limit_only_takes_away() {
        let mut host = spent(Features::ATTACHED | Features::PRESENCE);
        let narrower = Message::Subscribe {
            features: Features::PRESENCE | Features::REPAINT,
            nonce: None,
        };
        assert_eq!(host.receive(&narrower, 4), None);
        assert_eq!(host.subscribed(), Features::PRESENCE);
        assert!(!host.may_send(Features::REPAINT));
    }

    #[test]
    fn nothing_changes_without_consent_or_from_the_wrong_side() {
        let mut host = spent(Features::PRESENCE);
        let echoed = Message::Subscribed {
            features: Features::NONE,
            nonce: None,
        };
        assert_eq!(host.receive(&echoed, 2000), None);
        assert_eq!(host.subscribed(), Features::PRESENCE);
    }
}
