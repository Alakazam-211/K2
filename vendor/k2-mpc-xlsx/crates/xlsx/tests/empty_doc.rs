//! A new empty workbook for a host's document commands (`hooks::empty_doc`): it reads back
//! through this pack's reader, index and verbs as one empty sheet, the same inputs give the same
//! bytes, and its refusals are as stated. The rows live in `support/empty_rows.rs` (the mutants
//! run them too).

mod support;

use support::empty_rows as r;

#[test]
fn empty_doc_reads_back() {
    r::row_reads_back().unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn empty_doc_refusals() {
    r::row_refusals().unwrap_or_else(|e| panic!("{e}"));
}
