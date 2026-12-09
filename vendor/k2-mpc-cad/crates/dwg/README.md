# k2-mpc-dwg

Reads DWG files, read-only, for the drawing-model read: the 2004 to 2018 family (`AC1018`,
`AC1024`, `AC1027`, `AC1032`).

The format is read by the standalone DWG format reader, `dwg-format` (`crates/dwg-format`, its
`README.md` lists what it reads and refuses), which knows neither the kit nor the drawing
model. This crate is the mapping between them:

- `drawing::DwgDrawing`: the format-neutral model and the drawing tables, as a source for the
  drawing-model read (`draw header`, `draw page`, through `drawing::draw`);
  `drawing::model_mleader`: a multileader's content as the drawing model's;
- the reader's modules by the same paths as before (`bits`, `crc`, `lz77`, `container`,
  `objects`, `classes`, `frame`, `entities`, `polylines`, `leaders`, `header`, `tables`): the
  reader's types as they are, and each of its functions with the drawing model's refusal
  (`CadError`);
- `error`: the reader's codes as the drawing model's, one for one (`error::from_format`): each
  `DWG-E…` code as itself, and a section missing from the section map (`DWG-E010` in the
  reader) as the model's address not found (`CAD-E010`).

The reader's bit-level types (`bits::Bits`, `frame::Obj`, `frame::Ver`) are the reader's own, so
their methods refuse with its error type, `dwg_format::DwgError`; `error::from_format` maps it.

Every damaged or hostile input is refused with a typed code, and a refusal never quotes file
content. Encrypted or password-protected drawings are refused before any section is read.
Other versions are refused as unsupported.

The format's facts come from the Open Design Specification for .dwg files (version 5.4.1), used
as a source of facts only. The code and its tables are our own, and no text or tables are copied
from it (`PROVENANCE.md`).

## Known limits

- **A true-colour layer's colour number:** the file stores none beside the true colour (its
  colour record's number is 0), so the reader gives the palette's nearest; a program may give
  another nearby number.
- **A spline stored by fit points only:** the file holds its fit points, end tangents and knot
  parameter; the drawing model draws it by interpolating the fit points, where a program
  computes control points of its own, so the two curves can differ slightly (converting the fit
  points and end tangents to control points is a planned follow-up).
- **A viewport's on flag:** read from its status bits; a drawing can mark a viewport on without
  that bit, and where else the file keeps it isn't known yet.
- **A leader's hook line:** the file doesn't store it; the program computes it (a segment of the
  arrow's size along the leader's direction, just before its last point) and its DXF save writes
  it as a vertex. The reader draws the leader's stored points only.

## Tests

This crate's rows: the drawing model from hand-built reads (`tests/drawing.rs`), every refusal
code through this crate's API as it was before the reader stood alone (`tests/codes.rs`), the
mapping one for one and a multileader's content field for field (`tests/adapter.rs`), a host's
calls in the shape a host makes them (`tests/k2_shape.rs`), and every v0.5.0 path and function
signature outside `drawing` (`tests/paths.rs`). Each drawing row has a planted bug it must
catch (`cargo test -p k2-mpc-dwg --features mutants --test mutants`). The reader's own
rows and planted bugs are in `crates/dwg-format`.

Test inputs are held to these conditions:

- **Public sample drawings** are used only as test inputs, and only on our build machines:
  - fetched there, pinned by the source repository's commit;
  - listed in a manifest giving each file's sha256, licence and source URL, with the source's
    licence file kept beside them;
  - never committed, shipped or attached to a job's output: only counts and pass or fail leave
    the machine.
  - A sample folder's own licence or note overrides its repository's licence.
  - Left out: any sample made from someone's real drawing under other terms, and any sample
    with no licence where its folder needs one.
  - The source project's code is not read or copied.
- **A synthetic container builder** may exist in test code only (`cfg(test)` or an unpublished
  dev crate, never in a published crate's files):
  - it writes container structure only (the header, pages, sections and checksums), never
    drawing objects, and never grows into a whole-file generator;
  - it never writes another program's trusted-file marker, or anything that imitates another
    program's writer. A row checks its output for the marker, and a planted bug that writes the
    marker must be caught;
  - its fixtures are generated when the tests run, or committed only as small synthetic files
    we made.
- **One DWG fixture**, `tests/data/draw_sampler.dwg` (the test generator's sampler drawing as
  a 2018 DWG), was made once by our own test tooling, which is not published, and cleared by its
  sha256 before it was committed (`tests/data/MANIFEST.md`). Nothing in this repo writes a DWG
  drawing: the only DWG-writing code is the fuzz seeds' test builder
  (`crates/dwg-format/tests/support/seeds.rs`, run by `crates/dwg-format/tests/fuzz_seeds.rs`,
  test only, never shipped), which writes container structure around bytes the tests choose,
  with no drawing objects. A new file is a new fixture, cleared again.
- **Another DWG reader's command line** may be used only as a referee on our build machines,
  comparing counts.
- **Real-world drawings** we hold privately are read on our test machines for counts only; none
  is committed, shipped or quoted.
