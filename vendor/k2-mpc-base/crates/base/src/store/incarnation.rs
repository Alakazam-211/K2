//! The store's writer incarnation (feature `native`): what lets a native doc's person reuse one
//! writer across sessions on this store, and what makes a copied or restored store stop
//! reusing it.
//!
//! A native doc's join that carries no host device key takes **the store itself** as its
//! device (`session/live/writers.rs`, [`store_device_key`]): its writer is reused across
//! sessions on this store, under the store's lock (one opener, `MPC-E505`) and the session's.
//! Reuse is safe only while the store is the one that wrote the writer's last change: a copy
//! opened elsewhere, or a store restored from an older backup, would continue a writer's line
//! from a point peers may already be past, and a peer at or past that point doesn't detect it.
//! So the store keeps one incarnation, and an open **rotates** it (a new random epoch, so every
//! implicit device tag changes and no earlier writer is picked again) when:
//! - the last opener didn't close the store cleanly ([`OPEN`] still set): a process killed or stopped, or a backup
//!   or copy taken while the store was open, or a rewrite stopped between its swap and its
//!   re-record of the file;
//! - the store file isn't the one recorded (its `(dev, ino)` on Unix, or a hash of its
//!   canonical path on every platform): a copy, a move, a restore written as a new file;
//! - the incarnation isn't there (a new store, or one whose rows were removed).
//!
//! A rotation also retires every other writer of a native doc a join could reuse, in the same transaction
//! (`seq_floor.rs`'s `retire_reusable_writers`, shared with a grouped store's recovery): an
//! agent's (`Config::reuse_agent_clients`) and a person's on a host's device. Their tags
//! don't bind the epoch, so without it a restored older store would continue their lines
//! from a point the original went past.
//!
//! A host sees nothing of a rotation but a fresh writer for each person and agent of a native doc once (their
//! owner rows stay: authorship names the same participant). **Not detected:** a cleanly
//! closed backup restored in place over the same file (same path, same inode). A host that
//! restores a native store restores it as a new file, or removes these rows
//! (`docs/SESSIONS.md`). Six `meta` rows (u64 values, as the native salt's), which a kit
//! without the native engine copies through and never reads.

use std::path::Path;

use redb::ReadableTable;

use super::{StoreError, META};

/// The incarnation's epoch, as two little-endian halves.
const EPOCH: [&str; 2] = ["writer_epoch_lo", "writer_epoch_hi"];
/// The store file's `(dev, ino)` when the epoch was recorded (Unix; 0 elsewhere).
const FILE: [&str; 2] = ["writer_file_dev", "writer_file_ino"];
/// The first 8 bytes of a hash of the store file's canonical path, little-endian.
const PATH: &str = "writer_path_hash";
/// 1 while an opener holds the store; a clean close sets 0.
pub(super) const OPEN: &str = "writer_open";

/// Why an open drew a new epoch (or didn't).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rotation {
    /// The recorded incarnation holds: the epoch is kept.
    Kept,
    /// No incarnation was recorded.
    Missing,
    /// The last opener didn't close the store cleanly.
    Unclean,
    /// The store file isn't the recorded one (another `(dev, ino)` or another path).
    OtherFile,
}

/// The incarnation an open took: its epoch, and why it was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Incarnation {
    pub(crate) epoch: [u8; 16],
    // read by the rows (why the open drew it)
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) rotation: Rotation,
}

/// The store file's identity as recorded: `(dev, ino)` (0, 0 where the platform has none) and
/// its path hash.
fn file_of(path: &Path) -> ([u64; 2], u64) {
    let id = crate::session::file_identity(path)
        .ok()
        .flatten()
        .map_or([0, 0], |i| [i.dev, i.ino]);
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let h = crate::hash::sha256(canon.to_string_lossy().as_bytes());
    let hash = u64::from_le_bytes(h[..8].try_into().expect("8 bytes"));
    (id, hash)
}

/// The incarnation an open of the store file at `path` takes, in its write transaction `w`
/// (the store's lock held): the recorded one when it holds, else a new epoch (module docs);
/// either way the file is recorded and [`OPEN`] set.
pub(super) fn take(w: &redb::WriteTransaction, path: &Path) -> Result<Incarnation, StoreError> {
    let mut meta = w.open_table(META)?;
    let get = |k: &str| -> Result<Option<u64>, StoreError> { Ok(meta.get(k)?.map(|v| v.value())) };
    let epoch = match (get(EPOCH[0])?, get(EPOCH[1])?) {
        (Some(lo), Some(hi)) => {
            let mut e = [0u8; 16];
            e[..8].copy_from_slice(&lo.to_le_bytes());
            e[8..].copy_from_slice(&hi.to_le_bytes());
            Some(e)
        }
        _ => None,
    };
    let (file, path_hash) = file_of(path);
    let recorded = (get(FILE[0])?, get(FILE[1])?, get(PATH)?);
    let rotation = match epoch {
        None => Rotation::Missing,
        Some(_) if get(OPEN)? != Some(0) => Rotation::Unclean,
        Some(_) if recorded != (Some(file[0]), Some(file[1]), Some(path_hash)) => {
            Rotation::OtherFile
        }
        Some(_) => Rotation::Kept,
    };
    // the plant: a copied or restored store keeps reusing its writers
    let rotate = rotation != Rotation::Kept
        && !(epoch.is_some() && crate::beta_plant::planted("no-rotation-on-restore"));
    if rotate {
        // every other reusable writer of a native doc goes with the epoch (an agent's, a person's on
        // a host's device): its line may be behind what a copy's original, or a peer, holds
        super::seq_floor::retire_reusable_writers(w)?;
    }
    let epoch = match epoch {
        Some(e) if !rotate => e,
        _ => {
            let k = super::fresh_key()?;
            let mut e = [0u8; 16];
            e.copy_from_slice(&k[..16]);
            meta.insert(
                EPOCH[0],
                u64::from_le_bytes(e[..8].try_into().expect("8 bytes")),
            )?;
            meta.insert(
                EPOCH[1],
                u64::from_le_bytes(e[8..].try_into().expect("8 bytes")),
            )?;
            e
        }
    };
    meta.insert(FILE[0], file[0])?;
    meta.insert(FILE[1], file[1])?;
    meta.insert(PATH, path_hash)?;
    meta.insert(OPEN, 1)?;
    Ok(Incarnation { epoch, rotation })
}

/// Record the store file at `path` as the incarnation's, in `w`: after the kit's own rewrite
/// swapped a new file in (a rewrite must not rotate). [`OPEN`] stays set.
pub(super) fn record_file(w: &redb::WriteTransaction, path: &Path) -> Result<(), StoreError> {
    let (file, path_hash) = file_of(path);
    let mut meta = w.open_table(META)?;
    meta.insert(FILE[0], file[0])?;
    meta.insert(FILE[1], file[1])?;
    meta.insert(PATH, path_hash)?;
    Ok(())
}

/// A clean close's mark, in `w`: [`OPEN`] cleared.
pub(super) fn close(w: &redb::WriteTransaction) -> Result<(), StoreError> {
    w.open_table(META)?.insert(OPEN, 0)?;
    Ok(())
}

/// The implicit device key of a join with no host device key on a native doc of this store:
/// the store's incarnation, so a rotation changes every such device's tag.
pub(crate) fn store_device_key(epoch: &[u8; 16]) -> Vec<u8> {
    let mut k = b"k2-mpc store device:".to_vec();
    k.extend_from_slice(epoch);
    k
}
