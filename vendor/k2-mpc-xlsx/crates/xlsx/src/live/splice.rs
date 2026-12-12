//! Writing a live workbook back to its file by splicing into the carrier (the bytes the file
//! held at the sync point), and taking an outside save in.
//!
//! **The pairing** ([`pairing`], kept by the kit with every carrier): the file has no row or
//! column identity, so at each sync point the pack records, for every keyed row and column of
//! every sheet, its key **and its place in the file** (`rowpos`, `colpos`: `p<n>`), and each
//! sheet's structure count (`struct`: `s<sheetId>.n<count>`). Keys and places only, never a
//! value. [`encode_from_paired`] reads the carrier, names each of its rows and columns by the
//! pairing's key at its place, and refuses (`SpliceError::PairingMismatch`, the kit's
//! `MPC-E521`) a pairing that doesn't fit: another set of sheets, a written row or a cell's
//! column at a place the pairing doesn't name, places out of order. It never pairs by guess.
//!
//! **The splice:**
//! 1. each sheet's row and column inserts and deletes since the sync point, from the
//!    structural journal (`j/<n>` past the pairing's count), in order: the emitter's shift,
//!    which moves every position the file holds (formulas anywhere, ranges, drawings,
//!    comments...). Every paired key still live must land where the doc has it, and every
//!    paired key deleted must be deleted by the shift, or nothing is written;
//! 2. each cell whose register differs from the carrier's (values from the carrier, its
//!    formulas' references named by the pairing) written at its place in the doc, a formula
//!    as its A1 text there; a cell gone from the doc cleared; a cell naming a renamed sheet
//!    rewritten;
//! 3. sheets renamed, hidden or shown, and sheets added (with their cells);
//! 4. the result read back: every sheet, cell, value and formula at its place must be the
//!    doc's, or nothing is written.
//!
//! Untouched is the carrier, byte for byte.
//!
//! **An outside save** ([`reconcile`]): when it holds the doc's content cell for cell, nothing
//! changes. Otherwise the doc becomes the save exactly: its rows and columns get keys in a block
//! past every key the store holds (the save has no identity to pair them by, and a live insert
//! never mints there), and each sheet's structure count moves on, so an A1 address made before
//! the save is refused. The kit applies it onto a doc that equals the synced state, or keeps
//! both when the doc holds unwritten changes.

use std::collections::{BTreeMap, HashMap, HashSet};

use k2_mpc_base::doc::{Edit, Neutral};
use k2_mpc_base::elem::{Key, Value};
use k2_mpc_base::session::{Declined, PackError, Pairing, Reconciled, SpliceError, View};

use super::doc::Book;
use super::keyed::{self, Piece};
use super::model::{self, f, import, import_offset, parse_key, Ax, Entry, Parsed, Reg, Struct};
use super::{list_edits, map_edits, CODEC};
use crate::addr::{CellRef, MAX_COL, MAX_ROW};
use crate::emit::{CellWrite, Content, NewSheet, Plan, SheetPlan};
use crate::model::SheetKind;
use crate::read::{open_package, read_package};
use crate::shift::{Moved, Shift};
use crate::XlsxLimits;

/// The pairing's roots.
pub const P_SHEETS: &str = "sheets";
pub const P_ROWS: &str = "rows";
pub const P_ROWPOS: &str = "rowpos";
pub const P_COLS: &str = "cols";
pub const P_COLPOS: &str = "colpos";
pub const P_STRUCT: &str = "struct";

fn pkey(s: String) -> Result<Key, PackError> {
    Key::new(s).map_err(|e| PackError(format!("a pairing key: {e}")))
}

/// The pairing of `content` (see the module's notes).
pub fn pairing(content: &[(String, Neutral)]) -> Result<Pairing, PackError> {
    let view = View::of_content(content);
    let b = Book::of(&view);
    let (mut sheets, mut st) = (Vec::new(), Vec::new());
    let (mut rows, mut rowpos, mut cols, mut colpos) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (sid, _) in b.sheets() {
        sheets.push(model::sheet_key(sid));
        st.push(pkey(format!("s{sid}.n{}", b.structure(sid).n))?);
        for (ax, keys, pos) in [
            (Ax::Row, &mut rows, &mut rowpos),
            (Ax::Col, &mut cols, &mut colpos),
        ] {
            for e in &b.axis(sid, ax).entries {
                keys.push(e.key.clone());
                pos.push(pkey(format!("p{}", e.pos))?);
            }
        }
    }
    Ok(Pairing {
        roots: vec![
            (P_SHEETS.into(), sheets),
            (P_STRUCT.into(), st),
            (P_ROWS.into(), rows),
            (P_ROWPOS.into(), rowpos),
            (P_COLS.into(), cols),
            (P_COLPOS.into(), colpos),
        ],
    })
}

/// One sheet's pairing: its keys by place, both axes, and its structure count.
#[derive(Debug, Default)]
struct Paired {
    rows: BTreeMap<u32, u64>,
    cols: BTreeMap<u32, u64>,
    n: u64,
}

fn mismatch(m: impl Into<String>) -> SpliceError {
    SpliceError::PairingMismatch(m.into())
}

/// The pairing read back, per sheet, checked for shape.
fn paired(p: &Pairing) -> Result<(Vec<u32>, HashMap<u32, Paired>), SpliceError> {
    let root = |r: &str| p.keys(r).ok_or_else(|| mismatch(format!("no root {r}")));
    let mut order = Vec::new();
    let mut out: HashMap<u32, Paired> = HashMap::new();
    for k in root(P_SHEETS)? {
        let Some(Parsed::Sheet(sid)) = parse_key(k.as_str()) else {
            return Err(mismatch(format!("{k} isn't a sheet")));
        };
        order.push(sid);
        out.insert(sid, Paired::default());
    }
    for k in root(P_STRUCT)? {
        let (s, n) = k
            .as_str()
            .strip_prefix('s')
            .and_then(|x| x.split_once(".n"))
            .ok_or_else(|| mismatch(format!("{k} isn't a structure count")))?;
        let (Ok(s), Ok(n)) = (s.parse::<u32>(), n.parse::<u64>()) else {
            return Err(mismatch(format!("{k} isn't a structure count")));
        };
        out.get_mut(&s)
            .ok_or_else(|| mismatch(format!("{k}: no such sheet")))?
            .n = n;
    }
    for (keys, pos, ax, max) in [
        (root(P_ROWS)?, root(P_ROWPOS)?, Ax::Row, MAX_ROW),
        (root(P_COLS)?, root(P_COLPOS)?, Ax::Col, MAX_COL),
    ] {
        if keys.len() != pos.len() {
            return Err(mismatch("keys and places of another length"));
        }
        for (k, p) in keys.iter().zip(pos) {
            let Some(Parsed::Axis(sid, a, n)) = parse_key(k.as_str()) else {
                return Err(mismatch(format!("{k} isn't a row or column")));
            };
            let at: u32 = p
                .as_str()
                .strip_prefix('p')
                .and_then(|x| x.parse().ok())
                .filter(|x| (1..=max).contains(x))
                .ok_or_else(|| mismatch(format!("{p} isn't a place")))?;
            let s = out
                .get_mut(&sid)
                .ok_or_else(|| mismatch(format!("{k}: no such sheet")))?;
            let m = if a == Ax::Row {
                &mut s.rows
            } else {
                &mut s.cols
            };
            if a != ax || m.last_key_value().is_some_and(|(q, _)| *q >= at) {
                return Err(mismatch(format!("{k} out of order")));
            }
            m.insert(at, n);
        }
    }
    Ok((order, out))
}

/// What a cell holds, for the comparison and the read-back check: type, value, formula's A1
/// text, style.
type Shown = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Every cell of every live sheet, by `(sheetId, place)`, as it reads: formulas as A1 text.
fn grid(b: &Book<'_>) -> BTreeMap<(u32, CellRef), Shown> {
    let mut out = BTreeMap::new();
    for (sid, _) in b.sheets() {
        let cols = b.axis(sid, Ax::Col);
        for e in &b.axis(sid, Ax::Row).entries {
            for (c, r) in b.row_cells(&e.key) {
                let Some(cp) = cols.pos_of(c) else { continue };
                let f =
                    r.f.as_deref()
                        .map(|x| keyed::render(x, sid, b).unwrap_or_default());
                // a formula's cached result isn't the doc's to keep: a written formula goes in
                // without one, and the file recalculates on open
                let (t, v) = if f.is_some() {
                    (None, None)
                } else {
                    (r.t, r.v)
                };
                out.insert(
                    (
                        sid,
                        CellRef {
                            row: e.pos,
                            col: cp,
                        },
                    ),
                    (t, v, f, r.s),
                );
            }
        }
    }
    out
}

/// The sheets, in order, with name and state.
fn sheet_list(b: &Book<'_>) -> Vec<(u32, String, String, String)> {
    b.sheets()
        .into_iter()
        .map(|(sid, kind)| {
            (
                sid,
                kind.to_owned(),
                b.sheet_field(sid, f::NAME).unwrap_or("").to_owned(),
                b.sheet_field(sid, f::STATE).unwrap_or("").to_owned(),
            )
        })
        .collect()
}

/// A carrier register's formula (or array area) with its references named by the pairing:
/// `None` when one names a place the pairing doesn't.
fn translate(text: &str, carrier: &Book<'_>, pairs: &HashMap<u32, Paired>) -> Option<String> {
    if !keyed::is_keyed(text) {
        return Some(text.to_owned());
    }
    let mut out = Vec::new();
    for p in keyed::pieces(text)? {
        match p {
            Piece::Text(t) => out.push(Piece::Text(t)),
            Piece::Ref(mut t) => {
                let pr = pairs.get(&t.sheet)?;
                let rows = carrier.axis(t.sheet, Ax::Row);
                let cols = carrier.axis(t.sheet, Ax::Col);
                let mut corners: Vec<&mut keyed::Corner> = vec![&mut t.first];
                if let Some(l) = t.last.as_mut() {
                    corners.push(l);
                }
                for c in corners {
                    if let Some((n, a)) = c.row {
                        c.row = Some((*pr.rows.get(&rows.pos_of(n)?)?, a));
                    }
                    if let Some((n, a)) = c.col {
                        c.col = Some((*pr.cols.get(&cols.pos_of(n)?)?, a));
                    }
                }
                out.push(Piece::Ref(t));
            }
        }
    }
    Some(keyed::join(&out))
}

/// A live register as the emitter writes it, its formula at the doc's places.
fn content_of(r: &Reg, sid: u32, b: &Book<'_>) -> Result<CellWrite, PackError> {
    let style = Some(r.s.as_deref().and_then(|s| s.parse().ok()));
    let content = match (&r.f, r.t.as_deref(), &r.v) {
        (Some(fm), _, _) => Content::Formula(
            keyed::render(fm, sid, b)
                .ok_or_else(|| PackError("a damaged stored formula".into()))?,
        ),
        (None, Some("n"), Some(v)) => Content::Number(v.clone()),
        (None, Some("s"), Some(v)) => Content::Text(v.clone()),
        (None, Some("b"), Some(v)) => Content::Bool(v == "1"),
        (None, Some("e"), Some(v)) => Content::Error(v.clone()),
        (None, Some("d"), Some(v)) => Content::Date(v.clone()),
        (None, None, None) => Content::Clear,
        _ => return Err(PackError("a cell register this pack can't write".into())),
    };
    Ok(CellWrite { content, style })
}

/// Whether a stored formula names a renamed sheet by a written prefix.
fn names_renamed(f: &str, renamed: &HashSet<u32>) -> bool {
    keyed::pieces(f).is_some_and(|ps| {
        ps.iter().any(|p| match p {
            Piece::Ref(t) => !t.prefix.is_empty() && renamed.contains(&t.sheet),
            Piece::Text(_) => false,
        })
    })
}

/// The live content spliced into `carrier` (see the module's notes).
pub fn encode_from_paired(
    carrier: &[u8],
    pairing: &Pairing,
    content: &[(String, Neutral)],
    limits: &XlsxLimits,
) -> Result<Vec<u8>, SpliceError> {
    let perr = |m: String| SpliceError::Pack(PackError(m));
    let pkg = open_package(carrier, limits).map_err(|e| perr(format!("the carrier: {e}")))?;
    let wb = read_package(&pkg, limits).map_err(|e| perr(format!("the carrier: {e}")))?;
    let (order, pairs) = paired(pairing)?;
    let file_sheets: Vec<u32> = wb.sheets.iter().map(|s| s.sheet_id).collect();
    if order != file_sheets {
        return Err(mismatch(
            "the pairing names other sheets than the file holds",
        ));
    }
    // every written row and every cell's column at a place the pairing names
    let checked = !crate::mutant::active("PairingUnchecked");
    for s in wb.sheets.iter().filter(|_| checked) {
        let p = &pairs[&s.sheet_id];
        for r in &s.rows {
            if !p.rows.contains_key(&r.index) {
                return Err(mismatch(format!(
                    "a row of sheet {} at a place the pairing doesn't name",
                    s.sheet_id
                )));
            }
            if r.cells.iter().any(|c| !p.cols.contains_key(&c.col)) {
                return Err(mismatch(format!(
                    "a cell of sheet {} in a column the pairing doesn't name",
                    s.sheet_id
                )));
            }
        }
    }
    let cimp = import(carrier, limits).map_err(|d| perr(format!("the carrier: {d}")))?;
    let cview = View::of_content(&cimp.content);
    let cb = Book::of(&cview);
    let lview = View::of_content(content);
    let lb = Book::of(&lview);
    let live_sheets = sheet_list(&lb);
    let renamed: HashSet<u32> = live_sheets
        .iter()
        .filter(|(sid, _, name, _)| {
            wb.sheets
                .iter()
                .any(|s| s.sheet_id == *sid && s.name != *name)
        })
        .map(|(sid, ..)| *sid)
        .collect();
    let mut plan = Plan::default();
    for (i, s) in wb.sheets.iter().enumerate() {
        let sid = s.sheet_id;
        let Some((_, _, name, state)) = live_sheets.iter().find(|x| x.0 == sid) else {
            return Err(perr(format!(
                "sheet {sid} isn't in the doc: a sheet can't be removed live"
            )));
        };
        if *name != s.name {
            plan.renames.insert(i, name.clone());
        }
        if *state != s.state.as_str() {
            plan.states.insert(i, state.clone());
        }
        if s.kind != SheetKind::Worksheet {
            continue;
        }
        let p = &pairs[&sid];
        // 1. the shift, from the journal past the sync point
        let mut entries: Vec<(u64, Entry)> = lb
            .sheet_fields_with(sid, f::JOURNAL)
            .into_iter()
            .filter_map(|(n, v)| Some((n.parse().ok()?, Entry::parse(v)?.0)))
            .filter(|(n, _)| *n > p.n)
            .collect();
        entries.sort_by_key(|(n, _)| *n);
        let mut shift = Shift::default();
        if !crate::mutant::active("JournalSkipped") {
            for (_, e) in &entries {
                match e.ax {
                    Ax::Row => shift.rows.push(e.op()),
                    Ax::Col => shift.cols.push(e.op()),
                }
            }
        }
        for (ax, map) in [(Ax::Row, &p.rows), (Ax::Col, &p.cols)] {
            let axis = lb.axis(sid, ax);
            for (&pos, &n) in map {
                let went = if ax == Ax::Row {
                    shift.row(pos)
                } else {
                    shift.col(pos)
                };
                let ok = match (went, axis.pos_of(n)) {
                    (Moved::At(x), Some(y)) => x == y,
                    (Moved::Deleted, None) => true,
                    _ => false,
                };
                if !ok {
                    // a key the pairing names that the doc doesn't hold where the journal puts
                    // it: the doc isn't the one this carrier was paired with
                    return Err(mismatch(format!(
                        "sheet {sid}: {ax:?} key {n} at {pos} in the file is {went:?} by the \
                         journal and {:?} in the doc",
                        axis.pos_of(n)
                    )));
                }
            }
        }
        // 2. the cells that differ
        let crow = cb.axis(sid, Ax::Row);
        let ccol = cb.axis(sid, Ax::Col);
        let mut carrier_regs: HashMap<(u64, u64), Option<Reg>> = HashMap::new();
        for e in &crow.entries {
            let Some(&rn) = p.rows.get(&e.pos) else {
                continue;
            };
            for (c, mut r) in cb.row_cells(&e.key) {
                let Some(&cn) = ccol.pos_of(c).and_then(|cp| p.cols.get(&cp)) else {
                    continue;
                };
                let ok = match &r.f {
                    Some(fm) => translate(fm, &cb, &pairs).map(|t| r.f = Some(t)).is_some(),
                    None => true,
                } && match r.fk.as_deref().and_then(|x| x.strip_prefix("array:")) {
                    Some(body) if body.starts_with('s') => {
                        let tok = format!("\u{1}\u{1f}{body}\u{2}");
                        translate(&tok, &cb, &pairs).is_some()
                    }
                    _ => true,
                };
                carrier_regs.insert((rn, cn), ok.then_some(r));
            }
        }
        let lrows = lb.axis(sid, Ax::Row);
        let lcols = lb.axis(sid, Ax::Col);
        let mut writes: BTreeMap<CellRef, CellWrite> = BTreeMap::new();
        let mut seen: HashSet<(u64, u64)> = HashSet::new();
        for e in &lrows.entries {
            for (cn, r) in lb.row_cells(&e.key) {
                let Some(cp) = lcols.pos_of(cn) else { continue };
                seen.insert((e.n, cn));
                let same = match carrier_regs.get(&(e.n, cn)) {
                    Some(Some(c)) => {
                        let mut a = c.clone();
                        let mut b = r.clone();
                        // a shared group's members unshare when written: not a change
                        a.fk = None;
                        b.fk = None;
                        a == b
                    }
                    _ => false,
                };
                let forced = r.f.as_deref().is_some_and(|x| names_renamed(x, &renamed));
                if same && !forced {
                    continue;
                }
                let at = CellRef {
                    row: e.pos,
                    col: cp,
                };
                writes.insert(at, content_of(&r, sid, &lb)?);
            }
        }
        for (&(rn, cn), _) in carrier_regs.iter().filter(|(k, _)| !seen.contains(k)) {
            if let (Some(rp), Some(cp)) = (lrows.pos_of(rn), lcols.pos_of(cn)) {
                writes.insert(
                    CellRef { row: rp, col: cp },
                    CellWrite {
                        content: Content::Clear,
                        style: Some(None),
                    },
                );
            }
        }
        if !shift.is_empty() || !writes.is_empty() {
            plan.sheets.insert(i, SheetPlan { shift, writes });
        }
    }
    // 3. sheets added live
    for (sid, kind, name, state) in &live_sheets {
        if file_sheets.contains(sid) {
            continue;
        }
        if kind != "worksheet" || state != "visible" {
            return Err(perr(format!(
                "sheet {sid} was added and hidden before its first write: show it to write it"
            )));
        }
        plan.new_sheets.push(NewSheet {
            name: name.clone(),
            xml: new_sheet_xml(*sid, &lb)?.into_bytes(),
        });
    }
    let out = crate::emit::emit(&pkg, &wb, &plan).map_err(|e| perr(format!("the splice: {e}")))?;
    // 4. the result must read as the doc
    if out != carrier {
        let back = import(&out, limits).map_err(|d| perr(format!("the written file: {d}")))?;
        let bview = View::of_content(&back.content);
        let bb = Book::of(&bview);
        if sheet_list(&bb) != live_sheets {
            return Err(perr("the written file's sheets aren't the doc's".into()));
        }
        let (want, got) = (grid(&lb), grid(&bb));
        if want != got {
            let first = want
                .iter()
                .find(|(k, v)| got.get(k) != Some(v))
                .map(|(k, _)| *k)
                .or_else(|| got.keys().find(|k| !want.contains_key(k)).copied());
            return Err(perr(format!(
                "the written file wouldn't read as the doc (sheet {:?}): nothing written",
                first
            )));
        }
    }
    Ok(out)
}

/// A sheet added live, written whole: its rows and cells.
fn new_sheet_xml(sid: u32, b: &Book<'_>) -> Result<String, SpliceError> {
    let cols = b.axis(sid, Ax::Col);
    let mut data = String::new();
    for e in &b.axis(sid, Ax::Row).entries {
        let mut cells: Vec<(u32, String)> = Vec::new();
        for (cn, r) in b.row_cells(&e.key) {
            let Some(cp) = cols.pos_of(cn) else { continue };
            let at = CellRef {
                row: e.pos,
                col: cp,
            };
            let w = content_of(&r, sid, b)?;
            if let Some(x) = crate::emit::cell_xml(at, &w, None) {
                cells.push((cp, x));
            }
        }
        if cells.is_empty() {
            continue;
        }
        cells.sort_by_key(|(c, _)| *c);
        data.push_str(&format!("<row r=\"{}\">", e.pos));
        for (_, x) in cells {
            data.push_str(&x);
        }
        data.push_str("</row>");
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"{}\" xmlns:r=\"{}\"><sheetData>{data}</sheetData></worksheet>",
        crate::read::MAIN,
        k2_mpc_opc::xml::R
    ))
}

/// The highest row or column key number the store holds (live or deleted).
fn top_key(synced: &View) -> u64 {
    let mut top = 0;
    for root in [model::ROWS, model::COLS] {
        let live = synced.list(root).unwrap_or(&[]).iter().map(|(k, _)| k);
        let gone = synced.hidden(root).into_iter().flat_map(|h| h.keys());
        for k in live.chain(gone) {
            if let Some(Parsed::Axis(_, _, n)) = parse_key(k.as_str()) {
                top = top.max(n);
            }
        }
    }
    top
}

/// An outside save, as edits from the synced state (see the module's notes).
pub fn reconcile(synced: &View, bytes: &[u8], limits: &XlsxLimits) -> Result<Reconciled, Declined> {
    let offset = ((top_key(synced) >> 32) + 1) << 32;
    let new = import_offset(bytes, limits, offset)?;
    let sb = Book::of(synced);
    let nview = View::of_content(&new.content);
    let nb = Book::of(&nview);
    if sheet_list(&sb) == sheet_list(&nb) && grid(&sb) == grid(&nb) {
        return Ok(Reconciled {
            edits: Vec::new(),
            codec: CODEC.to_vec(),
            ..Reconciled::default()
        });
    }
    let mut content = new.content;
    // each sheet's structure count moves on: an A1 address made before the save is refused
    for (root, n) in &mut content {
        if root != model::SHEET_PROPS {
            continue;
        }
        let Neutral::Map(m) = n else { continue };
        for (sid, _) in sb.sheets() {
            let k = model::prop(&format!("s{sid}"), f::STRUCT);
            if m.contains_key(&k) {
                let st = Struct {
                    n: sb.structure(sid).n + 1,
                    ..Struct::NEW
                };
                m.insert(k, Value::str(st.encode()));
            }
        }
    }
    let mut edits = Vec::new();
    for (root, n) in &content {
        match n {
            Neutral::List(l) => {
                let ops = list_edits(synced.list(root).unwrap_or(&[]), synced.hidden(root), l);
                if !ops.is_empty() {
                    edits.push(Edit::List {
                        root: root.clone(),
                        ops,
                    });
                }
            }
            Neutral::Map(m) => {
                let empty = BTreeMap::new();
                let ops = map_edits(synced.map(root).unwrap_or(&empty), m);
                if !ops.is_empty() {
                    edits.push(Edit::Map {
                        root: root.clone(),
                        ops,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(Reconciled {
        edits,
        codec: CODEC.to_vec(),
        ..Reconciled::default()
    })
}
