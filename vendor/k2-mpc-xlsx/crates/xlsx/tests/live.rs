//! The live store, on the kit's session: a workbook opens as a live keyed doc with keys from
//! `sheetId`, minted row and column keys and gaps that give every row its number back; formulas
//! keyed, with escapes and whole rows and columns round tripping and a row insert leaving every
//! stored formula alone; the declines at their edges; addresses; the kit's view index and a
//! keyed watch's change frame. The rows live in `support/live_rows.rs`, so the planted faults
//! in `tests/mutants.rs` run the same ones.

mod support;

use support::live_rows as r;

#[test]
fn opens_live() {
    r::row_opens_live().unwrap();
}

#[test]
fn positions_from_gaps() {
    r::row_positions_from_gaps().unwrap();
}

#[test]
fn formula_escapes() {
    r::row_formula_escapes().unwrap();
}

#[test]
fn whole_rows_and_cols() {
    r::row_whole_rows_and_cols().unwrap();
}

#[test]
fn declines() {
    r::row_declines().unwrap();
}

#[test]
fn addresses_round_trip() {
    r::row_addresses_round_trip().unwrap();
}

#[test]
fn view_and_watch() {
    r::row_view_and_watch().unwrap();
}

#[test]
fn tokens_parse() {
    r::row_tokens_parse().unwrap();
}
