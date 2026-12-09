//! Every public path of this crate's v0.5.0 API outside `drawing`, named: each type, constant
//! and module at its path, and each function bound to a pointer of its exact v0.5.0 signature,
//! `CadError` included. The row compiles only if all of them are there as they were (the
//! reader's types are the format reader's own, re-exported; a semver checker reading this
//! crate's docs can't see those). The bit-level types' own methods are left out: they refuse
//! with the format reader's error (the CHANGELOG lists them).
// the pointer types spell the API's own signatures, whole
#![allow(clippy::type_complexity)]

use k2_mpc_cad_model::error::Code;
use k2_mpc_dwg::bits::{Bits, Colour, Handle};
use k2_mpc_dwg::classes::Class;
use k2_mpc_dwg::container::{Container, Gap, Page, Section, SectionPage};
use k2_mpc_dwg::entities::{
    AttData, Body, DimData, Entity, HatchData, HatchEdge, HatchLine, HatchPath, ImageData,
    InsertData, LwData, MTextColumns, MTextData, PolyPath, SplineData, TextData, ViewportData,
};
use k2_mpc_dwg::frame::{Eed, EntCommon, Obj, ObjCommon, Ver, XItem};
use k2_mpc_dwg::header::HeaderVars;
use k2_mpc_dwg::leaders::{LeaderData, MleaderData};
use k2_mpc_dwg::objects::{MapEntry, ObjectHead};
use k2_mpc_dwg::polylines::{PolyKind, PolylineData, VertexData};
use k2_mpc_dwg::tables::{
    BlockHeader, Dash, DbColor, DimStyleRec, Entry, LayerRec, LayoutRec, LtypeRec, SortTable,
    StyleRec,
};
use k2_mpc_dwg::{CadError, Limits};

type R<T> = Result<T, CadError>;

#[test]
pub fn v050_paths_and_signatures() {
    // the root
    let _: fn(&[u8], &Limits) -> R<Container> = k2_mpc_dwg::read_container;
    let _: fn(&[u8], &Container, &str, &Limits) -> R<Vec<u8>> = k2_mpc_dwg::read_section;
    let _ = (
        std::mem::size_of::<k2_mpc_dwg::Container>(),
        std::mem::size_of::<k2_mpc_dwg::Gap>(),
        std::mem::size_of::<k2_mpc_dwg::Page>(),
        std::mem::size_of::<k2_mpc_dwg::Section>(),
        std::mem::size_of::<k2_mpc_dwg::SectionPage>(),
    );
    let _: fn(&str) -> bool = k2_mpc_dwg::mutant::active;
    // as a host builds it (cad.rs:354), with v0.5.0's bounds
    let d = k2_mpc_dwg::Limits::default();
    assert_eq!(
        (d.max_bytes, d.max_page, d.max_section, d.max_objects),
        (1 << 30, 1 << 24, 1 << 28, 1 << 22),
        "v050_paths_and_signatures: Limits::default"
    );
    let limits = Limits {
        max_bytes: 1,
        max_page: 1,
        max_section: 1,
        max_objects: 1,
    };
    // the modules' functions
    let _: fn(&[u8], usize, &Limits) -> R<Vec<u8>> = k2_mpc_dwg::lz77::decompress;
    let _: fn(&[u8], &Container, &str, &Limits) -> R<Vec<u8>> = k2_mpc_dwg::container::read_section;
    let _: fn(&[u8], &Limits) -> R<Container> = k2_mpc_dwg::container::read_container;
    let _: fn(&[u8], &Limits) -> R<Vec<MapEntry>> = k2_mpc_dwg::objects::object_map;
    let _: fn(&[u8], u64, &str) -> R<ObjectHead> = k2_mpc_dwg::objects::object_head;
    let _: fn(&[u8], &str, u8) -> R<Vec<Class>> = k2_mpc_dwg::classes::classes;
    let _: fn(&[u8], u64, Ver) -> R<Obj<'_>> = k2_mpc_dwg::frame::open;
    let _: fn(&mut Obj<'_>) -> R<ObjCommon> = k2_mpc_dwg::frame::object_common;
    let _: fn(&mut Obj<'_>) -> R<EntCommon> = k2_mpc_dwg::frame::entity_common;
    let _: fn(&str) -> String = k2_mpc_dwg::frame::cp1252;
    let _: fn(u8) -> Option<i64> = k2_mpc_dwg::frame::lineweight;
    let _: fn(&[u8], u64, Ver, &[Class]) -> R<Entity> = k2_mpc_dwg::entities::entity;
    let _: fn(&[u8], u64, Ver, &[Class]) -> R<(String, Option<i64>)> =
        k2_mpc_dwg::entities::entity_gap;
    let _: fn(&[u8], u64, Ver, &[Class]) -> R<(String, Option<i64>, usize, Option<u64>)> =
        k2_mpc_dwg::entities::entity_ends;
    let _: fn(u16) -> Option<(&'static str, bool)> = k2_mpc_dwg::entities::fixed_kind;
    let _: fn(u16, &[Class]) -> Option<(String, bool)> = k2_mpc_dwg::entities::kind_of;
    let _: fn(&[u8], Ver, u8) -> R<HeaderVars> = k2_mpc_dwg::header::header;
    let _: fn(&[u8]) -> R<i64> = k2_mpc_dwg::header::measurement;
    let _: fn(&mut Obj<'_>, usize) -> R<Vec<u64>> = k2_mpc_dwg::tables::control;
    let _: fn(&mut Obj<'_>) -> R<LayerRec> = k2_mpc_dwg::tables::layer;
    let _: fn(&mut Obj<'_>) -> R<LtypeRec> = k2_mpc_dwg::tables::ltype;
    let _: fn(&mut Obj<'_>) -> R<StyleRec> = k2_mpc_dwg::tables::style;
    let _: fn(&mut Obj<'_>) -> R<Entry> = k2_mpc_dwg::tables::appid;
    let _: fn(&mut Obj<'_>) -> R<String> = k2_mpc_dwg::tables::dimstyle_name;
    let _: fn(&mut Obj<'_>) -> R<DimStyleRec> = k2_mpc_dwg::tables::dimstyle;
    let _: fn(&mut Obj<'_>) -> R<BlockHeader> = k2_mpc_dwg::tables::block_header;
    let _: fn(&mut Obj<'_>) -> R<LayoutRec> = k2_mpc_dwg::tables::layout;
    let _: fn(&mut Obj<'_>) -> R<SortTable> = k2_mpc_dwg::tables::sortents;
    let _: fn(&mut Obj<'_>) -> R<String> = k2_mpc_dwg::tables::imagedef;
    let _: fn(&mut Obj<'_>) -> R<DbColor> = k2_mpc_dwg::tables::dbcolor;
    let _: fn(&Obj<'_>) -> usize = k2_mpc_dwg::tables::extra_handle_bits;
    let _: fn(u16, &[u8]) -> u16 = k2_mpc_dwg::crc::crc16;
    let _: fn(&[u8]) -> u32 = k2_mpc_dwg::crc::crc32;
    let _: fn(u32, &[u8]) -> u32 = k2_mpc_dwg::crc::page_checksum;
    // the constants
    let _: u16 = k2_mpc_dwg::crc::CRC16_SEED;
    let codes: [Code; 8] = k2_mpc_dwg::error::ALL;
    let named: [Code; 8] = [
        k2_mpc_dwg::error::TRUNCATED,
        k2_mpc_dwg::error::BAD_VALUE,
        k2_mpc_dwg::error::BAD_STREAM,
        k2_mpc_dwg::error::OVER_BOUND,
        k2_mpc_dwg::error::BAD_CONTAINER,
        k2_mpc_dwg::error::ENCRYPTED,
        k2_mpc_dwg::error::UNSUPPORTED_VERSION,
        k2_mpc_dwg::error::NOT_DWG,
    ];
    assert_eq!(
        codes, named,
        "v050_paths_and_signatures: the codes and their list"
    );
    // the types, each at its path
    let _ = (
        std::mem::size_of::<Bits<'_>>(),
        std::mem::size_of::<Colour>(),
        std::mem::size_of::<Handle>(),
        std::mem::size_of::<(Gap, Page, Section, SectionPage)>(),
        std::mem::size_of::<(AttData, Body, DimData, HatchData, HatchEdge, HatchLine)>(),
        std::mem::size_of::<(HatchPath, ImageData, InsertData, LwData, MTextColumns)>(),
        std::mem::size_of::<(MTextData, PolyPath, SplineData, TextData, ViewportData)>(),
        std::mem::size_of::<(Eed, XItem, HeaderVars, LeaderData, MleaderData)>(),
        std::mem::size_of::<(PolyKind, PolylineData, VertexData, Dash)>(),
    );
    assert_eq!(
        limits.max_bytes, 1,
        "v050_paths_and_signatures: Limits by its fields"
    );
}
