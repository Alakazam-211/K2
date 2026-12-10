# Changelog

## v0.7.30: pairs with kit v0.27.0

**Requires `k2-mpc-base` v0.27.0**. This pack's behaviour is unchanged from v0.7.29.

- Pairs with kit v0.27.0, and so with kit v0.26.0's changes, for which this pack had no release;
  neither requires a change of a pack. Kit v0.27.0's pack API additions are opt-in: a mint floor
  a pack may report per version (`IndexDraft::with_mint_floor`; a pack that reports none sees
  nothing change) and `BlobVerbCtx::last_changed_by_caller` for verbs; `OpRefusal` is
  `#[non_exhaustive]`, which this pack doesn't match. The other changes are the host's (v0.26.0:
  the client's optional `minWire`, and `capabilities` lists two more error ids; v0.27.0: a tier-0
  revert, undo or redo of the head version on a file type whose merge guards stale saves) and the
  native engine's (off; the kit's tag carries its adapter, which a default build doesn't compile).
- `scripts/check-yanked.sh` and its self-test, in `scripts/check.sh` (tooling; no library change):
  no tracked `Cargo.lock` may pin a version its registry has yanked (cargo-deny's advisories
  check, its yanked rule alone deciding; it fails closed without cargo-deny or the registry's
  index). The self-test moves one lock to a yanked version with cargo and must see that one
  finding. The kit's `tools/check-yanked.sh` and `tools/test-check-yanked.sh`, word for word.
- `Cargo.lock`: k2-mpc-base 0.27.0 and the crate version 0.7.30, and `serde`, `serde_core` and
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

## v0.7.29: pairs with kit v0.25.0

**Requires `k2-mpc-base` v0.25.0**. A live Markdown doc is held to the file size its decode opens.

- **A live edit past the file's size limit is refused (`MPC-E910`).** The pack gives the kit its cap
  (`Pack::max_file_bytes`: `MAX_FILE_BYTES`, 4 MiB on disk), the one its decode refuses a larger
  file at, and the kit holds a live doc to it: a change that would make the file larger is refused
  with nothing applied, and one landing at exactly the cap applies. Outside saves are decided by the
  decode, as at open. Needs kit v0.25.0.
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

## v0.7.28: pairs with kit v0.24.0

**Requires `k2-mpc-base` v0.24.0**. This pack's behaviour is unchanged from v0.7.27.

- Pairs with kit v0.24.0. Its one pack API addition is opt-in: a container's own record
  (`DraftNode::own`, declared with `IndexSpec::with_own_records`; index row format 3). Its other
  changes are the host's (a person's edit never waits behind an agent flood; the store checks a log
  entry's engine, `MPC-E527`; commit durability changed live; memory: shared texts, the undo
  history's size, freed memory after write-backs) and the native engine's (off).
- `Cargo.lock`: k2-mpc-base 0.24.0; the crate version.

## v0.7.27: pairs with kit v0.23.0

**Requires `k2-mpc-base` v0.23.0**. This pack's behaviour is unchanged from v0.7.26.

- Pairs with kit v0.23.0. It changes no pack API but one: a blob pack's `merge3_known` is also asked
  for a revert (`SaveBase::Revert`, base the version taken away, ours head, theirs the version
  before it; the default calls `merge3_bytes`). Its other changes are the host's (undo, redo and
  revert on a blob doc, a batch of verbs, a blob verb that plans with no lease, holds that bind an
  agent's whole-file write, the store's cache at 64 MiB, grouped commits as an opt-in) and the
  native engine's (off).
- `Cargo.lock`: k2-mpc-base 0.23.0; the crate version.

## v0.7.26: pairs with kit v0.22.0

**Requires `k2-mpc-base` v0.22.0**. This pack's behaviour is unchanged from v0.7.25.

- Pairs with kit v0.22.0. Its pack API additions have defaults this pack keeps (`Pack::checks_edits`
  and `Pack::check_edit`, `Pack::text_units`, and for blob packs `BlobPack::verbs`,
  `BlobPack::errors`, `BlobPack::hold_reach`, `BlobPack::save_pairing`,
  `BlobPack::judge_across_save`); its other changes are the host's (a read that survives a failed
  render, where each change is, verbs on a blob doc, a typed refusal for a store another process
  holds). So a Markdown doc behaves as in v0.7.25; a call's result gains the kit's `view`, `dry_run`
  and `changed.bytes`.
- `Cargo.lock`: k2-mpc-base 0.22.0, with the kit's new `libc` dependency (glibc targets); the crate
  version.

## v0.7.25: pairs with kit v0.21.0

**Requires `k2-mpc-base` v0.21.0**: the pack's first own refusal is a registered pack refusal id
(`Pack::errors`, kit v0.21.0).

- Pairs with kit v0.21.0. Its other pack API additions have defaults this pack keeps
  (`Pack::check_merged_view`, `BlobPack::merge3_known`, `BlobPack::save_lineage`); its other
  changes are the host's (the version an app opened, a call's result as data, kept pairs and
  claim bytes on events).
- **Heading addresses**: every heading has an address, `@h:<slug>` (a native ID in the kit's
  address grammar), by GitHub's anchor rule on its text: lowercased; letters, numbers,
  combining marks, `-` and `_` kept; each space a `-`; anything else dropped; a repeat numbered
  `-1`, `-2` in document order (`section::slug`, `section::addresses`, `section::resolve`).
  `replace-section --heading @h:<slug>` names that one heading. An address that names no
  heading is refused, exit 2, with the pack's first own refusal, `MARKDOWN-E001
  no_such_heading` (`Pack::errors`), never resolved to the nearest heading. A `--heading` value
  starting `@h:` is an address (in v0.7.24 it is a heading's text); `--heading '# @h:x'` names
  that text.
- **The pack's ID table** (`Pack::ids`): `heading-address` and `heading-text`, generated into
  `docs/IDS.md` and checked against the registry by a lib test.
- `Cargo.lock`: k2-mpc-base 0.21.0 (only the kit's crate version moves); the crate version.

## v0.7.24: pairs with kit v0.20.0

**Requires `k2-mpc-base` v0.20.0**. This pack's behaviour is unchanged from v0.7.23.

- Pairs with kit v0.20.0, whose changes are the host's: a store holding native-engine docs opens and
  refuses only those docs; writer IDs follow people, devices and agents (person-writer reuse on by
  default, used only when the host sends a device key); a writers cap per doc, off by default, with
  a near-cap audit notice. No pack API changes, so this pack behaves as in v0.7.23.
- **The target scan** (tooling; no library change): `scripts/targets.txt` lists every test target of
  the pack (lib unit tests, doc examples, integration tests, the example), every feature of its
  manifest, and the gate part that runs each, or why none does. `scripts/check-targets.sh` reads the
  manifests, the sources and `scripts/check.sh`'s commands, with no build, and fails on a target or
  feature with no row, a row with no target, a part that doesn't run what its row says, a test-only
  feature no part turns on, and an `#[ignore]` whose reason names no runner;
  `CHECK_TARGETS_LANDING=1` also refuses a row waiting on a ruling. `scripts/test-check-targets.sh`
  plants one case of each in a copy of the tree. Both run first in `scripts/check.sh`. The kit's
  `tools/check-targets.sh`, with the pack's gate shape. It prints the md5 of its shared copy (the
  script but for its two settings) and of the self-test, the same in every pack, so a drift shows.
- `Cargo.lock`: k2-mpc-base 0.20.0 (only the kit's crate version moves); the crate version.

## v0.7.23: pairs with kit v0.19.0

**Requires `k2-mpc-base` v0.19.0**. This pack's behaviour is unchanged from v0.7.22.

- Pairs with kit v0.19.0. Its changes for a pack: `ContainerFields`, `BlobView` and `ViewSchema`
  gain fields (build them with `..X::NONE`); a claim's end events carry its element addresses and
  an outside save that removes a claim's elements ends it `gone_outside_save`; presence gains a
  view address and a time position; the keyed watch gains the `outside_save` and `verb_refused`
  frames; chunked version storage, off by default. This pack's text docs use none of them, so it
  behaves as in v0.7.22.
- Public text: the CHANGELOG, docs, doc comments and test messages name parity rows by their
  action and the demo's findings in words; `scripts/check-labels.sh` also blocks parity-row,
  finding and run labels, branch names and engine codes.
- `Cargo.lock`: k2-mpc-base 0.19.0 (only the kit's crate version moves); the crate version.

## v0.7.22 (2026-11-12): pairs with kit v0.18.0

**Requires `k2-mpc-base` v0.18.0**. This pack's behaviour is unchanged from v0.7.21.

- Pairs with kit v0.18.0. Its changes for a pack: build the view index's structs with
  `..X::default()` (and the schema's parts with `..X::NONE`); a keyed doc's `MPC-E822` is
  `SessionError::KeyedAtLimit`; an optional per-pack keyed limit (`Pack::keyed_entries_default`);
  verb state, derived values per unit and placements in 3D, all additive with defaults. This pack's
  text docs use none of them, so it behaves as in v0.7.21.
- Public text in plain words: internal labels in docs, comments and test names are now plain
  descriptions, and `scripts/check-labels.sh` (run by `scripts/check.sh`) fails on one. The
  CHANGELOG's lines are wrapped to at most 100 characters, words unchanged.
- `Cargo.lock`: k2-mpc-base 0.18.0 (only the kit's crate version moves); the crate version.

## v0.7.21 (2026-11-12): pairs with kit v0.17.0

**Requires `k2-mpc-base` v0.17.0**. This pack's code and tests are unchanged from v0.7.20.

- Pairs with kit v0.17.0. Its changes: text → tier 0 (`demote_text_file`, the host's call for a text
  doc whose type now routes to tier 0), the carrier's pairing (opt-in by `Pack::wants_pairing`, new
  error `MPC-E521`), the live grid (wire 3, additive), and an outside save on unwritten changes
  keeping both on a keyed doc that isn't a table. This pack's text docs use none of the new hooks
  and keep no carrier, so it behaves as in v0.7.20. Markdown stays live text: nothing it opens is
  demoted.
- `Cargo.lock`: k2-mpc-base 0.17.0 (only the kit's crate version moves); the crate version.

## v0.7.20 (2026-11-12): pairs with kit v0.16.0

**Requires `k2-mpc-base` v0.16.0**. This pack's code and tests are unchanged from v0.7.19.

- Pairs with kit v0.16.0. Its changes are additive: the view schema, addresses and view
  index, the keyed watch (new frames behind the feature `keyed_watch`; wire still 3) with view
  deltas, roster addresses, and the structure index's row format 2. The pack hooks it adds
  (`Pack::view_schema`, `view_derive`, `address_of` / `key_of`, `watch_extras`) are provided
  methods with defaults, and this pack declares none of them: its text docs have no view schema
  and no keyed watch (the hunk channel), so it behaves as in v0.7.19. No new error id.
- `Cargo.lock`: k2-mpc-base 0.16.0 (only the kit's crate version moves); the crate version.

## v0.7.19 (2026-11-12): pairs with kit v0.15.1

**Requires `k2-mpc-base` v0.15.1**. This pack's code and tests are unchanged from v0.7.18.

- Pairs with kit v0.15.1. Its changes are speed on keyed docs that aren't tables (a structured
  read, field verbs and a one-element list change cost what they touch; an untouched open
  renders nothing) and the pack contract's carrier row for a pack that keeps a carrier; this
  pack's text docs keep no carrier, so it behaves as in v0.7.18. No kit API, wire or error id
  changed.
- `Cargo.lock`: k2-mpc-base 0.15.1 (only the kit's crate version moves); the crate version.

## v0.7.18 (2026-11-11): pairs with kit v0.15.0

**Requires `k2-mpc-base` v0.15.0**. This pack's code and tests are unchanged from v0.7.17.

- Pairs with kit v0.15.0. Its additions are additive or provided methods with defaults (turns,
  focus and range, `Pack::container_of`, the carrier hook `Pack::wants_carrier` and
  `Pack::encode_from`, host cache keys); this pack overrides none of them, so its merges and
  docs behave as in v0.7.17. One thing shows on this pack's changes with no change here: the
  kit now names the pack verb that made a change, so a `replace-section` run through the
  kit's `run_tool` carries `replace-section` in `ChangeEvent::verb` and `ChangeInfo::verb`.
  The kit's changes for keyed docs (a size limit; an app's save over the kit's write keeps
  both) are for keyed docs, not this pack's text docs.
- `Cargo.lock`: k2-mpc-base 0.15.0 (only the kit's crate version moves); the crate version.

## v0.7.17 (2026-11-11): pairs with kit v0.14.0

**Requires `k2-mpc-base` v0.14.0**. This pack's code and tests are unchanged from v0.7.16.

- Pairs with kit v0.14.0. Its additions are provided methods with defaults
  (`Pack::check_merged`, `Host::conflict_copy_name`) and person-writer reuse, off by default;
  this pack overrides none of them, so its merges and docs behave as in v0.7.16. The kit's
  tier-0 change (an app's save over an agent's write keeps both) is for blob files, not this
  pack's text docs.
- `scripts/private-allow.txt`'s header says what `scripts/check-private.sh` skips (only the
  allowlist itself). v0.7.16's pairing line names the kit tag alone.
- `Cargo.lock`: k2-mpc-base 0.14.0 (only the kit's crate version moves); the crate version.

## v0.7.16 (2026-11-10): pairs with kit v0.13.1

**Requires `k2-mpc-base` v0.13.1**. This pack's code and
tests are unchanged from v0.7.15.

- Pairs with kit v0.13.1 (no kit API change since v0.13.0).
- `scripts/check-private.sh` is the kit's (k2-mpc-base `tools/check-private.sh`): its patterns
  are no longer in the tree. It reads them from `MPC_PRIVATE_PATTERNS`, else the file
  `MPC_PRIVATE_PATTERNS_FILE` names, else `~/.config/k2-mpc/private-patterns.txt`, and with
  none it exits 2. `scripts/private-allow.txt` works as before.
- `Cargo.lock`: k2-mpc-base 0.13.1 (only the kit's crate version moves); the
  crate version.

## v0.7.15 (2026-11-10): pairs with kit v0.13.0

**Requires `k2-mpc-base` v0.13.0** (the tag at its public cut 8bcbc39b; release commit
3e967520). This pack's code and tests are unchanged from v0.7.14.

- Pairs with kit v0.13.0: the structure index, anchors, comment threads and claims by node for
  blob packs (opt-in per pack and per host). This pack is a text pack with no index, so nothing
  here changes.
- `Cargo.lock`: k2-mpc-base 0.13.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.7.14 (2026-11-07): pairs with kit v0.12.0

**Requires `k2-mpc-base` v0.12.0** (the tag at its public cut 178b449e; release commit
33b41c81). This pack's code and tests are unchanged from v0.7.13.

- Pairs with kit v0.12.0: the log entry's body (`LogEntry.body: EntryBody`), the grid row
  limit (`Config::grid_max_rows`, `MPC-E802` `what` `rows`) and the grid paths made linear.
  This pack's code builds and reads no `LogEntry` and holds no grid, so nothing here changes.
- `Cargo.lock`: k2-mpc-base 0.12.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.7.13 (2026-11-04): pairs with kit v0.11.1

**Requires `k2-mpc-base` v0.11.1** (the tag at its public cut d9927a6e; release commit
ae2ac947). This pack's code and tests are unchanged from v0.7.12.

- `Cargo.lock`: k2-mpc-base 0.11.1 (only the kit's crate version moves; no `mpce` entry); the
  crate version.

## v0.7.12 (2026-11-04): pairs with kit v0.11.0

**Requires `k2-mpc-base` v0.11.0** (the tag at its public cut 386ccd77; release commit
49e94018). The kit's positional default stays warn in this release.

- **`replace-section` declares its position units and its positional address.**
  `.positions(&[PositionForm::new("--nth", Unit::PackNth)])`: `--nth K` is the Kth matching
  section, so a host's `capabilities` shows the verb's row (`--nth`, `pack_nth`) instead of
  "undeclared". `.positional(...)`: the kit finds `--nth K` (or `--nth=K`) in a call, so an
  agent's `replace-section --nth K` with no `--if-version` gets the kit's positional rule:
  applied with a `note: ` warning naming `positional_needs_version` (MPC-E171) in the kit's
  warn mode, refused in its refuse mode. A person's edit, an edit with `--if-version`, and
  one without `--nth` are as before.
- Tests (`tests/agent_parity.rs`): `parity::positions::check` on the pack's registry and the
  declared form; the positional finder (`--nth 2`, `--nth=3`, none, and a `--heading` value
  spelled `--nth`); and, through the parity harness, an agent's `--nth 2` without a version
  applies with the one warning while the same verb without `--nth` gets none.
- `Cargo.lock`: k2-mpc-base 0.11.0 (only the kit's crate version moves; no `mpce` entry); the
  crate version.
- `scripts/check-windows-names.sh` and its self-test, in `scripts/check.sh`: every path must be one
  Windows can check out.

## v0.7.11 (2026-11-02): pairs with kit v0.10.2

**Requires `k2-mpc-base` v0.10.2** (the first host release after v0.10.0.3; it keeps the
disk-sync fix). This pack's code and tests are unchanged from v0.7.10.

- Pairs with kit v0.10.2: the client as a library only, presence and marks as data,
  per-connection carets and the caret re-send. The kit's `join`, `join_shared` and
  `join_replacing` are unchanged, and this pack's code doesn't build or match the roster types
  that changed.
- `Cargo.lock`: k2-mpc-base 0.10.2 (only the kit's crate version moves); the crate version.

## v0.7.10 (2026-11-01): pairs with kit v0.10.0.3

**Requires `k2-mpc-base` v0.10.0.3** (v0.10.0.2 plus the disk-sync fix). This pack's code and
tests are unchanged from v0.7.9.

- Pairs with kit v0.10.0.3: the disk-sync fix.
- `Cargo.lock`: k2-mpc-base 0.10.0+3 (only the kit's crate version moves); the crate version.

## v0.7.9 (2026-10-31): pairs with kit v0.10.0.2

**Requires `k2-mpc-base` v0.10.0.2** (v0.10.0.1 plus the licence; no kit code change). This
pack's code and tests are unchanged from v0.7.8.

- **Licence: MIT OR Apache-2.0**, as the kit and the engine: `LICENSE-MIT` and `LICENSE-APACHE`
  at the root, `license` in the crate (by `license.workspace`). README and NOTICE.md say so. No
  code change.
- `Cargo.lock`: k2-mpc-base 0.10.0+2 (only the kit's crate version moves); the crate version.

## v0.7.8 (2026-10-30): pairs with kit v0.10.0

**Requires `k2-mpc-base` v0.10.0** (structured kinds and the grid, for CSV, on top of
kit v0.9.7.1, whose whole-line `write --base` this pack took in v0.7.7: that entry stands).
This pack gets no grid and no new verb; what changed for it:
- **The grid's arrival doesn't affect it.** The kit's grid tier (structured roots, the grid
  verbs, presence by key, element blame) is used only by packs that declare structured roots;
  a Markdown doc stays a text root, and its tests and goldens are unchanged (checked on a build
  node).
- **Breaking items absorbed:**
  - `PersonAction` gained the grid tier's rows (`RowInsert` … `DropDeleted`):
    `parity_row` maps them **N/A** (a Markdown doc has no rows or columns), listing the grid verbs
    as absent (`row insert` … `rows drop-deleted`); `docs/PARITY.md` has the row.
  - `At` is no longer `Copy` (it gained `At::Elem`, a grid cell by key): the demo clones
    the caret it passes twice (`set_cursor(sam, ROOT, at.clone(), at)`).
- **Store format 6 is lazy:** a store is stamped 6 (with the `elem_writes` table) only when
  it writes its first structured doc. A store holding only this pack's docs stays at format 5
  byte for byte, so a kit v0.9.7.1 build still reads and writes it.
- **Error ids:** `MPC-E806 header_names_unrendered` and `MPC-E807 header_only_row_blank`
  come from the grid's `header on` verb, which this pack doesn't list: not visible here.
  The Export row (`export`, `export --version`) stays live as in v0.7.6.
- `Cargo.lock`: k2-mpc-base 0.10.0; the crate version.

## v0.7.7 (2026-10-30): pairs with kit v0.9.7.1

**Requires `k2-mpc-base` v0.9.7.1** (crate version `0.9.7+1`). The kit's `write --base` now
merges by whole lines (it could splice two lines that start alike into one; possible text
corruption, kit v0.1.0 through v0.9.7). What changes:
- **Agent writes touching a line someone else changed are refused as a conflict; re-read and
  retry.** Two agents changing different words of one line now conflict (the second re-reads
  and writes again); different lines, adjacent ones too, still merge.
- **The demo's golden transcript** (`tests/golden/multiplayer_demo.txt`) changes by one line:
  agent-c's conflicting `write --base 6` (step 4, already a conflict at v0.9.7) now quotes the
  whole conflicting line on each side, `yours "Drafted by the team in 2026.", now "Drafted by
  the team; reviewed by B."`, instead of the characters that differed (`" in 2026"`, `";
  reviewed by B"`): the kit's conflict sides are whole lines. Same line, same exit code (1),
  same notes, nothing applied.
- `Cargo.lock`: k2-mpc-base 0.9.7+1; the crate version 0.7.7. No other pack code change.

## v0.7.6 (2026-10-29): pairs with kit v0.9.7

**Requires `k2-mpc-base` v0.9.7** (it skips v0.9.6, a one-fix release). Pack changes:
- **The parity row "Export" is live:** `ParityRow::live(a, &["export", "export --version"])`.
  The kit now exports: `export` (needs read) and `export --version V` (needs history) give the
  file through the kit's export registry (as-is in the kit; format exporters are the host's).
  The old N/A row listed `export` as a verb that must not exist, which the kit's registry now
  has, so the parity check would fail against it. `docs/PARITY.md`'s Export row (the parity test
  checks the table names each verb) and the parity test's counts (28 live rows, no N/A) follow.
- **The demo's golden transcript** (`tests/golden/multiplayer_demo.txt`) changes by one
  line: agent-b's refused `replace --old TODO` (two matches, exit 1) now ends its stderr
  summary with the refusal's stable id, `nothing applied to plan.md · v8 (MPC-E126)`. The kit
  appends the id to an edit verb's "no" since v0.9.7 (`ToolOutput::refusal`); the wording,
  exit code and everything else the demo prints are unchanged (the whole transcript was
  diffed on a build node: that line only, edited by hand, not re-blessed).
- `Cargo.lock`: k2-mpc-base 0.9.7; the crate version. No other pack code change: the kit's
  other v0.9.7 changes (handles in `run_tool` output for App viewers, an undo that keeps
  others' words, outside saves merged line by line) leave this pack's tests and goldens as
  they were (checked on a build node). No store format change.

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

## v0.7.5 (2026-10-29)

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

## v0.7.4 (2026-10-29)

**Requires `k2-mpc-base` v0.9.4** (a hotfix). No pack code change: `Cargo.lock` and the crate
version only. The kit fixes an outside edit that could be corrupted after a change that moved
no byte (since v0.1.0): an edit and its undo, a delete and a retype, or a rewrite and back,
then a plain-editor edit of the same text, could land beside the restored copy (`LINE
three3`) while the doc reported clean. The kit now keeps its disk replica on the doc's own
elements, and adds `Session::audit_disk_sync()` (the sync check). Nothing to do for
this pack; no store format change.

## v0.7.3 (2026-10-28)

**Requires `k2-mpc-base` v0.9.3.** No pack code change: `Cargo.lock` and the crate version
only. The kit now makes every edit on the doc itself, as the participant's client (no
throwaway replica per edit: byte-identical results, far cheaper as history grows), with a
sampled runtime check against the old path (`Config::edit_check_every`, two new
`AuditEvent` variants). It builds its engine from `vendor/yrs` (Yrs v0.28.0 plus the fork's
patches, MIT) by path, so the lock's `yrs` entry loses its registry source; nothing else
changes for this pack. No store format change.

## v0.7.2 (2026-10-28)

**Requires `k2-mpc-base` v0.9.2** (additive: tier 0 → text promotion keeping history,
`approvals --all`, claims that never overlap at a shared edge, the engine's text cache; no
store format change). No pack code change: the pending-approvals row picks up the kit's
`--all` cases with no list change. `scripts/check.sh` now checks this crate's formatting only
(`cargo fmt -p k2-mpc-markdown`), so the kit's own style and its vendored model don't fail the
pack's check.

## v0.7.1 (2026-10-28)

**Requires `k2-mpc-base` v0.9.1** (additive: `edit_with_options`, the `run_tool` flag, the
`approvals` alias of `log --pending`, one BOM on `write`; fixes for blame's `restored by` on a
partly restored line and for last-edit notes). No pack code change: the double-BOM fix comes
through the kit's `TextFilePack`, and the pending-approvals row may leave the `approvals` alias
out. The demo's transcript now shows both demo findings fixed (`restored by` on scenes 6 and 8;
no `edited lines 25–26` notes), and the demo fails if a partly restored line lacks it.

**A multiplayer demo** (`docs/DEMO.md`): three agents and one person on one Markdown doc through the
kit's sessions, headless and deterministic. It covers presence notes; a claim, a bounce and a retry
with `--if-version`; a person never refused; a `write --base` merge and a conflict; exact `replace`;
undo with provenance; blame with `restored by`; and a revert. The example is
`crates/markdown/examples/multiplayer_demo.rs`. `tests/demo_transcript.rs` compares its transcript
with `tests/golden/multiplayer_demo.txt`. `docs/DEMO.md` maps each scene to a host's doc CLI, so it
can be replayed as a dogfood script. No pack or API change; no new dependency.

## v0.7.0 (2026-10-28)

**Requires `k2-mpc-base` v0.9.0** (undo, redo and revert never remove another participant's text,
and text they put back keeps its provenance: blame names who first wrote it and who put it back; a
behaviour change in undo and blame, hence the minor bump). The base's **store format is 5** (an
in-place upgrade from 4; an older build refuses it). `Cargo.lock` only; no pack change.

## v0.6.2 (2026-10-28)

**Requires `k2-mpc-base` v0.8.2** (the revert fix: a revert's conflicts no longer change across a
host restart). `Cargo.lock` only; no pack change.

## v0.6.1 (2026-10-28)

**Requires `k2-mpc-base` v0.8.1** (the undo fix: undo, redo and revert remove only their own text).
`Cargo.lock` only; no pack change.

## v0.6.0 (2026-10-28)

**Requires `k2-mpc-base` v0.8.0** (`--if-version V` on every edit verb; the kit strips it before the
pack parses argv, so `replace-section` takes it too). The usage line and `docs/PARITY.md` name
`[--if-version V]`; `Cargo.lock` moves to base 0.8.0. No other change.

## v0.5.0 (2026-10-28)

**Requires `k2-mpc-base` v0.7.0** (agent presence). The caret row lists `cursor`, `claim`,
`claim --renew`, `claim --release`; the "See who's here" row adds `activity`;
`docs/PARITY.md` updated. No other change.

## v0.4.0 (2026-10-28)

**Requires `k2-mpc-base` v0.6.0**, whose `replace` also serves find and replace (exact text,
`replace --old TEXT --new TEXT [--all]`). The find-and-replace row lists `replace` beside `sed -i`
(`parity.rs`, `docs/PARITY.md`) and `Cargo.lock` moves to base 0.6.0. No other change.

## v0.3.1 (2026-10-27)

**Requires `k2-mpc-base` v0.5.0** (store format 4; the two approval rows gain blob rows, text packs
unaffected). Only `Cargo.lock` and the crate version change; no code change.

## v0.3.0 (2026-10-27)

**Requires `k2-mpc-base` v0.4.0.** The base added tier 0's lease rows to
`PersonAction`: `parity_row` maps them N/A (a Markdown doc merges; leases are tier 0's) and
`parity()` lists the text tier's actions (`PersonAction::for_tier(Tier::Text)`), so the list,
`docs/PARITY.md` and the tests stay on the text tier's 31 rows. No other change.

## v0.2.0 (2026-10-27)

Blame is live. **Requires `k2-mpc-base` v0.3.0**, checked out beside this repo
(`../k2-mpc-base`).

- **`parity_row(P22)`** is `live(&["blame"])`, and `docs/PARITY.md` names `blame [-L a,b]`
  on `Session::blame`. The kit's three blame cases run through `tests/agent_parity.rs` on the
  Markdown pack: the tab's blame gutter against the verb, the lines in view against `-L`, and
  both refused without the history right.
- **Negative control:** v0.1.0's deferred blame row now fails against base v0.3.0
  (`UnexpectedVerb`, `StaleDeferral`), and the live row fails when `blame` is taken out of
  the registry (`MissingVerb`).
- The deferred rows are now annotations (comments and mentions) and purge.

## v0.1.0 (2026-10-27)

First release of the Markdown pack for Multi-Player Cores (MPC). It requires `k2-mpc-base`
v0.1.0, checked out beside this repo (`../k2-mpc-base`).

- **`MarkdownPack` (`PACK`):** one text root over the Markdown source. The codec round-trips
  BOM and CRLF byte for byte, with a 4 MiB limit and decline rules; `.md` and `.markdown`,
  not `.mdx`.
- **`replace-section`:** a Markdown-native verb. It handles ATX and setext headings, ignores
  fenced code and front matter, and supports `--nth` and `--include-heading`.
- **Fidelity corpus:** byte-exact through doc and store; a one-word edit changes only that
  word.
- **`docs/PARITY.md`'s 31 text-tier rows as data,** with `tests/agent_parity.rs` running the base
  harness. The deferred rows (blame, annotations, purge) are asserted absent.
- **`scripts/check.sh`:** tests, the licence gate, and the base's engine-free check.
