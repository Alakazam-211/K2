//! The reader's refusals: each with a stable id (`DWG-E…`), a name (snake case), a suggested
//! exit status, where in the file, why and what to do next. A refusal's message never quotes
//! file content. The ids and their meanings are part of this crate's API: an id is never reused
//! for another meaning.

use std::fmt;

/// What was refused: its stable id, its name (snake case) and a suggested process exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Code {
    pub id: &'static str,
    pub name: &'static str,
    pub exit: u8,
}

/// A refusal: its code, where in the file (for a reading refusal), why, and what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DwgError {
    pub code: Code,
    /// The byte offset the refusal is about, for a reading refusal.
    pub offset: Option<u64>,
    /// Why, in words; never file content.
    pub why: String,
    /// What to do next.
    pub next: String,
}

impl DwgError {
    /// A refusal with `code`, why and what to do next, about no byte in particular.
    pub fn new(code: Code, why: impl Into<String>, next: impl Into<String>) -> Self {
        DwgError {
            code,
            offset: None,
            why: why.into(),
            next: next.into(),
        }
    }

    /// The same refusal, about byte `offset`.
    pub fn at(mut self, offset: usize) -> Self {
        self.offset = Some(offset as u64);
        self
    }

    /// One line: id, name, offset and why.
    pub fn summary(&self) -> String {
        match self.offset {
            Some(o) => format!(
                "{} {} at byte {o}: {}",
                self.code.id, self.code.name, self.why
            ),
            None => format!("{} {}: {}", self.code.id, self.code.name, self.why),
        }
    }
}

impl fmt::Display for DwgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.summary())
    }
}

impl std::error::Error for DwgError {}

/// A read ran past the end of its bytes: the file is cut short or damaged (exit 2).
pub const TRUNCATED: Code = Code {
    id: "DWG-E002",
    name: "truncated",
    exit: 2,
};

/// A value no writer makes: a code with no meaning, a handle longer than 8 bytes, a modular
/// number longer than its type (exit 2).
pub const BAD_VALUE: Code = Code {
    id: "DWG-E003",
    name: "bad_value",
    exit: 2,
};

/// A compressed stream that can't be decompressed: an opcode out of place, a match reaching
/// before the start of the page (exit 2).
pub const BAD_STREAM: Code = Code {
    id: "DWG-E004",
    name: "bad_stream",
    exit: 2,
};

/// Over a reader limit ([`crate::Limits`]), or a page decompressing past its declared size
/// (exit 2).
pub const OVER_BOUND: Code = Code {
    id: "DWG-E005",
    name: "over_bound",
    exit: 2,
};

/// The container doesn't hold together: a header id or CRC, a page's type or checksum, a map
/// entry naming a page that isn't there, the header's two copies differing (exit 2).
pub const BAD_CONTAINER: Code = Code {
    id: "DWG-E006",
    name: "bad_container",
    exit: 2,
};

/// An encrypted or password-protected drawing: refused, never read (exit 2).
pub const ENCRYPTED: Code = Code {
    id: "DWG-E007",
    name: "encrypted",
    exit: 2,
};

/// A DWG version outside the 2004 to 2018 family (exit 2).
pub const UNSUPPORTED_VERSION: Code = Code {
    id: "DWG-E008",
    name: "unsupported_version",
    exit: 2,
};

/// Not a DWG file: no version stamp (exit 2).
pub const NOT_DWG: Code = Code {
    id: "DWG-E009",
    name: "not_dwg",
    exit: 2,
};

/// A section the read asks for is not in the file's section map (exit 4).
pub const SECTION_MISSING: Code = Code {
    id: "DWG-E010",
    name: "section_missing",
    exit: 4,
};

/// Every code the reader can refuse with.
pub const ALL: [Code; 9] = [
    TRUNCATED,
    BAD_VALUE,
    BAD_STREAM,
    OVER_BOUND,
    BAD_CONTAINER,
    ENCRYPTED,
    UNSUPPORTED_VERSION,
    NOT_DWG,
    SECTION_MISSING,
];
