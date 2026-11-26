//! The mutant list holds together: it loads, its three parts add up to the whole of it with no
//! overlap, no two rows share a name, every row is run by exactly one step of the plan, and it
//! holds at least as many rows as when the sweep was first written in Rust.

use k2_mpc_board_sweep::{list, plan};

/// The rows the list holds at least: a list cut short fails rather than passes.
const FLOOR: usize = 998;

#[test]
fn the_list_holds_together() {
    let list = list::List::load(&list::default_path()).expect("check: the list loads");
    let parts = list.parts_line();
    let rows = list.all().len();
    let shown = parts.clone().unwrap_or_else(|e| e);
    println!("mutant list: {rows} rows; {shown}");
    assert!(parts.is_ok(), "{parts:?}");
    assert!(!list.names_shared(), "two mutants share a name");
    let unrouted = plan::unrouted(&list);
    assert!(
        unrouted.is_empty(),
        "rows no step of the plan runs, or two do: {unrouted:?}"
    );
    assert!(
        rows >= FLOOR,
        "the list holds {rows} rows, under its floor of {FLOOR}"
    );
}
