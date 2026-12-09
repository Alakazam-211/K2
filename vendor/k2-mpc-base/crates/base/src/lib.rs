//! Multiplayer kit: the layer every file-type pack builds on.
//!
//! A pack declares a [`Schema`] made of K2-defined primitives, and gets a [`Doc`] that
//! merges concurrent edits from people and agents. The CRDT engine underneath is an
//! implementation detail: nothing public names it, and edits are plain data
//! ([`Edit`]), so the engine can be replaced without changing any pack.
//!
//! - [`doc`]: the loaded doc, wire and store bytes, edits as a participant.
//! - [`schema`]: primitive kinds and pack schemas.
//! - [`elem`]: the structured kinds (MovableList, Map) as data: keys, values, ops, readers'
//!   answers and the applied-change stream; the move rule (forward chains).
//! - [`text`]: text algorithms (minimal diff, three-way merge) used by text edits.
//! - [`table`]: tables (the CSV grid) as plain data over the structured kinds: the six roots,
//!   render rules, key minting, grid ops, the aligner (`reconcile`), the grid three-way merge,
//!   and the hidden-cell-writes report. Engine-free and codec-free.
//! - [`index`]: the file-structure index: nodes, keys and keyed hashes read from a blob
//!   version by a pack (tier 0), generic over the file type.
//! - [`anchor`]: where a comment is pinned (the whole doc, a node by its key) and its state in a
//!   version (attached, hint-stale, suspect, hidden, orphaned), computed on read; an anchor
//!   is never moved silently.
//! - [`annot`]: comment threads pinned to anchors, per doc: create, reply, resolve, delete,
//!   re-anchor, with attribution and history; purge and erasure reach every body.
//! - [`mint`]: tagged-key minting (`<prefix><n>.<writer tag>`): list keys two writers never
//!   mint alike, and the next number from the keys a writer can see.
//! - [`refs`]: references to list elements and their state (attached, suspect, orphaned),
//!   computed from the doc and never stored: a reference is never moved or deleted silently.
//! - [`store`]: persistence (snapshot + update log + attribution + engine-neutral versions),
//!   with erasure: redacted records, the file rewrite and the byte scan.
//! - [`codec`]: reusable file codecs (plain text with BOM/EOL round trip).
//! - [`blob`]: the blob service (tier 0): content-addressed bytes under a host folder,
//!   keyed per space, streamed and verified, with GC and purge.
//! - [`session`]: loaded docs with participants: rights, presence, edits, `write --base`,
//!   undo, change events, the memory-bounded pool (`docs/SESSIONS.md`); tier 0 for any
//!   file ([`session::BlobSession`]: presence, a lease, versions and restore, conflict
//!   copies); purge and participant erasure ([`Session::purge`], `docs/SESSIONS.md`,
//!   "Erasure"); blame per line at the character's grain ([`Session::blame`],
//!   `docs/SESSIONS.md`, "Blame"); agent presence: anchored claims with FIFO waiters, a
//!   host-chosen claim policy on edits, heads-up notes and an activity ring, memory only
//!   (`docs/SESSIONS.md`, "Agent presence").
//! - [`conformance`]: this engine's known deviations from the primitive rules (the rules
//!   themselves are the `k2-mpc-conformance` crate, generic over engines).
//! - [`tools`]: the text verbs agents run on a live doc (`cat`, `grep`, `sed`, `patch`...),
//!   as pure functions and through [`Session::run_tool`]; packs add their own
//!   ([`session::Pack::verbs`]).
//! - [`ids`]: the ID table: every ID and address kind the kit's verbs take or
//!   print, with its durability class, scope and verbs (`docs/IDS.md`); packs add theirs
//!   ([`session::Pack::ids`]); the ID-churn judge for packs' tests (feature `test-support`).
//! - [`timers`]: production timers (v0.10.1): per-path counts, times and p50/p95/p99, off
//!   by default, in every build (`docs/SESSIONS.md`, "Timers").
//! - [`view_index`]: the view index a host's view reads: a pack's view
//!   schema, element addresses, and one index shape from a live doc's keyed state or a
//!   version's structure index, paged by container for a watch.
//! - [`view_delta`]: what each change did to that view (the contract's Item 2), per container
//!   and unit, worked out from the change's ops and the view schema, so a watcher keeps its
//!   view without running pack code.
//! - [`parity`]: the agent-parity framework: person actions, the verb registry, and the
//!   harness that runs each action the person's way and the agent's way and compares.
//!
//! Disk sync (sessions opened with a file): atomic write-back, outside edits merged in as a
//! CRDT change, echo suppression; the host watches and drives the clock.
//!
//! Planned here (see `docs/ARCHITECTURE.md`): sync transport.

// No unsafe code, but for the allowed OS calls: glibc's malloc_trim (`memory.rs`); on Windows,
// the OS random generator, RtlGenRandom (`hash.rs`); and on Unix, the file calls that open
// files under a doc root without following links (`session/beneath.rs`: openat,
// fstatat, renameat, unlinkat, mkdirat, the folder listing), each with its SAFETY note.
#![deny(unsafe_code)]

/// A profile scope (v0.9.7, test-only): with the `differential` feature (or in the kit's
/// tests) it times the rest of the enclosing block under `$name`
/// (`differential::profile_take`); otherwise it is nothing.
macro_rules! prof {
    ($name:literal) => {
        #[cfg(any(test, feature = "differential"))]
        let _prof = $crate::differential::ProfScope::new($name);
    };
}

/// A visit count (test-only): with the `differential` feature (or in the kit's tests) it adds
/// `$n` entries read or copied in bulk to this thread's count
/// (`differential::take_entry_visits`); otherwise it is nothing, and `$n` isn't evaluated.
macro_rules! entry_visits {
    ($n:expr) => {
        #[cfg(any(test, feature = "differential"))]
        $crate::differential::count_entry_visits(($n) as u64);
    };
}

/// A chunked write's work count (test-only): with the `differential` feature (or in the kit's
/// tests) it adds `$n` (a `u64`; 1 when left out) to `$field` of this thread's
/// `differential::ChunkWork` (`differential::take_chunk_work`), when `$c` holds if given;
/// otherwise it is nothing, and neither `$n` nor `$c` is evaluated.
macro_rules! chunk_work {
    ($field:ident) => {
        chunk_work!($field, 1)
    };
    ($field:ident, $n:expr) => {
        #[cfg(any(test, feature = "differential"))]
        $crate::differential::count_chunk_work(|w| w.$field += $n);
    };
    ($field:ident, $n:expr, if $c:expr) => {
        #[cfg(any(test, feature = "differential"))]
        if $c {
            $crate::differential::count_chunk_work(|w| w.$field += $n);
        }
    };
}

/// An engine visit count (test-only): as [`entry_visits`], for the engine adapter's bulk reads
/// (`differential::take_engine_visits`).
macro_rules! engine_visits {
    ($n:expr) => {
        #[cfg(any(test, feature = "differential"))]
        $crate::differential::count_engine_visits(($n) as u64);
        // a build without the count still reads the value, so a counter kept only for it isn't
        // dead code there (`cargo clippy --lib`, full.sh's lint)
        #[cfg(not(any(test, feature = "differential")))]
        let _ = $n;
    };
}

/// Whether a planted fault is on (test-only): the one form of a plant reader, the `fn` that
/// answers "is this plant on?" where the kit's code bends for it. With the `differential`
/// feature (or in the kit's tests) it is `$on`, a `bool` read of the plant's switch (as
/// `differential::keyed_mutant() == Some(KeyedMutant::CarrierStale)`), read once, each time the
/// reader runs; in every other build it is `false`, and `$on` isn't compiled (the switches
/// aren't there). A reader: `fn planted_carrier_stale() -> bool { plant_on!(..) }`.
///
/// One `cfg` pair, here, for every reader: not `#[cfg(..)] if $on { return true; } false` in
/// each (clippy's `needless_bool`), nor a `#[cfg(..)]` and a `#[cfg(not(..))]` copy of each.
macro_rules! plant_on {
    ($on:expr) => {{
        #[cfg(any(test, feature = "differential"))]
        let on: bool = $on;
        #[cfg(not(any(test, feature = "differential")))]
        let on: bool = false;
        on
    }};
}

/// A production timer scope (v0.10.1, [`timers`]): times the rest of the enclosing block
/// under [`timers::Path`]`::$path` when the timers are on; one relaxed load and a branch
/// when they are off. In every build.
macro_rules! timed {
    ($path:ident) => {
        let _timed = $crate::timers::Scope::new($crate::timers::Path::$path);
    };
}

// The build-time guard: decoding remote clients' bytes stays off until the six gates hold
// (docs/HOST-WIRE.md). A host that has checked them acknowledges it in its own build:
// `RUSTFLAGS="--cfg k2_mpc_untrusted_wire_ack"` (or `[build] rustflags` in its cargo config).
#[cfg(all(feature = "untrusted-wire", not(k2_mpc_untrusted_wire_ack)))]
compile_error!(
    "k2-mpc-base: the `untrusted-wire` feature decodes bytes from remote clients, which is \
     off until the six gates in docs/HOST-WIRE.md hold (the engine fork's line, the strict \
     decoder, per-connection client IDs, relaying original bytes, the wire fuzz target, the \
     engine owner's sign-off). Build with `--cfg k2_mpc_untrusted_wire_ack` only once they do."
);

// Lib tests read the test pack the integration tests share (`tests/index_pack`), which names
// the crate by its public paths.
#[cfg(test)]
extern crate self as k2_mpc_base;

pub mod addr;
pub mod anchor;
pub mod annot;
mod beta_plant;
pub mod blob;
pub mod codec;
pub mod conformance;
#[cfg(any(test, feature = "differential"))]
pub mod differential;
pub mod doc;
pub mod elem;
mod engine;
pub mod errors;
pub mod export;
mod fair;
#[cfg(test)]
pub(crate) mod fair_tests;
pub mod grid;
mod hash;
pub mod ids;
pub mod index;
mod memory;
pub mod mint;
pub mod parity;
pub mod placement;
pub mod refs;
pub mod schema;
pub mod session;
pub mod store;
pub mod table;
pub mod text;
pub mod timers;
pub mod tools;
pub mod turn;
pub mod view_delta;
pub mod view_index;

#[cfg(test)]
mod key_debug_tests;

#[cfg(feature = "native")]
pub use doc::EngineChoice;
pub use doc::{ClientId, Doc, DocError, Edit, Neutral, UpdateInfo, MAX_CLIENT_ID};
pub use elem::{Applied, Key, Value};
#[cfg(feature = "native")]
pub use engine::{native_load_checks, NativeLoadChecks};
#[cfg(feature = "native")]
pub use engine::{NativeDocId, NativeKeys};
#[cfg(feature = "native")]
pub use kessel_crdt::admit::StoreSecret;
pub use schema::{Kind, Schema};
pub use session::{
    Host, Pack, Participant, ParticipantKind, Rights, Session, SessionError, SessionManager,
    TextFilePack,
};
pub use turn::Turn;

/// A text doc's text, shared by its holders (the session's live text, the disk replica's, the
/// read bases') until the live text changes (v0.24): copying it copies a pointer. An edit
/// installs a new one for the live text and never writes through a shared one.
pub(crate) type SharedText = std::sync::Arc<String>;

/// Each text root's [`SharedText`], in schema order.
pub(crate) type SharedTexts = Vec<(&'static str, SharedText)>;
