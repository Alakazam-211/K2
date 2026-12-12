//! The mutants (`--features mutants`): each plants one bug in the aligner, the merge, the
//! emitter, the verbs or the pack, and the leg written for it must pass without it and fail
//! under it. A mutant no leg catches fails the run, so the rows above are shown to be able to
//! fail.
#![cfg(feature = "mutants")]

mod support;

use k2_mpc_base::session::{BlobMerge, BlobPack};
use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::merge::{merge3, merge3_with, Origin, Outcome};
use k2_mpc_xlsx::model::Value;
use k2_mpc_xlsx::mutant;
use k2_mpc_xlsx::verbs::{apply, read_verb, version_of, CellValue, Edit, ReadVerb};
use k2_mpc_xlsx::{carry, read, XlsxLimits, XlsxPack};
use support::empty_rows;
use support::live_rows;
use support::matrix::{base, make, Op, Who};
use support::shift2_rows;
use support::shift_rows;
use support::splice_rows;
use support::*;

type Leg = fn() -> Result<(), String>;

fn l() -> XlsxLimits {
    XlsxLimits::default()
}

fn run(b: &[u8], e: Edit) -> Result<Vec<u8>, String> {
    apply(b, &version_of(b), &e, &l()).map_err(|x| x.to_string())
}

/// A row edited beside an insert keeps its key (it pairs by what it still shares).
fn leg_edited_row_keeps_key() -> Result<(), String> {
    let r =
        |n: u32, a: &str, b: &str| row(n, &[inline(&format!("A{n}"), a), num(&format!("B{n}"), b)]);
    let p = [r(1, "a", "1"), r(2, "b", "2"), r(3, "c", "3")].concat();
    let n = [
        r(1, "a", "1"),
        r(2, "zz", "8"),
        r(3, "b", "20"),
        r(4, "c", "3"),
    ]
    .concat();
    let p = read(&Book::one(&p).bytes()).map_err(|e| e.to_string())?;
    let mut n = read(&Book::one(&n).bytes()).map_err(|e| e.to_string())?;
    carry(&p, &mut n);
    let (was, now) = (
        p.sheets[0].row_key(2).cloned(),
        n.sheets[0].row_key(3).cloned(),
    );
    (was == now)
        .then_some(())
        .ok_or_else(|| format!("b was {was:?}, is {now:?}"))
}

/// The same cell changed on both sides: the person's stays, the agent's is held.
fn leg_person_wins() -> Result<(), String> {
    let (o, t) = (make(Op::V2, Who::Agent), make(Op::V2, Who::Person));
    match merge3_with(&base(), &o, &t, Origin::Verbs, &l()) {
        Outcome::Merged(m) if m.conflicts.len() == 1 => {
            let wb = read(&m.bytes).map_err(|e| e.to_string())?;
            let v = wb.sheets[0]
                .cell(CellRef { row: 2, col: 2 })
                .map(|c| c.value.clone());
            (v == Some(Value::Number("2222".into())))
                .then_some(())
                .ok_or_else(|| format!("B2 is {v:?}"))
        }
        other => Err(format!("{other:?}").chars().take(200).collect()),
    }
}

/// An insert moves the references into the sheet.
fn leg_refs_follow() -> Result<(), String> {
    let out = run(
        &base(),
        Edit::InsertRows {
            sheet: "Data".into(),
            at: 2,
            n: 1,
        },
    )?;
    let wb = read(&out).map_err(|e| e.to_string())?;
    let f = wb.sheets[1]
        .cell(CellRef { row: 1, col: 1 })
        .and_then(|c| c.formula.clone());
    match f {
        Some(f) if f.text == "SUM(Data!B1:B5)" => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

/// A write into a shared group unshares it: the other members keep their text.
fn leg_unshare() -> Result<(), String> {
    let data = [
        row(1, &[num("A1", "1")]),
        "<row r=\"2\"><c r=\"A2\"><v>2</v></c><c r=\"B2\"><f t=\"shared\" ref=\"B2:B3\" si=\"0\">A1*2</f><v>2</v></c></row>".to_owned(),
        "<row r=\"3\"><c r=\"B3\"><f t=\"shared\" si=\"0\"/><v>4</v></c></row>".to_owned(),
    ]
    .concat();
    let b = Book::one(&data).bytes();
    let out = run(
        &b,
        Edit::SetValue {
            sheet: "Sheet1".into(),
            cell: "B2".into(),
            value: CellValue::Number("9".into()),
        },
    )?;
    let wb = read(&out).map_err(|e| e.to_string())?;
    let f = wb.sheets[0]
        .cell(CellRef { row: 3, col: 2 })
        .and_then(|c| c.formula.clone());
    match f {
        Some(f) if f.text == "A2*2" => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

/// A verb on a moved file is refused.
fn leg_version_check() -> Result<(), String> {
    let b = base();
    let e = Edit::AddSheet { name: "X".into() };
    match apply(&b, &version_of(b"older"), &e, &l()) {
        Err(x) if x.code() == "stale" => Ok(()),
        other => Err(format!("{:?}", other.map(|v| v.len()))),
    }
}

/// A write sets full recalculation.
fn leg_recalc() -> Result<(), String> {
    let out = run(
        &base(),
        Edit::SetValue {
            sheet: "Data".into(),
            cell: "B1".into(),
            value: CellValue::Number("5".into()),
        },
    )?;
    let p = OpcPackage::open(&out, &l().package).map_err(|e| e.to_string())?;
    let w = String::from_utf8_lossy(p.content("xl/workbook.xml").unwrap_or_default()).into_owned();
    w.contains("fullCalcOnLoad=\"1\"")
        .then_some(())
        .ok_or_else(|| "no fullCalcOnLoad".into())
}

/// Both saves inserting rows in one stretch (differently) is a whole-file conflict.
fn leg_layout_check() -> Result<(), String> {
    let b = base();
    let ins = |n: u32| {
        run(
            &b,
            Edit::InsertRows {
                sheet: "Data".into(),
                at: 3,
                n,
            },
        )
    };
    let (o, t) = (ins(1)?, ins(2)?);
    match merge3(&base(), &o, &t, &l()) {
        Outcome::Conflict(_) => Ok(()),
        other => Err(format!("{other:?}").chars().take(120).collect()),
    }
}

/// A whole-file write and a save changing one row (different cells) keep both.
fn leg_whole_rows() -> Result<(), String> {
    let (o, t) = (make(Op::V2, Who::Agent), make(Op::F, Who::Person));
    match merge3(&base(), &o, &t, &l()) {
        Outcome::Conflict(_) => Ok(()),
        other => Err(format!("{other:?}").chars().take(120).collect()),
    }
}

/// An agent's cell in one of equal rows, the person adding another equal row: keep both.
fn leg_equal_rows() -> Result<(), String> {
    let book = |rows: &[(u32, &str)], calc: u32| {
        let data: String = rows
            .iter()
            .map(|(n, a)| {
                row(
                    *n,
                    &[inline(&format!("A{n}"), a), num(&format!("B{n}"), "1")],
                )
            })
            .collect();
        let calc = row(1, &[fcell("A1", &format!("Data!B{calc}"), "1")]);
        Book::new(vec![
            SheetSpec::new("Data", 1, &data),
            SheetSpec::new("Calc", 2, &calc),
        ])
        .bytes()
    };
    let b = book(&[(1, "a"), (2, "x"), (3, "x"), (4, "d")], 3);
    let t = book(&[(1, "a"), (2, "x"), (3, "x"), (4, "x"), (5, "d")], 4);
    let o = run(
        &b,
        Edit::SetValue {
            sheet: "Data".into(),
            cell: "B3".into(),
            value: CellValue::Number("9".into()),
        },
    )?;
    match merge3_with(&b, &o, &t, Origin::Verbs, &l()) {
        Outcome::Conflict(_) => Ok(()),
        other => Err(format!("{other:?}").chars().take(120).collect()),
    }
}

/// A read verb past its bound is refused.
fn leg_read_bound() -> Result<(), String> {
    let lim = XlsxLimits {
        max_read_cells: 7,
        ..l()
    };
    let v = ReadVerb::Rows {
        sheet: "Data".into(),
        first: 1,
        last: 4,
    };
    match read_verb(&base(), &v, &lim) {
        Err(e) if e.code() == "over_read_limit" => Ok(()),
        other => Err(format!("{:?}", other.map(|r| r.cell_count()))),
    }
}

/// The pack's stale guard: the kit wrote W1, W2 is pending, and a save made before W1
/// arrives; a merge from W1 would drop W1's change, so the pack keeps both.
fn leg_stale_guard() -> Result<(), String> {
    let w1 = make(Op::V2, Who::Agent);
    let w2 = run(&w1, support::matrix::edit(Op::V3, Who::Agent))?;
    let t = make(Op::T1, Who::Person);
    match XlsxPack.merge3_bytes(&w1, &w2, &t) {
        BlobMerge::Conflict => Ok(()),
        other => Err(format!("{:?}", matches!(other, BlobMerge::Merged(_)))),
    }
}

/// The file read marks a formula's cached value stale after a write.
fn leg_file_read_stale_mark() -> Result<(), String> {
    let b = support::live::sample();
    let w = run(
        &b,
        Edit::SetValue {
            sheet: "Data".into(),
            cell: "B6".into(),
            value: CellValue::Number("7".into()),
        },
    )?;
    let v = ReadVerb::Cells {
        sheet: "Data".into(),
        range: "C6".into(),
    };
    let r = read_verb(&w, &v, &l()).map_err(|e| e.to_string())?;
    let c = &r.rows.first().ok_or("no row")?.cells[0];
    (c.cached && c.stale)
        .then_some(())
        .ok_or_else(|| format!("C6 after B6 changed: {c:?}"))
}

/// The stale mark dropped (`StaleMarkDropped`), planted alone: the live read's row and the file
/// read's leg each pass without it and fail under it.
#[test]
fn stale_mark_plant_alone() {
    live_rows::row_formula_value_marked().expect("the live row passes with no mutant");
    leg_file_read_stale_mark().expect("the file read's leg passes with no mutant");
    let live = mutant::with("StaleMarkDropped", live_rows::row_formula_value_marked);
    let file = mutant::with("StaleMarkDropped", leg_file_read_stale_mark);
    for (what, got) in [("live read", &live), ("file read", &file)] {
        match got {
            Err(e) => println!("plant StaleMarkDropped / {what}: caught: {e}"),
            Ok(()) => println!("plant StaleMarkDropped / {what}: NOT CAUGHT"),
        }
    }
    assert!(
        live.is_err() && file.is_err(),
        "StaleMarkDropped not caught"
    );
}

#[test]
fn every_mutant_is_caught_by_its_leg() {
    let rows: &[(&str, Leg)] = &[
        ("xlsx_no_similarity", leg_edited_row_keeps_key),
        ("xlsx_last_writer_wins", leg_person_wins),
        ("xlsx_refs_stay", leg_refs_follow),
        ("xlsx_no_unshare", leg_unshare),
        ("xlsx_no_version_check", leg_version_check),
        ("xlsx_no_recalc", leg_recalc),
        ("xlsx_no_layout_check", leg_layout_check),
        ("xlsx_no_stale_guard", leg_stale_guard),
        ("xlsx_cells_for_whole_writes", leg_whole_rows),
        ("xlsx_guess_equal_rows", leg_equal_rows),
        ("xlsx_no_read_bound", leg_read_bound),
        // the live store and its verbs (support/live_rows.rs)
        ("GapLost", live_rows::row_positions_from_gaps),
        ("KeyReused", live_rows::row_mint_above_mark),
        ("ReadUnbounded", live_rows::row_reads_bounded),
        ("KeySyntaxUnescaped", live_rows::row_formula_escapes),
        ("A1ResolvedLive", live_rows::row_stale_a1_refused),
        ("EndpointLeftDangling", live_rows::row_mix_and_endpoint),
        ("MixUnrefused", live_rows::row_mix_and_endpoint),
        ("RangeSetUnbounded", live_rows::row_range_set),
        ("StaleMarkDropped", live_rows::row_formula_value_marked),
        (
            "AnchorsStay",
            shift_rows::row_insert_above_moves_drawings_and_charts,
        ),
        (
            "ChartRefsStay",
            shift_rows::row_insert_above_moves_drawings_and_charts,
        ),
        ("DrawingCutUnrefused", shift_rows::row_live_refuses_a_cut),
        (
            "NotesStay",
            shift2_rows::row_insert_moves_comments_ranges_breaks_and_links,
        ),
        ("CommentOrphaned", shift2_rows::row_delete_takes_the_comment),
        (
            "IgnoredErrorsStay",
            shift2_rows::row_insert_moves_comments_ranges_breaks_and_links,
        ),
        (
            "ProtectedRangesStay",
            shift2_rows::row_insert_moves_comments_ranges_breaks_and_links,
        ),
        (
            "BreaksStay",
            shift2_rows::row_insert_moves_comments_ranges_breaks_and_links,
        ),
        (
            "TextlinkStays",
            shift2_rows::row_insert_moves_comments_ranges_breaks_and_links,
        ),
        ("NoteCutUnrefused", shift2_rows::row_live_refusals),
        ("BreakCutUnrefused", shift2_rows::row_live_refusals),
        ("JournalSkipped", splice_rows::row_writes_back),
        ("PairingUnchecked", splice_rows::row_pairing_mismatch),
        // the empty workbook for a host's document commands
        ("EmptyBookNoSheet", empty_rows::row_reads_back),
        ("EmptyBookCellWritten", empty_rows::row_reads_back),
        ("EmptyDocAnyOption", empty_rows::row_refusals),
    ];
    let mut missed = Vec::new();
    for (name, leg) in rows {
        if let Err(e) = leg() {
            panic!("{name}: its leg fails with no mutant: {e}");
        }
        let caught = mutant::with(name, leg).is_err();
        println!("{name} / {}", if caught { "caught" } else { "NOT CAUGHT" });
        if !caught {
            missed.push(*name);
        }
    }
    println!(
        "mutants: {} rows, every mutant caught: {}",
        rows.len(),
        missed.is_empty()
    );
    assert!(missed.is_empty(), "not caught: {missed:?}");
}

/// Each empty-workbook plant alone: its row passes without it, and fails under it at the row's
/// own check named here (not at an earlier step).
fn empty_doc_plant(name: &'static str, leg: Leg, check: &str) {
    if let Err(e) = leg() {
        panic!("{name}: the row fails with no mutant: {e}");
    }
    match mutant::with(name, leg) {
        Err(why) => {
            println!("mutant {name}: caught ({why})");
            assert!(
                why.contains(check),
                "{name}: caught, but not at the check {check:?}: {why}"
            );
        }
        Ok(()) => panic!("{name}: NOT CAUGHT"),
    }
}

#[test]
fn empty_book_no_sheet() {
    empty_doc_plant(
        "EmptyBookNoSheet",
        empty_rows::row_reads_back,
        "empty_doc_reads_back: Sheet1: 0 sheets, want 1",
    );
}

#[test]
fn empty_book_cell_written() {
    empty_doc_plant(
        "EmptyBookCellWritten",
        empty_rows::row_reads_back,
        "empty_doc_reads_back: Sheet1: 1 cells in 1 rows, want none",
    );
}

#[test]
fn empty_doc_any_option() {
    empty_doc_plant(
        "EmptyDocAnyOption",
        empty_rows::row_refusals,
        "empty_doc_refusals: \"xlsx\" [(\"sheets\", \"A\")]: ok, want unknown_option",
    );
}
