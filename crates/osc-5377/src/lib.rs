#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

mod encode;
mod error;
mod grammar;
mod host;
mod limits;
mod message;
pub mod mux;
mod parse;
mod program;
mod scan;

pub use encode::{Encoded, MAX_ENCODED_LEN};
pub use error::{BufferTooSmall, Error};
pub use grammar::{
    MAX_BODY_LEN, MAX_FRAME_LEN, MAX_KEY_LEN, MAX_NONCE_LEN, MAX_VALUE_LEN, MAX_VERB_LEN,
};
pub use host::HostSession;
pub use limits::{
    NoticeQueue, RateLimit, PRESENCE_INTERVAL_MS, REPAINT_INTERVAL_MS, REPLIES_PER_SECOND,
};
pub use message::{
    AttachEvent, Direction, Features, Loss, Message, Nonce, PresenceReason, RepaintReason,
    Terminator,
};
pub use parse::{parse_body, parse_frame};
pub use program::{AttachedNotice, PresenceState, ProgramState, Verdict};
pub use scan::Scanner;

/// The OSC number: `5377`, KESS on a phone keypad.
pub const OSC_NUMBER: u16 = 5377;

/// The protocol version this crate speaks: 1. A frame with any other `v` is
/// rejected ([`Error::UnsupportedVersion`]).
pub const PROTOCOL_VERSION: u32 = 1;

/// How long a program waits for `capabilities` before it carries on without
/// OSC 5377, in milliseconds (the spec's recommended probe window).
pub const PROBE_WINDOW_MS: u64 = 200;
