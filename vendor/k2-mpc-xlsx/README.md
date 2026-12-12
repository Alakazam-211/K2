# k2-mpc-xlsx

Reads xlsx workbooks, for the multiplayer kit (`k2-mpc-base`). One crate, `k2-mpc-xlsx`
(`crates/xlsx`), on the shared package layer `k2-mpc-opc` (from `k2-mpc-ooxml`).

It reads a workbook into a keyed model, merges an app's save with an agent's edits by row (cells
per row, the person's edit wins a clash and the agent's is held), and gives agents targeted verbs
with a version check. Every write splices only what it changes.

## What it reads

- **The model** (`read`): sheets in tab order (name, `sheetId`, state, kind), rows and cells with
  their value (number, shared or inline string, boolean, error, date, a formula's string result),
  type, style index and formula; the shared strings resolved (rich runs joined, phonetic runs left
  out, `_xHHHH_` escapes undone); column formats, merged ranges, tables and defined names. Styles
  are carried opaque: a cell holds an index into the cell formats, never a style.
- **Formulas stay text.** The scanner finds every cell, area, whole-row and whole-column reference
  (with sheet, three-dimensional and external-book prefixes; functions, names, structured
  references, strings and errors are text) and computes each formula's **R1C1 normal form**: the
  format defines two formulas as the same when their R1C1 forms are, and a row inserted above a
  cell changes its A1 text but not its R1C1 form. A shared formula's members get the group's text,
  shifted (a reference pushed off the sheet becomes `#REF!`).
- **Keys** (`keys`): a sheet's key is `s<sheetId>` (unique, kept across renames and moves). Rows
  and columns get minted keys, `r<n>` and `c<n>`, per sheet, from counters that only go up: every
  written row, every column holding a cell, and every position something stands on (merges, tables,
  column formats, and every reference into the sheet from any formula or name). So every reference
  into the workbook can be written as keys, which is what a concurrent row insert must leave alone.
  A first read mints keys in position order; the merge slice carries them to the next version by
  aligning rows on their normal form (values, R1C1 formulas, style IDs), and mints only for rows
  that pair with nothing. `src/keys.rs` has the rules.
- **Byte ranges:** each row's and cell's element in its part's text, for splicing an edited row
  while every other row keeps its bytes.
- **Byte-exact pass-through** (`passthrough`): an untouched package goes through the shared layer
  and comes back as the same bytes.

**The structure index** (`XlsxPack`, the kit's `BlobPack`): workbook → sheets → a rows summary,
a columns summary, tables and scoped names; the global names under the workbook. Not one node per
row or cell: the budget is `1 + 3 × sheets + tables + names`, at most 16,384. Keys are the
format's own (`@sheet:<sheetId>`, `@table:<id>`, `@name:<name>`); digests follow the kit's rules
(keyed before storing; a sheet's record and content, rows that only moved keeping the rows
summary's content). `src/index.rs` has the tree and the hashes.

## Merging and writing

- **Carrying keys** (`carry`): the next version's rows and columns take the keys of the version
  before. Columns align on their cells' contents, then rows on a position-free form (values,
  styles, and each formula's skeleton: its text with the references' coordinates taken out),
  on the kit's grid aligner's rules (unique anchors anywhere, so moves and sorts keep keys; the
  longest kept order; in each stretch, equal content in order, equal counts in order, then
  unique best matches by shared cells; a tie pairs nothing). Positions with no content that
  something references pair by evidence (an unchanged formula's corners, a table's ID,
  interpolation between stable pairs); new keys come from a counter that only goes up. **Equal
  rows** (the same content more than once on a side) still pair in order, so every key is
  defined, but the carry reports them: which is which is a choice the content can't make, and a
  merge that rests on one (a cell the agent changed in it, an insert or delete beside it, a
  formula pointing into it) keeps both, never a guess.
- **The merge** (`merge::merge3`): both saves take the base's keys, then each cell (row key,
  column key) is compared in a keyed form (type, value, style, the formula with its references as
  keys). One side's change lands; both changing a cell keeps the person's in the file and holds
  the agent's (`CellConflict`, returned with the merge, never kept in the pack); a change to a row
  the person deleted, or a formula that can't be placed, is held too. **The grain follows how
  ours was written** (`merge::Origin`, the rule "whole-file writes merge whole units; finer
  merging only through targeted verbs"): ours through the verbs (`merge3_with(.., Verbs, ..)`)
  merges cell by cell, as above; a whole-file write (`merge3`, and what the pack merges, as it
  can't tell the two apart) merges whole rows, and a row both saves changed is a whole-file
  conflict. The agent's inserted and
  deleted rows and columns replay in the person's file after the kept row they follow, where the
  person's file holds that stretch as the base did. Anything else it can't place for sure is a
  whole-file conflict (the kit keeps both). `src/merge.rs` has the table.
- **Inserts and deletes** (`shift`) move every position a workbook holds on that sheet the way a
  spreadsheet app does (a range grows with an insert inside it, shrinks with a delete, a removed
  cell is `#REF!`): cell formulas on any sheet, conditional formats, validations, defined names,
  merged ranges, the dimension, column formats, hyperlinks, autofilters, tables, ignored errors,
  protected ranges, page breaks, the sheet's drawing objects and form controls where the app's
  move is exact (`drawing`), its comments (`notes`: a delete through a commented cell takes the
  comment), every chart's series and every shape's cell link. A sheet holding positions this
  pack doesn't move yet (its pivot tables, a pivot cache over it, slicers or timelines anywhere,
  extension formulas, a form control linked to cells; `shiftable`) refuses the shift, and so
  does a drawing object, note box or page break the shift would cut (`pagebreak`). Three-dimensional and external references keep
  their A1 text and carry no keys; a merge that moves rows under one is a conflict on the cell
  holding it.
- **Writing** (`emit`): only written rows are rebuilt, and a moved row gets its `r` attributes
  spliced; every other row and part keeps its bytes. Text goes in as inline strings (the shared
  string table is never re-indexed); formulas go in without cached values, with `fullCalcOnLoad`
  set and the calculation chain dropped; a shared formula group a write would break is unshared.
- **The agent verbs** (`verbs::apply`): set a cell's value or formula, insert or delete rows and
  columns, add a sheet, set a range's number format (formats appended to the styles, never
  renumbered). Each names the version it was made on (the file's SHA-256) and is refused as
  stale when the file has moved.
- **The read verbs** (`verbs::read_verb`, `verbs::READ_VERBS`), so an agent reads before it
  writes: `cells` (one cell or an A1 range) and `rows` (a range of rows). Each returns the
  version it read (what a write verb then names) and every written cell it covers: its place,
  its address by keys (`@sheet:<sheetId>/row:<key>/col:<key>`), value, formula and style index.
  **The pack never recalculates:** a formula's value is the result the file cached when an app
  last calculated it, marked `cached`, and also `stale` when the file asks to be recalculated
  when opened (`fullCalcOnLoad`, as every write by this pack leaves it), since an input may have
  changed since. The live `cells` and `rows` say the same in a sixth column (`cached`, `stale`,
  `none` for a formula with no cached result, `-` for no formula), `stale` once any verb has
  written a cell or moved rows or columns since the app's last save. Each is bounded by `XlsxLimits::max_read_cells` (default 10,000 cells); past it the read is
  refused (`over_read_limit`), naming the narrower verb to use (`cells`, on a smaller range).
- **Outside saves in the pack** (`XlsxPack`, `can_merge`): until the kit can hold what each
  needs, two guards keep agent work from being lost. **The stale guard:** the kit's base is
  what the file last held, not what the app opened; when the kit has written since the app last
  saved, a save from an older buffer lacks that write, and a merge would read it as the person
  undoing it. The pack can't tell from the bytes whether the kit wrote since the last outside
  save, and the save's base is never known to it, so every save that differs from the kit's
  version is a whole-file conflict (the kit keeps both) until the kit's outside-editor bridge
  hands the pack a known base. **Held cells:** a merge that holds an agent's cell is a
  whole-file conflict too, until the kit stores held cells.

## Live (a workbook as a live keyed doc)

`XlsxLive` (`src/live/`) opens a workbook on the kit's structured live mode, so an agent's verbs
land in a grid a person watches, and writes it back by splicing into the file's bytes
(`live::splice`): the kit keeps the carrier and the pack's pairing (each row's and column's key
and place at the sync point); the structural journal's inserts and deletes, then the cells that
differ, are spliced in, and the result must read back as the doc. An outside save becomes the
doc, keyed afresh.

- **The store:** `sheets` (`s<sheetId>`), `rows` and `cols` (minted keys, `s<sheetId>-r<n>`,
  `s<sheetId>-c<n>`), `cells` (one register per cell, a compact JSON object of strings: `t`,
  `v`, `f`, `fk`, `s`; and each row's `@` fields), `sheet_props`, `col_props`, `book`.
  Positions are never stored: a row's number is its order plus its `@gap`.
- **Formulas by keys:** each reference a token naming its sheet, rows and columns by key; a
  row insert changes no stored formula. Delimiters are control characters XML can't hold.
- **The structure facet** (`struct`, per sheet): every row and column insert and delete writes
  it; a verb given an A1 address is refused when it moved since the call's `--base`.
- **The verbs:** `sheet list`, `cells`, `rows`, `cell set`, `range set`, `rows insert|delete`,
  `cols insert|delete`, `sheet add`, `sheet rename`, `sheet hide`; mixed inserts and deletes between two
  writes are refused with `next: flush`; a delete rewrites dying range ends in its own change.
- **The view:** sheets as containers, rows as units; the kit's view index, watch and deltas.

**Refusals** are typed, with stable codes, and never quote a cell: the package layer's own (a bad
zip, a `DOCTYPE`, UTF-16 XML, an encrypted package...), `macros` (a macro-enabled workbook, a macro
sheet, a macro project part), `not_workbook` (a template, the binary format, another document
type), `strict`, `malformed` (rows or cells out of order, an index past its table, repeated IDs or
names, a formula that can't be scanned...), `unknown` (a cell type, sheet state or formula type the
format doesn't define), and `over_limit` (`XlsxLimits`: sheets, rows, cells, strings and their
bytes, formulas and their bytes and references, names, tables, merges). A refused file stays at
the kit's tier 0.

## A new empty workbook

**An empty workbook to start from.** `k2_mpc_xlsx::template::empty_workbook(sheet)` writes an
`.xlsx` with one empty worksheet named `sheet` (the part `sheet add` writes) and a styles part
with the one default cell format, through the package layer's zip writer: no cell, no shared
strings, no document properties, a fixed time in every entry, so the same name gives the same
bytes. It reads back through this pack's reader, index and verbs.

**Hooks for a host's document commands** (`k2_mpc_xlsx::hooks`): `empty_doc(ext, name, &opts)`
(option `sheet`: the sheet's name, `Sheet1` by default, under the rule `sheet add` keeps; the
name isn't written into the file). It refuses as `HookError::Bad { code, message }`
(`unknown_option`, `bad_sheet_name`) or `Unsupported` (an extension other than `xlsx`, in any
case).

## Tests and checks

Nothing here builds on a shared workstation: every build and test runs on a build node, with
`k2-mpc-ooxml` at its v0.1.2 (`306d3938`, its cut) and `k2-mpc-base` at the kit's v0.28.0
(`bbf8dfaa`, its public cut) checked out beside this repo (a job ships them with
`--with k2-mpc-ooxml@306d3938 --with k2-mpc-base@bbf8dfaa`). `scripts/check.sh` runs every step: fmt,
clippy with `-D warnings`, the fuzz crate's check, the tests, the licence gate, the licence files
and the private-names check.

- **Our own generated workbooks are the default fixtures** (`tests/support`): a builder that writes
  each part as text and an independent zip writer. The read rows check the model against what the
  generator wrote, including 64 random workbooks (implicit row and cell positions, shared and
  inline strings, formulas, shared groups).
- **The index rows** (`tests/index.rs`, `tests/pack_session.rs`): the tree, keys, hashes, the
  budget, refusals; every draft through the kit's shape check and wire round trip; a blob session
  keeping native keys across a rename and carrying the minted root.
- **The refusal rows** (`tests/refusals.rs`): one per code and rule, every limit at its edge and one
  past it, and damaged files (truncated, bytes flipped) that never panic.
- **Pass-through** (`tests/passthrough.rs`): generated workbooks byte-exact, stored and deflated.
- **The rust_xlsxwriter test set** (`corpus/xlsxwriter.tsv`): over a thousand files saved by a
  spreadsheet app, fetched by reference (source, commit, licence and each file's sha256 in the
  manifest; never committed) with `scripts/fetch-corpus.sh DIR`, then
  `XLSX_XLSXWRITER_CORPUS=DIR cargo test --test corpus_xlsxwriter`: each file read (byte-exact,
  keyed, one R1C1 form per shared group, an index the kit accepts) or refused with the code the
  manifest records, and why. Output names files only.
- **Carry, merge, structure and verbs rows** (`tests/carry.rs`, `merge.rs`, `structure.rs`,
  `verbs.rs`): keys through inserts, deletes, moves and sorts; clashes held; cells found where
  the person moved them; the agent's inserts and deletes replayed with every reference moving;
  each verb, its version check and its refusals, and a merge after each; the read verbs, their
  bound at its edge and one past it, and their refusals; a stale save after a kit write,
  through a blob session on a file; a whole-file write merging whole rows; equal rows never
  placed by a guess.
- **The merge matrix** (`tests/matrix.rs`): every pair of nine agent edits and nine person edits,
  against an oracle written from the rules: both land, or the agent's is held at the predicted
  cell, or a whole-file conflict; every result reads, is keyed and indexes. Twice: ours through
  the verbs (cell by cell), and the same edits as a whole-file write (whole rows).
- **Mutants** (`--features mutants`, `tests/mutants.rs`) plant bugs in the aligner, the merge,
  the emitter, the verbs and the pack; each must be caught by the leg written for it.
- **Every written file through the external checkers**: `XLSX_EMIT_DIR=DIR cargo test --test emit`
  writes our generated workbooks, every verb's output and every merged result of the matrix, and
  `CHECKERS_ON_BUILD_NODE=1 sh ../k2-mpc-ooxml/checkers/run.sh DIR` runs the schema validator
  and the package reader on them, on a build node.
- **Fuzz targets** (`fuzz/`, its own workspace, `publish = false`, in this repository's main
  branch only: a release tag is a cut commit that leaves `fuzz/` out, and nothing else here
  needs it): `read_workbook` (any bytes; a workbook that reads writes back byte for byte, is
  fully keyed and indexes), `formula` (any text; references in order and in bounds, a copy
  shifted by nothing scans the same),
  `xlsx_verbs` (any sequence of verbs: each result reads, keyed and byte-exact through the package
  layer) and `merge_verbs` (two sequences of verbs and their merge: a merged file reads, keyed;
  the merge is a pure function).
- **The licence gate** (`scripts/check-licences.sh`): every crate in the locks, transitively, at its
  exact version, must be MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib or Unicode-3.0 (libFuzzer's NCSA
  in the fuzz crate alone).
- `scripts/check-private.sh` keeps internal host names out of the tree; its patterns live outside
  it.

## Licence

Licensed under either of the Apache License, Version 2.0 (`LICENSE-APACHE`) or the MIT licence
(`LICENSE-MIT`), at your option. Unless you explicitly state otherwise, any contribution
intentionally submitted for inclusion in this work, as defined in the Apache-2.0 licence, is
dual-licensed as above, without any additional terms or conditions.
