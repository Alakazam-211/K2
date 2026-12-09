# Changelog

All notable changes to this crate. The format follows Keep a Changelog; the versions follow
semantic versioning, with the refusal codes counted as API.

## 0.1.0

The DWG reader as a crate of its own: no dependencies, no `unsafe`.

### Added
- The reader: the 2004 to 2018 family (`AC1018`, `AC1024`, `AC1027`, `AC1032`), read-only. The
  container (the file header, the page and section maps, the data pages, every check made),
  the decompression, the object map and each object's head, the class list, the header
  variables, the entities' fields (43 kinds), the table records and control objects, layouts,
  the draw order, book colours and image definitions (`README.md` lists them).
- Its own refusal type, `DwgError` (code, offset, why, next step), and codes `DWG-E002` to
  `DWG-E009` with the meanings they had in the reader before, plus `DWG-E010`
  (`section_missing`): a section the read asks for is not in the section map.
- A multileader's content as the crate's own type (`leaders::Mleader`, `leaders::Branch`), with
  its bounds (`LINES_MAX`, `POINTS_MAX`).
- Encrypted or password-protected drawings refused before any section is read
  (`DWG-E007`); 2000 and 2007 files, and every other version, refused (`DWG-E008`). Writing
  isn't included.
- A cargo-fuzz target, `fuzz/` (`dwg_read`): a whole file read from any bytes, each object
  by its kind.
- `object::object`: any object of the object map read by its kind (`object::Object`).
- Dictionaries (`DICTIONARY`, `ACDBDICTIONARYWDFLT`) and extension records (`XRECORD`, its
  items typed by group code: `dictionary::value_type`; from the first item of another type,
  the rest kept whole): `dictionary`.
- Annotation scales (`SCALE`) and page setups (`PLOTSETTINGS`, the plot settings a layout
  begins with, `settings::plot_settings`; its handles after the common ones kept whole):
  `settings`.
- `DIMASSOC`, `MATERIAL` and `VISUALSTYLE`, whose fields the specification doesn't give: their
  common data read, the rest kept whole as bits with their length (`raw::RawObject`).
- Fields (`FIELD`, with their value: `field::Value`) and the field list (`FIELDLIST`): `field`.
- Dictionary variables, groups, multileader styles, multiline styles, image definition
  reactors, raster variables and table geometries: `styles`. From 2013, what follows a
  multileader style's fields in the specification is kept whole (`raw::Tail`), as is the rest
  of a field from a value the specification doesn't lay out, or from 2007 a text value
  (`field::Field::stopped_at` names the type).
- Annotative context data (the kinds named `ACDB_…OBJECTCONTEXTDATA_CLASS`): their common
  context data read, their kind's own fields kept whole (`raw::ContextData`). Placeholders read
  for their common data.
- More kinds the specification gives no fields for, kept whole (`object::RAW_KINDS`,
  `object::RAW_PREFIXES`): the section and detail view styles, the wipeout variables, the
  render settings, `SUN`, `DATATABLE`, `PDFDEFINITION`, the associative network and subentity
  managers, and every kind named `AEC_…`, `AECS_…` or `ACSH_…`.
- Named views (`VIEW`), named coordinate systems (`UCS`) and viewport table entries (`VPORT`):
  `tables::view`, `tables::ucs`, `tables::vport`. Spatial filters (`SPATIAL_FILTER`):
  `styles::spatial_filter`.
- Table styles (`TABLESTYLE`, both formats), cell style maps (`CELLSTYLEMAP`) and table
  contents (`TABLECONTENT`), with their content formats, cell styles and custom data: `cells`.
  From 2010 a table style's other cell styles are kept whole after their count
  (`cells::TableStyle::tail`); from 2007 a table content's text value is kept whole from its
  type, as a field's is (`cells::TableContent::tail`, `cells::TableContent::stopped_at`).
- The dynamic-block kinds (`object::DYNAMIC_BLOCK_KINDS`, 26 by name) and the evaluation graph
  (`object::EVALUATION_GRAPH`), whose fields the specification doesn't give: their common data
  read, the rest kept whole (`raw::RawObject`).
- README: a table of the versions read and the drawings refused, with their codes; the
  trademark line.
- `PROVENANCE.md` in the package: what each part was written from.
- The planted bugs come with a test cfg (`dwg_format_mutants`), not a feature: the crate has no
  features.
- The fuzz target's seeds (`fuzz/seeds/`, with their manifest): the fixture and the test
  builder's containers, a row checking they don't drift from it.
