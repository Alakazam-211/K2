//! Reference models for the MPC engine.
//!
//! Each primitive gets a deliberately simple implementation here (O(n²) is fine, no caches, no
//! run-length encoding). They are the oracle of record: the Quint models' ITF traces replay on
//! them, and the engine is compared against them on generated graphs.
//!
//! Def. 4, Def. 6, Algorithm 1 and Lemma 5 refer to Weidner & Kleppmann, "The Art of the
//! Fugue" (arXiv 2305.00583v3).
//!
//! - [`tree`]: the Fugue tree (Algorithm 1) with FugueMax's right-sibling rule (Def. 6); it
//!   lives in `kessel-crdt-order` (the order layer) and is re-exported here unchanged;
//! - [`text`]: plain text: events, causal delivery, tombstones, the visible text; versions,
//!   restore, branches and purge;
//! - [`check`]: the automated Def. 4 checker and the strong list specification;
//! - [`tree_move`]: movable trees: \[Move\] Fig. 4 transcribed, FugueMax sibling order per
//!   parent, the causal skeleton, compaction, and the rescue projection;
//! - [`keyed`]: the keyed face over the same two layers: named list and map roots edited by
//!   caller keys, one causal history across roots, and the applied stream.
#![forbid(unsafe_code)]

pub mod check;
pub mod keyed;
pub mod list;
pub mod map;
pub mod mlist;
pub mod text;
pub mod tree_move;

pub use kessel_crdt_order::collapsed;
pub use kessel_crdt_order::tree;
