//! The pack's hooks for a host's document commands: a new empty workbook ([`empty_doc`]). A
//! plain function of its inputs: no I/O, no clock, no randomness, so the same inputs give the
//! same bytes. It refuses with a [`HookError`] of one of three kinds: a bad request
//! ([`HookError::Bad`], with a stable snake-case code), bytes that don't read
//! ([`HookError::Unreadable`]), or what the pack doesn't do ([`HookError::Unsupported`]).

use std::collections::BTreeMap;

use crate::mutant;
use crate::template::{self, DEFAULT_SHEET};

/// Why a hook refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// The request can't be met as asked: `code` is stable snake case (`unknown_option`,
    /// `bad_sheet_name`, …), `message` says why and what to do.
    Bad { code: String, message: String },
    /// The bytes don't read as a workbook.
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
pub const EMPTY_DOC_OPTIONS: [&str; 1] = ["sheet"];

/// A new, empty workbook for a file of extension `ext` named `name` (the name isn't written
/// into it), with `opts` from the host's `--opt k=v`:
/// - `sheet`: the one sheet's name (default `Sheet1`): 1 to 31 characters, none of
///   `: \ / ? * [ ]`, not starting or ending with `'`, as `sheet add` takes it.
///
/// The workbook is [`template::empty_workbook`]'s: one empty worksheet and a styles part with
/// the default cell format. Refuses an extension other than `xlsx` (unsupported; any case is
/// `xlsx`), a key it doesn't know (`unknown_option`), and a sheet name the format doesn't allow
/// (`bad_sheet_name`).
pub fn empty_doc(
    ext: &str,
    name: &str,
    opts: &BTreeMap<String, String>,
) -> Result<Vec<u8>, HookError> {
    let _ = name;
    if !ext.eq_ignore_ascii_case("xlsx") {
        return Err(HookError::Unsupported {
            message: format!("the xlsx pack makes .xlsx files, not .{ext}"),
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
    let sheet = opts.get("sheet").map_or(DEFAULT_SHEET, String::as_str);
    if !template::sheet_name_allowed(sheet) {
        return Err(HookError::bad(
            "bad_sheet_name",
            format!(
                "{sheet:?} isn't a sheet name the format allows: 1 to 31 characters, none of \
                 : \\ / ? * [ ], not starting or ending with '"
            ),
        ));
    }
    template::empty_workbook(sheet).map_err(|d| HookError::Bad {
        code: "write_failed".to_owned(),
        message: format!("the empty workbook couldn't be written: {d}"),
    })
}
