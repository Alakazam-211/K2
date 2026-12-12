//! Rows and columns shift on a sheet with comments, ignored errors, protected ranges, page
//! breaks and shapes linked to cells: each moves where the move is exact, a comment goes with
//! its cell, and the rest is refused, by the file verbs and the live verbs. The rows live in
//! `support/shift2_rows.rs`.

mod support;

use support::shift2_rows as r;

#[test]
fn insert_moves_comments_ranges_breaks_and_links() {
    r::row_insert_moves_comments_ranges_breaks_and_links().unwrap();
}

#[test]
fn delete_takes_the_comment() {
    r::row_delete_takes_the_comment().unwrap();
}

#[test]
fn threaded_comments() {
    r::row_threaded_comments().unwrap();
}

#[test]
fn refusals() {
    r::row_refusals().unwrap();
}

#[test]
fn no_blockers() {
    r::row_no_blockers().unwrap();
}

#[test]
fn live_refusals() {
    r::row_live_refusals().unwrap();
}
