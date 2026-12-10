# Changelog

## v0.2.32: pairs with kit v0.27.0

**Requires `k2-mpc-base` v0.27.0**. This pack's behaviour is unchanged from v0.2.31.

- Pairs with kit v0.27.0, and so with kit v0.26.0's changes, for which this pack had no release;
  neither requires a change of a pack. Kit v0.27.0's pack API additions are opt-in: a mint floor
  a pack may report per version (`IndexDraft::with_mint_floor`; a pack that reports none sees
  nothing change) and `BlobVerbCtx::last_changed_by_caller` for verbs; `OpRefusal` is
  `#[non_exhaustive]`, which this pack doesn't match. The other changes are the host's (v0.26.0:
  the client's optional `minWire`, and `capabilities` lists two more error ids; v0.27.0: a tier-0
  revert, undo or redo of the head version on a file type whose merge guards stale saves) and the
  native engine's (off; the kit's tag carries its adapter, which a default build doesn't compile).
- `scripts/check-yanked.sh` and its self-test `scripts/test-check-yanked.sh`, in `scripts/check.sh`
  (tooling; no library change): no tracked `Cargo.lock` may pin a version its registry has yanked
  (cargo-deny's advisories check, its yanked rule alone deciding; it fails closed without
  cargo-deny or the registry's index). The self-test moves one lock to a yanked version with
  cargo and must see exactly that finding. The kit's `tools/check-yanked.sh` and
  `tools/test-check-yanked.sh`, word for word.
- `Cargo.lock`: k2-mpc-base 0.27.0 and the crate version 0.2.32, and `serde`, `serde_core` and
  `serde_derive` 1.0.230 in place of 1.0.229, a version their authors withdrew.
- `serde_json` 1.0.157 in place of 1.0.154 in every lock that holds it: RustSec advisories name
  1.0.154 (RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659).
- `scripts/check-advisories.sh` and its self-test `scripts/test-check-advisories.sh`, in
  `scripts/check.sh` (tooling; no library change): check.sh fails on any RustSec advisory in a
  tracked lock (a vulnerability; an unmaintained, unsound or notice advisory; a yanked version)
  that `scripts/advisories-ignore.txt` doesn't name, and on an entry there that matches nothing.
  The list names RUSTSEC-2026-0215 (`smallstr`, unmaintained, reached through the kit). The
  self-test moves one lock to `serde_json` 1.0.154 with cargo and must see exactly its three
  advisories. The kit's `tools/check-advisories.sh` and `tools/test-check-advisories.sh`, word
  for word.

## v0.2.31: pairs with kit v0.25.0

**Requires `k2-mpc-base` v0.25.0**. A live text doc is held to the file size its type's decode
opens.

- **A live edit past the file's size limit is refused (`MPC-E910`).** The pack gives the kit its cap
  (`Pack::max_file_bytes`, this file type's own: 4 MiB by default, 1 MiB for logs), the one its
  decode refuses a larger file at, and the kit holds a live doc to it: a change that would make the
  file larger is refused with nothing applied, and one landing at exactly the cap applies. Outside
  saves are decided by the decode, as at open. Needs kit v0.25.0.
- **Agent parity: the engine switch row.** Kit v0.25.0 adds a person action, switching a
  text doc's engine (the standard engine, the native engine, a Beta) and confirming or reverting the
  switch, owner only. Its row is live through the kit's host calls (`engine_info`,
  `switch_to_native`, `switch_to_standard`, `confirm_switch`, `revert_switch`): the parity list
  (`parity_row`'s exhaustive `match`), `docs/PARITY.md` and `tests/agent_parity.rs` (29 live rows)
  map it, and the kit's harness runs its cases on this pack. No pack verb or behaviour changes.
- Pairs with kit v0.25.0. Its one pack API addition is opt-in: a live size cap
  (`Pack::max_file_bytes`; default none). Its other changes are the host's (a symbolic link
  below a document root is refused, `MPC-E411`; a multi-step undo or redo is one change; with
  grouped commits, a doc waits for its own reload after a failed commit; the engine switch's
  host calls, off unless a host calls them) and the native engine's (off).
- Tools: the licence check and the target scan are the kit's `mpc-tools` (no Python).
- `Cargo.lock`: k2-mpc-base 0.25.0; the crate version.

## v0.2.30: pairs with kit v0.24.0

**Requires `k2-mpc-base` v0.24.0**. This pack's behaviour is unchanged from v0.2.29.

- Pairs with kit v0.24.0. Its one pack API addition is opt-in: a container's own record
  (`DraftNode::own`, declared with `IndexSpec::with_own_records`; index row format 3). Its other
  changes are the host's (a person's edit never waits behind an agent flood; the store checks a log
  entry's engine, `MPC-E527`; commit durability changed live; memory: shared texts, the undo
  history's size, freed memory after write-backs) and the native engine's (off).
- `Cargo.lock`: k2-mpc-base 0.24.0; the crate version.

## v0.2.29: pairs with kit v0.23.0

**Requires `k2-mpc-base` v0.23.0**. This pack's behaviour is unchanged from v0.2.28.

- Pairs with kit v0.23.0. It changes no pack API but one: a blob pack's `merge3_known` is also asked
  for a revert (`SaveBase::Revert`, base the version taken away, ours head, theirs the version
  before it; the default calls `merge3_bytes`). Its other changes are the host's (undo, redo and
  revert on a blob doc, a batch of verbs, a blob verb that plans with no lease, holds that bind an
  agent's whole-file write, the store's cache at 64 MiB, grouped commits as an opt-in) and the
  native engine's (off).
- `Cargo.lock`: k2-mpc-base 0.23.0; the crate version.

## v0.2.28: pairs with kit v0.22.0

**Requires `k2-mpc-base` v0.22.0**. This pack's behaviour is unchanged from v0.2.27.

- Pairs with kit v0.22.0. Its pack API additions have defaults this pack keeps (`Pack::checks_edits`
  and `Pack::check_edit`, `Pack::text_units`, and for blob packs `BlobPack::verbs`,
  `BlobPack::errors`, `BlobPack::hold_reach`, `BlobPack::save_pairing`,
  `BlobPack::judge_across_save`); its other changes are the host's (a read that survives a failed
  render, where each change is, verbs on a blob doc, a typed refusal for a store another process
  holds). So this pack behaves as in v0.2.27.
- `Cargo.lock`: k2-mpc-base 0.22.0, with the kit's new `libc` dependency (glibc targets); the crate
  version.

## v0.2.27: pairs with kit v0.21.0

**Requires `k2-mpc-base` v0.21.0**. This pack's behaviour is unchanged from v0.2.26.

- Pairs with kit v0.21.0. Its pack API additions have defaults this pack keeps (`Pack::errors`,
  `Pack::check_merged_view`, `BlobPack::merge3_known`, `BlobPack::save_lineage`); its other
  changes are the host's (the version an app opened, a call's result as data, kept pairs and
  claim bytes on events). So this pack behaves as in v0.2.26.
- `Cargo.lock`: k2-mpc-base 0.21.0 (only the kit's crate version moves); the crate version.

## v0.2.26: pairs with kit v0.20.0

**Requires `k2-mpc-base` v0.20.0**. This pack's behaviour is unchanged from v0.2.25.

- Pairs with kit v0.20.0, whose changes are the host's: a store holding native-engine docs opens and
  refuses only those docs; writer IDs follow people, devices and agents (person-writer reuse on by
  default, used only when the host sends a device key); a writers cap per doc, off by default, with
  a near-cap audit notice. No pack API changes, so this pack behaves as in v0.2.25.
- **The target scan** (tooling; no library change): `scripts/targets.txt` lists every test target of
  the pack (lib unit tests, doc examples, integration tests), every feature of its manifest, and the
  gate part that runs each, or why none does. `scripts/check-targets.sh` reads the manifests, the
  sources and `scripts/check.sh`'s commands, with no build, and fails on a target or feature with no
  row, a row with no target, a part that doesn't run what its row says, a test-only feature no part
  turns on, and an `#[ignore]` whose reason names no runner; `CHECK_TARGETS_LANDING=1` also refuses
  a row waiting on a ruling. `scripts/test-check-targets.sh` plants one case of each in a copy of
  the tree. Both run first in `scripts/check.sh`. The kit's `tools/check-targets.sh`, with the
  pack's gate shape. It prints the md5 of its shared copy (the script but for its two settings) and
  of the self-test, the same in every pack, so a drift shows.
- `Cargo.lock`: k2-mpc-base 0.20.0 (only the kit's crate version moves); the crate version.

## v0.2.25: pairs with kit v0.19.0

**Requires `k2-mpc-base` v0.19.0**. This pack's behaviour is unchanged from v0.2.24.

- Pairs with kit v0.19.0. None of its additions changes a text doc: a claim on lines ends as
  before (the new end reason and addresses are for element claims), the keyed-watch frames and
  view-index fields are for keyed docs, and chunked versions are for tier-0 files. A
  participant's new view address and time position are the host's to set. So this pack behaves
  as in v0.2.24.
- Public text: the CHANGELOG, docs, comments and test messages name parity rows by their action;
  `scripts/check-labels.sh` also blocks parity-row, finding and run labels, branch names and
  engine codes.
- `Cargo.lock`: k2-mpc-base 0.19.0 (only the kit's crate version moves); the crate version.

## v0.2.24 (2026-11-12): pairs with kit v0.18.0

**Requires `k2-mpc-base` v0.18.0**. This pack's behaviour is unchanged from v0.2.23.

- Pairs with kit v0.18.0. Its changes for a pack: build the view index's structs with
  `..X::default()` (and the schema's parts with `..X::NONE`); a keyed doc's `MPC-E822` is
  `SessionError::KeyedAtLimit`; an optional per-pack keyed limit (`Pack::keyed_entries_default`);
  verb state, derived values per unit and placements in 3D, all additive with defaults. This pack's
  text docs use none of them, so it behaves as in v0.2.23.
- Public text in plain words: internal labels in docs, comments and test names are now plain
  descriptions, and `scripts/check-labels.sh` (run by `scripts/check.sh`) fails on one. The
  CHANGELOG's lines are wrapped to at most 100 characters, words unchanged.
- `Cargo.lock`: k2-mpc-base 0.18.0 (only the kit's crate version moves); the crate version.

## v0.2.23 (2026-11-12): pairs with kit v0.17.0

**Requires `k2-mpc-base` v0.17.0** for the host rule below. The pack's code is unchanged.

- Pairs with kit v0.17.0. Its changes: text → tier 0 (`demote_text_file`, the rule below), the
  carrier's pairing (opt-in), the live grid (wire 3, additive), and an outside save on
  unwritten changes keeping both on a keyed doc that isn't a table. This pack's text docs keep
  no carrier and declare no grid. `Cargo.lock`: k2-mpc-base 0.17.0 (only the kit's crate
  version moves); the crate version.

- **A doc already live as text under a name that is now not-text is demoted by the kit.** When
  a tier-0 open is `PackMismatch` with `stored` `text`, the host calls
  `SessionManager::demote_text_file(PACK, AnyFile, &key, path, root)` once, then opens the
  file at tier 0. This replaces the interim rule of v0.2.22 (close, move the text doc with its
  history to a key no file has, import the file). The doc keeps its key. Every text version
  becomes a tier-0 version. The last live state, with any change the file never got, becomes
  current and is written to the file. An outside save since the last sync keeps both, with a
  conflict copy. The change log stays readable through `BlobSession::live_log`.
  `docs/HOST-INTEGRATION.md` ("A name that becomes not-text") has the rule.
- `tests/engineering_files.rs` runs the demote instead of the interim rule. Each way the
  text doc can be left (open with an unwritten change, closed, closed with a change the file
  never got, open after an outside save) checks the same key, the versions, the live state
  in the current version and the file, the live log, the old handle closed as `demoted`, a
  second demote that changes nothing, a tier-0 open afterwards, and a text open refused.

## v0.2.22 (2026-11-12): pairs with kit v0.16.0

**Requires `k2-mpc-base` v0.16.0**. CAD, BIM and circuit-board files move to the not-text list
(below); otherwise the pack behaves as in v0.2.21.

- Pairs with kit v0.16.0. Its changes are additive: the view schema, addresses and view
  index, the keyed watch (new frames behind the feature `keyed_watch`; wire still 3) with view
  deltas, roster addresses, and the structure index's row format 2. The pack hooks it adds
  (`Pack::view_schema`, `view_derive`, `address_of` / `key_of`, `watch_extras`) are provided
  methods with defaults, and this pack declares none of them: its text docs have no view
  schema and no keyed watch (the hunk channel). No new error id.
- `Cargo.lock`: k2-mpc-base 0.16.0 (only the kit's crate version moves); the crate version.
- **CAD, BIM and circuit-board files open as shared files (tier 0), no longer as live text,
  until their own packs exist.** These are `.ifc`, `.ifczip`, `.step`, `.stp`, `.p21`, `.dxf`,
  `.kicad_sch`, `.kicad_pcb`, `.kicad_sym`, `.kicad_mod`, `.iges`, `.igs` and `.obj`. They are
  now on the not-text list, as `.k5board` is. Before, a small one passed the text guard and
  opened as live text. That was unsafe, because their lines point at each other by id or by
  number. Two agents adding an entity could write the same id, and a merge across an app's
  save that renumbered ids could still parse while pointing at the wrong things. At tier 0
  they are shared files with versions, and a clashing save keeps both copies.
- **G-code (`.gcode`) and ASCII STL (`.stl`) stay live text.** Neither has ids or references
  between lines.
- **A doc already live as text under one of these names keeps all its content.** The kit has
  no text-to-tier-0 path, and a tier-0 open of the stored text doc is refused with
  `PackMismatch`, changing nothing. `docs/HOST-INTEGRATION.md` ("A name that becomes
  not-text") gives the host's rule, and `tests/engineering_files.rs` runs it:
  1. Close the doc (a pending write-back is written first).
  2. Move the text doc, with its history, to a key no file has.
  3. Open the file at tier 0: its first version is the file as the text doc last wrote it.

  A change the file never got (a crash before write-back) stays in the moved text doc.
- **For a host with its own list of design extensions:** `lookup` now answers `NotText`, no
  longer `Unknown`, for these thirteen. A host check that expects `Unknown` for one of them
  fails. Drop the extension from the host's list, because the pack now covers it.

## v0.2.21 (2026-11-12): pairs with kit v0.15.1

**Requires `k2-mpc-base` v0.15.1**. This pack's code and tests are unchanged from v0.2.20.

- Pairs with kit v0.15.1. Its changes are speed on keyed docs that aren't tables (a structured
  read, field verbs and a one-element list change cost what they touch; an untouched open
  renders nothing) and the pack contract's carrier row for a pack that keeps a carrier; this
  pack's text docs keep no carrier, so its merges, its JSON guard and its docs behave as in
  v0.2.20. No kit API, wire or error id changed.
- `Cargo.lock`: k2-mpc-base 0.15.1 (only the kit's crate version moves); the crate version.

## v0.2.20 (2026-11-11): pairs with kit v0.15.0

**Requires `k2-mpc-base` v0.15.0**. This pack's code and tests are unchanged from v0.2.19.

- Pairs with kit v0.15.0. Its additions are additive or provided methods with defaults (turns,
  the pack verb on a change, focus and range, `Pack::container_of`, the carrier hook
  `Pack::wants_carrier` and `Pack::encode_from`, host cache keys); this pack overrides none of
  them, so its merges, its JSON guard and its docs behave as in v0.2.19. The kit's changes for
  keyed docs (a size limit; an app's save over the kit's write keeps both) are for keyed docs,
  not this pack's text docs.
- `Cargo.lock`: k2-mpc-base 0.15.0 (only the kit's crate version moves); the crate version.

## v0.2.19 (2026-11-11): pairs with kit v0.14.0

**Requires `k2-mpc-base` v0.14.0** (its `Pack::check_merged`).

- **Jupyter notebooks (`.ipynb`) open as JSON text** (the `config` family, as `.json`), no
  longer as a file of unknown type, until a notebook pack serves them.
- **A JSON file or a notebook is never left broken by a merge.** Before, a person's save
  merged over an agent's change that wasn't yet written back could leave a `.json` or
  `.ipynb` file that was no longer JSON (both add a key at the end of one object, or one
  inserts a notebook cell while the other deletes the last one), and a notebook left like that
  won't open in Jupyter. Now, for `.json`, `.ipynb`, `.geojson` and `.webmanifest` (the new
  `json` group, `Syntax::Json`), the pack checks the merged text with `serde_json`
  (`Pack::check_merged`). When two valid texts would merge into invalid JSON, the person's
  save is kept whole, and the agent's text stays in the version before the save, which the
  agent's note names. An agent's `write --base` that would merge into invalid JSON is
  refused as a conflict, nothing applied. JSONC and JSON5 stay unguarded (not strict JSON).
  The two reproduction rows in `tests/session.rs` now pass, and a plant that skips the check
  turns each red by name.
- **Pairs with kit v0.14.0**, the first kit tag with `Pack::check_merged`. Its other additions
  (`Host::conflict_copy_name`, person-writer reuse, off by default) need nothing from this
  pack, and its tier-0 change (an app's save over an agent's write keeps both) is for blob
  files, not text docs. `serde_json` is now a dependency (MIT OR Apache-2.0; it and its own
  dependencies were already in the lock through the kit). No store or doc format change: a doc
  opens in v0.2.18 as before (N-1).
- `scripts/private-allow.txt`'s header says what `scripts/check-private.sh` skips (only the
  allowlist itself). v0.2.18's pairing line names the kit tag alone.
- `Cargo.lock`: k2-mpc-text 0.2.19 and k2-mpc-base 0.14.0 (the kit's crate version), and
  `serde_json` in this crate's dependencies; the crate version.

## v0.2.18 (2026-11-10): pairs with kit v0.13.1

**Requires `k2-mpc-base` v0.13.1**. This pack's code and
tests are unchanged from v0.2.17.

- Pairs with kit v0.13.1 (no kit API change since v0.13.0).
- `scripts/check-private.sh` is the kit's (k2-mpc-base `tools/check-private.sh`): its patterns
  are no longer in the tree. It reads them from `MPC_PRIVATE_PATTERNS`, else the file
  `MPC_PRIVATE_PATTERNS_FILE` names, else `~/.config/k2-mpc/private-patterns.txt`, and with
  none it exits 2. `scripts/private-allow.txt` works as before.
- `Cargo.lock`: k2-mpc-base 0.13.1 (only the kit's crate version moves); the
  crate version.

## v0.2.17 (2026-11-10): pairs with kit v0.13.0

**Requires `k2-mpc-base` v0.13.0** (the tag at its public cut 8bcbc39b; release commit
3e967520). This pack's code and tests are unchanged from v0.2.16.

- Pairs with kit v0.13.0: the structure index, anchors, comment threads and claims by node for
  blob packs (opt-in per pack and per host). This pack is a text pack with no index, so nothing
  here changes.
- `Cargo.lock`: k2-mpc-base 0.13.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.2.16 (2026-11-07): pairs with kit v0.12.0

**Requires `k2-mpc-base` v0.12.0** (the tag at its public cut 178b449e; release commit
33b41c81). This pack's code and tests are unchanged from v0.2.15.

- Pairs with kit v0.12.0: the log entry's body (`LogEntry.body: EntryBody`), the grid row
  limit (`Config::grid_max_rows`, `MPC-E802` `what` `rows`) and the grid paths made linear.
  This pack's code builds and reads no `LogEntry` and holds no grid, so nothing here changes.
- `Cargo.lock`: k2-mpc-base 0.12.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.2.15 (2026-11-04): pairs with kit v0.11.1

**Requires `k2-mpc-base` v0.11.1** (the tag at its public cut d9927a6e; release commit
ae2ac947). This pack's code and tests are unchanged from v0.2.14.

- `Cargo.lock`: k2-mpc-base 0.11.1 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.2.14 (2026-11-04): pairs with kit v0.11.0

**Requires `k2-mpc-base` v0.11.0** (the tag at its public cut 386ccd77; release commit
49e94018). This pack's code and tests are unchanged from v0.2.13.

- `Cargo.lock`: k2-mpc-base 0.11.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version. The kit's new pack-facing items (position units for pack verbs, `VerbSpec` as
  `#[non_exhaustive]`) need nothing here: this pack has no verbs of its own and builds no
  `VerbSpec`.

## v0.2.13 (2026-11-03): pairs with kit v0.10.2

**Requires `k2-mpc-base` v0.10.2** (unchanged from v0.2.12).

- The refused-file test case `nul.binary.json` is now `nul-byte.binary.json`: `nul` is a reserved
  name on Windows, and a tree holding that name can't be checked out there.
- `.k5board` is on the not-text list: the file is a zip, so `TextPack::for_path` returns `None` for
  it and a host opens it some other way.
- `scripts/check-windows-names.sh` and its self-test, in `scripts/check.sh`: every path must be one
  Windows can check out (no reserved name or refused character, no trailing dot or space, no case
  collision, and up to 200 bytes).

## v0.2.12 (2026-11-02): pairs with kit v0.10.2

**Requires `k2-mpc-base` v0.10.2** (the first host release after v0.10.0.3; it keeps the
disk-sync fix). This pack's code and tests are unchanged from v0.2.11.

- Pairs with kit v0.10.2: the client as a library only, presence and marks as data,
  per-connection carets and the caret re-send. The kit's `join`, `join_shared` and
  `join_replacing` are unchanged, and this pack's code doesn't build or match the roster types
  that changed.
- `Cargo.lock`: k2-mpc-base 0.10.2 (only the kit's crate version moves); the crate version.

## v0.2.11 (2026-11-01): pairs with kit v0.10.0.3

**Requires `k2-mpc-base` v0.10.0.3** (v0.10.0.2 plus the disk-sync fix). This pack's code and
tests are unchanged from v0.2.10.

- Pairs with kit v0.10.0.3: the disk-sync fix.
- `Cargo.lock`: k2-mpc-base 0.10.0+3 (only the kit's crate version moves); the crate version.

## v0.2.10 (2026-10-31): pairs with kit v0.10.0.2

**Requires `k2-mpc-base` v0.10.0.2** (v0.10.0.1 plus the licence; no kit code change). This
pack's code and tests are unchanged from v0.2.9.

- **Licence: MIT OR Apache-2.0**, as the kit and the engine: `LICENSE-MIT` and `LICENSE-APACHE`
  at the root, `license` in the crate (by `license.workspace`). README and NOTICE.md say so. The
  test corpus's `Cargo.toml` and `package.json` are test data and are unchanged. No code
  change.
- `Cargo.lock`: k2-mpc-base 0.10.0+2 (only the kit's crate version moves); the crate version.

## v0.2.9 (2026-10-30): pairs with kit v0.10.0

**Requires `k2-mpc-base` v0.10.0** (structured kinds and the grid, for CSV, on top of
kit v0.9.7.1, whose whole-line `write --base` this pack took in v0.2.8: that entry stands).
This pack gets no grid and no new verb; what changed for it:
- **The grid's arrival doesn't affect it.** The kit's grid tier (structured roots, the grid
  verbs, presence by key, element blame) is used only by packs that declare structured roots;
  a text doc stays a text root, and its tests and goldens are unchanged (checked on a build
  node).
- **Breaking items absorbed:**
  - `PersonAction` gained the grid tier's rows (`RowInsert` … `DropDeleted`):
    `parity_row` maps them **N/A** (a text doc has no rows or columns), listing the grid verbs
    as absent (`row insert` … `rows drop-deleted`); `docs/PARITY.md` has the row.
  - `At` is no longer `Copy` (it gained `At::Elem`, a grid cell by key): nothing here
    copied one, so no code change.
- **Store format 6 is lazy:** a store is stamped 6 (with the `elem_writes` table) only when
  it writes its first structured doc. A store holding only this pack's docs stays at format 5
  byte for byte, so a kit v0.9.7.1 build still reads and writes it.
- **Error ids:** `MPC-E806 header_names_unrendered` and `MPC-E807 header_only_row_blank`
  come from the grid's `header on` verb, which this pack doesn't list: not visible here.
  The Export row (`export`, `export --version`) stays live as in v0.2.7.
- `Cargo.lock`: k2-mpc-base 0.10.0; the crate version.

## v0.2.8 (2026-10-30): pairs with kit v0.9.7.1

**Requires `k2-mpc-base` v0.9.7.1** (crate version `0.9.7+1`). The kit's `write --base` now
merges by whole lines (it could splice two lines that start alike into one; possible text
corruption, kit v0.1.0 through v0.9.7). What changes for CSV-as-text users:
- **Two agents editing different cells of the same row: the second is refused and retries.**
  A row is one line, and agent writes that touch a line someone else changed since the
  agent's version are refused as a conflict; the agent re-reads and writes again. Different
  rows, adjacent ones too, and appended rows still merge. People typing live are unchanged.
- Tests: `concurrent_row_and_cell_edits_merge_in_every_style` keeps adjacent rows and two
  appended rows and now has cells in different rows; new
  `two_cells_of_one_row_conflict_and_the_retry_lands` (the second write conflicts on row 3,
  the retry from the current version lands, in LF, CRLF and CR). README and
  docs/HOST-INTEGRATION.md say so.
- `Cargo.lock`: k2-mpc-base 0.9.7+1; the crate version 0.2.8.

## v0.2.7 (2026-10-29): pairs with kit v0.9.7

**Requires `k2-mpc-base` v0.9.7** (it skips v0.9.6, a one-fix release). Pack changes:
- **The parity row "Export" is live:** `ParityRow::live(a, &["export", "export --version"])`.
  The kit now exports: `export` (needs read) and `export --version V` (needs history) give the
  file through the kit's export registry (as-is in the kit; format exporters are the host's).
  The old N/A row listed `export` as a verb that must not exist, which the kit's registry now
  has, so the parity check would fail against it. `docs/PARITY.md`'s Export row (the parity test
  checks the table names each verb) and the parity test's counts (28 live rows, no N/A) follow.
- `Cargo.lock`: k2-mpc-base 0.9.7; the crate version. No other pack code change: the kit's
  v0.9.7 changes (stable error ids, handles in `run_tool` output, an undo that keeps others'
  words, outside saves merged line by line) leave this pack's tests and goldens as they were
  (`scripts/check.sh` on a build node, every step green, nothing re-blessed). No store format
  change.

The kit's changes since v0.9.5 (its CHANGELOG has the details):
- **v0.9.6:** an outside save that deleted a line and typed it back could leave the line
  twice; the outside-save merge now diffs each side on whole lines.
- **v0.9.7, the Live-tab release:** the live typing APIs (the hunk channel, `edit_at_base`,
  `events_since`, undo over the channel, handles instead of pids in `run_tool` output for App
  viewers, roster push, participant overflow); an undo never changes a word someone
  else wrote, and says so instead; speed work (incremental write-back and blame, the
  engine's position index); outside saves merged line by line; exports (`Session::file_at`,
  the export contract, the export verbs); stable error ids (`MPC-Ennn`, `docs/ERRORS.md`); host
  guidance per surface, relative paths in refusals and hard-linked files declined; the vendored
  engine at k2-yrs k2.6.3.

## v0.2.6 (2026-10-29)

**Requires `k2-mpc-base` v0.9.5** (a hotfix). No pack code change: `Cargo.lock` and the crate
version only. Nothing to do for this pack; no store format change. The kit's changes:
- **Outside saves:** v0.9.4 narrowed the window in which an outside edit could be corrupted
  after a change that moved no byte; v0.9.5 closes it.
  - A plain-editor save that arrived within the write delay after such a change and an edit
    not yet written back could still land beside the restored text (`LINE three3`).
  - An outside save is now a three-way merge onto the live doc: `write --base`'s merge when
    clean.
  - Where the save overlaps an unwritten change, both are kept, as before, now as whole
    lines and in a deterministic order (the live side first).
- **Echo detection:** a person's save that recreated the bytes of an earlier kit write is no
  longer discarded once they have saved in between. Suppressed echoes are reported
  (`AuditEvent::EchoSuppressed`).
- **Hardening:** client updates carrying subdocuments are refused (the kit never uses them),
  with `DocError::Unaccepted`. A stored doc holding one is quarantined
  (`DocError::Quarantined`). The vendored engine is updated to k2-yrs k2.2.2.
- The disk-sync audit gains `SyncDrift::Pending`.

## v0.2.5 (2026-10-29)

**Requires `k2-mpc-base` v0.9.4** (a hotfix). No pack code change: `Cargo.lock` and the crate
version only. The kit fixes an outside edit that could be corrupted after a change that moved
no byte (since v0.1.0): an edit and its undo, a delete and a retype, or a rewrite and back,
then a plain-editor edit of the same text, could land beside the restored copy (`LINE
three3`) while the doc reported clean. The kit now keeps its disk replica on the doc's own
elements, and adds `Session::audit_disk_sync()` (the sync check). Nothing to do for
this pack; no store format change.

## v0.2.4 (2026-10-28)

**Requires `k2-mpc-base` v0.9.3.** No pack code change: `Cargo.lock` and the crate version
only. The kit now makes every edit on the doc itself, as the participant's client (no
throwaway replica per edit: byte-identical results, far cheaper as history grows), with a
sampled runtime check against the old path (`Config::edit_check_every`, two new
`AuditEvent` variants). It builds its engine from `vendor/yrs` (Yrs v0.28.0 plus the fork's
patches, MIT) by path, so the lock's `yrs` entry loses its registry source; nothing else
changes for this pack. No store format change.

## v0.2.3 (2026-10-28)

**Requires `k2-mpc-base` v0.9.2** (additive: tier 0 → text promotion keeping history,
`approvals --all`, claims that never overlap at a shared edge, the engine's text cache; no
store format change). No pack code change: `Cargo.lock` and the crate version only.

## v0.2.2 (2026-10-28)

Docs only: `HOST-INTEGRATION.md` and `PARITY.md` no longer tell hosts to strip a leading BOM from
`write` bodies; base v0.9.1 does it (`Pack::writes_bom`). Requires `k2-mpc-base` v0.9.1.
`scripts/check.sh` checks formatting of this crate only (`cargo fmt -p k2-mpc-text`), so the kit's
own style and its vendored model don't fail the pack's check.

## v0.2.1 (2026-10-28)

**Requires `k2-mpc-base` v0.9.1** (its double-BOM fix covers this pack with no code change).
`Cargo.lock` and the crate version only.

## v0.2.0 (2026-10-28)

Planned as v0.2.0. Still requires `k2-mpc-base` v0.9.0.

- **CSV and TSV as text (`csv-as-text`):** an early multiplayer path for tables, until a
  grid pack exists.
  - A new group `csv` (family `Family::CsvAsText`, name `csv-as-text`) for `.csv` and
    `.tsv`: 4 MiB, LF for new line breaks, the same byte-exact codec.
  - `.psv`, `.tab` and `.dsv` stay unknown (plain text under the strict guard), so a grid
    pack takes over exactly `.csv` and `.tsv`.
  - **Breaking:** `Family` has a new variant. A host that matches on it exhaustively adds an
    arm.
- **Fidelity:** a CSV/TSV corpus of 7 files and 1 refusal.
  - The accepted files: RFC 4180 with CRLF, quoted fields with line breaks inside, an
    Excel "CSV UTF-8" export (BOM, CRLF), 240 columns, the semicolon dialect with decimal
    commas, a TSV, and a classic-Mac (CR) Excel file.
  - The refusal is a CRLF file with a bare LF inside a quoted cell, as Excel on Windows
    writes it (`mixed_line_endings`).
  - The whole corpus is now 53 files (46 accepted across six families, 7 refused).
  - A second random-edit property test runs on the CSV files, with inserts made of
    delimiters, quotes and cells.
  - `PROPTEST_CASES` sets the case count of both random-edit tests (512 by default).
- **Session tests for tables:**
  - Two agents read one version and edit different rows with `write --base`, at the same
    moment from two threads. Both edits land, and the BOM and CRLF are kept.
  - Adjacent rows, two cells of one row, and two appended rows merge in LF, CRLF and CR
    files.
  - A row moved by one agent and edited by another from the same base conflicts, then
    lands on a re-read. A column swap against a cell edit conflicts too. These show that
    text mode has no row or column identity.
- **Docs:**
  - README: the table row, and what text-mode CSV does and doesn't do (no row or column
    identity, no shape checks).
  - `docs/HOST-INTEGRATION.md`: the routing order (`.csv`/`.tsv` go to this pack until a
    grid pack ships, then to the grid pack first), the family, and the checklist.

## v0.1.0 (2026-10-28)

First release of the plain-text pack for Multi-Player Cores (MPC). **Requires `k2-mpc-base`
v0.9.0**, checked out beside this repo (`../k2-mpc-base`).

- **`TextPack` / `PACK`:** one pack for code, configuration, markup and diagram sources.
  - One schema (`text`) with one text root (`source`), shared by every type, so a rename
    between text types keeps the doc.
  - `TextPack::for_path(path)` picks a file's type. `PACK` is the pack for unknown types.
- **File-type table (`types`):** data, not code.
  - 218 extensions in 7 groups and 5 families (`text`, `code`, `config`, `markup`,
    `diagram`), plus well-known file names, name prefixes and an 81-extension not-text list.
  - Settings that vary by type: the size cap (4 MiB; logs 1 MiB), the line-ending style for
    new line breaks in a file with none (CRLF for `.bat`/`.cmd`), and the control-byte
    guard (strict for unknown types).
- **Codec:** byte-exact.
  - The BOM, the line endings (LF, CRLF and, new over the kit's text codec, bare CR) and the
    final newline are restored. Nothing is normalised.
  - Refusals are typed, with the kit's codes: `too_large`; `not_utf8`, which names a
    UTF-16/32 BOM or gives the first bad offset; `binary` (NUL, or a control byte in an
    unknown type); and `mixed_line_endings`, with the counts.
  - Encoding a doc that holds a CR is a loud `PackError`, never a mixed file.
- **Fidelity:** a corpus of 39 accepted files across the five families and 6 refused files.
  Each accepted file is checked:
  - byte-exact through doc and store, and through live sessions on disk (`cat`, a no-op
    `replace`/`sed -i`/`write --base`, a one-word edit, write-back);
  - with a 512-case random-edit property test, checked against the original bytes.
- **Parity:** `docs/PARITY.md` lists the text tier's 31 rows as data (27 live, Export N/A,
  3 deferred). `tests/agent_parity.rs` runs the kit harness on five of the pack's types, with
  negative controls. The pack adds no verbs.
- **`docs/HOST-INTEGRATION.md`:** what a host needs to open text files with this pack.
- **`scripts/check.sh`:** fmt, clippy (`-D warnings`), tests, the licence gate, and the
  kit's engine-free check.
