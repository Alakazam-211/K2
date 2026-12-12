# k2-mpc-psd

Reads PSD and PSB files, and edits their layers through verbs: the file-type pack for layered
images in the multiplayer kit.

- **MPC** (multiplayer cores): files that people and agents work on together, with presence,
  attribution, history and comments.
- **The kit** (`k2-mpc-base`): the file-type-agnostic part of MPC. It keeps a file, its versions and
  who made them, and serves a file's structure for comments, diffs and blame. It knows no format.
- **A pack** (this repo): what one file type adds to the kit. This one reads layered images, and
  gives agents layer verbs.

The kit keeps a PSD file as one whole blob; this pack reads each version of it into a tree of
layers beside it, so people and agents can comment on, diff and blame by layer. Agents change a
PSD file only through the pack's layer verbs (show and hide, rename, opacity, blend mode, order,
position, pixels): each verb reads the whole file, makes one edit to the layer it names, and writes
the whole file again with the vendored writer, and the kit stores the result as a **new version**
by the agent; the version it read stays as it was. The kit refuses an agent's whole-file write.

- **`crates/psd`** (`k2-mpc-psd`): the pack. `PsdPack` is the kit's `BlobPack` for these files.
  It reads each version into the kit's structure index: a tree of layers with their kinds, keys
  from the file's own layer IDs, fingerprints and keyed hashes, streamed, never holding pixels.
  Its half of a comment anchor's state is in `anchor`: whether a layer is still the anchored one,
  and which layers to suggest when it's gone. Under it, the records-only reader streams a file of
  any size and holds only its layer records.
  - `verbs`: the layer verbs, as the kit's blob verbs, each addressed by the layer's own ID
    (`@lyid:N`), with typed refusals (`PSD-E001` to `PSD-E005`): no move of a text, smart-object,
    vector, group or artboard layer, no new pixels for a layer whose pixels derive from other
    data. They make every edit through `edit`, the path the round-trip gate tests.
  - `command::run`: how a host runs them for a caller. One writer per file (the file's lease,
    taken for the call); an agent's verb on a layer someone else claims is refused naming the
    holder, and an agent must hold a claim on the layer it names; a call made on an older
    version runs again on the current one, unless a save since changed a layer it reads or
    writes, and is then held as a conflict naming the calls, the agent and the layers they read
    and wrote; each version it makes comes with its verb log (the calls with their arguments,
    the agent, the version they were made on and the one they ran on), which the kit keeps with
    the version (`BlobSession::verb_log` reads it back), each pixel payload as its digest record,
    and removes with its content.
- **`vendor/photocraft-psd`**: the PSD parser and writer the pack uses, vendored (`VENDORED.md`).
- **Test tooling**, in this repository's main branch only: a release tag and a vendored copy
  leave it out, and nothing here needs it. `fuzz/` holds cargo-fuzz targets for the reader, the
  index and the full reader's round trip. `scripts/oracle/` is a test checker, never shipped:
  psd-tools, run as a separate Python process from a hashed lock in a git-ignored venv, prints
  each public corpus file's layer tree for `tests/pack_corpus.rs` to compare; no psd-tools code is
  in the pack, and it runs on the public corpus only.
- **The round-trip gate** (`tests/roundtrip.rs` on generated files, `tests/roundtrip_corpus.rs`
  on the public corpus): each file read and written back unchanged must be the same bytes, and one
  edit to one layer (visibility, name, opacity, blend mode, order, position, pixels), written by
  the vendored writer, must read back as intended through both readers while every other layer's
  record and channel data and every global section stay byte for byte, compared by layer ID. Its
  result is a table of files by edit kinds, committed as `tests/corpus/roundtrip-table.txt`.
  `tests/verbs_corpus.rs` makes the same table through the verbs themselves, run by an agent
  through `command::run` and the kit, and checks that each call made one new version by the agent
  and kept the version it read; it must equal the same committed table. `tests/verbs_session.rs`
  checks the runner's rules on generated files.

## Using it

```rust
use std::fs::File;

use k2_mpc_base::index::{IndexLimits, INDEX_TEXT_MAX};
use k2_mpc_base::session::BlobPack;
use k2_mpc_psd::PsdPack;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: layers FILE.psd")?;
    let mut file = File::open(&path)?;
    let size = file.metadata()?.len();
    // the bounds a host's kit config sets: most nodes, deepest nesting, stored bytes, text bytes
    let limits = IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX);
    let draft = PsdPack.index(&mut file, size, &limits)?;
    for node in &draft.nodes {
        let key = node.key.as_deref().unwrap_or("(the kit mints one)");
        println!("{key} {} {}", node.kind, node.name);
    }
    Ok(())
}
```

This is `crates/psd/examples/layers.rs`: `cargo run -p k2-mpc-psd --example layers -- FILE.psd`. A
host doesn't call `index` itself: it opens the file with `SessionManager::open_blob(Arc::new(PsdPack),
…)` and runs the index jobs the kit hands it.

## The kit

The pack takes the kit by path: `crates/psd/Cargo.toml` names `../../../k2-mpc-base/crates/base`,
so a checkout of the kit sits beside this repo's, at the kit release `CHANGELOG.md` names. A host
vendors both side by side: the kit at `vendor/k2-mpc-base`, this pack at `vendor/k2-mpc-psd`.
`Cargo.lock` is committed.

## Requirements and limits

- Rust 1.95 or newer (the vendored parser is edition 2024; this crate is edition 2021).
- Any file size reads: pixels pass through a fixed 64 KiB buffer and are hashed, never held. The
  reader holds at most 64 MiB in one layer record and 256 MiB in all of them, and reads at most
  32,768 layers; past those a file is refused as unreadable.
- What the kit indexes is the host's to bound (the kit's `Config`): by default files up to 2 GiB,
  100,000 layers, and 64 MiB of stored index. Past a bound a version stays a plain blob: its
  versions, presence and comments on the whole file still work.
- **The composite preview after a verb.** A PSD file carries a flattened image of the whole
  document beside its layers (the image data section), which apps show as a preview. The verbs
  don't render it again: after a visible change (a layer hidden, moved, recoloured, its pixels
  replaced) the preview still shows the image as it was, until an app that renders layers saves
  the file. The layers themselves are right.
- **Across another program's save** (a person's app saving the file), the kit pairs no layer by
  its ID unless the pack proves that program keeps layer IDs, and this pack proves none yet: an
  agent's call made on a version before such a save is held (`MPC-E719`) and is run again by
  calling it on the save's version.

Build and test: `scripts/check.sh`. The tests that read files the repo doesn't hold are
`#[ignore]`d there, and each fails without its folder: `scripts/public-corpus.sh [DIR]` fetches
the public corpus (`scripts/fetch-corpus.sh`) and runs its tests by name;
`scripts/private-corpus.sh` runs the counts-only corpus row on a folder kept outside the repo
(`PSD_PRIVATE_CORPUS`), printing counts only.

Status: the reader, the index, the anchor rules and the layer verbs. The raster export comes next.

## Licence

Licensed under either of the Apache License, Version 2.0 (`LICENSE-APACHE`) or the MIT licence
(`LICENSE-MIT`), at your option. Unless you explicitly state otherwise, any contribution
intentionally submitted for inclusion in this work, as defined in the Apache-2.0 licence, is
dual-licensed as above, without any additional terms or conditions. Third-party code keeps its own
licence (see `NOTICE.md`).
