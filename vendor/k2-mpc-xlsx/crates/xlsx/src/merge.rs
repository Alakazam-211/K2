//! The three-way merge of two saves of a workbook ([`merge3`]): `ours` is the doc's current
//! version (where agents' edits land), `theirs` what a person's app saved, `base` what both
//! started from.
//!
//! **Keys first.** Both saves' rows and columns take the base's keys ([`crate::carry()`]), so
//! a row is the same row in all three whatever the app did to positions.
//!
//! **The unit is the row; the grain follows how ours was written** ([`Origin`], the ruling
//! "whole-file writes merge whole units; finer merging only through targeted verbs"):
//! - **a whole-file write** ([`Origin::Whole`], the default: an agent's raw write, and what the
//!   pack merges, as it can't tell the two apart) merges **whole rows**: a row both saves
//!   changed, to different contents, is a whole-file conflict, even when the cells differ;
//! - **the pack's verbs** ([`Origin::Verbs`]: each names the cells it changes) merge **cell by
//!   cell**: the agent's cell lands in a row the person changed elsewhere.
//!
//! Per sheet (by key), per cell (row key, column key), each side's cell is compared with the
//! base's in a **keyed form**: its type, value, style, and its formula with every reference
//! written as keys (so a formula the app only renumbered, because it inserted rows above, is
//! unchanged). With [`Origin::Verbs`]:
//!
//! | Ours (the agent) | Theirs (the person) | Result |
//! |---|---|---|
//! | unchanged | anything | theirs |
//! | changed | unchanged | ours' cell is written into theirs' file, where the row and column are now |
//! | changed | changed the same way | theirs |
//! | changed | changed differently | **the person's stays in the file; the agent's is held** ([`CellConflict`], `BothChanged`) |
//! | changed | the row, column or sheet deleted | the deletion stands; the agent's is held (`PersonDeleted`) |
//! | changed, and can't be placed | — | held (`NoPlace`): a reference whose row the person deleted, or a three-dimensional or external reference into a sheet whose rows the person moved |
//!
//! With [`Origin::Whole`] the same, except that ours changing a cell in a row theirs changed
//! too (anywhere in it, to other contents than ours') is a whole-file conflict.
//!
//! **The agent's inserts and deletes** of rows and columns are found between the rows
//! (columns) both the base and ours keep: each stretch ours changed is a block, replayed in
//! theirs as a delete and an insert after the kept row it follows, and its cells written there
//! ([`crate::shift`] then moves every position and reference in theirs: a concurrent insert
//! never breaks a reference, and a range grows when rows go in inside it). A block replays
//! only where theirs holds that stretch as the base did, and where the person changed nothing
//! the agent removed; otherwise the whole save is a conflict. Moves and sorts by the agent are
//! a whole-file conflict too.
//!
//! **Equal rows and columns.** Rows carry no IDs; their keys come from aligning content
//! ([`mod@crate::carry`]), and when the same content is there more than once (two identical rows),
//! which is which is a choice. A merge that rests on one of those, on either side (a cell ours
//! changed in such a row or column, a stretch of ours' inserts or deletes beside one, a
//! formula of ours pointing into one), is a whole-file conflict: the kit keeps both, never a
//! guess.
//!
//! **Three-dimensional and external references** keep their A1 text and carry no keys. A
//! merge that moves rows or columns in a sheet such a reference may name is a conflict on the
//! cell holding it (held, `NoPlace`, when it is the agent's; a whole-file conflict when it is
//! in the person's file), never a silent rewrite.
//!
//! **Never last-writer-wins, never silent.** Held conflicts are returned with the merge
//! ([`Merged::conflicts`]), not kept in the pack. Anything this merge can't place for sure is a
//! whole-file conflict ([`Outcome::Conflict`]): the kit keeps both, as a version and a
//! conflict copy. That includes, for now: a sheet the agent removed, renamed or reordered;
//! defined names, merged ranges, tables or column formats it changed; styles both changed; any
//! other part it changed. A sheet the agent added goes in whole after the person's (unless its
//! name is taken there, or its formulas point at rows that moved); styles only the agent
//! changed (number formats it appended) are the agent's.
//!
//! **Theirs is the file.** The result is theirs' package with ours' cells spliced in
//! ([`crate::emit`]): every part and row ours didn't change keeps theirs' bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use k2_mpc_base::index::Digest;
use k2_mpc_opc::{name, OpcPackage};

use crate::addr::{col_letters, Area, CellRef, MAX_COL, MAX_ROW};
use crate::carry::{carry, Carried, PosMap};
use crate::emit::{emit, rewrite_refs, CellWrite, Content, Plan};
use crate::error::XlsxError;
use crate::formula::{skeleton, Parsed, Reference, SheetRef};
use crate::keys::{AxisKey, SheetKey};
use crate::limits::XlsxLimits;
use crate::model::{Cell, Formula, Sheet, Value, Workbook};
use crate::read::{open_package, read_package};
use crate::shift::{AxisOp, Moved, Shift};

/// Why an agent's cell is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictWhy {
    /// The person and the agent both changed it, differently.
    BothChanged,
    /// The person deleted its row, column or sheet; the agent changed it.
    PersonDeleted,
    /// The agent's cell can't be placed in the person's file.
    NoPlace,
}

/// One held conflict: a cell, as the base, the person (in the file) and the agent had it
/// (`None`: no cell). Values as written; formulas as `=` and their A1 text in that side's own
/// coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellConflict {
    /// Stable: the same clash has the same id.
    pub id: String,
    /// The cell by keys: `@sheet:<sheetId>/row:<row key>/col:<column key>`.
    pub address: String,
    /// Where it is (`Sheet!B5`): in the merged file, or in the agent's version when the person
    /// deleted it.
    pub cell: String,
    pub why: ConflictWhy,
    pub base: Option<String>,
    pub person: Option<String>,
    pub agent: Option<String>,
}

/// What a merge made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Merged {
    /// The merged file.
    pub bytes: Vec<u8>,
    /// The agent's cells held, the person's kept.
    pub conflicts: Vec<CellConflict>,
}

/// How ours was written: the grain its changes merge at ([`crate::merge`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Through the pack's verbs ([`crate::verbs`]), which name the cells they change: ours
    /// merges cell by cell.
    Verbs,
    /// A whole-file write (an agent's raw write): ours merges whole rows, and a row both saves
    /// changed is a conflict.
    Whole,
}

/// What [`merge3`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Merged(Merged),
    /// The changes can't be placed for sure; why. The kit keeps both.
    Conflict(String),
    /// One of the files is one this pack doesn't hold.
    Unsupported(XlsxError),
}

/// Merge two saves of a workbook, ours a whole-file write ([`Origin::Whole`]: whole rows);
/// [`merge3_with`] for ours made through the verbs. A pure function of its inputs.
pub fn merge3(base: &[u8], ours: &[u8], theirs: &[u8], limits: &XlsxLimits) -> Outcome {
    merge3_with(base, ours, theirs, Origin::Whole, limits)
}

/// Merge two saves of a workbook, ours written as `origin` says ([`crate::merge`]: the rules).
/// A pure function of its inputs.
pub fn merge3_with(
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    origin: Origin,
    limits: &XlsxLimits,
) -> Outcome {
    let plain = |b: &[u8]| {
        Outcome::Merged(Merged {
            bytes: b.to_vec(),
            conflicts: Vec::new(),
        })
    };
    if ours == theirs || base == theirs {
        return plain(ours);
    }
    if base == ours {
        return plain(theirs);
    }
    let opened = (|| -> Result<_, XlsxError> {
        let (bp, op, tp) = (
            open_package(base, limits)?,
            open_package(ours, limits)?,
            open_package(theirs, limits)?,
        );
        let (b, o, t) = (
            read_package(&bp, limits)?,
            read_package(&op, limits)?,
            read_package(&tp, limits)?,
        );
        Ok((bp, op, tp, b, o, t))
    })();
    let (bp, op, tp, b, mut o, mut t) = match opened {
        Ok(x) => x,
        Err(e) => return Outcome::Unsupported(e),
    };
    let oc = carry(&b, &mut o);
    let tc = carry(&b, &mut t);
    let mut sides = Sides {
        b: &b,
        o: &o,
        t: &t,
        tmaps: maps(&tc),
        st: BTreeMap::new(),
        op: Some(&op),
        origin,
        equal: equal_keys(&b, &[&oc, &tc]),
    };
    sides.st = match sides.structures(&oc) {
        Ok(st) => st,
        Err(why) => return Outcome::Conflict(why),
    };
    // the agent's number formats: its styles part whole, when the person's is the base's
    let styles = |p: &OpcPackage<'_>, wb: &Workbook| {
        wb.styles_part
            .as_ref()
            .and_then(|s| p.content(&name::key(s)).map(<[u8]>::to_vec))
    };
    let (sb, so, stt) = (styles(&bp, &b), styles(&op, &o), styles(&tp, &t));
    let ours_styles = if so == sb {
        None
    } else if stt == sb {
        so
    } else {
        return Outcome::Conflict("both saves changed the styles".into());
    };
    match sides
        .check_ours(&bp, &op)
        .and_then(|_| sides.plan())
        .map(|(mut plan, held)| {
            plan.styles = ours_styles;
            (plan, held)
        })
        .and_then(|(plan, conflicts)| emit(&tp, &t, &plan).map(|bytes| Merged { bytes, conflicts }))
    {
        Ok(m) => Outcome::Merged(m),
        Err(why) => Outcome::Conflict(why),
    }
}

/// The base's row and column keys whose pairing a carry made among equals, per sheet.
fn equal_keys(
    b: &Workbook,
    carried: &[&Carried],
) -> BTreeMap<SheetKey, (BTreeSet<AxisKey>, BTreeSet<AxisKey>)> {
    let mut out: BTreeMap<SheetKey, (BTreeSet<AxisKey>, BTreeSet<AxisKey>)> = BTreeMap::new();
    for c in carried {
        for s in &c.sheets {
            let Some((_, bs)) = sheet_of(b, &s.sheet) else {
                continue;
            };
            let e = out.entry(s.sheet.clone()).or_default();
            e.0.extend(
                s.rows
                    .ambiguous()
                    .iter()
                    .filter_map(|&p| bs.row_key(p).cloned()),
            );
            e.1.extend(
                s.cols
                    .ambiguous()
                    .iter()
                    .filter_map(|&p| bs.col_key(p).cloned()),
            );
        }
    }
    out
}

fn maps(c: &Carried) -> BTreeMap<SheetKey, (PosMap, PosMap)> {
    c.sheets
        .iter()
        .map(|s| (s.sheet.clone(), (s.rows.clone(), s.cols.clone())))
        .collect()
}

/// The parts the merge models; ours may change these (the calculation chain and the
/// metadata are derived or the app's).
fn modeled(key: &str, sheet_parts: &BTreeSet<String>, workbook: &str) -> bool {
    let wb_rels = name::key(&name::rels_part_for(workbook));
    key == workbook
        || key == wb_rels
        || key == name::CONTENT_TYPES
        || key.ends_with("calcchain.xml")
        || key.ends_with("sharedstrings.xml")
        || key.ends_with("/styles.xml")
        || key.starts_with("docprops/")
        || sheet_parts.contains(key)
}

struct Sides<'a> {
    b: &'a Workbook,
    o: &'a Workbook,
    t: &'a Workbook,
    /// Theirs' pairing to the base, per sheet: rows, columns.
    tmaps: BTreeMap<SheetKey, (PosMap, PosMap)>,
    /// How ours changed each sheet's rows and columns, and the replay in theirs.
    st: BTreeMap<SheetKey, Structure>,
    /// Ours' package, for parts carried whole.
    op: Option<&'a OpcPackage<'a>>,
    /// How ours was written: the grain.
    origin: Origin,
    /// Per sheet, the base's row and column keys whose identity in ours or theirs is a choice
    /// among equal rows (columns).
    equal: BTreeMap<SheetKey, (BTreeSet<AxisKey>, BTreeSet<AxisKey>)>,
}

fn sheet_of<'w>(wb: &'w Workbook, key: &SheetKey) -> Option<(usize, &'w Sheet)> {
    wb.sheets.iter().enumerate().find(|(_, s)| &s.key == key)
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

/// A sheet name as a formula prefix (without `!`): quoted when it isn't a plain name.
pub fn quote_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && !crate::formula::parse(name, 4).is_ok_and(|p| !p.refs.is_empty())
        && !name.eq_ignore_ascii_case("true")
        && !name.eq_ignore_ascii_case("false");
    if plain {
        name.to_owned()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// A cell as a person reads it: its value, or `=` and its formula.
fn display(c: Option<&Cell>) -> Option<String> {
    let c = c?;
    if let Some(f) = &c.formula {
        return Some(format!("={}", f.text));
    }
    Some(match &c.value {
        Value::Empty => String::new(),
        Value::Number(s) | Value::Error(s) | Value::Date(s) => s.clone(),
        Value::Text { text, .. } => text.clone(),
        Value::Bool(true) => "TRUE".into(),
        Value::Bool(false) => "FALSE".into(),
    })
}

/// A cell's keyed form: type, value, style, and its formula with references as keys.
fn keyed_form(wb: &Workbook, sheet: usize, c: Option<&Cell>) -> Option<String> {
    let c = c?;
    let mut s = String::new();
    let _ = write!(s, "{}|", c.value.type_word());
    match &c.value {
        Value::Empty => {}
        Value::Number(v) | Value::Error(v) | Value::Date(v) => s.push_str(v),
        Value::Text { text, .. } => s.push_str(text),
        Value::Bool(b) => s.push(if *b { '1' } else { '0' }),
    }
    let _ = write!(s, "|{:?}|", c.style);
    if let Some(f) = &c.formula {
        let p = Parsed {
            refs: f.refs.clone(),
        };
        let _ = write!(s, "{:?}|{}", f.kind_word(), skeleton(&f.text, &p));
        for r in &f.refs {
            match wb.keyed(r, Some(sheet)) {
                Some(k) => {
                    let _ = write!(s, "|{k:?}");
                }
                None => {
                    let _ = write!(s, "|text:{}", &f.text[r.span.clone()]);
                }
            }
        }
    }
    Some(s)
}

impl Formula {
    fn kind_word(&self) -> &'static str {
        match self.kind {
            crate::model::FormulaKind::Array { .. } => "array",
            crate::model::FormulaKind::DataTable => "table",
            _ => "normal",
        }
    }
}

/// A sheet's rows by key: each row's cells' keyed forms by column key.
type RowForms = BTreeMap<AxisKey, BTreeMap<AxisKey, String>>;

fn rows_by_key(wb: &Workbook, i: usize, s: &Sheet) -> RowForms {
    let mut out: RowForms = BTreeMap::new();
    for r in &s.rows {
        let row = out.entry(r.key.clone()).or_default();
        for c in &r.cells {
            if let (Some(ck), Some(f)) = (s.col_key(c.col), keyed_form(wb, i, Some(c))) {
                row.insert(ck.clone(), f);
            }
        }
    }
    out
}

/// Every content cell of a sheet by (row key, column key).
fn cells_by_key(s: &Sheet) -> BTreeMap<(AxisKey, AxisKey), &Cell> {
    let mut out = BTreeMap::new();
    for r in &s.rows {
        for c in &r.cells {
            if let Some(ck) = s.col_key(c.col) {
                out.insert((r.key.clone(), ck.clone()), c);
            }
        }
    }
    out
}

impl Sides<'_> {
    /// Whether the base key `k` (a row's, or a column's) of sheet `sheet` is one of equals.
    fn is_equal(&self, sheet: &SheetKey, row: bool, k: &AxisKey) -> bool {
        self.equal
            .get(sheet)
            .is_some_and(|(r, c)| if row { r.contains(k) } else { c.contains(k) })
    }

    /// What ours may have changed, as far as this merge handles it, or a whole-file conflict.
    fn check_ours(&self, bp: &OpcPackage<'_>, op: &OpcPackage<'_>) -> Result<(), String> {
        let (b, o) = (self.b, self.o);
        if b.date1904 != o.date1904 {
            return Err("the agent's save changed the date system".into());
        }
        for bs in &b.sheets {
            let Some((_, os)) = sheet_of(o, &bs.key) else {
                return Err(format!("the agent's save removed sheet {}", bs.name));
            };
            if os.name != bs.name || os.state != bs.state {
                return Err(format!("the agent's save renamed or hid sheet {}", bs.name));
            }
            let area = |s: &Sheet, a: &Area| {
                (
                    s.row_key(a.first.row).cloned(),
                    s.col_key(a.first.col).cloned(),
                    s.row_key(a.last.row).cloned(),
                    s.col_key(a.last.col).cloned(),
                )
            };
            let merges = |s: &Sheet| s.merges.iter().map(|a| area(s, a)).collect::<Vec<_>>();
            let cols = |s: &Sheet| {
                s.cols
                    .iter()
                    .map(|c| {
                        let k = (s.col_key(c.min).cloned(), s.col_key(c.max).cloned());
                        (k, c.style, c.width.clone(), c.hidden)
                    })
                    .collect::<Vec<_>>()
            };
            if merges(os) != merges(bs) || cols(os) != cols(bs) {
                return Err(format!(
                    "the agent's save changed merges or column formats on {}",
                    bs.name
                ));
            }
        }
        for s in o.sheets.iter().filter(|s| sheet_of(b, &s.key).is_none()) {
            // an added sheet goes in whole: it may hold no shared strings and no parts of its
            // own, and its name may not be taken in theirs
            let shared = s.rows.iter().flat_map(|r| &r.cells).any(|c| {
                matches!(
                    c.value,
                    Value::Text {
                        source: crate::model::TextSource::Shared(_),
                        ..
                    }
                )
            });
            let has_rels = op
                .content(&name::key(&name::rels_part_for(&s.part)))
                .is_some();
            if shared || has_rels || s.kind != crate::model::SheetKind::Worksheet {
                return Err(format!(
                    "the agent's save added sheet {}, which this merge can't carry",
                    s.name
                ));
            }
            if self.t.sheet_by_name(&s.name).is_some() {
                return Err(format!("both saves have a sheet named {}", s.name));
            }
        }
        if o.sheets.iter().zip(&b.sheets).any(|(x, y)| x.key != y.key) {
            return Err("the agent's save reordered sheets".into());
        }
        let names = |wb: &Workbook| -> Vec<(String, Option<SheetKey>, String)> {
            wb.names
                .iter()
                .map(|n| {
                    (
                        n.name.to_lowercase(),
                        n.scope.map(|i| wb.sheets[i].key.clone()),
                        n.text.clone(),
                    )
                })
                .collect()
        };
        if names(b) != names(o) {
            return Err("the agent's save changed defined names".into());
        }
        let tables = |wb: &Workbook| -> Vec<String> {
            wb.tables
                .iter()
                .map(|t| {
                    let s = &wb.sheets[t.sheet];
                    let corners = (
                        s.row_key(t.area.first.row),
                        s.col_key(t.area.first.col),
                        s.row_key(t.area.last.row),
                        s.col_key(t.area.last.col),
                    );
                    format!("{} {} {:?} {:?}", t.id, t.name, corners, t.columns)
                })
                .collect()
        };
        if tables(b) != tables(o) {
            return Err("the agent's save changed tables".into());
        }
        // every other part ours changed
        let sheet_parts: BTreeSet<String> = b
            .sheets
            .iter()
            .chain(&o.sheets)
            .map(|s| name::key(&s.part))
            .collect();
        let wkey = name::key(&b.part);
        let keys: BTreeSet<&String> = bp.parts.keys().chain(op.parts.keys()).collect();
        for k in keys {
            if bp.content(k) != op.content(k) && !modeled(k, &sheet_parts, &wkey) {
                return Err(format!(
                    "the agent's save changed {k}, which this merge doesn't model"
                ));
            }
        }
        Ok(())
    }

    /// Theirs' position for a key of sheet `key`, or for the base position `pos` when the key
    /// is ours' alone: by the key theirs carried, else by theirs' pairing.
    fn t_pos(&self, key: &SheetKey, row: bool, okey: Option<&AxisKey>, pos: u32) -> Option<u32> {
        let (_, ts) = sheet_of(self.t, key)?;
        let axis = if row { &ts.row_axis } else { &ts.col_axis };
        if let Some(k) = okey {
            if let Some(p) = axis.position_of(k) {
                return Some(p);
            }
            // a key the base had and theirs lost: deleted
            let (_, bs) = sheet_of(self.b, key)?;
            let baxis = if row { &bs.row_axis } else { &bs.col_axis };
            if baxis.position_of(k).is_some() {
                return None;
            }
        }
        let (rows, cols) = self.tmaps.get(key)?;
        let m = if row { rows } else { cols };
        m.map(pos, if row { MAX_ROW } else { MAX_COL })
    }

    /// Ours' formula in the merged file's coordinates, or `None` when a reference can't be
    /// placed.
    fn render_final(&self, oi: usize, f: &Formula) -> Option<String> {
        let o = self.o;
        let parsed = Parsed {
            refs: f.refs.clone(),
        };
        let all_still = self
            .tmaps
            .values()
            .all(|(r, c)| r.is_identity() && c.is_identity())
            && self.st.values().all(|s| s.shift.is_empty());
        let mut ok = true;
        let text = rewrite_refs(&f.text, &parsed, |r: &Reference| {
            let original = f.text[r.span.clone()].to_owned();
            let Some(ots) = o.target_sheet(r, Some(oi)) else {
                // three-dimensional, external or unknown: its A1 text, unless the person moved
                // rows in a sheet it may name
                if !matches!(r.sheet, SheetRef::External { .. }) && !all_still {
                    ok = false;
                }
                return original;
            };
            let os = &o.sheets[ots];
            let Some((_, ts)) = sheet_of(self.t, &os.key) else {
                ok = false;
                return original;
            };
            let equal = |e: &crate::formula::Endpoint| {
                e.row
                    .and_then(|rw| os.row_axis.key_at(rw.index))
                    .is_some_and(|k| self.is_equal(&os.key, true, k))
                    || e.col
                        .and_then(|c| os.col_axis.key_at(c.index))
                        .is_some_and(|k| self.is_equal(&os.key, false, k))
            };
            if equal(&r.first) || equal(&r.last) {
                ok = false;
                return original;
            }
            let mut out = String::new();
            if !r.prefix.is_empty() {
                if ts.name == os.name {
                    out.push_str(&f.text[r.prefix.clone()]);
                } else {
                    let _ = write!(out, "{}!", quote_sheet(&ts.name));
                }
            }
            let mut corner = |e: &crate::formula::Endpoint, out: &mut String| {
                if let Some(c) = e.col {
                    match self.final_pos(&os.key, false, os.col_axis.key_at(c.index), c.index) {
                        Some(p) => {
                            if c.abs {
                                out.push('$');
                            }
                            out.push_str(&col_letters(p));
                        }
                        None => ok = false,
                    }
                }
                if let Some(rw) = e.row {
                    match self.final_pos(&os.key, true, os.row_axis.key_at(rw.index), rw.index) {
                        Some(p) => {
                            if rw.abs {
                                out.push('$');
                            }
                            let _ = write!(out, "{p}");
                        }
                        None => ok = false,
                    }
                }
            };
            corner(&r.first, &mut out);
            if r.shape != crate::formula::Shape::Cell {
                out.push(':');
                corner(&r.last, &mut out);
            }
            out
        });
        ok.then_some(text)
    }

    /// A cell of ours as a write: its content (formulas rendered in the merged file's
    /// coordinates) and its style, or `None` when its formula can't be placed.
    fn write_of(&self, oi: usize, bcell: Option<&Cell>, ocell: Option<&Cell>) -> Option<CellWrite> {
        let style_same = bcell.map(|c| c.style) == ocell.map(|c| c.style);
        let style = match ocell {
            None => Some(None),
            Some(c) if !style_same => Some(c.style),
            Some(_) => None,
        };
        let content = match ocell {
            None => Content::Clear,
            Some(c) => match &c.formula {
                Some(f) => Content::Formula(self.render_final(oi, f)?),
                None => match &c.value {
                    Value::Empty => Content::Clear,
                    Value::Number(n) => Content::Number(n.clone()),
                    Value::Text { text, .. } => Content::Text(text.clone()),
                    Value::Bool(v) => Content::Bool(*v),
                    Value::Error(e) => Content::Error(e.clone()),
                    Value::Date(d) => Content::Date(d.clone()),
                },
            },
        };
        Some(CellWrite { content, style })
    }

    /// The writes to theirs and the held conflicts.
    fn plan(&self) -> Result<(Plan, Vec<CellConflict>), String> {
        let (b, o, t) = (self.b, self.o, self.t);
        let mut plan = Plan::default();
        let mut held = Vec::new();
        for (bi, bs) in b.sheets.iter().enumerate() {
            let Some((oi, os)) = sheet_of(o, &bs.key) else {
                continue;
            };
            let tside = sheet_of(t, &bs.key);
            let st = self.st.get(&bs.key);
            if let (Some(st), Some((ti, _))) = (st, tside) {
                if !st.shift.is_empty() {
                    plan.sheets.entry(ti).or_default().shift = st.shift.clone();
                }
            }
            let in_block =
                |row: bool, opos: u32| st.is_some_and(|st| st.axis(row).block_of(opos).is_some());
            let gone = |row: bool, k: &AxisKey| st.is_some_and(|st| st.axis(row).gone.contains(k));
            let bc = cells_by_key(bs);
            let oc = cells_by_key(os);
            // a whole-file write: each side's rows by key, to compare a row both changed
            let whole = self.origin == Origin::Whole
                && !crate::mutant::active("xlsx_cells_for_whole_writes");
            let rows = whole.then(|| {
                let trows = tside.map_or_else(BTreeMap::new, |(ti, ts)| rows_by_key(t, ti, ts));
                (rows_by_key(b, bi, bs), rows_by_key(o, oi, os), trows)
            });
            let keys: BTreeSet<&(AxisKey, AxisKey)> = bc.keys().chain(oc.keys()).collect();
            for k in keys {
                let (bcell, ocell) = (bc.get(k).copied(), oc.get(k).copied());
                let address = format!("@sheet:{}/row:{}/col:{}", bs.sheet_id, k.0, k.1);
                // cells the agent's inserts and deletes replace are its blocks' (below); the
                // person may not have changed what the agent removed
                if gone(true, &k.0) || gone(false, &k.1) {
                    if let Some((ti, ts)) = tside {
                        let tp = (ts.row_axis.position_of(&k.0), ts.col_axis.position_of(&k.1));
                        let tcell = match tp {
                            (Some(r), Some(c)) => ts.cell(CellRef { row: r, col: c }),
                            _ => None,
                        };
                        if keyed_form(t, ti, tcell) != keyed_form(b, bi, bcell) {
                            return Err(format!(
                                "the person changed {address}, in rows or columns the agent removed"
                            ));
                        }
                    }
                    continue;
                }
                let opos = (os.row_axis.position_of(&k.0), os.col_axis.position_of(&k.1));
                if let (Some(r), Some(c)) = opos {
                    if in_block(true, r) || in_block(false, c) {
                        continue;
                    }
                }
                let kb = keyed_form(b, bi, bcell);
                let ko = keyed_form(o, oi, ocell);
                if ko == kb {
                    continue;
                }
                if self.is_equal(&bs.key, true, &k.0) || self.is_equal(&bs.key, false, &k.1) {
                    return Err(format!(
                        "{address}: the agent changed a cell in one of several equal rows or columns of {}",
                        bs.name
                    ));
                }
                // a whole-file write: a row theirs changed too, to other contents, is a conflict
                if let (Some((brows, orows, trows)), Some((_, ts))) = (&rows, tside) {
                    let empty = BTreeMap::new();
                    let row = |m: &RowForms| m.get(&k.0).unwrap_or(&empty).clone();
                    let (rb, ro, rt) = (row(brows), row(orows), row(trows));
                    if ts.row_axis.position_of(&k.0).is_some() && rt != rb && rt != ro {
                        return Err(format!(
                            "both saves changed row {} of {}, and ours is a whole-file write",
                            k.0, bs.name
                        ));
                    }
                }
                let (Some(orow), Some(ocol)) = opos else {
                    return Err(format!("{address}: a cell without its position"));
                };
                let mut hold = |why: ConflictWhy, cell: String, person: Option<String>| {
                    held.push(conflict(
                        address.clone(),
                        cell,
                        why,
                        display(bcell),
                        person,
                        display(ocell),
                    ));
                };
                let ocell_name = format!("{}!{}{}", os.name, col_letters(ocol), orow);
                let (Some((ti, ts)), Some(st)) = (tside, st) else {
                    hold(ConflictWhy::PersonDeleted, ocell_name, None);
                    continue;
                };
                let trow = self.t_pos(&bs.key, true, Some(&k.0), st.rows.o_to_b(orow));
                let tcol = self.t_pos(&bs.key, false, Some(&k.1), st.cols.o_to_b(ocol));
                let (Some(trow), Some(tcol)) = (trow, tcol) else {
                    hold(ConflictWhy::PersonDeleted, ocell_name, None);
                    continue;
                };
                let tat = CellRef {
                    row: trow,
                    col: tcol,
                };
                let tcell = ts.cell(tat);
                let kt = keyed_form(t, ti, tcell);
                let tcell_name = format!("{}!{tat}", ts.name);
                if kt == ko {
                    continue;
                }
                if kt != kb && !crate::mutant::active("xlsx_last_writer_wins") {
                    hold(ConflictWhy::BothChanged, tcell_name, display(tcell));
                    continue;
                }
                let (Moved::At(frow), Moved::At(fcol)) = (st.shift.row(trow), st.shift.col(tcol))
                else {
                    return Err(format!("{address}: the agent's own deletes remove it"));
                };
                let Some(w) = self.write_of(oi, bcell, ocell) else {
                    hold(ConflictWhy::NoPlace, tcell_name, display(tcell));
                    continue;
                };
                plan.sheets.entry(ti).or_default().writes.insert(
                    CellRef {
                        row: frow,
                        col: fcol,
                    },
                    w,
                );
            }
            // the cells of the agent's inserted rows and columns
            let (Some((ti, _)), Some(_)) = (tside, st) else {
                continue;
            };
            for r in &os.rows {
                for c in &r.cells {
                    if !(in_block(true, r.index) || in_block(false, c.col)) {
                        continue;
                    }
                    let address = format!(
                        "@sheet:{}/row:{}/col:{}",
                        bs.sheet_id,
                        r.key,
                        os.col_key(c.col).map_or("?", |k| k.as_str())
                    );
                    let frow = self.final_pos(&bs.key, true, Some(&r.key), r.index);
                    let fcol = self.final_pos(&bs.key, false, os.col_key(c.col), c.col);
                    let place = match (frow, fcol) {
                        (Some(row), Some(col)) if row > 0 && col > 0 => Some(CellRef { row, col }),
                        _ => None,
                    };
                    let w = place.and_then(|_| self.write_of(oi, None, Some(c)));
                    match (place, w) {
                        (Some(at), Some(w)) => {
                            plan.sheets.entry(ti).or_default().writes.insert(at, w);
                        }
                        _ => held.push(conflict(
                            address,
                            format!("{}!{}{}", os.name, col_letters(c.col), r.index),
                            ConflictWhy::NoPlace,
                            None,
                            None,
                            display(Some(c)),
                        )),
                    }
                }
            }
        }
        // sheets the agent added, whole, after the person's
        let still = self.st.values().all(|s| s.shift.is_empty())
            && self
                .tmaps
                .values()
                .all(|(r, c)| r.is_identity() && c.is_identity());
        for (oi, s) in o.sheets.iter().enumerate() {
            if sheet_of(b, &s.key).is_some() {
                continue;
            }
            let points_out = s.rows.iter().flat_map(|r| &r.cells).any(|c| {
                c.formula.as_ref().is_some_and(|f| {
                    f.refs
                        .iter()
                        .any(|r| o.target_sheet(r, Some(oi)) != Some(oi))
                })
            });
            if points_out && !still {
                return Err(format!(
                    "the agent's new sheet {} points at rows that moved",
                    s.name
                ));
            }
            plan.new_sheets.push(crate::emit::NewSheet {
                name: s.name.clone(),
                xml: self.op_part(&s.part)?,
            });
        }
        Ok((plan, held))
    }

    fn op_part(&self, part: &str) -> Result<Vec<u8>, String> {
        self.op
            .and_then(|p| p.content(&name::key(part)).map(<[u8]>::to_vec))
            .ok_or_else(|| format!("{part} is missing"))
    }
}

/// A stretch of one axis the agent replaced: the positions strictly between two kept rows
/// (columns), at `o1` and `o2` in ours and after `t1` in theirs; `nb` of the base's positions
/// go and `no` of ours' come in their place.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    o1: u32,
    o2: u32,
    t1: u32,
    nb: u32,
    no: u32,
}

/// How ours changed one axis of a sheet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AxisPlan {
    /// (base, ours) positions of the keys both have, from (0, 0); increasing.
    survivors: Vec<(u32, u32)>,
    blocks: Vec<Block>,
    /// Base keys ours removed.
    gone: BTreeSet<AxisKey>,
}

impl AxisPlan {
    fn block_of(&self, o: u32) -> Option<&Block> {
        self.blocks.iter().find(|b| o > b.o1 && o < b.o2)
    }

    /// The base position of an ours position outside every block.
    fn o_to_b(&self, o: u32) -> u32 {
        let i = self.survivors.partition_point(|s| s.1 <= o).max(1);
        let (b, so) = self.survivors[i - 1];
        b + (o - so)
    }
}

/// How ours changed one sheet's structure, and the inserts and deletes that replay it in
/// theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Structure {
    rows: AxisPlan,
    cols: AxisPlan,
    shift: Shift,
}

impl Structure {
    fn axis(&self, row: bool) -> &AxisPlan {
        if row {
            &self.rows
        } else {
            &self.cols
        }
    }
}

fn content_positions(s: &Sheet, row: bool) -> BTreeSet<u32> {
    if row {
        s.rows.iter().map(|r| r.index).collect()
    } else {
        s.rows
            .iter()
            .flat_map(|r| r.cells.iter().map(|c| c.col))
            .collect()
    }
}

/// The inserts and deletes that replay `ap`'s blocks in theirs, bottom to top so each is in
/// the coordinates the ones before it left.
fn replay(ap: &AxisPlan) -> Vec<AxisOp> {
    let mut blocks: Vec<&Block> = ap.blocks.iter().collect();
    blocks.sort_by_key(|b| std::cmp::Reverse(b.t1));
    let mut ops = Vec::new();
    for b in blocks {
        if b.nb > 0 {
            ops.push(AxisOp::Delete {
                at: b.t1 + 1,
                n: b.nb,
            });
        }
        if b.no > 0 {
            ops.push(AxisOp::Insert {
                at: b.t1 + 1,
                n: b.no,
            });
        }
    }
    ops
}

impl Sides<'_> {
    /// How ours changed one axis of the sheet `key` against the base, replayable in theirs
    /// only where theirs holds that stretch as the base did ([`crate::merge`]).
    fn axis_plan(&self, key: &SheetKey, row: bool, moved: usize) -> Result<AxisPlan, String> {
        let what = if row { "rows" } else { "columns" };
        let (Some((_, bs)), Some((_, os)), Some((_, ts))) = (
            sheet_of(self.b, key),
            sheet_of(self.o, key),
            sheet_of(self.t, key),
        ) else {
            return Ok(AxisPlan::default());
        };
        let pick = |s: &'_ Sheet| {
            if row {
                s.row_axis.clone()
            } else {
                s.col_axis.clone()
            }
        };
        let (ba, oa, ta) = (pick(bs), pick(os), pick(ts));
        if moved > 0 {
            return Err(format!("the agent's save moved {what} on {}", bs.name));
        }
        let mut survivors = vec![(0u32, 0u32)];
        let mut keys: Vec<Option<&AxisKey>> = vec![None];
        for (bp, k) in ba.entries() {
            if let Some(op) = oa.position_of(k) {
                survivors.push((*bp, op));
                keys.push(Some(k));
            }
        }
        if survivors.windows(2).any(|w| w[1].1 <= w[0].1) {
            return Err(format!("the agent's save moved {what} on {}", bs.name));
        }
        let bc = content_positions(bs, row);
        let oc = content_positions(os, row);
        let tc = content_positions(ts, row);
        let mut plan = AxisPlan {
            survivors: survivors.clone(),
            ..AxisPlan::default()
        };
        for i in 0..survivors.len() - 1 {
            let ((b1, o1), (b2, o2)) = (survivors[i], survivors[i + 1]);
            let (nb, no) = (b2 - b1 - 1, o2 - o1 - 1);
            let gone: Vec<(u32, AxisKey)> = ba
                .entries()
                .iter()
                .filter(|(p, _)| *p > b1 && *p < b2)
                .cloned()
                .collect();
            let base_content = bc.range(b1 + 1..b2).next().is_some();
            if nb == no && !base_content && gone.is_empty() {
                continue;
            }
            let both = || {
                format!(
                    "both saves changed {what} between {b1} and {b2} on {}",
                    bs.name
                )
            };
            let beside_equal = [keys[i], keys[i + 1]]
                .into_iter()
                .flatten()
                .chain(gone.iter().map(|g| &g.1))
                .any(|k| self.is_equal(key, row, k));
            if beside_equal {
                return Err(format!(
                    "the agent's save inserted or deleted {what} beside one of several equal {what} on {}",
                    bs.name
                ));
            }
            let t1 = match keys[i] {
                None => 0,
                Some(k) => ta.position_of(k).ok_or_else(both)?,
            };
            let t2 = keys[i + 1]
                .and_then(|k| ta.position_of(k))
                .ok_or_else(both)?;
            if t2 - t1 != b2 - b1 && !crate::mutant::active("xlsx_no_layout_check") {
                return Err(both());
            }
            for (bp, k) in &gone {
                if ta.position_of(k) != Some(t1 + (bp - b1)) {
                    return Err(both());
                }
            }
            for &tp in tc.range(t1 + 1..t2) {
                let tk = ta.key_at(tp);
                if tk.is_none() || tk != ba.key_at(b1 + (tp - t1)) {
                    return Err(both());
                }
            }
            plan.gone.extend(gone.into_iter().map(|g| g.1));
            plan.blocks.push(Block { o1, o2, t1, nb, no });
        }
        // the end: base content ours deleted after its last kept position
        let (bl, ol) = *survivors.last().unwrap_or(&(0, 0));
        let tail: Vec<(u32, AxisKey)> = ba
            .entries()
            .iter()
            .filter(|(p, k)| *p > bl && bc.contains(p) && oa.position_of(k).is_none())
            .cloned()
            .collect();
        if !tail.is_empty() {
            if tail.iter().any(|(_, k)| self.is_equal(key, row, k)) {
                return Err(format!(
                    "the agent's save deleted one of several equal {what} on {}",
                    bs.name
                ));
            }
            if oc.range(ol + 1..).next().is_some() {
                return Err(format!(
                    "the agent's save deleted and added {what} at the end of {}",
                    bs.name
                ));
            }
            for (_, k) in tail {
                if let Some(tp) = ta.position_of(&k) {
                    plan.blocks.push(Block {
                        o1: u32::MAX,
                        o2: u32::MAX,
                        t1: tp - 1,
                        nb: 1,
                        no: 0,
                    });
                }
                plan.gone.insert(k);
            }
        }
        Ok(plan)
    }

    /// Every sheet's structure plan.
    fn structures(&self, oc: &Carried) -> Result<BTreeMap<SheetKey, Structure>, String> {
        let mut out = BTreeMap::new();
        for s in &oc.sheets {
            if sheet_of(self.t, &s.sheet).is_none() {
                continue;
            }
            let rows = self.axis_plan(&s.sheet, true, s.rows.moved())?;
            let cols = self.axis_plan(&s.sheet, false, s.cols.moved())?;
            let shift = Shift {
                rows: replay(&rows),
                cols: replay(&cols),
            };
            out.insert(s.sheet.clone(), Structure { rows, cols, shift });
        }
        Ok(out)
    }

    /// Where an axis position of ours ends up in the merged file (`None`: nowhere).
    fn final_pos(
        &self,
        key: &SheetKey,
        row: bool,
        okey: Option<&AxisKey>,
        opos: u32,
    ) -> Option<u32> {
        let st = self.st.get(key)?;
        let ap = if row { &st.rows } else { &st.cols };
        let fin = |t: u32| -> Option<u32> {
            if t == 0 {
                return Some(0);
            }
            match if row {
                st.shift.row(t)
            } else {
                st.shift.col(t)
            } {
                Moved::At(y) => Some(y),
                _ => None,
            }
        };
        if let Some(bk) = ap.block_of(opos) {
            return Some(fin(bk.t1)? + (opos - bk.o1));
        }
        if okey.is_some_and(|k| ap.gone.contains(k)) {
            return None;
        }
        let t = self.t_pos(key, row, okey, ap.o_to_b(opos))?;
        fin(t)
    }
}

fn conflict(
    address: String,
    cell: String,
    why: ConflictWhy,
    base: Option<String>,
    person: Option<String>,
    agent: Option<String>,
) -> CellConflict {
    let mut d = Vec::new();
    for part in [
        Some(address.as_str()),
        Some(match why {
            ConflictWhy::BothChanged => "both",
            ConflictWhy::PersonDeleted => "person-deleted",
            ConflictWhy::NoPlace => "no-place",
        }),
        base.as_deref(),
        person.as_deref(),
        agent.as_deref(),
    ] {
        match part {
            Some(p) => {
                d.extend_from_slice(&(p.len() as u64).to_le_bytes());
                d.extend_from_slice(p.as_bytes());
            }
            None => d.extend_from_slice(&u64::MAX.to_le_bytes()),
        }
    }
    CellConflict {
        id: hex(&Digest::of(&d).as_bytes()[..12]),
        address,
        cell,
        why,
        base,
        person,
        agent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_are_quoted_when_they_must_be() {
        assert_eq!(quote_sheet("Data"), "Data");
        assert_eq!(quote_sheet("My data"), "'My data'");
        assert_eq!(quote_sheet("A1"), "'A1'");
        assert_eq!(quote_sheet("2024"), "'2024'");
        assert_eq!(quote_sheet("it's"), "'it''s'");
        assert_eq!(quote_sheet("TRUE"), "'TRUE'");
    }
}
