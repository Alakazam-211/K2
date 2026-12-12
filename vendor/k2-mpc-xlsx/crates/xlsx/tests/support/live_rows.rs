//! The live rows, shared by `tests/live.rs`, `tests/live_verbs.rs` and the planted faults in
//! `tests/mutants.rs`: each returns `Err("<row>: ...")` when it fails, so a fault's leg says
//! which row caught it.

use std::sync::Arc;

use k2_mpc_base::doc::Neutral;
use k2_mpc_base::elem::Applied;
use k2_mpc_base::session::{
    Config, Session, SessionError, WatchFrame, WatchOptions, KEYED_WATCH_FEATURE,
};
use k2_mpc_base::tools::{ToolOutput, ToolRunError};
use k2_mpc_xlsx::live::keyed;
use k2_mpc_xlsx::live::{import, XlsxLive, CELLS, COLS, ROWS, SHEETS, SHEET_PROPS};
use k2_mpc_xlsx::XlsxLimits;

use super::live::*;
use super::{fcell, inline, num, row, Book, SheetSpec};

type Row = Result<(), String>;

fn need(ok: bool, row: &str, what: impl FnOnce() -> String) -> Row {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {}", what()))
    }
}

fn err(row: &str, e: impl std::fmt::Debug) -> String {
    format!("{row}: {e:?}")
}

/// A cell register's stored formula (`f`), parsed.
fn formula_of(c: &[(String, Neutral)], row: &str, col: u64) -> String {
    reg(c, row, col)
        .and_then(|r| k2_mpc_xlsx::live::Reg::parse(&r))
        .and_then(|r| r.f)
        .unwrap_or_default()
}

fn open(tag: &str, bytes: &[u8]) -> (Fx, Arc<Session>) {
    let f = fx(tag, |_| {});
    f.write(bytes);
    let s = f.open();
    (f, s)
}

fn ok_out(
    row: &str,
    call: &str,
    o: Result<ToolOutput, ToolRunError>,
) -> Result<ToolOutput, String> {
    let o = o.map_err(|e| format!("{row}: {call}: {e:?}"))?;
    if o.exit != 0 {
        return Err(format!("{row}: {call}: exit {}: {}", o.exit, stdout(&o)));
    }
    Ok(o)
}

/// `cells` of one A1 range on a sheet, as a person reads it.
fn read_cells(s: &Session, c: k2_mpc_base::session::ConnId, sheet: u32, range: &str) -> String {
    match run(s, c, &["cells", &format!("@sheet:{sheet}"), range]) {
        Ok(o) => stdout(&o),
        Err(e) => format!("error {e:?}"),
    }
}

/// The A1 formula `cells` shows for one cell (`=...`), or what it printed.
fn formula_at(s: &Session, c: k2_mpc_base::session::ConnId, sheet: u32, at: &str) -> String {
    let out = read_cells(s, c, sheet, at);
    out.lines()
        .find(|l| l.starts_with(&format!("{at}\t")))
        .and_then(|l| l.split('\t').nth(4))
        .map_or(out.clone(), str::to_owned)
}

// ---------- the store ----------

/// The sample opens live; its keyed state is the pack's import of the file: every sheet,
/// keyed row and column and cell, with its fields.
pub fn row_opens_live() -> Row {
    const ROW: &str = "row_opens_live";
    let bytes = sample();
    let (f, s) = open("opens", &bytes);
    let p = f.person(&s);
    let got = content(&s, p);
    let want = import(&bytes, &XlsxLimits::default())
        .map_err(|d| err(ROW, d))?
        .content;
    need(got == want, ROW, || {
        "the live roots aren't the import".into()
    })?;
    need(list_keys(&got, SHEETS) == ["s3", "s7"], ROW, || {
        format!("sheets {:?}", list_keys(&got, SHEETS))
    })?;
    let data_rows: Vec<String> = list_keys(&got, ROWS)
        .into_iter()
        .filter(|k| k.starts_with("s3-"))
        .collect();
    need(
        data_rows == ["s3-r1", "s3-r2", "s3-r3", "s3-r4", "s3-r5", "s3-r6"],
        ROW,
        || format!("Data's rows {data_rows:?}"),
    )?;
    need(
        list_keys(&got, COLS)
            .iter()
            .filter(|k| k.starts_with("s3-"))
            .count()
            == 3,
        ROW,
        || format!("cols {:?}", list_keys(&got, COLS)),
    )?;
    let checks: &[(&str, &str, Option<&str>)] = &[
        (CELLS, "s3-r1\u{1f}@sheet", Some("3")),
        (CELLS, "s3-r2\u{1f}@gap", None),
        (CELLS, "s3-r4\u{1f}@gap", Some("1")),
        (CELLS, "s3-r6\u{1f}@gap", Some("3")),
        (CELLS, "s3-r2\u{1f}c2", Some("{\"t\":\"n\",\"v\":\"2\"}")),
        (CELLS, "s3-r1\u{1f}c1", Some("{\"t\":\"s\",\"v\":\"Item\"}")),
        (SHEET_PROPS, "s3\u{1f}name", Some("Data")),
        (SHEET_PROPS, "s3\u{1f}sid", Some("3")),
        (SHEET_PROPS, "s3\u{1f}state", Some("visible")),
        (SHEET_PROPS, "s3\u{1f}hidden", Some("0")),
        (SHEET_PROPS, "s3\u{1f}edit", Some("1")),
        (SHEET_PROPS, "s3\u{1f}shift", Some("1")),
        (SHEET_PROPS, "s3\u{1f}struct", Some("0;r=-@0;c=-@0")),
        ("book", "mark/r/3", Some("6")),
        ("book", "mark/s", Some("7")),
        ("book", "fmt", Some("1")),
    ];
    for (root, k, want) in checks {
        let v = map_get(&got, root, k);
        need(v.as_deref() == *want, ROW, || {
            format!("{root} {k:?} = {v:?}, not {want:?}")
        })?;
    }
    // C6's formula holds a token, and renders to its own bytes
    let c6 = formula_of(&got, "s3-r5", 3);
    need(c6.contains('\u{1}'), ROW, || {
        format!("C6 isn't keyed: {c6:?}")
    })?;
    let f6 = formula_at(&s, p, 3, "C6");
    need(f6 == "=B6*2", ROW, || format!("C6 reads {f6:?}"))?;
    let a1 = formula_at(&s, p, 7, "A1");
    need(a1 == "=SUM(Data!B2:B10)", ROW, || {
        format!("Calc!A1 reads {a1:?}")
    })
}

/// Keys from `sheetId`, positions from the gaps: every row of `Data` reads back at its number.
pub fn row_positions_from_gaps() -> Row {
    const ROW: &str = "row_positions_from_gaps";
    let (f, s) = open("gaps", &sample());
    let p = f.person(&s);
    let out = read_cells(&s, p, 3, "A1:C10");
    for want in [
        "A1\t@sheet:3/row:r1/col:c1\ts\tItem",
        "B2\t@sheet:3/row:r2/col:c2\tn\t2",
        "A5\t@sheet:3/row:r4/col:c1\ts\tc",
        "C6\t@sheet:3/row:r5/col:c3\tn\t12\t=B6*2",
        "A10\t@sheet:3/row:r6/col:c1\ts\te",
    ] {
        need(out.contains(want), ROW, || format!("no {want:?} in\n{out}"))?;
    }
    Ok(())
}

/// A formula with an array constant and a string literal spelling a token's body round
/// trips, read from the file and written live.
pub fn row_formula_escapes() -> Row {
    const ROW: &str = "row_formula_escapes";
    let (f, s) = open("escapes", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let want = "=SUM(Data!B2,{1,2;3,4})&\"{s3|r1,c1}\"";
    let got = formula_at(&s, p, 7, "A5");
    need(got == want, ROW, || format!("from the file: {got:?}"))?;
    let c = content(&s, p);
    let stored = formula_of(&c, "s7-r5", 1);
    need(
        stored.contains("{1,2;3,4}") && stored.contains("{s3|r1,c1}") && stored.contains('\u{1}'),
        ROW,
        || format!("stored {stored:?}"),
    )?;
    ok_out(
        ROW,
        "cell set",
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:7", "B5", "--formula", &want[1..]],
        ),
    )?;
    let back = formula_at(&s, p, 7, "B5");
    need(back == want, ROW, || format!("written live: {back:?}"))
}

/// Whole-column and whole-row references round trip, and a row insert above
/// changes no stored formula while the A1 text moves.
pub fn row_whole_rows_and_cols() -> Row {
    const ROW: &str = "row_whole_rows_and_cols";
    let (f, s) = open("whole", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    for (at, want) in [("A3", "=SUM(Data!$B:$B)"), ("A4", "=SUM(Data!2:2)")] {
        let got = formula_at(&s, p, 7, at);
        need(got == want, ROW, || format!("{at}: {got:?}"))?;
    }
    let before = content(&s, p);
    ok_out(
        ROW,
        "rows insert",
        run_based(&s, a, &["rows", "insert", "@sheet:3", "1"]),
    )?;
    let after = content(&s, p);
    for r in 1..=5 {
        let k = format!("s7-r{r}");
        need(reg(&before, &k, 1) == reg(&after, &k, 1), ROW, || {
            format!("Calc row {r}'s stored formula changed with an insert")
        })?;
    }
    for (at, want) in [
        ("A1", "=SUM(Data!B3:B11)"),
        ("A2", "=Data!B6*2"),
        ("A3", "=SUM(Data!$B:$B)"),
        ("A4", "=SUM(Data!3:3)"),
    ] {
        let got = formula_at(&s, p, 7, at);
        need(got == want, ROW, || {
            format!("after the insert {at}: {got:?}")
        })?;
    }
    Ok(())
}

/// Declines, each at its edge and one past it: the kit's keyed limit, a cell's text, a reference
/// to a sheet that isn't there, and the read model's own limits.
pub fn row_declines() -> Row {
    const ROW: &str = "row_declines";
    let bytes = sample();
    let entries = import(&bytes, &XlsxLimits::default())
        .map_err(|d| err(ROW, d))?
        .entries();
    let opens = |set: &dyn Fn(&mut Config), pack: XlsxLive, b: &[u8]| -> Result<(), String> {
        let f = fx_with("decl", |c| set(c), pack);
        f.write(b);
        f.try_open().map(|_| ()).map_err(|e| format!("{e:?}"))
    };
    opens(
        &|c| c.keyed_max_entries = entries,
        XlsxLive::default(),
        &bytes,
    )
    .map_err(|e| err(ROW, format!("at the keyed limit: {e}")))?;
    match opens(
        &|c| c.keyed_max_entries = entries - 1,
        XlsxLive::default(),
        &bytes,
    ) {
        Err(e) if e.contains("live_too_large") => {}
        other => return Err(err(ROW, format!("one past the keyed limit: {other:?}"))),
    }
    let text = |n: usize| {
        Book::new(vec![SheetSpec::new(
            "S",
            1,
            &row(1, &[inline("A1", &"x".repeat(n))]),
        )])
        .bytes()
    };
    opens(&|_| {}, XlsxLive::default(), &text(32 * 1024))
        .map_err(|e| err(ROW, format!("32 KiB of text: {e}")))?;
    match opens(&|_| {}, XlsxLive::default(), &text(32 * 1024 + 1)) {
        Err(e) if e.contains("live_text_too_large") => {}
        other => return Err(err(ROW, format!("one byte past 32 KiB: {other:?}"))),
    }
    let nosheet = Book::new(vec![SheetSpec::new(
        "S",
        1,
        &row(1, &[fcell("A1", "Nope!A1+1", "1")]),
    )])
    .bytes();
    match opens(&|_| {}, XlsxLive::default(), &nosheet) {
        Err(e) if e.contains("live_unkeyed") => {}
        other => return Err(err(ROW, format!("a missing sheet: {other:?}"))),
    }
    let cells = |n: u64| {
        let l = XlsxLimits {
            max_cells: n,
            ..XlsxLimits::default()
        };
        XlsxLive::new(l)
    };
    opens(&|_| {}, cells(18), &bytes).map_err(|e| err(ROW, format!("18 cells: {e}")))?;
    match opens(&|_| {}, cells(17), &bytes) {
        Err(e) if e.contains("over_limit") => Ok(()),
        other => Err(err(ROW, format!("one cell past the limit: {other:?}"))),
    }
}

/// Every element's address leads back to its key.
pub fn row_addresses_round_trip() -> Row {
    const ROW: &str = "row_addresses_round_trip";
    use k2_mpc_base::session::Pack;
    let c = import(&sample(), &XlsxLimits::default())
        .map_err(|d| err(ROW, d))?
        .content;
    let pack = XlsxLive::default();
    for root in [SHEETS, ROWS, COLS] {
        for k in list_keys(&c, root) {
            let key = k2_mpc_base::elem::Key::new(k.clone()).unwrap();
            let a = pack.address_of(root, &key);
            need(pack.key_of(root, &a) == Some(key), ROW, || {
                format!("{root} {k} -> {a}")
            })?;
        }
    }
    Ok(())
}

/// The kit's view index of a workbook: sheets as containers with their names, rows as units
/// with their text; and a keyed watch's change frame carrying the row's delta.
pub fn row_view_and_watch() -> Row {
    const ROW: &str = "row_view_and_watch";
    let (f, s) = open("view", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let ix = s
        .view_index(p)
        .map_err(|e| err(ROW, e))?
        .ok_or("no index")?;
    let keys: Vec<&str> = ix.containers.iter().map(|c| c.key.as_str()).collect();
    need(keys == ["@sheet:3", "@sheet:7"], ROW, || {
        format!("containers {keys:?}")
    })?;
    let titles: Vec<Option<&str>> = ix.containers.iter().map(|c| c.title.as_deref()).collect();
    need(titles == [Some("Data"), Some("Calc")], ROW, || {
        format!("titles {titles:?}")
    })?;
    need(ix.containers[0].unit_count == 6, ROW, || {
        format!("Data's units {}", ix.containers[0].unit_count)
    })?;
    let r2 = ix
        .units
        .iter()
        .find(|u| u.key == "@sheet:3/row:r2")
        .and_then(|u| u.text.as_ref())
        .map(|t| t.summary.clone());
    need(r2.as_deref() == Some("a\t2"), ROW, || {
        format!("row 2's text {r2:?}")
    })?;
    let mut w = s
        .watch_keyed(p, &WatchOptions::new(&[KEYED_WATCH_FEATURE]))
        .map_err(|e| err(ROW, e))?
        .ok_or_else(|| err(ROW, "no watch"))?;
    s.watch_snapshot(&mut w).map_err(|e| err(ROW, e))?;
    ok_out(
        ROW,
        "cell set",
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3/row:r2/col:c2", "--value", "42"],
        ),
    )?;
    let frames = w.try_frames();
    let change = frames.iter().find_map(|fr| match fr {
        WatchFrame::Change(c) => Some(c),
        _ => None,
    });
    let change = change.ok_or_else(|| err(ROW, "no change frame"))?;
    let d = change
        .deltas
        .as_ref()
        .ok_or_else(|| err(ROW, "no deltas"))?;
    let u = d
        .units
        .iter()
        .find(|u| u.key == "@sheet:3/row:r2")
        .ok_or_else(|| err(ROW, format!("no delta for the row: {:?}", d.units)))?;
    println!(
        "a cell field's view delta: ops {:?}, fields {:?}",
        u.ops, u.fields
    );
    need(u.fields.iter().any(|x| x == "c2"), ROW, || {
        format!("fields {:?}", u.fields)
    })
}

/// A formula's value is the cached result the file held: the pack never recalculates, and
/// `cells` says what each value is (the sixth column). Before any edit `C6` (`=B6*2`) reads its
/// cached 12 as `cached`, and `B6` (no formula) `-`; after `B6` changes, `C6` still holds the
/// app's 12, now `stale`; a formula a verb writes has no cached result, `none`; and a file that
/// asks to be recalculated when opened (`calcPr fullCalcOnLoad`, as every write by this pack
/// leaves it) reads `stale` before any live edit.
pub fn row_formula_value_marked() -> Row {
    const ROW: &str = "row_formula_value_marked";
    let col = |out: &str, at: &str, i: usize| -> String {
        out.lines()
            .find(|l| l.starts_with(&format!("{at}\t")))
            .and_then(|l| l.split('\t').nth(i))
            .unwrap_or("")
            .to_owned()
    };
    let (f, s) = open("cached", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let out = read_cells(&s, p, 3, "B6:C6");
    need(
        col(&out, "C6", 3) == "12" && col(&out, "C6", 5) == "cached",
        ROW,
        || format!("C6 before any edit isn't its cached 12, marked cached:\n{out}"),
    )?;
    need(col(&out, "B6", 5) == "-", ROW, || {
        format!("B6 holds no formula:\n{out}")
    })?;
    ok_out(
        ROW,
        "cell set B6",
        run_based(&s, a, &["cell", "set", "@sheet:3", "B6", "--value", "7"]),
    )?;
    let out = read_cells(&s, p, 3, "C6");
    need(col(&out, "C6", 3) == "12", ROW, || {
        format!("C6 after B6 changed: {out:?} (the cached 12 stays: no recalculation)")
    })?;
    need(col(&out, "C6", 5) == "stale", ROW, || {
        format!("C6 hands out its old cached value with no stale mark: {out:?}")
    })?;
    ok_out(
        ROW,
        "cell set E2",
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3", "E2", "--formula", "B2*3"],
        ),
    )?;
    let out = read_cells(&s, p, 3, "E2");
    need(col(&out, "E2", 5) == "none", ROW, || {
        format!("a formula a verb wrote has no cached result: {out:?}")
    })?;
    // a file that asks to be recalculated when opened: every formula value reads stale
    let orig = sample();
    let written = k2_mpc_xlsx::verbs::apply(
        &orig,
        &k2_mpc_xlsx::verbs::version_of(&orig),
        &k2_mpc_xlsx::verbs::Edit::SetValue {
            sheet: "Data".into(),
            cell: "B2".into(),
            value: k2_mpc_xlsx::verbs::CellValue::Number("5".into()),
        },
        &XlsxLimits::default(),
    )
    .map_err(|e| err(ROW, e))?;
    let (g, t) = open("recalc", &written);
    let q = g.person(&t);
    let out = read_cells(&t, q, 3, "C6");
    need(col(&out, "C6", 5) == "stale", ROW, || {
        format!("a file that asks to be recalculated reads as fresh: {out:?}")
    })?;
    println!(
        "formula marks: cached before an edit, stale after an input changed, none for a written \
         formula, stale on a file that asks to be recalculated (4 reads)"
    );
    Ok(())
}

// ---------- the verbs ----------

/// `cell set` by key is one change: one event on `cells` setting one cell register, and one on
/// `book` setting the change's own recalculation mark (`recalc/<n>`: a formula's cached result
/// may be out of date now).
pub fn row_cell_set_one_event() -> Row {
    const ROW: &str = "row_cell_set_one_event";
    let (f, s) = open("event", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let rx = s.subscribe(p).map_err(|e| err(ROW, e))?;
    ok_out(
        ROW,
        "cell set",
        run_based(
            &s,
            a,
            &["cell", "set", "@sheet:3", "@row:r2/col:c2", "--value", "42"],
        ),
    )?;
    let evs: Vec<_> = rx.try_iter().collect();
    let mut roots: Vec<&str> = evs.iter().map(|e| e.root.as_str()).collect();
    roots.sort_unstable();
    need(roots == ["book", CELLS], ROW, || {
        format!("events on {roots:?}")
    })?;
    need(evs[0].version == evs[1].version, ROW, || {
        format!("two changes: {} and {}", evs[0].version, evs[1].version)
    })?;
    let on = |root: &str| evs.iter().find(|e| e.root == root).expect("an event");
    match &on(CELLS).applied {
        Applied::Map { ops, .. } if ops.len() == 1 => {
            let o = &ops[0];
            need(o.key == "s3-r2\u{1f}c2", ROW, || format!("key {:?}", o.key))?;
            let v = o.after.as_ref().and_then(|v| v.as_str()).unwrap_or("");
            need(v == "{\"t\":\"n\",\"v\":\"42\"}", ROW, || {
                format!("value {v:?}")
            })?;
        }
        other => return Err(err(ROW, other)),
    }
    match &on("book").applied {
        Applied::Map { ops, .. } if ops.len() == 1 && ops[0].key.starts_with("recalc/") => Ok(()),
        other => Err(err(ROW, other)),
    }
}

/// An agent's edit needs a base; a person's doesn't.
pub fn row_base_required() -> Row {
    const ROW: &str = "row_base_required";
    let (f, s) = open("base", &sample());
    let a = f.agent(&s, "atlas");
    let p = f.person(&s);
    match run(&s, a, &["cell", "set", "@sheet:3", "B2", "--value", "1"]) {
        Err(ToolRunError::Session(SessionError::NeedsBase)) => {}
        other => return Err(err(ROW, format!("no base: {:?}", other.map(|o| o.exit)))),
    }
    ok_out(
        ROW,
        "a person's cell set",
        run(&s, p, &["cell", "set", "@sheet:3", "B2", "--value", "1"]),
    )?;
    Ok(())
}

/// Agent 1 inserts a row at 5; agent 2, on the older base, sends `cell set A10`: refused
/// naming the structure facet, nothing written. By key, the same write lands.
pub fn row_stale_a1_refused() -> Row {
    const ROW: &str = "row_stale_a1_refused";
    let (f, s) = open("stale", &sample());
    let p = f.person(&s);
    let a1 = f.agent(&s, "atlas");
    let a2 = f.agent(&s, "bolt");
    let v = s.status().map_err(|e| err(ROW, e))?.version;
    ok_out(
        ROW,
        "rows insert",
        run_at(&s, a1, v, &["rows", "insert", "@sheet:3", "5"]),
    )?;
    let v1 = s.status().map_err(|e| err(ROW, e))?.version;
    let o = run_at(
        &s,
        a2,
        v,
        &["cell", "set", "@sheet:3", "A10", "--value", "x"],
    )
    .map_err(|e| err(ROW, e))?;
    let out = stdout(&o);
    need(
        o.exit == 2 && out.contains("xlsx_structure_moved") && out.contains("struct"),
        ROW,
        || format!("a stale A1: exit {} {out}", o.exit),
    )?;
    let v2 = s.status().map_err(|e| err(ROW, e))?.version;
    need(v2 == v1, ROW, || "the refusal wrote something".into())?;
    ok_out(
        ROW,
        "by key",
        run_at(
            &s,
            a2,
            v,
            &["cell", "set", "@sheet:3/row:r6/col:c1", "--value", "x"],
        ),
    )?;
    let got = read_cells(&s, p, 3, "A11");
    need(
        got.contains("A11\t@sheet:3/row:r6/col:c1\ts\tx"),
        ROW,
        || format!("the row that was 10 is 11: {got}"),
    )
}

/// The range `Data!B2:B10`; a delete of row 10 rewrites the stored end to row 9's key (minted
/// now: row 9 was blank) in the same change; an insert at 10 before the file holds the delete
/// is refused with `next: flush`.
pub fn row_mix_and_endpoint() -> Row {
    const ROW: &str = "row_mix_and_endpoint";
    let (f, s) = open("endpoint", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let rx = s.subscribe(p).map_err(|e| err(ROW, e))?;
    ok_out(
        ROW,
        "rows delete",
        run_based(&s, a, &["rows", "delete", "@sheet:3", "10"]),
    )?;
    let seqs: std::collections::BTreeSet<u64> = rx.try_iter().map(|e| e.version).collect();
    need(seqs.len() == 1, ROW, || {
        format!("the delete made changes {seqs:?}")
    })?;
    let got = formula_at(&s, p, 7, "A1");
    need(got == "=SUM(Data!B2:B9)", ROW, || {
        format!("Calc!A1 after the delete: {got:?}")
    })?;
    let c = content(&s, p);
    let stored = formula_of(&c, "s7-r1", 1);
    need(stored.contains("|r2,c2|r7,c2"), ROW, || {
        format!("the stored end isn't row 9's new key: {stored:?}")
    })?;
    let o = run_based(&s, a, &["rows", "insert", "@sheet:3", "10"]).map_err(|e| err(ROW, e))?;
    let out = stdout(&o);
    need(
        o.exit == 2 && out.contains("xlsx_flush_first") && out.contains("next: flush"),
        ROW,
        || format!("an insert after an unwritten delete: exit {} {out}", o.exit),
    )?;
    // columns keep their own rule: a column insert is not a row's mix
    ok_out(
        ROW,
        "cols insert",
        run_based(&s, a, &["cols", "insert", "@sheet:3", "D"]),
    )?;
    Ok(())
}

/// Each verb's ops and refusals: a write at a blank position mints keys inside the blank run
/// (two gaps set), a formula is keyed, a clear removes the register, columns insert and
/// delete, sheets are added and renamed, and the typed refusals.
pub fn row_each_verb() -> Row {
    const ROW: &str = "row_each_verb";
    let (f, s) = open("each", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let go = |call: &[&str]| ok_out(ROW, &call.join(" "), run_based(&s, a, call));
    go(&["cell", "set", "@sheet:3", "D8", "--value", "7"])?;
    let got = read_cells(&s, p, 3, "A8:D10");
    need(
        got.contains("D8\t@sheet:3/row:r7/col:c4\tn\t7") && got.contains("A10\t@sheet:3/row:r6/"),
        ROW,
        || format!("a write in a blank run: {got}"),
    )?;
    let c = content(&s, p);
    need(
        map_get(&c, CELLS, "s3-r7\u{1f}@gap") == Some("1".into())
            && map_get(&c, CELLS, "s3-r6\u{1f}@gap") == Some("1".into()),
        ROW,
        || "the two gaps around the new row".into(),
    )?;
    go(&["cell", "set", "@sheet:7", "B1", "--formula", "=Data!B3+1"])?;
    let fb = formula_at(&s, p, 7, "B1");
    need(fb == "=Data!B3+1", ROW, || {
        format!("a written formula reads {fb:?}")
    })?;
    go(&["cell", "set", "@sheet:7", "B1", "--clear"])?;
    let c = content(&s, p);
    need(reg(&c, "s7-r1", 2).is_none(), ROW, || {
        "a clear left the register".into()
    })?;
    go(&["cols", "insert", "@sheet:3", "B"])?;
    let a2 = formula_at(&s, p, 7, "A2");
    need(a2 == "=Data!C5*2", ROW, || {
        format!("after a column insert: {a2:?}")
    })?;
    let o = run_based(&s, a, &["cols", "delete", "@sheet:3", "B"]).map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_flush_first"),
        ROW,
        || format!("a column delete after an unwritten insert: {}", stdout(&o)),
    )?;
    let o = go(&["sheet", "add", "Notes"])?;
    need(stdout(&o) == "@sheet:8\n", ROW, || {
        format!("sheet add: {}", stdout(&o))
    })?;
    go(&["sheet", "rename", "@sheet:8", "Memo"])?;
    let o = run_based(&s, a, &["sheet", "rename", "@sheet:8", "data"]).map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_sheet_name_taken"),
        ROW,
        || format!("a taken name: {}", stdout(&o)),
    )?;
    go(&["sheet", "rename", "@sheet:3", "Facts"])?;
    let a1 = formula_at(&s, p, 7, "A1");
    need(a1 == "=SUM(Facts!C2:C10)", ROW, || {
        format!("after the rename: {a1:?}")
    })?;
    let o = run_based(
        &s,
        a,
        &[
            "cell",
            "set",
            "@sheet:7",
            "C1",
            "--formula",
            "Facts:Memo!A1",
        ],
    )
    .map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_formula_3d"),
        ROW,
        || format!("a 3D reference: {}", stdout(&o)),
    )?;
    let o = run_based(&s, a, &["cell", "set", "@sheet:99", "A1", "--value", "1"])
        .map_err(|e| err(ROW, e))?;
    need(o.exit == 4, ROW, || {
        format!("a missing sheet: exit {}", o.exit)
    })?;
    Ok(())
}

/// New keys go above the mark and above every key the store holds: two writes at blank rows
/// mint two keys.
pub fn row_mint_above_mark() -> Row {
    const ROW: &str = "row_mint_above_mark";
    let (f, s) = open("mint", &sample());
    let a = f.agent(&s, "atlas");
    let o1 = ok_out(
        ROW,
        "first",
        run_based(&s, a, &["cell", "set", "@sheet:3", "A8", "--value", "x"]),
    )?;
    let o2 = ok_out(
        ROW,
        "second",
        run_based(&s, a, &["cell", "set", "@sheet:3", "A12", "--value", "y"]),
    )?;
    let (k1, k2) = (stdout(&o1), stdout(&o2));
    need(
        k1.starts_with("@sheet:3/row:r7/") && k2.starts_with("@sheet:3/row:r8/"),
        ROW,
        || format!("minted {k1:?} then {k2:?}"),
    )
}

/// Reads are bounded: 10,000 cells read, one more refused naming a narrower read.
pub fn row_reads_bounded() -> Row {
    const ROW: &str = "row_reads_bounded";
    let data: String = (1..=101u32)
        .map(|r| {
            let cells: Vec<String> = (1..=100u32)
                .map(|c| {
                    let at = format!("{}{r}", k2_mpc_xlsx::addr::col_letters(c));
                    num(&at, "1")
                })
                .collect();
            row(r, &cells)
        })
        .collect();
    let bytes = Book::new(vec![SheetSpec::new("Big", 1, &data)]).bytes();
    let f = fx("bound", |c| c.keyed_max_entries = 100_000);
    f.write(&bytes);
    let s = f.open();
    let p = f.person(&s);
    let o = run(&s, p, &["cells", "@sheet:1", "A1:CV100"]).map_err(|e| err(ROW, e))?;
    need(
        o.exit == 0 && stdout(&o).lines().count() == 10_000,
        ROW,
        || format!("10,000 cells: exit {}", o.exit),
    )?;
    let o = run(&s, p, &["cells", "@sheet:1", "A1:CV101"]).map_err(|e| err(ROW, e))?;
    let out = stdout(&o);
    need(
        o.exit == 2 && out.contains("over_read_limit") && out.contains("next: cells @sheet:1 A1:"),
        ROW,
        || {
            format!(
                "10,100 cells: exit {} {}",
                o.exit,
                out.lines().take(3).collect::<Vec<_>>().join(" / ")
            )
        },
    )
}

/// `sheet list` gives counts, never cells.
pub fn row_sheet_list() -> Row {
    const ROW: &str = "row_sheet_list";
    let (f, s) = open("list", &sample());
    let p = f.person(&s);
    let o = ok_out(ROW, "sheet list", run(&s, p, &["sheet", "list"]))?;
    let out = stdout(&o);
    need(
        out.starts_with(
            "@sheet:3\t1\tData\tvisible\tworksheet\trows 10\tcols 3\tcells 13\tshift ok\n",
        ),
        ROW,
        || format!("sheet list:\n{out}"),
    )
}

/// The keyed text helpers agree with a stored formula's tokens (a smoke check of the module's
/// public surface).
pub fn row_tokens_parse() -> Row {
    const ROW: &str = "row_tokens_parse";
    let c: Vec<(String, Neutral)> = import(&sample(), &XlsxLimits::default())
        .map_err(|d| err(ROW, d))?
        .content;
    let f = reg(&c, "s7-r1", 1).unwrap_or_default();
    let r = k2_mpc_xlsx::live::Reg::parse(&f).ok_or_else(|| err(ROW, "a register"))?;
    let fm = r.f.unwrap_or_default();
    need(keyed::pieces(&fm).is_some(), ROW, || format!("{fm:?}"))
}

/// `range set`: a block of values from its corner in one change (text, numbers, a formula, a
/// leading `'` keeping text, an empty field clearing, booleans); its bound at 10,000 cells, one
/// past refused; an A1 corner checked against the structure facet as `cell set`'s is.
pub fn row_range_set() -> Row {
    const ROW: &str = "row_range_set";
    let (f, s) = open("range", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let b = f.agent(&s, "bolt");
    let v0 = s.status().map_err(|e| err(ROW, e))?.version;
    ok_out(
        ROW,
        "cell set E4",
        run_at(
            &s,
            a,
            v0,
            &["cell", "set", "@sheet:3", "E4", "--value", "gone"],
        ),
    )?;
    let v = s.status().map_err(|e| err(ROW, e))?.version;
    let o = ok_out(
        ROW,
        "range set",
        run_in(
            &s,
            a,
            v,
            &["range", "set", "@sheet:3", "E2"],
            b"x\t1\n=B2*2\t'=lit\n\tTRUE\n",
        ),
    )?;
    let v2 = s.status().map_err(|e| err(ROW, e))?.version;
    need(v2 == v + 1, ROW, || format!("one change: v{v} to v{v2}"))?;
    need(stdout(&o).contains("E2:F4\t6 cells written"), ROW, || {
        format!("range set said {}", stdout(&o))
    })?;
    let got = read_cells(&s, p, 3, "E2:F4");
    for want in [
        "E2\t@sheet:3/row:r2/col:c4\ts\tx\t-",
        "F2\t@sheet:3/row:r2/col:c5\tn\t1\t-",
        "E3\t@sheet:3/row:r3/col:c4\t-\t\t=B2*2",
        "F3\t@sheet:3/row:r3/col:c5\ts\t=lit\t-",
        "F4\t@sheet:3/row:r7/col:c5\tb\t1\t-",
    ] {
        need(got.contains(want), ROW, || format!("no {want:?} in\n{got}"))?;
    }
    need(!got.contains("E4\t"), ROW, || {
        format!("E4 wasn't cleared:\n{got}")
    })?;
    // a stale A1 corner is refused, by the structure facet
    ok_out(
        ROW,
        "rows insert",
        run_based(&s, a, &["rows", "insert", "@sheet:3", "1"]),
    )?;
    let o =
        run_in(&s, b, v2, &["range", "set", "@sheet:3", "E2"], b"y\n").map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_structure_moved"),
        ROW,
        || format!("a stale corner: {}", stdout(&o)),
    )?;
    // the bound: 100 rows of 101 cells is one past 10,000
    let line = vec!["1"; 101].join("\t");
    let big = vec![line.as_str(); 100].join("\n");
    let v = s.status().map_err(|e| err(ROW, e))?.version;
    let o = run_in(
        &s,
        a,
        v,
        &["range", "set", "@sheet:7", "B1"],
        big.as_bytes(),
    )
    .map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("over_range_limit"),
        ROW,
        || format!("10,100 cells: exit {} {}", o.exit, stdout(&o)),
    )?;
    let line = vec!["1"; 100].join("\t");
    let ok = vec![line.as_str(); 100].join("\n");
    ok_out(
        ROW,
        "10,000 cells",
        run_in(&s, a, v, &["range", "set", "@sheet:7", "B1"], ok.as_bytes()),
    )?;
    Ok(())
}

/// `sheet hide`: hidden, very hidden, shown again, and the last visible sheet kept.
pub fn row_sheet_hide() -> Row {
    const ROW: &str = "row_sheet_hide";
    let (f, s) = open("hide", &sample());
    let p = f.person(&s);
    let a = f.agent(&s, "atlas");
    let go = |call: &[&str]| ok_out(ROW, &call.join(" "), run_based(&s, a, call));
    go(&["sheet", "hide", "@sheet:7"])?;
    let c = content(&s, p);
    need(
        map_get(&c, SHEET_PROPS, "s7\u{1f}state").as_deref() == Some("hidden")
            && map_get(&c, SHEET_PROPS, "s7\u{1f}hidden").as_deref() == Some("1"),
        ROW,
        || "hidden".into(),
    )?;
    let ix = s
        .view_index(p)
        .map_err(|e| err(ROW, e))?
        .ok_or("no index")?;
    need(ix.containers[1].hidden, ROW, || "the view shows it".into())?;
    let o = run_based(&s, a, &["sheet", "hide", "@sheet:3"]).map_err(|e| err(ROW, e))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_last_visible"),
        ROW,
        || format!("the last visible sheet: {}", stdout(&o)),
    )?;
    go(&["sheet", "hide", "@sheet:7", "--very"])?;
    let c = content(&s, p);
    need(
        map_get(&c, SHEET_PROPS, "s7\u{1f}state").as_deref() == Some("veryHidden"),
        ROW,
        || "very hidden".into(),
    )?;
    go(&["sheet", "hide", "@sheet:7", "--show"])?;
    let c = content(&s, p);
    need(
        map_get(&c, SHEET_PROPS, "s7\u{1f}state").as_deref() == Some("visible")
            && map_get(&c, SHEET_PROPS, "s7\u{1f}hidden").as_deref() == Some("0"),
        ROW,
        || "shown again".into(),
    )
}
