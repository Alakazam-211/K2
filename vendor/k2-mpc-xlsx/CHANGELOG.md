# Changelog

## v0.1.0: the first tag, pairs with kit v0.28.0 and k2-mpc-ooxml v0.1.2

**Requires `k2-mpc-base` v0.28.0 and `k2-mpc-ooxml` v0.1.2** (the shared package layer,
`k2-mpc-opc`), each checked out beside this repo. The crate version is `0.1.0`; `Cargo.lock` and
`fuzz/Cargo.lock` record k2-mpc-base 0.28.0 and k2-mpc-opc 0.1.2. The tag is a cut commit that
leaves out the fuzz crate (`fuzz/`), test tooling a host never builds.

What the first tag holds: reading workbooks and their structure index, the merge of an app's
save by row, agent verbs that keep every reference moving, a workbook as a live keyed doc
written back through the kit's carrier, cached formula values marked stale after an edit, and an
empty workbook for a host's new-document command. The parts below are the history of the work
before this tag, newest first.

### An empty workbook for a host's new-document command

#### Added

- `template::empty_workbook(sheet) -> Result<Vec<u8>, Decline>`: an empty workbook, one empty
  worksheet named `sheet` (the part `sheet add` writes) and a styles part with the one default
  cell format, written by the package layer's zip writer; the same name gives the same bytes. It
  reads back through the pack's reader, index and verbs. `template::sheet_name_allowed` is the
  sheet-name rule `sheet add` keeps.
- `hooks::empty_doc(ext, name, &opts) -> Result<Vec<u8>, HookError>`, with `EMPTY_DOC_OPTIONS`
  (`sheet`: the sheet's name, `Sheet1` by default) and `HookError` (`Bad { code, message }`,
  `Unreadable`, `Unsupported`): a host's new-document command. It refuses another extension
  (unsupported), an unknown option (`unknown_option`) and a sheet name the format doesn't allow
  (`bad_sheet_name`).
- Tests: `tests/empty_doc.rs` (the empty workbook read back, indexed and edited by the verbs; the
  same bytes for the same inputs; the refusals), three planted bugs in `tests/mutants.rs`, and
  the empty workbooks among the files `tests/emit.rs` writes for the external checkers.

### Formula values read as cached, and stale after an edit

- `scripts/check-yanked.sh` and its self-test `scripts/test-check-yanked.sh`, in `scripts/check.sh`
  (tooling; no library change): no tracked `Cargo.lock` may pin a version its registry has yanked
  (cargo-deny's advisories check, its yanked rule alone deciding; it fails closed without
  cargo-deny or the registry's index). The self-test moves one lock to a yanked version with
  cargo and must see exactly that finding. The kit's `tools/check-yanked.sh` and
  `tools/test-check-yanked.sh`, word for word.
- `scripts/check-advisories.sh` and its self-test `scripts/test-check-advisories.sh`, in
  `scripts/check.sh` (tooling; no library change): check.sh fails on any RustSec advisory in a
  tracked lock (a vulnerability; an unmaintained, unsound or notice advisory; a yanked version)
  that `scripts/advisories-ignore.txt` doesn't name, and on an entry there that matches nothing.
  The list names RUSTSEC-2026-0215 (`smallstr`, unmaintained, reached through the kit). The
  self-test moves one lock to `serde_json` 1.0.154 with cargo and must see exactly its three
  advisories. The kit's `tools/check-advisories.sh` and `tools/test-check-advisories.sh`, word
  for word.

- **The pack never recalculates, and its reads say so.** A formula's value is the result the
  file cached when an app last calculated it. `verbs::read_verb` marks it `cached`, and `stale`
  when the file asks to be recalculated when opened (`calcPr fullCalcOnLoad`, read into
  `Workbook::recalc_on_load`; every write by this pack sets it). The live `cells` and `rows` add
  a sixth column: `cached`, `stale`, `none` (a formula with no cached result) or `-` (no
  formula). Before, an agent that changed an input and read a total got the old total with no
  mark.
- **Recalculation marks in the live doc** (`book` fields `recalc/<n>`): import writes
  `recalc/file` for a file that asks to be recalculated; every verb that writes a cell or moves
  rows or columns writes `recalc/<n>` (`n` the version it ran on) in its change, so a `cell set`
  is now one change with two events (`cells` and `book`). One key per change: it never collides
  with another writer's, and an undo takes back only its own. An outside save that becomes the
  doc drops them.
- Rows: `row_formula_value_marked` (live), `read_verb_marks_a_stale_formula_value` (file);
  `row_cell_set_one_event` now expects the change's recalculation mark. Planted fault
  `StaleMarkDropped` (both reads), caught by each.

### The view schema built for the kit's additive fields

- **The view schema's container fields are built from `ContainerFields::NONE`**
  (`..ContainerFields::NONE`), setting the same fields as before, so a field the kit adds to
  `ContainerFields` (a container's parent, after kit v0.18.0) doesn't break the build. No change
  in what the pack declares. Every literal of `ContainerFields`, `BlobView` and `ViewSchema` in
  the pack is in that form now.

### Live write-back: the splice through the carrier and its pairing; outside saves

- **Live workbooks are written back** (`live::splice`, on the carrier's pairing): the pack opts in
  to the pairing (`Pack::wants_pairing`). Its pairing names, at each sync point, every keyed row's
  and column's key **and place in the file**, and each sheet's structure count (keys and places
  only, never a value). `encode_from_paired` reads the carrier, names its rows and columns by the
  pairing, and refuses a pairing that doesn't fit (other sheets, a written row or a cell's column at
  a place it doesn't name, places out of order; or a paired key the doc doesn't hold where the
  journal puts it): `SpliceError::PairingMismatch`, the kit's `MPC-E521`. Then:
  - the sheet's row and column inserts and deletes since the sync point, from the new
    **structural journal** (`j/<n>` sheet fields, written by each insert and delete in its own
    change, dropped once the file holds them), applied in order through the emitter's shift;
    every paired key must land where the doc has it;
  - every cell whose register differs from the carrier's (its formulas' references named by the
    pairing) written at its place, formulas as A1 text there; cells gone cleared; cells naming a
    renamed sheet rewritten;
  - sheets renamed, hidden or shown (the emitter's `Plan::renames` and `Plan::states`), and
    sheets added with their cells;
  - the result read back: every sheet, cell, value and formula at its place must be the doc's,
    or nothing is written. Untouched is the carrier, byte for byte.
- **The mix rule lifts with a flush**: once the file holds a sheet's inserts (deletes), a delete
  (insert) is taken.
- **`read` renders a changed live workbook.**
- **Outside saves** (`reconcile`): a save that holds the doc's content cell for cell changes
  nothing; otherwise the doc becomes the save exactly, its rows and columns keyed in a block
  past every key the store holds (`live::import_offset`), each sheet's structure count moved on
  (an A1 address made before the save is refused).
- A delete's rewritten range ends drop the cell's cached result (the file recalculates on
  open); the write-back's check compares formulas by their text, not their cached results.
- Rows `tests/live_splice.rs`: a write-back after edits, a row insert and a formula, and a
  second after it; the mix rule lifted by a flush; a pairing that doesn't fit; the carrier
  row over the generated workbooks; `tests/live_carrier_corpus.rs`, the carrier row over the
  corpus. The live write-backs (a new sheet, a rename, a hidden sheet, a sheet with comments)
  go through the external checkers. The live-workbook cost measurement times the write-back.
  New mutants `JournalSkipped`, `PairingUnchecked`.
- The two outside-save rows (`outside_save`, `outside_save_keeps_both`) run on the kit's settle
  order fix (the save becomes the carrier, with its pairing, before the doc that took it is
  rendered).
- `VIEW` fills the grid view's later `ViewSchema` fields from `ViewSchema::NONE`.

### Shifting sheets with comments and other parts linked to cells

Shifting sheets with comments, form controls, ignored errors, protected ranges, page breaks and
linked shapes.

- **No corpus worksheet is blocked any more:** 75 of 1,216 refused every row and column shift
  (comments, ignored errors, page breaks, protected ranges, shapes linked to cells); now none
  does (`tests/live_census.rs`). A shift that can't move something exactly is still refused,
  by the op (below).
- **Comments** (`notes`): each comment's `ref` (the comments part and threaded comments) and
  its note shape's cell (`x:Row`, `x:Column`) move with the cell; its box (`x:Anchor`) moves as
  its `x:MoveWithCells` and `x:SizeWithCells` declare, by the drawing rules. A delete through a
  commented cell takes the comment with it, from every part (threaded replies too); a delete
  through a box whose cell stays is refused.
- **Form controls** in the legacy drawing (buttons and the like): their boxes move by the same
  rules. One linked to cells (`x:FmlaLink`, `x:FmlaRange`, ...) still blocks its sheet.
- **Ignored errors and protected ranges:** their `sqref` lists move as conditional formats' do;
  an item left with nothing goes, and the list with it when empty.
- **Page breaks** (`pagebreak`): a break moves with an insert at or above the row (column) it
  sits under, or a delete wholly above; an insert between the break and the row below it, and a
  delete beside it, are refused (which side the app keeps it on isn't in the file). A break over
  part of the sheet blocks it.
- **Shapes' cell links** (`textlink`) are rewritten as formulas, on any sheet.
- **Live:** comments (`notecell/<i>`, `note/<i>`), page breaks (`brk/r/<i>`, `brk/c/<i>`) and
  control boxes (with the drawing's, `anchor/<i>`) are stored keyed; the row and column verbs
  refuse what the file's write would (`xlsx_note_cut`, `xlsx_break_cut`), and a delete through a
  commented cell removes its fields. Anchor, comment, box and break positions are keyed in the
  read model.
- Rows `tests/shift_notes.rs`; the comments workbook and its shifted files through the external
  checkers; new mutants `NotesStay`, `CommentOrphaned`, `IgnoredErrorsStay`,
  `ProtectedRangesStay`, `BreaksStay`, `TextlinkStays`, `NoteCutUnrefused`, `BreakCutUnrefused`.

### Shifting sheets with drawings and charts; range set, sheet hide

- **Why sheets couldn't shift, measured** (`tests/live_census.rs`, over the corpus;
  `shiftable::blockers`): 720 of 1,216 worksheets refused row and column inserts and deletes,
  every one because a drawing or a chart part anywhere in the workbook refused every sheet.
  Now 75 do, for their own comments (legacy drawings), a shape's text linked to a cell, ignored
  errors, page breaks or protected ranges.
- **Drawings move with their sheet** (`drawing`): each anchor's cells move as a spreadsheet
  app moves them where that is exact (an object after the change stays; one at or after an
  insert, or after a delete, moves by the count; an insert inside a two-cell object that moves
  and sizes grows it), offsets kept; an insert inside an object that keeps its size, a delete
  through any object, and a shift before an object that doesn't move are refused. Anchor
  positions are keyed in the read model (`keys`).
- **Charts' series follow their cells:** every chart's `f` references into a shifted sheet are
  rewritten, on any sheet; their cached values stay as they were (a declared loss, as before).
- **Parts block only the sheets they concern:** comments, threaded comments and pivot tables
  their own sheet; a pivot cache the sheet its source names; slicers and timelines every
  sheet; external links none. A header's or footer's picture and a background picture never
  block.
- **Live:** a sheet's drawing objects are stored as keyed areas (`anchor/<i>`, with how each
  moves), and `rows`/`cols insert`/`delete` refuse what the file's write would refuse
  (`xlsx_drawing_cut`). New verbs `range set` (up to 10,000 cells from a corner, values on
  stdin, one change; `over_range_limit` past it) and `sheet hide` (`--very`, `--show`; the last
  visible sheet stays, `xlsx_last_visible`).
- Rows `tests/shift_drawings.rs`, the live rows `range_set` and `sheet_hide`; the drawing book
  and its shifted files through the external checkers; new mutants `AnchorsStay`,
  `ChartRefsStay`, `DrawingCutUnrefused`, `RangeSetUnbounded`.

### Live: the store, the view and the verbs; write-back waits for the carrier's pairing

A workbook as a live keyed doc on the kit's structured mode (`live`, `XlsxLive`), on the pptx
pack's composition. Off until a host opens it live; nothing here writes the file yet.

- **The store** (`live::model`, `live::import`): `sheets` (key `s<sheetId>`) and a workbook-wide
  `rows` and `cols` (keys minted as the read model mints them, `s<sheetId>-r<n>`,
  `s<sheetId>-c<n>`) hold existence and order; `cells` holds one register per cell (a compact
  JSON object: type, value, formula, formula kind, style) and each row's fields; positions are
  never stored: a row's number is its order plus its `@gap` (blank rows above it). Sheet fields
  include the **structure facet** `struct` (every row and column insert and delete bumps it, with
  the last op per axis and the version it was made on), `shift` (`0` when the sheet holds
  positions the pack can't move), merges and tables as keyed areas. Book: the minting marks.
- **Formulas by keys** (`live::keyed`): each reference a token, `U+0001 prefix U+001F
  s<sheetId>|<row>,<col>[|<row>,<col>] U+0002`, one axis empty for whole rows and columns; the
  delimiters are control characters XML can't hold, so array constants and string literals need
  no escape. A formula whose keyed form doesn't render back to its own bytes, or that holds a
  three-dimensional or external reference, stays as text and its sheets can't shift.
- **Declines:** the read model's codes, `live_text_too_large` (a cell over 32 KiB),
  `live_unkeyed` (a reference to a sheet that isn't there); the kit's keyed limit gives
  `live_too_large`.
- **The view** (`live::view_schema`): sheets as containers (title the name), rows as units (text
  their values, tab-separated); no geometry, no page; addresses `@sheet:<id>`,
  `@sheet:<id>/row:r<n>`, `@sheet:<id>/col:c<n>`. The kit's view deltas come with it: a cell
  set is a `props` delta on its row naming the cell's field.
- **The verbs** (`live::verbs`): `sheet list`, `cells`, `rows` (bounded at 10,000 cells, a typed
  refusal naming a narrower read), `cell set` (by A1 or by key; keys minted for blank positions),
  `rows insert`, `rows delete`, `cols insert`, `cols delete`, `sheet add`, `sheet rename`. An A1
  address is refused when the sheet's structure facet moved since the call's `--base`
  (`xlsx_structure_moved`); a key address is immune. A delete moves every stored range end
  on a deleted row or column to the surviving neighbour inside its range, in its own change, and
  a reference whose cells all go is `#REF!`. A row (column) insert on a sheet whose last
  row (column) delete isn't written yet, and the reverse, is refused with `next: flush`
  (`xlsx_flush_first`), read against the kit's `VerbCtx::synced`.
- **Write-back and outside saves wait for the carrier's pairing** (marked `TODO` in the code):
  `encode_from` gives the carrier back only for an untouched workbook and refuses a changed one (the
  file left as it was); `reconcile` declines. Until then a session's `read` (which renders the file)
  fails on a changed live workbook; the keyed reads, the view and the watch don't.
- **Rows** `tests/live.rs`, `tests/live_verbs.rs` (a workbook opening live, `cell set` as one
  event, a row insert leaving stored formulas alone, a stale A1 address refused, a delete's
  range ends and the mixed insert, formula escapes, whole rows and columns, each verb, declines
  at their edges); measurements of formula identity through keys over the corpus and of a live
  workbook's costs; new mutants `GapLost`, `KeyReused`, `ReadUnbounded`, `KeySyntaxUnescaped`,
  `A1ResolvedLive`, `EndpointLeftDangling`, `MixUnrefused`.

### Fixes: the stale guard, merge grain, equal rows, read verbs

- **The stale guard:** `XlsxPack::merge3_bytes` keeps both (a whole-file conflict) for
  every save that differs from the kit's version. It caught only `base == ours`, so a save made
  before an earlier kit write merged against that write and dropped it. The pack can't tell
  from the bytes whether the kit wrote since the last outside save, and the save's base is never
  known to it; the library merge stays, for the kit's outside-editor bridge to call with a known
  base.
- **The merge grain follows the write's origin** (`merge::Origin`, `merge3_with`): ours through
  the verbs merges cell by cell; a whole-file write (`merge3`, and the pack) merges whole rows,
  and a row both saves changed is a whole-file conflict. The merge matrix runs both ways
  (verbs: 74 both, 6 held, 1 conflict; whole-file: 70 both, 11 conflicts).
- **Equal rows are never placed by a guess:** the aligner reports old rows (and columns) whose
  signature is on both sides and more than once on one (`Aligned::ambiguous`,
  `PosMap::ambiguous`); a merge resting on one of them, on either side, is a whole-file conflict
  (a cell the agent changed in it, a stretch of the agent's inserts or deletes beside it, a
  formula of the agent's pointing into it). New mutant `xlsx_guess_equal_rows`.
- **Read verbs** (`verbs::read_verb`, `ReadVerb`, `READ_VERBS`): `cells` (a cell or an A1
  range) and `rows` (a range of rows), each returning the version read and every written cell
  covered (place, address by keys, value, formula, style). Bounded by the new
  `XlsxLimits::max_read_cells` (default `READ_CELLS_MAX`, 10,000); past it a typed refusal,
  `VerbError::OverReadLimit` (code `over_read_limit`), names the narrower verb. New mutant
  `xlsx_no_read_bound`.

### Merging an app's save by row

- `carry`: rows and columns keep their keys across versions (aligned on content: inserts,
  deletes, moves and sorts), content-free referenced positions by evidence, new keys from a
  counter that only goes up.
- `merge::merge3`: the three-way merge by row, cells per row: one side's change lands, both
  changing a cell keeps the person's and holds the agent's (returned with the merge), the agent's
  inserted and deleted rows and columns replay in the person's file; whole-file conflicts
  otherwise. `XlsxPack` merges outside saves, with the stale-base and held-cell guards.
- `shift`: inserts and deletes move every position and reference on a sheet the way a
  spreadsheet app does; 3-D and external references keep their text, and a merge that moves rows
  under one is a conflict on its cell.
- `emit`: changes spliced into a file (only edited rows rebuilt, inline strings, formulas
  without cached values, full recalculation, shared groups unshared when a write would break
  them); new sheets; appended styles.
- `verbs::apply`: set a value or formula, insert or delete rows and columns, add a sheet, set a
  number format, each with a version check.
- Tests: carry, merge, structure, verbs; the merge matrix (81 pairs) against an oracle; mutants;
  every written file (generated, verbs, merged) through the schema validator and the package
  reader; fuzz targets `verbs` and `merge_verbs`.

### The read side

- `read`: a workbook into the read model, on the shared package layer: sheets in order (keyed
  `s<sheetId>`), rows and cells with value, type, style index and formula, shared strings
  resolved, column formats, merged ranges, tables, defined names; byte ranges of every row and
  cell for splicing.
- Formulas as text: the reference scanner, the R1C1 normal form, shared formula members expanded
  by shifting the group's text.
- Keys: row and column keys minted per sheet for every written row and every position something
  stands on, so every reference into the workbook resolves to keys; `Row::normal_form` for the
  merge slice's alignment.
- `passthrough`: an untouched package back byte for byte.
- `XlsxPack`: the kit's structure index (workbook, sheets, row and column summaries, tables,
  names) with native keys, keyed digests and a node budget.
- Typed refusals under `XlsxLimits`.
- Tests: the read model on generated and random workbooks, the index and a blob session, the
  refusal rows and limits, damage, pass-through, the rust_xlsxwriter test set by reference
  (1,049 files: 1,043 read byte-exact, keyed and indexed; 5 refused for macros; 1 refused for
  XML that isn't well-formed); our generated workbooks through the external checkers; fuzz
  targets `read_workbook` and `formula`.
- The repository: README, NOTICE, the licence gate at exact versions, the licence-files check,
  the private-names check with its patterns kept outside the tree.
