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
/// **Replies are limited** to 4 in any second. A request over the limit is
/// ignored whole: no reply and no change, as if it had not arrived.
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
        self.subscribed = Features::NONE;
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
    /// Without consent, over the reply limit, or for a host-to-program
    /// verb, it returns `None` and changes nothing.
    pub fn receive(&mut self, msg: &Message, now_ms: u64) -> Option<Message> {
        if !self.consent {
            return None;
        }
        let answers = matches!(
            msg,
            Message::Query { .. } | Message::Subscribe { .. } | Message::Unsubscribe { .. }
        );
        if !answers || !self.replies.try_acquire(now_ms) {
            return None;
        }
        Some(match *msg {
            Message::Query { nonce } => Message::Capabilities {
                features: self.supported,
                nonce,
            },
            Message::Subscribe { features, nonce } => {
                self.subscribed = features & self.supported;
                Message::Subscribed {
                    features: self.subscribed,
                    nonce,
                }
            }
            Message::Unsubscribe { nonce } => {
                self.subscribed = Features::NONE;
                Message::Subscribed {
                    features: Features::NONE,
                    nonce,
                }
            }
            // Excluded by `answers` above.
            _ => return None,
        })
    }
}
