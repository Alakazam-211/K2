//! Writing a live workbook back through its carrier and the pairing, and taking an outside save
//! in: edits, a row insert and a formula written at their places (and a second write after the
//! first); the mix rule lifted by a flush; a pairing that doesn't fit refused; an app's save on
//! a clean doc, and on unwritten changes (both kept); the carrier row (byte for byte). The rows
//! live in `support/splice_rows.rs`.

mod support;

use support::splice_rows as r;

#[test]
fn writes_back() {
    r::row_writes_back().unwrap();
}

#[test]
fn flush_unblocks_the_mix() {
    r::row_flush_unblocks_the_mix().unwrap();
}

#[test]
fn pairing_mismatch() {
    r::row_pairing_mismatch().unwrap();
}

#[test]
fn outside_save() {
    r::row_outside_save().unwrap();
}

#[test]
fn outside_save_keeps_both() {
    r::row_outside_save_keeps_both().unwrap();
}

#[test]
fn carrier_judge() {
    r::row_carrier_judge().unwrap();
}
