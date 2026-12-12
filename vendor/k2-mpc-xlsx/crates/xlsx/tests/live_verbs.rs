//! The agent's verbs on a live workbook, through the kit's session: `cell set` (one event, one
//! register), the base, a stale A1 address (refused by the structure facet; a key address
//! lands), range ends and the mixed insert (a delete rewrites a dying range end in its own
//! change; a mixed insert waits for the write), each verb's ops and refusals, minting above
//! the mark, bounded reads and `sheet list`. The rows live in `support/live_rows.rs`.

mod support;

use support::live_rows as r;

#[test]
fn cell_set_one_event() {
    r::row_cell_set_one_event().unwrap();
}

#[test]
fn base_required() {
    r::row_base_required().unwrap();
}

#[test]
fn stale_a1_refused() {
    r::row_stale_a1_refused().unwrap();
}

#[test]
fn mix_and_endpoint() {
    r::row_mix_and_endpoint().unwrap();
}

#[test]
fn each_verb() {
    r::row_each_verb().unwrap();
}

#[test]
fn mint_above_mark() {
    r::row_mint_above_mark().unwrap();
}

#[test]
fn reads_bounded() {
    r::row_reads_bounded().unwrap();
}

#[test]
fn sheet_list() {
    r::row_sheet_list().unwrap();
}

#[test]
fn range_set() {
    r::row_range_set().unwrap();
}

#[test]
fn sheet_hide() {
    r::row_sheet_hide().unwrap();
}

#[test]
fn formula_value_marked() {
    r::row_formula_value_marked().unwrap();
}
