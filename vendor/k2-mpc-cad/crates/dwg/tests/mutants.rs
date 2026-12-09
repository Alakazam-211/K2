//! The planted bugs in the mapping onto the drawing model (`--features mutants`): each plants
//! one bug in `drawing`, and the row written for it must pass without it and fail under it. A
//! plant no row catches fails the run. One plant at a time, each named in the output with what
//! stopped it. The reader's own plants are the format reader's (`crates/dwg-format`).
#![cfg(feature = "mutants")]

#[path = "drawing.rs"]
mod drawing;

use k2_mpc_dwg::mutant;

type Row = fn();

const PLANTS: &[(&str, Row)] = &[
    ("FrameVertexKept", drawing::polyline_geometry),
    ("DstyleCodesSwapped", drawing::leader_style_overrides),
    ("LeftOutUncounted", drawing::left_out_entries_counted),
    ("RadiansKept", drawing::geometry_for_the_model),
    ("RepeatedNamesKept", drawing::repeated_block_names_numbered),
    ("BlockRepTagIgnored", drawing::dynamic_block_named),
    ("AnnotativeEedIgnored", drawing::block_annotative_mark),
    ("AttdefsUnread", drawing::attdef_infos),
];

/// A plant's row under the plant: `Err` with what stopped it.
fn under(name: &'static str, row: Row) -> Result<(), String> {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mutant::with(name, row)));
    match r {
        Ok(()) => Ok(()),
        Err(p) => Err(p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .map(|m| m.lines().next().unwrap_or("").chars().take(200).collect())
            .unwrap_or_else(|| "a check stopped it".to_owned())),
    }
}

#[test]
fn every_plant_is_caught_by_its_row() {
    let mut missed = Vec::new();
    for (name, row) in PLANTS {
        // without the plant the row passes
        row();
        match under(name, *row) {
            Ok(()) => missed.push(*name),
            Err(why) => println!("plant {name}: caught: {why}"),
        }
    }
    println!(
        "plants: {} of {} caught",
        PLANTS.len() - missed.len(),
        PLANTS.len()
    );
    assert!(missed.is_empty(), "plants no row caught: {missed:?}");
}
