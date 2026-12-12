//! The agent verbs: each against the version it was made on, splicing only what it changes,
//! read back as it said; refusals; and a merge after each verb carrying it into a person's save.
//! The read verbs (`cells`, `rows`): what they return, their bound and the narrower verb a
//! refusal names, and what they refuse.

mod support;

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::merge::{merge3_with, Origin, Outcome};
use k2_mpc_xlsx::model::{FormulaKind, SheetKind, TextSource, Value, Workbook};
use k2_mpc_xlsx::verbs::{
    apply, read_verb, version_of, CellValue, Edit, ReadResult, ReadVerb, VerbError, READ_CELLS_MAX,
    READ_VERBS,
};
use k2_mpc_xlsx::{read, XlsxLimits};
use support::*;

fn l() -> XlsxLimits {
    XlsxLimits::default()
}

fn base() -> Vec<u8> {
    let data: String = (1..=4u32)
        .map(|r| {
            row(
                r,
                &[
                    inline(&format!("A{r}"), &format!("n{r}")),
                    num(&format!("B{r}"), &r.to_string()),
                ],
            )
        })
        .collect();
    let mut b = Book::new(vec![
        SheetSpec::new("Data", 1, &data),
        SheetSpec::new("Calc", 2, &row(1, &[fcell("A1", "SUM(Data!B1:B4)", "10")])),
        SheetSpec::chart("Chart", 3),
    ]);
    b.calc_chain = true;
    b.bytes()
}

fn run(bytes: &[u8], e: Edit) -> Vec<u8> {
    apply(bytes, &version_of(bytes), &e, &l()).unwrap_or_else(|x| panic!("{e:?}: {x}"))
}

fn refusal(bytes: &[u8], e: Edit) -> VerbError {
    apply(bytes, &version_of(bytes), &e, &l()).expect_err("refused")
}

fn at(s: &str) -> CellRef {
    CellRef::parse(s).unwrap()
}

fn value(wb: &Workbook, sheet: usize, a: &str) -> Option<Value> {
    wb.sheets[sheet].cell(at(a)).map(|c| c.value.clone())
}

fn part(bytes: &[u8], key: &str) -> Option<String> {
    let p = OpcPackage::open(bytes, &l().package).unwrap();
    p.content(key)
        .map(|c| String::from_utf8(c.to_vec()).unwrap())
}

fn set(sheet: &str, cell: &str, value: CellValue) -> Edit {
    Edit::SetValue {
        sheet: sheet.into(),
        cell: cell.into(),
        value,
    }
}

#[test]
fn a_verb_on_a_moved_file_is_stale_and_writes_nothing() {
    let b = base();
    let e = set("Data", "B2", CellValue::Number("5".into()));
    let err = apply(&b, &version_of(b"another version"), &e, &l()).unwrap_err();
    assert_eq!(err.code(), "stale");
    assert!(
        apply(&b, &version_of(&b).to_uppercase(), &e, &l()).is_ok(),
        "hex in any case"
    );
}

#[test]
fn values_are_set_and_the_rest_keeps_its_bytes() {
    let b = base();
    let out = run(&b, set("Data", "B2", CellValue::Number("-2.5E3".into())));
    let out = run(
        &out,
        set(
            "Data",
            "C9",
            CellValue::Text("a <b> & _x0041_ \u{1}".into()),
        ),
    );
    let out = run(&out, set("Data", "A1", CellValue::Bool(true)));
    let out = run(&out, set("Data", "A3", CellValue::Clear));
    let wb = read(&out).unwrap();
    assert_eq!(value(&wb, 0, "B2"), Some(Value::Number("-2.5E3".into())));
    assert_eq!(
        value(&wb, 0, "C9"),
        Some(Value::Text {
            text: "a <b> & _x0041_ \u{1}".into(),
            source: TextSource::Inline
        })
    );
    assert_eq!(value(&wb, 0, "A1"), Some(Value::Bool(true)));
    assert_eq!(
        value(&wb, 0, "A3"),
        None,
        "cleared, no style: the cell is gone"
    );
    assert_eq!(
        part(&out, "xl/worksheets/sheet2.xml"),
        part(&b, "xl/worksheets/sheet2.xml")
    );
    assert!(part(&out, "xl/calcchain.xml").is_none());
    assert!(part(&out, "xl/workbook.xml")
        .unwrap()
        .contains("fullCalcOnLoad=\"1\""));
}

#[test]
fn a_formula_is_written_without_a_cached_value() {
    let b = base();
    let out = run(
        &b,
        Edit::SetFormula {
            sheet: "Data".into(),
            cell: "C1".into(),
            formula: "=B1*2+Calc!A1".into(),
        },
    );
    let wb = read(&out).unwrap();
    let c = wb.sheets[0].cell(at("C1")).unwrap();
    assert_eq!(c.formula.as_ref().unwrap().text, "B1*2+Calc!A1");
    assert_eq!(c.value, Value::Empty);
}

#[test]
fn rows_and_columns_move_everything_with_them() {
    let b = base();
    let out = run(
        &b,
        Edit::InsertRows {
            sheet: "Data".into(),
            at: 2,
            n: 3,
        },
    );
    let wb = read(&out).unwrap();
    assert_eq!(value(&wb, 0, "B5"), Some(Value::Number("2".into())));
    assert_eq!(
        wb.sheets[1]
            .cell(at("A1"))
            .unwrap()
            .formula
            .as_ref()
            .unwrap()
            .text,
        "SUM(Data!B1:B7)"
    );
    let out = run(
        &out,
        Edit::DeleteRows {
            sheet: "Data".into(),
            at: 1,
            n: 1,
        },
    );
    let out = run(
        &out,
        Edit::InsertCols {
            sheet: "Data".into(),
            at: 1,
            n: 1,
        },
    );
    let wb = read(&out).unwrap();
    assert_eq!(
        wb.sheets[1]
            .cell(at("A1"))
            .unwrap()
            .formula
            .as_ref()
            .unwrap()
            .text,
        "SUM(Data!C1:C6)"
    );
    let out = run(
        &out,
        Edit::DeleteCols {
            sheet: "Data".into(),
            at: 1,
            n: 1,
        },
    );
    let wb = read(&out).unwrap();
    assert_eq!(
        wb.sheets[1]
            .cell(at("A1"))
            .unwrap()
            .formula
            .as_ref()
            .unwrap()
            .text,
        "SUM(Data!B1:B6)"
    );
    assert_eq!(value(&wb, 0, "B4"), Some(Value::Number("2".into())));
}

#[test]
fn a_sheet_is_added_after_the_last() {
    let b = base();
    let out = run(
        &b,
        Edit::AddSheet {
            name: "Notes 2".into(),
        },
    );
    let out = run(&out, set("Notes 2", "A1", CellValue::Text("hi".into())));
    let wb = read(&out).unwrap();
    let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Data", "Calc", "Chart", "Notes 2"]);
    assert_eq!(wb.sheets[3].sheet_id, 4);
    assert_eq!(wb.sheets[3].kind, SheetKind::Worksheet);
    let p = OpcPackage::open(&out, &l().package).unwrap();
    let parts = p
        .parts
        .iter()
        .map(|(k, v)| (k.clone(), (v.name.as_str(), v.content.as_slice())))
        .collect();
    assert!(k2_mpc_opc::package::problems(&parts, &l().package).is_empty());
    assert_eq!(
        refusal(
            &out,
            Edit::AddSheet {
                name: "notes 2".into()
            }
        )
        .code(),
        "refused"
    );
    assert_eq!(
        refusal(&b, Edit::AddSheet { name: "a/b".into() }).code(),
        "refused"
    );
}

#[test]
fn a_number_format_appends_formats_and_points_the_range_at_them() {
    let b = base();
    let out = run(
        &b,
        Edit::SetNumberFormat {
            sheet: "Data".into(),
            range: "B1:C2".into(),
            format: "0.00%".into(),
        },
    );
    let wb = read(&out).unwrap();
    assert_eq!(
        wb.cell_formats,
        Some(5),
        "one cell format appended (all four cells used format 0)"
    );
    for a in ["B1", "B2", "C1", "C2"] {
        assert_eq!(wb.sheets[0].cell(at(a)).unwrap().style, Some(4), "{a}");
    }
    assert_eq!(
        value(&wb, 0, "B1"),
        Some(Value::Number("1".into())),
        "values stay"
    );
    let st = part(&out, "xl/styles.xml").unwrap();
    assert!(
        st.contains("<numFmt numFmtId=\"164\" formatCode=\"0.00%\"/>"),
        "{st}"
    );
    // the same code again reuses its number format
    let again = run(
        &out,
        Edit::SetNumberFormat {
            sheet: "Data".into(),
            range: "A1".into(),
            format: "0.00%".into(),
        },
    );
    let st = part(&again, "xl/styles.xml").unwrap();
    assert_eq!(st.matches("formatCode=\"0.00%\"").count(), 1);
    assert_eq!(
        refusal(
            &b,
            Edit::SetNumberFormat {
                sheet: "Data".into(),
                range: "A1:XFD1048576".into(),
                format: "0".into(),
            }
        )
        .code(),
        "refused"
    );
}

#[test]
fn what_cant_be_written_is_refused() {
    let b = base();
    for e in [
        set("Nope", "A1", CellValue::Clear),
        set("Chart", "A1", CellValue::Clear),
        set("Data", "1A", CellValue::Clear),
        set("Data", "A1", CellValue::Number("1,5".into())),
        Edit::SetFormula {
            sheet: "Data".into(),
            cell: "A1".into(),
            formula: "=\"open".into(),
        },
        Edit::InsertRows {
            sheet: "Data".into(),
            at: 0,
            n: 1,
        },
        Edit::DeleteCols {
            sheet: "Data".into(),
            at: 16_384,
            n: 2,
        },
    ] {
        assert_eq!(refusal(&b, e.clone()).code(), "refused", "{e:?}");
    }
    let arr = Book::one(
        "<row r=\"1\"><c r=\"A1\"><f t=\"array\" ref=\"A1:A2\">B1:B2*2</f><v>0</v></c></row>",
    )
    .bytes();
    assert_eq!(
        refusal(&arr, set("Sheet1", "A2", CellValue::Number("1".into()))).code(),
        "refused"
    );
    let wb = read(&arr).unwrap();
    assert!(matches!(
        wb.sheets[0].rows[0].cells[0].formula.as_ref().unwrap().kind,
        FormulaKind::Array { .. }
    ));
}

#[test]
fn a_merge_carries_each_verb_into_the_persons_save() {
    let b = base();
    let person = run(&b, set("Data", "A4", CellValue::Text("person".into())));
    let check = |agent: Vec<u8>, what: &str| -> Workbook {
        match merge3_with(&b, &agent, &person, Origin::Verbs, &l()) {
            Outcome::Merged(m) => {
                assert!(m.conflicts.is_empty(), "{what}: {:?}", m.conflicts);
                let wb = read(&m.bytes).unwrap();
                assert_eq!(
                    value(
                        &wb,
                        0,
                        &wb.sheets[0]
                            .rows
                            .iter()
                            .find(|r| r.cells.iter().any(
                                |c| matches!(&c.value, Value::Text { text, .. } if text == "person")
                            ))
                            .map(|r| format!("A{}", r.index))
                            .unwrap_or_default()
                    ),
                    Some(Value::Text {
                        text: "person".into(),
                        source: TextSource::Inline
                    }),
                    "{what}: the person's edit"
                );
                wb
            }
            other => panic!("{what}: {other:?}"),
        }
    };
    let wb = check(
        run(&b, set("Data", "B1", CellValue::Number("100".into()))),
        "a value",
    );
    assert_eq!(value(&wb, 0, "B1"), Some(Value::Number("100".into())));
    let wb = check(
        run(
            &b,
            Edit::InsertRows {
                sheet: "Data".into(),
                at: 2,
                n: 1,
            },
        ),
        "an insert",
    );
    assert_eq!(value(&wb, 0, "B3"), Some(Value::Number("2".into())));
    let wb = check(run(&b, Edit::AddSheet { name: "New".into() }), "a sheet");
    assert_eq!(wb.sheets.last().unwrap().name, "New");
    let wb = check(
        run(
            &b,
            Edit::SetNumberFormat {
                sheet: "Data".into(),
                range: "B1".into(),
                format: "0.0".into(),
            },
        ),
        "a number format",
    );
    assert_eq!(wb.sheets[0].cell(at("B1")).unwrap().style, Some(4));
}

fn cells(sheet: &str, range: &str) -> ReadVerb {
    ReadVerb::Cells {
        sheet: sheet.into(),
        range: range.into(),
    }
}

fn rows(sheet: &str, first: u32, last: u32) -> ReadVerb {
    ReadVerb::Rows {
        sheet: sheet.into(),
        first,
        last,
    }
}

fn names(r: &ReadResult) -> Vec<&str> {
    r.rows
        .iter()
        .flat_map(|x| x.cells.iter().map(|c| c.cell.as_str()))
        .collect()
}

/// A formula's value is the cached result the file holds: this pack never recalculates. In the
/// file as the app saved it, `Calc!A1` (`SUM(Data!B1:B4)`) reads its 10 as cached, not stale;
/// after a write to `Data!B2` it still holds 10, now stale (the file asks to be recalculated
/// when opened). A cell with no formula is neither.
#[test]
fn read_verb_marks_a_stale_formula_value() {
    let b = base();
    let r = read_verb(&b, &cells("Calc", "A1"), &l()).unwrap();
    let c = &r.rows[0].cells[0];
    assert_eq!(c.value, Value::Number("10".into()));
    assert!(c.cached && !c.stale, "as the app saved it: {c:?}");
    let r = read_verb(&b, &cells("Data", "B2"), &l()).unwrap();
    let c = &r.rows[0].cells[0];
    assert!(!c.cached && !c.stale, "no formula: {c:?}");
    let after = run(&b, set("Data", "B2", CellValue::Number("5".into())));
    let r = read_verb(&after, &cells("Calc", "A1"), &l()).unwrap();
    let c = &r.rows[0].cells[0];
    assert_eq!(c.value, Value::Number("10".into()), "no recalculation");
    assert!(
        c.cached && c.stale,
        "Calc!A1 after Data!B2 changed: its old cached value with no stale mark: {c:?}"
    );
    println!("file read marks: cached before a write, cached and stale after (3 reads)");
}

#[test]
fn read_verbs_read_a_cell_a_range_and_rows() {
    let b = base();
    let one = read_verb(&b, &cells("Data", "B2"), &l()).unwrap();
    assert_eq!(one.version, version_of(&b));
    assert_eq!(one.sheet, "Data");
    assert_eq!(one.cell_count(), 1);
    assert_eq!(one.rows[0].key, "r2");
    let c = &one.rows[0].cells[0];
    assert_eq!(
        (c.cell.as_str(), c.address.as_str()),
        ("B2", "@sheet:1/row:r2/col:c2")
    );
    assert_eq!(c.value, Value::Number("2".into()));
    assert_eq!(c.formula, None);
    // a range ($ allowed), in row order
    let r = read_verb(&b, &cells("Data", "$A$2:B3"), &l()).unwrap();
    assert_eq!(names(&r), ["A2", "B2", "A3", "B3"]);
    // a range past the written cells holds only what is written; text resolved
    let r = read_verb(&b, &cells("Data", "A4:Z9"), &l()).unwrap();
    assert_eq!(names(&r), ["A4", "B4"]);
    assert!(matches!(&r.rows[0].cells[0].value, Value::Text { text, .. } if text == "n4"));
    // a formula comes with its text
    let r = read_verb(&b, &cells("Calc", "A1"), &l()).unwrap();
    assert_eq!(
        r.rows[0].cells[0].formula.as_deref(),
        Some("SUM(Data!B1:B4)")
    );
    // rows: every cell they hold
    let r = read_verb(&b, &rows("Data", 2, 3), &l()).unwrap();
    assert_eq!(r.rows.iter().map(|x| x.row).collect::<Vec<_>>(), [2, 3]);
    assert_eq!(names(&r), ["A2", "B2", "A3", "B3"]);
    // nothing written there: an empty read
    let none = read_verb(&b, &rows("Data", 10, 20), &l()).unwrap();
    assert_eq!(none.cell_count(), 0);
    // the version a read names is the one a write verb checks
    let e = set("Data", "B2", CellValue::Number("5".into()));
    assert!(apply(&b, &one.version, &e, &l()).is_ok());
    assert_eq!(cells("Data", "A1").name(), "cells");
    assert_eq!(rows("Data", 1, 1).name(), "rows");
    assert_eq!(READ_VERBS, ["cells", "rows"]);
    println!("read verbs: a cell, a range, rows, an empty read, the version");
}

#[test]
fn read_verbs_are_bounded_and_name_the_narrower_verb() {
    let b = base();
    let lim = |n: u64| XlsxLimits {
        max_read_cells: n,
        ..l()
    };
    assert_eq!(l().max_read_cells, READ_CELLS_MAX);
    // at the limit it reads; one past, it is refused, naming the narrower verb
    let at_edge = read_verb(&b, &rows("Data", 1, 4), &lim(8)).unwrap();
    assert_eq!(at_edge.cell_count(), 8);
    let e = read_verb(&b, &rows("Data", 1, 4), &lim(7)).unwrap_err();
    assert_eq!(e.code(), "over_read_limit");
    assert_eq!(
        e,
        VerbError::OverReadLimit {
            verb: "rows",
            cells: 8,
            max: 7,
            narrower: "cells",
        }
    );
    assert!(e.to_string().contains("`cells`"), "{e}");
    let e = read_verb(&b, &cells("Data", "A1:B4"), &lim(7)).unwrap_err();
    assert!(
        matches!(
            e,
            VerbError::OverReadLimit {
                verb: "cells",
                cells: 8,
                max: 7,
                narrower: "cells"
            }
        ),
        "{e:?}"
    );
    // the narrower read fits
    let r = read_verb(&b, &cells("Data", "B1:B4"), &lim(7)).unwrap();
    assert_eq!(r.cell_count(), 4);
    println!("read verbs: bounded: 8 cells read at a limit of 8, refused at 7");
}

#[test]
fn what_cant_be_read_is_refused() {
    let b = base();
    for v in [
        cells("Nope", "A1"),
        cells("Chart", "A1"),
        cells("Data", "B3:A1"),
        cells("Data", "1A"),
        rows("Data", 0, 1),
        rows("Data", 3, 2),
        rows("Data", 1, 1_048_577),
    ] {
        let e = read_verb(&b, &v, &l()).unwrap_err();
        assert_eq!(e.code(), "refused", "{v:?}: {e}");
    }
    assert!(matches!(
        read_verb(b"junk", &cells("Data", "A1"), &l()),
        Err(VerbError::Unsupported(_))
    ));
}
