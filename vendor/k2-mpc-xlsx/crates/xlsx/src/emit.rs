//! Writing a changed workbook back by splicing ([`emit`]): a [`Plan`] of cell writes, applied
//! to one file's bytes. Only what the plan touches is rewritten:
//!
//! - **a row** with a write gets its cells spliced: a written cell's element is replaced (its
//!   other attributes kept, `t` and the value element set anew); an untouched cell keeps its
//!   bytes; a new cell goes in its column's place; a new row goes in its row's place. Every
//!   other row keeps its bytes.
//! - **text** is written as an inline string (`t="inlineStr"`), so the shared string table is
//!   never re-indexed; characters XML can't hold, and text that looks like an escape, are
//!   written with the format's `_xHHHH_` escapes.
//! - **a formula** is written without a cached value. A shared formula group a write touches is
//!   **unshared** first: each other member gets its own text (the format allows any member to
//!   be a normal formula), so no member loses the text it took from the group's first cell.
//! - **recalculation:** after any write, the workbook's `calcPr` gets `fullCalcOnLoad="1"` and
//!   the calculation chain (`calcChain.xml`, derived data) is dropped with its relationship and
//!   content type, for the app to rebuild: a cached value is then never wrong, only absent.
//! - every other part, and every part's untouched bytes, stay as they were; the zip is written
//!   by the package layer, which copies untouched entries raw.
//!
//! **Inserts and deletes** ([`SheetPlan::shift`], [`crate::shift`]) move every position the
//! workbook holds on that sheet: rows and cells (a moved row gets its `r` attributes spliced,
//! nothing else), every formula reference into the sheet from any sheet (cells, conditional
//! formats, validations, defined names), merged ranges, the dimension, column formats,
//! hyperlinks, autofilters, tables, ignored errors, protected ranges and page breaks
//! ([`crate::pagebreak`]); the sheet's drawing objects and form controls, where the app's move
//! is exact ([`crate::drawing`]); its comments ([`crate::notes`]: one whose cell goes goes with
//! it); and every chart's series references and shape's cell link, on any sheet. A moved
//! shared formula group whose members' text would change is unshared; an array formula moves
//! whole or is refused. A row nothing moved keeps its bytes. A sheet holding positions this
//! pack doesn't move yet ([`crate::shiftable::blockers`]: its pivot tables, a pivot cache over
//! it, slicers or timelines anywhere, extension formulas, a form control linked to cells,
//! unknown sheet elements, a data table), a drawing object, note box or page break the shift
//! can't move exactly, or a column insert inside a table refuses the shift rather than leave
//! them pointing at the wrong cells; so does a three-dimensional reference across the shifted
//! sheet.
//!
//! A write into an array formula's range or a data table, or into a merged range's hidden
//! cells, is refused: it would break what the app shows.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use k2_mpc_opc::xml::escape_attr;
use k2_mpc_opc::{name, Change, OpcPackage};

use crate::addr::{col_letters, Area, CellRef};
use crate::formula::{Parsed, Reference, SheetRef};
use crate::model::{Cell, FormulaKind, Sheet, SheetKind, Workbook};
use crate::shift::{AxisOp, Moved, OffSheet, Shift};

/// What a cell becomes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Content {
    /// No value: the element stays only if it has a style.
    Clear,
    /// A number, as written (finite, in the format's syntax).
    Number(String),
    Text(String),
    Bool(bool),
    /// An error literal (`#N/A`).
    Error(String),
    /// An ISO 8601 date (`t="d"`), as written.
    Date(String),
    /// A formula's A1 text, without `=`, in the written file's coordinates.
    Formula(String),
    /// The cell's content stays: a write of its style alone.
    Keep,
}

/// A write to one cell: its content, and its style index (`None`: keep the cell's).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CellWrite {
    pub content: Content,
    pub style: Option<Option<u32>>,
}

/// Changes to one sheet: its rows' and columns' inserts and deletes, then writes by position
/// in the written file (after the shift).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetPlan {
    pub shift: Shift,
    pub writes: BTreeMap<CellRef, CellWrite>,
}

/// A worksheet to add at the end of the workbook: its name and its part's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSheet {
    pub name: String,
    pub xml: Vec<u8>,
}

/// Every change to one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// By sheet index in the file's workbook.
    pub sheets: BTreeMap<usize, SheetPlan>,
    /// Sheets to add, in order, after the last one.
    pub new_sheets: Vec<NewSheet>,
    /// The styles part's new content (number formats and cell formats appended, never
    /// renumbered).
    pub styles: Option<Vec<u8>>,
    /// Sheets to rename, by index: the workbook's `sheet` element's `name` (the formulas naming
    /// a sheet are the plan's own writes).
    pub renames: BTreeMap<usize, String>,
    /// Sheets whose `state` changes, by index (`visible`, `hidden`, `veryHidden`).
    pub states: BTreeMap<usize, String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.sheets
            .values()
            .all(|s| s.writes.is_empty() && s.shift.is_empty())
            && self.new_sheets.is_empty()
            && self.styles.is_none()
            && self.renames.is_empty()
            && self.states.is_empty()
    }
}

/// Text for XML content, with the format's `_xHHHH_` escapes for what XML can't hold (and for
/// text that would read as an escape).
pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let b = s.as_bytes();
    let mut i = 0;
    for c in s.chars() {
        let looks_escaped = c == '_'
            && b.len() >= i + 7
            && b[i + 1] == b'x'
            && b[i + 6] == b'_'
            && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit);
        match c {
            _ if looks_escaped => out.push_str("_x005F_"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {
                let _ = write!(out, "_x{:04X}_", c as u32);
            }
            c => out.push(c),
        }
        i += c.len_utf8();
    }
    out
}

/// The end of an element's start tag in `text` (after its `>`), from `at` (its `<`).
pub(crate) fn start_tag_end(text: &str, at: usize) -> usize {
    let b = text.as_bytes();
    let mut q: Option<u8> = None;
    let mut i = at;
    while i < b.len() {
        match (q, b[i]) {
            (None, b'"') | (None, b'\'') => q = Some(b[i]),
            (Some(x), y) if x == y => q = None,
            (None, b'>') => return i + 1,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// A start tag's attributes other than `drop`, as written (` a="v"` each).
fn keep_attrs(tag: &str, drop: &[&str]) -> String {
    // the tag: `<name attrs>` or `<name attrs/>`
    let inner = tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/');
    let mut out = String::new();
    let b = inner.as_bytes();
    let mut i = inner.find(char::is_whitespace).unwrap_or(inner.len());
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let ns = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let name = &inner[ns..i];
        while i < b.len() && b[i] != b'"' && b[i] != b'\'' {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let quote = b[i];
        i += 1;
        while i < b.len() && b[i] != quote {
            i += 1;
        }
        i += 1;
        let attr = &inner[ns..i.min(inner.len())];
        if !name.is_empty() && !drop.contains(&name) {
            out.push(' ');
            out.push_str(attr);
        }
    }
    out
}

/// A cell element for `w` at `at`, keeping `old`'s start tag's other attributes.
pub(crate) fn cell_xml(at: CellRef, w: &CellWrite, old: Option<(&Cell, &str)>) -> Option<String> {
    let mut attrs = match old {
        Some((_, tag)) => keep_attrs(tag, &["r", "s", "t", "cm", "vm"]),
        None => String::new(),
    };
    let style = match w.style {
        Some(s) => s,
        None => old.and_then(|(c, _)| c.style),
    };
    if let Some(s) = style {
        attrs = format!(" s=\"{s}\"{attrs}");
    }
    let r = format!("{}{}", col_letters(at.col), at.row);
    let (t, body) = match &w.content {
        Content::Clear | Content::Keep => {
            return style.map(|_| format!("<c r=\"{r}\"{attrs}/>"));
        }
        Content::Number(n) => ("", format!("<v>{n}</v>")),
        Content::Text(s) => (
            " t=\"inlineStr\"",
            format!("<is><t xml:space=\"preserve\">{}</t></is>", escape_text(s)),
        ),
        Content::Bool(b) => (" t=\"b\"", format!("<v>{}</v>", u8::from(*b))),
        Content::Error(e) => (" t=\"e\"", format!("<v>{}</v>", escape_attr(e))),
        Content::Date(d) => (" t=\"d\"", format!("<v>{}</v>", escape_attr(d))),
        Content::Formula(f) => ("", format!("<f>{}</f>", escape_attr(f))),
    };
    Some(format!("<c r=\"{r}\"{attrs}{t}>{body}</c>"))
}

/// The range of a cell's `f` element within its own text, if it has one.
fn f_range(cell: &str) -> Option<std::ops::Range<usize>> {
    let mut from = 0;
    loop {
        let i = from + cell[from..].find("<f")?;
        let next = cell.as_bytes().get(i + 2).copied();
        if matches!(
            next,
            Some(b' ') | Some(b'>') | Some(b'/') | Some(b'\t') | Some(b'\n') | Some(b'\r')
        ) {
            let end = start_tag_end(cell, i);
            if cell[..end].ends_with("/>") {
                return Some(i..end);
            }
            let close = end + cell[end..].find("</f>")? + 4;
            return Some(i..close);
        }
        from = i + 2;
    }
}

/// What rewriting references needs: the file's workbook and the shift of each shifted sheet.
pub(crate) struct Shifts<'a> {
    pub wb: &'a Workbook,
    pub by: BTreeMap<usize, &'a Shift>,
}

impl Shifts<'_> {
    /// A formula's text after the shifts, read from the sheet `host` (`None`: a defined name
    /// with no scope): `Ok(None)` when no reference changed. A three-dimensional reference across
    /// a shifted sheet can't be rewritten for sure, and an insert that pushes a reference off the
    /// sheet can't be made: both refuse.
    pub(crate) fn formula(
        &self,
        host: Option<usize>,
        text: &str,
        refs: &[Reference],
    ) -> Result<Option<String>, String> {
        if self.by.is_empty() || refs.is_empty() || crate::mutant::active("xlsx_refs_stay") {
            return Ok(None);
        }
        let mut changed = false;
        let mut err = None;
        let parsed = Parsed {
            refs: refs.to_vec(),
        };
        let out = rewrite_refs(text, &parsed, |r| {
            let orig = text[r.span.clone()].to_owned();
            match &r.sheet {
                SheetRef::Sheets(a, b) => {
                    if let (Some(i), Some(j)) = (self.wb.sheet_by_name(a), self.wb.sheet_by_name(b))
                    {
                        let (lo, hi) = (i.min(j), i.max(j));
                        if self.by.keys().any(|k| (lo..=hi).contains(k)) {
                            err = Some(format!(
                                "the three-dimensional reference {orig} spans a sheet whose rows or columns move"
                            ));
                        }
                    }
                    return orig;
                }
                SheetRef::External { .. } => return orig,
                _ => {}
            }
            let Some(t) = self.wb.target_sheet(r, host) else {
                return orig;
            };
            let Some(sh) = self.by.get(&t) else {
                return orig;
            };
            match sh.reference(text, r) {
                Ok((s, c)) => {
                    changed |= c;
                    s
                }
                Err(OffSheet) => {
                    err = Some(format!("an insert would push {orig} off the sheet"));
                    orig
                }
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
        Ok(changed.then_some(out))
    }

    /// A list of ranges (`sqref`) on the shifted sheet `sh`: `Ok(None)` unchanged, `Some("")`
    /// when nothing of it is left.
    fn sqref(sh: &Shift, v: &str) -> Result<Option<String>, String> {
        let mut out = Vec::new();
        for part in v.split_whitespace() {
            let a =
                Area::parse(part).ok_or_else(|| format!("a range this pack can't read: {part}"))?;
            match sh.area(a) {
                Ok(Some(b)) => out.push(b.to_string()),
                Ok(None) => {}
                Err(OffSheet) => return Err(format!("an insert would push {part} off the sheet")),
            }
        }
        let new = out.join(" ");
        Ok((new != v).then_some(new))
    }
}

/// The top-level worksheet elements whose positions this pack moves, or that hold none.
pub(crate) const SHIFT_SAFE: &[&str] = &[
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "autoFilter",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "tableParts",
    "extLst",
    // a drawing's anchors move with the sheet (crate::drawing); a header's or footer's
    // pictures and the background picture hold no cell
    "drawing",
    "legacyDrawingHF",
    "picture",
    // the comments' note shapes move with their cells (crate::notes); these hold ranges or rows
    // this pack moves
    "legacyDrawing",
    "ignoredErrors",
    "protectedRanges",
    "rowBreaks",
    "colBreaks",
];

/// The parts whose cell positions this pack can't move yet: a workbook holding one refuses
/// every shift.
pub(crate) const HELD_PARTS: [&str; 9] = [
    "xl/charts/",
    "xl/drawings/",
    "xl/pivottables/",
    "xl/pivotcache/",
    "xl/externallinks/",
    "xl/threadedcomments/",
    "xl/comments",
    "xl/slicers/",
    "xl/timelines/",
];

/// Refuse a shift where something would hold a position this pack doesn't move: a shifted
/// sheet's blockers ([`crate::shiftable::blockers`]), a drawing object the shift can't move
/// exactly ([`crate::drawing::moved`]), columns moving inside a table.
fn check_shift_safe(pkg: &OpcPackage<'_>, wb: &Workbook, sh: &Shifts<'_>) -> Result<(), String> {
    let blocked = crate::shiftable::blockers(pkg, wb);
    for (&i, shift) in &sh.by {
        let s = &wb.sheets[i];
        if let Some(b) = blocked.get(i).and_then(|b| b.iter().next()) {
            return Err(format!(
                "{} holds positions this pack can't move yet ({b})",
                s.name
            ));
        }
        for a in s.drawing.iter().flat_map(|d| &d.anchors) {
            crate::drawing::moved(a, shift).map_err(|c| format!("{}: {}", s.name, c.0))?;
        }
        if let Some(n) = &s.notes {
            crate::notes::check(n, shift).map_err(|c| format!("{}: {}", s.name, c.0))?;
        }
        for (list, ops, max) in [
            (&s.breaks.rows, &shift.rows, crate::addr::MAX_ROW),
            (&s.breaks.cols, &shift.cols, crate::addr::MAX_COL),
        ] {
            for b in list {
                crate::pagebreak::through(b.id, ops, max)
                    .map_err(|c| format!("{}: {}", s.name, c.0))?;
            }
        }
        for &t in &s.tables {
            let a = wb.tables[t].area;
            for op in &shift.cols {
                let inside = match *op {
                    AxisOp::Insert { at, .. } => at > a.first.col && at <= a.last.col,
                    AxisOp::Delete { at, n } => at <= a.last.col && at + n > a.first.col,
                };
                if inside {
                    return Err(format!(
                        "columns would move inside table {}",
                        wb.tables[t].name
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Every chart's series references after the shifts (`c:f` and its extensions' `f`), and each
/// shifted sheet's drawing with its anchors moved: the parts that change.
fn shift_drawings(
    pkg: &OpcPackage<'_>,
    wb: &Workbook,
    sh: &Shifts<'_>,
    changes: &mut BTreeMap<String, Change>,
) -> Result<(), String> {
    let lim = k2_mpc_opc::Limits::default();
    for (i, s) in wb.sheets.iter().enumerate() {
        let Some(d) = &s.drawing else {
            continue;
        };
        let shift = sh.by.get(&i).copied();
        if shift.is_none() && !d.textlink {
            continue;
        }
        let key = name::key(&d.part);
        let text = std::str::from_utf8(pkg.content(&key).ok_or("a drawing part is missing")?)
            .map_err(|_| "a drawing part isn't UTF-8")?;
        let mut link = |v: &str| -> Result<Option<String>, String> {
            let p = crate::formula::parse(v, 4096).map_err(|e| {
                format!("{}: a shape's cell link this pack can't scan: {e}", s.name)
            })?;
            sh.formula(Some(i), v, &p.refs)
        };
        if let Some(new) =
            crate::drawing::rewrite(&d.part, text, shift, &mut link, &lim).map_err(|c| c.0)?
        {
            changes.insert(key, Change::Replace(new.into_bytes()));
        }
    }
    // the comments of each shifted sheet
    for (&i, shift) in &sh.by {
        if let Some(n) = &wb.sheets[i].notes {
            for (key, text) in crate::notes::rewrite(pkg, n, shift).map_err(|c| c.0)? {
                changes.insert(key, Change::Replace(text.into_bytes()));
            }
        }
    }
    if crate::mutant::active("ChartRefsStay") {
        return Ok(());
    }
    for (key, part) in &pkg.parts {
        if !key.starts_with("xl/charts/") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&part.content) else {
            continue;
        };
        if !text.contains(":f>") && !text.contains("<f>") {
            continue;
        }
        let doc = k2_mpc_opc::xml::parse_part(&part.name, &part.content, &lim)
            .map_err(|d| d.to_string())?;
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for n in doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "f")
        {
            let Some(t) = n.first_child().filter(|t| t.is_text()) else {
                continue;
            };
            let f = t.text().unwrap_or("");
            let p = crate::formula::parse(f, 4096)
                .map_err(|e| format!("{}: a chart formula this pack can't scan: {e}", part.name))?;
            if let Some(new) = sh.formula(None, f, &p.refs)? {
                edits.push((t.range(), escape_text(&new)));
            }
        }
        if edits.is_empty() {
            continue;
        }
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        let mut out = text.to_owned();
        for (r, v) in edits {
            out.replace_range(r, &v);
        }
        changes.insert(key.clone(), Change::Replace(out.into_bytes()));
    }
    Ok(())
}

/// Check the writes to a sheet against what can't take one, where it is after the shift.
fn check_writes(s: &Sheet, plan: &SheetPlan) -> Result<(), String> {
    let moved = |a: Area| match plan.shift.area(a) {
        Ok(Some(b)) => Some(b),
        _ => None,
    };
    let mut arrays: Vec<Area> = Vec::new();
    for r in &s.rows {
        for c in &r.cells {
            match c.formula.as_ref().map(|f| &f.kind) {
                Some(FormulaKind::Array { range }) => arrays.extend(moved(*range)),
                Some(FormulaKind::DataTable) => {
                    let at = CellRef {
                        row: r.index,
                        col: c.col,
                    };
                    arrays.extend(moved(Area {
                        first: at,
                        last: at,
                    }));
                }
                _ => {}
            }
        }
    }
    let merges: Vec<Area> = s.merges.iter().filter_map(|m| moved(*m)).collect();
    for at in plan.writes.keys() {
        if arrays.iter().any(|a| a.contains(*at)) {
            return Err(format!(
                "{}!{at} is in an array formula or a data table",
                s.name
            ));
        }
        if merges.iter().any(|m| m.contains(*at) && m.first != *at) {
            return Err(format!("{}!{at} is hidden by a merged range", s.name));
        }
    }
    Ok(())
}

/// A start tag with attribute `name` set to `value` (first) and the others kept.
fn set_attr(tag: &str, elem: &str, name: &str, value: &str, drop: &[&str]) -> String {
    let mut gone = vec![name];
    gone.extend_from_slice(drop);
    let rest = keep_attrs(tag, &gone);
    let close = if tag.ends_with("/>") { "/>" } else { ">" };
    format!("<{elem} {name}=\"{}\"{rest}{close}", escape_attr(value))
}

/// A start tag renamed `elem`, with `set` attributes first and the others kept.
pub(crate) fn set_attrs(tag: &str, elem: &str, set: &[(&str, &str)]) -> String {
    let names: Vec<&str> = set.iter().map(|x| x.0).collect();
    let rest = keep_attrs(tag, &names);
    let close = if tag.ends_with("/>") { "/>" } else { ">" };
    let mut out = format!("<{elem}");
    for (n, v) in set {
        let _ = write!(out, " {n}=\"{}\"", escape_attr(v));
    }
    format!("{out}{rest}{close}")
}

fn has_attr(tag: &str, name: &str) -> bool {
    keep_attrs(tag, &[]) != keep_attrs(tag, &[name])
}

fn moved_to(m: Moved, what: &str) -> Result<Option<u32>, String> {
    match m {
        Moved::At(y) => Ok(Some(y)),
        Moved::Deleted => Ok(None),
        Moved::Off => Err(format!("an insert would push {what} off the sheet")),
    }
}

/// The sheet part's text with `plan`'s shift and writes applied and every reference the
/// shifts move rewritten; `None` when nothing changed.
fn sheet_text(
    text: &str,
    s: &Sheet,
    idx: usize,
    plan: &SheetPlan,
    sh: &Shifts<'_>,
) -> Result<Option<String>, String> {
    check_writes(s, plan)?;
    let shift = &plan.shift;
    let row_shift = !shift.rows.is_empty();
    let col_shift = !shift.cols.is_empty();
    let fin = |at: CellRef| -> Result<Option<CellRef>, String> {
        shift
            .cell(at)
            .map_err(|_| format!("an insert would push {}!{at} off the sheet", s.name))
    };
    // new formula text where a reference moved; shared groups to unshare
    let mut new_f: BTreeMap<CellRef, String> = BTreeMap::new();
    let mut touched: BTreeSet<u32> = BTreeSet::new();
    let mut masters: BTreeMap<u32, CellRef> = BTreeMap::new();
    for r in &s.rows {
        for c in &r.cells {
            let at = CellRef {
                row: r.index,
                col: c.col,
            };
            let Some(f) = &c.formula else { continue };
            if let FormulaKind::Shared {
                si, master: true, ..
            } = f.kind
            {
                masters.insert(si, at);
            }
            if let Some(t) = sh.formula(Some(idx), &f.text, &f.refs)? {
                new_f.insert(at, t);
                if let FormulaKind::Shared { si, .. } = f.kind {
                    touched.insert(si);
                }
            }
        }
    }
    for r in &s.rows {
        for c in &r.cells {
            let at = CellRef {
                row: r.index,
                col: c.col,
            };
            let Some(FormulaKind::Shared { si, .. }) = c.formula.as_ref().map(|f| &f.kind) else {
                continue;
            };
            let to = fin(at)?;
            let written = to.is_some_and(|t| plan.writes.contains_key(&t));
            // a member that moves against its group's first cell loses its text
            let offset_kept = match (masters.get(si), to) {
                (Some(&m), Some(t)) => match fin(m)? {
                    Some(mt) => {
                        i64::from(t.row) - i64::from(mt.row) == i64::from(at.row) - i64::from(m.row)
                            && i64::from(t.col) - i64::from(mt.col)
                                == i64::from(at.col) - i64::from(m.col)
                    }
                    None => false,
                },
                _ => false,
            };
            if (written || to.is_none() || !offset_kept)
                && !crate::mutant::active("xlsx_no_unshare")
            {
                touched.insert(*si);
            }
        }
    }
    let mut by_row: BTreeMap<u32, Vec<(&CellRef, &CellWrite)>> = BTreeMap::new();
    for (at, w) in &plan.writes {
        by_row.entry(at.row).or_default().push((at, w));
    }
    let new_rows_exist = by_row.keys().any(|r| {
        !s.rows
            .iter()
            .any(|x| matches!(shift.row(x.index), Moved::At(y) if y == *r))
    });
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    // where each surviving row ends up, for placing new rows
    let mut placed: Vec<(u32, usize)> = Vec::new();
    for r in &s.rows {
        let Some(fi) = moved_to(shift.row(r.index), &format!("row {}", r.index))? else {
            edits.push((r.range.clone(), String::new()));
            continue;
        };
        placed.push((fi, r.range.start));
        let rt = &text[r.range.clone()];
        let tag_end = start_tag_end(rt, 0);
        let tag = &rt[..tag_end];
        let writes = by_row.remove(&fi).unwrap_or_default();
        let mut dirty = fi != r.index
            || !writes.is_empty()
            || (!has_attr(tag, "r") && (row_shift || new_rows_exist));
        for c in &r.cells {
            let at = CellRef {
                row: r.index,
                col: c.col,
            };
            let ct = &text[c.range.clone()];
            let ctag = &ct[..start_tag_end(ct, 0)];
            let unshare = matches!(c.formula.as_ref().map(|f| &f.kind), Some(FormulaKind::Shared { si, .. }) if touched.contains(si));
            if new_f.contains_key(&at)
                || unshare
                || shift.col(c.col) != Moved::At(c.col)
                || (col_shift && !has_attr(ctag, "r"))
            {
                dirty = true;
            }
        }
        if !dirty {
            continue;
        }
        let head = set_attr(
            &format!("{}>", tag.trim_end_matches('>').trim_end_matches('/')),
            "row",
            "r",
            &fi.to_string(),
            if col_shift { &["spans"][..] } else { &[][..] },
        );
        let mut body = String::new();
        let mut w = writes.into_iter().peekable();
        for c in &r.cells {
            let Some(fc) = moved_to(
                shift.col(c.col),
                &format!("{}!{}{}", s.name, col_letters(c.col), r.index),
            )?
            else {
                continue;
            };
            while let Some((at, cw)) = w.peek() {
                if at.col >= fc {
                    break;
                }
                if let Some(x) = cell_xml(**at, cw, None) {
                    body.push_str(&x);
                }
                w.next();
            }
            let ct = &text[c.range.clone()];
            let ctag = &ct[..start_tag_end(ct, 0)];
            let to = CellRef { row: fi, col: fc };
            if let Some((_, cw)) = w.peek().filter(|(a, _)| **a == to) {
                if cw.content == Content::Keep {
                    let tag = match cw.style.unwrap_or(c.style) {
                        Some(v) => set_attr(ctag, "c", "s", &v.to_string(), &[]),
                        None => format!(
                            "<c{}{}",
                            keep_attrs(ctag, &["s"]),
                            if ctag.ends_with("/>") { "/>" } else { ">" }
                        ),
                    };
                    let tag = set_attr(&tag, "c", "r", &to.to_string(), &[]);
                    body.push_str(&tag);
                    body.push_str(&ct[ctag.len()..]);
                } else if let Some(x) = cell_xml(to, cw, Some((c, ctag))) {
                    body.push_str(&x);
                }
                w.next();
                continue;
            }
            let at = CellRef {
                row: r.index,
                col: c.col,
            };
            let mut cell = if to == at && has_attr(ctag, "r") {
                ct.to_owned()
            } else {
                format!(
                    "{}{}",
                    set_attr(ctag, "c", "r", &to.to_string(), &[]),
                    &ct[ctag.len()..]
                )
            };
            if let Some(f) = &c.formula {
                let unshare =
                    matches!(f.kind, FormulaKind::Shared { si, .. } if touched.contains(&si));
                let text_now = new_f.get(&at).cloned();
                let array_ref = match &f.kind {
                    FormulaKind::Array { range } => match plan.shift.area(*range) {
                        Ok(Some(a)) if a != *range => {
                            if a.last.row - a.first.row != range.last.row - range.first.row
                                || a.width() != range.width()
                            {
                                return Err(format!(
                                    "{}!{at}: rows or columns would go from an array formula",
                                    s.name
                                ));
                            }
                            Some(a)
                        }
                        Ok(Some(_)) => None,
                        _ => return Err(format!("{}!{at}: an array formula would go", s.name)),
                    },
                    _ => None,
                };
                if unshare || text_now.is_some() || array_ref.is_some() {
                    let ftext = text_now.unwrap_or_else(|| f.text.clone());
                    let new_el = match (&f.kind, array_ref) {
                        (FormulaKind::Array { range }, a) => format!(
                            "<f t=\"array\" ref=\"{}\">{}</f>",
                            a.unwrap_or(*range),
                            escape_attr(&ftext)
                        ),
                        _ => format!("<f>{}</f>", escape_attr(&ftext)),
                    };
                    let Some(fr) = f_range(&cell) else {
                        return Err(format!("{}!{at}: a formula without its element", s.name));
                    };
                    cell = format!("{}{new_el}{}", &cell[..fr.start], &cell[fr.end..]);
                }
            }
            body.push_str(&cell);
        }
        for (at, cw) in w {
            if let Some(x) = cell_xml(*at, cw, None) {
                body.push_str(&x);
            }
        }
        let self_closing = tag.ends_with("/>");
        let tail = if self_closing {
            "</row>".to_owned()
        } else {
            let last = r
                .cells
                .last()
                .map_or(tag_end, |c| c.range.end - r.range.start);
            rt[last..].to_owned()
        };
        edits.push((r.range.clone(), format!("{head}{body}{tail}")));
    }
    // rows that don't exist yet, before the first surviving row past them
    if !by_row.is_empty() {
        let data = sheet_data_range(text).ok_or("the sheet has no sheetData")?;
        let mut new_rows: Vec<(u32, String)> = Vec::new();
        for (row, ws) in by_row {
            let mut body = String::new();
            for (at, cw) in ws {
                if let Some(x) = cell_xml(*at, cw, None) {
                    body.push_str(&x);
                }
            }
            if !body.is_empty() {
                new_rows.push((row, format!("<row r=\"{row}\">{body}</row>")));
            }
        }
        match data {
            SheetData::Empty(range) => {
                let all: String = new_rows.into_iter().map(|r| r.1).collect();
                edits.push((range, format!("<sheetData>{all}</sheetData>")));
            }
            SheetData::Open { close } => {
                for (row, xml) in new_rows {
                    let at = placed.iter().find(|p| p.0 > row).map_or(close, |p| p.1);
                    edits.push((at..at, xml));
                }
            }
        }
    }
    // positions outside the rows: only where a shift is
    if !sh.by.is_empty() {
        edits.extend(sheet_sites(text, s, idx, sh)?);
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let out = k2_mpc_opc::xml::splice(text, edits);
    Ok((out != text).then_some(out))
}

/// The positions a sheet holds outside its rows (its dimension, column formats, merged ranges,
/// conditional formats and validations with their formulas, hyperlinks, autofilter), moved.
fn sheet_sites(
    text: &str,
    s: &Sheet,
    idx: usize,
    sh: &Shifts<'_>,
) -> Result<Vec<(std::ops::Range<usize>, String)>, String> {
    let lim = k2_mpc_opc::Limits::default();
    let doc = k2_mpc_opc::xml::parse_xml(text, &lim).map_err(|d| d.to_string())?;
    let mut edits = Vec::new();
    let shift = sh.by.get(&idx).copied();
    let attr = |n: &roxmltree::Node<'_, '_>, a: &str| {
        n.attribute_node(a)
            .map(|x| (x.range_value(), x.value().to_owned()))
    };
    let area_edit = |edits: &mut Vec<(std::ops::Range<usize>, String)>,
                     n: &roxmltree::Node<'_, '_>,
                     a: &str,
                     sh: &Shift,
                     remove_if_gone: bool|
     -> Result<(), String> {
        let Some((range, v)) = attr(n, a) else {
            return Ok(());
        };
        match Shifts::sqref(sh, &v)? {
            None => {}
            Some(new) if new.is_empty() && remove_if_gone => edits.push((n.range(), String::new())),
            Some(new) if new.is_empty() => edits.push((range, "A1".into())),
            Some(new) => edits.push((range, new)),
        }
        Ok(())
    };
    let formula_edit = |edits: &mut Vec<(std::ops::Range<usize>, String)>,
                        n: &roxmltree::Node<'_, '_>|
     -> Result<(), String> {
        let Some(t) = n.first_child().filter(|c| c.is_text()) else {
            return Ok(());
        };
        let v = t.text().unwrap_or("");
        let p = crate::formula::parse(v, 4096).map_err(|e| format!("{}: {e}", s.name))?;
        if let Some(new) = sh.formula(Some(idx), v, &p.refs)? {
            edits.push((t.range(), escape_attr(&new)));
        }
        Ok(())
    };
    for c in doc.root_element().children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        let kids = || c.children().filter(|k| k.is_element());
        match (name, shift) {
            ("dimension", Some(sf)) => area_edit(&mut edits, &c, "ref", sf, false)?,
            ("autoFilter", Some(sf)) => area_edit(&mut edits, &c, "ref", sf, true)?,
            ("ignoredErrors", Some(sf)) | ("protectedRanges", Some(sf)) => {
                let plant = if name == "ignoredErrors" {
                    "IgnoredErrorsStay"
                } else {
                    "ProtectedRangesStay"
                };
                if crate::mutant::active(plant) {
                    continue;
                }
                let before = edits.len();
                for m in kids() {
                    area_edit(&mut edits, &m, "sqref", sf, true)?;
                }
                let removed = edits[before..].iter().filter(|e| e.1.is_empty()).count();
                if removed > 0 && removed == kids().count() {
                    edits.truncate(before);
                    edits.push((c.range(), String::new()));
                }
            }
            ("rowBreaks", Some(sf)) | ("colBreaks", Some(sf)) => {
                let (ops, max) = if name == "rowBreaks" {
                    (&sf.rows, crate::addr::MAX_ROW)
                } else {
                    (&sf.cols, crate::addr::MAX_COL)
                };
                for b in kids() {
                    let Some(x) = crate::pagebreak::Brk::of(b) else {
                        return Err(format!("{}: a page break this pack can't read", s.name));
                    };
                    let new = crate::pagebreak::through(x.id, ops, max)
                        .map_err(|c| format!("{}: {}", s.name, c.0))?;
                    if new != x.id {
                        let (range, _) = attr(&b, "id")
                            .ok_or_else(|| format!("{}: a page break with no id", s.name))?;
                        edits.push((range, new.to_string()));
                    }
                }
            }
            ("mergeCells", Some(sf)) | ("hyperlinks", Some(sf)) => {
                let before = edits.len();
                for m in kids() {
                    area_edit(&mut edits, &m, "ref", sf, true)?;
                }
                // a list left empty goes whole (the schema wants one item at least)
                let removed = edits[before..].iter().filter(|e| e.1.is_empty()).count();
                if removed > 0 && removed == kids().count() {
                    edits.truncate(before);
                    edits.push((c.range(), String::new()));
                }
            }
            ("cols", Some(sf)) if !sf.cols.is_empty() => {
                for col in kids() {
                    let (Some(min), Some(max)) = (attr(&col, "min"), attr(&col, "max")) else {
                        continue;
                    };
                    let (a, b) = (
                        min.1.parse::<u32>().unwrap_or(1),
                        max.1.parse::<u32>().unwrap_or(1),
                    );
                    let span = Area {
                        first: CellRef { row: 1, col: a },
                        last: CellRef { row: 1, col: b },
                    };
                    match sf.area(span) {
                        Ok(Some(x)) => {
                            if x.first.col != a {
                                edits.push((min.0, x.first.col.to_string()));
                            }
                            if x.last.col != b {
                                edits.push((max.0, x.last.col.to_string()));
                            }
                        }
                        Ok(None) => edits.push((col.range(), String::new())),
                        Err(OffSheet) => {
                            return Err("an insert would push a column format off the sheet".into())
                        }
                    }
                }
            }
            ("conditionalFormatting", _) | ("dataValidations", _) => {
                let items: Vec<roxmltree::Node<'_, '_>> = if name == "conditionalFormatting" {
                    vec![c]
                } else {
                    kids().collect()
                };
                let before = edits.len();
                let count = items.len();
                let mut removed = 0;
                for item in items {
                    if let Some(sf) = shift {
                        let at = edits.len();
                        area_edit(&mut edits, &item, "sqref", sf, true)?;
                        if edits.len() > at && edits[at].1.is_empty() && edits[at].0 == item.range()
                        {
                            removed += 1;
                        }
                    }
                    for f in item.descendants().filter(|d| {
                        d.is_element()
                            && matches!(d.tag_name().name(), "formula" | "formula1" | "formula2")
                    }) {
                        formula_edit(&mut edits, &f)?;
                    }
                }
                if name == "dataValidations" && count > 0 && removed == count {
                    edits.truncate(before);
                    edits.push((c.range(), String::new()));
                }
            }
            _ => {}
        }
    }
    // a removed element's own edits inside it would overlap: keep the outermost
    edits.sort_by_key(|e| (e.0.start, std::cmp::Reverse(e.0.end)));
    let mut kept: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for e in edits {
        if kept.last().is_some_and(|k| e.0.start < k.0.end) {
            continue;
        }
        kept.push(e);
    }
    Ok(kept)
}

/// A table part with its range (and its autofilter's) moved; `None` when unchanged.
fn table_text(text: &str, sh: &Shift) -> Result<Option<String>, String> {
    let lim = k2_mpc_opc::Limits::default();
    let doc = k2_mpc_opc::xml::parse_xml(text, &lim).map_err(|d| d.to_string())?;
    let mut edits = Vec::new();
    let root = doc.root_element();
    for n in std::iter::once(root).chain(
        root.children()
            .filter(|c| c.is_element() && c.tag_name().name() == "autoFilter"),
    ) {
        if let Some(a) = n.attribute_node("ref") {
            match Shifts::sqref(sh, a.value())? {
                None => {}
                Some(v) if v.is_empty() => return Err("a table's rows would all go".into()),
                Some(v) => edits.push((a.range_value(), v)),
            }
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    Ok(Some(k2_mpc_opc::xml::splice(text, edits)))
}

/// `workbook.xml` with its defined names' references moved.
fn workbook_names(text: &str, wb: &Workbook, sh: &Shifts<'_>) -> Result<String, String> {
    if sh.by.is_empty() {
        return Ok(text.to_owned());
    }
    let lim = k2_mpc_opc::Limits::default();
    let doc = k2_mpc_opc::xml::parse_xml(text, &lim).map_err(|d| d.to_string())?;
    let mut edits = Vec::new();
    for d in doc
        .descendants()
        .filter(|d| d.is_element() && d.tag_name().name() == "definedName")
    {
        let Some(t) = d.first_child().filter(|c| c.is_text()) else {
            continue;
        };
        let scope = d
            .attribute("localSheetId")
            .and_then(|v| v.parse::<usize>().ok());
        let v = t.text().unwrap_or("");
        let p = crate::formula::parse(v, 4096).map_err(|e| format!("a defined name: {e}"))?;
        if let Some(new) = sh.formula(scope.filter(|s| *s < wb.sheets.len()), v, &p.refs)? {
            edits.push((t.range(), escape_attr(&new)));
        }
    }
    Ok(k2_mpc_opc::xml::splice(text, edits))
}

enum SheetData {
    /// `<sheetData/>`: its range.
    Empty(std::ops::Range<usize>),
    /// `<sheetData>…</sheetData>`: where `</sheetData>` starts.
    Open { close: usize },
}

fn sheet_data_range(text: &str) -> Option<SheetData> {
    let mut from = 0;
    loop {
        let i = from + text[from..].find("<sheetData")?;
        let after = text.as_bytes().get(i + 10).copied();
        if matches!(after, Some(b'>') | Some(b'/') | Some(b' ')) {
            let end = start_tag_end(text, i);
            if text[..end].ends_with("/>") {
                return Some(SheetData::Empty(i..end));
            }
            let close = end + text[end..].find("</sheetData>")?;
            return Some(SheetData::Open { close });
        }
        from = i + 10;
    }
}

/// `workbook.xml` with `calcPr fullCalcOnLoad="1"`.
fn workbook_recalc(text: &str) -> String {
    if let Some(i) = text.find("<calcPr") {
        let end = start_tag_end(text, i);
        let tag = &text[i..end];
        let self_closing = tag.ends_with("/>");
        let attrs = keep_attrs(tag, &["fullCalcOnLoad"]);
        let new = format!(
            "<calcPr{attrs} fullCalcOnLoad=\"1\"{}",
            if self_closing { "/>" } else { ">" }
        );
        return k2_mpc_opc::xml::splice(text, vec![(i..end, new)]);
    }
    // calcPr goes after definedNames (or sheets), before what follows them in the schema
    let after = ["</definedNames>", "</sheets>"]
        .iter()
        .find_map(|t| text.find(t).map(|i| i + t.len()));
    match after {
        Some(at) => k2_mpc_opc::xml::splice(
            text,
            vec![(at..at, "<calcPr fullCalcOnLoad=\"1\"/>".into())],
        ),
        None => text.to_owned(),
    }
}

/// Apply `plan` to the file `pkg` holds (read as `wb`).
pub fn emit(pkg: &OpcPackage<'_>, wb: &Workbook, plan: &Plan) -> Result<Vec<u8>, String> {
    if plan.is_empty() {
        return Ok(pkg.bytes().to_vec());
    }
    if plan.sheets.keys().any(|i| *i >= wb.sheets.len()) {
        return Err("a plan for a sheet the file doesn't have".into());
    }
    let by: BTreeMap<usize, &Shift> = plan
        .sheets
        .iter()
        .filter(|(_, p)| !p.shift.is_empty())
        .map(|(i, p)| (*i, &p.shift))
        .collect();
    let sh = Shifts { wb, by };
    if !sh.by.is_empty() {
        check_shift_safe(pkg, wb, &sh)?;
    }
    let empty = SheetPlan::default();
    let mut changes: BTreeMap<String, Change> = BTreeMap::new();
    for (i, s) in wb.sheets.iter().enumerate() {
        let p = plan.sheets.get(&i);
        if s.kind != SheetKind::Worksheet {
            if p.is_some_and(|p| !p.writes.is_empty() || !p.shift.is_empty()) {
                return Err(format!("{} has no cells", s.name));
            }
            continue;
        }
        if p.is_none() && sh.by.is_empty() {
            continue;
        }
        let key = name::key(&s.part);
        let bytes = pkg.content(&key).ok_or("a sheet part is missing")?;
        let text = std::str::from_utf8(bytes).map_err(|_| "a sheet part isn't UTF-8")?;
        if let Some(new) = sheet_text(text, s, i, p.unwrap_or(&empty), &sh)? {
            changes.insert(key, Change::Replace(new.into_bytes()));
        }
    }
    for t in &wb.tables {
        if let Some(&shf) = sh.by.get(&t.sheet) {
            let key = name::key(&t.part);
            let bytes = pkg.content(&key).ok_or("a table part is missing")?;
            let text = std::str::from_utf8(bytes).map_err(|_| "a table part isn't UTF-8")?;
            if let Some(new) = table_text(text, shf)? {
                changes.insert(key, Change::Replace(new.into_bytes()));
            }
        }
    }
    if !sh.by.is_empty() {
        shift_drawings(pkg, wb, &sh, &mut changes)?;
    }
    // the names' references, then recalculation: fullCalcOnLoad, and no calculation chain
    let wkey = name::key(&wb.part);
    let wtext = std::str::from_utf8(pkg.content(&wkey).ok_or("no workbook part")?)
        .map_err(|_| "the workbook part isn't UTF-8")?;
    let named = workbook_names(wtext, wb, &sh)?;
    let named = sheet_attrs(&named, wb, plan)?;
    let named = add_sheets(pkg, wb, plan, named, &mut changes)?;
    let recalc = if crate::mutant::active("xlsx_no_recalc") {
        named
    } else {
        workbook_recalc(&named)
    };
    changes.insert(wkey, Change::Replace(recalc.into_bytes()));
    drop_calc_chain(pkg, &wb.part, &mut changes)?;
    if let Some(st) = &plan.styles {
        let key = wb
            .styles_part
            .as_ref()
            .map(|s| name::key(s))
            .ok_or("the workbook has no styles part")?;
        changes.insert(key, Change::Replace(st.clone()));
    }
    pkg.write(&changes).map_err(|d| d.to_string())
}

const REL_WORKSHEET: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
const CT_WORKSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

/// The workbook part with the plan's sheet names and states set on its `sheet` elements (the
/// elements in the workbook's order, as [`Workbook::sheets`] holds them).
fn sheet_attrs(text: &str, wb: &Workbook, plan: &Plan) -> Result<String, String> {
    if plan.renames.is_empty() && plan.states.is_empty() {
        return Ok(text.to_owned());
    }
    let lim = k2_mpc_opc::Limits::default();
    let doc = k2_mpc_opc::xml::parse_xml(text, &lim).map_err(|d| d.to_string())?;
    let sheets: Vec<roxmltree::Node<'_, '_>> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sheets")
        .flat_map(|n| {
            n.children()
                .filter(|c| c.is_element() && c.tag_name().name() == "sheet")
        })
        .collect();
    if sheets.len() != wb.sheets.len() {
        return Err("the workbook's sheets don't match its read".into());
    }
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (i, n) in sheets.iter().enumerate() {
        let name = plan.renames.get(&i);
        let state = plan.states.get(&i);
        if name.is_none() && state.is_none() {
            continue;
        }
        let tag = &text[n.range()];
        let end = start_tag_end(tag, 0);
        let open = &tag[..end];
        let mut drop: Vec<&str> = Vec::new();
        let mut add = String::new();
        if let Some(v) = name {
            drop.push("name");
            add.push_str(&format!(" name=\"{}\"", escape_attr(v)));
        }
        if let Some(st) = state {
            drop.push("state");
            if st != "visible" {
                add.push_str(&format!(" state=\"{st}\""));
            }
        }
        let close = if open.trim_end().ends_with("/>") {
            "/>"
        } else {
            ">"
        };
        let new = format!("<{}{}{add}{close}", tag_name(open), keep_attrs(open, &drop));
        edits.push((n.range().start..n.range().start + end, new));
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = text.to_owned();
    for (r, v) in edits {
        out.replace_range(r, &v);
    }
    Ok(out)
}

/// A start tag's element name as written (`sheet`, `x:sheet`).
fn tag_name(open: &str) -> &str {
    let t = open.trim_start_matches('<');
    let end = t
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .unwrap_or(t.len());
    &t[..end]
}

/// The text of a part as `changes` leaves it so far.
fn current(
    pkg: &OpcPackage<'_>,
    changes: &BTreeMap<String, Change>,
    key: &str,
) -> Result<String, String> {
    let bytes: &[u8] = match changes.get(key) {
        Some(Change::Replace(b)) => b,
        _ => pkg
            .content(key)
            .ok_or_else(|| format!("{key} is missing"))?,
    };
    String::from_utf8(bytes.to_vec()).map_err(|_| format!("{key} isn't UTF-8"))
}

/// Insert `xml` before the last closing tag of `text`.
fn before_last_close(text: &str, xml: &str) -> Result<String, String> {
    let at = text.rfind("</").ok_or("a part with no closing tag")?;
    Ok(format!("{}{xml}{}", &text[..at], &text[at..]))
}

/// The plan's new sheets: each a new worksheet part (named in the parts' own numbering), its
/// relationship and content type, and its `sheet` element after the last, with a `sheetId` past
/// every one in use. Returns `workbook.xml`'s text with the new elements.
fn add_sheets(
    pkg: &OpcPackage<'_>,
    wb: &Workbook,
    plan: &Plan,
    workbook: String,
    changes: &mut BTreeMap<String, Change>,
) -> Result<String, String> {
    if plan.new_sheets.is_empty() {
        return Ok(workbook);
    }
    let lim = k2_mpc_opc::Limits::default();
    let rkey = name::key(&name::rels_part_for(&wb.part));
    let mut rels = current(pkg, changes, &rkey)?;
    let mut types = current(pkg, changes, name::CONTENT_TYPES)?;
    let mut taken: BTreeSet<String> = pkg.parts.keys().cloned().collect();
    let used_rids: Vec<u64> = pkg
        .relationships(&wb.part, &lim)
        .map_err(|d| d.to_string())?
        .map(|r| {
            r.list
                .iter()
                .filter_map(|x| x.id.strip_prefix("rId").and_then(|n| n.parse().ok()))
                .collect()
        })
        .unwrap_or_default();
    let next_rid = used_rids.into_iter().max().unwrap_or(0) + 1;
    let next_id = wb.sheets.iter().map(|s| s.sheet_id).max().unwrap_or(0) + 1;
    let first_ws = wb
        .sheets
        .iter()
        .find(|s| s.kind == SheetKind::Worksheet)
        .map(|s| s.part.clone())
        .unwrap_or_else(|| "xl/worksheets/sheet1.xml".into());
    // where the sheets list closes, with its prefix
    let (q, range) = {
        let doc = k2_mpc_opc::xml::parse_xml(&workbook, &lim).map_err(|d| d.to_string())?;
        let sheets = doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "sheets")
            .ok_or("the workbook has no sheets element")?;
        (
            k2_mpc_opc::xml::qname(&workbook, sheets).to_owned(),
            sheets.range(),
        )
    };
    let prefix = q.strip_suffix("sheets").unwrap_or("").to_owned();
    let mut elements = String::new();
    for (k, ns) in plan.new_sheets.iter().enumerate() {
        let part = name::mint(&first_ws, &taken);
        taken.insert(name::key(&part));
        let target = part
            .strip_prefix(&format!(
                "{}/",
                wb.part.rsplit_once('/').map_or("", |x| x.0)
            ))
            .unwrap_or(&part)
            .to_owned();
        let rid = format!("rId{}", next_rid + k as u64);
        let sheet_id = next_id + k as u32;
        let _ = write!(
            elements,
            "<{prefix}sheet xmlns:r=\"{}\" name=\"{}\" sheetId=\"{sheet_id}\" r:id=\"{rid}\"/>",
            k2_mpc_opc::xml::R,
            escape_attr(&ns.name)
        );
        rels = before_last_close(
            &rels,
            &format!(
                "<Relationship Id=\"{rid}\" Type=\"{REL_WORKSHEET}\" Target=\"{}\"/>",
                escape_attr(&target)
            ),
        )?;
        types = before_last_close(
            &types,
            &format!(
                "<Override PartName=\"/{}\" ContentType=\"{CT_WORKSHEET}\"/>",
                escape_attr(&part)
            ),
        )?;
        changes.insert(
            name::key(&part),
            Change::Add {
                name: part.clone(),
                content: ns.xml.clone(),
            },
        );
    }
    changes.insert(rkey, Change::Replace(rels.into_bytes()));
    changes.insert(
        name::CONTENT_TYPES.to_owned(),
        Change::Replace(types.into_bytes()),
    );
    let text = &workbook[range.clone()];
    let out = if text.ends_with("/>") {
        let open = text.trim_end_matches("/>").trim_end();
        format!(
            "{}{open}>{elements}</{q}>{}",
            &workbook[..range.start],
            &workbook[range.end..]
        )
    } else {
        let close = range.start + text.rfind("</").ok_or("a sheets element without its end")?;
        format!("{}{elements}{}", &workbook[..close], &workbook[close..])
    };
    Ok(out)
}

const REL_CALC_CHAIN: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain";

/// Remove the calculation chain, its relationship and its content type, if the file has one.
fn drop_calc_chain(
    pkg: &OpcPackage<'_>,
    workbook: &str,
    changes: &mut BTreeMap<String, Change>,
) -> Result<(), String> {
    let lim = k2_mpc_opc::Limits::default();
    let Some(rels) = pkg
        .relationships(workbook, &lim)
        .map_err(|d| d.to_string())?
    else {
        return Ok(());
    };
    let chains: Vec<_> = rels
        .list
        .iter()
        .filter(|r| r.rel_type == REL_CALC_CHAIN)
        .collect();
    if chains.is_empty() {
        return Ok(());
    }
    let rkey = name::key(&name::rels_part_for(workbook));
    let rtext_owned = current(pkg, changes, &rkey)?;
    let rtext = rtext_owned.as_str();
    let mut edits = Vec::new();
    let mut ct_edits = Vec::new();
    let ctext_owned = current(pkg, changes, name::CONTENT_TYPES)?;
    let ctext = ctext_owned.as_str();
    for r in chains {
        edits.push((r.range.clone(), String::new()));
        if let Some(t) = r.target_key(workbook) {
            if pkg.parts.contains_key(&t) {
                changes.insert(t.clone(), Change::Remove);
            }
            for e in &pkg.types.entries {
                if e.kind == k2_mpc_opc::types::Kind::Override && e.key == t {
                    ct_edits.push((e.range.clone(), String::new()));
                }
            }
        }
    }
    changes.insert(
        rkey,
        Change::Replace(k2_mpc_opc::xml::splice(rtext, edits).into_bytes()),
    );
    if !ct_edits.is_empty() {
        changes.insert(
            name::CONTENT_TYPES.to_owned(),
            Change::Replace(k2_mpc_opc::xml::splice(ctext, ct_edits).into_bytes()),
        );
    }
    Ok(())
}

/// A formula's A1 text with each reference rewritten by `f` (its new text, prefix included),
/// everything else as written.
pub(crate) fn rewrite_refs(
    text: &str,
    parsed: &Parsed,
    mut f: impl FnMut(&crate::formula::Reference) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in &parsed.refs {
        out.push_str(&text[at..r.span.start]);
        out.push_str(&f(r));
        at = r.span.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_escapes_what_xml_cannot_hold() {
        assert_eq!(escape_text("a<b&c"), "a&lt;b&amp;c");
        assert_eq!(escape_text("x\u{1}y\rz"), "x_x0001_y_x000D_z");
        assert_eq!(escape_text("_x0041_"), "_x005F_x0041_");
        for s in ["_x0041_", "a\u{1}b", "_x005F_", "x_x12_"] {
            assert_eq!(
                crate::read::unescape_xstring(&escape_text(s)),
                s,
                "{s:?} round-trips"
            );
        }
        assert_eq!(escape_text("_x41_ ok\n\t"), "_x41_ ok\n\t");
    }

    #[test]
    fn attributes_are_kept_but_the_dropped_ones() {
        assert_eq!(
            keep_attrs("<c r=\"A1\" s=\"2\" t=\"s\" x14ac:foo='a b'>", &["r", "t"]),
            " s=\"2\" x14ac:foo='a b'"
        );
        assert_eq!(keep_attrs("<c r=\"A1\"/>", &["r"]), "");
    }

    #[test]
    fn calc_pr_is_set_or_added() {
        assert_eq!(
            workbook_recalc("<workbook><sheets/><calcPr calcId=\"1\"/></workbook>"),
            "<workbook><sheets/><calcPr calcId=\"1\" fullCalcOnLoad=\"1\"/></workbook>"
        );
        assert_eq!(
            workbook_recalc("<workbook><sheets></sheets></workbook>"),
            "<workbook><sheets></sheets><calcPr fullCalcOnLoad=\"1\"/></workbook>"
        );
    }
}
