# Provenance

What each part of this repo was written from. Everything here is our own Rust, written by us;
no code, text, tables or figures are copied from another project or document, but for one table
of data: the colour-number palette (its row below).

| Part | Written from |
|---|---|
| `crates/cad-model` (the drawing model, its structure index, the shared reads, box geometry) | our own design; the kit's documented index and result shapes (`k2-mpc-base`). The box geometry (arcs, bulged segments, the arbitrary-axis frame, ellipses) is worked out from the geometry itself, in our own code |
| `crates/dxf/src/token.rs` (the tokenizer) | the DXF reference, read as a specification for the file's code/value line structure; our own code |
| `crates/dxf/src/codes.rs` (the group-code value types) | our own table, written in our own words from the DXF reference's group-code ranges, read as a specification |
| `crates/dxf/src/structure.rs`, `convert.rs` (sections, tables, blocks, entities, followers, each kind's geometry codes) | the DXF reference, read as a specification; our own code and tables |
| `crates/dxf/src/verbs.rs` (the DXF reads and `check`) | our own design |
| `crates/dxf/src/testgen.rs` (the test drawing generator) | our own code; it writes neutral test drawings with no user, machine or path names |
| `crates/dwg-format` (the format reader: its sources, its tests' support, its fuzz target) | `crates/dwg-format/PROVENANCE.md`, which ships with the crate |
| `crates/dwg/src/drawing.rs` (the format-neutral model and drawing tables from a DWG file) | our own code, mapping to the drawing model the way the DXF reader does |
| `crates/dwg/src/lib.rs`, `error.rs` (the format reader's functions with the drawing model's refusals, and its codes mapped one for one) | our own code |
| `crates/cad-measure/src/coverage.rs` (the coverage count) | our own test code; never shipped |
| `crates/dwg-format` and `crates/dwg` as a whole | written without reading or running any other DWG reader's code; no other project's DWG code is a source |
| `crates/cad-model/src/draw` (the drawing-model read: style resolution, text placement, the multiline text parser, spline and hatch tessellation, paging) | our own design and code; the inheritance rules and inline codes from the DXF reference, read as a specification |
| `crates/cad-model/src/draw/aci.rs` (`TABLE`, the colour-number palette) | **data taken from ezdxf** (MIT licence, notice in `NOTICE.md`): `DXF_DEFAULT_COLORS` in `src/ezdxf/colors.py`, ezdxf 1.4.2, commit 8240df5793daf2fd7db95d118a78e17ec92043ec (the file's SHA-256 2dc20b764a7ca766f9719f954974e46348595669a4ae8eb7dd4da512e0ed16fb). The 256 values only; no code. The drawn-values referee checks every entry against ezdxf when it runs |
| `crates/dxf/src/draw.rs` (each kind's raw drawing values, the tables the drawing-model read uses) | the DXF reference, read as a specification; our own code |
| `crates/dxf/src/edit/` (the edit verbs: the planner, the writer, the rules, the self-check, exact decimal numbers) | our own code, written from the DXF reference read as a specification. The writer makes byte patches keyed by handle: value lines replaced, whole pairs inserted or removed, every other byte the input's; new handles above every handle the file owns or points at. No header field is written except `$HANDSEED`, and no identity is written: no `$LASTSAVEDBY`, no GUID, no clock and no application identity |
| `scripts/referee/ezdxf-edits.py` (the edit verbs' referee) | our own test code: test-only, run on test machines, its output compared (`cad-measure edit-referee`), never shipped. It runs ezdxf as a separate program, pinned in `scripts/referee/requirements.txt` |
| `crates/dwg/tests/data/draw_sampler.dwg` (the one DWG fixture; its manifest beside it) | draw_sampler.dwg: made by dwg-fixture-gen (our own test tooling, not published, commit 5358cb1b529daa3087c4fa3b1301c89a5d19f703) from our own drawing (k2_mpc_dxf::testgen::draw_sampler, R2018, from the CAD pack v0.3.0), not by any vendor's software. Nothing in this repo writes a DWG drawing: the only DWG-writing code is the fuzz seeds' test builder (`crates/dwg-format/tests/support/seeds.rs`, run by `crates/dwg-format/tests/fuzz_seeds.rs`, test only, never shipped), which writes container structure around bytes the tests choose, with no drawing objects. |
| tests, plants, fuzz properties | our own |

**Not used as sources:** no other DXF or DWG reader's or writer's source code is read or ported
for this repo, but for the palette's one data file named above. In particular:

- **The Open Design Specification for .dwg files** (5.4.1) is a source of facts only: our own
  tables and code, citing its sections; it is never committed, shipped or quoted.
- **ACadSharp** (MIT) may be studied only, and any port would be cleared first: nothing in this
  repo is ported from it. Its repository's public sample drawings are test inputs on test
  machines, by reference only (pinned commit, sha256, licence), never committed.
- **Real-world drawings** we hold privately are read on our test machines for counts only; none
  is committed, shipped or quoted.
- **cadkit-dwg**: the DWG reader was written without reading or running it.
- **LibreDWG** is not a source: nobody working on this repo reads its source code. Its
  command-line tools run only as a test referee (below).

**Test referees** (ezdxf; LibreDWG's command-line tools; a DXF program's re-saves, where used)
run as separate processes on test machines, are pinned by version and checksum, and are never
shipped, vendored or linked; only their outputs are compared, and those outputs stay off the
repo.
