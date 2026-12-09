//! The engine seam. Private to the kit: no pack sees an engine type.
//!
//! To add an engine, implement [`EngineDoc`] and add it to [`Engine`], the enum
//! [`crate::doc::Doc`] holds (v0.10.1).
//! Packs, sessions and stored formats above this line don't change (stored state carries
//! an engine/format stamp so it can be re-encoded on upgrade).

// the guard reads the native adapter's product code; it goes with it from a public cut
#[cfg(all(test, feature = "native"))]
mod codec_guard_tests;
#[cfg(all(test, feature = "native"))]
mod hunk_parity_tests;
#[cfg(feature = "native")]
mod keys;
#[cfg(feature = "native")]
mod native;
#[cfg(feature = "native")]
mod native_id;
mod slot_index;
mod structured;
#[cfg(test)]
mod structured_tests;
mod yrs;

#[cfg(feature = "native")]
pub(crate) use self::keys::native_gens_key;
#[cfg(feature = "native")]
pub use self::keys::NativeKeys;
#[cfg(all(feature = "conformance", feature = "native"))]
pub(crate) use self::native::under_named as under_adapter_plant;
#[cfg(feature = "native")]
pub(crate) use self::native::CutError;
#[cfg(all(test, feature = "native"))]
pub(crate) use self::native::{
    cut_every, Lent, LentVia, StoredRecords, WriterConfig, WRITEBACK_SAMPLE_SOAK,
};
#[cfg(feature = "native")]
pub use self::native::{native_load_checks, NativeLoadChecks};
#[cfg(feature = "native")]
pub(crate) use self::native::{native_roots, NativeCopier, NativeCopy, NativeDoc};
#[cfg(feature = "native")]
pub use self::native_id::NativeDocId;

/// Test builds only (feature `native`): the native adapter's plants and its load counters.
#[cfg(all(test, feature = "native"))]
pub(crate) mod adapter_plant {
    pub(crate) use super::native::{under, AdapterPlant};

    pub(crate) use super::native::CopyKeys;

    /// Blame's copies of a native doc loaded on this thread (`NativeCopier::load`).
    pub(crate) fn copy_loads() -> u64 {
        super::native::COPY_LOADS.with(std::cell::Cell::get)
    }

    /// `f` with blame's copies on this thread loaded under `keys`, then the doc's own again.
    pub(crate) fn with_copy_keys<R>(keys: CopyKeys, f: impl FnOnce() -> R) -> R {
        super::native::COPY_KEYS.with(|k| k.set(keys));
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        super::native::COPY_KEYS.with(|k| k.set(CopyKeys::Doc));
        match out {
            Ok(r) => r,
            Err(p) => std::panic::resume_unwind(p),
        }
    }

    /// The write-back sample's rate the last load on this thread passed the engine.
    pub(crate) fn load_sample() -> Option<u32> {
        super::native::LOAD_SAMPLE.with(std::cell::Cell::get)
    }

    /// Loads that lifted S (the single-writer mode's open took an S record), on this thread.
    pub(crate) fn lifts() -> u64 {
        super::native::LIFTS.with(std::cell::Cell::get)
    }

    /// Run `f` once, just before the next load on this thread writes the S record it took;
    /// `true` from it stops the open there (the kill point), failed, nothing written.
    pub(crate) fn before_lift_write(f: impl FnOnce() -> bool + 'static) {
        super::native::BEFORE_LIFT_WRITE.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }

    /// `f` with the purges on this thread reading every record but the doc's last two as
    /// missing (so the engine refuses an erasure partway), then as they are again.
    pub(crate) fn with_purge_reads_hidden<R>(f: impl FnOnce() -> R) -> R {
        super::native::PURGE_READS_HIDDEN.with(|h| h.set(true));
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        super::native::PURGE_READS_HIDDEN.with(|h| h.set(false));
        match out {
            Ok(r) => r,
            Err(p) => std::panic::resume_unwind(p),
        }
    }

    /// The next change on this thread keeps no S record (a torn commit's store).
    pub(crate) fn drop_next_s_record() {
        super::native::DROP_NEXT_S.with(|d| d.set(true));
    }
}

#[cfg(test)]
pub(crate) use self::yrs::insert_clocks;
#[cfg(any(test, feature = "differential"))]
pub(crate) use self::yrs::TextPlan;
pub(crate) use self::yrs::YrsDoc;

use std::collections::BTreeMap;

use crate::elem::{Edited, ElemState, Facet, Key, Value, WriteId};

/// A relative position in a text root (the conformance suite's anchors only).
#[cfg(feature = "conformance")]
pub(crate) type Sticky = ::yrs::StickyIndex;

use crate::doc::{ClientId, DocError, Edit, UpdateInfo};
use crate::schema::Schema;

/// The doc's own client ID. It never authors content.
pub(crate) const SESSION_CLIENT: ClientId = 1;

/// Engine identity and stored-state encoding, stamped on each doc in the store
/// ([`crate::store::DocMeta`]) so a later release can re-encode on upgrade.
pub(crate) const ENGINE_NAME: &str = "yrs-0.28";
/// Stored state is Yjs v2.
pub(crate) const ENGINE_FORMAT: u32 = 2;
/// The engine's family: a stamp's name up to its first `-` (`yrs` of `yrs-0.28`).
pub(crate) const ENGINE_FAMILY: &str = "yrs";

/// The engine stamp stored with a native document: the native engine's family alone, with no
/// version, so a re-vendor of the engine reads the docs the previous one wrote. The engine
/// stores the same stamp in its own records (a row holds the two equal). Its bytes are part of
/// the stored format and never change; this is the one place they are written. A doc stamped so
/// is read only by a build with the native engine; a build without it knows the stamp (every
/// build does) and refuses that doc alone with `MPC-E169`, while the store and its other docs
/// work.
pub(crate) const NATIVE_ENGINE_NAME: &str = "mpce";

/// Whether this build has the native engine (feature `native`): what code reads where a cfg
/// would split an expression.
#[cfg(feature = "native")]
pub(crate) const NATIVE_BUILD: bool = true;

/// Whether this build has the native engine: a build without it.
#[cfg(not(feature = "native"))]
pub(crate) const NATIVE_BUILD: bool = false;

/// A native doc's stamp format: the store format the native engine writes.
#[cfg(feature = "native")]
pub(crate) const NATIVE_ENGINE_FORMAT: u32 = kessel_crdt::codec::format::STORE_FORMAT as u32;

/// The store formats of native docs this build reads, oldest and newest: the native engine's
/// own read range. Its codec decodes a record only at the format it writes (the header's format
/// check in the engine's codec), so the range is that one format until the engine
/// reads an older one. A native doc outside it is refused, typed, naming its format and the
/// range ([`crate::store::StoreError::NativeFormatUnread`]). When a later engine version
/// reads a range of formats, this constant is the one place that changes.
#[cfg(feature = "native")]
pub(crate) const NATIVE_FORMATS_READ: (u32, u32) = (NATIVE_ENGINE_FORMAT, NATIVE_ENGINE_FORMAT);

/// Whether a doc stamped `engine` is a native doc, on every build: the stamp's family (the
/// name up to its first `-`) is [`NATIVE_ENGINE_NAME`].
pub(crate) fn native_stamp(engine: &str) -> bool {
    engine.split_once('-').map_or(engine, |(f, _)| f) == NATIVE_ENGINE_NAME
}

/// Whether this build's engine reads a doc stamped `engine` / `format` (v0.10.1): the stamp
/// names this engine's family (the name up to its first `-`) and this stored-state format.
/// The rest of the name is the library version that wrote the doc, for the record only: a
/// library update that keeps the format reads its docs as they are (re-encoding on upgrade
/// changes the format). An unstamped doc (an empty name, whatever its format) reads as this
/// engine's: every store the kit wrote stamps its docs, and Yrs is the only engine it ever
/// shipped, so only a host's own `DocStore::create` can leave the name empty.
pub(crate) fn reads_stamp(engine: &str, format: u32) -> bool {
    if engine.is_empty() {
        return true;
    }
    let family = engine.split_once('-').map_or(engine, |(f, _)| f);
    family == ENGINE_FAMILY && format == ENGINE_FORMAT
}

/// An engine's element units (since v0.10.1): what one clock step of an element ID
/// counts. Element IDs are `(client, clock)` with a u64 clock in these units, and a run of
/// text `s` occupies `units.of(s)` clocks: the character `k` units into a run whose first
/// ID is `(client, c)` has ID `(client, c + k)`. Yrs counts UTF-16 code units; a native
/// engine counts scalars. The units are the engine's, chosen by the doc's engine stamp
/// ([`ENGINE_NAME`]): the kit never assumes UTF-16 outside the Yrs adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Units {
    /// UTF-16 code units (Yrs).
    Utf16,
    /// Unicode scalars (the native engine: one element and one seq per scalar).
    #[cfg(feature = "native")]
    Scalars,
}

impl Units {
    /// How many units `s` occupies.
    pub fn of(self, s: &str) -> u64 {
        match self {
            Units::Utf16 => s.encode_utf16().count() as u64,
            #[cfg(feature = "native")]
            Units::Scalars => s.chars().count() as u64,
        }
    }

    /// How many units `c` occupies.
    pub fn of_char(self, c: char) -> u64 {
        match self {
            Units::Utf16 => c.len_utf16() as u64,
            #[cfg(feature = "native")]
            Units::Scalars => 1,
        }
    }
}

// There is no build-wide unit: every caller takes the doc's ([`EngineDoc::units`],
// `Doc::units`), so a doc on another engine counts in its own.

/// How an engine numbers what one change inserts: the clock of each text hunk's first
/// inserted element, from the client's next clock before the change. The edit path reports
/// it as it applied it ([`Made::firsts`]); this is the prediction, for the one caller that
/// needs IDs before anything is applied (undo's planner applies each step to scratch copies
/// first, `session::undo::plan`). A test checks it equals what the engine applied, on
/// every engine (`firsts_are_the_engines_ids`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdOrder {
    /// Yrs (the adapter's apply order): edits in order, each text edit's hunks **back to
    /// front**, and only inserted text takes clocks (UTF-16 code units; deletes take none).
    /// Structured roots are written after every text root.
    Yrs,
    /// The native engine: a change's IDs are contiguous from the agent's next seq, in edit,
    /// hunk, scalar order, and **deletes take seqs too**: each hunk's live deleted scalars
    /// first, then its inserted ones (scalars). A frozen rule of the native engine; `firsts_are_the_engines_ids` checks it.
    #[cfg(feature = "native")]
    Native,
}

/// [`IdOrder::plan`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Planned {
    /// Per edit, per hunk of a text edit, the clock of the first element it inserts (a hunk
    /// that inserts nothing: where its insertion would start); empty for a structured edit.
    pub firsts: Vec<Vec<u64>>,
    /// The client's next clock after the change's text.
    pub next: u64,
}

impl IdOrder {
    /// The clocks a change applying `edits`, by a client whose next clock is `clock`, gives
    /// what each text hunk inserts. `text_of(root)` is a root's text before the change (an
    /// engine whose deletes take clocks counts them from it; Yrs reads none).
    pub fn plan<'t>(
        self,
        clock: u64,
        edits: &[Edit],
        text_of: &dyn Fn(&str) -> Option<&'t str>,
    ) -> Planned {
        match self {
            IdOrder::Yrs => {
                let _ = text_of;
                let firsts = self::yrs::insert_clocks(clock, edits);
                let next = clock
                    + edits
                        .iter()
                        .filter_map(|e| match e {
                            Edit::Text { hunks, .. } => Some(hunks),
                            Edit::List { .. } | Edit::Map { .. } => None,
                        })
                        .flatten()
                        .map(|h| Units::Utf16.of(&h.insert))
                        .sum::<u64>();
                Planned { firsts, next }
            }
            #[cfg(feature = "native")]
            IdOrder::Native => {
                let mut next = clock;
                let firsts = edits
                    .iter()
                    .map(|e| match e {
                        Edit::Text { root, hunks } => {
                            let text = text_of(root).unwrap_or_default();
                            hunks
                                .iter()
                                .map(|h| {
                                    next += text
                                        .get(h.start..h.end)
                                        .map_or(0, |d| Units::Scalars.of(d));
                                    let first = next;
                                    next += Units::Scalars.of(&h.insert);
                                    first
                                })
                                .collect()
                        }
                        // the native engine holds text roots only, for now
                        Edit::List { .. } | Edit::Map { .. } => Vec::new(),
                    })
                    .collect();
                Planned { firsts, next }
            }
        }
    }
}

/// A native engine's missing dependency (the engine's code for it) as the kit's
/// [`DocError::MissingDeps`], whose clocks are u32 (the public type's, from Yrs): a seq past
/// u32 saturates, never silently. The engine's code and the exact seqs ride with it
/// ([`DocError::Engine`]'s message), and debug builds stop there (only the native engine can
/// pass u32).
#[cfg(feature = "native")]
pub(crate) fn missing_deps(client: ClientId, from: u64, have: u64) -> DocError {
    let fits = from <= u64::from(u32::MAX) && have <= u64::from(u32::MAX);
    debug_assert!(fits, "a missing dependency's seqs past u32: {from}, {have}");
    let sat = |x: u64| u32::try_from(x).unwrap_or(u32::MAX);
    let message = if fits {
        format!("missing dependency: client {client} from seq {from}, doc has {have}")
    } else {
        format!(
            "missing dependency: client {client} from seq {from}, doc has {have} \
             (past u32: MissingDeps's from/have are saturated)"
        )
    };
    DocError::Engine {
        code: "MPCE-E174",
        message,
        kit: Some(Box::new(DocError::MissingDeps {
            client,
            from: sat(from),
            have: sat(have),
        })),
        next_step: None,
        details: Vec::new(),
    }
}

/// What an edit made: the doc's [`Edited`], and per edit, per text hunk, the clock of
/// the first element the hunk inserted, as the engine applied it ([`IdOrder`]'s order; a
/// hunk that inserts nothing: where its insertion would have started); empty for a
/// structured edit. The client is the edit's. Replaces predicting the clocks after the fact.
#[derive(Debug)]
pub(crate) struct Made {
    pub edited: Edited,
    pub firsts: Vec<Vec<u64>>,
}

/// The stamp of a doc with no engine state: a tier-0 (blob) doc.
pub(crate) const NO_ENGINE: &str = "none";

/// Whether this build may change the stored rows of a doc stamped `engine` / `format`
/// (delete, purge; v0.10.1): a tier-0 doc ([`NO_ENGINE`]: no engine state), one this
/// build's engine reads ([`reads_stamp`]), or, with the native engine, a native doc at a
/// store format it reads ([`NATIVE_FORMATS_READ`]): its engine store is in tables this build
/// knows. A doc another engine wrote may hold rows in tables this build doesn't know, so
/// erasing only the rows it knows would leave the rest behind.
pub(crate) fn owns_stamp(engine: &str, format: u32) -> bool {
    engine == NO_ENGINE || reads_stamp(engine, format) || owns_native(engine, format)
}

/// With the native engine: whether a doc stamped `engine` / `format` is a native doc at a
/// store format it reads ([`NATIVE_FORMATS_READ`]).
#[cfg(feature = "native")]
fn owns_native(engine: &str, format: u32) -> bool {
    let (oldest, newest) = NATIVE_FORMATS_READ;
    native_stamp(engine) && (oldest..=newest).contains(&format)
}

/// Without the native engine, no native doc is this build's to change.
#[cfg(not(feature = "native"))]
fn owns_native(_: &str, _: u32) -> bool {
    false
}

/// One run of a text root's live text inserted by one client with consecutive clocks
/// ([`EngineDoc::blame_runs`]). The runs of a root, in order, cover its text exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlameRun {
    /// The run's length in UTF-8 bytes.
    pub bytes: usize,
    /// The client that inserted it.
    pub client: ClientId,
    /// The clock of its first character, in the engine's units ([`Units`]): the character
    /// `k` units into the run has clock `clock + k`.
    pub clock: u64,
}

/// What the engine's sampled runtime check (the canary, v0.9.3) found: an edit whose fast
/// update differed from the throwaway replica's (the throwaway's was served; the doc uses
/// that path until reload), or a cached text that differed from a fresh read (the fresh one
/// was used; the cache is off until reload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EngineCheck {
    EditPath {
        client: ClientId,
    },
    TextCache {
        root: &'static str,
    },
    /// The engine's position index (v0.9.7): a shadow check found the marker path and the
    /// full walk disagree on text `root` (`None`: a nested text) at `index`, from the marker
    /// at `marker`. The walk's result was used and the text's markers dropped.
    Position {
        root: Option<String>,
        index: u32,
        marker: u32,
    },
}

#[allow(dead_code)] // the trait documents the seam; one implementation today
pub(crate) trait EngineDoc: Sized + Send {
    /// A new, empty doc on `schema`. Fallible (since v0.10.1): an engine may refuse a schema
    /// it can't hold; Yrs refuses none.
    fn new(schema: &Schema) -> Result<Self, DocError>;
    fn load(schema: &Schema, state: &[u8]) -> Result<Self, DocError>;
    /// Text root `root`'s current text. Fallible: a root the doc doesn't hold is an
    /// error ([`DocError::Malformed`]).
    fn text(&self, root: &str) -> Result<String, DocError>;
    /// Check `hunks` against text root `root`'s current text, by
    /// [`crate::text::diff::validate`]'s rules and with its errors. By default on the whole
    /// text ([`EngineDoc::text`]); an engine that reads a text's length and a range of it
    /// checks each hunk's ends alone, so an edit's check costs its hunks, not the text.
    fn check_hunks(&self, root: &str, hunks: &[crate::text::diff::Hunk]) -> Result<(), DocError> {
        let text = self.text(root)?;
        crate::text::diff::validate(&text, hunks)?;
        Ok(())
    }
    fn state_vector(&self) -> Vec<u8>;
    /// [`EngineDoc::state_vector`], typed: an engine whose vector can be past one frame
    /// refuses there ([`DocError::VectorNeedsParts`]) instead. Yrs's never is.
    fn try_state_vector(&self) -> Result<Vec<u8>, DocError> {
        Ok(self.state_vector())
    }
    /// Fails (never panics) on a poisoned doc: see [`crate::doc::DocError::Pending`].
    fn encode_state(&self) -> Result<Vec<u8>, DocError>;
    fn encode_diff(&self, remote_sv: &[u8]) -> Result<Vec<u8>, DocError>;
    fn check_update(&self, update: &[u8], allowed: ClientId) -> Result<UpdateInfo, DocError>;
    fn apply_trusted(&mut self, update: &[u8]) -> Result<(), DocError>;
    /// Apply edits (roots, kinds and text hunks already checked) as `client`, as one change on
    /// this doc (v0.9.3: on the doc itself, as the client, with a sampled check against a
    /// throwaway replica). Structured ops are checked here, in order; a refused op
    /// refuses the change and nothing is applied. Returns the update (`None` when nothing is
    /// written: no text hunks, and every structured op a no-op) and the applied stream, in
    /// apply order, at element identity, with each text hunk's first inserted clock
    /// ([`Made`]).
    fn edit_as(&mut self, client: ClientId, edits: &[Edit]) -> Result<Made, DocError>;
    /// A MovableList root's live elements, in order.
    fn list(&self, root: &str) -> Result<Vec<(Key, Value)>, DocError>;
    fn elem(&self, root: &str, key: &str) -> Result<ElemState, DocError>;
    /// A known element's value, live or deleted.
    fn elem_value(&self, root: &str, key: &str) -> Result<Option<Value>, DocError>;
    /// A list root's deleted elements and their values (for the keyed diff).
    fn hidden(&self, root: &str) -> Result<BTreeMap<Key, Value>, DocError>;
    /// Every element of a list root, live and deleted, in place order.
    fn places(&self, root: &str) -> Result<Vec<Key>, DocError>;
    /// Element `key`'s left neighbours in place order, nearest first, up to and including the
    /// nearest live one, at most `max` (a move's revert record); empty when `key` has no
    /// place. The default reads [`EngineDoc::places`]; an engine with its order at hand
    /// answers without copying it.
    fn left_chain(&self, root: &str, key: &str, max: usize) -> Result<Vec<String>, DocError> {
        let places = self.places(root)?;
        let Some(at) = places.iter().position(|k| k.as_str() == key) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for k in places[..at].iter().rev() {
            out.push(k.as_str().to_owned());
            if matches!(self.elem(root, k.as_str())?, ElemState::Live(_)) || out.len() == max {
                break;
            }
        }
        Ok(out)
    }
    fn map(&self, root: &str) -> Result<BTreeMap<String, Value>, DocError>;
    fn map_get(&self, root: &str, key: &str) -> Result<Option<Value>, DocError>;
    /// The write that holds a register now (E4's `winner`), from the state alone: O(1).
    fn winner(&self, root: &str, key: &str, facet: Facet) -> Result<Option<WriteId>, DocError>;
    /// How many clock units `client` has inserted into this doc (0 if none): a change by
    /// `client` occupies the clocks between this before it and this after it. In the
    /// engine's units ([`EngineDoc::units`]).
    fn clock_of(&self, client: ClientId) -> u64;
    /// The engine's element units ([`Units`]).
    fn units(&self) -> Units;
    /// How the engine numbers what a change inserts ([`IdOrder`]).
    fn id_order(&self) -> IdOrder;
    /// The largest clock this engine makes (Yrs: `u32::MAX`). A clock the store holds for
    /// this doc above it can only be damage: the store's clock reads refuse it
    /// ([`crate::store::StoreError::Corrupt`]) instead of handing it on.
    fn max_clock(&self) -> u64;
    /// Blame: text root `root`'s live text as runs, each with the client and
    /// clock that inserted it. **O(doc) per call** (the engine copies the doc to a throwaway
    /// replica and walks it); never on the edit path. Leaves this doc as it was.
    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError>;
}

/// The engine a doc runs on (v0.10.1): one variant per engine this build carries, read
/// from the doc's engine stamp ([`reads_stamp`]: a stamp no variant reads is refused at load,
/// `MPC-E520`). Yrs is the only variant today. [`crate::doc::Doc`] holds this, not an engine
/// type, so a second engine is a second variant: every `match` below must then say what it
/// does there, and the compiler finds each one.
// one `Engine` per doc, never in a collection: the variants' size difference costs nothing
#[cfg_attr(feature = "native", allow(clippy::large_enum_variant))]
pub(crate) enum Engine {
    Yrs(YrsDoc),
    /// The native engine (feature `native`): text roots only.
    #[cfg(feature = "native")]
    Native(NativeDoc),
}

/// `$body` on the doc's engine, bound to `$d`, whichever variant it is.
macro_rules! on_engine {
    ($e:expr, $d:ident => $body:expr) => {
        match $e {
            Engine::Yrs($d) => $body,
            #[cfg(feature = "native")]
            Engine::Native($d) => $body,
        }
    };
}

impl EngineDoc for Engine {
    /// A new doc runs on this build's default engine (Yrs).
    fn new(schema: &Schema) -> Result<Self, DocError> {
        Ok(Engine::Yrs(YrsDoc::new(schema)?))
    }

    /// Stored state of this build's engine: the session checks the doc's stamp before
    /// ([`reads_stamp`]), so the state is Yrs's.
    fn load(schema: &Schema, state: &[u8]) -> Result<Self, DocError> {
        Ok(Engine::Yrs(YrsDoc::load(schema, state)?))
    }

    fn text(&self, root: &str) -> Result<String, DocError> {
        on_engine!(self, d => d.text(root))
    }

    fn check_hunks(&self, root: &str, hunks: &[crate::text::diff::Hunk]) -> Result<(), DocError> {
        on_engine!(self, d => d.check_hunks(root, hunks))
    }

    fn state_vector(&self) -> Vec<u8> {
        on_engine!(self, d => d.state_vector())
    }

    fn try_state_vector(&self) -> Result<Vec<u8>, DocError> {
        on_engine!(self, d => d.try_state_vector())
    }

    fn encode_state(&self) -> Result<Vec<u8>, DocError> {
        on_engine!(self, d => d.encode_state())
    }

    fn encode_diff(&self, remote_sv: &[u8]) -> Result<Vec<u8>, DocError> {
        on_engine!(self, d => d.encode_diff(remote_sv))
    }

    fn check_update(&self, update: &[u8], allowed: ClientId) -> Result<UpdateInfo, DocError> {
        on_engine!(self, d => d.check_update(update, allowed))
    }

    fn apply_trusted(&mut self, update: &[u8]) -> Result<(), DocError> {
        on_engine!(self, d => d.apply_trusted(update))
    }

    fn edit_as(&mut self, client: ClientId, edits: &[Edit]) -> Result<Made, DocError> {
        on_engine!(self, d => d.edit_as(client, edits))
    }

    fn list(&self, root: &str) -> Result<Vec<(Key, Value)>, DocError> {
        on_engine!(self, d => d.list(root))
    }

    fn elem(&self, root: &str, key: &str) -> Result<ElemState, DocError> {
        on_engine!(self, d => d.elem(root, key))
    }

    fn elem_value(&self, root: &str, key: &str) -> Result<Option<Value>, DocError> {
        on_engine!(self, d => d.elem_value(root, key))
    }

    fn hidden(&self, root: &str) -> Result<BTreeMap<Key, Value>, DocError> {
        on_engine!(self, d => d.hidden(root))
    }

    fn places(&self, root: &str) -> Result<Vec<Key>, DocError> {
        on_engine!(self, d => d.places(root))
    }

    fn left_chain(&self, root: &str, key: &str, max: usize) -> Result<Vec<String>, DocError> {
        on_engine!(self, d => d.left_chain(root, key, max))
    }

    fn map(&self, root: &str) -> Result<BTreeMap<String, Value>, DocError> {
        on_engine!(self, d => d.map(root))
    }

    fn map_get(&self, root: &str, key: &str) -> Result<Option<Value>, DocError> {
        on_engine!(self, d => d.map_get(root, key))
    }

    fn winner(&self, root: &str, key: &str, facet: Facet) -> Result<Option<WriteId>, DocError> {
        on_engine!(self, d => d.winner(root, key, facet))
    }

    fn clock_of(&self, client: ClientId) -> u64 {
        on_engine!(self, d => d.clock_of(client))
    }

    fn units(&self) -> Units {
        on_engine!(self, d => d.units())
    }

    fn id_order(&self) -> IdOrder {
        on_engine!(self, d => d.id_order())
    }

    fn max_clock(&self) -> u64 {
        on_engine!(self, d => d.max_clock())
    }

    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        on_engine!(self, d => d.blame_runs(root))
    }
}

/// What a doc's engine does beyond the seam: the checks and the comparisons the kit runs on
/// it (Yrs's today). A second engine says what each does there, or that it has none.
impl Engine {
    /// Take everything `from` (another of this process's docs) has that this doc lacks: the
    /// kit's own catch-up. On the native engine a vector past one frame goes in parts and the
    /// answer comes in diff parts, applied as one request; a peer compacted past this doc's
    /// state is [`DocError::NeedsStateTransfer`]. Never a smaller or empty vector.
    #[cfg_attr(not(any(test, feature = "conformance")), allow(dead_code))]
    pub(crate) fn catch_up_from(&mut self, from: &Engine) -> Result<(), DocError> {
        let update = from.encode_diff(&self.try_state_vector()?)?;
        self.apply_trusted(&update)
    }

    /// The state vector as the frames a peer answers with diff parts: the native engine's
    /// kind-4 parts, Yrs's one vector.
    pub(crate) fn state_vector_parts(&self) -> Result<Vec<Vec<u8>>, DocError> {
        match self {
            #[cfg(feature = "native")]
            Engine::Native(_) => Err(DocError::NativeOneReplica),
            Engine::Yrs(d) => Ok(vec![d.state_vector()]),
        }
    }

    /// The same inserts as `other` (state vectors). Docs on two engines never compare equal.
    pub(crate) fn same_state_vector(&self, other: &Engine) -> bool {
        match (self, other) {
            (Engine::Yrs(a), Engine::Yrs(b)) => a.same_state_vector(b),
            #[cfg(feature = "native")]
            (Engine::Native(a), Engine::Native(b)) => a.same_state_vector(b),
            #[cfg(feature = "native")]
            _ => false,
        }
    }

    /// The same content as `other` ([`crate::doc::Doc::same_content`]). Docs on two engines
    /// never compare equal.
    pub(crate) fn same_content(&self, other: &Engine) -> bool {
        match (self, other) {
            (Engine::Yrs(a), Engine::Yrs(b)) => a.same_content(b),
            #[cfg(feature = "native")]
            (Engine::Native(a), Engine::Native(b)) => a.same_content(b),
            #[cfg(feature = "native")]
            _ => false,
        }
    }

    /// Updates the doc couldn't integrate, or a poisoned doc.
    pub(crate) fn unresolved(&self) -> bool {
        on_engine!(self, d => d.unresolved())
    }

    /// What the engine's runtime checks found since the last call.
    pub(crate) fn take_checks(&mut self) -> Vec<EngineCheck> {
        on_engine!(self, d => d.take_checks())
    }

    /// Whether the edit path fell back to the throwaway replica (the canary, v0.9.3).
    pub(crate) fn on_fallback(&self) -> bool {
        on_engine!(self, d => d.on_fallback())
    }

    /// The canary's sampling: one edit in `every`.
    pub(crate) fn set_check_every(&mut self, every: u32) {
        on_engine!(self, d => d.set_check_every(every))
    }

    /// The canary's sampling scale, in history units.
    pub(crate) fn set_check_scale(&mut self, units: u64) {
        on_engine!(self, d => d.set_check_scale(units))
    }

    /// The position index's shadow check: one lookup in `every`.
    pub(crate) fn set_position_every(&mut self, every: u32) {
        on_engine!(self, d => d.set_position_every(every))
    }

    /// Check, then apply, a client's update: the body of `Doc::client_applied`
    /// (`untrusted-wire`, and the conformance suite's hook).
    #[cfg(any(feature = "untrusted-wire", feature = "conformance"))]
    pub(crate) fn apply_client(
        &mut self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        on_engine!(self, d => d.apply_client(update, allowed))
    }

    /// The Yrs doc, for the Yrs-only hooks of test, `differential` and `conformance` builds
    /// (the canary's and the position index's test hooks, the conformance suite's sync and
    /// anchors); `None` on another engine, where each hook says what it does instead
    /// ([`crate::doc::Doc`]'s hooks).
    #[allow(dead_code)] // test and feature builds only
    pub(crate) fn yrs(&self) -> Option<&YrsDoc> {
        match self {
            Engine::Yrs(d) => Some(d),
            #[cfg(feature = "native")]
            Engine::Native(_) => None,
        }
    }

    #[allow(dead_code)] // test and feature builds only
    pub(crate) fn yrs_mut(&mut self) -> Option<&mut YrsDoc> {
        match self {
            Engine::Yrs(d) => Some(d),
            #[cfg(feature = "native")]
            Engine::Native(_) => None,
        }
    }

    /// The native doc (feature `native`), for the conformance suite's hooks; `None` on Yrs.
    #[cfg(feature = "native")]
    #[allow(dead_code)] // conformance builds only
    pub(crate) fn native(&self) -> Option<&NativeDoc> {
        match self {
            Engine::Native(d) => Some(d),
            Engine::Yrs(_) => None,
        }
    }

    #[cfg(feature = "native")]
    #[allow(dead_code)] // conformance builds only
    pub(crate) fn native_mut(&mut self) -> Option<&mut NativeDoc> {
        match self {
            Engine::Native(d) => Some(d),
            Engine::Yrs(_) => None,
        }
    }

    /// Native doc `id` loaded from `store` by the engine's record load ([`NativeDoc::from_store`]).
    #[cfg(feature = "native")]
    pub(crate) fn from_native_store(
        schema: &Schema,
        key: [u8; 32],
        store_secret: crate::StoreSecret,
        store: std::sync::Arc<crate::store::DocStore>,
        id: crate::store::DocId,
    ) -> Result<Self, DocError> {
        Ok(Engine::Native(NativeDoc::from_store(
            schema,
            key,
            store_secret,
            store,
            id,
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine enum (v0.10.1): a new or loaded doc runs on Yrs, the only variant, with
    /// Yrs's units (UTF-16 code units) and clock bound (u32), and the seam's calls reach it.
    #[test]
    fn a_doc_runs_on_the_yrs_variant_with_its_units() {
        const S: Schema = Schema {
            name: "t",
            roots: &[("source", crate::schema::Kind::Text)],
        };
        let mut e = Engine::new(&S).unwrap();
        assert!(matches!(e, Engine::Yrs(_)));
        assert_eq!(e.units(), Units::Utf16);
        assert_eq!(e.max_clock(), u64::from(u32::MAX));
        let edit = Edit::Text {
            root: "source".into(),
            hunks: vec![crate::text::diff::Hunk {
                start: 0,
                end: 0,
                insert: "a🎉é".into(),
            }],
        };
        e.edit_as(7, &[edit]).unwrap();
        assert_eq!(e.text("source").unwrap(), "a🎉é");
        assert_eq!(e.clock_of(7), Units::Utf16.of("a🎉é"));
        let l = Engine::load(&S, &e.encode_state().unwrap()).unwrap();
        assert!(l.same_content(&e) && l.same_state_vector(&e));
        assert!(matches!(e.text("nope"), Err(DocError::Malformed(_))));
    }

    /// `edit_made` on `doc` as `client`: [`Made::firsts`] are the engine's own IDs (each
    /// hunk's inserted characters, read back from blame, are `(client, first + k units)`),
    /// and the engine's [`IdOrder`] predicts them from the texts before, with the client's
    /// next clock after. On every engine the doc can run on.
    pub(crate) fn check_firsts(doc: &mut crate::doc::Doc, client: ClientId, edits: &[Edit]) {
        let roots: Vec<String> = edits.iter().map(|e| e.root().to_owned()).collect();
        let before: Vec<(String, String)> = roots
            .iter()
            .map(|r| (r.clone(), doc.text(r).unwrap()))
            .collect();
        let clock = doc.clock_of(client);
        let made = doc.edit_made(client, edits).unwrap();
        let text_of = |r: &str| before.iter().find(|(x, _)| x == r).map(|(_, t)| t.as_str());
        let planned = doc.id_order().plan(clock, edits, &text_of);
        assert_eq!(made.firsts, planned.firsts, "the order's prediction");
        assert_eq!(
            doc.clock_of(client),
            planned.next,
            "the client's next clock"
        );
        let u = doc.units();
        for (e, firsts) in edits.iter().zip(&made.firsts) {
            let Edit::Text { root, hunks } = e else {
                assert!(firsts.is_empty(), "a structured edit has no text firsts");
                continue;
            };
            assert_eq!(firsts.len(), hunks.len());
            let after = doc.text(root).unwrap();
            // each character of `after`, its element ID, from blame
            let mut ids = Vec::new();
            let mut at = 0;
            for r in doc.blame_runs(root).unwrap() {
                let mut k = r.clock;
                for ch in after[at..at + r.bytes].chars() {
                    ids.push((r.client, k));
                    k += u.of_char(ch);
                }
                at += r.bytes;
            }
            assert_eq!(at, after.len(), "blame covers the text");
            let mut shift: isize = 0;
            for (h, first) in hunks.iter().zip(firsts) {
                let start = (h.start as isize + shift) as usize;
                shift += h.insert.len() as isize - (h.end - h.start) as isize;
                let skip = after[..start].chars().count();
                let mut k = *first;
                for (i, ch) in h.insert.chars().enumerate() {
                    assert_eq!(ids[skip + i], (client, k), "hunk {h:?}'s character {i}");
                    k += u.of_char(ch);
                }
            }
        }
    }

    /// [`Made::firsts`] and [`IdOrder::plan`] name the IDs the engine gives: several hunks
    /// with deletes, multi-byte and astral text, two roots in one change, a client that has
    /// written before, and a structured edit's empty list.
    #[test]
    fn firsts_are_the_engines_ids() {
        use crate::text::diff::Hunk;
        const S: Schema = Schema {
            name: "t2",
            roots: &[
                ("a", crate::schema::Kind::Text),
                ("b", crate::schema::Kind::Text),
            ],
        };
        let h = |start, end, insert: &str| Hunk {
            start,
            end,
            insert: insert.into(),
        };
        let mut d = crate::doc::Doc::new(S).unwrap();
        d.replace_text_as(500, "a", "one two three\n").unwrap();
        d.replace_text_as(500, "b", "αβγ🎉\nz").unwrap();
        let edits = vec![
            Edit::Text {
                root: "a".into(),
                hunks: vec![h(0, 3, "ONE🎉"), h(4, 4, "é"), h(8, 13, "")],
            },
            Edit::Text {
                root: "b".into(),
                hunks: vec![h(2, 4, "x"), h(10, 10, "αω")],
            },
        ];
        check_firsts(&mut d, 600, &edits);
        // the same client again: its clocks continue
        let edits = vec![Edit::Text {
            root: "a".into(),
            hunks: vec![h(0, 0, "🎉🎉"), h(7, 8, "Z")],
        }];
        check_firsts(&mut d, 600, &edits);
    }

    /// The native order: deletes take seqs, hunk by hunk front to back, each hunk's
    /// deleted scalars before its inserted ones; scalars, not UTF-16.
    #[cfg(feature = "native")]
    #[test]
    fn the_native_order_counts_deletes_in_scalars() {
        use crate::text::diff::Hunk;
        let h = |start, end, insert: &str| Hunk {
            start,
            end,
            insert: insert.into(),
        };
        // "aé🎉b": a 0..1, é 1..3, 🎉 3..7, b 7..8
        let edits = vec![Edit::Text {
            root: "r".into(),
            hunks: vec![h(0, 1, "X🎉"), h(3, 7, ""), h(8, 8, "z")],
        }];
        let text_of = |_: &str| Some("aé🎉b");
        let p = IdOrder::Native.plan(10, &edits, &text_of);
        // hunk 0: deletes a (10), inserts X🎉 (11, 12); hunk 1: deletes 🎉 (13), inserts
        // nothing (14); hunk 2: inserts z (14)
        assert_eq!(p.firsts, vec![vec![11, 14, 14]]);
        assert_eq!(p.next, 15);
        assert_eq!(Units::Scalars.of("a🎉é"), 3);
        assert_eq!(Units::Scalars.of_char('🎉'), 1);
    }

    /// A native refusal with a kit meaning reports the kit's id with the engine's
    /// code beside it; one without, `MPC-E161 engine_unlisted` with its code (a code the kit's
    /// registry has no entry for).
    #[cfg(feature = "native")]
    #[test]
    fn native_refusals_report_one_id_per_meaning() {
        use crate::errors::Refusal;
        let e = missing_deps(7, 3, 2);
        let r = e.report();
        assert_eq!(r.id(), "MPC-E142");
        assert!(r.detail("engine_code").is_some());
        let e = DocError::Engine {
            code: "MPCE-E175",
            message: "a cycle".into(),
            kit: None,
            next_step: None,
            details: Vec::new(),
        };
        let r = e.report();
        assert_eq!(r.id(), "MPC-E161");
        assert!(r.detail("code").is_some());
    }

    /// Yrs's units are UTF-16 code units: an astral character is two.
    #[test]
    fn utf16_units() {
        assert_eq!(Units::Utf16.of("a🎉é"), 4);
        assert_eq!(Units::Utf16.of(""), 0);
        assert_eq!(Units::Utf16.of_char('🎉'), 2);
        assert_eq!(Units::Utf16.of_char('é'), 1);
    }

    /// Every doc this build stamps, it reads; another engine's, or another format's, it
    /// doesn't; an unstamped one it does.
    #[test]
    fn this_engine_reads_its_own_stamp_and_no_other() {
        assert!(ENGINE_NAME.starts_with(ENGINE_FAMILY));
        assert!(reads_stamp(ENGINE_NAME, ENGINE_FORMAT));
        // another library version of the same engine and format
        assert!(reads_stamp("yrs-0.27", ENGINE_FORMAT));
        assert!(reads_stamp("yrs", ENGINE_FORMAT));
        // unstamped
        assert!(reads_stamp("", 0));
        assert!(reads_stamp("", ENGINE_FORMAT));
        // another engine, another format, a blob doc's stamp, a lookalike family
        assert!(!reads_stamp("loro-1.0", ENGINE_FORMAT));
        assert!(!reads_stamp(&format!("{NATIVE_ENGINE_NAME}-0.1"), 1));
        assert!(!reads_stamp(ENGINE_NAME, 1));
        assert!(!reads_stamp(ENGINE_NAME, ENGINE_FORMAT + 1));
        assert!(!reads_stamp("none", 0));
        assert!(!reads_stamp("yrsx-0.28", ENGINE_FORMAT));
        assert!(!reads_stamp("YRS-0.28", ENGINE_FORMAT));
    }

    /// Delete and purge (v0.10.1): a tier-0 doc and this engine's are this build's to change;
    /// another engine's, or this engine at another format, are not. A native doc is this
    /// build's with the native engine, at a store format it reads, and never without it.
    #[test]
    fn this_build_owns_tier0_docs_and_its_engines_only() {
        assert!(owns_stamp(NO_ENGINE, 0));
        assert!(owns_stamp(ENGINE_NAME, ENGINE_FORMAT));
        assert!(owns_stamp("", 0));
        assert!(!owns_stamp("loro-1.0", ENGINE_FORMAT));
        assert!(!owns_stamp(ENGINE_NAME, ENGINE_FORMAT + 1));
        #[cfg(not(feature = "native"))]
        assert!(!owns_stamp(&format!("{NATIVE_ENGINE_NAME}-0.1"), 1));
        #[cfg(feature = "native")]
        {
            let (oldest, newest) = NATIVE_FORMATS_READ;
            assert!(owns_stamp(NATIVE_ENGINE_NAME, NATIVE_ENGINE_FORMAT));
            assert!(owns_stamp(&format!("{NATIVE_ENGINE_NAME}-0.1"), oldest));
            assert!(!owns_stamp(NATIVE_ENGINE_NAME, newest + 1));
            assert!(!owns_stamp(&format!("{NATIVE_ENGINE_NAME}x-0.1"), oldest));
        }
    }
}
