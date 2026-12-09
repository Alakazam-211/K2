//! Table styles (`TABLESTYLE`), cell style maps (`CELLSTYLEMAP`) and table contents
//! (`TABLECONTENT`), with the content formats, cell styles and custom data they share.
//!
//! A table style before 2010 holds its three row styles (data, title, header) with their
//! borders; from 2010 it holds its table cell style, then its other cell styles, which are kept
//! whole ([`TableStyle::tail`]: the specification's layout of them doesn't hold from 2010). A
//! cell style map holds cell styles. A table content holds its columns, its rows of cells (each
//! with its contents: a value, a field or a block, and attributes), the fields its cells name,
//! the table's cell style, its merged cell ranges and its table style.
//!
//! A value the specification doesn't lay out, or from 2007 a text value (in a cell's content or
//! in custom data), is where a table content's read stops: the rest of the object is kept whole
//! ([`TableContent::tail`], with the type it stopped at: [`TableContent::stopped_at`]).
//!
//! From the specification's sections on these objects, on the content format, the cell style,
//! the custom data collection, the cell content geometry and the value, as facts; our own code.

use crate::bits::Colour;
use crate::error::{DwgError, BAD_VALUE};
use crate::field::{value, Value};
use crate::frame::{object_common, Obj, ObjCommon, Ver};
use crate::mutant;
use crate::raw::{tail, Tail};

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

fn bad(why: impl Into<String>, at: usize) -> DwgError {
    DwgError::new(BAD_VALUE, why, NEXT).at(at)
}

/// Why a read inside a table content ended early: a refusal, or a value of a type the
/// specification doesn't lay out (the read stops there, the rest kept whole).
enum Halt {
    Refused(DwgError),
    At(u32),
}

impl From<DwgError> for Halt {
    fn from(e: DwgError) -> Self {
        Halt::Refused(e)
    }
}

/// A count, refused before anything is allocated when the object can't hold that many items
/// of at least `min_bits` each.
fn count(o: &Obj<'_>, n: u32, min_bits: usize) -> Result<usize, DwgError> {
    let n = n as usize;
    if n.saturating_mul(min_bits) > o.d.left() + o.strings_left() {
        return Err(bad("more items than the object holds", o.d.pos() / 8));
    }
    Ok(n)
}

/// A content format: how a cell's content is shown.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ContentFormat {
    /// Which properties it overrides (the cell style's flags share these bits).
    pub overrides: u32,
    pub flags: u32,
    pub data_type: u32,
    pub unit_type: u32,
    pub format: String,
    pub rotation: f64,
    pub block_scale: f64,
    /// 1 (top left) to 9 (bottom right).
    pub alignment: u32,
    pub colour: Colour,
    pub text_style: Option<u64>,
    pub text_height: f64,
}

fn content_format(o: &mut Obj<'_>) -> Result<ContentFormat, DwgError> {
    Ok(ContentFormat {
        overrides: o.d.bl()?,
        flags: o.d.bl()?,
        data_type: o.d.bl()?,
        unit_type: o.d.bl()?,
        format: o.tv()?,
        rotation: o.d.bd()?,
        block_scale: o.d.bd()?,
        alignment: o.d.bl()?,
        colour: o.cmc()?,
        text_style: o.h()?,
        text_height: o.d.bd()?,
    })
}

/// One border of a cell style: which edges it is for, and its line when the edges are named.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Border {
    /// Top 1, right 2, bottom 4, left 8, inside vertical 16, inside horizontal 32.
    pub edges: u32,
    pub line: Option<BorderLine>,
}

/// A border's line.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BorderLine {
    pub overrides: u32,
    /// Single 1, double 2.
    pub kind: u32,
    pub colour: Colour,
    pub weight: u32,
    pub linetype: Option<u64>,
    pub invisible: bool,
    pub double_spacing: f64,
}

/// What a cell style holds when it has data.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CellStyleData {
    pub overrides: u32,
    pub merge: u32,
    pub background: Colour,
    /// Flow 1, stacked horizontal 2, stacked vertical 4.
    pub layout: u32,
    pub content: ContentFormat,
    /// Vertical, horizontal, bottom and right margins, then the horizontal and vertical
    /// spacing, when the style overrides them.
    pub margins: Option<[f64; 6]>,
    pub borders: Vec<Border>,
}

/// A cell style: its type (cell 1, row 2, column 3, formatted table data 4, table 5), and its
/// data when it has some.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CellStyle {
    pub kind: u32,
    pub data: Option<CellStyleData>,
}

fn cell_style(o: &mut Obj<'_>) -> Result<CellStyle, DwgError> {
    let kind = o.d.bl()?;
    if o.d.bs()? == 0 {
        return Ok(CellStyle { kind, data: None });
    }
    let overrides = o.d.bl()?;
    let merge = o.d.bl()?;
    let background = o.cmc()?;
    let layout = o.d.bl()?;
    let content = content_format(o)?;
    let margin_flags = o.d.bs()?;
    let margins = if margin_flags & 1 != 0 || mutant::active("CellStyleMarginsAlways") {
        let mut m = [0.0; 6];
        for v in &mut m {
            *v = o.d.bd()?;
        }
        Some(m)
    } else {
        None
    };
    let n = o.d.bl()?;
    // a border takes 2 bits at least (its edges)
    let n = count(o, n, 2)?;
    let mut borders = Vec::with_capacity(n);
    for _ in 0..n {
        let edges = o.d.bl()?;
        let line = if edges != 0 {
            Some(BorderLine {
                overrides: o.d.bl()?,
                kind: o.d.bl()?,
                colour: o.cmc()?,
                weight: o.d.bl()?,
                linetype: o.h()?,
                invisible: o.d.bl()? == 1,
                double_spacing: o.d.bd()?,
            })
        } else {
            None
        };
        borders.push(Border { edges, line });
    }
    Ok(CellStyle {
        kind,
        data: Some(CellStyleData {
            overrides,
            merge,
            background,
            layout,
            content,
            margins,
            borders,
        }),
    })
}

/// A cell style with its id (title 1, header 2, data 3, table 4; custom styles from 101), its
/// class (data 1, label 2) and its name.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct NamedCellStyle {
    pub style: CellStyle,
    pub id: u32,
    pub class: u32,
    pub name: String,
}

fn named_cell_style(o: &mut Obj<'_>) -> Result<NamedCellStyle, DwgError> {
    Ok(NamedCellStyle {
        style: cell_style(o)?,
        id: o.d.bl()?,
        class: o.d.bl()?,
        name: o.tv()?,
    })
}

/// `n` named cell styles, after their count.
fn named_cell_styles(o: &mut Obj<'_>) -> Result<Vec<NamedCellStyle>, DwgError> {
    let n = o.d.bl()?;
    // a named style takes 10 bits at least: its type, its data flag, its id and class
    let n = count(o, n, 10)?;
    (0..n).map(|_| named_cell_style(o)).collect()
}

/// One border of a row style (before 2010).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RowBorder {
    pub weight: u16,
    pub visible: bool,
    pub colour: Colour,
}

/// A row style of a table style (before 2010): data, title or header.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RowStyle {
    pub text_style: Option<u64>,
    pub text_height: f64,
    /// 1 (top left) to 9 (bottom right).
    pub alignment: u16,
    pub text_colour: Colour,
    pub fill_colour: Colour,
    pub background: bool,
    /// Top, horizontal inside, bottom, left, vertical inside, right.
    pub borders: Vec<RowBorder>,
}

/// A table style: before 2010 its own settings and three row styles; from 2010 its description,
/// its table cell style and how many other cell styles it holds, those kept whole.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TableStyle {
    pub common: ObjCommon,
    pub description: String,
    /// Before 2010: flow direction (0 down, 1 up), flags, horizontal and vertical cell margins,
    /// title and header suppressed.
    pub flow: u16,
    pub flags: u16,
    pub margins: [f64; 2],
    pub suppress_title: bool,
    pub suppress_header: bool,
    /// Before 2010: data, title and header row styles.
    pub rows: Vec<RowStyle>,
    /// From 2010: a handle the specification leaves unnamed (a hard owner).
    pub owned: Option<u64>,
    /// From 2010: the table cell style.
    pub table: Option<NamedCellStyle>,
    /// From 2010: how many other cell styles it holds (data, title, header).
    pub style_count: u32,
    /// From 2010: the other cell styles, kept whole (the specification's layout of them
    /// doesn't hold: see [`table_style`]).
    pub tail: Option<Tail>,
}

/// Reads a table style.
pub fn table_style(o: &mut Obj<'_>) -> Result<TableStyle, DwgError> {
    let common = object_common(o)?;
    let mut t = TableStyle {
        common,
        description: String::new(),
        flow: 0,
        flags: 0,
        margins: [0.0; 2],
        suppress_title: false,
        suppress_header: false,
        rows: Vec::new(),
        owned: None,
        table: None,
        style_count: 0,
        tail: None,
    };
    if o.ver >= Ver::R2010 {
        // a byte the specification leaves unnamed
        if !mutant::active("TableStyleUnknownByteSkipped") {
            o.d.rc()?;
        }
        t.description = o.tv()?;
        // two longs the specification leaves unnamed
        o.d.bl()?;
        o.d.bl()?;
        t.owned = o.h()?;
        t.table = Some(named_cell_style(o)?);
        t.style_count = o.d.bl()?;
        if mutant::active("TableStyleStylesRead") {
            let n = count(o, t.style_count, 10)?;
            for _ in 0..n {
                named_cell_style(o)?;
            }
        } else {
            // the other cell styles, as the specification lays them out (a cell style, its id,
            // class and name, for each), don't hold from 2010: every table style met has the
            // table cell style, its id, class and name and the count in range, and then a data
            // flag outside the two the specification gives and fields out of range; so the read
            // stops after the count and the rest is kept whole, never read as fields
            t.tail = Some(tail(o)?);
            return Ok(t);
        }
    } else {
        t.description = o.tv()?;
        t.flow = o.d.bs()?;
        t.flags = o.d.bs()?;
        t.margins = [o.d.bd()?, o.d.bd()?];
        t.suppress_title = o.d.b()?;
        t.suppress_header = o.d.b()?;
        let edges = if mutant::active("TableStyleRowBordersFive") {
            5
        } else {
            6
        };
        for _ in 0..3 {
            let text_style = o.h()?;
            let text_height = o.d.bd()?;
            let alignment = o.d.bs()?;
            let text_colour = o.cmc()?;
            let fill_colour = o.cmc()?;
            let background = o.d.b()?;
            let mut borders = Vec::with_capacity(6);
            for _ in 0..edges {
                borders.push(RowBorder {
                    weight: o.d.bs()?,
                    visible: o.d.b()?,
                    colour: o.cmc()?,
                });
            }
            t.rows.push(RowStyle {
                text_style,
                text_height,
                alignment,
                text_colour,
                fill_colour,
                background,
                borders,
            });
        }
    }
    o.finish()?;
    Ok(t)
}

/// A cell style map: its cell styles.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CellStyleMap {
    pub common: ObjCommon,
    pub styles: Vec<NamedCellStyle>,
}

/// Reads a cell style map.
pub fn cell_style_map(o: &mut Obj<'_>) -> Result<CellStyleMap, DwgError> {
    let common = object_common(o)?;
    let styles = named_cell_styles(o)?;
    o.finish()?;
    Ok(CellStyleMap { common, styles })
}

/// Custom data: a 32-bit integer, then items by name.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CustomData {
    pub int: u32,
    pub items: Vec<(String, Value)>,
}

fn custom_data(o: &mut Obj<'_>) -> Result<CustomData, Halt> {
    let int = o.d.bl()?;
    let n = o.d.bl()?;
    // an item takes 10 bits at least (a name and a value's type)
    let n = count(o, n, 10)?;
    let mut items = Vec::with_capacity(n);
    for _ in 0..n {
        let name = o.tv()?;
        items.push((name, value(o)?.map_err(Halt::At)?));
    }
    Ok(CustomData { int, items })
}

/// A column of a table content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Column {
    pub name: String,
    pub custom: CustomData,
    /// Its cell style's overrides.
    pub style: CellStyle,
    /// The table style's cell style it is based on (0: none).
    pub style_id: u32,
    pub width: f64,
}

/// What a cell's content is.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Content {
    /// A type the specification names no data for (0, unknown).
    None(u32),
    Value(Value),
    /// A field, by handle.
    Field(Option<u64>),
    /// A block record, by handle.
    Block(Option<u64>),
}

/// One content of a cell: what it is, its attributes (definition, value, index) and its
/// content format overrides.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CellContent {
    pub content: Content,
    pub attributes: Vec<(Option<u64>, String, u32)>,
    pub format: Option<ContentFormat>,
}

/// A cell's linked data: its data link, row and column counts.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Linked {
    pub link: Option<u64>,
    pub rows: u32,
    pub columns: u32,
}

/// A cell content's geometry: the distances to its top left and center, the content's width
/// and height, and its own width and height.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ContentGeometry {
    pub top_left: [f64; 3],
    pub center: [f64; 3],
    pub content_width: f64,
    pub content_height: f64,
    pub width: f64,
    pub height: f64,
    pub flags: u32,
}

/// A cell of a table content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Cell {
    /// Content locked 1, read-only 2, linked 4, modified after an update 8; the same for its
    /// format at 16, 32 and 64.
    pub state: u32,
    pub tooltip: String,
    pub custom: CustomData,
    pub linked: Option<Linked>,
    pub contents: Vec<CellContent>,
    pub style: CellStyle,
    pub style_id: u32,
    /// When present: its content geometry, if it has one.
    pub geometry: Option<Option<ContentGeometry>>,
}

/// A row of a table content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Row {
    pub cells: Vec<Cell>,
    pub custom: CustomData,
    pub style: CellStyle,
    pub style_id: u32,
    pub height: f64,
}

/// A table content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TableContent {
    pub common: ObjCommon,
    pub name: String,
    pub description: String,
    pub columns: Vec<Column>,
    /// Its rows, up to where the read stopped.
    pub rows: Vec<Row>,
    /// The fields its cells name, by handle.
    pub fields: Vec<Option<u64>>,
    /// The table's cell style overrides.
    pub style: Option<CellStyle>,
    /// Merged cell ranges: top row, left column, bottom row, right column.
    pub merged: Vec<[u32; 4]>,
    pub table_style: Option<u64>,
    /// From where the read stopped, kept whole (`None` when everything was read).
    pub tail: Option<Tail>,
    /// The data type of the value the read stopped at (`None` when everything was read).
    pub stopped_at: Option<u32>,
}

fn column(o: &mut Obj<'_>) -> Result<Column, Halt> {
    Ok(Column {
        name: o.tv()?,
        custom: custom_data(o)?,
        style: cell_style(o)?,
        style_id: o.d.bl()?,
        width: o.d.bd()?,
    })
}

fn cell(o: &mut Obj<'_>) -> Result<Cell, Halt> {
    let state = o.d.bl()?;
    let tooltip = o.tv()?;
    let custom = custom_data(o)?;
    let linked = if o.d.bl()? != 0 {
        let link = o.h()?;
        let rows = o.d.bl()?;
        let columns = o.d.bl()?;
        // a long the specification leaves unnamed
        o.d.bl()?;
        Some(Linked {
            link,
            rows,
            columns,
        })
    } else {
        None
    };
    let n = o.d.bl()?;
    // a content takes 6 bits at least: its type, its attribute count, its overrides flag
    let n = count(o, n, 6)?;
    let mut contents = Vec::with_capacity(n);
    for _ in 0..n {
        let ty = o.d.bl()?;
        let content = match ty {
            1 => Content::Value(value(o)?.map_err(Halt::At)?),
            2 => Content::Field(o.h()?),
            4 => Content::Block(o.h()?),
            t => Content::None(t),
        };
        let k = o.d.bl()?;
        // an attribute takes 4 bits at least in the data (a text and an index)
        let k = count(o, k, 4)?;
        let mut attributes = Vec::with_capacity(k);
        for _ in 0..k {
            attributes.push((o.h()?, o.tv()?, o.d.bl()?));
        }
        let format = if o.d.bs()? != 0 {
            Some(content_format(o)?)
        } else {
            None
        };
        contents.push(CellContent {
            content,
            attributes,
            format,
        });
    }
    let style = cell_style(o)?;
    let style_id = o.d.bl()?;
    let geometry = if o.d.bl()? != 0 {
        // a long and two reals the specification leaves unnamed
        o.d.bl()?;
        o.d.bd()?;
        o.d.bd()?;
        let flags = o.d.bl()?;
        // a handle the specification leaves unnamed
        o.h()?;
        Some(if flags != 0 {
            Some(ContentGeometry {
                top_left: o.d.bd3()?,
                center: o.d.bd3()?,
                content_width: o.d.bd()?,
                content_height: o.d.bd()?,
                width: o.d.bd()?,
                height: o.d.bd()?,
                flags: o.d.bl()?,
            })
        } else {
            None
        })
    } else {
        None
    };
    Ok(Cell {
        state,
        tooltip,
        custom,
        linked,
        contents,
        style,
        style_id,
        geometry,
    })
}

fn row(o: &mut Obj<'_>) -> Result<Row, Halt> {
    let n = o.d.bl()?;
    // a cell takes 20 bits at least
    let n = count(o, n, 20)?;
    let mut cells = Vec::with_capacity(n);
    for _ in 0..n {
        cells.push(cell(o)?);
    }
    Ok(Row {
        cells,
        custom: custom_data(o)?,
        style: cell_style(o)?,
        style_id: o.d.bl()?,
        height: o.d.bd()?,
    })
}

fn content_rest(o: &mut Obj<'_>, t: &mut TableContent) -> Result<(), Halt> {
    let n = o.d.bl()?;
    // a column takes 12 bits at least
    let n = count(o, n, 12)?;
    for _ in 0..n {
        let c = column(o)?;
        t.columns.push(c);
    }
    let n = o.d.bl()?;
    // a row takes 14 bits at least
    let n = count(o, n, 14)?;
    for _ in 0..n {
        let r = row(o)?;
        t.rows.push(r);
    }
    let n = o.d.bl()?;
    if (n as usize).saturating_mul(8) > o.hs.left() {
        return Err(bad(
            "more field handles than the handle stream holds",
            o.hs.pos() / 8,
        )
        .into());
    }
    for _ in 0..n {
        t.fields.push(o.h()?);
    }
    t.style = Some(cell_style(o)?);
    let n = o.d.bl()?;
    // a range takes 8 bits at least
    let n = count(o, n, 8)?;
    for _ in 0..n {
        let r = [o.d.bl()?, o.d.bl()?, o.d.bl()?, o.d.bl()?];
        if !mutant::active("TableContentMergedSkipped") {
            t.merged.push(r);
        }
    }
    t.table_style = o.h()?;
    Ok(())
}

/// Reads a table content.
pub fn table_content(o: &mut Obj<'_>) -> Result<TableContent, DwgError> {
    let common = object_common(o)?;
    let mut t = TableContent {
        common,
        name: o.tv()?,
        description: o.tv()?,
        columns: Vec::new(),
        rows: Vec::new(),
        fields: Vec::new(),
        style: None,
        merged: Vec::new(),
        table_style: None,
        tail: None,
        stopped_at: None,
    };
    match content_rest(o, &mut t) {
        Ok(()) => o.finish()?,
        Err(Halt::Refused(e)) => return Err(e),
        Err(Halt::At(ty)) => {
            t.stopped_at = Some(ty);
            t.tail = Some(tail(o)?);
        }
    }
    Ok(t)
}
