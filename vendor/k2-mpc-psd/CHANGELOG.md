# Changelog

## v0.1.16: pairs with kit v0.28.0

**Requires `k2-mpc-base` v0.28.0**: the pack keeps the kit's verb log of a version
(`BlobPack::keeps_verb_log`, `BlobSession::record_verb_log`), which is new in it. The crate
version is `0.1.16`; `Cargo.lock` and `fuzz/Cargo.lock` record k2-mpc-base 0.28.0 and
`crates/psd/Cargo.toml`'s kit comment names v0.28.0. As for v0.1.15, the tag is a cut commit that
leaves out `fuzz/` and `scripts/oracle/`.

- **Agents edit PSD layers through verbs** (README; `verbs`, `command`). The pack now gives its
  blob docs ten layer verbs: `layer hide`, `layer unhide`, `layer rename`, `layer opacity`,
  `layer blend`, `layer raise`, `layer lower`, `layer reorder`, `layer move` and `layer pixels`,
  each addressed by the layer's own ID, with typed refusals (`PSD-E001` to `PSD-E005`). Each reads
  the whole file, makes its edit through the edit path the round-trip gate tests (`edit`, no
  longer test-only), and writes the whole file with the vendored writer; the kit stores it as a
  new version by the caller. `PsdPack::agent_writes` is now `AgentWrites::VerbsOnly`: an agent's
  whole-file write is still refused (`MPC-E715`), its verbs run. Every verb is
  `VerbMerge::Lease` (no three-way merge of PSD bytes). `command::run` runs them for a host: one
  writer per file (the lease), claims (an agent's verb on a layer someone else claims is refused
  naming the holder; an agent must hold a claim on the layer it names), a call made on an older
  version run again on the current one or held as a conflict when a save since changed a layer
  it reads or writes, and a verb log with each version it makes. `PsdPack::hold_reach`: a hold on
  a group or an artboard reaches every layer in it.
- **The verb log is kept with each version** (`PsdPack::keeps_verb_log`, `command`). The pack
  opts into the kit's per-version verb log: after each version its layer verbs make,
  `command::run` hands the kit that version's log (the calls with their arguments, the layers each
  read and wrote, the version they were made on and the one they ran on), and anyone with
  history reads it back with `BlobSession::verb_log`. It goes with the version's content: a
  purge, an erasure of its author, retention. A refusal, a dry run and a person's save have none.
  Every version a call makes gets its log: there each pixel payload (the value of `--samples`,
  `--rgb` or `--rgba`) and any argument over `command::BULK_ARG_BYTES` (1 KiB) is its digest
  record, `{"sha256":HEX,"bytes":N,"arg":NAME}` (`command::logged_argv`), so a verb's longest
  call keeps a log well within the kit's 1 MiB limit; the version's bytes hold the payload. Calls
  whose log would still be over it (a batch of many long calls) are refused before anything runs
  (a usage error). A `layer pixels` call replaces at most 59 channels
  (`verbs::PIXEL_CHANNELS_MAX`; a 60th is a usage error). **Needs kit v0.28.0**
  (`BlobPack::keeps_verb_log`, `BlobSession::record_verb_log`).
- **Known limits.** The verbs don't render the file's composite preview again: after a visible
  change it shows the image as it was until an app that renders layers saves the file. Across
  another program's save the kit pairs no layer by its ID (the pack proves no writer keeps them),
  so a call made on a version before such a save is held (`MPC-E719`).
- The round-trip gate, test tooling only (README, "The round-trip gate"): the identity round trip
  and one-layer edits on generated files and on the public corpus, a fuzz target for the full
  reader's round trip, and the same table through the verbs (`tests/verbs_corpus.rs`), with each
  call checked to make one new version by its caller and keep the version it read.
  `tests/verbs_session.rs` checks the runner's rules. The test-only `edit` feature is gone (the
  module is the verbs' own); `mutants` is a new test-only feature for the verb path's plants.

## v0.1.15: pairs with kit v0.27.0

**Requires `k2-mpc-base` v0.27.0**. PSD and PSB files behave as in v0.1.14.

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
- `crates/psd/Cargo.toml`'s kit comment names v0.27.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.27.0 and the crate version 0.1.15, and `serde`, `serde_core` and `serde_derive`
  1.0.230 in place of 1.0.229, a version their authors withdrew. As for v0.1.14, the tag is a cut
  commit that leaves out `fuzz/` and `scripts/oracle/`.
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

## v0.1.14: pairs with kit v0.25.0

**Requires `k2-mpc-base` v0.25.0**. PSD and PSB files behave as in v0.1.13.

- Pairs with kit v0.25.0. Its one pack API addition is opt-in: a live size cap
  (`Pack::max_file_bytes`; default none). Its other changes are the host's (a symbolic link
  below a document root is refused, `MPC-E411`; a multi-step undo or redo is one change; with
  grouped commits, a doc waits for its own reload after a failed commit; the engine switch's
  host calls, off unless a host calls them) and the native engine's (off).
- Tools: `scripts/release-cut.sh` makes the public cut and marks it; the licence check and the
  target scan are the kit's `mpc-tools` (no Python).
- `crates/psd/Cargo.toml`'s kit comment names v0.25.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.25.0 and the crate version 0.1.14. As for v0.1.13, the tag is a cut commit that
  leaves out `fuzz/` and `scripts/oracle/`.

## v0.1.13: pairs with kit v0.24.0

**Requires `k2-mpc-base` v0.24.0**. PSD and PSB files behave as in v0.1.12.

- Pairs with kit v0.24.0. Its one pack API addition is opt-in: a container's own record
  (`DraftNode::own`, declared with `IndexSpec::with_own_records`; index row format 3). Its other
  changes are the host's (a person's edit never waits behind an agent flood; the store checks a log
  entry's engine, `MPC-E527`; commit durability changed live; memory: shared texts, the undo
  history's size, freed memory after write-backs) and the native engine's (off).
- `crates/psd/Cargo.toml`'s kit comment names v0.24.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.24.0 and the crate version 0.1.13. As for v0.1.12, the tag is a cut commit that
  leaves out `fuzz/` and `scripts/oracle/`.

## v0.1.12: pairs with kit v0.23.0

**Requires `k2-mpc-base` v0.23.0**. PSD and PSB files behave as in v0.1.11.

- Pairs with kit v0.23.0. It changes no pack API but one: a blob pack's `merge3_known` is also asked
  for a revert (`SaveBase::Revert`, base the version taken away, ours head, theirs the version
  before it; the default calls `merge3_bytes`). Its other changes are the host's (undo, redo and
  revert on a blob doc, a batch of verbs, a blob verb that plans with no lease, holds that bind an
  agent's whole-file write, the store's cache at 64 MiB, grouped commits as an opt-in) and the
  native engine's (off).
- On a PSD or PSB file, `undo`, `redo` and `revert` are refused with `MPC-E730`
  `revert_unsupported` (this pack has no merge); the next step is `restore`.
- `crates/psd/Cargo.toml`'s kit comment names v0.23.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.23.0 and the crate version 0.1.12. As for v0.1.11, the tag is a cut commit that
  leaves out `fuzz/` and `scripts/oracle/`.

## v0.1.11: pairs with kit v0.22.0

**Requires `k2-mpc-base` v0.22.0**, checked out beside this repo. The crate version is `0.1.11`;
`Cargo.lock` records k2-mpc-base 0.22.0. This pack's own code's behaviour is unchanged from v0.1.10.
As for v0.1.10, the tag is a cut commit that leaves out the test tooling (`fuzz/`,
`scripts/oracle/`).

- Pairs with kit v0.22.0. Its pack API additions have defaults this pack keeps (`Pack::checks_edits`
  and `Pack::check_edit`, `Pack::text_units`, and for blob packs `BlobPack::verbs`,
  `BlobPack::errors`, `BlobPack::hold_reach`, `BlobPack::save_pairing`,
  `BlobPack::judge_across_save`); its other changes are the host's (a read that survives a failed
  render, where each change is, verbs on a blob doc, a typed refusal for a store another process
  holds). So PSD and PSB files behave as in v0.1.10.
- `crates/psd/Cargo.toml`'s kit comment names v0.22.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.22.0, with the kit's new `libc` dependency (glibc targets), and the crate version
  0.1.11.

## v0.1.10: pairs with kit v0.21.0

**Requires `k2-mpc-base` v0.21.0**, checked out beside this repo. The crate version is `0.1.10`;
`Cargo.lock` records k2-mpc-base 0.21.0. This pack's own code's behaviour is unchanged from v0.1.9.
As for v0.1.9, the tag is a cut commit that leaves out the test tooling (`fuzz/`,
`scripts/oracle/`).

- Pairs with kit v0.21.0. Its pack API additions have defaults this pack keeps (`Pack::errors`,
  `Pack::check_merged_view`, `BlobPack::merge3_known`, `BlobPack::save_lineage`); its other
  changes are the host's (the version an app opened, a call's result as data, kept pairs and
  claim bytes on events). So PSD and PSB files behave as in v0.1.9.
- `crates/psd/Cargo.toml`'s kit comment names v0.21.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.21.0 and the crate version 0.1.10.

## v0.1.9: pairs with kit v0.20.0

**Requires `k2-mpc-base` v0.20.0**, checked out beside this repo. The crate version is `0.1.9`;
`Cargo.lock` records k2-mpc-base 0.20.0. This pack's own code's behaviour is unchanged from v0.1.8.
As for v0.1.8, the tag is a cut commit that leaves out the test tooling (`fuzz/`,
`scripts/oracle/`).

- Pairs with kit v0.20.0, whose changes are the host's: a store holding native-engine docs opens and
  refuses only those docs; writer IDs follow people, devices and agents (person-writer reuse on by
  default, used only when the host sends a device key); a writers cap per doc, off by default, with
  a near-cap audit notice. No pack API changes, so PSD and PSB files behave as in v0.1.8.
- **The target scan** (tooling; no library change): `scripts/targets.txt` lists every test target of
  the pack, the vendored reader and the fuzz crate (lib unit tests, doc examples, integration tests,
  examples, fuzz targets), every feature of their manifests, and the gate part that runs each, or
  why none does. `scripts/check-targets.sh` reads the manifests, the sources and
  `scripts/check.sh`'s commands, with no build, and fails on a target or feature with no row, a row
  with no target, a part that doesn't run what its row says, a test-only feature no part turns on,
  and an `#[ignore]` whose reason names no runner; `CHECK_TARGETS_LANDING=1` also refuses a row
  waiting on a ruling. A tree without `fuzz/` (a release cut) leaves the fuzz crate's rows
  unchecked. `scripts/test-check-targets.sh` plants one case of each in a copy of the tree. Both run
  first in `scripts/check.sh`. The kit's `tools/check-targets.sh`, with the pack's gate shape. It
  prints the md5 of its shared copy (the script but for its two settings) and of the self-test, the
  same in every pack, so a drift shows.
- `scripts/check.sh` runs both crates' doc examples (`cargo test --doc`), and, when the tree has
  the fuzz crate, checks its lib and targets under the fuzzing cfg at its locked dependencies.
- **The public-corpus tests fail without their folder**, instead of passing with nothing
  checked: `tests/pack_anchor.rs`, `tests/pack_corpus.rs` and `tests/records_corpus.rs`'s
  public-corpus tests are `#[ignore]`d in the gate, and `scripts/public-corpus.sh [DIR]`
  fetches the public files (`scripts/fetch-corpus.sh`) and runs them, each by name.
- **A counts-only corpus row** (`tests/corpus_counts.rs`): every PSD and PSB file under the
  folder `PSD_PRIVATE_CORPUS` names is read and written back, which must give its own bytes.
  It prints counts only, per class (files, bytes, how each fared, pass or fail), and fails on
  any output line that could show a path or a file name, withholding it. It runs only in
  `scripts/private-corpus.sh`, never in the gate, and fails without its folder. The vendored
  reader's own corpus test and its `corpus` feature are not run: that test names files in its
  output.
- `crates/psd/Cargo.toml`'s kit comment names v0.20.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.20.0 and the crate version 0.1.9.

## v0.1.8: pairs with kit v0.19.0

**Requires `k2-mpc-base` v0.19.0**, checked out beside this repo. The crate version is `0.1.8`;
`Cargo.lock` records k2-mpc-base 0.19.0. This pack's own code's behaviour is unchanged from
v0.1.7. As for v0.1.7, the tag is a cut commit that leaves out the test tooling (`fuzz/`,
`scripts/oracle/`).

- Pairs with kit v0.19.0. The kit release adds chunked tier-0 versions, off by default: a host
  that turns them on stores a large PSD or PSB file's versions as chunks (this pack gives no cut
  hints). A blob doc's node claims end as before, and the pack declares no view schema, so PSD
  and PSB files behave as in v0.1.7.
- Public text: `scripts/check-labels.sh` also blocks parity-row, finding and run labels, branch
  names and engine codes. The v0.1.7 entry's long line is wrapped.
- `crates/psd/Cargo.toml`'s kit comment names v0.19.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.19.0 and the crate version 0.1.8.

## v0.1.7 (2026-11-12): pairs with kit v0.18.0

**Requires `k2-mpc-base` v0.18.0**, checked out beside this repo. The crate version is `0.1.7`;
`Cargo.lock` records k2-mpc-base 0.18.0 (only the kit's crate version moves). This pack's own
code's behaviour is unchanged from v0.1.6. As for v0.1.6, the tag is a cut commit that leaves out
the test tooling (`fuzz/`, `scripts/oracle/`).

- Pairs with kit v0.18.0. Its changes for a pack: build the view index's structs with
  `..X::default()` (and the schema's parts with `..X::NONE`); a keyed doc's `MPC-E822` is
  `SessionError::KeyedAtLimit`; an optional per-pack keyed limit (`Pack::keyed_entries_default`);
  verb state, derived values per unit and placements in 3D, all additive with defaults. This tier-0
  pack has no live doc, so PSD and PSB files behave as in v0.1.6.
- Public text in plain words: internal labels in docs, comments and test names are now plain
  descriptions, and `scripts/check-labels.sh` (run by `scripts/check.sh`) fails on one. The
  CHANGELOG's lines are wrapped to at most 100 characters, words unchanged.
- `crates/psd/Cargo.toml`'s kit comment names v0.18.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.18.0 and the crate version 0.1.7.

## v0.1.6 (2026-11-12): pairs with kit v0.17.0

**Requires `k2-mpc-base` v0.17.0**, checked out beside this repo. The crate version is `0.1.6`;
`Cargo.lock` records k2-mpc-base 0.17.0 (only the kit's crate version moves). This pack's own
code is unchanged from v0.1.5. As for v0.1.5, the tag is a cut commit that leaves out the test
tooling (`fuzz/`, `scripts/oracle/`).

- Pairs with kit v0.17.0. Its changes: text → tier 0 (`demote_text_file`, the host's call for a text
  doc whose type now routes to tier 0), the carrier's pairing (opt-in by `Pack::wants_pairing`, new
  error `MPC-E521`), the live grid (wire 3, additive), and an outside save on unwritten changes
  keeping both on a keyed doc that isn't a table. This tier-0 pack keeps no carrier and has no live
  doc, so PSD and PSB files behave as in v0.1.5. No new error id reaches it.
- `crates/psd/Cargo.toml`'s kit comment names v0.17.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.17.0 and the crate version 0.1.6.

## v0.1.5 (2026-11-12): pairs with kit v0.16.0

**Requires `k2-mpc-base` v0.16.0**, checked out beside this repo. The crate version is `0.1.5`;
`Cargo.lock` records k2-mpc-base 0.16.0 (only the kit's crate version moves). As for v0.1.4, the
tag is a cut commit that leaves out the test tooling (`fuzz/`, `scripts/oracle/`).

- Pairs with kit v0.16.0. Its changes are additive: the view schema, addresses and view index,
  the keyed watch (new frames behind the feature `keyed_watch`; wire still 3) with view deltas,
  roster addresses, and the structure index's row format 2. The pack hooks it adds
  (`Pack::view_schema`, `view_derive`, `address_of` / `key_of`, `watch_extras`) are provided
  methods with defaults, and this pack declares none of them. Its index reader hands no view
  items, so the kit writes its index rows in row format 1, byte for byte as before. No new
  error id.
- `crates/psd/Cargo.toml`'s kit comment names v0.16.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.16.0 and the crate version 0.1.5.
- **The vendored reader's report of lost layers follows its own rule for where the layers are.**
  `PsdFile::unreadable_layer_block` now looks only at the global block `from_bytes` reads the
  layers from: `Lr16` in a 16-bit file, `Lr32` in a 32-bit one, else the first `Layr`, `Lr16` or
  `Lr32`. Before, it looked at the first block with any of those keys. Two kinds of file were
  reported wrongly. A flat 32-bit file with a malformed `Lr16` block, which a 32-bit file never
  reads layers from, was reported as having lost its layers. A 16-bit file whose `Lr16` block
  was malformed, with a readable `Layr` block before it, was reported as having lost nothing.
  The pack's index was right both times: it reads the first file as flat and refuses the second
  as unreadable. Only the report was wrong, and nothing the pack ships calls it; this
  repository's index-against-full-reader comparison does, and the `index_draft` fuzz target
  found the difference. A marked local change (`vendor/photocraft-psd/VENDORED.md` has its row;
  `src/file.rs` says so on its first line).
- The test-only comparison of a records walk with the full reader now also checks that both say
  the same about lost layers, so the `records_diff` fuzz target holds the two together too.
- Hand-built regression rows: `a_block_the_depth_never_reads_loses_no_layers` and
  `a_readable_block_before_the_depths_own_hides_no_loss` (`tests/pack.rs`), and
  `a_layer_keyed_block_the_depth_never_reads_loses_nothing` (`tests/records.rs`).

## v0.1.4 (2026-11-12): pairs with kit v0.15.1

**Requires `k2-mpc-base` v0.15.1**, checked out beside this repo. The crate version is `0.1.4`;
`Cargo.lock` records k2-mpc-base 0.15.1 (only the kit's crate version moves). This pack's own
code is unchanged from v0.1.3. As for v0.1.3, the tag is a cut commit that leaves out the test
tooling (`fuzz/`, `scripts/oracle/`).

- Pairs with kit v0.15.1. Its changes are speed on keyed docs that aren't tables and the pack
  contract's carrier row for a pack that keeps a carrier; no kit API, wire or error id changed.
  This tier-0 pack keeps no carrier, so PSD and PSB files behave as in v0.1.3.
- `crates/psd/Cargo.toml`'s kit comment names v0.15.1; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.15.1 and the crate version 0.1.4.

## v0.1.3 (2026-11-11): pairs with kit v0.15.0

**Requires `k2-mpc-base` v0.15.0**, checked out beside this repo. The crate version is `0.1.3`;
`Cargo.lock` records k2-mpc-base 0.15.0 (only the kit's crate version moves). This pack's own
code is unchanged from v0.1.2. As for v0.1.2, the tag is a cut commit that leaves out the test
tooling (`fuzz/`, `scripts/oracle/`).

- Pairs with kit v0.15.0. Its additions are additive or provided methods with defaults (turns,
  tier 0's `BlobWriteOptions` among them, the pack verb on a change, `Pack::container_of`, the
  carrier hook, host cache keys); this pack overrides none of them, so PSD and PSB files behave
  as in v0.1.2. The kit's changes for keyed live docs don't reach this tier-0 pack.
- `crates/psd/Cargo.toml`'s kit comment names v0.15.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.15.0 and the crate version 0.1.3.

## v0.1.2 (2026-11-11): pairs with kit v0.14.0

**Requires `k2-mpc-base` v0.14.0**, checked out beside this repo. The crate version is `0.1.2`;
`Cargo.lock` records k2-mpc-base 0.14.0 (only the kit's crate version moves). This pack's own
code is unchanged from v0.1.1. As for v0.1.1, the tag is a cut commit that leaves out the test
tooling (`fuzz/`, `scripts/oracle/`).

- **The vendored reader, from upstream PhotoCraft commit `a7301f1d`:** a descriptor's
  `UnitFloats` (`UnFl`) count reserves at most 4,096 entries up front (`vec_for_count`), as
  the descriptor's other counts already do. Only that change of the commit is taken
  (`vendor/photocraft-psd/VENDORED.md` has its row; `src/descriptor.rs` says so on its first
  line). This copy already bounded that count by the bytes left in the record, so files read
  as before.
- Pairs with kit v0.14.0. Its additions are provided methods with defaults
  (`Pack::check_merged`, `Host::conflict_copy_name`) and person-writer reuse, off by default;
  this pack overrides none of them. The kit's tier-0 change (an app's save over an agent's
  write keeps both, with a conflict copy) applies to PSD and PSB files with no change here.
- `scripts/private-allow.txt`'s header says what `scripts/check-private.sh` skips (only the
  allowlist itself). v0.1.1's pairing line names the kit tag alone.
- `crates/psd/Cargo.toml`'s kit comment names v0.14.0; `Cargo.lock` and `fuzz/Cargo.lock`:
  k2-mpc-base 0.14.0 and the crate version 0.1.2.

## v0.1.1 (2026-11-10): pairs with kit v0.13.1

**Requires `k2-mpc-base` v0.13.1**, checked out beside this
repo. The crate version is `0.1.1`; `Cargo.lock` records k2-mpc-base 0.13.1 (only the kit's crate
version moves). No kit API change since v0.13.0, and this pack's code is
unchanged from v0.1.0. As for v0.1.0, the tag is a cut commit that leaves out the fuzz crate.

- `scripts/check-private.sh` reads its patterns from outside the tree (`MPC_PRIVATE_PATTERNS`,
  `MPC_PRIVATE_PATTERNS_FILE`, or `~/.config/k2-mpc/private-patterns.txt`) and fails closed
  without them, so the tree names no host.
- The README is written for readers outside the project: what the kit, a pack and MPC are, how
  the kit is found, an example (`examples/layers.rs`), the Rust version and the size limits.
- The text that ships reads the same with or without the test tooling (`fuzz/`,
  `scripts/oracle/`), which a release tag and a vendored copy leave out.

## v0.1.0 (2026-11-10): pairs with kit v0.13.0

The pack's first release. **Requires `k2-mpc-base` v0.13.0**, checked out beside this repo. The
crate version is `0.1.0`; `Cargo.lock` records k2-mpc-base 0.13.0.

**The tag's tree leaves out the fuzz crate:** the tag is a cut commit on the release commit that
removes it and the script lines that read it. The repository's main branch keeps it.

The first parts of the pack: the vendored parser, the streaming reader, and the index.

- `PsdPack`: the kit's `BlobPack` for PSD and PSB files (the kit, `k2-mpc-base`, by path at a
  pinned commit). Its index reads a version into the kit's structure index as the walker passes:
  every layer record but a group's closing marker is a node, parent first, siblings top to bottom;
  kinds `group`, `artboard`, `raster`, `text`, `smart`, `adjustment`, `fill`, `shape`, `other`;
  keys from the file's own layer IDs (`@lyid:N`), left to the kit to mint where an ID is missing
  or repeated; the attributes and flags of the kit's generic node (opacity, fill opacity, blend,
  clipping, locks, the adjustment or fill block, a smart object's placed ID and whether its file is
  embedded or linked; masks, styles, cut text or names, unreadable blocks); plain text of text
  layers; raw record and content digests through the kit's `Digest`, the content hashed piece by
  piece, never held. Agents can't write the file (`AgentWrites::Refused`).
- The walker passes every global tagged block but the layers' to the sink, so the index reads the
  linked-file items it needs without holding the rest.
- Tests: hand-built and generated files against the full reader's own layer tree; the kit's job,
  minted keys and agent refusal in a session; a generated multi-GB PSB indexed in a small fixed
  heap; the public corpus against the full reader and against psd-tools (a separate process, test
  only). On the main branch, a fuzz target on the index entry point.
- Anchors (the kit's anchors and comment threads): the pack's `judge_anchor` and `anchor_candidate`
  (`k2_mpc_psd::anchor`; `PsdPack` is also the kit's `AnchorRules`). Kinds come in families, group
  and artboard, fill and shape: a change within one keeps the layer, any other kind change (raster
  to smart, text to raster) is `KindChanged`. Within a family the kit's identity rule: in doubt only
  when renamed, moved past the old diagonal and repainted at once. `placed_id` is a weak ID: it
  never vouches for a layer, and only ever suggests a candidate of the same family. A hint is never
  judged off. Spec rows on hand-built layers, on every native node of the public corpus, and
  through a session's comment threads.
- The psd-tools cross-check (test tooling, on the main branch) installs from a hashed lock (no
  extras, `--require-hashes`) into a git-ignored venv, and its pins are checked against the public
  advisory data.

- `vendor/photocraft-psd`: the PSD parser, vendored from PhotoCraft at a fixed commit. `VENDORED.md`
  lists what was left out and every local change; each changed file carries a line saying so.
- The records-only reader (`walk_records`, added to the vendored crate as `records.rs`): reads the
  layer records of a PSD or PSB from any `Read`, passing channel bytes to a sink as they go and
  holding none of them; a multi-GB file fits in a fixed buffer plus its records.
- Differential tests against the vendored full reader, on generated files, hand-built files and the
  public corpus (fetched by reference); memory measured on a generated multi-GB PSB.
- On the main branch, cargo-fuzz targets on the reader.
