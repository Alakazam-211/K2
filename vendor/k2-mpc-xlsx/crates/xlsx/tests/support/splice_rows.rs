//! Writing a live workbook back, and taking an outside save in: the rows, shared by
//! `tests/live_splice.rs` and the planted faults in `tests/mutants.rs`. Each returns
//! `Err("<row>: ...")`.

use std::sync::Arc;

use k2_mpc_base::session::{Pack, Session, SpliceError};
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::live::{import, splice, XlsxLive};
use k2_mpc_xlsx::model::Value;
use k2_mpc_xlsx::verbs::{apply, version_of, CellValue, Edit};
use k2_mpc_xlsx::{read, XlsxLimits};

use super::live::*;

type Row = Result<(), String>;

fn err(row: &str, e: impl std::fmt::Debug) -> String {
    format!("{row}: {e:?}")
}

fn need(ok: bool, row: &str, what: impl FnOnce() -> String) -> Row {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {}", what()))
    }
}

fn ok(
    row: &str,
    o: Result<k2_mpc_base::tools::ToolOutput, k2_mpc_base::tools::ToolRunError>,
) -> Row {
    match o {
        Ok(o) if o.exit == 0 => Ok(()),
        Ok(o) => Err(format!("{row}: exit {}: {}", o.exit, stdout(&o))),
        Err(e) => Err(err(row, e)),
    }
}

fn at(s: &str) -> CellRef {
    CellRef::parse(s).unwrap()
}

/// A cell of the file `bytes` holds: its value, and its formula's text.
fn cell(bytes: &[u8], sheet: usize, a: &str) -> (Option<Value>, Option<String>) {
    let wb = read(bytes).expect("the file reads");
    match wb.sheets[sheet].cell(at(a)) {
        Some(c) => (
            Some(c.value.clone()),
            c.formula.as_ref().map(|f| f.text.clone()),
        ),
        None => (None, None),
    }
}

fn open(tag: &str, bytes: &[u8]) -> (Fx, Arc<Session>) {
    let f = fx(tag, |_| {});
    f.write(bytes);
    let s = f.open();
    (f, s)
}

fn flush(row: &str, s: &Session, c: k2_mpc_base::session::ConnId) -> Row {
    let o = s.flush(c).map_err(|e| err(row, e))?;
    need(o.written, row, || "the flush wrote nothing".into())
}

/// Edits, a row insert and a formula, written back: the file holds each at its place, the
/// untouched parts keep their bytes, `read` renders the changed doc, and a second edit after
/// the first write lands too (the pairing made again at the write).
pub fn row_writes_back() -> Row {
    const ROW: &str = "row_writes_back";
    let orig = sample();
    let (f, s) = open("wb", &orig);
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    ok(
        ROW,
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3/row:r2/col:c2", "--value", "42"],
        ),
    )?;
    ok(
        ROW,
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3", "E2", "--formula", "SUM(B2:B3)"],
        ),
    )?;
    ok(ROW, run_based(&s, a, &["rows", "insert", "@sheet:3", "1"]))?;
    s.read(p)
        .map_err(|e| err(ROW, format!("read on a changed doc: {e:?}")))?;
    flush(ROW, &s, p)?;
    let file = f.bytes();
    for (sheet, a1, want) in [
        (0, "B3", (Some(Value::Number("42".into())), None)),
        (0, "E3", (Some(Value::Empty), Some("SUM(B3:B4)".to_owned()))),
        (
            1,
            "A1",
            (
                Some(Value::Number("26".into())),
                Some("SUM(Data!B3:B11)".to_owned()),
            ),
        ),
    ] {
        let got = cell(&file, sheet, a1);
        need(got == want, ROW, || {
            format!("sheet {sheet} {a1}: {got:?}, not {want:?}")
        })?;
    }
    for part in ["xl/styles.xml", "[Content_Types].xml"] {
        need(entry(&file, part) == entry(&orig, part), ROW, || {
            format!("{part} changed")
        })?;
    }
    ok(
        ROW,
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3/row:r6/col:c1", "--value", "x"],
        ),
    )?;
    flush(ROW, &s, p)?;
    let got = cell(&f.bytes(), 0, "A11");
    need(
        got.0
            == Some(Value::Text {
                text: "x".into(),
                source: k2_mpc_xlsx::model::TextSource::Inline,
            }),
        ROW,
        || format!("A11 after the second write: {got:?}"),
    )
}

/// The mix rule lifts once the file holds the delete: an insert, refused before the flush,
/// lands after it, and writes (the range over both: shrunk by the delete, grown by the insert).
pub fn row_flush_unblocks_the_mix() -> Row {
    const ROW: &str = "row_flush_unblocks_the_mix";
    let (f, s) = open("mixflush", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    ok(ROW, run_based(&s, a, &["rows", "delete", "@sheet:3", "10"]))?;
    let o = run_based(&s, a, &["rows", "insert", "@sheet:3", "5"]).map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_flush_first"),
        ROW,
        || format!("before the flush: {}", stdout(&o)),
    )?;
    flush(ROW, &s, p)?;
    ok(ROW, run_based(&s, a, &["rows", "insert", "@sheet:3", "5"]))?;
    flush(ROW, &s, p)?;
    let got = cell(&f.bytes(), 1, "A1");
    need(got.1.as_deref() == Some("SUM(Data!B2:B10)"), ROW, || {
        format!("Calc!A1 after both writes: {got:?}")
    })
}

/// A pairing that doesn't fit the carrier is refused, typed, and nothing is spliced.
pub fn row_pairing_mismatch() -> Row {
    const ROW: &str = "row_pairing_mismatch";
    let pack = XlsxLive::default();
    let bytes = sample();
    let content = import(&bytes, &XlsxLimits::default())
        .map_err(|d| err(ROW, d))?
        .content;
    let good = pack.pairing(&content, &[]).map_err(|e| err(ROW, e))?;
    pack.encode_from_paired(&bytes, &good, &content, &[])
        .map_err(|e| err(ROW, format!("the right pairing: {e}")))?;
    let mut bad = good.clone();
    for (root, keys) in &mut bad.roots {
        if root == splice::P_ROWS || root == splice::P_ROWPOS {
            keys.remove(1);
        }
    }
    match pack.encode_from_paired(&bytes, &bad, &content, &[]) {
        Err(SpliceError::PairingMismatch(_)) => Ok(()),
        other => Err(err(
            ROW,
            format!(
                "a row missing from the pairing: {:?}",
                other.map(|b| b.len())
            ),
        )),
    }
}

/// An app's save on a doc the file holds: the doc becomes the save; a later edit by key, from a
/// read made after it, writes into the right row.
pub fn row_outside_save() -> Row {
    const ROW: &str = "row_outside_save";
    let orig = sample();
    let (f, s) = open("osave", &orig);
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let saved = apply(
        &orig,
        &version_of(&orig),
        &Edit::InsertRows {
            sheet: "Data".into(),
            at: 2,
            n: 2,
        },
        &XlsxLimits::default(),
    )
    .map_err(|e| err(ROW, e))?;
    let saved = apply(
        &saved,
        &version_of(&saved),
        &Edit::SetValue {
            sheet: "Data".into(),
            cell: "A2".into(),
            value: CellValue::Text("saved".into()),
        },
        &XlsxLimits::default(),
    )
    .map_err(|e| err(ROW, e))?;
    app_save(&f.path(), &saved);
    let d = s.file_changed().map_err(|e| err(ROW, e))?;
    need(
        matches!(d, k2_mpc_base::session::DiskCheck::Ingested { .. }),
        ROW,
        || format!("the save is taken in: {d:?}"),
    )?;
    let out = stdout(&run(&s, p, &["cells", "@sheet:3", "A1:B12"]).map_err(|e| err(ROW, e))?);
    need(
        out.contains("\tsaved\t") && out.contains("B4\t"),
        ROW,
        || format!("the doc after the save ({d:?}):\n{out}"),
    )?;
    // B4 holds 2 now (the row that was 2): write it by the key the read gives
    let line = out
        .lines()
        .find(|l| l.starts_with("B4\t"))
        .ok_or_else(|| err(ROW, "no B4"))?;
    let addr = line.split('\t').nth(1).unwrap_or("").to_owned();
    ok(
        ROW,
        run_based(&s, a, &["cell", "set", &addr, "--value", "77"]),
    )?;
    flush(ROW, &s, p)?;
    let got = cell(&f.bytes(), 0, "B4");
    need(got.0 == Some(Value::Number("77".into())), ROW, || {
        format!("B4 in the file: {got:?}")
    })?;
    let got = cell(&f.bytes(), 0, "A2");
    need(
        matches!(&got.0, Some(Value::Text { text, .. }) if text == "saved"),
        ROW,
        || format!("A2 in the file: {got:?}"),
    )
}

/// An app's save on a doc with unwritten changes keeps both: the doc becomes the save exactly
/// (the agent's unwritten edit isn't merged into it) and the kit reports the conflict.
pub fn row_outside_save_keeps_both() -> Row {
    const ROW: &str = "row_outside_save_keeps_both";
    let orig = sample();
    let (f, s) = open("osave2", &orig);
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    ok(
        ROW,
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3/row:r2/col:c2", "--value", "999"],
        ),
    )?;
    let saved = apply(
        &orig,
        &version_of(&orig),
        &Edit::SetValue {
            sheet: "Data".into(),
            cell: "B3".into(),
            value: CellValue::Number("5".into()),
        },
        &XlsxLimits::default(),
    )
    .map_err(|e| err(ROW, e))?;
    app_save(&f.path(), &saved);
    let d = s.file_changed().map_err(|e| err(ROW, e))?;
    need(format!("{d:?}").contains("Conflict"), ROW, || {
        format!("the check: {d:?}")
    })?;
    let out = stdout(&run(&s, p, &["cells", "@sheet:3", "B2:B3"]).map_err(|e| err(ROW, e))?);
    need(
        out.contains("B2\t")
            && out.contains("\tn\t2\t")
            && out.contains("\tn\t5\t")
            && !out.contains("999"),
        ROW,
        || format!("the doc after the save:\n{out}"),
    )
}

/// The carrier row: every generated workbook writes back byte for byte, through the hook and
/// through the kit (and after a restart).
pub fn row_carrier_judge() -> Row {
    const ROW: &str = "row_carrier_judge";
    let files: Vec<(String, Vec<u8>)> = vec![
        ("sample.xlsx".into(), sample()),
        ("drawing.xlsx".into(), super::shift_rows::book()),
        ("notes.xlsx".into(), super::shift2_rows::book(false)),
        ("threaded.xlsx".into(), super::shift2_rows::book(true)),
    ];
    let corpus: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    match k2_mpc_base::session::test_support::carrier_judge(Arc::new(XlsxLive::default()), &corpus)
    {
        Ok(k2_mpc_base::session::test_support::CarrierVerdict::ByteExact { files: 4 }) => Ok(()),
        other => Err(err(ROW, other)),
    }
}

/// What the live write-backs write, for the external checkers.
pub fn files() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, book, calls) in [
        (
            "live-sample",
            sample(),
            vec![
                vec!["cell", "set", "@sheet:3/row:r2/col:c2", "--value", "42"],
                vec!["cell", "set", "@sheet:3", "E2", "--formula", "SUM(B2:B3)"],
                vec!["rows", "insert", "@sheet:3", "1"],
                vec!["sheet", "add", "Added"],
                vec!["cell", "set", "@sheet:8", "A1", "--formula", "Data!B3*2"],
                vec!["sheet", "rename", "@sheet:7", "Totals"],
                vec!["sheet", "hide", "@sheet:7"],
            ],
        ),
        (
            "live-notes",
            super::shift2_rows::book(false),
            vec![
                vec!["rows", "insert", "@sheet:1", "1", "--count", "2"],
                vec!["cell", "set", "@sheet:1", "D4", "--value", "new"],
            ],
        ),
    ] {
        let (f, s) = open(name, &book);
        let p = f.person(&s);
        let a = f.agent(&s, "atlas");
        for c in calls {
            let o = run_based(&s, a, &c).expect("a verb");
            assert_eq!(o.exit, 0, "{c:?}: {}", stdout(&o));
        }
        assert!(
            s.flush(p).expect("the flush").written,
            "{name}: nothing written"
        );
        out.push((format!("{name}.xlsx"), f.bytes()));
    }
    out
}
