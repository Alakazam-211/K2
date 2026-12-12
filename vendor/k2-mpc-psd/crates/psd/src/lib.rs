//! Reads PSD and PSB files, and edits their layers through verbs: the file-type pack for layered
//! images in the multiplayer kit.
//!
//! - [`PsdPack`]: the kit's [`k2_mpc_base::session::BlobPack`] for these files. The kit keeps
//!   each version as one blob; the pack reads a version into the kit's structure index, a tree
//!   of layers ([`pack`] says what a node holds). Its half of an anchor's state (is a layer
//!   still the anchored one, which layers to suggest when it's gone) is in [`anchor`].
//! - [`verbs`]: the layer verbs (show and hide, rename, opacity, blend mode, order, position,
//!   pixels), each addressed by the layer's ID. A verb reads the whole file, makes one edit
//!   through [`edit`] and writes the whole file again with the vendored writer; the kit stores the
//!   output as a new version by the caller. Agents change a PSD file through these verbs only:
//!   the kit refuses an agent's whole-file write.
//! - [`command`]: how a host runs the verbs for a caller: one writer per file (the lease), claims,
//!   and a call made on an older version run again on the newer one, or held as a conflict when
//!   a save since changed a layer it reads or writes; each version it makes comes with its verb
//!   log.
//! - [`walk_records`]: the records-only reader the index reads with, streaming a file of any size
//!   and holding only its layer records. It lives in the vendored parser
//!   (`vendor/photocraft-psd`, whose `VENDORED.md` says what changed there).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod anchor;
pub mod command;
pub mod edit;
#[doc(hidden)]
pub mod mutant;
pub mod pack;
pub mod verbs;

pub use pack::{index_psd, PsdPack};
pub use photocraft_psd::records::{
    walk_records, LayerSource, WalkError, WalkLimits, WalkOptions, WalkSink, Walked, WalkedChannel,
    WalkedLayer,
};

#[cfg(feature = "differential")]
pub mod differential;
