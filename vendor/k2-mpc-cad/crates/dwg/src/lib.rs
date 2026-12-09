//! Reads DWG files for the multiplayer kit, read-only: the 2004 to 2018 family
//! (`AC1018`, `AC1024`, `AC1027`, `AC1032`).
//!
//! The format itself is read by the standalone DWG format reader (`dwg_format`, in this
//! repository's `crates/dwg-format`), which knows neither the kit nor the drawing model. This
//! crate is the mapping between them:
//!
//! - [`drawing`]: the drawing for the drawing-model read ([`drawing::DwgDrawing`], a
//!   `DrawSource`), so `draw header` and `draw page` read a DWG file as they read a DXF one;
//! - every module of the reader, by the same paths as before: its types as they are, and each
//!   of its functions with the drawing model's refusal ([`CadError`]), mapped one for one
//!   ([`error::from_format`]):
//!   - [`bits`]: the bit-coded values;
//!   - [`crc`]: the CRC-16, the CRC-32 and the page checksum;
//!   - [`lz77`]: the container's compression;
//!   - [`container`]: the file header, the page map, the section map and the data pages
//!     ([`read_container`], [`read_section`]); an encrypted or password-protected drawing is
//!     refused;
//!   - [`objects`]: the object map and each object's head;
//!   - [`classes`]: the class list;
//!   - [`frame`]: one object's streams, its extension data, and the data every object and every
//!     entity begins with;
//!   - [`entities`]: each entity kind's name and fields;
//!   - [`polylines`]: the old polylines and their vertices;
//!   - [`leaders`]: leaders and multileaders;
//!   - [`header`]: the header variables and the measurement system;
//!   - [`tables`]: the control objects and the table records.
//!
//! The reader's bit-level types ([`bits::Bits`], [`frame::Obj`], [`frame::Ver`]) are the
//! format reader's own, so their methods refuse with its error type; [`error::from_format`]
//! maps it.
//!
//! The format's facts come from the Open Design Specification for .dwg files (version 5.4.1),
//! read as a source of facts; the code and its tables are our own (`PROVENANCE.md`).
#![forbid(unsafe_code)]

pub mod drawing;
pub mod error;

use error::from_format;

/// The bit-coded values the file's sections are written in.
pub mod bits {
    pub use dwg_format::bits::{Bits, Colour, Handle};
}

/// The CRC-16, the CRC-32 and the page checksum the container is checked with.
pub mod crc {
    pub use dwg_format::crc::{crc16, crc32, page_checksum, CRC16_SEED};
}

/// The container's compression, decompressed into no more than the size a page declares.
pub mod lz77 {
    use crate::{from_format, CadError, Limits};

    /// [`dwg_format::lz77::decompress`], refused as the drawing model refuses.
    pub fn decompress(src: &[u8], size: usize, limits: &Limits) -> Result<Vec<u8>, CadError> {
        dwg_format::lz77::decompress(src, size, limits).map_err(from_format)
    }
}

/// The file header, the page map with its gaps, the section map and the data pages.
pub mod container {
    pub use dwg_format::container::{Container, Gap, Page, Section, SectionPage};

    use crate::{from_format, CadError, Limits};

    /// [`dwg_format::read_container`], refused as the drawing model refuses.
    pub fn read_container(bytes: &[u8], limits: &Limits) -> Result<Container, CadError> {
        dwg_format::read_container(bytes, limits).map_err(from_format)
    }

    /// [`dwg_format::read_section`], refused as the drawing model refuses: a section the map
    /// doesn't hold is the model's address not found.
    pub fn read_section(
        bytes: &[u8],
        c: &Container,
        name: &str,
        limits: &Limits,
    ) -> Result<Vec<u8>, CadError> {
        dwg_format::read_section(bytes, c, name, limits).map_err(from_format)
    }
}

/// The object map and each object's head.
pub mod objects {
    pub use dwg_format::objects::{MapEntry, ObjectHead};

    use crate::{from_format, CadError, Limits};

    /// [`dwg_format::objects::object_map`], refused as the drawing model refuses.
    pub fn object_map(section: &[u8], limits: &Limits) -> Result<Vec<MapEntry>, CadError> {
        dwg_format::objects::object_map(section, limits).map_err(from_format)
    }

    /// [`dwg_format::objects::object_head`], refused as the drawing model refuses.
    pub fn object_head(
        objects: &[u8],
        location: u64,
        version: &str,
    ) -> Result<ObjectHead, CadError> {
        dwg_format::objects::object_head(objects, location, version).map_err(from_format)
    }
}

/// The class list.
pub mod classes {
    pub use dwg_format::classes::Class;

    use crate::{from_format, CadError};

    /// [`dwg_format::classes::classes`], refused as the drawing model refuses.
    pub fn classes(section: &[u8], version: &str, maintenance: u8) -> Result<Vec<Class>, CadError> {
        dwg_format::classes::classes(section, version, maintenance).map_err(from_format)
    }
}

/// One object's data, string and handle streams, its extension data, and the data every object
/// and every entity begins with.
pub mod frame {
    pub use dwg_format::frame::{cp1252, lineweight, Eed, EntCommon, Obj, ObjCommon, Ver, XItem};

    use crate::{from_format, CadError};

    /// [`dwg_format::frame::open`], refused as the drawing model refuses.
    pub fn open(objects: &[u8], location: u64, ver: Ver) -> Result<Obj<'_>, CadError> {
        dwg_format::frame::open(objects, location, ver).map_err(from_format)
    }

    /// [`dwg_format::frame::object_common`], refused as the drawing model refuses.
    pub fn object_common(o: &mut Obj<'_>) -> Result<ObjCommon, CadError> {
        dwg_format::frame::object_common(o).map_err(from_format)
    }

    /// [`dwg_format::frame::entity_common`], refused as the drawing model refuses.
    pub fn entity_common(o: &mut Obj<'_>) -> Result<EntCommon, CadError> {
        dwg_format::frame::entity_common(o).map_err(from_format)
    }
}

/// Each entity kind's name, and the fields of the kinds the reader decodes.
pub mod entities {
    pub use dwg_format::entities::{
        fixed_kind, kind_of, AttData, Body, DimData, Entity, HatchData, HatchEdge, HatchLine,
        HatchPath, ImageData, InsertData, LwData, MTextColumns, MTextData, PolyPath, SplineData,
        TextData, ViewportData,
    };

    use crate::classes::Class;
    use crate::frame::Ver;
    use crate::{from_format, CadError};

    /// [`dwg_format::entities::entity`], refused as the drawing model refuses.
    pub fn entity(
        objects: &[u8],
        location: u64,
        ver: Ver,
        classes: &[Class],
    ) -> Result<Entity, CadError> {
        dwg_format::entities::entity(objects, location, ver, classes).map_err(from_format)
    }

    /// [`dwg_format::entities::entity_gap`], refused as the drawing model refuses.
    pub fn entity_gap(
        objects: &[u8],
        location: u64,
        ver: Ver,
        classes: &[Class],
    ) -> Result<(String, Option<i64>), CadError> {
        dwg_format::entities::entity_gap(objects, location, ver, classes).map_err(from_format)
    }

    /// [`dwg_format::entities::entity_ends`], refused as the drawing model refuses.
    pub fn entity_ends(
        objects: &[u8],
        location: u64,
        ver: Ver,
        classes: &[Class],
    ) -> Result<(String, Option<i64>, usize, Option<u64>), CadError> {
        dwg_format::entities::entity_ends(objects, location, ver, classes).map_err(from_format)
    }
}

/// The old polylines (2D, 3D, face meshes, meshes) and their vertices.
pub mod polylines {
    pub use dwg_format::polylines::{PolyKind, PolylineData, VertexData};
}

/// Leaders, and multileaders with their content ([`drawing::model_mleader`] gives the
/// drawing model's).
///
/// [`drawing::model_mleader`]: crate::drawing::model_mleader
pub mod leaders {
    pub use dwg_format::leaders::{
        Branch, LeaderData, Mleader, MleaderData, LINES_MAX, POINTS_MAX,
    };
}

/// The header variables, and the measurement system.
pub mod header {
    pub use dwg_format::header::HeaderVars;

    use crate::frame::Ver;
    use crate::{from_format, CadError};

    /// [`dwg_format::header::header`], refused as the drawing model refuses.
    pub fn header(section: &[u8], ver: Ver, maintenance: u8) -> Result<HeaderVars, CadError> {
        dwg_format::header::header(section, ver, maintenance).map_err(from_format)
    }

    /// [`dwg_format::header::measurement`], refused as the drawing model refuses.
    pub fn measurement(section: &[u8]) -> Result<i64, CadError> {
        dwg_format::header::measurement(section).map_err(from_format)
    }
}

/// The control objects and the table records.
pub mod tables {
    pub use dwg_format::tables::{
        extra_handle_bits, BlockHeader, Dash, DbColor, DimStyleRec, Entry, LayerRec, LayoutRec,
        LtypeRec, SortTable, StyleRec,
    };

    use crate::frame::Obj;
    use crate::{from_format, CadError};

    /// [`dwg_format::tables::control`], refused as the drawing model refuses.
    pub fn control(o: &mut Obj<'_>, extra: usize) -> Result<Vec<u64>, CadError> {
        dwg_format::tables::control(o, extra).map_err(from_format)
    }

    /// [`dwg_format::tables::layer`], refused as the drawing model refuses.
    pub fn layer(o: &mut Obj<'_>) -> Result<LayerRec, CadError> {
        dwg_format::tables::layer(o).map_err(from_format)
    }

    /// [`dwg_format::tables::ltype`], refused as the drawing model refuses.
    pub fn ltype(o: &mut Obj<'_>) -> Result<LtypeRec, CadError> {
        dwg_format::tables::ltype(o).map_err(from_format)
    }

    /// [`dwg_format::tables::style`], refused as the drawing model refuses.
    pub fn style(o: &mut Obj<'_>) -> Result<StyleRec, CadError> {
        dwg_format::tables::style(o).map_err(from_format)
    }

    /// [`dwg_format::tables::appid`], refused as the drawing model refuses.
    pub fn appid(o: &mut Obj<'_>) -> Result<Entry, CadError> {
        dwg_format::tables::appid(o).map_err(from_format)
    }

    /// [`dwg_format::tables::dimstyle_name`], refused as the drawing model refuses.
    pub fn dimstyle_name(o: &mut Obj<'_>) -> Result<String, CadError> {
        dwg_format::tables::dimstyle_name(o).map_err(from_format)
    }

    /// [`dwg_format::tables::dimstyle`], refused as the drawing model refuses.
    pub fn dimstyle(o: &mut Obj<'_>) -> Result<DimStyleRec, CadError> {
        dwg_format::tables::dimstyle(o).map_err(from_format)
    }

    /// [`dwg_format::tables::block_header`], refused as the drawing model refuses.
    pub fn block_header(o: &mut Obj<'_>) -> Result<BlockHeader, CadError> {
        dwg_format::tables::block_header(o).map_err(from_format)
    }

    /// [`dwg_format::tables::layout`], refused as the drawing model refuses.
    pub fn layout(o: &mut Obj<'_>) -> Result<LayoutRec, CadError> {
        dwg_format::tables::layout(o).map_err(from_format)
    }

    /// [`dwg_format::tables::sortents`], refused as the drawing model refuses.
    pub fn sortents(o: &mut Obj<'_>) -> Result<SortTable, CadError> {
        dwg_format::tables::sortents(o).map_err(from_format)
    }

    /// [`dwg_format::tables::imagedef`], refused as the drawing model refuses.
    pub fn imagedef(o: &mut Obj<'_>) -> Result<String, CadError> {
        dwg_format::tables::imagedef(o).map_err(from_format)
    }

    /// [`dwg_format::tables::dbcolor`], refused as the drawing model refuses.
    pub fn dbcolor(o: &mut Obj<'_>) -> Result<DbColor, CadError> {
        dwg_format::tables::dbcolor(o).map_err(from_format)
    }
}

pub use container::{read_container, read_section, Container, Gap, Page, Section, SectionPage};
pub use dwg_format::Limits;
pub use k2_mpc_cad_model::error::CadError;
pub use k2_mpc_cad_model::mutant;
