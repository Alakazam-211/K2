//! Writing messages as frames.
//!
//! The encoder always writes the canonical form: `ESC ] 5377 ;`, the verb,
//! the known fields in a fixed order, then `ESC \` (never `BEL`, which hosts
//! may not use and programs need not).

use crate::error::{EncodeError, Error};
use crate::grammar::PREFIX;
use crate::message::{Features, Message, Nonce, Terminator};

/// The longest frame [`Message::encode`] can produce: 128 bytes covers every
/// message of this version with every field at its widest.
pub const MAX_ENCODED_LEN: usize = 128;

/// An encoded frame held inline, from [`Message::encoded`].
#[derive(Clone, Copy)]
pub struct Encoded {
    buf: [u8; MAX_ENCODED_LEN],
    len: usize,
}

impl Encoded {
    /// The frame's bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl AsRef<[u8]> for Encoded {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl core::fmt::Debug for Encoded {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Encoded(\"")?;
        for &b in self.as_bytes() {
            write!(f, "{}", core::ascii::escape_default(b))?;
        }
        f.write_str("\")")
    }
}

/// Collects bytes up to a capacity and keeps counting past it.
struct Sink<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl Sink<'_> {
    fn put(&mut self, bytes: &[u8]) {
        if let Some(dst) = self.out.get_mut(self.len..self.len + bytes.len()) {
            dst.copy_from_slice(bytes);
        }
        self.len += bytes.len();
    }

    fn field(&mut self, key: &str, value: &[u8]) {
        self.put(b":");
        self.put(key.as_bytes());
        self.put(b"=");
        self.put(value);
    }

    fn number(&mut self, key: &str, n: u64) {
        let mut digits = [0u8; 20];
        let mut i = digits.len();
        let mut n = n;
        loop {
            i -= 1;
            // n % 10 < 10: the cast cannot truncate.
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.field(key, &digits[i..]);
    }

    fn features(&mut self, features: Features) {
        self.put(b":features=");
        if features.is_empty() {
            self.put(b"none");
            return;
        }
        for (i, token) in features.tokens().enumerate() {
            if i > 0 {
                self.put(b",");
            }
            self.put(token.as_bytes());
        }
    }

    fn nonce(&mut self, nonce: &Option<Nonce>) {
        if let Some(nonce) = nonce {
            self.field("nonce", nonce.as_str().as_bytes());
        }
    }
}

impl Message {
    /// Writes the frame into `out` and returns its length.
    /// [`EncodeError::Invalid`] for a message the parser would reject
    /// ([`Message::validate`]); [`EncodeError::BufferTooSmall`] (with the
    /// length needed) when `out` is too short. A buffer of
    /// [`MAX_ENCODED_LEN`] bytes always fits.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        self.validate().map_err(EncodeError::Invalid)?;
        let mut sink = Sink { out, len: 0 };
        self.write(&mut sink);
        if sink.len > sink.out.len() {
            return Err(EncodeError::BufferTooSmall { needed: sink.len });
        }
        Ok(sink.len)
    }

    /// The frame's length in bytes (whether or not the message is valid).
    pub fn encoded_len(&self) -> usize {
        let mut sink = Sink {
            out: &mut [],
            len: 0,
        };
        self.write(&mut sink);
        sink.len
    }

    /// The frame, held inline: no allocation. An error for a message the
    /// parser would reject ([`Message::validate`]).
    ///
    /// ```
    /// use osc_5377::{Features, Message};
    ///
    /// let reply = Message::Subscribed { features: Features::PRESENCE, nonce: None };
    /// assert_eq!(
    ///     reply.encoded()?.as_bytes(),
    ///     b"\x1b]5377;subscribed:v=1:features=presence\x1b\\"
    /// );
    /// // Counters start at 1: a repaint with rseq 0 is never written.
    /// assert!(Message::Repaint { rseq: 0, reason: None }.encoded().is_err());
    /// # Ok::<(), osc_5377::Error>(())
    /// ```
    pub fn encoded(&self) -> Result<Encoded, Error> {
        self.validate()?;
        let mut buf = [0u8; MAX_ENCODED_LEN];
        let mut sink = Sink {
            out: &mut buf,
            len: 0,
        };
        self.write(&mut sink);
        let len = sink.len;
        debug_assert!(len <= MAX_ENCODED_LEN, "MAX_ENCODED_LEN is too small");
        Ok(Encoded {
            buf,
            len: len.min(MAX_ENCODED_LEN),
        })
    }

    /// The frame as a new `Vec`; an error for a message the parser would
    /// reject ([`Message::validate`]).
    #[cfg(feature = "alloc")]
    pub fn to_vec(&self) -> Result<alloc::vec::Vec<u8>, Error> {
        Ok(self.encoded()?.as_bytes().to_vec())
    }

    fn write(&self, sink: &mut Sink<'_>) {
        sink.put(PREFIX);
        sink.put(self.verb().as_bytes());
        match self {
            Message::Query { nonce } => {
                sink.field("v", b"1");
                sink.nonce(nonce);
            }
            Message::Subscribe { features, nonce }
            | Message::Capabilities { features, nonce }
            | Message::Subscribed { features, nonce } => {
                sink.field("v", b"1");
                sink.features(*features);
                sink.nonce(nonce);
            }
            Message::Unsubscribe { nonce } => sink.nonce(nonce),
            Message::Attached {
                event,
                gen,
                loss,
                cols,
                rows,
            } => {
                sink.field("event", event.token().as_bytes());
                sink.number("gen", *gen);
                sink.field("loss", loss.token().as_bytes());
                sink.number("cols", u64::from(*cols));
                sink.number("rows", u64::from(*rows));
            }
            Message::Presence {
                viewers,
                active,
                pseq,
                reason,
            } => {
                sink.number("viewers", u64::from(*viewers));
                sink.field("active", if *active { b"1" } else { b"0" });
                sink.number("pseq", *pseq);
                if let Some(reason) = reason {
                    sink.field("reason", reason.token().as_bytes());
                }
            }
            Message::Repaint { rseq, reason } => {
                sink.number("rseq", *rseq);
                if let Some(reason) = reason {
                    sink.field("reason", reason.token().as_bytes());
                }
            }
        }
        sink.put(Terminator::St.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{AttachEvent, Loss, PresenceReason, RepaintReason};

    fn widest() -> [Message; 8] {
        let nonce = Some(Nonce::new("ABCDEFGHIJKLMNOPQRSTUVWXYZ012345").unwrap());
        [
            Message::Query { nonce },
            Message::Subscribe {
                features: Features::ALL,
                nonce,
            },
            Message::Unsubscribe { nonce },
            Message::Capabilities {
                features: Features::ALL,
                nonce,
            },
            Message::Subscribed {
                features: Features::ALL,
                nonce,
            },
            Message::Attached {
                event: AttachEvent::Reconnect,
                gen: u64::MAX,
                loss: Loss::None,
                cols: u16::MAX,
                rows: u16::MAX,
            },
            Message::Presence {
                viewers: u32::MAX,
                active: true,
                pseq: u64::MAX,
                reason: Some(PresenceReason::Reconnect),
            },
            Message::Repaint {
                rseq: u64::MAX,
                reason: Some(RepaintReason::Resync),
            },
        ]
    }

    #[test]
    fn the_widest_messages_fit_the_inline_buffer() {
        for msg in widest() {
            let len = msg.encoded_len();
            assert!(len <= MAX_ENCODED_LEN, "{msg:?} needs {len}");
            assert_eq!(msg.encoded().expect("valid").as_bytes().len(), len);
        }
    }

    #[test]
    fn what_the_parser_would_reject_does_not_encode() {
        let invalid = [
            Message::Repaint {
                rseq: 0,
                reason: None,
            },
            Message::Presence {
                viewers: 0,
                active: true,
                pseq: 1,
                reason: None,
            },
            Message::Presence {
                viewers: 1,
                active: false,
                pseq: 0,
                reason: None,
            },
            Message::Attached {
                event: AttachEvent::Adopt,
                gen: 0,
                loss: Loss::None,
                cols: 80,
                rows: 24,
            },
        ];
        for msg in invalid {
            let mut buf = [0u8; MAX_ENCODED_LEN];
            assert!(
                matches!(msg.encode(&mut buf), Err(EncodeError::Invalid(_))),
                "{msg:?}"
            );
            assert_eq!(msg.encoded().err(), msg.validate().err(), "{msg:?}");
        }
    }

    #[test]
    fn a_short_buffer_reports_the_length_needed() {
        let msg = Message::Unsubscribe { nonce: None };
        let mut small = [0u8; 4];
        assert_eq!(
            msg.encode(&mut small),
            Err(EncodeError::BufferTooSmall {
                needed: msg.encoded_len()
            })
        );
        let mut exact = [0u8; 20];
        assert_eq!(msg.encode(&mut exact), Ok(20));
        assert_eq!(&exact, b"\x1b]5377;unsubscribe\x1b\\");
    }
}
