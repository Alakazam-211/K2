//! Why a frame was rejected.

/// Why a frame was rejected. A rejected frame is discarded whole: nothing in
/// it changes any state.
///
/// Each error has a stable [`code`](Error::code), the string the conformance
/// vectors use. When a frame has more than one fault, the first in this order
/// is reported: `overlong`, `aborted` / `interrupted`, `not_live`,
/// `malformed`, `unknown_verb`, `wrong_direction`, `wrong_terminator`,
/// `duplicate_key`, `unsupported_version`, then `invalid_value` /
/// `missing_field` (fields are checked in the order they appear, and a
/// missing field is noticed after the last one).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The frame, framing included, is longer than 1,024 bytes. The scanner
    /// stops storing it at the cap and discards the rest up to its end.
    Overlong,
    /// The frame was cut off by `CAN`, `SUB`, or an `ESC` not followed by
    /// `\`.
    Aborted,
    /// The frame was cut off by a gap in the stream
    /// ([`Scanner::gap`](crate::Scanner::gap)).
    Interrupted,
    /// Some byte of the frame was fed as not live (replayed output, or
    /// output while shutting down). Only frames that begin and end live
    /// count.
    NotLive,
    /// The frame does not match the grammar: a byte outside its character
    /// class, an empty or overlong verb, key or value, a field without `=`,
    /// an empty field, or no `;` after `5377`.
    Malformed,
    /// The verb is well-formed but not one this version defines.
    UnknownVerb,
    /// The verb travels the other way: a host-to-program verb read from the
    /// program's output, or a program-to-host verb read from the program's
    /// input. Never answer or act on it.
    WrongDirection,
    /// A frame from the host ended with `BEL`; the host must use `ESC \`.
    WrongTerminator,
    /// A key appears more than once in the frame.
    DuplicateKey,
    /// `v` names a version this implementation does not support. A host
    /// stays silent.
    UnsupportedVersion,
    /// A field the verb requires is absent; it holds the key.
    MissingField(&'static str),
    /// A known field's value is not allowed; it holds the key.
    InvalidValue(&'static str),
}

impl Error {
    /// The error's stable code, as used in the conformance vectors.
    pub const fn code(&self) -> &'static str {
        match self {
            Error::Overlong => "overlong",
            Error::Aborted => "aborted",
            Error::Interrupted => "interrupted",
            Error::NotLive => "not_live",
            Error::Malformed => "malformed",
            Error::UnknownVerb => "unknown_verb",
            Error::WrongDirection => "wrong_direction",
            Error::WrongTerminator => "wrong_terminator",
            Error::DuplicateKey => "duplicate_key",
            Error::UnsupportedVersion => "unsupported_version",
            Error::MissingField(_) => "missing_field",
            Error::InvalidValue(_) => "invalid_value",
        }
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Overlong => f.write_str("OSC 5377 frame longer than 1024 bytes"),
            Error::Aborted => f.write_str("OSC 5377 frame aborted before its terminator"),
            Error::Interrupted => f.write_str("OSC 5377 frame cut off by a gap in the stream"),
            Error::NotLive => f.write_str("OSC 5377 frame not wholly live"),
            Error::Malformed => f.write_str("malformed OSC 5377 frame"),
            Error::UnknownVerb => f.write_str("unknown OSC 5377 verb"),
            Error::WrongDirection => f.write_str("OSC 5377 verb from the wrong direction"),
            Error::WrongTerminator => f.write_str("OSC 5377 frame from the host ended with BEL"),
            Error::DuplicateKey => f.write_str("duplicate key in OSC 5377 frame"),
            Error::UnsupportedVersion => f.write_str("unsupported OSC 5377 version"),
            Error::MissingField(key) => write!(f, "OSC 5377 frame lacks `{key}`"),
            Error::InvalidValue(key) => write!(f, "invalid `{key}` in OSC 5377 frame"),
        }
    }
}

impl core::error::Error for Error {}

/// Why a message could not be encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncodeError {
    /// The message is one the parser would reject ([`Message::validate`]
    /// says why), so it is never written.
    ///
    /// [`Message::validate`]: crate::Message::validate
    Invalid(Error),
    /// The output buffer is too small; the frame needs `needed` bytes.
    BufferTooSmall {
        /// The bytes the frame needs.
        needed: usize,
    },
}

impl core::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            EncodeError::Invalid(e) => write!(f, "not a valid OSC 5377 message: {e}"),
            EncodeError::BufferTooSmall { needed } => {
                write!(f, "the OSC 5377 frame needs {needed} bytes")
            }
        }
    }
}

impl core::error::Error for EncodeError {}
