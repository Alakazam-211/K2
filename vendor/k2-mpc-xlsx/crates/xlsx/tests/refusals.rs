//! The refusal rows: each a generated workbook broken in one way, and the typed code it must be
//! refused with; every limit at its edge; and damage (truncation, flipped bytes) that never
//! panics. A refusal names parts and rules, never a cell's text.

mod support;

use k2_mpc_xlsx::{read, read_with, XlsxError, XlsxLimits};
use support::*;

const CT_TEMPLATE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml";

fn sheet_data(book: Book, data: &str) -> Book {
    let mut b = book;
    b.sheets[0].data = data.to_owned();
    b
}

fn one_sheet_with(f: impl FnOnce(&mut SheetSpec)) -> Book {
    let mut b = Book::one(&row(1, &[num("A1", "1")]));
    f(&mut b.sheets[0]);
    b
}

/// (row name, the file, the code it must be refused with).
fn rows() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let mut out: Vec<(&'static str, Vec<u8>, &'static str)> = Vec::new();
    let mut add = |n: &'static str, b: Vec<u8>, code: &'static str| out.push((n, b, code));

    // the package layer's own
    add("not a zip", b"PK\x03\x04 but not really".to_vec(), "zip");
    let mut b = Book::one("");
    b.extra
        .push(("xl/x.xml".into(), None, b"<!DOCTYPE x><x/>".to_vec()));
    add("a DOCTYPE in a part", b.bytes(), "doctype");
    let mut cfb = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    cfb.extend([0u8; 504]);
    add("an encrypted package", cfb, "encrypted");

    // macros
    let mut b = Book::one("");
    b.extra
        .push(("xl/vbaProject.bin".into(), None, vec![0, 1, 2]));
    add("a macro project part", b.bytes(), "macros");
    let mut b = Book::one("");
    b.main_ct = "application/vnd.ms-excel.sheet.macroEnabled.main+xml".into();
    add("a macro-enabled main part", b.bytes(), "macros");
    let mut b = Book::one("");
    b.sheets[0].ct = Some("application/vnd.ms-excel.macrosheet+xml".into());
    add("a macro sheet", b.bytes(), "macros");

    // not a workbook this pack reads
    let mut b = Book::one("");
    b.main_ct = CT_TEMPLATE.into();
    add("a template", b.bytes(), "not_workbook");
    let mut b = Book::one("");
    b.main_ct = "application/vnd.ms-excel.sheet.binary.macroEnabled.main".into();
    add("the binary format", b.bytes(), "not_workbook");
    let mut b = Book::one("");
    b.main_ct =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml".into();
    add("another document type", b.bytes(), "not_workbook");
    let mut b = Book::one("");
    b.office_rel = "http://example.invalid/not-office".into();
    add("no officeDocument relationship", b.bytes(), "not_workbook");

    // Strict
    let mut b = Book::one("");
    b.office_rel = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument".into();
    add("a Strict relationship", b.bytes(), "strict");
    let mut b = Book::one("");
    b.ns = "http://purl.oclc.org/ooxml/spreadsheetml/main".into();
    add("a Strict namespace", b.bytes(), "strict");

    // malformed
    let base = || Book::one("").with_sst(&["a"]);
    add(
        "rows out of order",
        sheet_data(base(), &[row(3, &[]), row(2, &[])].concat()).bytes(),
        "malformed",
    );
    add(
        "a repeated row",
        sheet_data(base(), &[row(2, &[]), row(2, &[])].concat()).bytes(),
        "malformed",
    );
    add(
        "a row past the last",
        sheet_data(base(), "<row r=\"1048577\"/>").bytes(),
        "malformed",
    );
    add(
        "a row number 0",
        sheet_data(base(), "<row r=\"0\"/>").bytes(),
        "malformed",
    );
    add(
        "a cell outside its row",
        sheet_data(base(), &row(1, &[num("A2", "1")])).bytes(),
        "malformed",
    );
    add(
        "cells out of order",
        sheet_data(base(), &row(1, &[num("B1", "1"), num("A1", "1")])).bytes(),
        "malformed",
    );
    add(
        "a bad cell reference",
        sheet_data(base(), &row(1, &[num("1A", "1")])).bytes(),
        "malformed",
    );
    add(
        "a shared string past the table",
        sheet_data(base(), &row(1, &[sst("A1", 1)])).bytes(),
        "malformed",
    );
    add(
        "a shared string with no table",
        sheet_data(Book::one(""), &row(1, &[sst("A1", 0)])).bytes(),
        "malformed",
    );
    add(
        "a style past the cell formats",
        sheet_data(base(), "<row r=\"1\"><c r=\"A1\" s=\"4\"/></row>").bytes(),
        "malformed",
    );
    let mut nostyle = base();
    nostyle.styles = None;
    add(
        "a style with no styles part",
        sheet_data(nostyle, "<row r=\"1\"><c r=\"A1\" s=\"0\"/></row>").bytes(),
        "malformed",
    );
    add(
        "a bad number",
        sheet_data(base(), &row(1, &[num("A1", "1,5")])).bytes(),
        "malformed",
    );
    add(
        "an infinite number",
        sheet_data(base(), &row(1, &[num("A1", "1e999")])).bytes(),
        "malformed",
    );
    add(
        "a bad boolean",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\" t=\"b\"><v>yes</v></c></row>",
        )
        .bytes(),
        "malformed",
    );
    add(
        "a shared formula member before its group",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\"><f t=\"shared\" si=\"0\"/></c></row>",
        )
        .bytes(),
        "malformed",
    );
    add(
        "a shared formula group started twice",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\"><f t=\"shared\" ref=\"A1:A2\" si=\"0\">B1</f></c><c r=\"B1\"><f t=\"shared\" ref=\"B1:B2\" si=\"0\">C1</f></c></row>",
        )
        .bytes(),
        "malformed",
    );
    add(
        "an array formula with no range",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\"><f t=\"array\">B1:B2</f></c></row>",
        )
        .bytes(),
        "malformed",
    );
    add(
        "a formula with an open string",
        sheet_data(base(), &row(1, &[fcell("A1", "\"abc", "0")])).bytes(),
        "malformed",
    );
    add(
        "a formula with an open bracket",
        sheet_data(base(), &row(1, &[fcell("A1", "T[x", "0")])).bytes(),
        "malformed",
    );
    add(
        "two sheetData elements",
        one_sheet_with(|s| s.after = "<sheetData/>".into()).bytes(),
        "malformed",
    );
    add(
        "overlapping column formats",
        one_sheet_with(|s| {
            s.before = "<cols><col min=\"1\" max=\"3\"/><col min=\"3\" max=\"4\"/></cols>".into()
        })
        .bytes(),
        "malformed",
    );
    add(
        "a column format past the last column",
        one_sheet_with(|s| s.before = "<cols><col min=\"1\" max=\"16385\"/></cols>".into()).bytes(),
        "malformed",
    );
    add(
        "a bad merged range",
        one_sheet_with(|s| s.after = "<mergeCells><mergeCell ref=\"C3:A1\"/></mergeCells>".into())
            .bytes(),
        "malformed",
    );
    add(
        "a table whose columns don't match its range",
        one_sheet_with(|s| s.tables = vec![table_xml(1, "T", "A1:C2", &["a", "b"])]).bytes(),
        "malformed",
    );
    add(
        "a repeated table ID",
        one_sheet_with(|s| {
            s.tables = vec![
                table_xml(1, "T", "A1:A2", &["a"]),
                table_xml(1, "U", "C1:C2", &["c"]),
            ]
        })
        .bytes(),
        "malformed",
    );
    add(
        "a repeated sheetId",
        Book::new(vec![SheetSpec::new("A", 1, ""), SheetSpec::new("B", 1, "")]).bytes(),
        "malformed",
    );
    add(
        "a sheet name repeated in another case",
        Book::new(vec![
            SheetSpec::new("Data", 1, ""),
            SheetSpec::new("DATA", 2, ""),
        ])
        .bytes(),
        "malformed",
    );
    add(
        "a sheet name with a slash",
        Book::new(vec![SheetSpec::new("a/b", 1, "")]).bytes(),
        "malformed",
    );
    add(
        "a sheet name over 31 characters",
        Book::new(vec![SheetSpec::new(&"x".repeat(32), 1, "")]).bytes(),
        "malformed",
    );
    add(
        "a sheetId of 0",
        Book::new(vec![SheetSpec::new("A", 0, "")]).bytes(),
        "malformed",
    );
    let mut b = Book::one("");
    b.names = vec!["<definedName name=\"N\" localSheetId=\"1\">Sheet1!$A$1</definedName>".into()];
    add("a name scoped past the last sheet", b.bytes(), "malformed");
    let mut b = Book::one("");
    b.names = vec![
        "<definedName name=\"N\">Sheet1!$A$1</definedName>".into(),
        "<definedName name=\"n\">Sheet1!$A$2</definedName>".into(),
    ];
    add(
        "a defined name repeated in its scope",
        b.bytes(),
        "malformed",
    );
    let mut b = Book::one("");
    b.sheets[0].ct = Some("application/xml".into());
    add("a sheet of no sheet type", b.bytes(), "unknown");

    // unknown
    add(
        "an unknown cell type",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\" t=\"x\"><v>1</v></c></row>",
        )
        .bytes(),
        "unknown",
    );
    add(
        "an unknown formula type",
        sheet_data(
            base(),
            "<row r=\"1\"><c r=\"A1\"><f t=\"magic\">1</f></c></row>",
        )
        .bytes(),
        "unknown",
    );
    add(
        "an unknown element in sheetData",
        sheet_data(base(), "<cell/>").bytes(),
        "unknown",
    );
    add(
        "an unknown element in a row",
        sheet_data(base(), "<row r=\"1\"><v/></row>").bytes(),
        "unknown",
    );
    let mut b = Book::one("");
    b.sheets[0].state = Some("half".into());
    add("an unknown sheet state", b.bytes(), "unknown");
    out
}

#[test]
fn each_broken_workbook_is_refused_with_its_code() {
    let rows = rows();
    let mut bad = Vec::new();
    for (name, bytes, code) in &rows {
        match read(bytes) {
            Ok(_) => bad.push(format!("{name}: read")),
            Err(e)
                if e.code() == *code
                    || (*code == "zip"
                        && (e.code().starts_with("zip") || e.code() == "not_zip")) => {}
            Err(e) => bad.push(format!("{name}: {} ({e}), not {code}", e.code())),
        }
    }
    println!("refusals: {} rows, {} wrong", rows.len(), bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_refusal_never_quotes_a_cell() {
    let secret = "SECRET-CELL-TEXT";
    let data = format!(
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>{secret}</t></is></c><c r=\"B1\" t=\"x\"><v>{secret}</v></c></row>"
    );
    let e = read(&sheet_data(Book::one(""), &data).bytes()).unwrap_err();
    assert_eq!(e.code(), "unknown");
    assert!(!e.to_string().contains(secret), "{e}");
}

/// A workbook with `n` sheets, each with `rows` rows of `cols` cells, a formula, a merge, a
/// table and a name per sheet, and `strings` shared strings.
fn sized(n: usize, rows_: u32, cols: u32, strings: usize) -> Vec<u8> {
    let mut sheets = Vec::new();
    for s in 0..n {
        let mut data = String::new();
        for r in 1..=rows_ {
            let cells: Vec<String> = (1..=cols)
                .map(|c| num(&format!("{}{r}", k2_mpc_xlsx::addr::col_letters(c)), "1"))
                .collect();
            data.push_str(&row(r, &cells));
        }
        let mut sp = SheetSpec::new(&format!("S{s}"), s as u32 + 1, &data);
        sp.after = "<mergeCells><mergeCell ref=\"Z1:Z2\"/></mergeCells>".into();
        sp.tables = vec![table_xml(s as u32 + 1, &format!("T{s}"), "X1:X2", &["x"])];
        sheets.push(sp);
    }
    let mut b = Book::new(sheets);
    b.sst = Some((0..strings).map(|i| si(&format!("s{i}"))).collect());
    b.names = (0..n)
        .map(|s| format!("<definedName name=\"N{s}\">S{s}!$A$1+S{s}!$B$1</definedName>"))
        .collect();
    b.bytes()
}

#[test]
fn every_limit_holds_at_its_edge_and_refuses_past_it() {
    let bytes = sized(3, 4, 5, 6);
    let d = XlsxLimits::default();
    read_with(&bytes, &d).expect("reads under the defaults");
    let cases: Vec<(&str, XlsxLimits, XlsxLimits)> = vec![
        (
            "sheets",
            XlsxLimits { max_sheets: 3, ..d },
            XlsxLimits { max_sheets: 2, ..d },
        ),
        (
            "cells",
            XlsxLimits { max_cells: 60, ..d },
            XlsxLimits { max_cells: 59, ..d },
        ),
        (
            "rows",
            XlsxLimits { max_rows: 12, ..d },
            XlsxLimits { max_rows: 11, ..d },
        ),
        (
            "shared strings",
            XlsxLimits {
                max_shared_strings: 6,
                ..d
            },
            XlsxLimits {
                max_shared_strings: 5,
                ..d
            },
        ),
        (
            "names",
            XlsxLimits { max_names: 3, ..d },
            XlsxLimits { max_names: 2, ..d },
        ),
        (
            "tables",
            XlsxLimits { max_tables: 3, ..d },
            XlsxLimits { max_tables: 2, ..d },
        ),
        (
            "merges",
            XlsxLimits { max_merges: 3, ..d },
            XlsxLimits { max_merges: 2, ..d },
        ),
        (
            "formula refs",
            XlsxLimits {
                max_formula_refs: 2,
                ..d
            },
            XlsxLimits {
                max_formula_refs: 1,
                ..d
            },
        ),
        (
            "formula bytes",
            XlsxLimits {
                max_formula_bytes: 15,
                ..d
            },
            XlsxLimits {
                max_formula_bytes: 14,
                ..d
            },
        ),
        (
            "string bytes",
            XlsxLimits {
                max_string_bytes: 2,
                ..d
            },
            XlsxLimits {
                max_string_bytes: 1,
                ..d
            },
        ),
    ];
    for (what, at, past) in &cases {
        read_with(&bytes, at).unwrap_or_else(|e| panic!("{what}: refused at the edge: {e}"));
        match read_with(&bytes, past) {
            Err(XlsxError::OverLimit { .. }) => {}
            other => panic!("{what}: past the edge: {other:?}"),
        }
    }
    let mut p = d;
    p.package.max_file = bytes.len() - 1;
    assert_eq!(read_with(&bytes, &p).unwrap_err().code(), "too_large");
    println!("refusals: {} limits at their edges", cases.len() + 1);
}

#[test]
fn damage_never_panics() {
    let mut b = Book::new(vec![
        SheetSpec::new(
            "One",
            1,
            &[
                row(1, &[num("A1", "1"), sst("B1", 0), fcell("C1", "SUM(A1:B1)+Two!A1", "1")]),
                "<row r=\"2\"><c r=\"A2\"><f t=\"shared\" ref=\"A2:A3\" si=\"0\">A1*2</f><v>2</v></c></row><row r=\"3\"><c r=\"A3\"><f t=\"shared\" si=\"0\"/><v>4</v></c></row>".into(),
            ]
            .concat(),
        ),
        SheetSpec::new("Two", 2, &row(1, &[inline("A1", "x")])),
    ])
    .with_sst(&["s"]);
    b.sheets[0].tables = vec![table_xml(1, "T", "A1:B2", &["a", "b"])];
    b.names = vec!["<definedName name=\"N\">One!$A$1</definedName>".into()];
    for deflate in [false, true] {
        b.deflate = deflate;
        let good = b.bytes();
        read(&good).expect("the undamaged file reads");
        let mut g = Rng::new(7 + u64::from(deflate));
        let mut outcomes = 0;
        for cut in (0..good.len()).step_by(7) {
            let _ = read(&good[..cut]);
            outcomes += 1;
        }
        for _ in 0..2000 {
            let mut d = good.clone();
            for _ in 0..1 + g.below(4) {
                let i = g.below(d.len() as u64) as usize;
                d[i] ^= 1 << g.below(8);
            }
            let _ = read(&d);
            outcomes += 1;
        }
        println!("refusals: {outcomes} damaged files, no panic (deflate {deflate})");
    }
}
