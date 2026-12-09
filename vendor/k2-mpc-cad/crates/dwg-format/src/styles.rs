//! Smaller objects with their fields: dictionary variables (`DICTIONARYVAR`), groups
//! (`GROUP`), multileader styles (`MLEADERSTYLE`), multiline styles (`MLINESTYLE`), image
//! definition reactors (`IMAGEDEF_REACTOR`), raster variables (`RASTERVARIABLES`) and table
//! geometries (`TABLEGEOMETRY`).
//!
//! From the specification's sections on these objects, as facts; our own code. Where the
//! public samples disagree with it, the samples, and the code says so at each place.

use crate::bits::Colour;
use crate::error::{DwgError, BAD_VALUE};
use crate::frame::{object_common, Obj, ObjCommon, Ver};
use crate::mutant;
use crate::raw::{tail, Tail};

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

fn bad(why: impl Into<String>, at: usize) -> DwgError {
    DwgError::new(BAD_VALUE, why, NEXT).at(at)
}

/// A dictionary variable: an integer and a text.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DictionaryVar {
    pub common: ObjCommon,
    pub int: u8,
    pub text: String,
}

/// Reads a dictionary variable.
pub fn dictionary_var(o: &mut Obj<'_>) -> Result<DictionaryVar, DwgError> {
    let common = object_common(o)?;
    let int = o.d.rc()?;
    // the specification gives the text's type as `BS`; the samples' variables end at their
    // data's end only as a `TV`
    let text = if mutant::active("DictVarTextAsShort") {
        o.d.bs()?.to_string()
    } else {
        o.tv()?
    };
    o.finish()?;
    Ok(DictionaryVar { common, int, text })
}

/// A group: its name, its flags and its entities, by handle.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Group {
    pub common: ObjCommon,
    pub name: String,
    pub unnamed: u16,
    pub selectable: u16,
    pub entities: Vec<Option<u64>>,
}

/// Reads a group.
pub fn group(o: &mut Obj<'_>) -> Result<Group, DwgError> {
    let common = object_common(o)?;
    let name = o.tv()?;
    let unnamed = o.d.bs()?;
    let selectable = if mutant::active("GroupSelectableSkipped") {
        0
    } else {
        o.d.bs()?
    };
    let n = o.d.bl()? as usize;
    o.finish()?;
    if n.saturating_mul(8) > o.hs.left() {
        return Err(bad(
            "more group entries than the handle stream holds",
            o.hs.pos() / 8,
        ));
    }
    let entities = (0..n).map(|_| o.h()).collect::<Result<_, _>>()?;
    Ok(Group {
        common,
        name,
        unnamed,
        selectable,
        entities,
    })
}

/// A multileader style: its fields in the specification's order, and its linetype, arrowhead
/// block, text style and content block, by handle.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MleaderStyle {
    pub common: ObjCommon,
    /// 2010 and later.
    pub version: Option<u16>,
    pub content_type: u16,
    pub draw_mleader_order: u16,
    pub draw_leader_order: u16,
    pub max_points: u32,
    pub first_angle: f64,
    pub second_angle: f64,
    pub leader_type: u16,
    pub line_colour: Colour,
    pub line_type: Option<u64>,
    pub line_weight: u32,
    pub landing: bool,
    pub landing_gap: f64,
    pub dogleg: bool,
    pub landing_distance: f64,
    pub description: String,
    pub arrow_block: Option<u64>,
    pub arrow_size: f64,
    pub text_default: String,
    pub text_style: Option<u64>,
    pub left_attachment: u16,
    pub right_attachment: u16,
    pub text_angle_type: Option<u16>,
    pub text_alignment: u16,
    pub text_colour: Colour,
    pub text_height: f64,
    pub text_frame: bool,
    pub text_align_left: Option<bool>,
    pub align_space: f64,
    pub block: Option<u64>,
    pub block_colour: Colour,
    pub block_scale: [f64; 3],
    pub block_scale_enabled: bool,
    pub block_rotation: f64,
    pub block_rotation_enabled: bool,
    pub block_connection: u16,
    pub scale: f64,
    pub changed: bool,
    pub annotative: bool,
    pub break_size: f64,
    /// Attachment direction, top and bottom attachments (2010 and later).
    pub attachments: Option<[u16; 3]>,
    /// From 2013, what follows the specification's fields (it lays out none after 2010's),
    /// kept whole: `None` when nothing follows them.
    pub tail: Option<Tail>,
}

/// Reads a multileader style. Before 2010 the two fields of the new format (the text angle
/// type, the left-aligned text) are read when the object has extension data: the
/// specification gives them for a style whose extension data names the multileader version's
/// application, and this read names no applications, so it takes any.
///
/// From 2013 a style may hold more after the fields the specification gives: the read stops
/// there and keeps the rest of the object whole ([`MleaderStyle::tail`]).
pub fn mleader_style(o: &mut Obj<'_>) -> Result<MleaderStyle, DwgError> {
    let modern = o.ver >= Ver::R2010;
    let new_format = modern || (!o.eed.is_empty() && !mutant::active("MleaderStyleOldFormat"));
    let common = object_common(o)?;
    let version = if modern { Some(o.d.bs()?) } else { None };
    let content_type = o.d.bs()?;
    let draw_mleader_order = o.d.bs()?;
    let draw_leader_order = o.d.bs()?;
    let max_points = o.d.bl()?;
    let first_angle = o.d.bd()?;
    let second_angle = o.d.bd()?;
    let leader_type = o.d.bs()?;
    let line_colour = o.cmc()?;
    let line_type = o.h()?;
    let line_weight = o.d.bl()?;
    let landing = o.d.b()?;
    let landing_gap = o.d.bd()?;
    let dogleg = o.d.b()?;
    let landing_distance = o.d.bd()?;
    let description = o.tv()?;
    let arrow_block = o.h()?;
    let arrow_size = o.d.bd()?;
    let text_default = o.tv()?;
    let text_style = o.h()?;
    let left_attachment = o.d.bs()?;
    let right_attachment = o.d.bs()?;
    let text_angle_type = if new_format { Some(o.d.bs()?) } else { None };
    let text_alignment = o.d.bs()?;
    let text_colour = o.cmc()?;
    let text_height = o.d.bd()?;
    let text_frame = o.d.b()?;
    let text_align_left = if new_format { Some(o.d.b()?) } else { None };
    let align_space = o.d.bd()?;
    let block = o.h()?;
    let block_colour = o.cmc()?;
    let block_scale = o.d.bd3()?;
    let block_scale_enabled = o.d.b()?;
    let block_rotation = o.d.bd()?;
    let block_rotation_enabled = o.d.b()?;
    let block_connection = o.d.bs()?;
    let scale = o.d.bd()?;
    let changed = o.d.b()?;
    let annotative = o.d.b()?;
    let break_size = if mutant::active("MleaderStyleBreakSkipped") {
        0.0
    } else {
        o.d.bd()?
    };
    let attachments = if modern {
        Some([o.d.bs()?, o.d.bs()?, o.d.bs()?])
    } else {
        None
    };
    // the specification lays out nothing after 2010's fields; from 2013 a style may hold more:
    // the rest is kept whole, never read as fields
    let tail = if o.ver >= Ver::R2013 && !mutant::active("MleaderStyleTailRefused") {
        Some(tail(o)?).filter(|t| t.data.len > 0 || t.strings.len > 0)
    } else {
        o.finish()?;
        None
    };
    Ok(MleaderStyle {
        common,
        version,
        content_type,
        draw_mleader_order,
        draw_leader_order,
        max_points,
        first_angle,
        second_angle,
        leader_type,
        line_colour,
        line_type,
        line_weight,
        landing,
        landing_gap,
        dogleg,
        landing_distance,
        description,
        arrow_block,
        arrow_size,
        text_default,
        text_style,
        left_attachment,
        right_attachment,
        text_angle_type,
        text_alignment,
        text_colour,
        text_height,
        text_frame,
        text_align_left,
        align_space,
        block,
        block_colour,
        block_scale,
        block_scale_enabled,
        block_rotation,
        block_rotation_enabled,
        block_connection,
        scale,
        changed,
        annotative,
        break_size,
        attachments,
        tail,
    })
}

/// One line of a multiline style: its offset, colour, and linetype (an index before 2018, a
/// handle from 2018).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MlineLine {
    pub offset: f64,
    pub colour: Colour,
    pub ltype_index: Option<u16>,
    pub ltype: Option<u64>,
}

/// A multiline style.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MlineStyle {
    pub common: ObjCommon,
    pub name: String,
    pub description: String,
    pub flags: u16,
    pub fill: Colour,
    pub start_angle: f64,
    pub end_angle: f64,
    pub lines: Vec<MlineLine>,
}

/// Reads a multiline style.
pub fn mline_style(o: &mut Obj<'_>) -> Result<MlineStyle, DwgError> {
    let common = object_common(o)?;
    let name = o.tv()?;
    let description = o.tv()?;
    let flags = o.d.bs()?;
    let fill = o.cmc()?;
    let start_angle = o.d.bd()?;
    let end_angle = o.d.bd()?;
    let n = usize::from(o.d.rc()?);
    let mut lines = Vec::with_capacity(n);
    for _ in 0..n {
        let offset = o.d.bd()?;
        let colour = o.cmc()?;
        let ltype_index = if o.ver < Ver::R2018 && !mutant::active("MlineIndexSkipped") {
            Some(o.d.bs()?)
        } else {
            None
        };
        lines.push(MlineLine {
            offset,
            colour,
            ltype_index,
            ltype: None,
        });
    }
    o.finish()?;
    if o.ver >= Ver::R2018 {
        for l in &mut lines {
            l.ltype = o.h()?;
        }
    }
    Ok(MlineStyle {
        common,
        name,
        description,
        flags,
        fill,
        start_angle,
        end_angle,
        lines,
    })
}

/// An image definition reactor: its class version.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ImageDefReactor {
    pub common: ObjCommon,
    pub class_version: u32,
}

/// Reads an image definition reactor.
pub fn imagedef_reactor(o: &mut Obj<'_>) -> Result<ImageDefReactor, DwgError> {
    let common = object_common(o)?;
    let class_version = o.d.bl()?;
    o.finish()?;
    Ok(ImageDefReactor {
        common,
        class_version,
    })
}

/// The raster variables: class version, frame display, display quality and units.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct RasterVariables {
    pub common: ObjCommon,
    pub class_version: u32,
    pub frame: u16,
    pub quality: u16,
    pub units: u16,
}

/// Reads the raster variables.
pub fn raster_variables(o: &mut Obj<'_>) -> Result<RasterVariables, DwgError> {
    let common = object_common(o)?;
    let class_version = o.d.bl()?;
    let frame = o.d.bs()?;
    let quality = o.d.bs()?;
    let units = if mutant::active("RasterUnitsSkipped") {
        0
    } else {
        o.d.bs()?
    };
    o.finish()?;
    Ok(RasterVariables {
        common,
        class_version,
        frame,
        quality,
        units,
    })
}

/// One content of a table cell's geometry.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ContentGeometry {
    pub to_top_left: [f64; 3],
    pub to_centre: [f64; 3],
    pub content_size: [f64; 2],
    pub size: [f64; 2],
    /// A value the specification leaves unnamed.
    pub unknown: f64,
}

/// One cell of a table's geometry: its flags, its size with the gaps, the object it names
/// (which the specification leaves unnamed), its contents.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CellGeometry {
    pub flags: u32,
    pub size_with_gap: [f64; 2],
    pub unknown: Option<u64>,
    pub contents: Vec<ContentGeometry>,
}

/// A table's geometry: its rows and columns, and each cell's geometry, row by row.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TableGeometry {
    pub common: ObjCommon,
    pub rows: u32,
    pub columns: u32,
    pub cells: Vec<CellGeometry>,
}

/// Reads a table's geometry (`TABLEGEOMETRY`). The cells are as many as its row-by-column count.
pub fn table_geometry(o: &mut Obj<'_>) -> Result<TableGeometry, DwgError> {
    let common = object_common(o)?;
    let rows = o.d.bl()?;
    let columns = o.d.bl()?;
    let n = o.d.bl()? as usize;
    // a cell takes 8 bits at least in the data, and a handle in the handle stream
    if n.saturating_mul(8) > o.d.left() || n.saturating_mul(8) > o.hs.left() {
        return Err(bad("more table cells than the object holds", o.d.pos() / 8));
    }
    let mut cells = Vec::with_capacity(n);
    for _ in 0..n {
        let flags = o.d.bl()?;
        let size_with_gap = o.d.bd2()?;
        let unknown = o.h()?;
        let k = o.d.bl()? as usize;
        if k.saturating_mul(16) > o.d.left() {
            return Err(bad(
                "more cell contents than the object holds",
                o.d.pos() / 8,
            ));
        }
        let mut contents = Vec::with_capacity(k);
        for _ in 0..k {
            let to_top_left = o.d.bd3()?;
            let to_centre = o.d.bd3()?;
            let content_size = o.d.bd2()?;
            let size = o.d.bd2()?;
            let unknown = if mutant::active("TableGeometryUnknownSkipped") {
                0.0
            } else {
                o.d.bd()?
            };
            contents.push(ContentGeometry {
                to_top_left,
                to_centre,
                content_size,
                size,
                unknown,
            });
        }
        cells.push(CellGeometry {
            flags,
            size_with_gap,
            unknown,
            contents,
        });
    }
    o.finish()?;
    Ok(TableGeometry {
        common,
        rows,
        columns,
        cells,
    })
}

/// A spatial filter (an external reference's or a block reference's clip): its boundary, its
/// extrusion and origin, its clip settings and its two transformation matrices.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpatialFilter {
    pub common: ObjCommon,
    /// The clip boundary's points.
    pub points: Vec<[f64; 2]>,
    pub extrusion: [f64; 3],
    pub origin: [f64; 3],
    pub display_boundary: u16,
    /// The front clip distance, when the front clip is on.
    pub front_clip: Option<f64>,
    /// The back clip distance, when the back clip is on.
    pub back_clip: Option<f64>,
    /// The inverse block transformation, then the clip bound transformation: 12 values each
    /// (4 by 3, column major).
    pub inverse_block: [f64; 12],
    pub clip_bound: [f64; 12],
}

fn matrix(o: &mut Obj<'_>) -> Result<[f64; 12], DwgError> {
    let mut m = [0.0; 12];
    for v in &mut m {
        *v = o.d.bd()?;
    }
    Ok(m)
}

/// A clip distance: present when its flag is 1.
fn clip(o: &mut Obj<'_>) -> Result<Option<f64>, DwgError> {
    let on = o.d.bs()?;
    if on == 1 || mutant::active("SpatialFilterClipAlways") {
        Ok(Some(o.d.bd()?))
    } else {
        Ok(None)
    }
}

/// Reads a spatial filter.
pub fn spatial_filter(o: &mut Obj<'_>) -> Result<SpatialFilter, DwgError> {
    let common = object_common(o)?;
    let n = usize::from(o.d.bs()?);
    // a point takes 128 bits
    if n.saturating_mul(128) > o.d.left() {
        return Err(bad(
            "more boundary points than the object holds",
            o.d.pos() / 8,
        ));
    }
    let mut points = Vec::with_capacity(n);
    for _ in 0..n {
        points.push(o.d.rd2()?);
    }
    let extrusion = o.d.bd3()?;
    let origin = o.d.bd3()?;
    let display_boundary = o.d.bs()?;
    let front_clip = clip(o)?;
    let back_clip = clip(o)?;
    let inverse_block = matrix(o)?;
    let clip_bound = matrix(o)?;
    o.finish()?;
    Ok(SpatialFilter {
        common,
        points,
        extrusion,
        origin,
        display_boundary,
        front_clip,
        back_clip,
        inverse_block,
        clip_bound,
    })
}
