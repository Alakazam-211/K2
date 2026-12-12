# k2-mpc-cad

2D drawings for the multiplayer kit (`k2-mpc-base`): a tier-0 type pack with a structure index,
so people and agents can read a drawing by handle, see what changed between versions and who
changed it, and comment on or claim parts of it.

The repo holds:
- **`crates/cad-model`** (`k2-mpc-cad-model`): a format-neutral model of a drawing (entities by
  handle, layers, blocks, attributes, external references), its structure index, and the reads
  every drawing format shares;
- **`crates/dxf`** (`k2-mpc-dxf`): reads ASCII DXF files into that model, byte-exact;
- **`crates/dwg-format`** (`dwg-format`): reads DWG files (the 2004 to 2018 family), read-only,
  with typed refusals: the container, the header variables, the classes, the objects, the
  entities and tables. It stands alone: no kit, no drawing model, no dependencies
  (`crates/dwg-format/README.md`);
- **`crates/dwg`** (`k2-mpc-dwg`): the DWG reader for the drawing model: the format reader's
  reads with the model's refusals, and the drawing-model read (`draw header`, `draw page`)
  (`crates/dwg/README.md`).

## What it reads

- **Every ASCII DXF version** from R12 (AC1009) to 2018 (AC1032). Binary DXF is refused, typed.
- **The tokens, byte-exact.** The tokenizer keeps each group code and value with its exact byte
  range: line endings per line, code padding, `999` comments, a byte-order mark and bytes after
  the end marker. Writing the tokens back gives the input's bytes, always.
- **The structure index** (one per version):

  | Node | Key | Parent | Name |
  |---|---|---|---|
  | the drawing | `@doc:<format>` (`@doc:dxf`) | none | the file's version (`AC1027`) |
  | a layer | `@h:<handle>` | the drawing | the layer's name |
  | model space, a layout, a block | `@h:<block record handle>` | the drawing | its name |
  | an entity | `@h:<handle>` | its owner | its kind (`LINE`) |

  Defaults are left out of what is stored (an entity's `bbox_q` when `exact`, its `edit` when
  `1`, its kind, which is its name); `k2_mpc_cad_model::index::with_defaults` gives them back.
  An entity's own facts are its fields: `layer`, `layer_key` (the layer record it names),
  `color`, `rgb`, `ltype`, `lw`, `alpha`, `geom` (a digest of its geometry, followers
  included), `bbox`, and its text. A block reference's attributes are fields of their own
  (index format 4): `att.<tag>`, the tag in lower case, a byte other than a letter, digit or `_`
  written `-xx`, a repeated tag's second `.2` (`att.device`, `att.device.2`,
  `att.room-2eno` for `ROOM.NO`); none is its text. A reference whose tags can't each be named (a
  name over 64 bytes, or over 200 attributes) keeps them as its text, `TAG=value` lines. A node
  never carries counts over other records: those are computed by the read verbs on each read.
- **Handles** are normalised: leading zeros dropped, upper case. A file without handles gets keys
  minted by the kit.

- **Block references, resolved.** A reference to the anonymous block that draws a dynamic block
  as it is set goes by the dynamic block's own name (`block`), the anonymous one beside it
  (`anon_block`); `attrib find --block` matches either, and `block list --anon` names the
  dynamic block each anonymous one draws (`dynamic_of`). An external reference's block carries
  its path as written (`path`). A reference's scale and rotation are kept, so its block's
  geometry can be placed (`Doc::place`, `Doc::placed_axis`).
- **Leaders.** A leader's points, its arrow first, and the handle of the text it points to; a
  multileader's every leader line from its arrow to its landing (at most 64 lines and 4,096
  points), and its own text as written (found by `text find`; `leader::plain` reads it without
  its inline codes) and where it sits.

## Read verbs

Each is a pure function of one version's bytes, with typed data. The shape's name says whether it
is shared by every drawing format (`cad.drawing/1`, `cad.layer-list/1`, `cad.block-list/1`,
`cad.entity-find/1`, `cad.text-find/1`) or the DXF reader's own (`dxf.header/1`, `dxf.check/1`):

| Verb | Answers |
|---|---|
| `drawing info` | version, encoding, line endings, units, extents (the header's and computed), counts, handle health, what is editable |
| `layer list [--unused]` | each layer with its switches and the entities on it |
| `block list [--unused] [--anon]` | each block with its base point and its inserts, direct and nested |
| `entity find [--layer L] [--kind K] [--in model\|paper\|@h:B] [--window x0,y0,x1,y1 \| --crossing x0,y0,x1,y1] [--after @h:H] [--limit N] \| [--all]` | handles, kind, layer, box |
| `text find --contains S [--layer L] [--case] [--after @h:H] [--limit N] \| [--all]` | text, multiline text and attribute matches |
| `header get $VAR…` | header variables as written |
| `check [--writeback]` | structure, handle, reference and header findings; with `--writeback`, a byte-exact write-back self-test |
| `draw header --version N` | everything a viewer needs before drawing (`cad.drawing.header/1`), below |
| `draw page --version N --space S [--cursor C]` | one page of a space's entities, resolved for drawing (`cad.drawing.page/1`), below |

Every read that returns coordinates gives the drawing's units with them.

**Finds page in handle order** (`entity find`, `text find`, `attrib find`): rows come by handle,
those without one last, in file order. `--after ADDR` is a place, not a lookup: the next page
starts past it whether or not it is still there, so a page loop under other writers sees each
handle at most once and ends (a deleted anchor is no refusal; a new entity shows on a later
page). Limit: an entity that starts matching behind the cursor (moved into the window) isn't
seen; `--all` gives one version's every match in one call, and says which version (`version` in
its data, and its last line), and refuses past 10,000 (`DXF-E014`). The text carries rows
only: the next call is in the data (`next`), and the kit hands it to the host in text too
(`ToolOutput::next_call`), for the host to show.

**Inside the kit**, each read verb is a blob verb (`BlobPack::verbs`) run through
`BlobSession::run_tool` on the version the kit hands it; its data names its shape (`schema`) and,
for a paged read, the next call (`next`, and `BlobVerbOut::next_page` for the kit). `draw header`
and `draw page` take that version as their `--version` (another is refused). The pack's refusals
are listed by id (`BlobPack::errors`): the reader's `DXF-E001` to `DXF-E003`, and the shared
model's `CAD-E0nn` under the pack's name as `DXF-E0nn`.

**Holds** (claims on nodes) reach, under `ClaimPolicy::Respect`: on a layer, every entity on it;
on a block definition, model space or a layout, everything in it; on anything else, the node.

## Edit verbs (DXF)

Each is a pure function of one version's bytes and its arguments to a **plan**, the byte ranges
to replace, which the kit applies (its tier-0 verb path): every byte outside the ranges is the
input's. Each is `merge: pack` (the unit merge covers it) and reads the version whole.

| Verb | Changes | Word |
|---|---|---|
| `attrib set @h:INSERT --tag T --value V [--nth N]` | one attribute's value (a dynamic block's reference too) | `set` |
| `entity set @h:E… [--layer L] [--color N\|bylayer\|byblock] [--rgb #rrggbb] [--ltype NAME\|bylayer\|byblock]` | display properties; a colour number drops the true colour | `changed` |
| `entity move @h:E… --by dx,dy [--unit U] [--origin x,y]` | each point of each entity and its followers | `moved` |
| `entity add line\|circle\|arc\|polyline\|text … [--unit U] [--origin x,y] [--layer L] [--color N] [--ltype NAME] [--in model\|paper\|@h:LAYOUT]` | one new entity | `added` |
| `entity add rect --from x,y --to x,y [--rotate DEG]`, `entity add door --hinge x,y --width W --wall DEG --swing left\|right [--open DEG]`, `entity add stair --from x,y --to x,y --width W --treads N [--no-arrow]`, each with the common flags of `entity add` | a drawn shape, its entities in one plan (one version, one undo step): a rect is one closed polyline; a door an arc (the swing) and a line (the open leaf); a stair a closed outline, N−1 treads and an arrow | `added` |
| `entity delete @h:E…`, or `entity delete --window x0,y0,x1,y1\|--crossing x0,y0,x1,y1 [--layer L] [--kind K] [--in …] [--origin x,y] [--mine] --count N` | the entities, their followers, what they own and their draw-order rows; a selector resolves once, on the version planned, as `entity find` does with the same flags, kept with `--mine` to the entities whose last change was the caller's (from the doc's history, settled; in a session only), and must match exactly N (`DXF-E055` otherwise: nothing is planned; `--dry-run` lists what it matches) | `deleted` |
| `entity rotate @h:E… --by DEG --about x,y [--unit U] [--origin x,y]` | points turned about the centre, directions turned, angles plus DEG (written in where missing); quarter turns exact in decimal | `rotated` |
| `entity scale @h:E… --factor F --about x,y [--unit U] [--origin x,y]` | points from the centre by F (z from 0), radii, heights, widths, a reference's scales (written in where missing); exact in decimal where it can be | `scaled` |
| `block insert --block NAME\|@h:B --at x,y [--unit U] [--origin x,y] [--rotate DEG] [--scale S] [--attr TAG=VALUE]… [--layer L] [--color N] [--ltype NAME] [--in …]` | a new block reference with an attribute per settable definition, placed as the reference places its block; the block record's reference list gains it | `inserted` |
| `text set @h:TEXT [--value S] [--rotate DEG]` (one at least) | a single-line text's value; its angle, absolute degrees counter-clockwise (its `50`, written in after the value when missing; only `50` is written); aligned and fit text refuse `--rotate` (`DXF-E021`: `entity rotate` turns them) | `edited` |
| `layer add NAME [--color 1-255] [--ltype NAME] [--lineweight N\|default]` | a new layer record after the last (on, thawed, unlocked; colour 7, `Continuous` and the default lineweight unless given) | `added` |
| `layer set NAME\|@h:L [--color N] [--ltype NAME] [--lineweight N\|default] [--on\|--off] [--freeze\|--thaw] [--lock\|--unlock]` | the layer's facts; a colour number drops the true colour; on and off are the colour's sign | `changed` |
| `layer rename OLD\|@h:L NEW` | the layer's name and every reference to it: entities wherever they are (attributes and vertices too), a block definition's own layer, `$CLAYER`, a `1003` in extension data; a reference it can't write refuses | `renamed` |

**What a plan writes.** Value lines (never a code line or a line ending), whole pairs inserted
before a pair, whole pairs removed; new pairs in the file's own style (code padding, line
endings). A move adds in decimal on the file's own tokens (`1.1 + 0.1` is `1.2`); vectors (an
ellipse's major axis, a multiline text's direction), radii and angles are not points. Text is
written as the file writes it: UTF-8 from 2007 on; before, code page 1252 with `\U+XXXX` for a
character it lacks. A new handle is above every handle the file owns or points at.
**`$HANDSEED` is a floor no verb lets fall:** every verb that creates or removes a handle (an
add, a delete, a block insert, a layer add) leaves it above every handle the file had and every
one it created, and writes it in the file's own style at the end of the header when the file
has none; so a deleted handle is never minted again, whatever `$HANDSEED` the file came with.
Nothing else in the header is written, so the same call on the same bytes plans the same bytes
(the dry run's digest is the real run's).

**Handles another program drops: the doc's mint floor.** Another program saving the file may
drop the top entity and write a low `$HANDSEED`, or none. In a session the kit keeps the doc's
mint floor, the highest handle any indexed version held (each index reports its version's), and
never lowers it; the verbs mint above it as well as above the file's own handles. **Known
limit:** a version the kit never indexed (an outside save overwritten before its index job
ran), or a plan on bytes alone, adds nothing to the floor; and another program may still reuse
a handle in its own save, which we can't stop. What we guarantee is that the verbs never mint a
handle an indexed version of the doc has held.

**Units.** A geometry verb's numbers are in the drawing's unit and are written as given: nothing
is converted, ever. `--unit U` may be left out: the drawing's own unit then applies (`$INSUNITS`
only, never `$MEASUREMENT`), or drawing units when it names none (`$INSUNITS` 0, absent, or a
code no table names). A given `--unit` is still checked (`DXF-E022`); `drawing` is for a drawing
that names no unit. The plan says which unit applied: `unit` in its data (`word`, `insunits`,
`given`), and, when `--unit` was left out, its line (`added @h:B02 (line); units=mm from
$INSUNITS`, or `units=drawing (unitless)`).

**Shapes.** `entity add rect`, `door` and `stair` each write plain entities in one plan, so a
shape is one version and one undo step, and the line lists every handle (`added @h:30 @h:31
(door: ARC, LINE)`). A rect's corners are `from`, `(to.x, from.y)`, `to` and `(from.x, to.y)`,
turned about `from` by `--rotate`; it needs a width and a height. A door's `--wall` is the
direction from the hinge to the latch jamb; `left` opens counter-clockwise (the leaf at
`wall + open`), `right` clockwise (at `wall − open`); `--open` is 90 when left out, above 0 and
at most 180. The hinge, the wall and the swing have no default. A stair's outline is W wide
along the run from `from` to `to`, with N−1 treads at even steps (N from 1 to 200) and an arrow
whose tip is `to`, its head a quarter of the smaller of W and the run; `--no-arrow` leaves the
arrow out. Quarter turns are exact in decimal; other angles, and a slanted stair's offsets, are
computed in `f64` and written as the shortest decimal that reads back.

**Origin.** `--origin x,y` (in the drawing's unit) is added to each point a geometry call takes
(`--from`, `--to`, `--center`, `--points`, `--at`, `--about`, `--hinge`), never to a delta
(`--by`), a size or an angle. The file holds absolute coordinates, offset once; reads and the
plan's line stay absolute, and the plan's data echoes `origin`. It belongs to the call: the
drawing's `$UCSORG` is never written and no verb keeps it, so a host that keeps an origin for a
session adds `--origin` to each call, and each call's record shows it.

**The self-check.** Before a plan returns, the pack reads its own output and checks (a) the pair
count, (b) every unit the plan didn't name byte for byte (a header variable it names may be
new), (c) every value it meant, (d) new handles above the highest, and `$HANDSEED` above them and
above every handle the file had, (e) no pointer to what it removed, (f) the edit rules on what it
changed. A failure is `DXF-E090`, and nothing is planned.

**Agents change a drawing through these verbs only**: an agent's whole-file write is refused
(`MPC-E715`, `AgentWrites::VerbsOnly`); a person's isn't.

**The rules** are the same for a person and an agent (a hold refuses an agent only):

| Id | Name | When |
|---|---|---|
| `DXF-E020` | `layer_missing` | `--layer`, or a layer verb, names no layer |
| `DXF-E021` | `entity_not_editable` | a kind or state the verbs don't change (hatch, dimension, leader, viewport, solid, image, embedded object, its own frame, reactors, unknown) |
| `DXF-E022` | `unit_mismatch` | a given `--unit` isn't the drawing's (left out, the drawing's own applies) |
| `DXF-E027` | `referenced` | a delete of what another object points at, which the pack can't mend |
| `DXF-E030` | `name_taken` | a layer name another layer has (case-insensitive) |
| `DXF-E031` | `name_protected` | a rename of layer `0`, `Defpoints` or an external reference's layer, or to `0` or `Defpoints` |
| `DXF-E032` | `name_ref_unknown` | a rename when the old name is named where the pack can't write it (an object, a table entry, another header variable, another application's object) |
| `DXF-E033` | `name_not_encodable` | a name the file's code page can't hold (before 2007) |
| `DXF-E034` | `current_layer` | freezing the current layer (`$CLAYER`) |
| `DXF-E035` | `name_invalid` | an empty name, a space at either end, a control character or one of `< > / \ " : ; ? * \| , =` and the backquote, over 255 bytes |
| `DXF-E040` | `version_unsupported` | a drawing before DXF 2000 (AC1015) |
| `DXF-E041` | `handles_off` | no handles, an entity or object without one, or a handle twice |
| `DXF-E042` | `external_reference` | an external reference's entity or layer |
| `DXF-E043` | `proxy` | another application's object |
| `DXF-E044` | `dynamic_geometry` | inside a dynamic block's definition or drawn form |
| `DXF-E045` | `layer_locked` | on a locked layer, or put on one |
| `DXF-E046` | `in_block_definition` | inside a block definition |
| `DXF-E047` | `attrib_missing` | no attribute with that tag |
| `DXF-E048` | `attrib_driven` | the attribute's value is a field |
| `DXF-E049` | `attrib_multiline` | a multi-line attribute (2018) |
| `DXF-E051` | `block_not_insertable` | `block insert` of a block that is missing, an external reference, a layout, anonymous or annotative |
| `DXF-E050` | `edit_too_many` | over 10,000 entities in one call |
| `DXF-E053` | `table_entry_missing` | a linetype or text style the drawing lacks |
| `DXF-E054` | `value_not_writable` | a line break, a control character, over 255 bytes |
| `DXF-E055` | `selection_count` | a selector delete matched another number than its `--count` (exit 1: the drawing changed since the count, or the count is off) |
| `DXF-E090` | `self_check` | the output didn't read back as planned |

**Beside other changes.** Two calls from one version (`--base`) land unless they change the same
field of one entity: geometry, layer, colour, linetype, text and each attribute of a block
reference (by tag) are fields apart, so two attribute values of one reference land when their
tags differ and overlap when the tag is the same. A layer's facts are fields apart too (colour, on or off,
frozen, locked, linetype, lineweight), so two agents changing one layer's different facts both
land; a rename, or a true colour, changes the layer as a whole and overlaps any other change to
it. An app's save over a verb's write merges by unit and field when the host has
noted the version the app opened; without that, both are kept. DWG files are read only.

**An empty drawing to start from.** `k2_mpc_dxf::template::empty_doc(&EmptyDoc)` writes a DXF
2018 drawing with the units and starting layers asked for (name, colour, linetype `Continuous` or
`DASHED`) and nothing drawn: header, the standard tables (linetypes `ByBlock`, `ByLayer`,
`Continuous`, `DASHED`; layer `0`; text and dimension style `Standard`), model and paper space,
and the objects every drawing from 2000 on holds, each with a handle. A pure function: the same
options give the same bytes. `empty_doc_args` takes the same as words (`--units U [--layer
NAME[,COLOR[,LTYPE]]]…`). The edit verbs then draw on it.

**A picture to see the work.** `k2_mpc_cad_model::draw::render::svg(pages, &RenderOpts)` renders
`draw page`'s entities as SVG on a dark background (lines, polylines with their bulges, circles,
arcs, paths, single-line text with its height, rotation and alignment, each in its resolved
colour; a layer off or frozen draws nothing), within a window and for a list of layers when
given; `k2_mpc_dxf::draw::view_svg(bytes, &RenderOpts)` reads every page of model space and
renders it. The same version gives the same bytes. Block references, multiline text, hatches,
dimensions, leaders, images, ellipses and points aren't drawn yet; the picture's closing
comment counts them. `k2_mpc_cad_model::draw::render::raster(pages, &RenderOpts)` draws the same
picture as pixels (strokes anti-aliased, about 1.6 pixels wide; text in a stroke font of our
own, printable ASCII), and `draw::png::encode(&image, max_bytes)` writes it as an RGB PNG,
refused as soon as it passes the limit; `k2_mpc_dxf::draw::view_raster(bytes, &RenderOpts)`
reads model space as `view_svg` does. The same version gives the same bytes on every platform:
no maths library, exactly rounded arithmetic, integers once a stroke is clipped.

**Hooks for a host's document commands** (`k2_mpc_dxf::hooks`): `empty_doc(ext, name, &opts)` (options
`units` and `layers`, `NAME[:COLOUR[:LTYPE]]` comma-separated) and `render(bytes, &RenderRequest)`
(SVG or PNG; a `box:minX,minY,maxX,maxY` region, layers, the longer side in pixels up to 4096,
the version in the caption; `render_within` takes a host's own byte limit, 16 MiB by default).
Each refuses as `HookError::Bad { code, message }` (`unknown_option`, `bad_region`, `bad_max_px`,
`too_large` or a refusal's name), `Unreadable` or `Unsupported` (another
extension, a binary DXF).

## The drawing-model read

`draw header` and `draw page` give a viewer what it needs to draw the drawing, with the format's
inheritance rules already applied, so it never parses the file. Both live in the shared model
crate (`k2_mpc_cad_model::draw`): a format's reader supplies only the raw values of one entity at
a time. Every response carries `version`, the doc version the host read (`--version`), so a
change shape applies from it.

- **Coordinates** are the world plan's x and y in the drawing's units; **angles** are radians,
  counter-clockwise from +x. An entity in a frame of its own is converted to the plan (a
  mirrored frame exactly; a tilted one as a `path`, flagged `ocs: "tilted"`).
- **Header** (`cad.drawing.header/1`): units, extents, settings, layers (resolved colour,
  linetype, lineweight in mm, transparency, switches), linetypes (dash lengths), text styles,
  block definitions (base point, count, box, a `digest` to cache a definition by), layouts
  (paper, viewports with their frozen layers), external references, `whys` and the page budget.
- **Pages** (`cad.drawing.page/1`): a space's entities in draw order (by its draw-order table
  when it has one, else file order), at most 5,000 entities or 4 MiB of JSON a page; `next` is
  the exact next call. A cursor from another version is refused (`CAD-E013 stale_cursor`).
- **Each entity**: `h`, `kind`, `layer`, `owner`, `z` (its draw-order place), `style` (`rgb`,
  `fg` for colour 7, `alpha`, `ltype`, `lt_scale`, `lw_mm`), `visible`, `drawn`, `bbox`,
  `bbox_q`, and `geom` when drawn.
- **Inside a block definition**, a value by block, and a value by layer on layer `0`, read
  `"insert"`: the referencing block reference's value. Block references are references, never
  expansions; a block's own entities come from `draw page --space @h:<block>`.
- **Text**: the alignment point and alignment as the format defines them (for fit and aligned,
  both points); the viewer measures advance widths with its own font. A text's box is laid
  around its alignment point (a multiline text's around its attachment point, its height
  grown by its runs' own heights and by wrapping at its reference width). **Text boxes are
  estimates** (`bbox_q: "approx"`, in the pages and in the index): characters are taken at 0.6
  of the height, and real fonts run wider, so an agent must not use a text's box to check
  whether text fits. `%%` codes are decoded.
  Multiline text comes as paragraphs of formatting runs, with no inline code left in any run.
- **Splines** come with a `path` within a stated tolerance (1e-4 of the control points' box,
  guaranteed by the curve's hull, not sampled), at most 8,192 points; `tol_achieved` says when
  the cap made it coarser. A spline with fit points only is the polyline through them
  (`interpolated: false`).
- **Hatches**: boundary loops as paths; a pattern's lines clipped to the boundary, or `dense`
  when over 50,000 segments (estimated before any is made). A pattern's definition lines (base
  point, offset, dash lengths) are in **drawing units**, its angles in radians, the hatch's own
  angle and scale already applied.
- **Leaders** carry their arrow: shown or not, its kind (`closed_filled`, or its block's name)
  and its size in drawing units (the arrow size times the overall scale, from the leader's own
  overrides, else its dimension style's).
- **Multileaders** carry their leaders (each one's landing and lines, from the arrow), their
  arrow (its kind and size), their text as written and plain, where it sits, its attachment
  and height: the DXF reader's typed multileader (`k2_mpc_dxf::mleader`).
- **Closed outlines** (a wipeout's `mask`, an image's `clip`, a hatch loop's `path`) come with
  `closed: true` and their first point **not** repeated at the end.
- **Images** carry their corners, clip outline and their definition's file path as written
  (`resolved: null`: resolving a path is the host's).
- **Not drawn** entities say `drawn: false` with a `why` from a closed set of stable words:
  `not_modelled`, `attdef`, `spline_weights`, `over_cap`, `unreadable`, `viewport`. The header
  lists the set.

## Privacy

`$LASTSAVEDBY` usually holds a login name. It is never copied into the index or `drawing info`;
`header get $LASTSAVEDBY` reads it when asked by name.

## Building and testing

The kit is a path dependency: check out `k2-mpc-base` beside this repo, at the commit or tag
`CHANGELOG.md` names. `scripts/check.sh` runs the repo's checks: formatting, lints, the docs with
warnings denied, every test (the planted bugs too), licences, the licence files, the private-name
guard and the label guard. The private-name guard reads its patterns from outside the tree
(`MPC_PRIVATE_PATTERNS`, `MPC_PRIVATE_PATTERNS_FILE` or `~/.config/k2-mpc/private-patterns.txt`).

## Licence

MIT OR Apache-2.0, at your option (`LICENSE-MIT`, `LICENSE-APACHE`). See `NOTICE.md` and
`PROVENANCE.md`.
