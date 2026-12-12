//! Why a workbook is refused: a typed error with a stable code. A refused file stays at the
//! kit's tier 0 (whole-file versions); nothing here is a guess at what the file meant.
//!
//! Messages name parts, elements and attributes, and never quote a cell's text.

use std::fmt;

use k2_mpc_opc::Decline;

/// Why a workbook can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum XlsxError {
    /// The package layer refused the zip or the package (its own code: `zip_overlap`,
    /// `doctype`, `encrypted`, ...).
    Package(Decline),
    /// The workbook holds macros: a macro-enabled main part, a macro sheet, or a
    /// `vbaProject.bin` part. Code `macros`.
    Macros,
    /// The package is not a workbook this pack reads: a template, the binary format, or
    /// another document type (`what`). Code `not_workbook`.
    NotWorkbook {
        /// Which: `template`, `binary`, `no_workbook`, `other`.
        what: &'static str,
    },
    /// The workbook is in the Strict conformance class (its namespaces or relationships).
    /// Code `strict`.
    Strict,
    /// The workbook breaks a rule of the format or of this reader's model (rows out of order,
    /// a shared string past the table's end, a repeated sheet ID...). Code `malformed`.
    Malformed {
        /// The part, as named in the package.
        part: String,
        /// What is wrong, in words.
        what: String,
    },
    /// An element or value this reader doesn't know (a cell type, a sheet state, a formula
    /// type). Code `unknown`.
    Unknown {
        /// The part, as named in the package.
        part: String,
        /// What was found.
        what: String,
    },
    /// Over one of [`crate::XlsxLimits`]. Code `over_limit`.
    OverLimit {
        /// Which limit.
        what: &'static str,
        /// Its value.
        limit: u64,
    },
}

impl XlsxError {
    /// The stable machine code.
    pub fn code(&self) -> &'static str {
        match self {
            XlsxError::Package(d) => d.code,
            XlsxError::Macros => "macros",
            XlsxError::NotWorkbook { .. } => "not_workbook",
            XlsxError::Strict => "strict",
            XlsxError::Malformed { .. } => "malformed",
            XlsxError::Unknown { .. } => "unknown",
            XlsxError::OverLimit { .. } => "over_limit",
        }
    }

    pub(crate) fn malformed(part: &str, what: impl Into<String>) -> Self {
        XlsxError::Malformed {
            part: part.to_owned(),
            what: what.into(),
        }
    }

    pub(crate) fn unknown(part: &str, what: impl Into<String>) -> Self {
        XlsxError::Unknown {
            part: part.to_owned(),
            what: what.into(),
        }
    }

    pub(crate) fn over(what: &'static str, limit: u64) -> Self {
        XlsxError::OverLimit { what, limit }
    }
}

impl From<Decline> for XlsxError {
    fn from(d: Decline) -> Self {
        XlsxError::Package(d)
    }
}

impl fmt::Display for XlsxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XlsxError::Package(d) => write!(f, "{d}"),
            XlsxError::Macros => f.write_str("the workbook holds macros (macros)"),
            XlsxError::NotWorkbook { what } => {
                write!(f, "not a workbook this pack reads: {what} (not_workbook)")
            }
            XlsxError::Strict => f.write_str("a Strict workbook (strict)"),
            XlsxError::Malformed { part, what } => write!(f, "{part}: {what} (malformed)"),
            XlsxError::Unknown { part, what } => write!(f, "{part}: unknown {what} (unknown)"),
            XlsxError::OverLimit { what, limit } => {
                write!(f, "over the limit of {limit} {what} (over_limit)")
            }
        }
    }
}

impl std::error::Error for XlsxError {}
