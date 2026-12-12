//! Reads xlsx workbooks: the file-type pack for spreadsheets in the multiplayer kit.
//!
//! - [`mod@read`]: one workbook version into the read model ([`model`]): sheets in order, rows and
//!   columns with stable keys ([`keys`]), cells with value, type, style index and formula,
//!   shared strings resolved, merged ranges, tables and defined names. Formulas stay text, with
//!   their references found and their R1C1 normal form computed ([`formula`]).
//! - [`XlsxPack`]: the kit's [`k2_mpc_base::session::BlobPack`] for these files. The kit keeps
//!   each version as one blob; the pack reads a version into the kit's structure index
//!   ([`index`]: workbook, sheets, row and column summaries, tables, defined names).
//! - [`carry()`]: the next version's rows and columns take the keys of the version before
//!   ([`mod@carry`]: aligned on content, so inserts, deletes, moves and sorts keep keys).
//! - [`live`]: a workbook as a live keyed doc on the kit's structured mode ([`live::XlsxLive`]):
//!   the store, formulas by keys, the view, the agent's verbs, and the file written back
//!   through the kit's carrier and its pairing.
//! - [`template`] and [`hooks`]: a new empty workbook (one empty sheet) for a host's document
//!   commands, written by the package layer's writer.
//! - The package goes through the shared package layer (`k2-mpc-opc`): a bounded zip reader that
//!   accepts only what it can write back byte for byte, and a writer that copies every untouched
//!   entry raw ([`read::passthrough`]).
//!
//! Everything here reads untrusted bytes, under [`XlsxLimits`]. Nothing panics on them: a
//! workbook this pack can't hold is a typed [`XlsxError`], and the file stays at the kit's
//! tier 0 (whole-file versions).
#![forbid(unsafe_code)]

pub mod addr;
pub mod align;
pub mod carry;
pub mod drawing;
pub mod emit;
mod error;
pub mod formula;
pub mod hooks;
pub mod index;
pub mod keys;
mod limits;
pub mod live;
pub mod merge;
pub mod model;
pub mod mutant;
pub mod notes;
pub mod pagebreak;
pub mod read;
pub mod shift;
pub mod shiftable;
pub mod template;
pub mod verbs;

pub use carry::carry;
pub use error::XlsxError;
pub use index::{index_xlsx, XlsxPack};
pub use limits::XlsxLimits;
pub use model::Workbook;
pub use read::{passthrough, read, read_with};
