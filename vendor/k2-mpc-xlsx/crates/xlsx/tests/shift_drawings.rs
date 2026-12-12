//! Rows and columns shift on a sheet with a drawing and a chart: its anchors move as a
//! spreadsheet app moves them where that is exact, its chart's series follow their cells, and
//! what can't move exactly is refused, by the file verbs and by the live verbs. The rows live
//! in `support/shift_rows.rs`.

mod support;

use support::shift_rows as r;

#[test]
fn insert_above_moves_drawings_and_charts() {
    r::row_insert_above_moves_drawings_and_charts().unwrap();
}

#[test]
fn inside_and_cut() {
    r::row_inside_and_cut().unwrap();
}

#[test]
fn drawing_sheet_can_shift() {
    r::row_drawing_sheet_can_shift().unwrap();
}

#[test]
fn live_refuses_a_cut() {
    r::row_live_refuses_a_cut().unwrap();
}
