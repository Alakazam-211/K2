//! The workbook as the live store holds it: the roots, keys and fields ([`import`] reads a file
//! into them).
//!
//! | Root | Kind | Holds |
//! |---|---|---|
//! | `sheets` | MovableList | one element per sheet, key `s<sheetId>`, value its kind (`worksheet`, `chartsheet`, `dialogsheet`); order is tab order |
//! | `sheet_props` | Map, composite with `sheets` | `<sheet>\x1f<field>` |
//! | `rows` | MovableList | one element per keyed row, workbook-wide, key `s<sheetId>-r<n>`, value `row`; a sheet's rows, top to bottom, are the subsequence with its prefix |
//! | `cells` | Map, composite with `rows` | `<row key>\x1fc<n>`: one cell, one register; `<row key>\x1f@<field>`: a row's fields |
//! | `cols` | MovableList | one element per keyed column, key `s<sheetId>-c<n>`, value `col` |
//! | `col_props` | Map, composite with `cols` | `<col key>\x1f<field>` |
//! | `book` | Map | the minting marks and facts read only |
//!
//! **Positions are never stored.** A row's number is its place in its sheet's run plus the blank
//! rows before it: its `@gap` (blank rows above it since the sheet's previous keyed row; absent
//! when none), so a row insert is list inserts and one or two `@gap` sets, never a rewrite of the
//! rows below. Columns the same, with `gap`. Which positions are keyed is the read model's rule
//! ([`crate::keys`]): every written row, every column holding a cell, and every position
//! something stands on (references, merges, tables, column formats).
//!
//! **A cell register** is one compact JSON object of strings, so a value, its type and its
//! formula change together ([`Reg`]): `t` (`n`, `s`, `b`, `e`, `d`; absent for no value), `v`
//! (the value; a formula's cached result), `f` (the formula without `=`, references as keys:
//! [`super::keyed`]), `fk` (`shared`, `array:<keyed area>`, `dtable`; absent for a normal
//! formula), `s` (the style index, carried).
//!
//! **Row fields:** `@sheet` (its `sheetId`, always: the view schema reads it), then only when
//! not the default: `@gap`, `@ht`, `@hidden`, `@s`. **Column fields:** `gap`, `w`, `hidden`,
//! `s`, from the column format covering it.
//!
//! **Sheet fields:** `sid`, `name`, `state` (`visible`, `hidden`, `veryHidden`), `hidden` (`1`
//! for both hidden states: the view's), `edit` (`0`: a chart or dialog sheet, no cells),
//! `shift` (`0`: the sheet holds positions this pack can't move, so its row and column verbs
//! refuse), `struct` (**the structure facet**, [`Struct`]: every row and column insert and
//! delete on the sheet writes it in its own change; a verb given an A1 address refuses when it
//! moved since the version the verb names), `arrays` (`1`: it holds an array formula or a data
//! table), `merge/<i>` and `table/<id>` (merged ranges and tables, as keyed areas: a token's
//! body, [`super::keyed`]), `anchor/<i>` (a drawing object's cells, `two:`, `one:` or `abs:` then
//! its keyed area: how it moves with them, [`crate::drawing`]), `notecell/<i>` and `note/<i>` (a
//! comment's cell and its note box, [`crate::notes`]), `brk/r/<i>` and `brk/c/<i>` (a page
//! break: the key numbers of the rows or columns on each side, `-` for none,
//! [`crate::pagebreak`]), `j/<n>` (the structural journal: each row and column insert and delete
//! since the file last held the doc, [`Entry`]; the splice applies them to the file's
//! positions in order, and a structural verb drops the ones the file holds).
//!
//! **Book fields:** `mark/s` (the highest `sheetId`), `mark/r/<sheetId>` and `mark/c/<sheetId>`
//! (the highest row and column key number minted at import), `named/<sheetId>` (`1`: a defined
//! name, a three-dimensional reference or a formula kept as text names the sheet, so a live
//! rename is refused), `date1904`, `fmt` (`1`), and **the recalculation marks**, `recalc/<n>`
//! (`1`): a formula's cached result may be out of date. Import writes `recalc/file` when the
//! file asks to be recalculated when opened (`calcPr fullCalcOnLoad`); every verb that writes
//! a cell or moves rows or columns writes `recalc/<n>`, `n` the version it ran on, in its own
//! change: one key per change, written once, so it never collides with another writer's and an
//! undo takes back only its own. An outside save that becomes the doc drops them all (the app
//! calculated the values it saved). A verb mints one past the higher of the mark and every key
//! the store holds for that sheet, live or deleted; marks are written by import (and later by
//! outside saves), never lowered.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use k2_mpc_base::doc::Neutral;
use k2_mpc_base::elem::{Key, Value};
use k2_mpc_base::session::Declined;
use k2_mpc_base::table::CELL_SEP;

use super::keyed::{self, Corner, Places, Token};
use crate::formula::{Reference, SheetRef};
use crate::limits::XlsxLimits;
use crate::model::{FormulaKind, SheetKind, Value as CellValue, Visibility, Workbook};
use crate::read::{open_package, read_package};

/// The roots.
pub const SHEETS: &str = "sheets";
pub const SHEET_PROPS: &str = "sheet_props";
pub const ROWS: &str = "rows";
pub const CELLS: &str = "cells";
pub const COLS: &str = "cols";
pub const COL_PROPS: &str = "col_props";
pub const BOOK: &str = "book";

/// The longest cell text the live store takes, in bytes: a cell over it declines the workbook
/// (`live_text_too_large`).
pub const TEXT_MAX: usize = 32 * 1024;

/// Field names.
pub mod f {
    // a sheet's
    pub const SID: &str = "sid";
    pub const NAME: &str = "name";
    pub const STATE: &str = "state";
    pub const HIDDEN: &str = "hidden";
    pub const EDIT: &str = "edit";
    pub const SHIFT: &str = "shift";
    pub const STRUCT: &str = "struct";
    pub const ARRAYS: &str = "arrays";
    pub const MERGE: &str = "merge/";
    pub const TABLE: &str = "table/";
    pub const ANCHOR: &str = "anchor/";
    pub const NOTE: &str = "note/";
    pub const NOTECELL: &str = "notecell/";
    pub const BRK_ROW: &str = "brk/r/";
    pub const BRK_COL: &str = "brk/c/";
    pub const JOURNAL: &str = "j/";
    // the book's
    pub const RECALC: &str = "recalc/";
    // a row's (in `cells`, after the row's key)
    pub const R_SHEET: &str = "@sheet";
    pub const R_GAP: &str = "@gap";
    pub const R_HT: &str = "@ht";
    pub const R_HIDDEN: &str = "@hidden";
    pub const R_STYLE: &str = "@s";
    // a column's
    pub const C_GAP: &str = "gap";
    pub const C_WIDTH: &str = "w";
    pub const C_HIDDEN: &str = "hidden";
    pub const C_STYLE: &str = "s";
}

/// The decline codes the live pack adds to the read model's.
pub mod code {
    /// A cell's text is over [`super::TEXT_MAX`].
    pub const TEXT_TOO_LARGE: &str = "live_text_too_large";
    /// A reference names a sheet the workbook doesn't have, or a key wouldn't fit the kit's.
    pub const UNKEYED: &str = "live_unkeyed";
}

/// The kit's longest key, in bytes.
pub const KEY_MAX: usize = 24;

/// A sheet's key: `s<sheetId>`.
pub fn sheet_key(sid: u32) -> Key {
    Key::new(format!("s{sid}")).expect("s<u32> is a key")
}

/// A row's key: `s<sheetId>-r<n>`, if it fits the kit's grammar.
pub fn row_key(sid: u32, n: u64) -> Option<Key> {
    Key::new(format!("s{sid}-r{n}")).ok()
}

/// A column's key: `s<sheetId>-c<n>`, if it fits.
pub fn col_key(sid: u32, n: u64) -> Option<Key> {
    Key::new(format!("s{sid}-c{n}")).ok()
}

/// Which axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ax {
    Row,
    Col,
}

impl Ax {
    pub fn tag(self) -> char {
        match self {
            Ax::Row => 'r',
            Ax::Col => 'c',
        }
    }
    /// The list root.
    pub fn root(self) -> &'static str {
        match self {
            Ax::Row => ROWS,
            Ax::Col => COLS,
        }
    }
    /// The map holding its fields.
    pub fn props(self) -> &'static str {
        match self {
            Ax::Row => CELLS,
            Ax::Col => COL_PROPS,
        }
    }
    /// Its gap field.
    pub fn gap(self) -> &'static str {
        match self {
            Ax::Row => f::R_GAP,
            Ax::Col => f::C_GAP,
        }
    }
    /// The key of number `n` in sheet `sid`.
    pub fn key(self, sid: u32, n: u64) -> Option<Key> {
        match self {
            Ax::Row => row_key(sid, n),
            Ax::Col => col_key(sid, n),
        }
    }
    /// The book's mark field for sheet `sid`.
    pub fn mark(self, sid: u32) -> String {
        format!("mark/{}/{sid}", self.tag())
    }
}

/// A parsed key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parsed {
    Sheet(u32),
    Axis(u32, Ax, u64),
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

/// What a key names.
pub fn parse_key(k: &str) -> Option<Parsed> {
    let rest = k.strip_prefix('s')?;
    match rest.split_once('-') {
        None => Some(Parsed::Sheet(num(rest)?)),
        Some((s, a)) => {
            let sid = num(s)?;
            if let Some(n) = a.strip_prefix('r') {
                Some(Parsed::Axis(sid, Ax::Row, num(n)?))
            } else {
                Some(Parsed::Axis(sid, Ax::Col, num(a.strip_prefix('c')?)?))
            }
        }
    }
}

/// A composite map key: `<elem>\x1f<field>`.
pub fn prop(elem: &str, field: &str) -> String {
    format!("{elem}{CELL_SEP}{field}")
}

/// A cell's key in `cells`: `<row key>\x1fc<n>`.
pub fn cell_key(row: &str, col_n: u64) -> String {
    format!("{row}{CELL_SEP}c{col_n}")
}

/// A `cells` key's row key and column number, when it is a cell's (not a row field's).
pub fn parse_cell_key(k: &str) -> Option<(&str, u64)> {
    let (row, c) = k.split_once(CELL_SEP)?;
    Some((row, num(c.strip_prefix('c')?)?))
}

// ---------- the cell register ----------

/// A cell register: what one cell holds, as one value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reg {
    pub t: Option<String>,
    pub v: Option<String>,
    pub f: Option<String>,
    pub fk: Option<String>,
    pub s: Option<String>,
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Json<'a> {
    b: &'a [u8],
    s: &'a str,
    i: usize,
}

impl Json<'_> {
    fn eat(&mut self, c: u8) -> Option<()> {
        (self.b.get(self.i) == Some(&c)).then(|| self.i += 1)
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = self.s.get(self.i..self.i + 4)?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = String::new();
        loop {
            let c = self.s.get(self.i..)?.chars().next()?;
            self.i += c.len_utf8();
            match c {
                '"' => return Some(out),
                '\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let a = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&a) {
                                self.eat(b'\\')?;
                                self.eat(b'u')?;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return None;
                                }
                                0x10000 + ((a - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                a
                            };
                            out.push(char::from_u32(cp)?);
                        }
                        _ => return None,
                    }
                }
                c if (c as u32) < 0x20 => return None,
                c => out.push(c),
            }
        }
    }
}

impl Reg {
    /// The register's value in the store.
    pub fn encode(&self) -> String {
        let mut out = String::from("{");
        let mut first = true;
        for (k, v) in [
            ("t", &self.t),
            ("v", &self.v),
            ("f", &self.f),
            ("fk", &self.fk),
            ("s", &self.s),
        ] {
            if let Some(v) = v {
                if !first {
                    out.push(',');
                }
                first = false;
                json_str(&mut out, k);
                out.push(':');
                json_str(&mut out, v);
            }
        }
        out.push('}');
        out
    }

    /// A stored register, or `None` when it isn't one.
    pub fn parse(s: &str) -> Option<Reg> {
        let mut j = Json {
            b: s.as_bytes(),
            s,
            i: 0,
        };
        let mut r = Reg::default();
        j.eat(b'{')?;
        if j.eat(b'}').is_some() {
            return (j.i == s.len()).then_some(r);
        }
        loop {
            let k = j.string()?;
            j.eat(b':')?;
            let v = Some(j.string()?);
            let slot = match k.as_str() {
                "t" => &mut r.t,
                "v" => &mut r.v,
                "f" => &mut r.f,
                "fk" => &mut r.fk,
                "s" => &mut r.s,
                _ => return None,
            };
            if slot.is_some() {
                return None;
            }
            *slot = v;
            if j.eat(b',').is_none() {
                break;
            }
        }
        j.eat(b'}')?;
        (j.i == s.len()).then_some(r)
    }

    /// Nothing in it (no value, formula or style): the register is removed.
    pub fn is_empty(&self) -> bool {
        self.t.is_none()
            && self.v.is_none()
            && self.f.is_none()
            && self.fk.is_none()
            && self.s.is_none()
    }
}

// ---------- the structure facet ----------

/// A structural op's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    None,
    Insert,
    Delete,
}

impl Op {
    fn word(self) -> &'static str {
        match self {
            Op::None => "-",
            Op::Insert => "ins",
            Op::Delete => "del",
        }
    }
    fn parse(s: &str) -> Option<Op> {
        Some(match s {
            "-" => Op::None,
            "ins" => Op::Insert,
            "del" => Op::Delete,
            _ => return None,
        })
    }
}

/// The last structural op on one axis of a sheet: its kind and the doc version it was made on
/// (its change is the next one). It is written when the sync point has reached its change: `at`
/// is below the sync point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Last {
    pub op: Op,
    pub at: u64,
}

impl Last {
    pub const NONE: Last = Last {
        op: Op::None,
        at: 0,
    };

    /// Whether the op isn't in the file yet, with `synced` the doc's sync point (`None`: no
    /// sync point known, so nothing since the import is known to be written).
    pub fn unwritten(&self, synced: Option<u64>) -> bool {
        self.op != Op::None && synced.is_none_or(|s| self.at >= s)
    }
}

/// A sheet's structure facet (`struct`): a counter every row and column
/// insert and delete on the sheet bumps in its own change, and the last op on each axis, for
/// the mix rule ([`super::verbs`]). Stored as `<n>;r=<op>@<at>;c=<op>@<at>` (`op`: `-`, `ins`, `del`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Struct {
    pub n: u64,
    pub rows: Last,
    pub cols: Last,
}

impl Struct {
    pub const NEW: Struct = Struct {
        n: 0,
        rows: Last::NONE,
        cols: Last::NONE,
    };

    pub fn encode(&self) -> String {
        format!(
            "{};r={}@{};c={}@{}",
            self.n,
            self.rows.op.word(),
            self.rows.at,
            self.cols.op.word(),
            self.cols.at
        )
    }

    pub fn parse(s: &str) -> Option<Struct> {
        let mut it = s.split(';');
        let n = it.next()?.parse().ok()?;
        let last = |p: &str, tag: &str| -> Option<Last> {
            let (op, at) = p.strip_prefix(tag)?.split_once('@')?;
            Some(Last {
                op: Op::parse(op)?,
                at: at.parse().ok()?,
            })
        };
        let rows = last(it.next()?, "r=")?;
        let cols = last(it.next()?, "c=")?;
        it.next().is_none().then_some(Struct { n, rows, cols })
    }

    /// The last op on an axis.
    pub fn last(&self, ax: Ax) -> Last {
        match ax {
            Ax::Row => self.rows,
            Ax::Col => self.cols,
        }
    }

    /// After one more op on `ax`, made on version `at`.
    pub fn bumped(&self, ax: Ax, op: Op, at: u64) -> Struct {
        let mut s = *self;
        s.n += 1;
        let l = Last { op, at };
        match ax {
            Ax::Row => s.rows = l,
            Ax::Col => s.cols = l,
        }
        s
    }
}

// ---------- the structural journal ----------

/// One structural op as the journal keeps it (`j/<n>`): its axis, kind, place (from 1, in the
/// coordinates the ops before it left) and count, written `r+12x2@57` (`@` the doc version the
/// op was made on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub ax: Ax,
    pub op: Op,
    pub at: u32,
    pub n: u32,
}

impl Entry {
    pub fn new(ax: Ax, op: Op, at: u32, n: u32) -> Entry {
        Entry { ax, op, at, n }
    }

    /// The stored form, made on version `v`.
    pub fn encode(&self, v: u64) -> String {
        format!(
            "{}{}{}x{}@{v}",
            self.ax.tag(),
            if self.op == Op::Insert { '+' } else { '-' },
            self.at,
            self.n
        )
    }

    /// An entry and the version it was made on.
    pub fn parse(s: &str) -> Option<(Entry, u64)> {
        let (body, v) = s.split_once('@')?;
        let mut c = body.chars();
        let ax = match c.next()? {
            'r' => Ax::Row,
            'c' => Ax::Col,
            _ => return None,
        };
        let op = match c.next()? {
            '+' => Op::Insert,
            '-' => Op::Delete,
            _ => return None,
        };
        let (at, n) = c.as_str().split_once('x')?;
        Some((
            Entry {
                ax,
                op,
                at: at.parse().ok()?,
                n: n.parse().ok()?,
            },
            v.parse().ok()?,
        ))
    }

    /// As the emitter's op.
    pub fn op(&self) -> crate::shift::AxisOp {
        match self.op {
            Op::Insert => crate::shift::AxisOp::Insert {
                at: self.at,
                n: self.n,
            },
            _ => crate::shift::AxisOp::Delete {
                at: self.at,
                n: self.n,
            },
        }
    }
}

// ---------- the import ----------

/// How the import keyed the workbook's formulas (the formula identity measurement's counts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyStats {
    /// Cell formulas with text (shared members expanded; data tables left out).
    pub formulas: u64,
    /// With every reference keyed, and the keyed form rendering back to the same bytes.
    pub keyed: u64,
    /// With no reference: text as it is.
    pub no_refs: u64,
    /// Kept as text: a three-dimensional or external reference.
    pub kept_3d: u64,
    /// Kept as text: the keyed form doesn't render back to the same bytes (lower-case
    /// letters, for one).
    pub not_identical: u64,
    /// Array formulas whose range couldn't be keyed (kept as A1 text).
    pub array_unkeyed: u64,
    /// Worksheets, and those whose row and column verbs refuse (`shift = 0`).
    pub worksheets: u64,
    pub shift_blocked: u64,
}

/// A workbook read into the live roots.
#[derive(Debug, Clone)]
pub struct Import {
    /// In schema order.
    pub content: Vec<(String, Neutral)>,
    pub stats: KeyStats,
}

impl Import {
    /// Elements and map entries: the kit's keyed count, before any deletes.
    pub fn entries(&self) -> usize {
        self.content
            .iter()
            .map(|(_, n)| match n {
                Neutral::List(l) => l.len(),
                Neutral::Map(m) => m.len(),
                _ => 0,
            })
            .sum()
    }
}

fn declined(code: &'static str, message: impl Into<String>) -> Declined {
    Declined {
        code,
        message: message.into(),
    }
}

/// The read model's error as a decline (its own stable code).
pub fn declined_read(e: crate::XlsxError) -> Declined {
    Declined {
        code: e.code(),
        message: e.to_string(),
    }
}

thread_local! {
    /// The number added to every row and column key number this thread's import mints
    /// ([`import_offset`]): 0 for an ordinary import.
    static OFFSET: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A model key's number as the live key takes it (the import's offset added).
fn axis_n(k: &crate::keys::AxisKey) -> u64 {
    let n: u64 = k.as_str()[1..].parse().unwrap_or(0);
    n + OFFSET.with(std::cell::Cell::get)
}

/// [`import`] with every row and column key number moved past `offset`: an outside save's keys,
/// in a block no live insert and no earlier save's keys use ([`super::splice`]).
pub fn import_offset(bytes: &[u8], limits: &XlsxLimits, offset: u64) -> Result<Import, Declined> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OFFSET.with(|o| o.set(0));
        }
    }
    let _reset = Reset;
    OFFSET.with(|o| o.set(offset));
    import(bytes, limits)
}

/// The read model's positions, as keyed formulas read them.
struct ModelPlaces<'w> {
    wb: &'w Workbook,
    by_sid: HashMap<u32, usize>,
    rows: Vec<HashMap<u64, u32>>,
    cols: Vec<HashMap<u64, u32>>,
}

impl<'w> ModelPlaces<'w> {
    fn new(wb: &'w Workbook) -> Self {
        let mut rows = Vec::new();
        let mut cols = Vec::new();
        for s in &wb.sheets {
            rows.push(
                s.row_axis
                    .entries()
                    .iter()
                    .map(|(p, k)| (axis_n(k), *p))
                    .collect(),
            );
            cols.push(
                s.col_axis
                    .entries()
                    .iter()
                    .map(|(p, k)| (axis_n(k), *p))
                    .collect(),
            );
        }
        ModelPlaces {
            wb,
            by_sid: wb
                .sheets
                .iter()
                .enumerate()
                .map(|(i, s)| (s.sheet_id, i))
                .collect(),
            rows,
            cols,
        }
    }
}

impl Places for ModelPlaces<'_> {
    fn name_of(&self, sheet: u32) -> Option<String> {
        Some(self.wb.sheets[*self.by_sid.get(&sheet)?].name.clone())
    }
    fn sheet_named(&self, name: &str) -> Option<u32> {
        self.wb
            .sheet_by_name(name)
            .map(|i| self.wb.sheets[i].sheet_id)
    }
    fn row_at(&self, sheet: u32, n: u64) -> Option<u32> {
        self.rows[*self.by_sid.get(&sheet)?].get(&n).copied()
    }
    fn col_at(&self, sheet: u32, n: u64) -> Option<u32> {
        self.cols[*self.by_sid.get(&sheet)?].get(&n).copied()
    }
}

/// One reference as a token, from the read model's keys.
enum Keyed {
    Token(Token),
    /// A three-dimensional or external reference: its text stays.
    Kept,
    /// A sheet that isn't there.
    NoSheet,
}

fn key_ref(wb: &Workbook, text: &str, r: &Reference, host: usize) -> Keyed {
    if matches!(r.sheet, SheetRef::Sheets(..) | SheetRef::External { .. }) {
        return Keyed::Kept;
    }
    let Some(k) = wb.keyed(r, Some(host)) else {
        return Keyed::NoSheet;
    };
    let sid: u32 = k.sheet.as_str()[1..].parse().unwrap_or(0);
    let corner = |e: &crate::model::KeyedEndpoint| Corner {
        row: e.row.as_ref().map(|(k, a)| (axis_n(k), *a)),
        col: e.col.as_ref().map(|(k, a)| (axis_n(k), *a)),
    };
    Keyed::Token(Token {
        prefix: text[r.prefix.clone()].to_owned(),
        sheet: sid,
        first: corner(&k.first),
        last: (r.shape != crate::formula::Shape::Cell).then(|| corner(&k.last)),
    })
}

/// The sheets a three-dimensional reference spans (by index), or every sheet when its ends
/// aren't both there.
fn spanned(wb: &Workbook, r: &Reference) -> Vec<usize> {
    if let SheetRef::Sheets(a, b) = &r.sheet {
        if let (Some(x), Some(y)) = (wb.sheet_by_name(a), wb.sheet_by_name(b)) {
            return (x.min(y)..=x.max(y)).collect();
        }
    }
    (0..wb.sheets.len()).collect()
}

/// The token body of a keyed area (a merge, a table, an array formula's range) on sheet `i`,
/// or `None` when a corner isn't keyed.
fn area_body(wb: &Workbook, i: usize, a: crate::addr::Area) -> Option<String> {
    let s = &wb.sheets[i];
    let c = |at: crate::addr::CellRef| -> Option<String> {
        Some(format!(
            "r{},c{}",
            axis_n(s.row_axis.key_at(at.row)?),
            axis_n(s.col_axis.key_at(at.col)?)
        ))
    };
    Some(format!("s{}|{}|{}", s.sheet_id, c(a.first)?, c(a.last)?))
}

/// The value as the register holds it: its type word and text.
fn value_of(v: &CellValue) -> (Option<String>, Option<String>) {
    let t = |w: &str, s: &str| (Some(w.to_owned()), Some(s.to_owned()));
    match v {
        CellValue::Empty => (None, None),
        CellValue::Number(s) => t("n", s),
        CellValue::Text { text, .. } => t("s", text),
        CellValue::Bool(b) => t("b", if *b { "1" } else { "0" }),
        CellValue::Error(s) => t("e", s),
        CellValue::Date(s) => t("d", s),
    }
}

fn s01(b: bool) -> Value {
    Value::str(if b { "1" } else { "0" })
}

/// A workbook's bytes into the live roots: the read model ([`mod@crate::read`]), its keys, and every
/// formula keyed ([`super::keyed`]). Declines with the read model's codes, and
/// [`code::TEXT_TOO_LARGE`] and [`code::UNKEYED`].
pub fn import(bytes: &[u8], limits: &XlsxLimits) -> Result<Import, Declined> {
    let pkg = open_package(bytes, limits).map_err(declined_read)?;
    let wb = read_package(&pkg, limits).map_err(declined_read)?;
    let places = ModelPlaces::new(&wb);
    let mut stats = KeyStats::default();
    let n = wb.sheets.len();
    let mut shift_ok = vec![true; n];
    let mut named = vec![false; n];
    for (ok, b) in shift_ok
        .iter_mut()
        .zip(crate::shiftable::blockers(&pkg, &wb))
    {
        if !b.is_empty() {
            *ok = false;
        }
    }
    for d in &wb.names {
        for r in &d.refs {
            match wb.target_sheet(r, d.scope) {
                Some(t) => named[t] = true,
                None => spanned(&wb, r).into_iter().for_each(|t| named[t] = true),
            }
        }
    }

    let mut sheets = Vec::with_capacity(n);
    let mut rows = Vec::new();
    let mut cols = Vec::new();
    let mut sp: BTreeMap<String, Value> = BTreeMap::new();
    let mut cells: BTreeMap<String, Value> = BTreeMap::new();
    let mut cp: BTreeMap<String, Value> = BTreeMap::new();
    let mut book: BTreeMap<String, Value> = BTreeMap::new();
    let mut sheet_rows: Vec<Vec<(Key, Option<usize>)>> = Vec::with_capacity(n);
    let mut sid_max = 0u32;

    // keys and positions first: every sheet's, so formulas can name any
    for (i, s) in wb.sheets.iter().enumerate() {
        sid_max = sid_max.max(s.sheet_id);
        let mut rs = Vec::with_capacity(s.row_axis.len());
        let mut prev = 0u32;
        for (pos, k) in s.row_axis.entries() {
            let key = row_key(s.sheet_id, axis_n(k)).ok_or_else(|| {
                declined(
                    code::UNKEYED,
                    format!("a row key of sheet {} is too long", i + 1),
                )
            })?;
            let elem = s.rows.binary_search_by_key(pos, |r| r.index).ok();
            cells.insert(
                prop(key.as_str(), f::R_SHEET),
                Value::str(s.sheet_id.to_string()),
            );
            let gap = pos - prev - 1;
            if gap > 0 {
                cells.insert(prop(key.as_str(), f::R_GAP), Value::str(gap.to_string()));
            }
            prev = *pos;
            if let Some(e) = elem.map(|e| &s.rows[e]) {
                if let Some(h) = &e.height {
                    cells.insert(prop(key.as_str(), f::R_HT), Value::str(h.clone()));
                }
                if e.hidden {
                    cells.insert(prop(key.as_str(), f::R_HIDDEN), Value::str("1"));
                }
                if let Some(st) = e.style {
                    cells.insert(prop(key.as_str(), f::R_STYLE), Value::str(st.to_string()));
                }
            }
            rows.push((key.clone(), Value::str("row")));
            rs.push((key, elem));
        }
        sheet_rows.push(rs);
        let mut prev = 0u32;
        for (pos, k) in s.col_axis.entries() {
            let key = col_key(s.sheet_id, axis_n(k)).ok_or_else(|| {
                declined(
                    code::UNKEYED,
                    format!("a column key of sheet {} is too long", i + 1),
                )
            })?;
            let gap = pos - prev - 1;
            if gap > 0 {
                cp.insert(prop(key.as_str(), f::C_GAP), Value::str(gap.to_string()));
            }
            prev = *pos;
            if let Some(spec) = s.cols.iter().find(|c| c.min <= *pos && *pos <= c.max) {
                if let Some(w) = &spec.width {
                    cp.insert(prop(key.as_str(), f::C_WIDTH), Value::str(w.clone()));
                }
                if spec.hidden {
                    cp.insert(prop(key.as_str(), f::C_HIDDEN), Value::str("1"));
                }
                if let Some(st) = spec.style {
                    cp.insert(prop(key.as_str(), f::C_STYLE), Value::str(st.to_string()));
                }
            }
            cols.push((key, Value::str("col")));
        }
        book.insert(
            Ax::Row.mark(s.sheet_id),
            Value::str(
                (s.row_axis.next().saturating_sub(1) + OFFSET.with(std::cell::Cell::get))
                    .to_string(),
            ),
        );
        book.insert(
            Ax::Col.mark(s.sheet_id),
            Value::str(
                (s.col_axis.next().saturating_sub(1) + OFFSET.with(std::cell::Cell::get))
                    .to_string(),
            ),
        );
    }

    // cells
    let mut arrays = vec![false; n];
    for (i, s) in wb.sheets.iter().enumerate() {
        for (key, elem) in &sheet_rows[i] {
            let Some(e) = elem.map(|e| &s.rows[e]) else {
                continue;
            };
            for c in &e.cells {
                let cn = axis_n(s.col_axis.key_at(c.col).expect("a cell's column is keyed"));
                let (t, v) = value_of(&c.value);
                if v.as_ref().is_some_and(|v| v.len() > TEXT_MAX) {
                    return Err(declined(
                        code::TEXT_TOO_LARGE,
                        format!(
                            "a cell of sheet {} holds more than {TEXT_MAX} bytes of text",
                            i + 1
                        ),
                    ));
                }
                let mut reg = Reg {
                    t,
                    v,
                    s: c.style.map(|x| x.to_string()),
                    ..Reg::default()
                };
                if let Some(fm) = &c.formula {
                    match &fm.kind {
                        FormulaKind::Normal => {}
                        FormulaKind::Shared { .. } => reg.fk = Some("shared".into()),
                        FormulaKind::Array { range } => {
                            arrays[i] = true;
                            reg.fk = Some(match area_body(&wb, i, *range) {
                                Some(b) => format!("array:{b}"),
                                None => {
                                    stats.array_unkeyed += 1;
                                    shift_ok[i] = false;
                                    format!("array:{range}")
                                }
                            });
                        }
                        FormulaKind::DataTable => {
                            arrays[i] = true;
                            reg.fk = Some("dtable".into());
                        }
                    }
                    if !matches!(fm.kind, FormulaKind::DataTable) {
                        stats.formulas += 1;
                        reg.f = Some(key_formula(
                            &wb,
                            &places,
                            i,
                            &fm.text,
                            &fm.refs,
                            &mut stats,
                            &mut shift_ok,
                            &mut named,
                        )?);
                    }
                }
                cells.insert(cell_key(key.as_str(), cn), Value::str(reg.encode()));
            }
        }
    }

    for (i, s) in wb.sheets.iter().enumerate() {
        let k = sheet_key(s.sheet_id);
        let ks = k.as_str();
        let put = |m: &mut BTreeMap<String, Value>, fld: &str, v: Value| {
            m.insert(prop(ks, fld), v);
        };
        put(&mut sp, f::SID, Value::str(s.sheet_id.to_string()));
        put(&mut sp, f::NAME, Value::str(s.name.clone()));
        put(&mut sp, f::STATE, Value::str(s.state.as_str()));
        put(&mut sp, f::HIDDEN, s01(s.state != Visibility::Visible));
        let work = s.kind == SheetKind::Worksheet;
        put(&mut sp, f::EDIT, s01(work));
        if work {
            stats.worksheets += 1;
            if !shift_ok[i] {
                stats.shift_blocked += 1;
            }
            put(&mut sp, f::SHIFT, s01(shift_ok[i]));
            put(&mut sp, f::STRUCT, Value::str(Struct::NEW.encode()));
            if arrays[i] {
                put(&mut sp, f::ARRAYS, Value::str("1"));
            }
            for (j, m) in s.merges.iter().enumerate() {
                if let Some(b) = area_body(&wb, i, *m) {
                    put(&mut sp, &format!("{}{j}", f::MERGE), Value::str(b));
                }
            }
            // the drawing's objects, then the legacy drawing's form controls: boxes that move
            // by the same rules
            let controls = s
                .notes
                .iter()
                .flat_map(|n| &n.controls)
                .filter_map(|(_, a)| a.as_ref());
            for (j, a) in s
                .drawing
                .iter()
                .flat_map(|d| &d.anchors)
                .chain(controls)
                .enumerate()
            {
                let area = crate::addr::Area {
                    first: a.from,
                    last: a.to,
                };
                if let Some(b) = area_body(&wb, i, area) {
                    let v = format!("{}:{b}", a.mode.word());
                    put(&mut sp, &format!("{}{j}", f::ANCHOR), Value::str(v));
                }
            }
            for (j, n) in s.notes.iter().flat_map(|n| &n.notes).enumerate() {
                let cell = crate::addr::Area {
                    first: n.cell,
                    last: n.cell,
                };
                if let Some(b) = area_body(&wb, i, cell) {
                    put(&mut sp, &format!("{}{j}", f::NOTECELL), Value::str(b));
                }
                if let Some(a) = &n.shape {
                    let area = crate::addr::Area {
                        first: a.from,
                        last: a.to,
                    };
                    if let Some(b) = area_body(&wb, i, area) {
                        let v = format!("{}:{b}", a.mode.word());
                        put(&mut sp, &format!("{}{j}", f::NOTE), Value::str(v));
                    }
                }
            }
            for (head, list, axis) in [
                (f::BRK_ROW, &s.breaks.rows, &s.row_axis),
                (f::BRK_COL, &s.breaks.cols, &s.col_axis),
            ] {
                for (j, b) in list.iter().enumerate() {
                    let side = |x: u32| {
                        axis.key_at(x)
                            .map_or_else(|| "-".to_owned(), |k| axis_n(k).to_string())
                    };
                    let v = format!("{},{}", side(b.id), side(b.id.saturating_add(1)));
                    put(&mut sp, &format!("{head}{j}"), Value::str(v));
                }
            }
            for &t in &s.tables {
                let tb = &wb.tables[t];
                if let Some(b) = area_body(&wb, i, tb.area) {
                    put(&mut sp, &format!("{}{}", f::TABLE, tb.id), Value::str(b));
                }
            }
        }
        if named[i] {
            book.insert(format!("named/{}", s.sheet_id), Value::str("1"));
        }
        sheets.push((k, Value::str(s.kind.as_str())));
    }
    book.insert("mark/s".into(), Value::str(sid_max.to_string()));
    book.insert("date1904".into(), s01(wb.date1904));
    book.insert("fmt".into(), Value::str("1"));
    if wb.recalc_on_load {
        book.insert(format!("{}file", f::RECALC), Value::str("1"));
    }

    Ok(Import {
        content: vec![
            (SHEETS.to_owned(), Neutral::List(sheets)),
            (SHEET_PROPS.to_owned(), Neutral::Map(sp)),
            (ROWS.to_owned(), Neutral::List(rows)),
            (CELLS.to_owned(), Neutral::Map(cells)),
            (COLS.to_owned(), Neutral::List(cols)),
            (COL_PROPS.to_owned(), Neutral::Map(cp)),
            (BOOK.to_owned(), Neutral::Map(book)),
        ],
        stats,
    })
}

/// One formula's stored text: every reference as a token when all of them key and the keyed
/// form renders back to `text`'s bytes; else `text` itself, with the sheets it names marked
/// (no shift, no rename).
#[allow(clippy::too_many_arguments)]
fn key_formula(
    wb: &Workbook,
    places: &ModelPlaces<'_>,
    host: usize,
    text: &str,
    refs: &[Reference],
    stats: &mut KeyStats,
    shift_ok: &mut [bool],
    named: &mut [bool],
) -> Result<String, Declined> {
    if refs.is_empty() {
        stats.no_refs += 1;
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len() + 16 * refs.len());
    let mut at = 0;
    let mut kept = false;
    let mut targets: BTreeSet<usize> = BTreeSet::new();
    for r in refs {
        out.push_str(&text[at..r.span.start]);
        match key_ref(wb, text, r, host) {
            Keyed::Token(t) => {
                if let Some(x) = wb.target_sheet(r, Some(host)) {
                    targets.insert(x);
                }
                out.push_str(&t.encode());
            }
            Keyed::Kept => {
                kept = true;
                targets.extend(spanned(wb, r));
                out.push_str(&text[r.span.clone()]);
            }
            Keyed::NoSheet => {
                return Err(declined(
                    code::UNKEYED,
                    format!(
                        "a formula on sheet {} names a sheet the workbook doesn't have",
                        host + 1
                    ),
                ))
            }
        }
        at = r.span.end;
    }
    out.push_str(&text[at..]);
    let host_sid = wb.sheets[host].sheet_id;
    let back = keyed::render(&out, host_sid, places);
    let identical = back.as_deref() == Some(text);
    if kept || !identical {
        if kept {
            stats.kept_3d += 1;
        } else {
            stats.not_identical += 1;
        }
        for t in targets {
            shift_ok[t] = false;
            named[t] = true;
        }
        return Ok(text.to_owned());
    }
    stats.keyed += 1;
    Ok(out)
}
