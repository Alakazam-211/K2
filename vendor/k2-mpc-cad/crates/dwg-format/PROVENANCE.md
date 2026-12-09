# Provenance

What each part of this crate was written from. Everything here is our own Rust, written by us; no
code, text or tables are copied from another project or document.

| Part | Written from |
|---|---|
| `src/bits.rs` (the bit-coded values) | the Open Design Specification for .dwg files 5.4.1, its chapter on bit codes and data definitions, read as a source of facts; our own code |
| `src/crc.rs` (the CRC-16, the CRC-32, the page checksum) | the same specification, its chapters on the 2004 file format and the object map, as facts; our own code, checked against published check values |
| `src/lz77.rs` (the container's decompression) | the same specification, its chapter on the 2004 file format's compression, as facts; our own code |
| `src/container.rs` (the file header, the page and section maps, the data pages) | the same specification, its chapter on the 2004 file format, as facts; our own code |
| `src/objects.rs`, `classes.rs` (the object map, objects' heads, the class list) | the same specification, its chapters on the object map, the objects' common data and the classes section, as facts; our own code |
| `src/frame.rs`, `entities.rs`, `tables.rs` (objects' streams, extension data, the entities' common data, each entity kind's and table object's fields, the type numbers) | the same specification, its chapters on the objects' and entities' common data, the extension data and the object prescriptions, as facts; our own code and tables. Where the public sample drawings disagree with it, the samples' facts are followed and each is noted in the code |
| `src/error.rs`, `mutant.rs`, `lib.rs` (the format reader's refusals, its planted-bug switch, its bounds) | our own code |
| `src/dictionary.rs` (dictionaries, extension records) | the same specification, its sections on the DICTIONARY, DICTIONARYWDFLT and XRECORD objects, as facts, and the group codes' value types from the DXF reference read as a specification; our own code; where the public samples disagree with it, the samples: a 2004 extension record's text length is read as a short, where the specification gives a byte (README lists it) |
| `src/field.rs` (fields, their values, the field list) | the same specification, its sections on the FIELD and FIELDLIST objects and on the value they hold, as facts, and the group codes' value types from the DXF reference read as a specification; our own code; a value string's length is read as a `BL`, as its group code gives, where the specification gives a text (README lists it), each field checked against its own declared data end; from 2007 a text value is kept whole from its type: the specification's reading of it (a text, its section on the value) didn't end at the data end where one was met, and no other reading it allows did |
| `src/styles.rs` (dictionary variables, groups, multileader and multiline styles, image definition reactors, raster variables, table geometries, spatial filters) | the same specification, its sections on these objects, as facts; our own code; where the public samples disagree with it, the samples: a dictionary variable's text as a `TV`, a 2004 multileader style's new-format fields on any extension data (README lists both), each checked against the objects' own declared data ends; from 2013, what follows a multileader style's last 2010 field is kept whole, never read as fields (the 2018 sample's ASCII save, as a sample fact, shows one group after those fields, where every 2013 and 2018 style holds one more data bit) |
| `src/cells.rs` (table styles, cell style maps, table contents, their content formats, cell styles and custom data) | the same specification, its sections on the TABLESTYLE (both formats), CELLSTYLEMAP and TABLECONTENT objects, the content format, the cell style, the custom data collection, the cell content geometry and the value, as facts; our own code; from 2010 a table style's other cell styles are kept whole after their count, and from 2007 a table content's text value is kept whole from its type: the specification's reading of each didn't end at the objects' own declared data ends, and no other reading it allows did (README lists both); table contents are checked by this crate's own strict read, walk and stream accounting only: no outside reader names them |
| `src/settings.rs` (annotation scales, page setups) | the same specification, its sections on the SCALE and LAYOUT objects (a layout's plot settings), as facts; our own code |
| `src/raw.rs`, `object.rs` (what the specification leaves undefined, kept whole; any object read by its kind) | the same specification, its section on the common non-entity object format and on the object context data, as facts; our own code; the dynamic-block kinds and the evaluation graph are kept whole because the specification lays none of them out: a search of its section headings for block, grip, action, parameter, representation, purge, dynamic, evaluation and graph finds only the block entity, block control and block header, and a search of its whole text for "evaluation graph", "dynamic block" and the class names finds nothing; the kinds are listed by name, as met in the samples |
| `fuzz/` (the format reader's fuzz target) | our own test code; never shipped |
| `tests/support/object.rs` (hand-made object bytes for the rows) | our own test code: one object's size fields and CRC-16 around the bit fields each row packs; never a drawing, a section or a file |
| `tests/support/container.rs` (the test container builder) | our own test code: container structure only around bytes the tests choose, no drawing objects; its app-info holds only our own generic writer name |
| `fuzz/seeds/` (the fuzz target's seeds; their manifest beside them) | written by our own test builder (`tests/support/seeds.rs`, `tests/fuzz_seeds.rs`), and a copy of the one DWG fixture; `tests/seeds.rs` checks each is what the builder writes; never a fuzzer's input, a crash input or anyone's drawing |
| `dwg-format` as a whole | written without reading or running any other DWG reader's code; no other project's DWG code is a source |
| tests, plants, fuzz properties | our own |

**Not used as sources:** no other DWG reader's or writer's source code is read or ported for this
crate. In particular:

- **The Open Design Specification for .dwg files** (5.4.1) is a source of facts only: our own
  tables and code, citing its sections; it is never committed, shipped or quoted.
- **ACadSharp** (MIT) may be studied only, and any port would be cleared first: nothing in this
  crate is ported from it. Its repository's public sample drawings are test inputs on test
  machines, by reference only (pinned commit, sha256, licence), never committed.
- **Real-world drawings** we hold privately are read on our test machines for counts only; none
  is committed, shipped or quoted.
- **cadkit-dwg**: this crate was written without reading or running it.
- **LibreDWG** is not a source: nobody working on this crate reads its source code. Its
  command-line tools run only as a test referee (below).

**Test referees** (LibreDWG's command-line tools) run as separate processes on test machines, are
pinned by version and checksum, and are never shipped, vendored or linked; only their outputs
are compared, and those outputs stay off the repo.
