//! The pack's hooks for a host's document commands: a new empty deck ([`empty_doc`]). A plain
//! function of its inputs: no I/O, no clock, no randomness, so the same inputs give the same
//! bytes. It refuses with a [`HookError`] of one of three kinds: a bad request
//! ([`HookError::Bad`], with a stable snake-case code), bytes that don't read
//! ([`HookError::Unreadable`]), or what the pack doesn't do ([`HookError::Unsupported`]).

use std::collections::BTreeMap;

use crate::mutant;
use crate::template::{self, SlideSize};

/// Why a hook refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// The request can't be met as asked: `code` is stable snake case (`unknown_option`,
    /// `bad_size`, …), `message` says why and what to do.
    Bad { code: String, message: String },
    /// The bytes don't read as a deck.
    Unreadable { message: String },
    /// The pack doesn't do this (another file type).
    Unsupported { message: String },
}

impl HookError {
    fn bad(code: &str, message: impl Into<String>) -> HookError {
        HookError::Bad {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

/// The options [`empty_doc`] takes.
pub const EMPTY_DOC_OPTIONS: [&str; 1] = ["size"];

/// A new, empty deck for a file of extension `ext` named `name` (the name isn't written into
/// it), with `opts` from the host's `--opt k=v`:
/// - `size`: the slide size, `16:9` (default) or `4:3`.
///
/// The deck is [`template::empty_deck`]'s: one blank slide on one master with one layout
/// (`Blank`) and a theme. Refuses an extension other than `pptx` (unsupported; any case is
/// `pptx`), a key it doesn't know (`unknown_option`), and a size it doesn't know (`bad_size`).
pub fn empty_doc(
    ext: &str,
    name: &str,
    opts: &BTreeMap<String, String>,
) -> Result<Vec<u8>, HookError> {
    let _ = name;
    if !ext.eq_ignore_ascii_case("pptx") {
        return Err(HookError::Unsupported {
            message: format!("the pptx pack makes .pptx files, not .{ext}"),
        });
    }
    if let Some(k) = opts
        .keys()
        .find(|k| !EMPTY_DOC_OPTIONS.contains(&k.as_str()))
        .filter(|_| !mutant::active("EmptyDocAnyOption"))
    {
        return Err(HookError::bad(
            "unknown_option",
            format!(
                "no option {k:?}; the options are {}",
                EMPTY_DOC_OPTIONS.join(", ")
            ),
        ));
    }
    let size = match opts.get("size") {
        None => SlideSize::Wide,
        Some(w) => SlideSize::from_word(w).ok_or_else(|| {
            HookError::bad(
                "bad_size",
                format!("size {w:?} isn't one this pack makes: 16:9 or 4:3"),
            )
        })?,
    };
    template::empty_deck(size).map_err(|d| HookError::Bad {
        code: "write_failed".to_owned(),
        message: format!("the empty deck couldn't be written: {d}"),
    })
}
