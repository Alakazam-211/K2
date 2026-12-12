//! Inserts and deletes: the emitter moves every position a workbook holds on a shifted sheet
//! (rows, cells, formulas from any sheet, names, merges, conditional formats, validations,
//! hyperlinks, column formats, tables), keeping untouched rows' bytes; and the merge replays
//! the agent's inserted and deleted rows and columns in the person's file, so a concurrent
//! insert never breaks a reference.

mod support;

use std::collections::BTreeMap;

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::{Area, CellRef};
use k2_mpc_xlsx::emit::{emit, Plan, SheetPlan};
use k2_mpc_xlsx::merge::{merge3, Merged, Outcome};
use k2_mpc_xlsx::model::{Value, Workbook};
use k2_mpc_xlsx::read::{open_package, read_package};
use k2_mpc_xlsx::shift::{AxisOp, Shift};
use k2_mpc_xlsx::{read, XlsxLimits};
use support::*;

fn at(s: &str) -> CellRef {
    CellRef::parse(s).unwrap()
}

fn shifted(bytes: &[u8], sheet: usize, shift: Shift) -> Result<Vec<u8>, String> {
    let l = XlsxLimits::default();
    let pkg = open_package(bytes, &l).unwrap();
    let wb = read_package(&pkg, &l).unwrap();
    let mut plan = Plan::default();
    plan.sheets.insert(
        sheet,
        SheetPlan {
            shift,
            writes: BTreeMap::new(),
        },
    );
    emit(&pkg, &wb, &plan)
}

fn rows(ops: &[AxisOp]) -> Shift {
    Shift {
        rows: ops.to_vec(),
        cols: Vec::new(),
    }
}

fn part(bytes: &[u8], key: &str) -> String {
    let p = OpcPackage::open(bytes, &XlsxLimits::default().package).unwrap();
    String::from_utf8(p.content(key).unwrap().to_vec()).unwrap()
}

fn formula(wb: &Workbook, sheet: usize, a: &str) -> String {
    wb.sheets[sheet]
        .cell(at(a))
        .unwrap()
        .formula
        .clone()
        .unwrap()
        .text
}

/// A sheet `Data` with values in A1:B6, every kind of position on it, and a sheet `Calc`
/// pointing into it.
fn full() -> Book {
    let data: String = (1..=6u32)
        .map(|r| {
            row(
                r,
                &[
                    num(&format!("A{r}"), &r.to_string()),
                    num(&format!("B{r}"), "1"),
                ],
            )
        })
        .collect();
    let mut d = SheetSpec::new("Data", 1, &data);
    d.before = "<dimension ref=\"A1:B6\"/><cols><col min=\"2\" max=\"3\" width=\"9\" customWidth=\"1\"/></cols>".into();
    d.after = "<mergeCells count=\"1\"><mergeCell ref=\"D5:E6\"/></mergeCells><conditionalFormatting sqref=\"A4:A6\"><cfRule type=\"expression\" dxfId=\"0\" priority=\"1\"><formula>A4&gt;$B$5</formula></cfRule></conditionalFormatting><dataValidations count=\"1\"><dataValidation type=\"whole\" sqref=\"B5\"><formula1>A5</formula1></dataValidation></dataValidations>".into();
    d.tables = vec![table_xml(1, "T", "A3:B6", &["c1", "c2"])];
    let calc = row(1, &[fcell("A1", "SUM(Data!A1:A6)+Data!A5+Data!$A$2", "0")]);
    let mut b = Book::new(vec![d, SheetSpec::new("Calc", 2, &calc)]);
    b.names = vec!["<definedName name=\"Q\">Data!$A$4:$B$6</definedName>".into()];
    b
}

#[test]
fn an_insert_moves_every_position_on_the_sheet() {
    let b = full().bytes();
    let out = shifted(&b, 0, rows(&[AxisOp::Insert { at: 4, n: 2 }])).unwrap();
    let wb = read(&out).unwrap();
    let s = &wb.sheets[0];
    let got: Vec<u32> = s.rows.iter().map(|r| r.index).collect();
    assert_eq!(got, [1, 2, 3, 6, 7, 8]);
    assert_eq!(s.cell(at("A6")).unwrap().value, Value::Number("4".into()));
    assert_eq!(formula(&wb, 1, "A1"), "SUM(Data!A1:A8)+Data!A7+Data!$A$2");
    assert_eq!(s.merges, [Area::parse("D7:E8").unwrap()]);
    assert_eq!(s.dimension.as_deref(), Some("A1:B8"));
    assert_eq!(
        wb.tables[0].area,
        Area::parse("A3:B8").unwrap(),
        "rows in a table grow it"
    );
    assert_eq!(wb.names[0].text, "Data!$A$6:$B$8");
    let x = part(&out, "xl/worksheets/sheet1.xml");
    assert!(
        x.contains("sqref=\"A6:A8\"") && x.contains("<formula>A6&gt;$B$7</formula>"),
        "{x}"
    );
    assert!(x.contains("sqref=\"B7\"") && x.contains("<formula1>A7</formula1>"));
    // the rows above the insert keep their bytes
    let before = part(&b, "xl/worksheets/sheet1.xml");
    let r1 = row(1, &[num("A1", "1"), num("B1", "1")]);
    assert!(before.contains(&r1) && x.contains(&r1));
}

#[test]
fn a_delete_shrinks_ranges_and_breaks_what_it_removes() {
    let b = full().bytes();
    let out = shifted(&b, 0, rows(&[AxisOp::Delete { at: 5, n: 1 }])).unwrap();
    let wb = read(&out).unwrap();
    assert_eq!(
        formula(&wb, 1, "A1"),
        "SUM(Data!A1:A5)+Data!#REF!+Data!$A$2"
    );
    assert_eq!(wb.names[0].text, "Data!$A$4:$B$5");
    assert_eq!(wb.sheets[0].merges, [Area::parse("D5:E5").unwrap()]);
    assert_eq!(wb.tables[0].area, Area::parse("A3:B5").unwrap());
}

#[test]
fn columns_move_too_and_column_formats_follow() {
    let mut book = full();
    book.sheets[0].tables.clear();
    let b = book.bytes();
    let sh = Shift {
        rows: Vec::new(),
        cols: vec![AxisOp::Insert { at: 1, n: 1 }],
    };
    let out = shifted(&b, 0, sh).unwrap();
    let wb = read(&out).unwrap();
    assert_eq!(formula(&wb, 1, "A1"), "SUM(Data!B1:B6)+Data!B5+Data!$B$2");
    let c = &wb.sheets[0].cols[0];
    assert_eq!((c.min, c.max), (3, 4));
    assert_eq!(
        wb.sheets[0].cell(at("C1")).unwrap().value,
        Value::Number("1".into())
    );
}

#[test]
fn a_shift_is_refused_where_positions_would_be_left_behind() {
    // a chart moves with the sheets its series name (tests/shift_drawings.rs): one naming
    // none shifts
    let mut book = full();
    book.extra.push((
        "xl/charts/chart1.xml".into(),
        Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml".into()),
        b"<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/>"
            .to_vec(),
    ));
    shifted(&book.bytes(), 0, rows(&[AxisOp::Insert { at: 2, n: 1 }])).expect("a chart moves");
    // a slicer holds positions this pack doesn't move: every sheet refuses
    let mut book = full();
    book.extra.push((
        "xl/slicers/slicer1.xml".into(),
        Some("application/vnd.ms-excel.slicer+xml".into()),
        b"<slicers xmlns=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"/>"
            .to_vec(),
    ));
    let e = shifted(&book.bytes(), 0, rows(&[AxisOp::Insert { at: 2, n: 1 }])).unwrap_err();
    assert!(e.contains("slicers"), "{e}");
    let cols_in_table = Shift {
        rows: Vec::new(),
        cols: vec![AxisOp::Insert { at: 2, n: 1 }],
    };
    let e = shifted(&full().bytes(), 0, cols_in_table).unwrap_err();
    assert!(e.contains("table"), "{e}");
}

// ----- the merge -----

/// `Data` (id 1): (row, A text, B number); `Calc` (id 2) holds `calc`.
fn book_of(rows: &[(u32, &str, &str)], calc: &str) -> Vec<u8> {
    let data: String = rows
        .iter()
        .map(|(r, a, b)| row(*r, &[inline(&format!("A{r}"), a), num(&format!("B{r}"), b)]))
        .collect();
    Book::new(vec![
        SheetSpec::new("Data", 1, &data),
        SheetSpec::new("Calc", 2, calc),
    ])
    .bytes()
}

const ROWS: &[(u32, &str, &str)] = &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "d", "4")];

fn merged(b: &[u8], o: &[u8], t: &[u8]) -> Merged {
    match merge3(b, o, t, &XlsxLimits::default()) {
        Outcome::Merged(m) => m,
        other => panic!("not merged: {other:?}"),
    }
}

fn texts(wb: &Workbook) -> Vec<(u32, String)> {
    wb.sheets[0]
        .rows
        .iter()
        .filter_map(|r| match &r.cells.first()?.value {
            Value::Text { text, .. } => Some((r.index, text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_agents_inserted_rows_land_and_the_persons_formula_grows() {
    let sum = row(1, &[fcell("A1", "SUM(Data!B1:B4)", "10")]);
    let b = book_of(ROWS, &sum);
    // the agent's save, as an app writes it: its own formula grew with its insert
    let grown = row(1, &[fcell("A1", "SUM(Data!B1:B5)", "10")]);
    let o = book_of(
        &[
            (1, "a", "1"),
            (2, "b", "2"),
            (3, "new", "9"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        &grown,
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        &sum,
    );
    let m = merged(&b, &o, &t);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let wb = read(&m.bytes).unwrap();
    let want: Vec<(u32, String)> = [(1, "a"), (2, "b"), (3, "new"), (4, "c"), (5, "dd")]
        .iter()
        .map(|(r, s)| (*r, s.to_string()))
        .collect();
    assert_eq!(texts(&wb), want);
    assert_eq!(
        wb.sheets[0].cell(at("B3")).unwrap().value,
        Value::Number("9".into())
    );
    assert_eq!(
        formula(&wb, 1, "A1"),
        "SUM(Data!B1:B5)",
        "an insert inside the range grows it"
    );
}

#[test]
fn the_agents_inserts_replay_beside_the_persons() {
    let b = book_of(ROWS, "");
    let o = book_of(
        &[
            (1, "a", "1"),
            (2, "b", "2"),
            (3, "c", "3"),
            (4, "agent", "7"),
            (5, "d", "4"),
        ],
        "",
    );
    let t = book_of(
        &[
            (1, "person", "8"),
            (2, "a", "1"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    let m = merged(&b, &o, &t);
    let want: Vec<(u32, String)> = [
        (1, "person"),
        (2, "a"),
        (3, "b"),
        (4, "c"),
        (5, "agent"),
        (6, "d"),
    ]
    .iter()
    .map(|(r, s)| (*r, s.to_string()))
    .collect();
    assert_eq!(texts(&read(&m.bytes).unwrap()), want);
}

#[test]
fn the_agents_delete_lands_and_the_persons_reference_breaks_as_the_app_would() {
    let calc = row(1, &[fcell("A1", "Data!B3+SUM(Data!B1:B4)", "0")]);
    let b = book_of(ROWS, &calc);
    let after = row(1, &[fcell("A1", "Data!#REF!+SUM(Data!B1:B3)", "0")]);
    let o = book_of(&[(1, "a", "1"), (2, "b", "2"), (3, "d", "4")], &after);
    let t = book_of(
        &[(1, "a", "1"), (2, "bb", "2"), (3, "c", "3"), (4, "d", "4")],
        &calc,
    );
    let m = merged(&b, &o, &t);
    let wb = read(&m.bytes).unwrap();
    let want: Vec<(u32, String)> = [(1, "a"), (2, "bb"), (3, "d")]
        .iter()
        .map(|(r, s)| (*r, s.to_string()))
        .collect();
    assert_eq!(texts(&wb), want);
    assert_eq!(formula(&wb, 1, "A1"), "Data!#REF!+SUM(Data!B1:B3)");
}

#[test]
fn an_agent_formula_written_beside_its_own_insert_points_at_the_right_rows() {
    let b = book_of(ROWS, "");
    let o = book_of(
        &[
            (1, "a", "1"),
            (2, "new", "9"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        &row(1, &[fcell("A1", "Data!B2+Data!B5", "0")]),
    );
    let t = book_of(
        &[
            (1, "x", "0"),
            (2, "a", "1"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    let m = merged(&b, &o, &t);
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let wb = read(&m.bytes).unwrap();
    assert_eq!(
        formula(&wb, 1, "A1"),
        "Data!B3+Data!B6",
        "new (row 3 after the person's row) and d"
    );
}

#[test]
fn clashing_structure_is_a_whole_file_conflict() {
    let b = book_of(ROWS, "");
    // the agent deleted c; the person changed it
    let o = book_of(&[(1, "a", "1"), (2, "b", "2"), (3, "d", "4")], "");
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "30"), (4, "d", "4")],
        "",
    );
    assert!(matches!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        Outcome::Conflict(_)
    ));
    // both inserted between b and c
    let o = book_of(
        &[
            (1, "a", "1"),
            (2, "b", "2"),
            (3, "x", "0"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    let t = book_of(
        &[
            (1, "a", "1"),
            (2, "b", "2"),
            (3, "y", "0"),
            (4, "c", "3"),
            (5, "d", "4"),
        ],
        "",
    );
    assert!(matches!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        Outcome::Conflict(_)
    ));
    // the agent sorted
    let o = book_of(
        &[(1, "d", "4"), (2, "c", "3"), (3, "b", "2"), (4, "a", "1")],
        "",
    );
    let t = book_of(
        &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "dd", "4")],
        "",
    );
    assert!(matches!(
        merge3(&b, &o, &t, &XlsxLimits::default()),
        Outcome::Conflict(_)
    ));
}
