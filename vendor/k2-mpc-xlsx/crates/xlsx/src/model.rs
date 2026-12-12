//! The read model of one workbook version: sheets in order, rows and columns with keys, cells
//! with their value, type, style index and formula, the shared strings resolved, merged
//! ranges, tables and defined names. [`crate::read()`] builds it.
//!
//! Byte ranges ([`Row::range`], [`Cell::range`]) point into the sheet part's text, for the
//! merge slice's splicing: a row is the unit an outside save is merged by, and an untouched
//! row keeps its bytes.

use std::ops::Range;

use crate::addr::{Area, CellRef};
use crate::formula::{Endpoint, Parsed, Reference, SheetRef};
use crate::keys::{Axis, AxisKey, SheetKey};

/// One workbook version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workbook {
    /// The workbook part (`xl/workbook.xml`), as named in the package.
    pub part: String,
    /// In the workbook's order (its tabs, left to right).
    pub sheets: Vec<Sheet>,
    /// Defined names, in the file's order.
    pub names: Vec<DefinedName>,
    /// Every table, in sheet order, then each sheet's `tableParts` order.
    pub tables: Vec<Table>,
    /// The shared string table, resolved to text (rich text runs joined, phonetic runs left out,
    /// `_xHHHH_` escapes undone).
    pub shared_strings: Vec<String>,
    /// How many cell formats (`cellXfs`) the styles part has; `None` without a styles part.
    /// Styles are carried opaque: a cell holds an index, never a style.
    pub cell_formats: Option<u32>,
    /// `workbookPr date1904`.
    pub date1904: bool,
    /// `calcPr fullCalcOnLoad`: the file asks to be recalculated when it is opened, so its
    /// formulas' cached results may be out of date. Every write by this pack sets it
    /// ([`crate::emit`]); this pack never recalculates.
    pub recalc_on_load: bool,
    /// The shared strings part, if any.
    pub shared_strings_part: Option<String>,
    /// The styles part, if any.
    pub styles_part: Option<String>,
}

/// A sheet's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SheetKind {
    /// Cells.
    Worksheet,
    /// A chart on its own tab: no cells.
    Chartsheet,
    /// A legacy dialog sheet: carried, no cells read.
    Dialogsheet,
}

impl SheetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SheetKind::Worksheet => "worksheet",
            SheetKind::Chartsheet => "chartsheet",
            SheetKind::Dialogsheet => "dialogsheet",
        }
    }
}

/// A sheet's `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    Visible,
    Hidden,
    VeryHidden,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Visible => "visible",
            Visibility::Hidden => "hidden",
            Visibility::VeryHidden => "veryHidden",
        }
    }
}

/// One sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    /// `s<sheetId>` ([`crate::keys`]).
    pub key: SheetKey,
    pub sheet_id: u32,
    pub name: String,
    pub state: Visibility,
    pub kind: SheetKind,
    /// The sheet's part, as named in the package.
    pub part: String,
    /// The workbook relationship that names the part.
    pub rel_id: String,
    /// Rows in order, each with its cells. Empty for a chart or dialog sheet.
    pub rows: Vec<Row>,
    /// Column formats (`cols/col`), in order.
    pub cols: Vec<ColSpec>,
    /// Merged ranges, in the file's order.
    pub merges: Vec<Area>,
    /// The `dimension` element's `ref`, as written (derived data: not keyed).
    pub dimension: Option<String>,
    /// Indexes into [`Workbook::tables`].
    pub tables: Vec<usize>,
    /// The row keys ([`crate::keys`]).
    pub row_axis: Axis,
    /// The column keys.
    pub col_axis: Axis,
    /// Its drawing (pictures, charts, shapes on its cells), when it has one.
    pub drawing: Option<crate::drawing::Drawing>,
    /// Its comments, when it has any.
    pub notes: Option<crate::notes::Notes>,
    /// Its manual page breaks.
    pub breaks: crate::pagebreak::Breaks,
}

impl Sheet {
    /// The key of the column at `col`, if keyed (every column holding a cell is).
    pub fn col_key(&self, col: u32) -> Option<&AxisKey> {
        self.col_axis.key_at(col)
    }

    /// The key of the row at `row`, if keyed (every written row is).
    pub fn row_key(&self, row: u32) -> Option<&AxisKey> {
        self.row_axis.key_at(row)
    }

    /// The cell at a position, if the sheet writes one.
    pub fn cell(&self, at: CellRef) -> Option<&Cell> {
        let r = self.rows.binary_search_by_key(&at.row, |r| r.index).ok()?;
        let row = &self.rows[r];
        let c = row.cells.binary_search_by_key(&at.col, |c| c.col).ok()?;
        Some(&row.cells[c])
    }

    /// How many cells the sheet writes.
    pub fn cell_count(&self) -> usize {
        self.rows.iter().map(|r| r.cells.len()).sum()
    }
}

/// A column format: `min` to `max` (from 1), with its style and width as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColSpec {
    pub min: u32,
    pub max: u32,
    /// The `style` index, carried opaque.
    pub style: Option<u32>,
    /// `width`, as written.
    pub width: Option<String>,
    pub hidden: bool,
}

/// One row the sheet writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// From 1.
    pub index: u32,
    /// The row's key ([`crate::keys`]).
    pub key: AxisKey,
    /// The row's `s` (with `customFormat`), carried opaque.
    pub style: Option<u32>,
    /// `ht`, as written.
    pub height: Option<String>,
    pub hidden: bool,
    /// The `row` element's bytes in the sheet part.
    pub range: Range<usize>,
    /// Cells left to right.
    pub cells: Vec<Cell>,
}

/// One cell (a `c` element).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The column, from 1.
    pub col: u32,
    /// The `s` index into the cell formats, carried opaque.
    pub style: Option<u32>,
    /// The value (for a formula: its cached result).
    pub value: Value,
    pub formula: Option<Formula>,
    /// The `c` element's bytes in the sheet part.
    pub range: Range<usize>,
}

/// Where a cell's text came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextSource {
    /// The shared string table, at this index (`t="s"`).
    Shared(u32),
    /// An inline string (`t="inlineStr"`).
    Inline,
    /// A formula's string result (`t="str"`).
    Formula,
}

/// A cell's value, by its type (`t`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// No value (a styled cell, or a formula with no cached result).
    Empty,
    /// A number, as written (`t="n"`, the default).
    Number(String),
    /// Text, resolved.
    Text { text: String, source: TextSource },
    /// `t="b"`.
    Bool(bool),
    /// An error, as written (`t="e"`: `#DIV/0!`).
    Error(String),
    /// An ISO 8601 date, as written (`t="d"`).
    Date(String),
}

impl Value {
    /// The type word (`n`, `s`, `b`, `e`, `d`, or empty).
    pub fn type_word(&self) -> &'static str {
        match self {
            Value::Empty => "",
            Value::Number(_) => "n",
            Value::Text { .. } => "s",
            Value::Bool(_) => "b",
            Value::Error(_) => "e",
            Value::Date(_) => "d",
        }
    }
}

/// A formula's type (`f t`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormulaKind {
    /// One cell's own formula.
    Normal,
    /// A member of a shared formula group (`si`): the group's first cell (`master`, with the
    /// group's `ref`) writes the text, the others take it shifted.
    Shared {
        si: u32,
        master: bool,
        range: Option<Area>,
    },
    /// An array formula over `range`, written in its first cell.
    Array { range: Area },
    /// A what-if data table (`t="dataTable"`): no formula text of its own; its attributes are
    /// carried by the part's bytes.
    DataTable,
}

/// A cell's formula: its A1 text, its references, and its R1C1 normal form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formula {
    pub kind: FormulaKind,
    /// The A1 text without `=`: as written, or for a shared group's member the group's text
    /// shifted to this cell. Empty for a data table.
    pub text: String,
    /// The references in [`Formula::text`].
    pub refs: Vec<Reference>,
    /// The R1C1 normal form ([`crate::formula::r1c1`]) at this cell.
    pub r1c1: String,
}

impl Formula {
    pub(crate) fn of(kind: FormulaKind, text: String, parsed: Parsed, host: CellRef) -> Formula {
        let r1c1 = crate::formula::r1c1(&text, &parsed, host);
        Formula {
            kind,
            text,
            refs: parsed.refs,
            r1c1,
        }
    }
}

/// A table (a `table` part).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// `id`, unique in the workbook.
    pub id: u32,
    pub name: String,
    pub display_name: String,
    /// The index of its sheet in [`Workbook::sheets`].
    pub sheet: usize,
    /// `ref`.
    pub area: Area,
    /// `tableColumns`, left to right.
    pub columns: Vec<TableColumn>,
    /// `headerRowCount` (default 1).
    pub header_rows: u32,
    /// `totalsRowCount` (default 0).
    pub totals_rows: u32,
    /// The table's part, as named in the package.
    pub part: String,
}

/// One table column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumn {
    pub id: u32,
    pub name: String,
}

/// A defined name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinedName {
    pub name: String,
    /// `localSheetId`: the index of the sheet it is scoped to, or `None` for the workbook.
    pub scope: Option<usize>,
    pub hidden: bool,
    /// What it refers to, as written (A1, without `=`).
    pub text: String,
    /// The references in [`DefinedName::text`].
    pub refs: Vec<Reference>,
    /// The R1C1 normal form, relative to `A1` (a name's relative parts are relative to the
    /// cell it is used in; the file writes them relative to `A1`).
    pub r1c1: String,
}

/// A reference's corner as keys: the row key and the column key of its position in the sheet
/// it points into, and its `$` flags.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyedEndpoint {
    pub row: Option<(AxisKey, bool)>,
    pub col: Option<(AxisKey, bool)>,
}

/// A reference as keys ([`Workbook::keyed`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyedRef {
    /// The sheet it points into.
    pub sheet: SheetKey,
    pub first: KeyedEndpoint,
    pub last: KeyedEndpoint,
}

impl Workbook {
    /// The sheet a reference points into, from the sheet `host` (an index into
    /// [`Workbook::sheets`]; `None` for a defined name): its own sheet, or one named by its
    /// prefix (names compare as the format does, ignoring case). `None` for a
    /// three-dimensional or external reference, a name with no sheet, or a sheet that isn't
    /// there.
    pub fn target_sheet(&self, r: &Reference, host: Option<usize>) -> Option<usize> {
        match &r.sheet {
            SheetRef::Here => host,
            SheetRef::Sheet(name) => self.sheet_by_name(name),
            SheetRef::Sheets(..) | SheetRef::External { .. } => None,
        }
    }

    /// A sheet's index by name, ignoring case.
    pub fn sheet_by_name(&self, name: &str) -> Option<usize> {
        let want = name.to_lowercase();
        self.sheets
            .iter()
            .position(|s| s.name.to_lowercase() == want)
    }

    /// A reference as keys, from the sheet `host` (see [`Workbook::target_sheet`]). Every
    /// reference into a sheet of this workbook has one ([`crate::keys`]).
    pub fn keyed(&self, r: &Reference, host: Option<usize>) -> Option<KeyedRef> {
        let s = &self.sheets[self.target_sheet(r, host)?];
        let corner = |e: &Endpoint| -> Option<KeyedEndpoint> {
            Some(KeyedEndpoint {
                row: match e.row {
                    Some(c) => Some((s.row_axis.key_at(c.index)?.clone(), c.abs)),
                    None => None,
                },
                col: match e.col {
                    Some(c) => Some((s.col_axis.key_at(c.index)?.clone(), c.abs)),
                    None => None,
                },
            })
        };
        Some(KeyedRef {
            sheet: s.key.clone(),
            first: corner(&r.first)?,
            last: corner(&r.last)?,
        })
    }
}

impl Row {
    /// The row's content in a normal form, independent of where the row is: for each cell, its
    /// column, its value's type and text, its formula's R1C1 form (not its A1 text), and its
    /// style index; then the row's own style, height and hidden flag. Two rows with the same
    /// form hold the same thing, so a row moved down by an insert above keeps its form. The
    /// structure index digests it, and the merge slice aligns rows on it.
    pub fn normal_form(&self) -> Vec<u8> {
        fn field(out: &mut Vec<u8>, b: &[u8]) {
            out.extend_from_slice(&(b.len() as u64).to_le_bytes());
            out.extend_from_slice(b);
        }
        let mut out = Vec::with_capacity(32 * self.cells.len() + 16);
        for c in &self.cells {
            field(&mut out, &c.col.to_le_bytes());
            field(&mut out, c.value.type_word().as_bytes());
            let v: &[u8] = match &c.value {
                Value::Empty => b"",
                Value::Number(s) | Value::Error(s) | Value::Date(s) => s.as_bytes(),
                Value::Text { text, .. } => text.as_bytes(),
                Value::Bool(true) => b"1",
                Value::Bool(false) => b"0",
            };
            field(&mut out, v);
            match &c.formula {
                Some(f) => {
                    let kind: &[u8] = match f.kind {
                        FormulaKind::Normal => b"f",
                        FormulaKind::Shared { .. } => b"f",
                        FormulaKind::Array { .. } => b"a",
                        FormulaKind::DataTable => b"t",
                    };
                    field(&mut out, kind);
                    field(&mut out, f.r1c1.as_bytes());
                }
                None => field(&mut out, b"-"),
            }
            field(&mut out, &c.style.map_or(u64::MAX, u64::from).to_le_bytes());
        }
        field(&mut out, b"row");
        field(
            &mut out,
            &self.style.map_or(u64::MAX, u64::from).to_le_bytes(),
        );
        field(&mut out, self.height.as_deref().unwrap_or("").as_bytes());
        field(&mut out, &[u8::from(self.hidden)]);
        out
    }
}
