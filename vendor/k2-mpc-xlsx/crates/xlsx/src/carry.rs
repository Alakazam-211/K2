//! Carrying keys to the next version ([`carry`]): which row and column of the next version is
//! which of the version before, so a row keeps its key through inserts, deletes, moves and
//! sorts an app made, and only a row that pairs with nothing gets a new one.
//!
//! **Per sheet** (sheets pair by key, `s<sheetId>`; a new sheet keeps the keys its own read
//! minted):
//!
//! 1. **Columns** with cells align first ([`crate::align`]), each on the multiset of its
//!    cells' contents, so an inserted column doesn't change what the others hold.
//! 2. **Rows** align on their content under the paired columns: per cell, its column's
//!    identity, its type, value, formula **skeleton** ([`crate::formula::skeleton`]: the text
//!    with each reference's coordinates taken out) and style; then the row's own style and
//!    hidden flag. Not the R1C1 form: an insert between a cell and what it points at changes
//!    that, and not the height (an app may fit it again on save).
//! 3. **Positions with no content** that something stands on (a reference's end, a table's or
//!    merge's corner, a column format's edge) pair by evidence:
//!    - a formula in a paired cell, or a defined name, whose skeleton is unchanged: its i-th
//!      reference in the old version is its i-th in the new, corner by corner;
//!    - a table, by its ID: its corners;
//!    - otherwise **interpolation**: between two stable content pairs whose distance is the
//!      same in both versions, a position keeps its offset (nothing was inserted or deleted
//!      there); past the last (or before the first) stable pair, the same when no content on
//!      either side is unpaired out there.
//!
//!    Evidence that disagrees (one old position seen at two new ones, two at one) pairs
//!    nothing: a pairing is unique or it isn't made.
//! 4. **Keys.** A paired position takes the old key; every other keyed position of the new
//!    version gets a new key from the sheet's counter, which starts where the old version's
//!    stopped. A key is never minted twice in a sheet, so a deleted row's key never comes back.
//!
//! **Equal rows and columns** (the same content more than once): which is which is a choice
//! the content can't make. The aligner still pairs them, in order, so every key is defined, and
//! reports them ([`PosMap::ambiguous`]); the merge keeps both rather than rest on one.

use std::collections::{BTreeMap, BTreeSet};

use crate::addr::{MAX_COL, MAX_ROW};
use crate::align::{align, Aligned, Item};
use crate::formula::{skeleton, Endpoint, Parsed, Reference};
use crate::keys::{Axis, AxisKey, SheetKey};
use crate::model::{Cell, FormulaKind, Sheet, Value, Workbook};

/// FNV-1a, 64 bits: a fixed hash, the same on every machine.
fn fnv(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= u64::from(x);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn put(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

/// A cell's content, without its position: type, value, formula skeleton, style.
pub(crate) fn cell_loose(c: &Cell) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    put(&mut out, c.value.type_word().as_bytes());
    match &c.value {
        Value::Empty => put(&mut out, b""),
        Value::Number(s) | Value::Error(s) | Value::Date(s) => put(&mut out, s.as_bytes()),
        Value::Text { text, .. } => put(&mut out, text.as_bytes()),
        Value::Bool(b) => put(&mut out, &[u8::from(*b)]),
    }
    match &c.formula {
        Some(f) => {
            let p = Parsed {
                refs: f.refs.clone(),
            };
            let kind: &[u8] = match f.kind {
                FormulaKind::Array { .. } => b"a",
                FormulaKind::DataTable => b"t",
                _ => b"f",
            };
            put(&mut out, kind);
            put(&mut out, skeleton(&f.text, &p).as_bytes());
        }
        None => put(&mut out, b"-"),
    }
    put(&mut out, &c.style.unwrap_or(u32::MAX).to_le_bytes());
    out
}

/// What [`carry`] did to one sheet of the new version.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetCarry {
    pub sheet: SheetKey,
    /// Keyed rows (columns) that took an old key.
    pub rows_kept: usize,
    pub cols_kept: usize,
    /// Keyed rows (columns) that got a new key.
    pub rows_minted: usize,
    pub cols_minted: usize,
    /// Content rows paired out of their old relative order (moved, sorted).
    pub rows_moved: usize,
    /// The rows' and columns' pairing, old position → new.
    pub rows: PosMap,
    pub cols: PosMap,
}

/// What [`carry`] did, per sheet of the new version that the old one has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Carried {
    pub sheets: Vec<SheetCarry>,
}

/// One axis's pairing, by position: old → new ([`PosMap::map`] for any position).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PosMap {
    to_new: BTreeMap<u32, u32>,
    to_old: BTreeMap<u32, u32>,
    /// Stable content pairs, (old, new), increasing in both.
    stable: Vec<(u32, u32)>,
    /// Content positions on each side (rows written / columns with cells).
    old_content: BTreeSet<u32>,
    new_content: BTreeSet<u32>,
    moved: usize,
    /// Old content positions whose pairing was a choice among equal items.
    ambiguous: BTreeSet<u32>,
}

impl PosMap {
    fn of(old_pos: &[u32], new_pos: &[u32], al: &Aligned) -> PosMap {
        let mut m = PosMap {
            old_content: old_pos.iter().copied().collect(),
            new_content: new_pos.iter().copied().collect(),
            ..PosMap::default()
        };
        for (n, o) in al.pairs.iter().enumerate() {
            if let Some(o) = o {
                m.to_new.insert(old_pos[*o], new_pos[n]);
                m.to_old.insert(new_pos[n], old_pos[*o]);
            }
        }
        m.stable = al
            .stable
            .iter()
            .map(|&(o, n)| (old_pos[o], new_pos[n]))
            .collect();
        m.moved = m.to_new.len() - m.stable.len();
        m.ambiguous = al.ambiguous.iter().map(|&o| old_pos[o]).collect();
        m
    }

    /// The old positions whose identity in the new version is a choice among equal rows
    /// (columns): the same content more than once on a side ([`crate::align`]).
    pub fn ambiguous(&self) -> &BTreeSet<u32> {
        &self.ambiguous
    }

    /// Where an old position is in the new version: its pair, else by interpolation (any
    /// position, keyed or not), else `None`.
    pub fn map(&self, q: u32, max: u32) -> Option<u32> {
        if let Some(&n) = self.to_new.get(&q) {
            return Some(n);
        }
        if self.old_content.contains(&q) {
            return None;
        }
        self.interpolate(q, max, false)
            .filter(|n| !self.to_old.contains_key(n))
    }

    /// How many content items were paired out of their old relative order (moved, sorted).
    pub fn moved(&self) -> usize {
        self.moved
    }

    /// Whether every paired position kept its place and nothing old went away unpaired: the
    /// axis changed no position.
    pub fn is_identity(&self) -> bool {
        self.to_new.iter().all(|(o, n)| o == n)
            && self.old_content.iter().all(|p| self.to_new.contains_key(p))
    }

    /// The new position an old position takes by interpolation, if any. `strict`: only between
    /// two stable pairs (the strongest evidence, the one that may carry an old content row's
    /// key to its emptied place).
    fn interpolate(&self, q: u32, max: u32, strict: bool) -> Option<u32> {
        let i = self.stable.partition_point(|s| s.0 < q);
        let before = i.checked_sub(1).map(|j| self.stable[j]);
        let after = self.stable.get(i).copied();
        let cand = match (before, after) {
            (Some(a), Some(b)) => {
                (b.0 - a.0 == b.1 - a.1).then(|| i64::from(a.1) + i64::from(q - a.0))
            }
            _ if strict => None,
            (Some(a), None) => {
                let quiet = self
                    .old_content
                    .range(a.0 + 1..)
                    .all(|p| self.to_new.contains_key(p));
                quiet.then(|| i64::from(a.1) + i64::from(q - a.0))
            }
            (None, Some(b)) => {
                let quiet = self
                    .old_content
                    .range(..b.0)
                    .all(|p| self.to_new.contains_key(p));
                quiet.then(|| i64::from(b.1) - i64::from(b.0 - q))
            }
            (None, None) => self.old_content.is_empty().then_some(i64::from(q)),
        }?;
        (1..=i64::from(max)).contains(&cand).then_some(cand as u32)
    }
}

/// Evidence for content-free positions: per (sheet index in the new version, rows?), old → new
/// votes.
type Votes = BTreeMap<(usize, bool), BTreeMap<u32, BTreeSet<u32>>>;

fn vote(votes: &mut Votes, sheet: usize, rows: bool, old: u32, new: u32) {
    votes
        .entry((sheet, rows))
        .or_default()
        .entry(old)
        .or_default()
        .insert(new);
}

fn vote_endpoints(votes: &mut Votes, sheet: usize, a: &Endpoint, b: &Endpoint) {
    if let (Some(x), Some(y)) = (a.row, b.row) {
        vote(votes, sheet, true, x.index, y.index);
    }
    if let (Some(x), Some(y)) = (a.col, b.col) {
        vote(votes, sheet, false, x.index, y.index);
    }
}

/// References that say the same thing in both versions: each pair's corners vote.
fn vote_refs(
    votes: &mut Votes,
    prev: &Workbook,
    next: &Workbook,
    (pr, ph): (&[Reference], Option<usize>),
    (nr, nh): (&[Reference], Option<usize>),
    ptext: &str,
    ntext: &str,
) {
    let pp = Parsed { refs: pr.to_vec() };
    let np = Parsed { refs: nr.to_vec() };
    if pr.len() != nr.len() || skeleton(ptext, &pp) != skeleton(ntext, &np) {
        return;
    }
    for (a, b) in pr.iter().zip(nr) {
        let (Some(ts), Some(tn)) = (prev.target_sheet(a, ph), next.target_sheet(b, nh)) else {
            continue;
        };
        if prev.sheets[ts].key != next.sheets[tn].key {
            continue;
        }
        vote_endpoints(votes, tn, &a.first, &b.first);
        vote_endpoints(votes, tn, &a.last, &b.last);
    }
}

/// The content columns of a sheet and their items.
fn col_items(s: &Sheet) -> (Vec<u32>, Vec<Item>) {
    let mut by: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for r in &s.rows {
        for c in &r.cells {
            by.entry(c.col).or_default().push(fnv(&cell_loose(c)));
        }
    }
    let pos: Vec<u32> = by.keys().copied().collect();
    let items = by
        .into_values()
        .map(|mut parts| {
            parts.sort_unstable();
            let mut sig = Vec::with_capacity(parts.len() * 8);
            for p in &parts {
                sig.extend_from_slice(&p.to_le_bytes());
            }
            Item { sig, parts }
        })
        .collect();
    (pos, items)
}

/// The rows of a sheet as items, each cell under its column's identity.
fn row_items(s: &Sheet, col_id: &dyn Fn(u32) -> u64) -> (Vec<u32>, Vec<Item>) {
    let pos = s.rows.iter().map(|r| r.index).collect();
    let items = s
        .rows
        .iter()
        .map(|r| {
            let mut sig = Vec::new();
            let mut parts = Vec::with_capacity(r.cells.len());
            for c in &r.cells {
                let mut cell = col_id(c.col).to_le_bytes().to_vec();
                cell.extend(cell_loose(c));
                parts.push(fnv(&cell));
                put(&mut sig, &cell);
            }
            put(&mut sig, b"row");
            put(&mut sig, &r.style.unwrap_or(u32::MAX).to_le_bytes());
            sig.push(u8::from(r.hidden));
            parts.sort_unstable();
            Item { sig, parts }
        })
        .collect();
    (pos, items)
}

/// Carry `prev`'s row and column keys to `next` ([`mod@crate::carry`]: the rules): `next`'s
/// axes and its rows' keys are replaced. A pure function of the two versions.
pub fn carry(prev: &Workbook, next: &mut Workbook) -> Carried {
    // 1-2. content, per sheet both versions have
    let mut maps: BTreeMap<usize, (usize, PosMap, PosMap)> = BTreeMap::new();
    for (ni, ns) in next.sheets.iter().enumerate() {
        let Some(pi) = prev.sheets.iter().position(|s| s.key == ns.key) else {
            continue;
        };
        let ps = &prev.sheets[pi];
        let (pcp, pci) = col_items(ps);
        let (ncp, nci) = col_items(ns);
        let cal = align(&pci, &nci);
        let cols = PosMap::of(&pcp, &ncp, &cal);
        let pid = |c: u32| u64::from(c);
        let nid = |c: u32| match cols.to_old.get(&c) {
            Some(&o) => u64::from(o),
            None => (1u64 << 40) + u64::from(c),
        };
        let (prp, pri) = row_items(ps, &pid);
        let (nrp, nri) = row_items(ns, &nid);
        let ral = align(&pri, &nri);
        let rows = PosMap::of(&prp, &nrp, &ral);
        maps.insert(ni, (pi, rows, cols));
    }

    // 3. evidence for content-free positions
    let mut votes: Votes = BTreeMap::new();
    for (&ni, (pi, rows, cols)) in &maps {
        let (ps, ns) = (&prev.sheets[*pi], &next.sheets[ni]);
        for r in &ns.rows {
            let Some(&pr) = rows.to_old.get(&r.index) else {
                continue;
            };
            for c in &r.cells {
                let (Some(f), Some(&pc)) = (&c.formula, cols.to_old.get(&c.col)) else {
                    continue;
                };
                let Some(Some(pf)) = ps
                    .cell(crate::addr::CellRef { row: pr, col: pc })
                    .map(|x| x.formula.as_ref())
                else {
                    continue;
                };
                vote_refs(
                    &mut votes,
                    prev,
                    next,
                    (&pf.refs, Some(*pi)),
                    (&f.refs, Some(ni)),
                    &pf.text,
                    &f.text,
                );
            }
        }
        for &t in &ns.tables {
            let nt = &next.tables[t];
            if let Some(pt) = prev.tables.iter().find(|x| x.id == nt.id && x.sheet == *pi) {
                for (a, b) in [(pt.area.first, nt.area.first), (pt.area.last, nt.area.last)] {
                    vote(&mut votes, ni, true, a.row, b.row);
                    vote(&mut votes, ni, false, a.col, b.col);
                }
            }
        }
    }
    let scope_key = |wb: &Workbook, s: Option<usize>| s.map(|i| wb.sheets[i].key.clone());
    for nn in &next.names {
        let nk = scope_key(next, nn.scope);
        if let Some(pn) = prev.names.iter().find(|p| {
            p.name.to_lowercase() == nn.name.to_lowercase() && scope_key(prev, p.scope) == nk
        }) {
            vote_refs(
                &mut votes,
                prev,
                next,
                (&pn.refs, pn.scope),
                (&nn.refs, nn.scope),
                &pn.text,
                &nn.text,
            );
        }
    }

    // 4. keys
    let mut out = Carried::default();
    for (ni, (pi, mut rows, mut cols)) in maps {
        let ps = &prev.sheets[pi];
        for (axis, rows_axis) in [(&mut rows, true), (&mut cols, false)] {
            let old_axis = if rows_axis {
                &ps.row_axis
            } else {
                &ps.col_axis
            };
            let max = if rows_axis { MAX_ROW } else { MAX_COL };
            // votes first: one new position each way, and not against content
            if let Some(v) = votes.get(&(ni, rows_axis)) {
                let mut claims: BTreeMap<u32, usize> = BTreeMap::new();
                for news in v.values() {
                    if news.len() == 1 {
                        *claims.entry(*news.iter().next().unwrap_or(&0)).or_default() += 1;
                    }
                }
                for (&o, news) in v {
                    if news.len() != 1 {
                        continue;
                    }
                    let n = *news.iter().next().unwrap_or(&0);
                    let clean = claims.get(&n) == Some(&1)
                        && !axis.old_content.contains(&o)
                        && !axis.to_new.contains_key(&o)
                        && !axis.to_old.contains_key(&n);
                    if clean {
                        axis.to_new.insert(o, n);
                        axis.to_old.insert(n, o);
                    }
                }
            }
            // then interpolation for the old keyed positions still unpaired
            // (an old content row unpaired, between two stable pairs the same distance apart,
            // was emptied or rewritten in its place, not deleted: nothing below it moved)
            for &(q, _) in old_axis.entries() {
                if axis.to_new.contains_key(&q) {
                    continue;
                }
                let strict = axis.old_content.contains(&q);
                if let Some(n) = axis.interpolate(q, max, strict) {
                    if !axis.to_old.contains_key(&n) {
                        axis.to_new.insert(q, n);
                        axis.to_old.insert(n, q);
                    }
                }
            }
        }
        let ns = &mut next.sheets[ni];
        let mut report = SheetCarry {
            sheet: ns.key.clone(),
            rows_moved: rows.moved,
            ..SheetCarry::default()
        };
        let (rk, rm) = (&mut report.rows_kept, &mut report.rows_minted);
        ns.row_axis = rekey('r', &ns.row_axis, &ps.row_axis, &rows, rk, rm);
        let (ck, cm) = (&mut report.cols_kept, &mut report.cols_minted);
        ns.col_axis = rekey('c', &ns.col_axis, &ps.col_axis, &cols, ck, cm);
        for r in &mut ns.rows {
            if let Some(k) = ns.row_axis.key_at(r.index) {
                r.key = k.clone();
            }
        }
        report.rows = rows;
        report.cols = cols;
        out.sheets.push(report);
    }
    out
}

/// The new axis: the new version's keyed positions and every old position's image, old keys
/// where paired, new keys from the old counter elsewhere.
fn rekey(
    prefix: char,
    new_axis: &Axis,
    old_axis: &Axis,
    m: &PosMap,
    kept: &mut usize,
    minted: &mut usize,
) -> Axis {
    let mut positions: BTreeSet<u32> = new_axis.entries().iter().map(|e| e.0).collect();
    for &(q, _) in old_axis.entries() {
        if let Some(&n) = m.to_new.get(&q) {
            positions.insert(n);
        }
    }
    let mut next = old_axis.next().max(1);
    let mut entries: Vec<(u32, AxisKey)> = Vec::with_capacity(positions.len());
    for p in positions {
        let old = m.to_old.get(&p).and_then(|&q| old_axis.key_at(q));
        let key = match old {
            Some(k) => {
                *kept += 1;
                k.clone()
            }
            None => {
                *minted += 1;
                Axis::mint_next(prefix, &mut next)
            }
        };
        entries.push((p, key));
    }
    Axis::from_entries(prefix, entries, next)
}
