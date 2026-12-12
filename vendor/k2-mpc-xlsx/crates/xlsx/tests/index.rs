//! The pack's index of generated workbooks: the tree, keys, attributes, hashes, the node budget
//! and refusals; every draft is checked by the kit's own shape check and wire round trip. The
//! kit side (minted keys carried, native keys kept) is in `pack_session.rs`.

mod support;

use k2_mpc_base::index::{
    DraftNode, IndexDraft, IndexLimits, IndexOutcome, IndexRefused, INDEX_TEXT_MAX,
};
use k2_mpc_base::session::BlobPack;
use k2_mpc_xlsx::index::{draft_of, FORMAT, NODE_BUDGET, PACK, VERBS};
use k2_mpc_xlsx::{index_xlsx, read, XlsxPack};
use support::*;

fn limits() -> IndexLimits {
    IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX)
}

fn index_with(bytes: &[u8], limits: &IndexLimits) -> Result<IndexDraft, IndexRefused> {
    index_xlsx(&mut &bytes[..], bytes.len() as u64, limits)
}

/// The draft, after the kit's shape check and a wire round trip give it back unchanged.
fn draft(bytes: &[u8]) -> IndexDraft {
    let d = index_with(bytes, &limits()).expect("the workbook indexes");
    let wire = IndexOutcome::Draft(d.clone())
        .to_wire(&limits())
        .expect("the kit accepts the draft's shape");
    match IndexOutcome::from_wire(&wire, &limits()).expect("the wire form decodes") {
        IndexOutcome::Draft(back) => assert_eq!(back, d, "the wire round trip keeps the draft"),
        other => panic!("not a draft: {other:?}"),
    }
    d
}

fn node<'a>(d: &'a IndexDraft, key: &str) -> &'a DraftNode {
    d.nodes
        .iter()
        .find(|n| n.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no node {key}"))
}

/// Two sheets: `Data` (id 3, a table, a scoped name, a formula, a merge), `Two` (id 8); a
/// global name.
fn sample(data_name: &str, b2: &str) -> Book {
    let mut s1 = SheetSpec::new(
        data_name,
        3,
        &[
            row(1, &[inline("A1", "Item"), inline("B1", "Qty")]),
            row(2, &[inline("A2", "x"), num("B2", b2)]),
            row(4, &[fcell("C4", "SUM(B2:B3)*2", "0")]),
        ]
        .concat(),
    );
    s1.after = "<mergeCells count=\"1\"><mergeCell ref=\"E5:F6\"/></mergeCells>".into();
    s1.tables = vec![table_xml(5, "Stock", "A1:B2", &["Item", "Qty"])];
    let mut b = Book::new(vec![
        s1,
        SheetSpec::new("Two", 8, &row(1, &[num("A1", "1")])),
    ]);
    b.names = vec![
        format!("<definedName name=\"Total\">'{data_name}'!$B$2</definedName>"),
        "<definedName name=\"Local\" localSheetId=\"0\">$A$1</definedName>".into(),
    ];
    b
}

#[test]
fn the_spec_names_the_pack_its_format_and_verbs() {
    let spec = XlsxPack.index_spec().expect("the pack indexes");
    assert_eq!((spec.pack, spec.format), (PACK, FORMAT));
    assert_eq!(spec.verbs, &VERBS);
    assert_eq!(VERBS.list, "sheet list");
    assert_eq!(VERBS.export, None);
    assert_eq!(NODE_BUDGET, 16_384);
}

#[test]
fn the_tree_is_workbook_sheets_summaries_tables_and_names() {
    let d = draft(&sample("Data", "3").bytes());
    assert_eq!(d.source, "xlsx-1");
    let got: Vec<(&str, Option<&str>, Option<u32>, &str)> = d
        .nodes
        .iter()
        .map(|n| (n.kind.as_str(), n.key.as_deref(), n.parent, n.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("workbook", None, None, "workbook"),
            ("sheet", Some("@sheet:3"), Some(0), "Data"),
            ("rows", Some("@sheet:3/rows:all"), Some(1), "rows"),
            ("cols", Some("@sheet:3/cols:all"), Some(1), "columns"),
            ("table", Some("@table:5"), Some(1), "Stock"),
            ("name", Some("@sheet:3/name:Local"), Some(1), "Local"),
            ("sheet", Some("@sheet:8"), Some(0), "Two"),
            ("rows", Some("@sheet:8/rows:all"), Some(6), "rows"),
            ("cols", Some("@sheet:8/cols:all"), Some(6), "columns"),
            ("name", Some("@name:Total"), Some(0), "Total"),
        ]
    );
    let s = node(&d, "@sheet:3");
    let attr = |n: &DraftNode, k: &str| n.attrs.get(k).cloned().unwrap_or_default();
    assert_eq!(attr(s, "rows"), "3");
    assert_eq!(attr(s, "cells"), "5");
    assert_eq!(attr(s, "formulas"), "1");
    assert_eq!(attr(s, "merges"), "1");
    assert_eq!(attr(s, "used"), "A1:C4");
    assert_eq!(attr(s, "kind"), "worksheet");
    assert!(s.content.is_some());
    let r = node(&d, "@sheet:3/rows:all");
    assert_eq!(
        (attr(r, "written"), attr(r, "first"), attr(r, "last")),
        ("3".into(), "1".into(), "4".into())
    );
    // rows 1, 2, 4 written; 3 (B2:B3), 5 and 6 (the merge) referenced
    assert_eq!(attr(r, "keyed"), "6");
    let c = node(&d, "@sheet:3/cols:all");
    assert_eq!(
        (attr(c, "with_cells"), attr(c, "first"), attr(c, "last")),
        ("3".into(), "A".into(), "C".into())
    );
    let t = node(&d, "@table:5");
    assert_eq!(t.text.as_deref(), Some("Item\nQty"));
    assert_eq!(
        (attr(t, "ref"), attr(t, "columns")),
        ("A1:B2".into(), "2".into())
    );
    let n = node(&d, "@name:Total");
    assert_eq!(attr(n, "refers_to"), "'Data'!$B$2");
    assert_eq!(attr(n, "r1c1"), "'Data'!R2C2");
    assert_eq!(d.attrs.get("sheets").map(String::as_str), Some("2"));
    assert_eq!(d.nodes[0].attrs.get("names").map(String::as_str), Some("2"));
}

#[test]
fn hidden_sheets_and_names_are_not_visible() {
    let mut b = sample("Data", "3");
    b.sheets[1].state = Some("veryHidden".into());
    b.names[0] = "<definedName name=\"Total\" hidden=\"1\">Two!$A$1</definedName>".into();
    let d = draft(&b.bytes());
    let s = node(&d, "@sheet:8");
    assert!(!s.visible);
    assert!(s.flags.contains("very_hidden"));
    assert!(!node(&d, "@name:Total").visible);
    assert!(node(&d, "@sheet:3").visible);
}

#[test]
fn hashes_follow_what_changed() {
    let base = draft(&sample("Data", "3").bytes());
    // a value: the sheet's content and its rows' content move, its record doesn't
    let value = draft(&sample("Data", "4").bytes());
    let (a, b) = (node(&base, "@sheet:3"), node(&value, "@sheet:3"));
    assert_eq!(a.record, b.record);
    assert_ne!(a.content, b.content);
    assert_ne!(
        node(&base, "@sheet:3/rows:all").content,
        node(&value, "@sheet:3/rows:all").content
    );
    assert_eq!(
        node(&base, "@sheet:8").content,
        node(&value, "@sheet:8").content,
        "the other sheet"
    );
    assert_ne!(
        node(&base, "@table:5").content,
        node(&value, "@table:5").content,
        "B2 is in the table"
    );
    // a rename: the record moves, the key and the content stay
    let renamed = draft(&sample("Renamed", "3").bytes());
    let c = node(&renamed, "@sheet:3");
    assert_eq!(c.name, "Renamed");
    assert_ne!(a.record, c.record);
    assert_eq!(a.content, c.content);
}

#[test]
fn rows_that_only_moved_keep_the_rows_content() {
    let at = |n: u32| {
        Book::one(&row(
            n,
            &[
                num(&format!("A{n}"), "1"),
                fcell(&format!("B{n}"), &format!("A{n}+1"), "2"),
            ],
        ))
        .bytes()
    };
    let (a, b) = (draft(&at(3)), draft(&at(7)));
    let (ra, rb) = (node(&a, "@sheet:1/rows:all"), node(&b, "@sheet:1/rows:all"));
    assert_eq!(ra.content, rb.content, "the same rows, moved");
    assert_ne!(ra.record, rb.record, "at other positions");
    assert_ne!(node(&a, "@sheet:1").content, node(&b, "@sheet:1").content);
}

#[test]
fn a_workbook_over_the_node_budget_is_not_indexed() {
    let b = sample("Data", "3");
    let wb = read(&b.bytes()).unwrap();
    // 1 + 3 × 2 sheets + 1 table + 2 names
    let small = IndexLimits::new(9, 64, 64 << 20, INDEX_TEXT_MAX);
    match draft_of(&wb, &small) {
        Err(IndexRefused::TooManyNodes { count, limit }) => assert_eq!((count, limit), (10, 9)),
        other => panic!("not refused: {other:?}"),
    }
    let exact = IndexLimits::new(10, 64, 64 << 20, INDEX_TEXT_MAX);
    assert_eq!(draft_of(&wb, &exact).unwrap().nodes.len(), 10);
    let shallow = IndexLimits::new(100, 1, 64 << 20, INDEX_TEXT_MAX);
    assert!(matches!(
        draft_of(&wb, &shallow),
        Err(IndexRefused::TooDeep { depth: 2, limit: 1 })
    ));
}

#[test]
fn table_text_is_cut_to_the_limit_and_flagged() {
    let cols: Vec<String> = (0..10).map(|i| format!("Column number {i}")).collect();
    let names: Vec<&str> = cols.iter().map(String::as_str).collect();
    let mut s = SheetSpec::new("T", 1, &row(1, &[num("A1", "1")]));
    s.tables = vec![table_xml(1, "Wide", "A1:J2", &names)];
    let tight = IndexLimits::new(100, 64, 64 << 20, 20);
    let d = index_with(&Book::new(vec![s]).bytes(), &tight).unwrap();
    let t = node(&d, "@table:1");
    assert!(t.text.as_ref().unwrap().len() <= 20);
    assert!(t.flags.contains("text_truncated"));
}

#[test]
fn refusals_hold_no_file_content() {
    let r = |b: &[u8]| index_with(b, &limits()).expect_err("refused");
    // not this pack's: macros, encrypted
    let mut m = Book::one("");
    m.extra
        .push(("xl/vbaProject.bin".into(), None, b"\x00\x01".to_vec()));
    assert!(matches!(r(&m.bytes()), IndexRefused::Unsupported));
    let mut cfb = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    cfb.extend([0u8; 504]);
    assert!(matches!(r(&cfb), IndexRefused::Unsupported));
    // malformed: a fixed reason, never the sheet's name
    let b = Book::new(vec![
        SheetSpec::new("PRIVATE-NAME", 1, ""),
        SheetSpec::new("private-name", 2, ""),
    ]);
    match r(&b.bytes()) {
        IndexRefused::Unreadable { why } => {
            assert_eq!(why, "the workbook breaks a rule of the format");
        }
        other => panic!("{other:?}"),
    }
    match r(b"not a zip at all") {
        IndexRefused::Unreadable { why } => assert!(why.starts_with("the package: "), "{why}"),
        other => panic!("{other:?}"),
    }
    // a size over the reader's limit is refused before reading
    match index_xlsx(&mut &b""[..], u64::MAX, &limits()) {
        Err(IndexRefused::Unreadable { why }) => assert!(why.contains("size")),
        other => panic!("{other:?}"),
    }
}
