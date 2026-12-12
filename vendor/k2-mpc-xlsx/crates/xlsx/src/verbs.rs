//! The agent verbs ([`apply`]): targeted edits an agent makes instead of writing a whole file.
//! Each one is checked against the version the agent read, and splices only what it changes
//! ([`crate::emit`]):
//!
//! | Verb | Writes |
//! |---|---|
//! | [`Edit::SetValue`] | one cell's value (a number, text as an inline string, a boolean, or cleared); its style stays |
//! | [`Edit::SetFormula`] | one cell's formula, without a cached value (the workbook recalculates on open) |
//! | [`Edit::InsertRows`], [`Edit::DeleteRows`] | rows, with every position and reference on the sheet moved ([`crate::shift`]) |
//! | [`Edit::InsertCols`], [`Edit::DeleteCols`] | columns, the same |
//! | [`Edit::AddSheet`] | an empty worksheet after the last sheet (its part, relationship and content type) |
//! | [`Edit::SetNumberFormat`] | a range's number format: a number format and cell formats appended to the styles (never renumbered), and the cells pointed at them |
//!
//! **The read verbs** ([`read_verb`]): what an agent reads before it writes, at the version it
//! names. Each is bounded by [`crate::XlsxLimits::max_read_cells`] (default
//! [`READ_CELLS_MAX`]); past it the read is refused ([`VerbError::OverReadLimit`]) and the
//! refusal names the narrower verb to use:
//!
//! | Verb | Reads |
//! |---|---|
//! | [`ReadVerb::Cells`] (`cells`) | one cell or an A1 range: every cell it holds |
//! | [`ReadVerb::Rows`] (`rows`) | a range of rows: every cell they hold |
//!
//! Each cell comes with its place (`B5`), its address by keys (`@sheet:<sheetId>/row:<row
//! key>/col:<column key>`, the same in every version while the row and column last), its value,
//! its formula and its style index; cells with nothing written are left out.
//!
//! **Formula values are cached, never computed.** This pack never recalculates: a formula
//! cell's value is the result the file cached when an app last calculated it, marked
//! [`CellRead::cached`]. After a write (by this pack or anything else that asks the file to be
//! recalculated when opened, `calcPr fullCalcOnLoad`), an input may have changed since, so every
//! cached value is also marked [`CellRead::stale`]; the app's next calculation refreshes them.
//!
//! **The version check.** Every verb names the version it was made on ([`version_of`]: the
//! file's SHA-256); a file that has moved since is refused ([`VerbError::Stale`]) and nothing is
//! written. Positions in a verb are the read version's (the kit's address grammar binds them
//! to it).
//!
//! **Refusals** ([`VerbError::Refused`]) name what stood in the way: a sheet that isn't there
//! or holds no cells, a value or formula that isn't one, a write into an array formula or a
//! merged range's hidden cells, an insert that would push something off the sheet, a shift
//! where the workbook holds positions this pack doesn't move yet, a sheet name the format
//! doesn't allow or that is taken, a range too large.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use k2_mpc_base::index::Digest;
use k2_mpc_opc::xml::escape_attr;
use k2_mpc_opc::{name, xml};

use crate::addr::{Area, CellRef, MAX_COL, MAX_ROW};
use crate::emit::{emit, start_tag_end, CellWrite, Content, NewSheet, Plan, SheetPlan};
use crate::error::XlsxError;
use crate::limits::XlsxLimits;
use crate::model::{SheetKind, Workbook};
use crate::read::{number_ok, open_package, read_package, sheet_name_ok, MAIN};
use crate::shift::{AxisOp, Shift};

/// The most cells one number-format edit touches.
pub const FORMAT_CELLS_MAX: u64 = 100_000;

/// The most cells one read verb returns, by default ([`crate::XlsxLimits::max_read_cells`]).
pub const READ_CELLS_MAX: u64 = 10_000;

/// A cell value an agent sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellValue {
    /// A number, in the format's syntax (`42`, `-1.5E-3`).
    Number(String),
    Text(String),
    Bool(bool),
    /// No value (the cell's style stays).
    Clear,
}

/// One agent edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    SetValue {
        sheet: String,
        cell: String,
        value: CellValue,
    },
    /// `formula` with or without its leading `=`.
    SetFormula {
        sheet: String,
        cell: String,
        formula: String,
    },
    InsertRows {
        sheet: String,
        at: u32,
        n: u32,
    },
    DeleteRows {
        sheet: String,
        at: u32,
        n: u32,
    },
    /// `at` is a column number (`A` is 1).
    InsertCols {
        sheet: String,
        at: u32,
        n: u32,
    },
    DeleteCols {
        sheet: String,
        at: u32,
        n: u32,
    },
    AddSheet {
        name: String,
    },
    /// `range` in A1 (`B2:C9`, or one cell); `format` a number format code (`0.00%`).
    SetNumberFormat {
        sheet: String,
        range: String,
        format: String,
    },
}

/// Why a verb wasn't applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerbError {
    /// The file isn't the version the verb was made on. Code `stale`.
    Stale { read: String, now: String },
    /// The edit can't be made; why. Code `refused`.
    Refused(String),
    /// The file is one this pack doesn't hold. Its own code.
    Unsupported(XlsxError),
    /// A read verb would return more cells than the limit; `narrower` is the verb to use
    /// instead, on less. Code `over_read_limit`.
    OverReadLimit {
        /// The verb refused (`cells`, `rows`).
        verb: &'static str,
        /// How many cells it would return.
        cells: u64,
        /// The limit ([`crate::XlsxLimits::max_read_cells`]).
        max: u64,
        /// The narrower verb to use.
        narrower: &'static str,
    },
}

impl VerbError {
    pub fn code(&self) -> &'static str {
        match self {
            VerbError::Stale { .. } => "stale",
            VerbError::Refused(_) => "refused",
            VerbError::Unsupported(e) => e.code(),
            VerbError::OverReadLimit { .. } => "over_read_limit",
        }
    }
}

impl std::fmt::Display for VerbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerbError::Stale { read, now } => write!(
                f,
                "the file moved since version {} was read (it is {} now) (stale)",
                &read[..read.len().min(12)],
                &now[..now.len().min(12)]
            ),
            VerbError::Refused(why) => write!(f, "{why} (refused)"),
            VerbError::Unsupported(e) => write!(f, "{e}"),
            VerbError::OverReadLimit {
                verb,
                cells,
                max,
                narrower,
            } => write!(
                f,
                "{verb} would read {cells} cells, over the limit of {max}: read less with \
                 `{narrower}` (a smaller range) (over_read_limit)"
            ),
        }
    }
}

impl std::error::Error for VerbError {}

/// A version's name for the check: the lowercase hex SHA-256 of the file.
pub fn version_of(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(64);
    for b in Digest::of(bytes).as_bytes() {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn refused(why: impl Into<String>) -> VerbError {
    VerbError::Refused(why.into())
}

fn worksheet(wb: &Workbook, name: &str) -> Result<usize, VerbError> {
    let i = wb
        .sheet_by_name(name)
        .ok_or_else(|| refused(format!("no sheet {name}")))?;
    if wb.sheets[i].kind != SheetKind::Worksheet {
        return Err(refused(format!("{name} holds no cells")));
    }
    Ok(i)
}

fn cell_of(s: &str) -> Result<CellRef, VerbError> {
    CellRef::parse(s.trim_start_matches('$').replace('$', "").as_str())
        .ok_or_else(|| refused(format!("{s} isn't a cell")))
}

fn span(at: u32, n: u32, max: u32, what: &str) -> Result<(), VerbError> {
    if n == 0 || at == 0 || u64::from(at) + u64::from(n) - 1 > u64::from(max) {
        return Err(refused(format!("{n} {what} at {at} is outside the sheet")));
    }
    Ok(())
}

/// Apply `edit` to `bytes`, which must be the version `read_version` names.
pub fn apply(
    bytes: &[u8],
    read_version: &str,
    edit: &Edit,
    limits: &XlsxLimits,
) -> Result<Vec<u8>, VerbError> {
    let now = version_of(bytes);
    if !now.eq_ignore_ascii_case(read_version) && !crate::mutant::active("xlsx_no_version_check") {
        return Err(VerbError::Stale {
            read: read_version.to_owned(),
            now,
        });
    }
    let pkg = open_package(bytes, limits).map_err(VerbError::Unsupported)?;
    let wb = read_package(&pkg, limits).map_err(VerbError::Unsupported)?;
    let mut plan = Plan::default();
    match edit {
        Edit::SetValue { sheet, cell, value } => {
            let i = worksheet(&wb, sheet)?;
            let at = cell_of(cell)?;
            let content = match value {
                CellValue::Number(n) if number_ok(n) => Content::Number(n.clone()),
                CellValue::Number(n) => return Err(refused(format!("{n:?} isn't a number"))),
                CellValue::Text(t) if t.len() > limits.max_string_bytes => {
                    return Err(refused("the text is over the string limit"))
                }
                CellValue::Text(t) if t.contains('\0') => return Err(refused("text with a NUL")),
                CellValue::Text(t) => Content::Text(t.clone()),
                CellValue::Bool(b) => Content::Bool(*b),
                CellValue::Clear => Content::Clear,
            };
            let w = CellWrite {
                content,
                style: None,
            };
            plan.sheets.entry(i).or_default().writes.insert(at, w);
        }
        Edit::SetFormula {
            sheet,
            cell,
            formula,
        } => {
            let i = worksheet(&wb, sheet)?;
            let at = cell_of(cell)?;
            let text = formula
                .strip_prefix('=')
                .unwrap_or(formula)
                .trim()
                .to_owned();
            if text.is_empty() || text.len() > limits.max_formula_bytes {
                return Err(refused("an empty formula, or one over the formula limit"));
            }
            crate::formula::parse(&text, limits.max_formula_refs)
                .map_err(|e| refused(format!("a formula that can't be scanned: {e}")))?;
            let w = CellWrite {
                content: Content::Formula(text),
                style: None,
            };
            plan.sheets.entry(i).or_default().writes.insert(at, w);
        }
        Edit::InsertRows { sheet, at, n } | Edit::DeleteRows { sheet, at, n } => {
            let i = worksheet(&wb, sheet)?;
            span(*at, *n, MAX_ROW, "rows")?;
            let op = match edit {
                Edit::InsertRows { .. } => AxisOp::Insert { at: *at, n: *n },
                _ => AxisOp::Delete { at: *at, n: *n },
            };
            plan.sheets.insert(
                i,
                SheetPlan {
                    shift: Shift {
                        rows: vec![op],
                        cols: Vec::new(),
                    },
                    writes: BTreeMap::new(),
                },
            );
        }
        Edit::InsertCols { sheet, at, n } | Edit::DeleteCols { sheet, at, n } => {
            let i = worksheet(&wb, sheet)?;
            span(*at, *n, MAX_COL, "columns")?;
            let op = match edit {
                Edit::InsertCols { .. } => AxisOp::Insert { at: *at, n: *n },
                _ => AxisOp::Delete { at: *at, n: *n },
            };
            plan.sheets.insert(
                i,
                SheetPlan {
                    shift: Shift {
                        rows: Vec::new(),
                        cols: vec![op],
                    },
                    writes: BTreeMap::new(),
                },
            );
        }
        Edit::AddSheet { name } => {
            if !sheet_name_ok(name) {
                return Err(refused(format!(
                    "{name:?} isn't a sheet name the format allows"
                )));
            }
            if wb.sheet_by_name(name).is_some() {
                return Err(refused(format!("a sheet is already named {name}")));
            }
            if wb.sheets.len() >= limits.max_sheets {
                return Err(refused("the workbook is at the sheet limit"));
            }
            plan.new_sheets.push(NewSheet {
                name: name.clone(),
                xml: empty_sheet().into_bytes(),
            });
        }
        Edit::SetNumberFormat {
            sheet,
            range,
            format,
        } => {
            let i = worksheet(&wb, sheet)?;
            let area = Area::parse(&range.replace('$', ""))
                .ok_or_else(|| refused(format!("{range} isn't a range")))?;
            let cells = u64::from(area.last.row - area.first.row + 1) * u64::from(area.width());
            if cells > FORMAT_CELLS_MAX {
                return Err(refused(format!(
                    "{range} is {cells} cells, over the limit of {FORMAT_CELLS_MAX}"
                )));
            }
            if format.is_empty() || format.len() > 255 {
                return Err(refused("a number format is 1 to 255 bytes"));
            }
            let s = &wb.sheets[i];
            let styles_key = wb
                .styles_part
                .as_ref()
                .map(|p| name::key(p))
                .ok_or_else(|| refused("the workbook has no styles part"))?;
            let styles = std::str::from_utf8(pkg.content(&styles_key).unwrap_or_default())
                .map_err(|_| refused("the styles part isn't UTF-8"))?;
            // each cell's format now (the cell's, else its row's, else its column's, else 0)
            let mut now: BTreeMap<CellRef, u32> = BTreeMap::new();
            for r in area.first.row..=area.last.row {
                for c in area.first.col..=area.last.col {
                    let at = CellRef { row: r, col: c };
                    let st = s
                        .cell(at)
                        .and_then(|x| x.style)
                        .or_else(|| s.rows.iter().find(|x| x.index == r).and_then(|x| x.style))
                        .or_else(|| {
                            s.cols
                                .iter()
                                .find(|x| x.min <= c && c <= x.max)
                                .and_then(|x| x.style)
                        })
                        .unwrap_or(0);
                    now.insert(at, st);
                }
            }
            let used: BTreeSet<u32> = now.values().copied().collect();
            let (text, map) = number_format(styles, &used, format, limits)?;
            plan.styles = Some(text.into_bytes());
            let w = plan.sheets.entry(i).or_default();
            for (at, old) in now {
                w.writes.insert(
                    at,
                    CellWrite {
                        content: Content::Keep,
                        style: Some(Some(map[&old])),
                    },
                );
            }
        }
    }
    emit(&pkg, &wb, &plan).map_err(VerbError::Refused)
}

/// A read an agent makes ([`read_verb`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadVerb {
    /// `cells`: one cell or an A1 range (`B2`, `B2:D9`).
    Cells { sheet: String, range: String },
    /// `rows`: the rows `first..=last` (from 1).
    Rows {
        sheet: String,
        first: u32,
        last: u32,
    },
}

impl ReadVerb {
    /// The verb's name.
    pub fn name(&self) -> &'static str {
        match self {
            ReadVerb::Cells { .. } => "cells",
            ReadVerb::Rows { .. } => "rows",
        }
    }
}

/// The read verbs' names.
pub const READ_VERBS: [&str; 2] = ["cells", "rows"];

/// One cell as a read verb returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellRead {
    /// Where it is: `B5`.
    pub cell: String,
    /// The cell by keys: `@sheet:<sheetId>/row:<row key>/col:<column key>`.
    pub address: String,
    pub value: crate::model::Value,
    /// Its formula's text (without `=`), if it has one.
    pub formula: Option<String>,
    /// Its index into the cell formats, if it has one.
    pub style: Option<u32>,
    /// A formula cell's value is the result the file cached when an app last calculated it:
    /// this pack never recalculates. `false` for a cell with no formula, or a formula with no
    /// cached result.
    pub cached: bool,
    /// The cached result may be out of date: the file asks to be recalculated when it is
    /// opened (`calcPr fullCalcOnLoad`), as every write by this pack leaves it, so an input
    /// may have changed since the result was cached. Only a [`CellRead::cached`] value is
    /// stale.
    pub stale: bool,
}

/// One row as a read verb returns it: the cells of it the read covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRead {
    /// From 1.
    pub row: u32,
    /// The row's key.
    pub key: String,
    pub cells: Vec<CellRead>,
}

/// What a read verb returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadResult {
    /// The version read ([`version_of`]): what a verb made from this read names.
    pub version: String,
    pub sheet: String,
    /// The rows that hold cells the read covers, in order.
    pub rows: Vec<RowRead>,
}

impl ReadResult {
    /// How many cells it holds.
    pub fn cell_count(&self) -> usize {
        self.rows.iter().map(|r| r.cells.len()).sum()
    }
}

/// Read what `verb` names from `bytes` (any version: the result names the one it read), within
/// [`XlsxLimits::max_read_cells`].
pub fn read_verb(
    bytes: &[u8],
    verb: &ReadVerb,
    limits: &XlsxLimits,
) -> Result<ReadResult, VerbError> {
    let pkg = open_package(bytes, limits).map_err(VerbError::Unsupported)?;
    let wb = read_package(&pkg, limits).map_err(VerbError::Unsupported)?;
    let (sheet, area) = match verb {
        ReadVerb::Cells { sheet, range } => {
            let area = Area::parse(&range.replace('$', ""))
                .ok_or_else(|| refused(format!("{range} isn't a cell or a range")))?;
            (sheet, area)
        }
        ReadVerb::Rows { sheet, first, last } => {
            if *first == 0 || first > last || *last > MAX_ROW {
                return Err(refused(format!(
                    "rows {first} to {last} aren't on the sheet"
                )));
            }
            let area = Area {
                first: CellRef {
                    row: *first,
                    col: 1,
                },
                last: CellRef {
                    row: *last,
                    col: MAX_COL,
                },
            };
            (sheet, area)
        }
    };
    let s = &wb.sheets[worksheet(&wb, sheet)?];
    // the rows the area covers (rows are in order), and the cells of them it covers
    let from = s.rows.partition_point(|r| r.index < area.first.row);
    let to = s.rows.partition_point(|r| r.index <= area.last.row);
    let rows = &s.rows[from..to];
    let in_cols = |c: &crate::model::Cell| (area.first.col..=area.last.col).contains(&c.col);
    let count: u64 = rows
        .iter()
        .map(|r| r.cells.iter().filter(|c| in_cols(c)).count() as u64)
        .sum();
    let max = limits.max_read_cells;
    if count > max && !crate::mutant::active("xlsx_no_read_bound") {
        return Err(VerbError::OverReadLimit {
            verb: verb.name(),
            cells: count,
            max,
            narrower: "cells",
        });
    }
    let mut out = Vec::new();
    let recalc = wb.recalc_on_load && !crate::mutant::active("StaleMarkDropped");
    for r in rows {
        let cells: Vec<CellRead> = r
            .cells
            .iter()
            .filter(|c| in_cols(c))
            .map(|c| {
                let at = CellRef {
                    row: r.index,
                    col: c.col,
                };
                let cached = c.formula.is_some() && c.value != crate::model::Value::Empty;
                CellRead {
                    cell: at.to_string(),
                    address: format!(
                        "@sheet:{}/row:{}/col:{}",
                        s.sheet_id,
                        r.key,
                        s.col_key(c.col).map_or("?", |k| k.as_str())
                    ),
                    value: c.value.clone(),
                    formula: c.formula.as_ref().map(|f| f.text.clone()),
                    style: c.style,
                    cached,
                    stale: cached && recalc,
                }
            })
            .collect();
        if !cells.is_empty() {
            out.push(RowRead {
                row: r.index,
                key: r.key.to_string(),
                cells,
            });
        }
    }
    Ok(ReadResult {
        version: version_of(bytes),
        sheet: s.name.clone(),
        rows: out,
    })
}

/// A new worksheet part with no rows: what `sheet add` and the empty workbook
/// ([`crate::template`]) write.
pub(crate) fn empty_sheet() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{}\"><sheetData/></worksheet>",
        xml::R
    )
}

/// The styles part with the number format `code` (an existing one with that code, else a new
/// one past every custom id) and, for each cell format in `used`, a copy of it with that number
/// format, appended; and each used format's copy. Nothing is renumbered.
fn number_format(
    styles: &str,
    used: &BTreeSet<u32>,
    code: &str,
    limits: &XlsxLimits,
) -> Result<(String, BTreeMap<u32, u32>), VerbError> {
    let doc = xml::parse_xml(styles, &limits.package).map_err(|d| refused(d.to_string()))?;
    let root = doc.root_element();
    let prefix = xml::qname(styles, root)
        .strip_suffix("styleSheet")
        .unwrap_or("")
        .to_owned();
    let el = |n: &str| {
        root.children()
            .find(|c| c.is_element() && c.tag_name().name() == n)
    };
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    // the number format
    let mut id = None;
    let mut max_id = 163u32;
    if let Some(nf) = el("numFmts") {
        for f in nf.children().filter(|c| c.is_element()) {
            let fid = f
                .attribute("numFmtId")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
            max_id = max_id.max(fid);
            if f.attribute("formatCode") == Some(code) {
                id = Some(fid);
            }
        }
    }
    let id = match id {
        Some(i) => i,
        None => {
            let new = max_id + 1;
            let item = format!(
                "<{prefix}numFmt numFmtId=\"{new}\" formatCode=\"{}\"/>",
                escape_attr(code)
            );
            match el("numFmts") {
                Some(nf) => {
                    edits.push(append_child(styles, nf, &prefix, "numFmts", &item)?);
                    if let Some(c) = nf.attribute_node("count") {
                        let n = nf.children().filter(|c| c.is_element()).count() + 1;
                        edits.push((c.range_value(), n.to_string()));
                    }
                }
                None => {
                    let at = start_tag_end(styles, root.range().start);
                    edits.push((
                        at..at,
                        format!("<{prefix}numFmts count=\"1\">{item}</{prefix}numFmts>"),
                    ));
                }
            }
            new
        }
    };
    // the cell formats
    let xfs = el("cellXfs").ok_or_else(|| refused("the styles have no cell formats"))?;
    let list: Vec<roxmltree::Node<'_, '_>> = xfs
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "xf")
        .collect();
    let mut map = BTreeMap::new();
    let mut added = String::new();
    for (k, &u) in used.iter().enumerate() {
        let src = list
            .get(u as usize)
            .ok_or_else(|| refused(format!("cell format {u} isn't in the styles")))?;
        let t = &styles[src.range()];
        let tag_end = start_tag_end(t, 0);
        let tag = &t[..tag_end];
        let new_tag = crate::emit::set_attrs(
            tag,
            &format!("{prefix}xf"),
            &[("numFmtId", &id.to_string()), ("applyNumberFormat", "1")],
        );
        added.push_str(&new_tag);
        added.push_str(&t[tag_end..]);
        map.insert(u, (list.len() + k) as u32);
    }
    edits.push(append_child(styles, xfs, &prefix, "cellXfs", &added)?);
    if let Some(c) = xfs.attribute_node("count") {
        edits.push((c.range_value(), (list.len() + used.len()).to_string()));
    }
    Ok((xml::splice(styles, edits), map))
}

/// An edit that appends `item` inside `node` (an element named `local`), with its `count`
/// attribute left to the caller.
fn append_child(
    text: &str,
    node: roxmltree::Node<'_, '_>,
    prefix: &str,
    local: &str,
    item: &str,
) -> Result<(std::ops::Range<usize>, String), VerbError> {
    let r = node.range();
    let t = &text[r.clone()];
    if t.ends_with("/>") {
        let open = t.trim_end_matches("/>").trim_end();
        return Ok((r, format!("{open}>{item}</{prefix}{local}>")));
    }
    let close = r.start
        + t.rfind("</")
            .ok_or_else(|| refused("an element without its end"))?;
    Ok((close..close, item.to_owned()))
}
