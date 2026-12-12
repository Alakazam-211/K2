//! The empty workbook's rows (`hooks::empty_doc`, `template::empty_workbook`), as functions the
//! test file and the mutants both run: each returns its first failed check as an error that
//! names the row and the check.

use std::collections::BTreeMap;

use k2_mpc_base::index::{IndexLimits, INDEX_TEXT_MAX};
use k2_mpc_opc::package::problems;
use k2_mpc_xlsx::hooks::{self, HookError, EMPTY_DOC_OPTIONS};
use k2_mpc_xlsx::model::{SheetKind, Visibility};
use k2_mpc_xlsx::read::{open_package, passthrough};
use k2_mpc_xlsx::template::{self, DEFAULT_SHEET};
use k2_mpc_xlsx::verbs::{apply, read_verb, version_of, CellValue, Edit, ReadVerb};
use k2_mpc_xlsx::{index_xlsx, read, XlsxLimits};

/// The host's options from pairs.
pub fn opts(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
    kv.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// The empty workbooks the rows and the checkers take: the default sheet name and a named one,
/// by file name.
pub fn files() -> Vec<(String, Vec<u8>)> {
    [("empty-default", None), ("empty-named", Some("Budget 2"))]
        .into_iter()
        .map(|(name, sheet)| {
            let o = sheet.map_or_else(BTreeMap::new, |s| opts(&[("sheet", s)]));
            let bytes = hooks::empty_doc("xlsx", &format!("{name}.xlsx"), &o)
                .unwrap_or_else(|e| panic!("{name}: the empty workbook: {e:?}"));
            (format!("{name}.xlsx"), bytes)
        })
        .collect()
}

fn want(row: &str, ok: bool, what: impl std::fmt::Display) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {what}"))
    }
}

/// empty_doc_reads_back: each empty workbook reads through this pack's reader as one visible
/// worksheet, named as asked, with no cell, row, column format, merge, table, defined name or
/// shared string, and the styles part's one cell format; the package has no problem (every
/// part typed, every relationship's target there) and writes back to its own bytes; the
/// structure index holds the workbook, the sheet and its row and column summaries; the read
/// verb finds no cell; and the verbs work on it (a value set and read back, a number format, a
/// second sheet).
pub fn row_reads_back() -> Result<(), String> {
    let row = "empty_doc_reads_back";
    let l = XlsxLimits::default();
    for (sheet, o) in [
        (DEFAULT_SHEET, opts(&[])),
        ("Sheet1", opts(&[("sheet", "Sheet1")])),
        ("Q1 & Q2 <draft>", opts(&[("sheet", "Q1 & Q2 <draft>")])),
    ] {
        let bytes = hooks::empty_doc("xlsx", "book.xlsx", &o)
            .map_err(|e| format!("{row}: {sheet}: refused: {e:?}"))?;
        let wb = read(&bytes).map_err(|e| format!("{row}: {sheet}: doesn't read: {e}"))?;
        want(
            row,
            wb.sheets.len() == 1,
            format!("{sheet}: {} sheets, want 1", wb.sheets.len()),
        )?;
        let s = &wb.sheets[0];
        want(
            row,
            s.name == sheet
                && s.sheet_id == 1
                && s.kind == SheetKind::Worksheet
                && s.state == Visibility::Visible,
            format!(
                "{sheet}: the sheet is {:?} id {} {:?} {:?}",
                s.name, s.sheet_id, s.kind, s.state
            ),
        )?;
        want(
            row,
            s.cell_count() == 0 && s.rows.is_empty(),
            format!(
                "{sheet}: {} cells in {} rows, want none",
                s.cell_count(),
                s.rows.len()
            ),
        )?;
        want(
            row,
            s.cols.is_empty()
                && s.merges.is_empty()
                && s.tables.is_empty()
                && s.drawing.is_none()
                && s.notes.is_none(),
            format!("{sheet}: the sheet holds more than nothing: {s:?}"),
        )?;
        want(
            row,
            wb.names.is_empty()
                && wb.tables.is_empty()
                && wb.shared_strings.is_empty()
                && wb.shared_strings_part.is_none()
                && wb.cell_formats == Some(1)
                && wb.styles_part.is_some()
                && !wb.date1904,
            format!(
                "{sheet}: the workbook: names {}, tables {}, shared strings {:?}, cell formats {:?}, styles {:?}, date1904 {}",
                wb.names.len(),
                wb.tables.len(),
                wb.shared_strings_part,
                wb.cell_formats,
                wb.styles_part,
                wb.date1904
            ),
        )?;
        let pkg = open_package(&bytes, &l).map_err(|e| format!("{row}: {sheet}: package: {e}"))?;
        let parts: BTreeMap<String, (&str, &[u8])> = pkg
            .parts
            .iter()
            .map(|(k, x)| (k.clone(), (x.name.as_str(), x.content.as_slice())))
            .collect();
        let found = problems(&parts, &l.package);
        want(
            row,
            found.is_empty() && parts.len() == 6,
            format!("{sheet}: {} parts, package problems {found:?}", parts.len()),
        )?;
        want(
            row,
            passthrough(&bytes, &l).ok().as_deref() == Some(bytes.as_slice()),
            format!("{sheet}: the package doesn't write back to its own bytes"),
        )?;
        let il = IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX);
        let ix = index_xlsx(&mut &bytes[..], bytes.len() as u64, &il)
            .map_err(|e| format!("{row}: {sheet}: doesn't index: {e}"))?;
        let mut kinds: Vec<String> = ix.nodes.iter().map(|n| n.kind.clone()).collect();
        kinds.sort();
        want(
            row,
            kinds == ["cols", "rows", "sheet", "workbook"]
                && ix
                    .nodes
                    .iter()
                    .any(|n| n.kind == "sheet" && n.key.as_deref() == Some("@sheet:1")),
            format!("{sheet}: the index holds {kinds:?}"),
        )?;
        let v = version_of(&bytes);
        let rows = read_verb(
            &bytes,
            &ReadVerb::Rows {
                sheet: sheet.to_owned(),
                first: 1,
                last: 100,
            },
            &l,
        )
        .map_err(|e| format!("{row}: {sheet}: rows: {e}"))?;
        want(
            row,
            rows.cell_count() == 0 && rows.version == v,
            format!("{sheet}: rows 1-100 read {} cells", rows.cell_count()),
        )?;
        let set = apply(
            &bytes,
            &v,
            &Edit::SetValue {
                sheet: sheet.to_owned(),
                cell: "B2".into(),
                value: CellValue::Number("42".into()),
            },
            &l,
        )
        .map_err(|e| format!("{row}: {sheet}: cell set: {e}"))?;
        let got = read_verb(
            &set,
            &ReadVerb::Cells {
                sheet: sheet.to_owned(),
                range: "A1:C3".into(),
            },
            &l,
        )
        .map_err(|e| format!("{row}: {sheet}: cells after cell set: {e}"))?;
        want(
            row,
            got.cell_count() == 1,
            format!("{sheet}: after cell set, {} cells", got.cell_count()),
        )?;
        apply(
            &set,
            &version_of(&set),
            &Edit::SetNumberFormat {
                sheet: sheet.to_owned(),
                range: "B2".into(),
                format: "0.00".into(),
            },
            &l,
        )
        .map_err(|e| format!("{row}: {sheet}: number format: {e}"))?;
        let two = apply(
            &bytes,
            &v,
            &Edit::AddSheet {
                name: "Second".into(),
            },
            &l,
        )
        .map_err(|e| format!("{row}: {sheet}: sheet add: {e}"))?;
        let wb2 = read(&two).map_err(|e| format!("{row}: {sheet}: after sheet add: {e}"))?;
        want(
            row,
            wb2.sheets.len() == 2,
            format!("{sheet}: sheet add gave {} sheets", wb2.sheets.len()),
        )?;
    }
    println!(
        "{row}: the default name, Sheet1 named, and a name to escape: one empty sheet each, indexed, verbs work"
    );
    Ok(())
}

/// How a hook's answer reads in the table: `ok`, the code, `unsupported` or `unreadable`.
pub fn kind(r: &Result<Vec<u8>, HookError>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(HookError::Bad { code, .. }) => code.clone(),
        Err(HookError::Unreadable { .. }) => "unreadable".to_owned(),
        Err(HookError::Unsupported { .. }) => "unsupported".to_owned(),
    }
}

/// empty_doc_refusals: the same inputs give the same bytes (the name isn't written; the
/// default sheet is `Sheet1` and is the template's), another sheet name other bytes; an unknown
/// option is `unknown_option`, another extension unsupported (any case of `xlsx` is taken), a
/// sheet name the format doesn't allow `bad_sheet_name`.
pub fn row_refusals() -> Result<(), String> {
    let row = "empty_doc_refusals";
    want(
        row,
        EMPTY_DOC_OPTIONS == ["sheet"],
        format!("the options are {EMPTY_DOC_OPTIONS:?}"),
    )?;
    let make = |name: &str, kv: &[(&str, &str)]| {
        hooks::empty_doc("xlsx", name, &opts(kv)).map_err(|e| format!("{row}: refused: {e:?}"))
    };
    let a = make("a.xlsx", &[])?;
    want(
        row,
        make("a.xlsx", &[])? == a,
        "the same inputs, other bytes",
    )?;
    want(
        row,
        make("another name.xlsx", &[])? == a,
        "the name changed the bytes",
    )?;
    want(
        row,
        make("a.xlsx", &[("sheet", "Sheet1")])? == a,
        "Sheet1 named isn't the default",
    )?;
    want(
        row,
        template::empty_workbook(DEFAULT_SHEET).ok().as_ref() == Some(&a),
        "the hook's workbook isn't the template's",
    )?;
    want(
        row,
        make("a.xlsx", &[("sheet", "Data")])? != a,
        "another sheet name gave the default's bytes",
    )?;
    let long = "x".repeat(32);
    for (want_kind, ext, kv) in [
        ("unknown_option", "xlsx", vec![("sheets", "A")]),
        (
            "unknown_option",
            "xlsx",
            vec![("sheet", "A"), ("size", "4:3")],
        ),
        ("unsupported", "xls", vec![]),
        ("unsupported", "xlsm", vec![]),
        ("unsupported", "csv", vec![]),
        ("unsupported", "", vec![]),
        ("bad_sheet_name", "xlsx", vec![("sheet", "")]),
        ("bad_sheet_name", "xlsx", vec![("sheet", long.as_str())]),
        ("bad_sheet_name", "xlsx", vec![("sheet", "a/b")]),
        ("bad_sheet_name", "xlsx", vec![("sheet", "[x]")]),
        ("bad_sheet_name", "xlsx", vec![("sheet", "'quoted'")]),
        ("ok", "XLSX", vec![]),
        ("ok", "Xlsx", vec![("sheet", &long[..31])]),
    ] {
        let got = kind(&hooks::empty_doc(ext, "x", &opts(&kv)));
        want(
            row,
            got == want_kind,
            format!("{ext:?} {kv:?}: {got}, want {want_kind}"),
        )?;
    }
    println!("{row}: same inputs same bytes; 13 refusal cases as stated");
    Ok(())
}
