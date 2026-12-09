//! The planted bugs (`RUSTFLAGS="--cfg dwg_format_mutants" cargo test -p dwg-format --test
//! mutants`): each plants one bug in a check, a bit read, the decompression, the container or
//! the test builder, and the row written for it must pass without it and fail under it. A plant
//! no row catches fails the run. One plant at a time, each named in the output with what
//! stopped it.
//!
//! Without the cfg the plants aren't active, and this runner's one test fails, saying so: a plant
//! run that lost the cfg can't pass as one where every plant was caught.
// the rows are the other test files, included by path: each brings its own copy of `support`
#![allow(clippy::duplicate_mod)]

#[path = "bits.rs"]
mod bits;
#[path = "container.rs"]
mod container;
#[path = "crc.rs"]
mod crc;
#[path = "entities.rs"]
mod entities;
#[path = "header.rs"]
mod header;
#[path = "heap.rs"]
mod heap;
#[path = "leaders.rs"]
mod leaders;
#[path = "lz77.rs"]
mod lz77;
#[path = "objects.rs"]
mod objects;
#[path = "polylines.rs"]
mod polylines;
#[path = "records.rs"]
mod records;
#[path = "records2.rs"]
mod records2;
#[path = "records3.rs"]
mod records3;
#[path = "records4.rs"]
mod records4;
#[path = "tables.rs"]
mod tables;

#[cfg(not(dwg_format_mutants))]
#[test]
fn every_plant_is_caught_by_its_row() {
    panic!(
        "the plants are not active: this run lacks RUSTFLAGS=\"--cfg dwg_format_mutants\", so no \
         plant would be caught"
    );
}

#[cfg(dwg_format_mutants)]
use dwg_format::mutant;

#[cfg(dwg_format_mutants)]
type Row = fn();

#[cfg(dwg_format_mutants)]
const PLANTS: &[(&str, Row)] = &[
    // the checks
    ("Crc16SeedIgnored", crc::crc16_vectors),
    ("Crc32NoFinalXor", crc::crc32_vectors),
    ("ChecksumHalvesSwapped", crc::page_checksum_vectors),
    // the bit-coded values
    ("BsCodesSwapped", bits::fixed_and_coded_values),
    ("DdHalvesSwapped", bits::default_relative_doubles),
    ("McSignLost", bits::modular_numbers),
    ("HandleNotRelative", bits::handle_references),
    ("OtOffsetMissing", bits::colours_texts_and_types),
    ("ReadPastEndZeroFills", bits::past_the_end_refused),
    // the decompression
    ("MatchOffsetOffByOne", lz77::matches_and_literals),
    ("MatchBeforeStartAllowed", lz77::streams_refused),
    // the container
    ("HeaderCrcSkipped", container::header_and_its_copy),
    ("GapsNotAdvanced", container::page_map_with_gaps),
    (
        "SectionPagesOffByOne",
        container::sections_over_several_pages,
    ),
    ("ChecksumsSkipped", container::page_checks),
    ("EncryptionIgnored", container::encrypted_refused),
    ("VersionByPrefix", container::versions),
    ("AppInfoForeign", container::app_info_is_ours_alone),
    // the objects and classes
    ("MapDeltasNotReset", objects::object_map_blocks),
    ("ObjectMapCrcSkipped", objects::object_map_checked),
    ("VersionLayoutIgnored", objects::object_heads_by_version),
    ("ObjectCrcSkipped", objects::object_crc_checked),
    ("ClassStringsInline", objects::classes_from_a_string_stream),
    ("ClassCountOffByOne", objects::classes_inline),
    ("ClassCrcSkipped", objects::classes_checked),
    // the bounds
    ("BombBoundAtEnd", heap::bomb_within_a_small_heap),
    ("PageSizeUnbounded", heap::declared_size_bounded),
    ("TuLengthUnchecked", heap::text_length_bounded),
    ("PageCountTrusted", heap::section_page_count_bounded),
    ("SectionSizeTrusted", heap::section_size_bounded),
    ("MapEntriesUnbounded", heap::object_map_entries_bounded),
    // the entities and tables
    ("LinksBitRead", entities::common_data_by_version),
    ("LtypeBeforeLayer", entities::common_data_by_version),
    ("BllAsThreeB", entities::a_graphic_skipped),
    ("BookColourHasRgb", entities::a_book_colour),
    ("LwDdFromFirst", entities::light_polylines),
    ("MTextAnnotativeInverted", entities::texts),
    ("ImageRectAsPolygon", entities::images_and_wipeouts),
    ("MultilineEmbeddedSkipped", entities::multi_line_attributes),
    ("MTextColumnHeightRaw", entities::mtext_column_heights),
    ("InsertOwnedIgnored", entities::references_with_attributes),
    ("DataEndUnchecked", entities::data_end_checked),
    (
        "ViewportFrozenUncounted",
        entities::hatches_dimensions_viewports,
    ),
    ("SplineWeightsSkipped", entities::splines_and_rays),
    ("SplineScenarioStored", entities::splines_and_rays),
    // the multileaders
    (
        "MleaderLandingFromDirection",
        leaders::multileaders_with_text,
    ),
    ("MleaderAtFromNormal", leaders::multileaders_with_text),
    ("MleaderArrowFromContext", leaders::multileaders_with_text),
    ("MleaderLineHandlesSkipped", leaders::multileaders_with_text),
    (
        "MleaderBoundsUncounted",
        leaders::multileader_lines_and_points_bounded,
    ),
    // the old polylines
    (
        "PolylineOwnedIgnored",
        polylines::polylines_2d_and_their_vertices,
    ),
    (
        "VertexWidthSignKept",
        polylines::polylines_2d_and_their_vertices,
    ),
    // the leaders
    ("LeaderArrowFromHook", leaders::leaders_read),
    ("LeaderHandlesSwapped", leaders::leaders_read),
    ("BlockOwnedUncounted", tables::block_records),
    ("XrefOwnedCountRead", tables::xref_block_records),
    ("EntryXrefIndexAlways", tables::layers),
    ("LayoutCountRaw", tables::layouts),
    ("LtypeTextBitSwapped", tables::linetypes_and_styles),
    ("DbColorNamesSwapped", tables::book_colours),
    ("StyleBitsSwapped", tables::linetypes_and_styles),
    ("DimScaleAsArrow", tables::dimension_styles),
    ("DimColoursAsShorts", tables::dimension_styles),
    ("LwCountsTrusted", heap::polyline_count_bounded),
    ("HatchCountsTrusted", heap::hatch_count_bounded),
    // the header
    ("HeaderTailUnread", header::header_variables_2004),
    ("HeaderMenuNameSkipped", header::header_variables_2018),
    ("CurrentLayerUnread", header::header_variables_2018),
    // the whole handle stream, the 2007 entry short
    ("EntryStateAsTwoBits", tables::entry_states),
    ("EntryDependentBitIgnored", tables::entry_state_dependent),
    (
        "LayerVisualStyleSkipped",
        tables::layer_without_visual_style_refused,
    ),
    ("TrailingHandlesSkipped", tables::dimension_styles),
    (
        "EntityTrailingHandlesSkipped",
        entities::hatches_dimensions_viewports,
    ),
    // dictionaries, extension records, scales, page setups, the kinds kept whole
    ("DictionaryDefaultIgnored", records::dictionaries),
    ("XrecordTextLengthByte", records::xrecords),
    ("XrecordPointAsReal", records::xrecords),
    ("XrecordObjectsSkipped", records::xrecords),
    ("XrecordBytesAsShorts", records::xrecord_value_types),
    ("ScaleUnitsSwapped", records::scales),
    ("PlotShadeSkipped", records::page_setups),
    ("RawDataShort", records::raw_objects),
    ("RawKindsAsHead", records::objects_read_by_kind),
    ("RawKindsAsHead", records2::objects_kept_whole_or_placed),
    // fields, dictionary variables, groups, styles, image variables, context data
    ("FieldValueLengthAsText", records2::fields),
    ("FieldTailLate", records2::field_tails),
    ("FieldTextReadAsText", records2::field_tails),
    ("FieldListFlagSkipped", records2::field_lists),
    ("DictVarTextAsShort", records2::dictionary_vars),
    ("GroupSelectableSkipped", records2::groups),
    ("MleaderStyleBreakSkipped", records2::mleader_styles),
    ("MleaderStyleOldFormat", records2::mleader_styles),
    ("MleaderStyleTailRefused", records2::mleader_style_tails),
    ("MlineIndexSkipped", records2::mline_styles),
    ("RasterUnitsSkipped", records2::image_variables),
    ("ContextDefaultSkipped", records2::context_datas),
    ("TableGeometryUnknownSkipped", records2::table_geometries),
    ("ViewModeAsByte", records3::views),
    ("ViewUcsAlways", records3::views),
    ("UcsOrthoTypeSkipped", records3::coordinate_systems),
    ("VportUcsIconOneBit", records3::viewport_entries),
    ("SpatialFilterClipAlways", records3::spatial_filters),
    ("TableStyleRowBordersFive", records3::table_styles),
    ("TableStyleUnknownByteSkipped", records3::table_styles),
    ("TableStyleStylesRead", records3::table_styles),
    ("CellStyleMarginsAlways", records3::cell_style_maps),
    ("TableContentMergedSkipped", records3::table_contents),
    (
        "DynamicBlockKindsAsHead",
        records4::dynamic_block_kinds_kept_whole,
    ),
    (
        "EvaluationGraphAsHead",
        records4::evaluation_graph_kept_whole,
    ),
    ("RawCommonUnbounded", records4::reactor_count_bounded),
];

/// A plant's row under the plant: `Err` with what stopped it.
#[cfg(dwg_format_mutants)]
fn under(name: &'static str, row: Row) -> Result<(), String> {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mutant::with(name, row)));
    match r {
        Ok(()) => Ok(()),
        Err(p) => Err(p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .map(|m| m.lines().next().unwrap_or("").chars().take(200).collect())
            .unwrap_or_else(|| "a check stopped it".to_owned())),
    }
}

#[cfg(dwg_format_mutants)]
#[test]
fn every_plant_is_caught_by_its_row() {
    let mut missed = Vec::new();
    for (name, row) in PLANTS {
        // without the plant the row passes
        row();
        match under(name, *row) {
            Ok(()) => missed.push(*name),
            Err(why) => println!("plant {name}: caught: {why}"),
        }
    }
    println!(
        "plants: {} of {} caught",
        PLANTS.len() - missed.len(),
        PLANTS.len()
    );
    assert!(missed.is_empty(), "plants no row caught: {missed:?}");
}
