//! Byte-exact pass-through: an untouched workbook goes through the shared package layer and
//! comes back as the same bytes, stored or deflated, whatever it holds; and what the model
//! points at (row and cell byte ranges) is the part's own text.

mod support;

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::{passthrough, read, XlsxLimits};
use support::*;

fn books() -> Vec<(&'static str, Book)> {
    let mut full = Book::new(vec![
        SheetSpec::new(
            "Data",
            3,
            &[
                row(1, &[inline("A1", "Item"), inline("B1", "Qty"), sst("C1", 0)]),
                row(2, &[inline("A2", "x"), num("B2", "3"), fcell("C2", "B2*2", "6")]),
                "<row r=\"3\"><c r=\"C3\"><f t=\"shared\" ref=\"C3:C4\" si=\"0\">B3*2</f><v>0</v></c></row><row r=\"4\"><c r=\"C4\"><f t=\"shared\" si=\"0\"/><v>0</v></c></row>".into(),
            ]
            .concat(),
        ),
        SheetSpec::chart("Chart", 9),
        SheetSpec::new("Empty", 4, ""),
    ])
    .with_sst(&["shared"]);
    full.sheets[0].before =
        "<dimension ref=\"A1:C4\"/><cols><col min=\"1\" max=\"2\" width=\"12\"/></cols>".into();
    full.sheets[0].after = "<mergeCells count=\"1\"><mergeCell ref=\"E1:F2\"/></mergeCells>".into();
    full.sheets[0].tables = vec![table_xml(1, "T", "A1:B2", &["Item", "Qty"])];
    full.names = vec!["<definedName name=\"Q\">Data!$B$2</definedName>".into()];
    full.date1904 = true;
    vec![
        ("empty sheet", Book::one("")),
        ("one value", Book::one(&row(1, &[num("A1", "1")]))),
        ("full", full),
    ]
}

#[test]
fn an_untouched_workbook_writes_back_byte_for_byte() {
    let l = XlsxLimits::default();
    let mut n = 0;
    for (name, mut b) in books() {
        for deflate in [false, true] {
            b.deflate = deflate;
            let bytes = b.bytes();
            let back = passthrough(&bytes, &l).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(back == bytes, "{name} (deflate {deflate}): not byte-exact");
            assert_eq!(read(&back).unwrap(), read(&bytes).unwrap());
            n += 1;
        }
    }
    println!("passthrough: {n} generated workbooks byte-exact");
}

/// Writes our generated workbooks to `XLSX_FIXTURES_OUT`, for the shared external checkers (a
/// build node runs `../k2-mpc-ooxml/checkers/run.sh` on the folder); skipped otherwise. A
/// chart sheet is left out: the generator writes it without the drawing a real one has.
#[test]
fn generated_workbooks_for_the_external_checkers() {
    let Some(dir) = std::env::var_os("XLSX_FIXTURES_OUT") else {
        println!("passthrough: fixtures not written (XLSX_FIXTURES_OUT is not set)");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut n = 0;
    for (name, mut b) in books() {
        b.sheets.retain(|s| s.kind == Kind::Work);
        for deflate in [false, true] {
            b.deflate = deflate;
            let how = if deflate { "deflated" } else { "stored" };
            let file = format!("{}-{how}.xlsx", name.replace(' ', "-"));
            std::fs::write(dir.join(file), b.bytes()).unwrap();
            n += 1;
        }
    }
    println!("passthrough: {n} generated workbooks written for the checkers");
}

#[test]
fn row_and_cell_ranges_are_the_parts_own_text() {
    let (_, b) = books().pop().unwrap();
    let bytes = b.bytes();
    let wb = read(&bytes).unwrap();
    let pkg = OpcPackage::open(&bytes, &XlsxLimits::default().package).unwrap();
    for s in &wb.sheets {
        let key = s.part.to_ascii_lowercase();
        let text = std::str::from_utf8(pkg.content(&key).unwrap()).unwrap();
        for r in &s.rows {
            let t = &text[r.range.clone()];
            assert!(t.starts_with("<row") && t.ends_with("</row>"), "{t}");
            for c in &r.cells {
                assert!(text[c.range.clone()].starts_with("<c "));
                assert!(r.range.start <= c.range.start && c.range.end <= r.range.end);
            }
        }
    }
}
