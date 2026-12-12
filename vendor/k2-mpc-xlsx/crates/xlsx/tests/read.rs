//! The read model on our own generated workbooks: sheets, rows, cells and their values,
//! shared strings, styles, formulas (normal, shared, array, data table) with their R1C1 forms,
//! merged ranges, tables, defined names, and the keys. A random set (`random_books`) checks the
//! model against what the generator wrote.

mod support;

use k2_mpc_xlsx::addr::{Area, CellRef};
use k2_mpc_xlsx::formula::SheetRef;
use k2_mpc_xlsx::model::{FormulaKind, SheetKind, TextSource, Value, Visibility};
use k2_mpc_xlsx::{read, Workbook};
use support::*;

fn at(s: &str) -> CellRef {
    CellRef::parse(s).unwrap()
}

fn value(wb: &Workbook, sheet: usize, a: &str) -> Value {
    wb.sheets[sheet]
        .cell(at(a))
        .unwrap_or_else(|| panic!("no cell {a}"))
        .value
        .clone()
}

fn text(t: &str, source: TextSource) -> Value {
    Value::Text {
        text: t.to_owned(),
        source,
    }
}

#[test]
fn values_of_every_type_read_with_their_styles() {
    let data = [
        row(
            1,
            &[
                num("A1", "42"),
                num("B1", "-1.5E-3"),
                sst("C1", 1),
                inline("D1", "in <line>"),
                "<c r=\"E1\" t=\"b\"><v>1</v></c>".into(),
                "<c r=\"F1\" t=\"e\"><v>#DIV/0!</v></c>".into(),
                "<c r=\"G1\" t=\"d\"><v>2024-02-29T00:00:00</v></c>".into(),
                "<c r=\"H1\" s=\"3\"/>".into(),
                "<c r=\"I1\" t=\"str\"><f>\"a\"&amp;\"b\"</f><v>ab</v></c>".into(),
            ],
        ),
        "<row r=\"3\" s=\"2\" customFormat=\"1\" ht=\"30\" customHeight=\"1\" hidden=\"1\"><c r=\"B3\" s=\"1\"><v>7</v></c></row>".to_owned(),
    ]
    .concat();
    let mut b = Book::one(&data).with_sst(&["zero", "one"]);
    b.styles = Some(4);
    let wb = read(&b.bytes()).expect("reads");
    assert_eq!(wb.sheets.len(), 1);
    let s = &wb.sheets[0];
    assert_eq!(
        (s.name.as_str(), s.sheet_id, s.key.as_str()),
        ("Sheet1", 1, "s1")
    );
    assert_eq!(s.kind, SheetKind::Worksheet);
    assert_eq!(s.state, Visibility::Visible);
    assert_eq!(value(&wb, 0, "A1"), Value::Number("42".into()));
    assert_eq!(value(&wb, 0, "B1"), Value::Number("-1.5E-3".into()));
    assert_eq!(value(&wb, 0, "C1"), text("one", TextSource::Shared(1)));
    assert_eq!(value(&wb, 0, "D1"), text("in <line>", TextSource::Inline));
    assert_eq!(value(&wb, 0, "E1"), Value::Bool(true));
    assert_eq!(value(&wb, 0, "F1"), Value::Error("#DIV/0!".into()));
    assert_eq!(
        value(&wb, 0, "G1"),
        Value::Date("2024-02-29T00:00:00".into())
    );
    assert_eq!(value(&wb, 0, "H1"), Value::Empty);
    assert_eq!(s.cell(at("H1")).unwrap().style, Some(3));
    assert_eq!(value(&wb, 0, "I1"), text("ab", TextSource::Formula));
    assert_eq!(
        s.cell(at("I1")).unwrap().formula.as_ref().unwrap().text,
        "\"a\"&\"b\""
    );
    assert_eq!(wb.cell_formats, Some(4));
    let r3 = &s.rows[1];
    assert_eq!(r3.index, 3);
    assert_eq!(r3.style, Some(2));
    assert_eq!(r3.height.as_deref(), Some("30"));
    assert!(r3.hidden);
    assert_eq!(s.cell(at("B3")).unwrap().style, Some(1));
    assert_eq!(s.cell(at("A2")), None);
}

#[test]
fn shared_strings_join_runs_drop_phonetics_and_undo_escapes() {
    let mut b = Book::one(&row(1, &[sst("A1", 0), sst("A2", 1), sst("A3", 2)]));
    b.sheets[0].data = [
        row(1, &[sst("A1", 0)]),
        row(2, &[sst("A2", 1)]),
        row(3, &[sst("A3", 2)]),
    ]
    .concat();
    b.sst = Some(vec![
        "<si><r><rPr><b/></rPr><t>Bold</t></r><r><t xml:space=\"preserve\"> plain</t></r></si>".into(),
        "<si><t>kanji</t><rPh sb=\"0\" eb=\"1\"><t>reading</t></rPh><phoneticPr fontId=\"1\"/></si>".into(),
        "<si><t>line_x000D_break _x005F_x0041_</t></si>".into(),
    ]);
    let wb = read(&b.bytes()).expect("reads");
    assert_eq!(
        wb.shared_strings,
        ["Bold plain", "kanji", "line\rbreak _x0041_"]
    );
    assert_eq!(
        value(&wb, 0, "A1"),
        text("Bold plain", TextSource::Shared(0))
    );
}

#[test]
fn rows_and_cells_without_positions_follow_on() {
    let data = "<row r=\"2\"><c><v>1</v></c><c><v>2</v></c><c r=\"E2\"><v>3</v></c><c><v>4</v></c></row><row><c r=\"B3\"><v>5</v></c></row>";
    let wb = read(&Book::one(data).bytes()).expect("reads");
    let s = &wb.sheets[0];
    let got: Vec<(u32, Vec<u32>)> = s
        .rows
        .iter()
        .map(|r| (r.index, r.cells.iter().map(|c| c.col).collect()))
        .collect();
    assert_eq!(got, [(2, vec![1, 2, 5, 6]), (3, vec![2])]);
    assert_eq!(value(&wb, 0, "F2"), Value::Number("4".into()));
}

#[test]
fn shared_formulas_take_the_group_text_shifted_and_share_one_r1c1() {
    let data = [
        row(1, &[num("A1", "1"), num("B1", "10")]),
        "<row r=\"2\"><c r=\"C2\"><f t=\"shared\" ref=\"C2:D4\" si=\"0\">A1+$B$1+B$1+Other!A1</f><v>0</v></c><c r=\"D2\"><f t=\"shared\" si=\"0\"/><v>0</v></c></row>".to_owned(),
        "<row r=\"3\"><c r=\"C3\"><f t=\"shared\" si=\"0\"/><v>0</v></c></row>".to_owned(),
        "<row r=\"4\"><c r=\"D4\"><f t=\"shared\" si=\"0\">IGNORED</f><v>0</v></c></row>".to_owned(),
    ]
    .concat();
    let b = Book::new(vec![
        SheetSpec::new("Sheet1", 1, &data),
        SheetSpec::new("Other", 2, &row(1, &[num("A1", "0")])),
    ]);
    let wb = read(&b.bytes()).expect("reads");
    let s = &wb.sheets[0];
    let f = |a: &str| s.cell(at(a)).unwrap().formula.clone().unwrap();
    assert_eq!(f("C2").text, "A1+$B$1+B$1+Other!A1");
    assert_eq!(
        f("C2").kind,
        FormulaKind::Shared {
            si: 0,
            master: true,
            range: Area::parse("C2:D4")
        }
    );
    assert_eq!(f("D2").text, "B1+$B$1+C$1+Other!B1");
    assert_eq!(f("C3").text, "A2+$B$1+B$1+Other!A2");
    assert_eq!(
        f("D4").text,
        "B3+$B$1+C$1+Other!B3",
        "a member's own text is ignored"
    );
    assert!(matches!(
        f("D4").kind,
        FormulaKind::Shared {
            si: 0,
            master: false,
            range: None
        }
    ));
    let r = f("C2").r1c1;
    assert_eq!(r, "R[-1]C[-2]+R1C2+R1C[-1]+Other!R[-1]C[-2]");
    for a in ["D2", "C3", "D4"] {
        assert_eq!(f(a).r1c1, r, "{a}: one group, one R1C1 form");
    }
}

#[test]
fn array_and_data_table_formulas_keep_their_kind() {
    let data = [
        "<row r=\"1\"><c r=\"A1\"><f t=\"array\" ref=\"A1:A3\">B1:B3*2</f><v>2</v></c></row>",
        "<row r=\"5\"><c r=\"B5\"><f t=\"dataTable\" ref=\"B5:C6\" dt2D=\"0\" dtr=\"0\" r1=\"A1\"/><v>1</v></c></row>",
    ]
    .concat();
    let wb = read(&Book::one(&data).bytes()).expect("reads");
    let s = &wb.sheets[0];
    let a = s.cell(at("A1")).unwrap().formula.clone().unwrap();
    assert_eq!(
        a.kind,
        FormulaKind::Array {
            range: Area::parse("A1:A3").unwrap()
        }
    );
    assert_eq!(a.r1c1, "RC[1]:R[2]C[1]*2");
    let d = s.cell(at("B5")).unwrap().formula.clone().unwrap();
    assert_eq!(d.kind, FormulaKind::DataTable);
    assert_eq!(d.text, "");
}

#[test]
fn sheets_keep_order_state_and_kind_and_are_keyed_by_sheet_id() {
    let mut hidden = SheetSpec::new("Hidden one", 9, "");
    hidden.state = Some("hidden".into());
    let mut very = SheetSpec::new("Deep", 4, "");
    very.state = Some("veryHidden".into());
    let b = Book::new(vec![
        SheetSpec::new("Zeta", 3, ""),
        hidden,
        SheetSpec::chart("Chart", 12),
        very,
    ]);
    let wb = read(&b.bytes()).expect("reads");
    let got: Vec<(&str, &str, Visibility, SheetKind)> = wb
        .sheets
        .iter()
        .map(|s| (s.name.as_str(), s.key.as_str(), s.state, s.kind))
        .collect();
    assert_eq!(
        got,
        [
            ("Zeta", "s3", Visibility::Visible, SheetKind::Worksheet),
            ("Hidden one", "s9", Visibility::Hidden, SheetKind::Worksheet),
            ("Chart", "s12", Visibility::Visible, SheetKind::Chartsheet),
            ("Deep", "s4", Visibility::VeryHidden, SheetKind::Worksheet),
        ]
    );
    assert!(wb.sheets[2].rows.is_empty());
}

#[test]
fn tables_merges_columns_and_names_read() {
    let mut s1 = SheetSpec::new(
        "Data",
        1,
        &[
            row(1, &[inline("A1", "Item"), inline("B1", "Qty")]),
            row(2, &[inline("A2", "x"), num("B2", "3")]),
        ]
        .concat(),
    );
    s1.before = "<dimension ref=\"A1:B2\"/><cols><col min=\"1\" max=\"1\" width=\"20\" customWidth=\"1\"/><col min=\"3\" max=\"5\" style=\"1\" hidden=\"1\"/></cols>".into();
    s1.after = "<mergeCells count=\"1\"><mergeCell ref=\"D7:F9\"/></mergeCells>".into();
    s1.tables = vec![table_xml(5, "Stock", "A1:B2", &["Item", "Qty"])];
    let mut b = Book::new(vec![s1, SheetSpec::new("Two", 2, "")]);
    b.names = vec![
        "<definedName name=\"Total\">Data!$B$2</definedName>".into(),
        "<definedName name=\"_xlnm.Print_Area\" localSheetId=\"0\" hidden=\"1\">Data!$A$1:$B$2</definedName>".into(),
        "<definedName name=\"Rel\">Two!A1</definedName>".into(),
    ];
    let wb = read(&b.bytes()).expect("reads");
    let s = &wb.sheets[0];
    assert_eq!(s.dimension.as_deref(), Some("A1:B2"));
    assert_eq!(s.cols.len(), 2);
    assert_eq!(
        (
            s.cols[1].min,
            s.cols[1].max,
            s.cols[1].style,
            s.cols[1].hidden
        ),
        (3, 5, Some(1), true)
    );
    assert_eq!(s.cols[0].width.as_deref(), Some("20"));
    assert_eq!(s.merges, [Area::parse("D7:F9").unwrap()]);
    assert_eq!(s.tables, [0]);
    let t = &wb.tables[0];
    assert_eq!((t.id, t.name.as_str(), t.sheet), (5, "Stock", 0));
    assert_eq!(t.area, Area::parse("A1:B2").unwrap());
    let cols: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(cols, ["Item", "Qty"]);
    assert_eq!((t.header_rows, t.totals_rows), (1, 0));
    assert_eq!(wb.names.len(), 3);
    let n = &wb.names[1];
    assert_eq!(
        (n.name.as_str(), n.scope, n.hidden),
        ("_xlnm.Print_Area", Some(0), true)
    );
    assert_eq!(n.r1c1, "Data!R1C1:R2C2");
    assert_eq!(wb.names[0].refs[0].sheet, SheetRef::Sheet("Data".into()));
    assert_eq!(wb.names[2].r1c1, "Two!RC", "relative to A1");
}

#[test]
fn every_written_row_and_every_referenced_position_has_a_key() {
    let mut s1 = SheetSpec::new(
        "One",
        1,
        &[
            row(2, &[fcell("B2", "SUM(D10:D20)+Two!C5+$F:$F+7:7", "0")]),
            row(4, &[num("A4", "1")]),
        ]
        .concat(),
    );
    s1.after = "<mergeCells count=\"1\"><mergeCell ref=\"H30:I31\"/></mergeCells>".into();
    let mut b = Book::new(vec![
        s1,
        SheetSpec::new("Two", 2, &row(1, &[num("A1", "1")])),
    ]);
    b.names = vec!["<definedName name=\"N\">One!$K$50</definedName>".into()];
    let wb = read(&b.bytes()).expect("reads");
    let one = &wb.sheets[0];
    let rows: Vec<(u32, &str)> = one
        .row_axis
        .entries()
        .iter()
        .map(|(p, k)| (*p, k.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (2, "r1"),
            (4, "r2"),
            (7, "r3"),
            (10, "r4"),
            (20, "r5"),
            (30, "r6"),
            (31, "r7"),
            (50, "r8")
        ]
    );
    let cols: Vec<u32> = one.col_axis.entries().iter().map(|e| e.0).collect();
    assert_eq!(cols, [1, 2, 4, 6, 8, 9, 11]);
    assert_eq!(one.row_axis.next(), 9);
    assert_eq!(one.rows[0].key.as_str(), "r1");
    assert_eq!(one.rows[1].key.as_str(), "r2");
    let two = &wb.sheets[1];
    let rows: Vec<u32> = two.row_axis.entries().iter().map(|e| e.0).collect();
    assert_eq!(rows, [1, 5], "Two!C5 keys row 5 of Two");
    let f = one.cell(at("B2")).unwrap().formula.as_ref().unwrap();
    for r in &f.refs {
        let k = wb
            .keyed(r, Some(0))
            .expect("every reference into the workbook is keyed");
        assert!(!k.sheet.as_str().is_empty());
    }
    let k = wb.keyed(&f.refs[1], Some(0)).unwrap();
    assert_eq!(k.sheet.as_str(), "s2");
    assert_eq!(k.first.row.as_ref().map(|r| r.0.as_str()), Some("r2"));
    let k = wb.keyed(&f.refs[2], Some(0)).unwrap();
    assert_eq!(k.first.row, None, "a whole-column reference has no row");
    assert_eq!(
        k.first.col.as_ref().map(|c| (c.0.as_str(), c.1)),
        Some(("c4", true))
    );
}

#[test]
fn a_row_moved_down_keeps_its_normal_form() {
    let r = |n: u32| {
        row(
            n,
            &[
                num(&format!("A{n}"), "5"),
                fcell(&format!("B{n}"), &format!("A{n}*2+$A$1"), "10"),
            ],
        )
    };
    let before = read(&Book::one(&r(3)).bytes()).unwrap();
    let after = read(&Book::one(&[row(2, &[num("A2", "0")]), r(4)].concat()).bytes()).unwrap();
    let was = &before.sheets[0].rows[0];
    let now = &after.sheets[0].rows[1];
    assert_ne!(
        was.cells[1].formula.as_ref().unwrap().text,
        now.cells[1].formula.as_ref().unwrap().text
    );
    assert_eq!(was.normal_form(), now.normal_form());
    let other = read(&Book::one(&row(3, &[num("A3", "6")])).bytes()).unwrap();
    assert_ne!(other.sheets[0].rows[0].normal_form(), was.normal_form());
}

#[test]
fn byte_ranges_point_at_the_row_and_cell_elements() {
    let b = Book::one(
        &[
            row(1, &[num("A1", "1"), num("B1", "2")]),
            row(9, &[num("C9", "3")]),
        ]
        .concat(),
    );
    let bytes = b.bytes();
    let wb = read(&bytes).unwrap();
    let parts = b.parts();
    let sheet = parts
        .iter()
        .find(|p| p.0 == "xl/worksheets/sheet1.xml")
        .unwrap();
    let text = std::str::from_utf8(&sheet.1).unwrap();
    let s = &wb.sheets[0];
    assert_eq!(&text[s.rows[1].range.clone()], row(9, &[num("C9", "3")]));
    assert_eq!(&text[s.rows[0].cells[1].range.clone()], num("B1", "2"));
}

/// What one cell must read as: where, its value, its formula's text.
type Expect = (CellRef, Value, Option<String>);

/// A random workbook and what each sheet's cells must read as.
fn random_book(seed: u64) -> (Book, Vec<Vec<Expect>>) {
    let mut g = Rng::new(seed);
    let nsheets = 1 + g.below(3) as usize;
    let ids = [7u32, 2, 11];
    let mut strings: Vec<String> = Vec::new();
    let mut expect = Vec::new();
    let mut specs = Vec::new();
    for (s, &id) in ids.iter().enumerate().take(nsheets) {
        let mut data = String::new();
        let mut cells = Vec::new();
        let mut r = 0u32;
        let mut group = 0u32;
        for _ in 0..g.below(40) {
            // an implicit row number is the one after the last row's
            if g.chance(80) {
                r += 1 + g.below(4) as u32;
                data.push_str(&format!("<row r=\"{r}\">"));
            } else {
                r += 1;
                data.push_str("<row>");
            }
            let mut c = 0u32;
            for _ in 0..1 + g.below(6) {
                let rattr = if g.chance(85) {
                    c += 1 + g.below(3) as u32;
                    format!(" r=\"{}\"", CellRef { row: r, col: c })
                } else {
                    c += 1;
                    String::new()
                };
                let a = CellRef { row: r, col: c };
                let name = a.to_string();
                let (xml, v, f) = match g.below(7) {
                    0 => {
                        let n = format!("{}", g.below(100_000) as i64 - 50_000);
                        (format!("<c{rattr}><v>{n}</v></c>"), Value::Number(n), None)
                    }
                    1 => {
                        let t = format!("s{} {}", seed, g.below(1000));
                        let i = strings.len();
                        strings.push(t.clone());
                        (
                            format!("<c{rattr} t=\"s\"><v>{i}</v></c>"),
                            Value::Text {
                                text: t,
                                source: TextSource::Shared(i as u32),
                            },
                            None,
                        )
                    }
                    2 => {
                        let t = format!("i&<{}>", g.below(1000));
                        (
                            format!("<c{rattr} t=\"inlineStr\"><is><t>{}</t></is></c>", esc(&t)),
                            Value::Text {
                                text: t,
                                source: TextSource::Inline,
                            },
                            None,
                        )
                    }
                    3 => {
                        let b = g.chance(50);
                        (
                            format!("<c{rattr} t=\"b\"><v>{}</v></c>", u8::from(b)),
                            Value::Bool(b),
                            None,
                        )
                    }
                    4 => {
                        let target = CellRef {
                            row: 1 + g.below(50) as u32,
                            col: 1 + g.below(20) as u32,
                        };
                        let f = format!("{}*2+SUM($A$1:{})", target, target);
                        (
                            format!("<c{rattr}><f>{}</f><v>1</v></c>", esc(&f)),
                            Value::Number("1".into()),
                            Some(f),
                        )
                    }
                    5 if r > 1 => {
                        // a one-member shared group: its own text
                        group += 1;
                        let f = format!("A{}+1", r - 1);
                        (
                            format!("<c{rattr}><f t=\"shared\" ref=\"{name}\" si=\"{group}\">{f}</f><v>2</v></c>"),
                            Value::Number("2".into()),
                            Some(f),
                        )
                    }
                    _ => (format!("<c{rattr} s=\"1\"/>"), Value::Empty, None),
                };
                data.push_str(&xml);
                cells.push((a, v, f));
            }
            data.push_str("</row>");
        }
        expect.push(cells);
        specs.push(SheetSpec::new(&format!("Sheet {s}"), id, &data));
    }
    let mut b = Book::new(specs);
    b.sst = Some(strings.iter().map(|s| si(s)).collect());
    b.deflate = g.chance(50);
    (b, expect)
}

#[test]
fn random_books_read_as_generated() {
    for seed in 1..=64u64 {
        let (b, expect) = random_book(seed);
        let wb = read(&b.bytes()).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert_eq!(wb.sheets.len(), expect.len(), "seed {seed}");
        for (s, cells) in expect.iter().enumerate() {
            let sheet = &wb.sheets[s];
            assert_eq!(sheet.cell_count(), cells.len(), "seed {seed} sheet {s}");
            for (a, v, f) in cells {
                let c = sheet
                    .cell(*a)
                    .unwrap_or_else(|| panic!("seed {seed}: no {a}"));
                assert_eq!(&c.value, v, "seed {seed} {a}");
                assert_eq!(
                    c.formula.as_ref().map(|f| f.text.clone()),
                    f.clone(),
                    "seed {seed} {a}"
                );
            }
            let keys: Vec<&str> = sheet.rows.iter().map(|r| r.key.as_str()).collect();
            let mut sorted = keys.clone();
            sorted.dedup();
            assert_eq!(keys.len(), sorted.len(), "seed {seed}: row keys are unique");
            for r in &sheet.rows {
                assert_eq!(sheet.row_key(r.index), Some(&r.key));
                for c in &r.cells {
                    assert!(
                        sheet.col_key(c.col).is_some(),
                        "seed {seed}: every cell's column is keyed"
                    );
                    if let Some(f) = &c.formula {
                        for x in &f.refs {
                            assert!(
                                wb.keyed(x, Some(s)).is_some(),
                                "seed {seed}: {} keyed",
                                f.text
                            );
                        }
                    }
                }
            }
        }
    }
}
