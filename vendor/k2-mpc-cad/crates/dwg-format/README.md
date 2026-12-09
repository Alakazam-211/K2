# dwg-format

Reads DWG files, read-only: the crate has no writing support, and never creates or changes a
file.

| Version | Stamp | This crate |
|---|---|---|
| 2004 | `AC1018` | read |
| 2010 | `AC1024` | read |
| 2013 | `AC1027` | read |
| 2018 | `AC1032` | read |
| 2000 | `AC1015` | refused: `DWG-E008` (`unsupported_version`) |
| 2007 | `AC1021` | refused: `DWG-E008` (`unsupported_version`) |
| any other version | | refused: `DWG-E008` (`unsupported_version`) |
| an encrypted or password-protected drawing, of any version | | refused before any section is read: `DWG-E007` (`encrypted`) |
| no version stamp | | refused: `DWG-E009` (`not_dwg`) |

Pure Rust, no `unsafe`, no dependencies.

## Features

None; no dependencies.

## Usage

```rust,no_run
use dwg_format::{entities, frame::Ver, objects, read_container, read_section, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("drawing.dwg")?;
    let limits = Limits::default();
    let c = read_container(&bytes, &limits)?;
    let ver = Ver::of(&c.version)?;
    let classes = dwg_format::classes::classes(
        &read_section(&bytes, &c, "AcDb:Classes", &limits)?,
        &c.version,
        c.maintenance,
    )?;
    let map = objects::object_map(&read_section(&bytes, &c, "AcDb:Handles", &limits)?, &limits)?;
    let objects = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits)?;
    for e in &map {
        match entities::entity(&objects, e.location, ver, &classes) {
            Ok(ent) => println!("{:X} {}", e.handle, ent.kind),
            Err(refused) => println!("{:X} {}", e.handle, refused.code.id),
        }
    }
    Ok(())
}
```

## What it reads

- `read_container`: the file header (its masked part, its CRC-32, its second copy), the page
  map with its gaps, and the section map;
- `read_section`: one section, each of its pages checked (type, section, data checksum, header
  checksum, start offset) and decompressed;
- `objects::object_map` and `objects::object_head`: the object map (each block's CRC-16) and
  each object's size, type and own handle, its CRC-16 checked; `classes::classes`: the class
  list, its CRC-16 and closing sentinel checked;
- `frame::open`: one object's data, string and handle streams and its extension data;
  `frame::entity_common`: the data and handles every entity begins with;
- `entities::entity`: an entity's kind and fields (LINE, ARC, CIRCLE, POINT, ELLIPSE, SOLID,
  TRACE, 3DFACE, LWPOLYLINE, TEXT, MTEXT, INSERT and MINSERT, ATTRIB, ATTDEF, SEQEND, BLOCK,
  ENDBLK, VIEWPORT, HATCH, the dimension kinds, SPLINE, RAY, XLINE, LEADER, MULTILEADER, the
  old 2D and 3D polylines, face meshes and meshes with their vertices, IMAGE and WIPEOUT (their
  geometry and clip; an image file is never opened); every other kind for its common data); a
  kind's read must end exactly at its data's end;
- `leaders`: a leader's fields (its points, path type, arrowhead flag, what it annotates and its
  dimension style); a multileader's fields with its annotation context (its leaders, then its
  text or block content), into its content (`leaders::Mleader`);
- `tables`: the control objects, layers, linetypes, text styles, registered applications,
  dimension styles (every setting read), block records, layouts, named views, named
  coordinate systems, viewport table entries, the draw order, book colours, and image
  definitions (their image files' paths, as written);
- `header::header`: the header variables (every one read, in their order by version; the
  settings, units, model space's extents, the next handle and the current layer kept);
  `header::measurement`: the measurement system;
- the bit-coded values the sections are written in, the CRC-16, CRC-32 and page checksum, and
  the decompression, within hard bounds (`Limits`: the file, a page, a section, the object map);
- `dictionary`: dictionaries (and the kind with a default entry), their entries in order; and
  extension records, their items typed by group code (texts, points, reals, integers of 1, 2,
  4 and 8 bytes) up to the first item of another type, which is kept whole with the rest;
- `settings`: annotation scales, and page setups (the plot settings a layout begins with);
- `field`: fields (their code, child fields and objects, evaluation state, value and child
  values; a value of a type whose layout the specification doesn't give ends the read, and the
  rest is kept whole, as does from 2007 a text value: the specification gives it as a text,
  and in a field and a table content's cells alike that reading didn't end at the object's
  data end) and the field list;
- `styles`: dictionary variables, groups, multileader and multiline styles, image definition
  reactors, raster variables, table geometries and spatial filters (from 2013 a multileader
  style holds more after the fields the specification gives, which end with 2010's; that
  rest is kept whole);
- `cells`: table styles (before 2010 their row styles; from 2010 their table cell style, the
  other cell styles kept whole after their count: the specification's layout of them doesn't
  hold there), cell style maps, and table contents (columns, rows, cells and their contents,
  merged ranges; a value whose layout the specification doesn't give, or from 2007 a text
  value, ends the read, and the rest is kept whole). Table contents are checked by this
  crate's own strict read, walk and stream accounting only: no outside reader names them;
- `raw::context_data`: annotative context data, its common context data read and its kind's
  own fields kept whole;
- `object::object`: any object of the object map, read by its kind (a placeholder has only its
  common data).

Objects whose kind's fields the specification doesn't give are read for their common data,
and the rest of their data, string and handle streams is kept whole, as bits with their length
(`raw::RawObject`): `DIMASSOC`, `MATERIAL`, `VISUALSTYLE`, the section and detail view styles,
the wipeout variables, the render settings, `SUN`, `DATATABLE`, `PDFDEFINITION`, the
associative network and subentity managers, and every kind named `AEC_…`, `AECS_…` (objects
of vertical applications) or `ACSH_…` (solid history) (`object::RAW_KINDS`,
`object::RAW_PREFIXES`). The dynamic-block kinds (their parameters, grips, actions, grip
locations, representation data and purge preventer: `object::DYNAMIC_BLOCK_KINDS`, by name) and
the evaluation graph (`object::EVALUATION_GRAPH`) are kept whole the same way: the
specification lays none of them out. Objects of other kinds, a kind these lists don't name
among them, are read for their head only: size, type, handle and CRC-16.

Where the public sample drawings disagree with the specification, the reader follows the
samples, and the code says so at each place: no links bit in an entity's common data, a
graphic's size in three plain bits, a book colour carrying no true colour, no external
reference index in a table entry from 2007, a layout's viewport count as a `BL`, a count of
further handles in the dimension style table, a linetype element's text and shape bits (2 and
4, as DXF has them), a text style's shape-file flag before its vertical flag, a 2018 multiline
text's column height stored as minus the text's extent where it isn't set (read as 0), a
multileader's arrowhead list up to 2007 only (its block labels in every version), a leader's
text box height and width up to 2007 only, a dimension style's three dimension colours as
object colours, a 2018 multi-line attribute's embedded multiline text beginning with the data
every entity has from its entity mode (no graphic flag), a 2004 extension record's text length
as a short before its code page byte, a dictionary variable's text as a `TV` (the specification
gives a `BS`), a 2004 multileader style's two new-format fields whenever it has extension data
(the specification names one application's). A field's value string length is read as a `BL`,
as its DXF group code (an integer's) gives, where the specification gives a text. The 2004
header ends with the four shorts the specification lists last, then fewer than 8 bits of
padding; from 2007 the header's read ends exactly at its data's end.

## What it refuses

Every refusal is a typed `DwgError` with a stable code (`error`), a byte offset where it is
about one, a reason and a next step; a refusal never quotes file content. The codes are part of
the API: an id keeps its meaning.

| Code | Name | What |
|---|---|---|
| `DWG-E002` | `truncated` | a read past the end of its bytes |
| `DWG-E003` | `bad_value` | a value no writer makes |
| `DWG-E004` | `bad_stream` | a compressed stream that can't be decompressed |
| `DWG-E005` | `over_bound` | over a reader limit, or a page decompressing past its declared size |
| `DWG-E006` | `bad_container` | a container that doesn't hold together (an id, a CRC, a checksum, a map) |
| `DWG-E007` | `encrypted` | an encrypted or password-protected drawing |
| `DWG-E008` | `unsupported_version` | a version this crate doesn't read: 2000, 2007, any other |
| `DWG-E009` | `not_dwg` | not a DWG file: no version stamp |
| `DWG-E010` | `section_missing` | a section the read asks for is not in the section map |

Encrypted or password-protected drawings (the security flags set, an encrypted section, a
security section) are refused before any section is read. It makes no claim of compatibility
with any other program.

## Known limits

- **A viewport's on flag:** read from its status bits; a drawing can mark a viewport on without
  that bit.
- **A leader's hook line:** the file doesn't store it; the reader gives the leader's stored
  points only.

## How it is checked

- **Rows on hand-written bytes:** bit fields packed in the test, published check values for the
  checks, compressed streams written by hand, synthetic containers from the test builder in
  `tests/support/container.rs`, and single objects whose fields each row packs itself
  (`tests/support/object.rs` puts the size fields and CRC-16 around them). The hostile-input
  rows measure the heap with a counting allocator.
- **Planted bugs:** each row has a planted bug it must catch
  (`RUSTFLAGS="--cfg dwg_format_mutants" cargo test -p dwg-format --test mutants`; a test cfg,
  not a feature: without it the run fails, saying the plants aren't active).
- **Fuzzing:** a cargo-fuzz target (`fuzz/`, `dwg_read`) reads whole files from any bytes: the
  container, then every object. Its seeds (`fuzz/seeds/`) are the fixture and the test builder's
  containers, each version stamp among them; a row checks each is what the builder writes.
- **On our test machines, beside the rows:** public sample drawings (fetched there, pinned by
  their source's commit and sha256, never committed or shipped) are read and their per-kind
  counts compared with another DWG reader's command line, run as a separate program; one
  sample's drawing, read through this crate, is compared row by row with our DXF reader's read
  of the same drawing as saved to DXF by the program that wrote it; and a strict check reads
  every object to its data's end and every handle stream to its padding.
- **Test inputs:** the synthetic container builder lives in test code only, writes container
  structure only (never drawing objects), and never writes another program's trusted-file
  marker. Real-world drawings we hold privately are read on our test machines for counts only;
  none is committed, shipped or quoted.

`cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check` and
`RUSTDOCFLAGS="-D warnings" cargo doc` run on every change.

## Sources

The format's facts come from the Open Design Specification for .dwg files (version 5.4.1),
used as a source of facts only, with the group codes' value types from the DXF reference read as
a specification. The code and its tables are our own, and no text or tables are copied from
either. No other DWG reader's code is a source. What each part was written from:
[`PROVENANCE.md`](PROVENANCE.md).

## Minimum Rust version

Rust 1.85.

## Licence

MIT OR Apache-2.0, at your option (`LICENSE-MIT`, `LICENSE-APACHE`).

## Security

Report a security issue privately, never in a public issue: see `SECURITY.md`.

## Trademarks

DWG is a trademark of Autodesk, Inc. This crate is an independent implementation and isn't affiliated with or endorsed by Autodesk.
