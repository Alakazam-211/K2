//! The live workbook as a verb or the view reads it ([`Book`]): sheets by id and name, each
//! sheet's rows and columns with their positions (worked out from the list order and the gaps,
//! never stored), cells and their registers; and the edits a verb builds ([`Batch`]), with
//! new keys minted and the gaps kept right ([`Book::layout`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use k2_mpc_base::doc::Edit;
use k2_mpc_base::elem::{Anchor, Key, KeyedRoot, KeyedState, ListOp, MapOp, Value};
use k2_mpc_base::session::View;

use super::keyed::Places;
use super::model::{
    cell_key, f, parse_key, prop, sheet_key, Ax, Parsed, Reg, Struct, BOOK, CELLS, COLS, COL_PROPS,
    ROWS, SHEETS, SHEET_PROPS,
};

static EMPTY_MAP: BTreeMap<String, Value> = BTreeMap::new();

/// One keyed row or column of a sheet, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub n: u64,
    pub key: Key,
    /// From 1.
    pub pos: u32,
    /// As stored (0 when absent).
    pub gap: u32,
}

/// A sheet's rows or columns, in order, with their positions.
#[derive(Debug, Clone, Default)]
pub struct Axis {
    pub entries: Vec<Entry>,
    by_n: HashMap<u64, usize>,
}

impl Axis {
    /// The position of key number `n`, when it is live.
    pub fn pos_of(&self, n: u64) -> Option<u32> {
        self.by_n.get(&n).map(|&i| self.entries[i].pos)
    }
    /// The entry of key number `n`.
    pub fn entry(&self, n: u64) -> Option<&Entry> {
        self.by_n.get(&n).map(|&i| &self.entries[i])
    }
    /// The entry at position `pos`, when it is keyed.
    pub fn at(&self, pos: u32) -> Option<&Entry> {
        self.entries
            .binary_search_by_key(&pos, |e| e.pos)
            .ok()
            .map(|i| &self.entries[i])
    }
    /// The index of the first entry at or after `pos`.
    pub fn first_from(&self, pos: u32) -> usize {
        self.entries.partition_point(|e| e.pos < pos)
    }
    /// The last position keyed (0 when none).
    pub fn last_pos(&self) -> u32 {
        self.entries.last().map_or(0, |e| e.pos)
    }
}

/// The live workbook, read-only.
pub struct Book<'v> {
    sheets: &'v [(Key, Value)],
    rows: &'v [(Key, Value)],
    cols: &'v [(Key, Value)],
    rows_hidden: Option<&'v BTreeMap<Key, Value>>,
    cols_hidden: Option<&'v BTreeMap<Key, Value>>,
    sheets_hidden: Option<&'v BTreeMap<Key, Value>>,
    pub sp: &'v BTreeMap<String, Value>,
    pub cells: &'v BTreeMap<String, Value>,
    pub cp: &'v BTreeMap<String, Value>,
    pub book: &'v BTreeMap<String, Value>,
    axes: RefCell<HashMap<(u32, Ax), Rc<Axis>>>,
}

impl<'v> Book<'v> {
    /// The workbook in a verb's view.
    pub fn of(view: &'v View) -> Book<'v> {
        Book {
            sheets: view.list(SHEETS).unwrap_or(&[]),
            rows: view.list(ROWS).unwrap_or(&[]),
            cols: view.list(COLS).unwrap_or(&[]),
            rows_hidden: view.hidden(ROWS),
            cols_hidden: view.hidden(COLS),
            sheets_hidden: view.hidden(SHEETS),
            sp: view.map(SHEET_PROPS).unwrap_or(&EMPTY_MAP),
            cells: view.map(CELLS).unwrap_or(&EMPTY_MAP),
            cp: view.map(COL_PROPS).unwrap_or(&EMPTY_MAP),
            book: view.map(BOOK).unwrap_or(&EMPTY_MAP),
            axes: RefCell::new(HashMap::new()),
        }
    }

    /// The workbook in a keyed state (the view's derive hook).
    pub fn of_state(state: &'v KeyedState) -> Book<'v> {
        let root = |n: &str| state.roots.iter().find(|(r, _)| r == n).map(|(_, x)| x);
        let list = |n: &str| match root(n) {
            Some(KeyedRoot::List { live, hidden, .. }) => (live.as_slice(), Some(hidden)),
            _ => (&[][..], None),
        };
        let map = |n: &str| match root(n) {
            Some(KeyedRoot::Map(m)) => m,
            _ => &EMPTY_MAP,
        };
        let (sheets, sheets_hidden) = list(SHEETS);
        let (rows, rows_hidden) = list(ROWS);
        let (cols, cols_hidden) = list(COLS);
        Book {
            sheets,
            rows,
            cols,
            rows_hidden,
            cols_hidden,
            sheets_hidden,
            sp: map(SHEET_PROPS),
            cells: map(CELLS),
            cp: map(COL_PROPS),
            book: map(BOOK),
            axes: RefCell::new(HashMap::new()),
        }
    }

    /// The live sheets, in tab order: `(sheetId, kind)`.
    pub fn sheets(&self) -> Vec<(u32, &'v str)> {
        self.sheets
            .iter()
            .filter_map(|(k, v)| match parse_key(k.as_str()) {
                Some(Parsed::Sheet(s)) => Some((s, v.as_str().unwrap_or(""))),
                _ => None,
            })
            .collect()
    }

    /// A live sheet's position (from 0).
    pub fn sheet_position(&self, sid: u32) -> Option<usize> {
        let k = sheet_key(sid);
        self.sheets.iter().position(|(x, _)| *x == k)
    }

    pub fn sheet_field(&self, sid: u32, fld: &str) -> Option<&'v str> {
        self.sp
            .get(&prop(&format!("s{sid}"), fld))
            .and_then(Value::as_str)
    }

    /// A live sheet's structure facet.
    pub fn structure(&self, sid: u32) -> Struct {
        self.sheet_field(sid, f::STRUCT)
            .and_then(Struct::parse)
            .unwrap_or(Struct::NEW)
    }

    /// The fields of sheet `sid` whose names start with `head` (`merge/`, `table/`), with the
    /// rest of their names.
    pub fn sheet_fields_with(&self, sid: u32, head: &str) -> Vec<(String, &'v str)> {
        let start = prop(&format!("s{sid}"), head);
        self.sp
            .range(start.clone()..)
            .take_while(|(k, _)| k.starts_with(&start))
            .filter_map(|(k, v)| Some((k[start.len()..].to_owned(), v.as_str()?)))
            .collect()
    }

    pub fn book_field(&self, k: &str) -> Option<&'v str> {
        self.book.get(k).and_then(Value::as_str)
    }

    /// Whether a recalculation mark is set (`recalc/<n>`, [`super::model`]): a formula's cached
    /// result may be out of date.
    pub fn recalc_marked(&self) -> bool {
        self.book
            .range(f::RECALC.to_owned()..)
            .next()
            .is_some_and(|(k, _)| k.starts_with(f::RECALC))
    }

    /// A live sheet by name, ignoring case.
    pub fn sheet_by_name(&self, name: &str) -> Option<u32> {
        let want = name.to_lowercase();
        self.sheets()
            .into_iter()
            .map(|(s, _)| s)
            .find(|s| self.sheet_field(*s, f::NAME).map(str::to_lowercase) == Some(want.clone()))
    }

    /// Every sheet id the store holds, live or deleted.
    pub fn all_sheet_ids(&self) -> Vec<u32> {
        let live = self.sheets.iter().map(|(k, _)| k);
        let gone = self.sheets_hidden.into_iter().flat_map(|h| h.keys());
        live.chain(gone)
            .filter_map(|k| match parse_key(k.as_str()) {
                Some(Parsed::Sheet(s)) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn list(&self, ax: Ax) -> &'v [(Key, Value)] {
        match ax {
            Ax::Row => self.rows,
            Ax::Col => self.cols,
        }
    }

    fn hidden(&self, ax: Ax) -> Option<&'v BTreeMap<Key, Value>> {
        match ax {
            Ax::Row => self.rows_hidden,
            Ax::Col => self.cols_hidden,
        }
    }

    fn props(&self, ax: Ax) -> &'v BTreeMap<String, Value> {
        match ax {
            Ax::Row => self.cells,
            Ax::Col => self.cp,
        }
    }

    /// A sheet's rows or columns with their positions: a walk of the list (O(the workbook's
    /// rows or columns)), kept for the rest of the call.
    pub fn axis(&self, sid: u32, ax: Ax) -> Rc<Axis> {
        if let Some(a) = self.axes.borrow().get(&(sid, ax)) {
            return a.clone();
        }
        let head = format!("s{sid}-{}", ax.tag());
        let props = self.props(ax);
        let mut a = Axis::default();
        let mut pos = 0u32;
        for (k, _) in self.list(ax) {
            let Some(rest) = k.as_str().strip_prefix(&head) else {
                continue;
            };
            let Ok(n) = rest.parse::<u64>() else {
                continue;
            };
            let gap: u32 = if crate::mutant::active("GapLost") {
                0
            } else {
                props
                    .get(&prop(k.as_str(), ax.gap()))
                    .and_then(Value::as_str)
                    .and_then(|g| g.parse().ok())
                    .unwrap_or(0)
            };
            pos = pos.saturating_add(gap).saturating_add(1);
            a.by_n.insert(n, a.entries.len());
            a.entries.push(Entry {
                n,
                key: k.clone(),
                pos,
                gap,
            });
        }
        let a = Rc::new(a);
        self.axes.borrow_mut().insert((sid, ax), a.clone());
        a
    }

    /// The next key number for sheet `sid`'s axis: one past the higher of the book's mark and
    /// every key the store holds for it, live or deleted.
    pub fn next_n(&self, sid: u32, ax: Ax) -> u64 {
        let mark: u64 = self
            .book_field(&ax.mark(sid))
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        let head = format!("s{sid}-{}", ax.tag());
        let num = |k: &Key| -> Option<u64> { k.as_str().strip_prefix(&head)?.parse().ok() };
        let live = self.list(ax).iter().filter_map(|(k, _)| num(k)).max();
        let gone = self.hidden(ax).and_then(|h| h.keys().filter_map(num).max());
        let store = live.max(gone).unwrap_or(0);
        let base = if crate::mutant::active("KeyReused") {
            store.min(mark)
        } else {
            mark.max(store)
        };
        base + 1
    }

    /// A row's cell register at column key number `c`.
    pub fn reg(&self, row: &Key, c: u64) -> Option<Reg> {
        self.cells
            .get(&cell_key(row.as_str(), c))
            .and_then(Value::as_str)
            .and_then(Reg::parse)
    }

    /// A row's cells: `(column key number, register)`, in key order.
    pub fn row_cells(&self, row: &Key) -> Vec<(u64, Reg)> {
        let start = format!("{}{}", row.as_str(), k2_mpc_base::table::CELL_SEP);
        self.cells
            .range(start.clone()..)
            .take_while(|(k, _)| k.starts_with(&start))
            .filter_map(|(k, v)| {
                let c = k[start.len()..].strip_prefix('c')?.parse().ok()?;
                Some((c, Reg::parse(v.as_str()?)?))
            })
            .collect()
    }

    /// Every cell register of the workbook whose formula holds a token: `(cells key, row key,
    /// register)`.
    pub fn keyed_formulas(&self) -> Vec<(&'v str, Reg)> {
        self.cells
            .iter()
            // a register holding a token: its JSON spells U+0001 as an escape
            .filter(|(_, v)| v.as_str().is_some_and(|s| s.contains("\\u0001")))
            .filter_map(|(k, v)| {
                super::model::parse_cell_key(k)?;
                Some((k.as_str(), Reg::parse(v.as_str()?)?))
            })
            .collect()
    }
}

impl Places for Book<'_> {
    fn name_of(&self, sheet: u32) -> Option<String> {
        self.sheet_position(sheet)?;
        self.sheet_field(sheet, f::NAME).map(str::to_owned)
    }
    fn sheet_named(&self, name: &str) -> Option<u32> {
        self.sheet_by_name(name)
    }
    fn row_at(&self, sheet: u32, n: u64) -> Option<u32> {
        self.axis(sheet, Ax::Row).pos_of(n)
    }
    fn col_at(&self, sheet: u32, n: u64) -> Option<u32> {
        self.axis(sheet, Ax::Col).pos_of(n)
    }
}

// ---------- edits ----------

/// The edits a verb builds, root by root; map ops by key (the last set wins).
#[derive(Debug, Default)]
pub struct Batch {
    lists: BTreeMap<&'static str, Vec<ListOp>>,
    maps: BTreeMap<&'static str, BTreeMap<String, Option<Value>>>,
}

impl Batch {
    pub fn list(&mut self, root: &'static str, op: ListOp) {
        self.lists.entry(root).or_default().push(op);
    }
    pub fn set(&mut self, root: &'static str, key: String, v: impl Into<String>) {
        self.maps
            .entry(root)
            .or_default()
            .insert(key, Some(Value::str(v.into())));
    }
    pub fn delete(&mut self, root: &'static str, key: String) {
        self.maps.entry(root).or_default().insert(key, None);
    }
    /// The edits: lists in the schema's order, then maps.
    pub fn edits(self) -> Vec<Edit> {
        let mut out = Vec::new();
        for root in [SHEETS, ROWS, COLS] {
            if let Some(ops) = self.lists.get(root).filter(|o| !o.is_empty()) {
                out.push(Edit::List {
                    root: root.to_owned(),
                    ops: ops.clone(),
                });
            }
        }
        for (root, m) in self.maps {
            let ops: Vec<MapOp> = m
                .into_iter()
                .map(|(key, v)| match v {
                    Some(value) => MapOp::Set { key, value },
                    None => MapOp::Delete { key },
                })
                .collect();
            if !ops.is_empty() {
                out.push(Edit::Map {
                    root: root.to_owned(),
                    ops,
                });
            }
        }
        out
    }
}

/// One element of an axis after a verb: an existing key (by number) or a new one, at its new
/// position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub n: u64,
    pub new: bool,
    pub pos: u32,
}

impl Book<'_> {
    /// Lay a sheet's axis out as `after` says (every surviving and new element, in order, with
    /// its position): list deletes for the keys that went, inserts for the new ones (each
    /// after the one before it in `after`, or before the first survivor), and the gap fields
    /// set or removed so each element's gap is its position less the previous one's, less one.
    /// A row also gets its `@sheet` field.
    pub fn layout(&self, b: &mut Batch, sid: u32, ax: Ax, after: &[Placed]) -> Result<(), String> {
        let now = self.axis(sid, ax);
        let keep: std::collections::HashSet<u64> =
            after.iter().filter(|p| !p.new).map(|p| p.n).collect();
        for e in &now.entries {
            if !keep.contains(&e.n) {
                b.list(ax.root(), ListOp::Delete { key: e.key.clone() });
            }
        }
        let key = |n: u64| ax.key(sid, n).ok_or_else(|| "a key too long".to_owned());
        let first_old = after.iter().find(|p| !p.new).map(|p| p.n);
        let mut prev: Option<u64> = None;
        let mut prev_pos = 0u32;
        for p in after {
            let k = key(p.n)?;
            if p.new {
                let at = match (prev, first_old) {
                    (Some(x), _) => Anchor::After(key(x)?),
                    (None, Some(o)) => Anchor::Before(key(o)?),
                    (None, None) => Anchor::End,
                };
                b.list(
                    ax.root(),
                    ListOp::Insert {
                        key: k.clone(),
                        at,
                        value: Value::str(if ax == Ax::Row { "row" } else { "col" }),
                    },
                );
                if ax == Ax::Row {
                    b.set(CELLS, prop(k.as_str(), f::R_SHEET), sid.to_string());
                }
            }
            if p.pos <= prev_pos {
                return Err("positions out of order".into());
            }
            let gap = p.pos - prev_pos - 1;
            let stored = if p.new {
                0
            } else {
                now.entry(p.n).map_or(0, |e| e.gap)
            };
            if gap != stored || (p.new && gap > 0) {
                let gk = prop(k.as_str(), ax.gap());
                if gap > 0 {
                    b.set(ax.props(), gk, gap.to_string());
                } else {
                    b.delete(ax.props(), gk);
                }
            }
            prev = Some(p.n);
            prev_pos = p.pos;
        }
        Ok(())
    }

    /// The keys at `positions` of a sheet's axis, minting the ones not keyed: returns each
    /// position's key number, and lays the axis out with the new ones in place (no position
    /// moves).
    pub fn key_positions(
        &self,
        b: &mut Batch,
        sid: u32,
        ax: Ax,
        positions: &[u32],
    ) -> Result<BTreeMap<u32, u64>, String> {
        let now = self.axis(sid, ax);
        let mut out = BTreeMap::new();
        let mut fresh: Vec<u32> = Vec::new();
        for &p in positions {
            match now.at(p) {
                Some(e) => {
                    out.insert(p, e.n);
                }
                None => fresh.push(p),
            }
        }
        fresh.sort_unstable();
        fresh.dedup();
        if fresh.is_empty() {
            return Ok(out);
        }
        let next = self.next_n(sid, ax);
        let mut after: Vec<Placed> = now
            .entries
            .iter()
            .map(|e| Placed {
                n: e.n,
                new: false,
                pos: e.pos,
            })
            .collect();
        for (i, p) in fresh.into_iter().enumerate() {
            let n = next + i as u64;
            out.insert(p, n);
            after.push(Placed {
                n,
                new: true,
                pos: p,
            });
        }
        after.sort_by_key(|p| p.pos);
        self.layout(b, sid, ax, &after)?;
        Ok(out)
    }
}
