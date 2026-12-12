//! The three-way merge by row, with cells per row: both sides' changes land, a clash keeps the
//! person's in the file and holds the agent's, a row the person moved or deleted is found by
//! its key, the agent's formulas are written in the person's coordinates, and the rest of the
//! person's file keeps its bytes.

mod support;

use k2_mpc_base::session::{BlobMerge, BlobPack};
use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::merge::{merge3, merge3_with, ConflictWhy, Merged, Origin, Outcome};
use k2_mpc_xlsx::model::{Value, Workbook};
use k2_mpc_xlsx::verbs::{apply, version_of, CellValue, Edit};
use k2_mpc_xlsx::{read, XlsxLimits, XlsxPack};
use support::*;

/// A sheet `Data` (id 1) with `rows` (row, A text, B number), and a formula sheet `Calc`.
fn book_of(rows: &[(u32, &str, &str)], calc: &str) -> Vec<u8> {
    let data: String = rows
        .iter()
        .map(|(r, a, b)| row(*r, &[inline(&format!("A{r}"), a), num(&format!("B{r}"), b)]))
        .collect();
    let mut b = Book::new(vec![
        SheetSpec::new("Data", 1, &data),
        SheetSpec::new("Calc", 2, calc),
    ]);
    b.calc_chain = true;
    b.bytes()
}

const ROWS: &[(u32, &str, &str)] = &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "d", "4")];

fn base() -> Vec<u8> {
    book_of(ROWS, "")
}

/// The merge, ours a whole-file write (whole rows).
fn merged(b: &[u8], o: &[u8], t: &[u8]) -> Merged {
    match merge3(b, o, t, &XlsxLimits::default()) {
        Outcome::Merged(m) => m,
        other => panic!("not merged: {other:?}"),
    }
}

/// The merge, ours made through the verbs (cell by cell).
fn merged_verbs(b: &[u8], o: &[u8], t: &[u8]) -> Merged {
    match merge3_with(b, o, t, Origin::Verbs, &XlsxLimits::default()) {
        Outcome::Merged(m) => m,
        other => panic!("not merged: {other:?}"),
    }
}

fn wb(bytes: &[u8]) -> Workbook {
    read(bytes).expect("the result reads")
}

fn at(wb: &Workbook, sheet: usize, a: &str) -> Option<Value> {
    wb.sheets[sheet]
        .cell(CellRef::parse(a).unwrap())
        .map(|c| c.value.clone())
}

fn n(v: &str) -> Option<Value> {
    Some(Value::Number(v.into()))
}

fn text_of(v: Option<Value>) -> Option<String> {
    match v {
        Some(Value::Text { text, .. }) => Some(text),
        _ => None,
    }
}

#[test]
fn changes_to_different_cells_both_land() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    let m = merged(&b, &o, &t);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = wb(&m.bytes);
    assert_eq!(at(&r, 0, "B2"), n("20"), "the agent's");
    assert_eq!(
        text_of(at(&r, 0, "A4")).as_deref(),
        Some("dd"),
        "the person's"
    );
}

#[test]
fn the_same_cell_changed_twice_keeps_the_persons_and_holds_the_agents() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "21"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    // restated by the ruling "whole-file writes merge whole units; finer merging only through
    // targeted verbs": the held cell is the verbs' grain (ours a cell verb); as a whole-file
    // write, the row both changed keeps both
    assert!(matches!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        Outcome::Conflict(_)
    ));
    let m = merged_verbs(&b, &o, &t);
    assert_eq!(at(&wb(&m.bytes), 0, "B2"), n("21"), "the person's stays");
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    assert_eq!(c.why, ConflictWhy::BothChanged);
    assert_eq!(c.address, "@sheet:1/row:r2/col:c2");
    assert_eq!(c.cell, "Data!B2");
    assert_eq!(
        (c.base.as_deref(), c.person.as_deref(), c.agent.as_deref()),
        (Some("2"), Some("21"), Some("20"))
    );
    // stable: the same clash has the same id
    assert_eq!(merged_verbs(&b, &o, &t).conflicts[0].id, c.id);
    // the same change on both sides is no clash
    assert!(merged(&b, &o, &o.clone()).conflicts.is_empty());
}

#[test]
fn an_agent_cell_lands_where_the_persons_inserted_rows_moved_it() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "30"), (4, "d", "4")],
        "",
    );
    let t = book_of(
        &[
            (1, "a", "1"),
            (2, "new1", "0"),
            (3, "new2", "0"),
            (4, "b", "2"),
            (5, "c", "3"),
            (6, "d", "4"),
        ],
        "",
    );
    let m = merged(&b, &o, &t);
    assert!(m.conflicts.is_empty());
    let r = wb(&m.bytes);
    assert_eq!(at(&r, 0, "B5"), n("30"), "c moved from row 3 to row 5");
    assert_eq!(at(&r, 0, "B3"), n("0"), "the person's new row is untouched");
}

#[test]
fn a_change_to_a_row_the_person_deleted_is_held() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "30"), (4, "d", "4")],
        "",
    );
    let t = book_of(&[(1, "a", "1"), (2, "b", "2"), (3, "d", "4")], "");
    let m = merged(&b, &o, &t);
    assert_eq!(
        m.bytes, t,
        "nothing else changed: the person's file, byte for byte"
    );
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].why, ConflictWhy::PersonDeleted);
    assert_eq!(m.conflicts[0].cell, "Data!B3");
    assert_eq!(m.conflicts[0].agent.as_deref(), Some("30"));
}

#[test]
fn an_agent_formula_is_written_in_the_persons_coordinates() {
    let b = base();
    let o = book_of(
        ROWS,
        &row(1, &[fcell("A1", "SUM(Data!B2:B4)+Data!$B$1", "0")]),
    );
    let t = book_of(
        &[
            (1, "a", "1"),
            (2, "x", "9"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    let m = merged(&b, &o, &t);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = wb(&m.bytes);
    let f = r.sheets[1]
        .cell(CellRef::parse("A1").unwrap())
        .unwrap()
        .formula
        .clone()
        .unwrap();
    assert_eq!(f.text, "SUM(Data!B3:B5)+Data!$B$1");
}

#[test]
fn an_agent_formula_into_a_deleted_row_is_held() {
    let b = base();
    let o = book_of(ROWS, &row(1, &[fcell("A1", "Data!B3*2", "0")]));
    let t = book_of(&[(1, "a", "1"), (2, "b", "2"), (3, "d", "4")], "");
    let m = merged(&b, &o, &t);
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].why, ConflictWhy::NoPlace);
    assert_eq!(at(&wb(&m.bytes), 1, "A1"), None);
}

#[test]
fn a_write_sets_full_recalculation_and_drops_the_chain() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    let m = merged(&b, &o, &t);
    let p = OpcPackage::open(&m.bytes, &XlsxLimits::default().package).unwrap();
    assert!(p.content("xl/calcchain.xml").is_none());
    let w = std::str::from_utf8(p.content("xl/workbook.xml").unwrap()).unwrap();
    assert!(w.contains("fullCalcOnLoad=\"1\""));
    let rels = std::str::from_utf8(p.content("xl/_rels/workbook.xml.rels").unwrap()).unwrap();
    assert!(!rels.contains("calcChain"));
    assert!(k2_mpc_opc::package::problems(
        &p.parts
            .iter()
            .map(|(k, v)| (k.clone(), (v.name.as_str(), v.content.as_slice())))
            .collect(),
        &XlsxLimits::default().package
    )
    .is_empty());
    // the person's other sheet keeps its bytes
    let tp = OpcPackage::open(&t, &XlsxLimits::default().package).unwrap();
    assert_eq!(
        p.content("xl/worksheets/sheet2.xml"),
        tp.content("xl/worksheets/sheet2.xml")
    );
}

#[test]
fn an_agent_write_into_a_shared_group_unshares_it() {
    let master = "<c r=\"B2\"><f t=\"shared\" ref=\"B2:B4\" si=\"0\">A1*2</f><v>2</v></c>";
    let shared = |b4: &str| {
        let data = [
            row(1, &[num("A1", "1")]),
            format!("<row r=\"2\">{}{master}</row>", num("A2", "2")),
            "<row r=\"3\"><c r=\"B3\"><f t=\"shared\" si=\"0\"/><v>4</v></c></row>".to_owned(),
            format!("<row r=\"4\"><c r=\"B4\"><f t=\"shared\" si=\"0\"/><v>{b4}</v></c></row>"),
        ]
        .concat();
        Book::one(&data).bytes()
    };
    let b = shared("6");
    let o = Book::one(
        &[
            row(1, &[num("A1", "1")]),
            format!("<row r=\"2\">{}<c r=\"B2\"><v>99</v></c></row>", num("A2", "2")),
            "<row r=\"3\"><c r=\"B3\"><f t=\"shared\" ref=\"B3:B4\" si=\"0\">A2*2</f><v>4</v></c></row>"
                .to_owned(),
            "<row r=\"4\"><c r=\"B4\"><f t=\"shared\" si=\"0\"/><v>6</v></c></row>".to_owned(),
        ]
        .concat(),
    )
    .bytes();
    // the person's save differs only in a cached value
    let t = shared("7");
    let m = merged(&b, &o, &t);
    let r = wb(&m.bytes);
    let s = &r.sheets[0];
    assert_eq!(
        s.cell(CellRef::parse("B2").unwrap()).unwrap().value,
        Value::Number("99".into())
    );
    let f3 = s
        .cell(CellRef::parse("B3").unwrap())
        .unwrap()
        .formula
        .clone()
        .unwrap();
    let f4 = s
        .cell(CellRef::parse("B4").unwrap())
        .unwrap()
        .formula
        .clone()
        .unwrap();
    assert_eq!(
        (f3.text.as_str(), f4.text.as_str()),
        ("A2*2", "A3*2"),
        "members keep their text"
    );
    assert!(
        matches!(f3.kind, k2_mpc_xlsx::model::FormulaKind::Normal),
        "unshared"
    );
}

#[test]
fn rows_the_agent_inserted_merge_beside_the_persons_edit() {
    let b = base();
    let o = book_of(
        &[
            (1, "a", "1"),
            (2, "new", "0"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    let m = merged(&b, &o, &t);
    let r = wb(&m.bytes);
    assert_eq!(text_of(at(&r, 0, "A2")).as_deref(), Some("new"));
    assert_eq!(text_of(at(&r, 0, "A5")).as_deref(), Some("dd"));
}

#[test]
fn the_pack_never_loses_the_agents_work() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let t_other = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    let t_clash = book_of(
        &[(1, "a", "1"), (2, "b", "21"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let p = XlsxPack;
    assert!(p.can_merge());
    // The stale guard: the pack can't tell from the bytes whether the kit wrote since the app
    // last saved, and the save's base isn't known, so every save that differs from the kit's
    // version keeps both, even one a three-way merge would take cleanly. Restated from
    // `Merged` (the merge from `b` is clean) when the stale guard was ruled in; the clean merge
    // is the library's (`merge3`, above), for the kit's bridge to call with a known base.
    assert_eq!(
        p.merge3_bytes(&b, &o, &t_other),
        BlobMerge::Conflict,
        "a save on a base the pack can't know"
    );
    assert_eq!(
        p.merge3_bytes(&b, &o, &t_clash),
        BlobMerge::Conflict,
        "a held cell"
    );
    assert_eq!(
        p.merge3_bytes(&o, &o, &t_other),
        BlobMerge::Conflict,
        "the stale-base guard"
    );
    // restated from `Unsupported` by the same ruling: the guard answers before the bytes are
    // read (the kit keeps both either way)
    assert_eq!(p.merge3_bytes(&b, b"junk", &t_other), BlobMerge::Conflict);
    // a save that is the kit's version is no conflict
    assert_eq!(p.merge3_bytes(&b, &o, &o), BlobMerge::Merged(o.clone()));
}

/// The merge grain follows how ours was written (the ruling "whole-file writes merge whole
/// units; finer merging only through targeted verbs"): a raw whole-file write and an outside
/// save that both changed the same row are a conflict, even in different cells.
#[test]
fn a_raw_write_and_a_save_changing_one_row_conflict() {
    let b = base();
    // a whole-file write: B2
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    // the person's save: `A2`, the same row
    let t = book_of(
        &[(1, "a", "1"), (2, "bb", "2"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let out = merge3(&b, &o, &t, &XlsxLimits::default());
    assert!(
        matches!(out, Outcome::Conflict(_)),
        "both changed row 2, and the merge took both (merged: {})",
        matches!(out, Outcome::Merged(_))
    );
    // a different row each: both land
    let t4 = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    let m = merged(&b, &o, &t4);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = wb(&m.bytes);
    assert_eq!(at(&r, 0, "B2"), n("20"));
    assert_eq!(text_of(at(&r, 0, "A4")).as_deref(), Some("dd"));
}

/// The verbs' grain: an agent's cell verb lands in a row the person changed elsewhere.
#[test]
fn a_cell_verb_merges_into_a_row_the_person_changed() {
    let b = base();
    let e = Edit::SetValue {
        sheet: "Data".into(),
        cell: "B2".into(),
        value: CellValue::Number("20".into()),
    };
    let o = apply(&b, &version_of(&b), &e, &XlsxLimits::default()).unwrap();
    let t = book_of(
        &[(1, "a", "1"), (2, "bb", "2"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let m = merged_verbs(&b, &o, &t);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = wb(&m.bytes);
    assert_eq!(at(&r, 0, "B2"), n("20"), "the agent's cell");
    assert_eq!(
        text_of(at(&r, 0, "A2")).as_deref(),
        Some("bb"),
        "the person's"
    );
    // the same edit as a whole-file write: the row both changed keeps both
    assert!(matches!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        Outcome::Conflict(_)
    ));
}

/// Row identity among equal rows is never a guess. The base's `Data` has two identical rows
/// (x, 1) at 2 and 3, and `Calc!A1` points at the second (`Data!B3`). The person inserts a third
/// identical row above them, and their app moves the reference to `Data!B4`. The agent (a cell
/// verb) sets the second row's B (`Data!B3`). Which of the person's three equal rows is the
/// agent's, the content can't say: the merge keeps both rather than pick one.
#[test]
fn a_cell_in_one_of_equal_rows_is_never_placed_by_a_guess() {
    let calc = |r: u32| row(1, &[fcell("A1", &format!("Data!B{r}"), "1")]);
    let x = |r: u32| (r, "x", "1");
    let b = book_of(&[(1, "a", "1"), x(2), x(3), (4, "d", "4")], &calc(3));
    let t = book_of(&[(1, "a", "1"), x(2), x(3), x(4), (5, "d", "4")], &calc(4));
    let e = Edit::SetValue {
        sheet: "Data".into(),
        cell: "B3".into(),
        value: CellValue::Number("9".into()),
    };
    let o = apply(&b, &version_of(&b), &e, &XlsxLimits::default()).unwrap();
    for origin in [Origin::Verbs, Origin::Whole] {
        match merge3_with(&b, &o, &t, origin, &XlsxLimits::default()) {
            Outcome::Conflict(_) => {}
            Outcome::Merged(m) => {
                let r = wb(&m.bytes);
                let nine: Vec<u32> = (2..=4)
                    .filter(|&i| at(&r, 0, &format!("B{i}")) == n("9"))
                    .collect();
                // held (the person's file as it was, the agent's cell beside it) keeps both too
                if nine.is_empty() && !m.conflicts.is_empty() {
                    continue;
                }
                panic!(
                    "{origin:?}: merged by a guess: the agent's 9 is in Data!B{nine:?}, the \
                     person's formula reads Data!B4; held {:?}",
                    m.conflicts.iter().map(|c| &c.cell).collect::<Vec<_>>()
                );
            }
            Outcome::Unsupported(e) => panic!("{e}"),
        }
    }
}

#[test]
fn the_merge_is_a_pure_function() {
    let b = base();
    let o = book_of(
        &[(1, "a", "1"), (2, "b", "20"), (3, "c", "3"), (4, "d", "4")],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "21"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    assert_eq!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        merge3(&b, &o, &t, &XlsxLimits::default())
    );
}
