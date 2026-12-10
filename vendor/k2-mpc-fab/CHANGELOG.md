# Changelog

## v0.1.5: pairs with kit v0.27.0

**Requires `k2-mpc-base` v0.27.0**. Photoplot and drill files read as in v0.1.4.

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
- `Cargo.lock` and `fuzz/Cargo.lock`: k2-mpc-base 0.27.0 and the crate version 0.1.5, and
  `serde`, `serde_core` and `serde_derive` 1.0.230 in place of 1.0.229, a version their authors
  withdrew; the kit comment in `crates/fab/Cargo.toml` and `README.md`'s kit line name v0.27.0.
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

## v0.1.4: pairs with kit v0.25.0

**Requires `k2-mpc-base` v0.25.0**. Photoplot and drill files read as in v0.1.3.

- Pairs with kit v0.25.0. Its one pack API addition is opt-in: a live size cap
  (`Pack::max_file_bytes`; default none). Its other changes are the host's (a symbolic link
  below a document root is refused, `MPC-E411`; a multi-step undo or redo is one change; with
  grouped commits, a doc waits for its own reload after a failed commit; the engine switch's
  host calls, off unless a host calls them) and the native engine's (off).
- Tools: the licence check and the target scan are the kit's `mpc-tools` (no Python).
- `Cargo.lock` and `fuzz/Cargo.lock`: k2-mpc-base 0.25.0 and the crate version 0.1.4; the kit
  comment in `crates/fab/Cargo.toml` and `README.md`'s kit line name v0.25.0.

## v0.1.3: pairs with kit v0.24.0

**Requires `k2-mpc-base` v0.24.0**. Photoplot and drill files read as in v0.1.2.

- Pairs with kit v0.24.0. Its one pack API addition is opt-in: a container's own record
  (`DraftNode::own`, declared with `IndexSpec::with_own_records`; index row format 3). Its other
  changes are the host's (a person's edit never waits behind an agent flood; the store checks a log
  entry's engine, `MPC-E527`; commit durability changed live; memory: shared texts, the undo
  history's size, freed memory after write-backs) and the native engine's (off).
- `Cargo.lock` and `fuzz/Cargo.lock`: k2-mpc-base 0.24.0 and the crate version 0.1.3.
  `crates/fab/Cargo.toml`'s kit comment and `README.md`'s kit line name v0.24.0.

## v0.1.2: pairs with kit v0.23.0

**Requires `k2-mpc-base` v0.23.0**. Photoplot and drill files read as in v0.1.1.

- Pairs with kit v0.23.0. It changes no pack API but one: a blob pack's `merge3_known` is also asked
  for a revert (`SaveBase::Revert`, base the version taken away, ours head, theirs the version
  before it; the default calls `merge3_bytes`). Its other changes are the host's (undo, redo and
  revert on a blob doc, a batch of verbs, a blob verb that plans with no lease, holds that bind an
  agent's whole-file write, the store's cache at 64 MiB, grouped commits as an opt-in) and the
  native engine's (off).
- On a photoplot or drill file, `undo`, `redo` and `revert` are refused with `MPC-E730`
  `revert_unsupported` (this pack has no merge); the next step is `restore`.
- `Cargo.lock` and `fuzz/Cargo.lock`: k2-mpc-base 0.23.0 and the crate version 0.1.2.
  `crates/fab/Cargo.toml`'s kit comment and `README.md`'s kit line name v0.23.0.

## v0.1.1: pairs with kit v0.22.0

**Requires `k2-mpc-base` v0.22.0**. Photoplot and drill files read as in v0.1.0.

- Pairs with kit v0.22.0. Its pack API additions have defaults this pack keeps (`Pack::checks_edits`
  and `Pack::check_edit`, `Pack::text_units`, and for blob packs `BlobPack::verbs`,
  `BlobPack::errors`, `BlobPack::hold_reach`, `BlobPack::save_pairing`,
  `BlobPack::judge_across_save`); its other changes are the host's (a read that survives a failed
  render, where each change is, verbs on a blob doc, a typed refusal for a store another process
  holds).
- `Cargo.lock` and `fuzz/Cargo.lock`: k2-mpc-base 0.22.0, with the kit's new `libc` dependency
  (glibc targets), and the crate version 0.1.1. `crates/fab/Cargo.toml`'s kit comment and
  `README.md`'s kit line name v0.22.0.

## v0.1.0: pairs with kit v0.21.0

The first release of the fabrication-output pack. It builds with **`k2-mpc-base` v0.21.0**
checked out beside this repo (a host vendors both side by side: `vendor/k2-mpc-base` beside
`vendor/k2-mpc-fab`); `Cargo.lock` and `fuzz/Cargo.lock` name that kit. It reads photoplot files
and drill files, and reads common drill exports. Nothing here writes a photoplot or drill file,
and agents can't write one through it.

- **What a host gets:** `PhotoplotPack`, `DrillPack` and `CommonDrillPack`, the kit's tier-0 blob
  packs, each with a structure index (index names `photoplot`, `drill`, `drill-common`; format
  2). The kit keeps each version of the file; the pack indexes it for comments, diffs and blame.
- **What an agent gets:** the kit's index verbs on these files: `feature list`, `feature show`,
  `feature diff`, `feature blame` on a photoplot file; `hole list`, `hole show`, `hole diff`,
  `hole blame` on a drill file. They are the kit's verbs: with `--json` they print the kit's own
  JSON, and a file a reader refuses is the kit's index refusal (`MPC-E711`, `MPC-E714`) with the
  reader's code and section as its reason. The pack registers no refusal ids of its own.

### The photoplot reader

- `photoplot`: a strict reader for the current revision (2026.05) of the photoplot format's
  specification, into a model of the unit and format, apertures (standard, macro, block), macros
  (parsed, and evaluated and checked for each aperture's values), objects (draws, arcs, flashes,
  regions with their contours) with their polarity, aperture, transform, attributes and container,
  step and repeats, and file attributes. Coordinates are integers in the file's units; decimals
  are exact. Refusals are typed (`error::Code`) with the section they enforce and a byte offset.
- Deprecated constructs read only as the deprecated section describes them, with typed warnings
  (`error::Deprecated`); those it lets a reader leave out (incremental notation, single-quadrant
  arcs, image transforms other than the default) are refused. Unknown commands are warned and
  skipped and the file reported as not conforming (`error::Conformance`).

### The drill readers

- `drill`: a strict reader for the XNC subset (revision 2021.11): header and unit, tools (two
  digits, a positive diameter), drill hits, rout paths (lines, and arcs of at most half a turn),
  and attributes in standard comments. Lines outside the subset are refused with their kind
  (`error::OutsideXnc`). Coordinates are kept exactly in millionths of the unit; more decimals
  are refused, never rounded.
- `drill::common`: reads common drill exports, as a reading separate from strict XNC: the
  constructs `docs/common-drill.md` documents (each with its permissively licensed samples, by
  reference, and the rule), and nothing else (`error::Code::NotCommon`). Every file it reads is
  reported not conforming, with the constructs it relied on (`CommonDrill::relied`). A coordinate
  without a decimal point reads only when the header fixes the number format in one of three
  documented ways, else it is refused (`error::Code::FormatNotFixed`), never guessed.
  `CommonDrillPack` reads strictly first, then as a common export; its index carries the verdict,
  the number format, `relies.<construct>` counts and the strict reader's refusal.

### Limits

- Both readers work under resource limits (`Limits`): size, objects, expansion, points,
  apertures, macros, expression depth, macro work, block nesting and attribute states; a file
  over one is declined with a typed code.

### The structure index

- Families of apertures, macros, objects by aperture and by attribute value, regions, step and
  repeats, tools with their hits and rout paths, and file attributes; counts and exact point
  bounds.
- **Apertures and tools are keyed by their definitions**, never by the numbers an exporter
  reissues: an aperture by its template (a macro by name), parameters and `.AperFunction`
  (`@ap:circle,0.25;Conductor`), a block aperture by a digest of what it holds
  (`@ap:block,<16 hex>`), a tool by its diameter and `.AperFunction` (`@tool:0.3;ViaDrill`); two
  identical definitions take `~2`, `~3` in number order. Their objects, hits and rout paths take
  the same key (`@objects:…`, `@hits:…`, `@routs:…`). The number is the node's name (`D10`,
  `T01`) and its `number` attribute (an objects group's `aperture`). So a fresh export that
  renumbers them keeps every key, and its diff shows only the new names and numbers.
- **Digests hold what a node means**: an object's shape, polarity, aperture by key, transform and
  attributes by value; a hit's or rout's points, tool by key and attributes; never a byte offset,
  a number or a list position. Within a family the units are in key order.

### Tests

- Rows for each reader's rules and refusals, the index of a hand-written board and drill file,
  and the packs inside a kit session (through the kit's job, in process and on the worker's wire
  form).
- **Outside saves** (`tests/outside_saves.rs`, `tests/support/saves.rs`), in a kit session kept
  in sync with the file: the same bytes written again make no version and move no blame; a
  fresh export that renumbers every aperture keeps every key and only renames; one that swaps
  two apertures' numbers keeps each definition on its key; a person's write through the kit
  between two outside saves is credited with what it changed.
- **Planted bugs** (`--features mutants`, `tests/mutants.rs`), each caught by its row, among them
  `KeyByNumber` (keys by number, which the swap row fails), also run alone
  (`key_by_number_alone`).
- Fuzz targets for the readers (`fuzz/`, `publish = false`, never shipped), their properties in
  `fuzzing` (feature `fuzzing`, test-only).
- **The public corpus** by reference (`tests/corpus/manifest.tsv`: source, licence, sha256;
  never committed): `scripts/public-corpus.sh [DIR]` fetches it (`scripts/fetch-corpus.sh`) and
  runs its test by name; without the files that test fails, so the gate leaves it out
  (`#[ignore]`d).
- **The target scan:** `scripts/targets.txt` lists every test target of the pack and its fuzz
  crate, every feature of their manifests, and the gate part that runs each, or why none does;
  `scripts/check-targets.sh` checks it with no build, and `scripts/test-check-targets.sh` plants
  one case of each in a copy of the tree.
- Repo checks: `scripts/check.sh` (formatting, lints, tests, licences, the licence files, no
  internal hostnames, no internal labels).
