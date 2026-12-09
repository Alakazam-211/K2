//! Any object of the object map, read by its kind ([`object`]): an entity with its fields; a
//! control object, table record, layout, draw order, image definition, book colour,
//! dictionary, extension record, annotation scale, page setup, field, field list, dictionary
//! variable, group, multileader or multiline style, image definition reactor, raster
//! variables or placeholder with its fields; annotative context data with its common context
//! data and the rest kept whole ([`ContextData`]); an object of a kind whose fields the
//! specification doesn't give, kept whole after its common data ([`RawObject`]); any other
//! kind by its head alone.
//!
//! A kind read with its fields must end exactly at its data's end (each kind's read checks it), or
//! it is refused.

use crate::cells::{
    cell_style_map, table_content, table_style, CellStyleMap, TableContent, TableStyle,
};
use crate::classes::Class;
use crate::dictionary::{dictionary, xrecord, Dictionary, Xrecord};
use crate::entities::{entity, kind_of, Entity};
use crate::error::{DwgError, BAD_VALUE};
use crate::field::{field, field_list, Field, FieldList};
use crate::frame::{object_common, open, ObjCommon, Ver};
use crate::mutant;
use crate::raw::{context_data, raw_object, ContextData, RawObject};
use crate::settings::{page_setup, scale, PageSetup, Scale};
use crate::styles::{
    dictionary_var, group, imagedef_reactor, mleader_style, mline_style, raster_variables,
    spatial_filter, table_geometry, DictionaryVar, Group, ImageDefReactor, MleaderStyle,
    MlineStyle, RasterVariables, SpatialFilter, TableGeometry,
};
use crate::tables::{self, BlockHeader, DbColor, DimStyleRec, Entry, LayerRec, LayoutRec};
use crate::tables::{LtypeRec, SortTable, StyleRec, UcsRec, ViewRec, VportRec};

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

/// The kinds whose fields the specification doesn't give, read as a [`RawObject`]: these by
/// name, and every kind whose name begins with one of [`RAW_PREFIXES`].
pub const RAW_KINDS: [&str; 14] = [
    "ACDBASSOCNETWORK",
    "ACDBASSOCPERSSUBENTMANAGER",
    "ACDBDETAILVIEWSTYLE",
    "ACDBPERSSUBENTMANAGER",
    "ACDBSECTIONVIEWSTYLE",
    "DATATABLE",
    "DIMASSOC",
    "MATERIAL",
    "MENTALRAYRENDERSETTINGS",
    "PDFDEFINITION",
    "RAPIDRTRENDERSETTINGS",
    "SUN",
    "VISUALSTYLE",
    "WIPEOUTVARIABLES",
];

/// The kind-name prefixes whose objects the specification gives no fields for: the
/// vertical-application objects (`AEC_`, `AECS_`) and the solid-history objects (`ACSH_`).
pub const RAW_PREFIXES: [&str; 3] = ["AEC_", "AECS_", "ACSH_"];

/// The dynamic-block kinds, read as a [`RawObject`]: the specification lays out none of them
/// (no section of it is on a dynamic-block parameter, grip, action, grip location,
/// representation data or purge preventer). Exactly these names: a kind not in this list is
/// read for its head only, and counted, until it is looked at and added by name.
pub const DYNAMIC_BLOCK_KINDS: [&str; 26] = [
    "ACDB_BLOCKREPRESENTATION_DATA",
    "ACDB_DYNAMICBLOCKPURGEPREVENTER_VERSION",
    "BLOCKALIGNMENTGRIP",
    "BLOCKALIGNMENTPARAMETER",
    "BLOCKARRAYACTION",
    "BLOCKBASEPOINTPARAMETER",
    "BLOCKFLIPACTION",
    "BLOCKFLIPGRIP",
    "BLOCKFLIPPARAMETER",
    "BLOCKGRIPLOCATIONCOMPONENT",
    "BLOCKLINEARGRIP",
    "BLOCKLINEARPARAMETER",
    "BLOCKLOOKUPACTION",
    "BLOCKLOOKUPGRIP",
    "BLOCKLOOKUPPARAMETER",
    "BLOCKMOVEACTION",
    "BLOCKPOINTPARAMETER",
    "BLOCKROTATEACTION",
    "BLOCKROTATIONGRIP",
    "BLOCKROTATIONPARAMETER",
    "BLOCKSCALEACTION",
    "BLOCKSTRETCHACTION",
    "BLOCKVISIBILITYGRIP",
    "BLOCKVISIBILITYPARAMETER",
    "BLOCKXYGRIP",
    "BLOCKXYPARAMETER",
];

/// The evaluation graph's kind, read as a [`RawObject`]: the specification gives no section
/// for it, so its node and edge lists are never read as fields.
pub const EVALUATION_GRAPH: &str = "ACAD_EVALUATION_GRAPH";

/// Whether objects of kind `k` are read as a [`RawObject`].
pub fn is_raw_kind(k: &str) -> bool {
    RAW_KINDS.contains(&k)
        || RAW_PREFIXES.iter().any(|p| k.starts_with(p))
        || DYNAMIC_BLOCK_KINDS.contains(&k)
        || k == EVALUATION_GRAPH
}

/// Whether objects of kind `k` are annotative context data ([`ContextData`]).
pub fn is_context_kind(k: &str) -> bool {
    k.starts_with("ACDB_") && k.ends_with("OBJECTCONTEXTDATA_CLASS")
}

/// What an object holds, by its kind.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Object {
    Entity(Box<Entity>),
    /// A control object's entries.
    Control(Vec<u64>),
    Layer(LayerRec),
    Ltype(LtypeRec),
    Style(StyleRec),
    Appid(Entry),
    DimStyle(Box<DimStyleRec>),
    BlockHeader(BlockHeader),
    Layout(LayoutRec),
    SortEnts(SortTable),
    /// An image definition's file path, as written.
    ImageDef(String),
    DbColor(DbColor),
    Dictionary(Dictionary),
    Xrecord(Xrecord),
    Scale(Scale),
    PageSetup(Box<PageSetup>),
    /// A kind whose fields the specification doesn't give.
    Raw(RawObject),
    /// Annotative context data: its common context data, the rest kept whole.
    ContextData(ContextData),
    /// A placeholder: its common data only (the object has no fields).
    Placeholder(ObjCommon),
    Field(Box<Field>),
    FieldList(FieldList),
    DictionaryVar(DictionaryVar),
    Group(Group),
    MleaderStyle(Box<MleaderStyle>),
    MlineStyle(MlineStyle),
    TableGeometry(Box<TableGeometry>),
    ImageDefReactor(ImageDefReactor),
    RasterVariables(RasterVariables),
    View(Box<ViewRec>),
    Ucs(UcsRec),
    Vport(Box<VportRec>),
    SpatialFilter(Box<SpatialFilter>),
    TableStyle(Box<TableStyle>),
    CellStyleMap(CellStyleMap),
    TableContent(Box<TableContent>),
    /// A kind this reader doesn't decode: its head only.
    Head,
}

/// One object of the object map, read.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Read {
    pub handle: u64,
    /// Its kind's name, by the fixed type table or the class list.
    pub kind: String,
    pub type_number: u16,
    pub object: Object,
}

/// The object at `location` in `objects`, for a file of `ver`, its kind named by the fixed
/// table or `classes`, read by its kind.
pub fn object(
    objects: &[u8],
    location: u64,
    ver: Ver,
    classes: &[Class],
) -> Result<Read, DwgError> {
    let mut o = open(objects, location, ver)?;
    let (kind, is_entity) = kind_of(o.kind, classes).ok_or_else(|| {
        DwgError::new(
            BAD_VALUE,
            format!("an object of type {} no table names", o.kind),
            NEXT,
        )
    })?;
    let (handle, type_number) = (o.handle, o.kind);
    if is_entity {
        let e = entity(objects, location, ver, classes)?;
        return Ok(Read {
            handle,
            kind,
            type_number,
            object: Object::Entity(Box::new(e)),
        });
    }
    let o = &mut o;
    let read = match kind.as_str() {
        "BLOCK_CONTROL" | "LTYPE_CONTROL" => Object::Control(tables::control(o, 2)?),
        k if k.ends_with("_CONTROL") => Object::Control(tables::control(o, 0)?),
        "LAYER" => Object::Layer(tables::layer(o)?),
        "LTYPE" => Object::Ltype(tables::ltype(o)?),
        "STYLE" => Object::Style(tables::style(o)?),
        "APPID" => Object::Appid(tables::appid(o)?),
        "DIMSTYLE" => Object::DimStyle(Box::new(tables::dimstyle(o)?)),
        "BLOCK_HEADER" => Object::BlockHeader(tables::block_header(o)?),
        "LAYOUT" => Object::Layout(tables::layout(o)?),
        "SORTENTSTABLE" => Object::SortEnts(tables::sortents(o)?),
        "IMAGEDEF" => Object::ImageDef(tables::imagedef(o)?),
        "DBCOLOR" => Object::DbColor(tables::dbcolor(o)?),
        "DICTIONARY" => Object::Dictionary(dictionary(o, false)?),
        "ACDBDICTIONARYWDFLT" => Object::Dictionary(dictionary(o, true)?),
        "XRECORD" => Object::Xrecord(xrecord(o)?),
        "SCALE" => Object::Scale(scale(o)?),
        "PLOTSETTINGS" => Object::PageSetup(Box::new(page_setup(o)?)),
        "FIELD" => Object::Field(Box::new(field(o)?)),
        "FIELDLIST" => Object::FieldList(field_list(o)?),
        "DICTIONARYVAR" => Object::DictionaryVar(dictionary_var(o)?),
        "GROUP" => Object::Group(group(o)?),
        "MLEADERSTYLE" => Object::MleaderStyle(Box::new(mleader_style(o)?)),
        "MLINESTYLE" => Object::MlineStyle(mline_style(o)?),
        "IMAGEDEF_REACTOR" => Object::ImageDefReactor(imagedef_reactor(o)?),
        "RASTERVARIABLES" => Object::RasterVariables(raster_variables(o)?),
        "TABLEGEOMETRY" => Object::TableGeometry(Box::new(table_geometry(o)?)),
        "VIEW" => Object::View(Box::new(tables::view(o)?)),
        "UCS" => Object::Ucs(tables::ucs(o)?),
        "VPORT" => Object::Vport(Box::new(tables::vport(o)?)),
        "SPATIAL_FILTER" => Object::SpatialFilter(Box::new(spatial_filter(o)?)),
        "TABLESTYLE" => Object::TableStyle(Box::new(table_style(o)?)),
        "CELLSTYLEMAP" => Object::CellStyleMap(cell_style_map(o)?),
        "TABLECONTENT" => Object::TableContent(Box::new(table_content(o)?)),
        "ACDBPLACEHOLDER" => {
            let c = object_common(o)?;
            o.finish()?;
            Object::Placeholder(c)
        }
        k if is_context_kind(k) => Object::ContextData(context_data(o)?),
        k if DYNAMIC_BLOCK_KINDS.contains(&k) && mutant::active("DynamicBlockKindsAsHead") => {
            Object::Head
        }
        EVALUATION_GRAPH if mutant::active("EvaluationGraphAsHead") => Object::Head,
        k if is_raw_kind(k) && !mutant::active("RawKindsAsHead") => Object::Raw(raw_object(o)?),
        _ => Object::Head,
    };
    Ok(Read {
        handle,
        kind,
        type_number,
        object: read,
    })
}
