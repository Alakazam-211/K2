//! The loaded doc: what sessions and packs use.
//!
//! Engine-independent surface:
//! - wire and store bytes are opaque `Vec<u8>`;
//! - edits are data ([`Edit`]), applied as one participant in one change;
//! - positions never cross the API (text edits are [`Hunk`]s in UTF-8 byte offsets of the
//!   current text; list elements are named by [`Key`]s, writes by opaque [`WriteId`]s; wire
//!   positions are the engine's own relative positions).
//! - Structured kinds (MovableList, Map): ops, readers and the applied stream are in
//!   [`crate::elem`].
//!
//! **Untrusted bytes.** Functions that decode bytes from a remote client (`encode_diff`,
//! `check_client_update`, `apply_client_update`) exist only with the `untrusted-wire`
//! feature. A host must not enable it until the strict decoder (decode, validate,
//! re-encode before the engine sees anything) lands. Without it, every byte the engine
//! decodes was produced by this kit: agent edits arrive as text, become validated hunks, and
//! are encoded by the kit itself.
//!
//! Invariants:
//! - The doc's own client ID never authors content. Every change is attributed to a
//!   participant's client ID (a connection, an agent, "external edit", "import"...).
//! - [`Doc::edit_as`] keeps nothing per participant after it returns: memory is the doc,
//!   not the doc times the number of agents (tested in `tests/ephemeral_replicas.rs`). Since
//!   v0.9.3 the edit is made on the doc itself, as the participant's client (the vendored
//!   engine's `transact_mut_as`): no replica at all. A sampled runtime check (one edit in
//!   [`DEFAULT_EDIT_CHECK_EVERY`] by default, [`Doc::set_edit_check_every`]) also makes the
//!   edit the old way, through a throwaway replica, and compares the two updates byte for
//!   byte; a mismatch is never served (the doc takes the replica's update and uses that path
//!   until reloaded). Past [`DEFAULT_EDIT_CHECK_SCALE_UNITS`] of history the interval grows
//!   with the doc's size ([`Doc::set_edit_check_scale`]), so the check's cost per edit stays
//!   bounded.

use std::collections::BTreeMap;

use crate::elem::{
    keyed_diff, Applied, Edited, ElemState, Facet, Key, KeyedRoot, KeyedState, ListOp, MapOp,
    OpRefusal, Value, WriteId,
};
use crate::engine::{BlameRun, Engine, EngineDoc};
use crate::schema::{Kind, Schema};
use crate::text::diff::{Hunk, HunkError};

/// A participant's client ID. 53 bits, so it is safe as a JavaScript number.
pub type ClientId = u64;

/// Largest valid client ID (2^53 - 1).
pub const MAX_CLIENT_ID: ClientId = (1 << 53) - 1;

/// Reserved for the native engine's import agent: the kit never hands it out.
pub const IMPORT_CLIENT: ClientId = MAX_CLIENT_ID;

/// Largest client ID the kit mints (2^53 - 2). A session's client IDs are
/// `2..=MAX_KIT_CLIENT`: never 0, never 1 (the session's own), never [`IMPORT_CLIENT`]; a
/// random draw outside that range is drawn again, never shifted into it.
pub const MAX_KIT_CLIENT: ClientId = MAX_CLIENT_ID - 1;

/// How often [`Doc::edit_as`]'s runtime check samples an edit by default: one in 1,000.
pub const DEFAULT_EDIT_CHECK_EVERY: u32 = 1000;

/// The doc size past which [`Doc::edit_as`]'s runtime check samples less often by default
/// (v0.9.7): 50,000 UTF-16 units of history ([`Doc::set_edit_check_scale`]), about the
/// history at version 10,000 in the 32-participant soak. Past it the interval grows with the
/// history, so the check's amortised cost per edit stays about what it is there.
pub const DEFAULT_EDIT_CHECK_SCALE_UNITS: u64 = 50_000;

/// The default rate of the engine's position index check (v0.9.7): one marker lookup in this
/// many also walks the text from its start and compares ([`Doc::set_position_check_every`]).
pub const DEFAULT_POSITION_CHECK_EVERY: u32 = 1000;

/// What a checked client update contains.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateInfo {
    /// Client IDs the update inserts content under (at most the allowed one).
    pub inserts_from: Vec<ClientId>,
    /// True when the update only deletes (or carries nothing).
    pub delete_only: bool,
}

/// [`DocError::Unaccepted`]'s error id (`None` in v0.9.5, before the registry): `MPC-E152`
/// `unaccepted` (`docs/ERRORS.md`).
pub const RESERVED_ERROR_ID_UNACCEPTED: Option<&str> = Some("MPC-E152");
/// [`DocError::Quarantined`]'s error id (`None` in v0.9.5, before the registry): `MPC-E518`
/// `quarantined` (`docs/ERRORS.md`).
pub const RESERVED_ERROR_ID_QUARANTINED: Option<&str> = Some("MPC-E518");

/// An engine-level error. `#[non_exhaustive]` since v0.9.5 (which added two variants): match
/// it with a wildcard arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DocError {
    #[error("update could not be decoded: {0}")]
    Decode(String),
    #[error("update inserts as client {found}, but this connection is client {allowed}")]
    ForeignClient { allowed: ClientId, found: ClientId },
    #[error("update depends on changes this doc doesn't have (client {client} from clock {from}, doc has {have}); resync")]
    MissingDeps {
        client: ClientId,
        from: u32,
        have: u32,
    },
    /// An update left unresolved dependencies (or an apply failed after decoding): the
    /// in-memory doc is poisoned and refuses to encode or edit until reloaded. Sessions
    /// reload from the store on their own.
    #[error("update left unresolved dependencies after apply; the doc needs a reload or resync")]
    Pending,
    #[error("update could not be applied: {0}")]
    Apply(String),
    #[error("the engine panicked on this input")]
    Panic,
    #[error("state could not be loaded: {0}")]
    Load(String),
    /// A client update was refused, unapplied (hardening, v0.9.5): it carries content the
    /// kit never uses (subdocuments). Exit 3 (`tools::exit::REFUSED`). Error id `MPC-E152`
    /// ([`RESERVED_ERROR_ID_UNACCEPTED`]).
    #[error("update contains content this host doesn't accept")]
    Unaccepted,
    /// A stored doc holds content the kit never uses (subdocuments): it is quarantined, not
    /// loaded as live (hardening: the store-load scan, v0.9.5). Exit 3. Error id `MPC-E518`
    /// ([`RESERVED_ERROR_ID_QUARANTINED`]).
    #[error("stored doc contains content this host doesn't accept; it was not loaded")]
    Quarantined,
    #[error("invalid client id {0}")]
    BadClient(ClientId),
    #[error("schema {schema:?} has no root {root:?}")]
    NoRoot { schema: &'static str, root: String },
    #[error("root {root:?} is {actual:?}, not {wanted:?}")]
    WrongKind {
        root: String,
        wanted: Kind,
        actual: Kind,
    },
    #[error("primitive {0:?} is not implemented yet")]
    Unsupported(Kind),
    /// The native engine was chosen for a file type with a list or map root (feature
    /// `native`): such a file type isn't switched to the native engine until lists get the
    /// engine's placement rules. Nothing was made or loaded. Error id `MPC-E162`.
    #[error("root {root:?} is {kind:?}: this file type isn't switched to the native engine yet")]
    RootKindNotNative { root: String, kind: Kind },
    #[error(transparent)]
    Hunk(#[from] HunkError),
    /// A schema's root name: empty, holding `/` (the engine's layout uses it), or twice.
    #[error("schema root name {0:?}: names must be non-empty, unique and free of '/'")]
    RootName(String),
    /// A structured op is refused; nothing of the change is applied.
    #[error("op {index} on root {root:?}: {refusal}")]
    Op {
        root: String,
        index: usize,
        refusal: OpRefusal,
    },
    /// The doc holds something the kit never writes (a bug or a damaged store).
    #[error("the doc's state is malformed: {0}")]
    Malformed(String),
    /// A refusal of the native engine (feature `native`), by its stable
    /// code (as `MPCE-E199`) with its message (IDs, offsets and counts only). Where the kit
    /// already has an error that means the same (`kit`), a host sees that error's id with
    /// `details.engine_code` (one meaning, one host-visible id); otherwise the code itself
    /// (`MPC-E161 engine_unlisted` until the kit's registry lists it).
    #[cfg(feature = "native")]
    #[error("{message} ({code})")]
    Engine {
        code: &'static str,
        message: String,
        kit: Option<Box<DocError>>,
        /// The engine's own next step for this refusal (`Refusal::next_step`): a code the
        /// kit's registry doesn't list (`MPC-E161`) carries it in `details.engine_next_step`,
        /// so none arrives without one.
        next_step: Option<&'static str>,
        /// What the kit adds to the report's details, by name, beside the engine's code: the
        /// part of a catch-up answer a decode refusal names (`part`, its index in the whole
        /// answer), or why an outbound frame was refused (`cause`, and for a causal limit
        /// `limit`, `value` and `max`). Empty for most refusals.
        details: Vec<(&'static str, crate::errors::Value)>,
    },
    /// This replica refused a frame the host relayed as a merge that isn't a fold
    /// (`MPCE-E995` from the host, not from a peer): its engine is behind the host's. Nothing
    /// was applied. Error id `MPC-E163`.
    #[error("this replica's engine refused the host's merge: it is behind the host's engine")]
    ReplicaLagging,
    /// This doc's version vector is too large for one frame (about 10,000 writers at the
    /// default limits): it goes in parts ([`Doc::state_vector_parts`]), never smaller or
    /// empty. Nothing was sent. Error id `MPC-E164`.
    #[error("the version vector ({entries} writers) doesn't fit one frame: send it in parts")]
    VectorNeedsParts { entries: u64 },
    /// The peer has compacted the history this doc asked for: this doc is
    /// behind the peer's cut and needs a state transfer, not a diff. Nothing was applied; not
    /// to be retried, and the peer isn't at fault. Error id `MPC-E165`.
    #[error("the peer's history is compacted past this doc's state: it needs a state transfer")]
    NeedsStateTransfer,
    /// The doc is on the native engine (a Beta), which keeps one replica, the host's: sync
    /// bytes for it (a second replica: a state vector, an update) are refused, nothing sent or
    /// applied. People and agents edit it through the host's session verbs. Error id
    /// `MPC-E166` (`native_one_replica`).
    #[error(
        "this doc is on the native engine (a Beta), which keeps one copy, on the host; it can't \
         be synced to another copy"
    )]
    NativeOneReplica,
    /// Yjs sync bytes (anything but the native engine's own wire) for a doc on the native
    /// engine: refused, nothing applied. Error id `MPC-E168` (`native_no_yjs`).
    #[error("this doc is on the native engine; Yjs sync bytes can't reach it")]
    NativeNoYjs,
    /// `MPC-E183` `native_equivocation`: the native engine refused a change it already holds
    /// with different content, `(agent, seq)` (decided against this doc's own held copy above
    /// its stable point); nothing applied.
    #[error("this update reuses writer {agent}'s change {seq} with other content")]
    NativeEquivocation { agent: u64, seq: u64 },
}

/// A root's content as plain data, independent of the engine (versions, export, restore).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Neutral {
    Text(String),
    /// A MovableList's live elements, in order.
    List(Vec<(Key, Value)>),
    /// A Map's keys and values.
    Map(BTreeMap<String, Value>),
}

impl Neutral {
    /// The text, for a text root.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Neutral::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn into_text(self) -> Option<String> {
        match self {
            Neutral::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// One change to one root, as data. A participant's edit is a list of these, applied together.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Replace ranges of a text root (hunks against its current text).
    Text { root: String, hunks: Vec<Hunk> },
    /// Ops on a MovableList root, applied in order ([`crate::elem::ListOp`]).
    List { root: String, ops: Vec<ListOp> },
    /// Ops on a Map root, applied in order ([`crate::elem::MapOp`]).
    Map { root: String, ops: Vec<MapOp> },
}

impl Edit {
    /// The root the edit changes.
    pub fn root(&self) -> &str {
        match self {
            Edit::Text { root, .. } | Edit::List { root, .. } | Edit::Map { root, .. } => root,
        }
    }
}

/// The engine a new doc runs on (feature `native`: the native engine is a Beta, off by
/// default).
#[cfg(feature = "native")]
#[derive(Clone)]
pub enum EngineChoice {
    /// Yrs, the kit's engine.
    Yrs,
    /// The native engine, with the doc's equivocation-digest key and its store
    /// secret: the host's, per doc, kept outside the kit's store ([`crate::NativeKeys`], which
    /// converts into this). Neither is ever printed or sent.
    Native {
        digest_key: [u8; 32],
        /// The doc's store secret: required. Tests pass an explicit one.
        store_secret: crate::StoreSecret,
    },
}

#[cfg(feature = "native")]
impl std::fmt::Debug for EngineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineChoice::Yrs => f.write_str("Yrs"),
            EngineChoice::Native { .. } => {
                f.write_str("Native { digest_key: .., store_secret: .. }")
            }
        }
    }
}

/// A doc on a pack's schema, on its engine (Yrs, and with feature `native` the native engine,
/// chosen by `EngineChoice`).
pub struct Doc {
    schema: Schema,
    inner: Engine,
}

/// A writer's client ID: `2..=MAX_KIT_CLIENT`. Refused: 0 (no client), 1 (the session's own),
/// [`IMPORT_CLIENT`] (2^53 - 1, the native engine's import agent) and anything past 53 bits.
pub(crate) fn check_client(id: ClientId) -> Result<(), DocError> {
    if id == 0 || id > MAX_KIT_CLIENT || id == crate::engine::SESSION_CLIENT {
        Err(DocError::BadClient(id))
    } else {
        Ok(())
    }
}

/// Every kind implemented; root names non-empty, unique and free of `/` (a MovableList root
/// `R` is several engine roots named `R/...`, so `/` would let two roots collide).
/// How many entries a root's plain content holds, as the kit's test-only visit counts count
/// them: a list's elements, a map's keys, 1 for a text.
#[cfg_attr(not(any(test, feature = "differential")), allow(dead_code))]
pub(crate) fn neutral_entries(n: &Neutral) -> usize {
    match n {
        Neutral::Text(_) => 1,
        Neutral::List(l) => l.len(),
        Neutral::Map(m) => m.len(),
    }
}

fn check_schema(schema: &Schema) -> Result<(), DocError> {
    for (i, (name, k)) in schema.roots.iter().enumerate() {
        if !k.implemented() {
            return Err(DocError::Unsupported(*k));
        }
        if name.is_empty() || name.contains('/') || schema.roots[..i].iter().any(|(n, _)| n == name)
        {
            return Err(DocError::RootName((*name).to_owned()));
        }
    }
    Ok(())
}

/// The engine choice against the file type, where the kit decides a doc's engine: the native
/// engine takes text roots only. A list or map root stays on Yrs until lists get the engine's
/// placement rules ([`DocError::RootKindNotNative`], the first such root).
#[cfg(feature = "native")]
fn check_engine(schema: &Schema, choice: &EngineChoice) -> Result<(), DocError> {
    if let EngineChoice::Native { .. } = choice {
        crate::engine::native_roots(schema)?;
    }
    Ok(())
}

/// A native doc's pending engine records and each one's change position ([`Doc::native_pending`]).
#[cfg(feature = "native")]
pub(crate) type NativePending = (Vec<Vec<u8>>, Vec<Option<u64>>);

/// A copy maker for one doc ([`Doc::copier`]): a check that walks a copy of the doc makes it
/// off the session's lock from what it took under the lock.
pub(crate) struct DocCopier {
    schema: Schema,
    from: CopyFrom,
}

/// What a copy is made from: a Yrs doc's encoded state; a native doc's records and keys.
enum CopyFrom {
    Yrs(Vec<u8>),
    #[cfg(feature = "native")]
    Native(Box<crate::engine::NativeCopier>),
}

impl DocCopier {
    /// The copy, on the doc's engine: a Yrs doc's state loaded; a native doc's records loaded
    /// by the engine's own load ([`crate::engine::NativeCopier::load`]).
    pub(crate) fn load(self) -> Result<DocCopy, DocError> {
        match self.from {
            CopyFrom::Yrs(state) => Ok(DocCopy(Copied::Yrs(Box::new(Doc::load(
                self.schema,
                &state,
            )?)))),
            #[cfg(feature = "native")]
            CopyFrom::Native(c) => Ok(DocCopy(Copied::Native(Box::new((*c).load()?)))),
        }
    }
}

/// A copy of a doc ([`DocCopier::load`]), read-only: it gives blame's runs and nothing else, and
/// holds nothing to write with (a native copy holds no records and no store).
pub(crate) struct DocCopy(Copied);

enum Copied {
    Yrs(Box<Doc>),
    #[cfg(feature = "native")]
    Native(Box<crate::engine::NativeCopy>),
}

/// What a provenance build reads of a doc (the session's `prov_from`): the live doc, or a copy.
pub(crate) trait BlameSource {
    /// Root `root`'s blame runs ([`Doc::blame_runs`]).
    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError>;
    /// What the doc's clocks count ([`Doc::units`]).
    fn units(&self) -> crate::engine::Units;
    /// The largest clock the doc's engine makes ([`Doc::max_clock`]).
    fn max_clock(&self) -> u64;
}

impl BlameSource for Doc {
    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        Doc::blame_runs(self, root)
    }

    fn units(&self) -> crate::engine::Units {
        Doc::units(self)
    }

    fn max_clock(&self) -> u64 {
        Doc::max_clock(self)
    }
}

impl BlameSource for DocCopy {
    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        match &self.0 {
            Copied::Yrs(d) => d.blame_runs(root),
            #[cfg(feature = "native")]
            Copied::Native(c) => c.blame_runs(root),
        }
    }

    fn units(&self) -> crate::engine::Units {
        match &self.0 {
            Copied::Yrs(d) => d.units(),
            #[cfg(feature = "native")]
            Copied::Native(c) => c.units(),
        }
    }

    fn max_clock(&self) -> u64 {
        match &self.0 {
            Copied::Yrs(d) => d.max_clock(),
            #[cfg(feature = "native")]
            Copied::Native(c) => c.max_clock(),
        }
    }
}

impl Doc {
    /// The Yrs doc, for a Yrs-only hook of a test, `differential` or `conformance` build (C2:
    /// [`crate::engine::Engine::yrs`] is `None` on another engine). A hook with a meaning on
    /// every engine says what it does on each instead of calling this.
    #[allow(dead_code)] // test and feature builds only
    fn yrs_only(&self) -> &crate::engine::YrsDoc {
        self.inner
            .yrs()
            .expect("a Yrs-only test hook, on a doc that runs on another engine")
    }

    #[allow(dead_code)] // test and feature builds only
    fn yrs_only_mut(&mut self) -> &mut crate::engine::YrsDoc {
        self.inner
            .yrs_mut()
            .expect("a Yrs-only test hook, on a doc that runs on another engine")
    }

    /// A new, empty doc.
    pub fn new(schema: Schema) -> Result<Self, DocError> {
        check_schema(&schema)?;
        Ok(Self {
            inner: Engine::new(&schema)?,
            schema,
        })
    }

    /// Load from [`Doc::encode_state`] output (trusted: from our own store).
    pub fn load(schema: Schema, state: &[u8]) -> Result<Self, DocError> {
        check_schema(&schema)?;
        Ok(Self {
            inner: Engine::load(&schema, state)?,
            schema,
        })
    }

    /// Rebuild a doc from what the kit's store holds: the snapshot, then the log after it.
    /// Store bytes are trusted: the kit wrote them (see [`crate::store`]). The log is
    /// replayed through [`crate::store::Loaded::yrs_updates`] only: a log holding a native
    /// entry is [`DocError::Malformed`] before anything is replayed.
    pub fn from_store(schema: Schema, loaded: &crate::store::Loaded) -> Result<Self, DocError> {
        timed!(LoadDoc);
        let updates = loaded
            .yrs_updates()
            .map_err(|e| DocError::Malformed(format!("the log can't be replayed on Yrs: {e}")))?;
        let mut d = match &loaded.snapshot {
            Some((_, state)) => Self::load(schema, state)?,
            None => Self::new(schema)?,
        };
        for u in updates {
            #[cfg(test)]
            YRS_REPLAYS.with(|n| n.set(n.get() + 1));
            d.inner.apply_trusted(u)?;
        }
        Ok(d)
    }

    /// A native doc from what the kit's store holds (feature `native`): the engine's own record
    /// load of doc `id`'s engine store ([`crate::store::DocStore::put_native_store`]), under its
    /// writer's config, with `choice`'s keys. No log entry is replayed and nothing is relayed;
    /// S is what the store's last S record set. `choice` must be [`EngineChoice::Native`]: a Yrs
    /// doc loads with [`Doc::from_store`].
    #[cfg(feature = "native")]
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn from_native_store(
        schema: Schema,
        choice: EngineChoice,
        store: std::sync::Arc<crate::store::DocStore>,
        id: crate::store::DocId,
    ) -> Result<Self, DocError> {
        check_schema(&schema)?;
        check_engine(&schema, &choice)?;
        let EngineChoice::Native {
            digest_key,
            store_secret,
        } = choice
        else {
            return Err(DocError::Load(
                "a Yrs doc loads from its log (Doc::from_store)".into(),
            ));
        };
        Ok(Self {
            inner: Engine::from_native_store(&schema, digest_key, store_secret, store, id)?,
            schema,
        })
    }

    /// Every root's content as plain data, in schema order. Fails only on a malformed doc.
    pub fn export_neutral(&self) -> Result<Vec<(String, Neutral)>, DocError> {
        self.schema
            .roots
            .iter()
            .map(|(name, kind)| {
                let n = match kind {
                    Kind::Text => Neutral::Text(self.inner.text(name)?),
                    Kind::MovableList => Neutral::List(self.inner.list(name)?),
                    Kind::Map => Neutral::Map(self.inner.map(name)?),
                    // check_schema refuses unimplemented kinds
                    other => unreachable!("unimplemented kind {other:?} in a live doc"),
                };
                entry_visits!(neutral_entries(&n));
                Ok(((*name).to_owned(), n))
            })
            .collect()
    }

    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Every root's content by key, deleted list elements' values included: the state a
    /// keyed diff compares ([`Doc::applied_since`]). O(doc). Fails only on a malformed doc.
    pub fn keyed_state(&self) -> Result<KeyedState, DocError> {
        let roots = self
            .schema
            .roots
            .iter()
            .map(|(name, kind)| Ok(((*name).to_owned(), self.keyed_root_of(name, *kind)?)))
            .collect::<Result<_, DocError>>()?;
        Ok(KeyedState { roots })
    }

    /// One root of [`Doc::keyed_state`]: what a keyed view reads afresh for a root a change
    /// touched. O(root).
    pub(crate) fn keyed_root(&self, root: &str) -> Result<KeyedRoot, DocError> {
        let (name, kind) = self
            .schema
            .roots
            .iter()
            .find(|(n, _)| *n == root)
            .ok_or_else(|| DocError::NoRoot {
                schema: self.schema.name,
                root: root.to_owned(),
            })?;
        self.keyed_root_of(name, *kind)
    }

    fn keyed_root_of(&self, name: &str, kind: Kind) -> Result<KeyedRoot, DocError> {
        let r = match kind {
            Kind::Text => KeyedRoot::Text(self.inner.text(name)?),
            Kind::MovableList => KeyedRoot::List {
                live: self.inner.list(name)?,
                hidden: self.inner.hidden(name)?,
                places: self.inner.places(name)?,
            },
            Kind::Map => KeyedRoot::Map(self.inner.map(name)?),
            // check_schema refuses unimplemented kinds
            other => unreachable!("unimplemented kind {other:?} in a live doc"),
        };
        entry_visits!(crate::elem::root_entries(&r));
        Ok(r)
    }

    /// What changed since `before` (this doc's [`Doc::keyed_state`], taken earlier), as an
    /// applied stream: how a **merged update** (another replica's changes, applied as
    /// bytes) reports what it did, derived by a keyed diff ([`crate::elem::keyed_diff`],
    /// CSV seam design §4.2). Each op's write is the facet's winner now, `None` where this
    /// engine keeps no identity (a restore, a map delete). A change made here reports its
    /// own ops exactly ([`Doc::edit_applied`]); for the same change the two agree, up to the
    /// writes this engine can't name. O(doc).
    pub fn applied_since(
        &self,
        before: &KeyedState,
    ) -> Result<Vec<Applied<Option<WriteId>>>, DocError> {
        let after = self.keyed_state()?;
        let mut err = None;
        let out = keyed_diff(before, &after, |root, key, facet| {
            match self.inner.winner(root, key, facet) {
                Ok(w) => w,
                Err(e) => {
                    err.get_or_insert(e);
                    None
                }
            }
        });
        match err {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    fn root(&self, root: &str, wanted: Kind) -> Result<(), DocError> {
        match self.schema.kind_of(root) {
            None => Err(DocError::NoRoot {
                schema: self.schema.name,
                root: root.to_owned(),
            }),
            Some(k) if k != wanted => Err(DocError::WrongKind {
                root: root.to_owned(),
                wanted,
                actual: k,
            }),
            Some(_) => Ok(()),
        }
    }

    /// The current text of a text root.
    pub fn text(&self, root: &str) -> Result<String, DocError> {
        self.root(root, Kind::Text)?;
        self.inner.text(root)
    }

    /// List root `root`'s elements in place order, live and deleted (a deleted element keeps
    /// its place). O(slots) when the order isn't cached.
    pub(crate) fn places(&self, root: &str) -> Result<Vec<Key>, DocError> {
        self.root(root, Kind::MovableList)?;
        let p = self.inner.places(root)?;
        entry_visits!(p.len());
        Ok(p)
    }

    /// Element `key` of list root `root`: its left neighbours in place order, nearest first, up
    /// to and including the nearest live one, at most `max` (a move's revert record), from the
    /// engine's order without copying it; empty when `key` has no place.
    pub(crate) fn left_chain(
        &self,
        root: &str,
        key: &Key,
        max: usize,
    ) -> Result<Vec<String>, DocError> {
        self.root(root, Kind::MovableList)?;
        self.inner.left_chain(root, key.as_str(), max)
    }

    /// A MovableList root's live elements, in order, with their values. O(elements).
    pub fn list(&self, root: &str) -> Result<Vec<(Key, Value)>, DocError> {
        self.root(root, Kind::MovableList)?;
        let l = self.inner.list(root)?;
        entry_visits!(l.len());
        Ok(l)
    }

    /// Where `key` is in a MovableList root: live (and at which index), deleted, or never
    /// inserted. O(1) between changes (the live order is cached).
    pub fn elem(&self, root: &str, key: &Key) -> Result<ElemState, DocError> {
        self.root(root, Kind::MovableList)?;
        self.inner.elem(root, key.as_str())
    }

    /// The value of a MovableList root's element, live or deleted; `None` if `key` was never
    /// inserted.
    pub fn elem_value(&self, root: &str, key: &Key) -> Result<Option<Value>, DocError> {
        self.root(root, Kind::MovableList)?;
        self.inner.elem_value(root, key.as_str())
    }

    /// A Map root's keys and values.
    pub fn map(&self, root: &str) -> Result<BTreeMap<String, Value>, DocError> {
        self.root(root, Kind::Map)?;
        let m = self.inner.map(root)?;
        entry_visits!(m.len());
        Ok(m)
    }

    pub fn map_get(&self, root: &str, key: &str) -> Result<Option<Value>, DocError> {
        self.root(root, Kind::Map)?;
        self.inner.map_get(root, key)
    }

    /// The write that holds a register now (the engine's answer on registers): for a MovableList element its
    /// `Value`, `Position` or `Existence` facet, for a Map key its `Value`. O(1). `None` when
    /// no write holds it: an absent map key or an unknown element, a value never set since an
    /// insert that gave none, and the existence of a live element (on this engine an undelete
    /// leaves no identity, so only a delete is a winner of that facet).
    pub fn winner(&self, root: &str, key: &str, facet: Facet) -> Result<Option<WriteId>, DocError> {
        match self.schema.kind_of(root) {
            Some(Kind::MovableList | Kind::Map) => self.inner.winner(root, key, facet),
            Some(k) => Err(DocError::WrongKind {
                root: root.to_owned(),
                wanted: Kind::Map,
                actual: k,
            }),
            None => Err(DocError::NoRoot {
                schema: self.schema.name,
                root: root.to_owned(),
            }),
        }
    }

    /// Encoded state vector (what this doc has), for sync step 1. **Deprecated:** it can't
    /// fail, and a native doc's vector past one frame (feature `native`, which no host turns
    /// on yet) is never sent smaller or empty, so there it fails hard naming `MPC-E164`. Use
    /// [`Doc::try_state_vector`] (typed) or [`Doc::state_vector_parts`]. Before any host turns
    /// the native engine on, this is removed or made fallible in a breaking release.
    ///
    /// **Not supported for a native doc a store holds or a session opens** (it keeps one copy,
    /// the host's: [`DocError::NativeOneReplica`] from the typed calls). There it has no vector
    /// to give, so it returns the native engine's wire tag alone: never a vector, empty or
    /// made up, that a peer could take as what this doc has. Every receiver refuses it (the
    /// kit's sync calls with `MPC-E166`, any decoder as malformed), and it always returns.
    #[deprecated(note = "use try_state_vector (typed) or state_vector_parts")]
    pub fn state_vector(&self) -> Vec<u8> {
        #[cfg(feature = "native")]
        if self.single_writer_native() {
            return kessel_crdt::codec::format::WIRE_MAGIC.to_vec();
        }
        self.inner.state_vector()
    }

    /// The state vector (what this doc has), for sync step 1, typed: on the native engine a
    /// vector past one frame is [`DocError::VectorNeedsParts`] (`MPC-E164`, the engine's
    /// own code beside it); send [`Doc::state_vector_parts`] then. Yrs's never fails. A native
    /// doc a store holds or a session opens keeps one copy, the host's: refused,
    /// [`DocError::NativeOneReplica`] (`MPC-E166`), nothing encoded.
    pub fn try_state_vector(&self) -> Result<Vec<u8>, DocError> {
        self.single_writer_refused()?;
        self.inner.try_state_vector()
    }

    /// The state vector as the frames a peer answers with diff parts: on the native engine,
    /// kind-4 vector parts (any number of writers; each carries this doc's limits hint), on
    /// Yrs the one vector. Never a smaller or empty vector. A native doc a store holds or a
    /// session opens keeps one copy, the host's: refused, [`DocError::NativeOneReplica`]
    /// (`MPC-E166`), nothing encoded.
    pub fn state_vector_parts(&self) -> Result<Vec<Vec<u8>>, DocError> {
        self.single_writer_refused()?;
        self.inner.state_vector_parts()
    }

    /// Whether this is a native doc in the engine's single-writer mode: one a store holds or a
    /// session opens (never one built in memory by a relay).
    #[cfg(feature = "native")]
    fn single_writer_native(&self) -> bool {
        self.inner.native().is_some_and(|d| d.single_writer())
            && !crate::beta_plant::planted("vector-of-single-writer")
    }

    /// The typed refusal of a sync vector for a native doc in the single-writer mode
    /// ([`DocError::NativeOneReplica`]); any other doc passes.
    fn single_writer_refused(&self) -> Result<(), DocError> {
        #[cfg(feature = "native")]
        if self.single_writer_native() {
            return Err(DocError::NativeOneReplica);
        }
        Ok(())
    }

    /// Full state, in the compact store format. Fails with [`DocError::Pending`] on a
    /// poisoned doc (see [`DocError::Pending`]) and with [`DocError::Panic`] if the engine
    /// panics; it never unwinds.
    pub fn encode_state(&self) -> Result<Vec<u8>, DocError> {
        self.inner.encode_state()
    }

    /// What a peer with state vector `remote_sv` lacks, in the wire format (sync step 2). A
    /// doc on the native engine keeps one replica: refused ([`DocError::NativeOneReplica`],
    /// `MPC-E166`; Yjs bytes [`DocError::NativeNoYjs`], `MPC-E168`).
    #[cfg(feature = "untrusted-wire")]
    pub fn encode_diff(&self, remote_sv: &[u8]) -> Result<Vec<u8>, DocError> {
        self.one_replica(remote_sv)?;
        self.inner.encode_diff(remote_sv)
    }

    /// The native engine Beta's rule for sync bytes (feature `native`): a native doc keeps one
    /// replica, the host's, so no sync bytes reach it. The native engine's own wire (its
    /// frame magic) is a second replica, `MPC-E166`; anything else is Yjs's, `MPC-E168`.
    /// Nothing is decoded. A Yrs doc passes.
    #[cfg(feature = "untrusted-wire")]
    fn one_replica(&self, bytes: &[u8]) -> Result<(), DocError> {
        #[cfg(feature = "native")]
        if self.is_native() && !crate::beta_plant::planted("sync-path-open") {
            let native_wire = bytes.starts_with(&kessel_crdt::codec::format::WIRE_MAGIC)
                || crate::beta_plant::planted("yjs-decoded-as-native");
            return Err(if native_wire {
                DocError::NativeOneReplica
            } else {
                DocError::NativeNoYjs
            });
        }
        let _ = bytes;
        Ok(())
    }

    /// Check an update from a connection that owns client `allowed`, without applying it:
    /// it must be well formed, and not skip ahead of this doc for any client. **New content
    /// only from `allowed`:** blocks from another client are accepted only when this doc
    /// already has all of them (for each such client, the update's highest clock is within
    /// this doc's state for it), as a Yjs client's resync carries an update it held as
    /// pending. Those are no-ops on apply (blocks are identified by client and clock, and
    /// known ones are skipped), so even forged content under a known ID changes nothing.
    /// Any block from another client past this doc's state is
    /// [`DocError::ForeignClient`]. `inserts_from` lists only clients with new content.
    /// On a doc on the native engine, refused as [`Doc::encode_diff`] is.
    #[cfg(feature = "untrusted-wire")]
    pub fn check_client_update(
        &self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        self.one_replica(update)?;
        self.client_checked(update, allowed)
    }

    /// Check, then apply, an update from a connection that owns client `allowed`. On a doc on
    /// the native engine, refused as [`Doc::encode_diff`] is, nothing applied.
    #[cfg(feature = "untrusted-wire")]
    pub fn apply_client_update(
        &mut self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        self.one_replica(update)?;
        self.client_applied(update, allowed)
    }

    /// The one client check: [`Doc::check_client_update`]'s body, and the conformance
    /// suite's hook ([`crate::conformance::replica::check_from`], kit-made bytes only).
    #[cfg(any(feature = "untrusted-wire", feature = "conformance"))]
    pub(crate) fn client_checked(
        &self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        check_client(allowed)?;
        self.inner.check_update(update, allowed)
    }

    /// The one client check-then-apply: [`Doc::apply_client_update`]'s body, and the
    /// conformance suite's hook ([`crate::conformance::replica::deliver_from`], kit-made
    /// bytes only).
    #[cfg(any(feature = "untrusted-wire", feature = "conformance"))]
    pub(crate) fn client_applied(
        &mut self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        check_client(allowed)?;
        self.inner.apply_client(update, allowed)
    }

    /// Apply an update this kit made itself (from `edit_as` or its own log). Never client bytes.
    #[allow(dead_code)] // used by sessions and the store (next milestones)
    pub(crate) fn apply_trusted(&mut self, update: &[u8]) -> Result<(), DocError> {
        self.inner.apply_trusted(update)
    }

    /// Apply `edits` as participant `client`, as one change. Returns the update to broadcast
    /// and log, or `None` when nothing changes ([`Doc::edit_applied`] also says what each op
    /// did).
    pub fn edit_as(
        &mut self,
        client: ClientId,
        edits: &[Edit],
    ) -> Result<Option<Vec<u8>>, DocError> {
        Ok(self.edit_applied(client, edits)?.update)
    }

    /// [`Doc::edit_as`], with the applied stream: per edit, in order, its text hunks,
    /// or each structured op as applied (live indices and values before and after, the
    /// op's [`WriteId`], its effect). Structured ops are checked one by one in order, each
    /// against the state the previous ones left; a refused op ([`DocError::Op`]) refuses
    /// the whole change. Ops that change nothing (deleting a deleted element, restoring a
    /// live one, deleting an absent map key) are reported with [`crate::elem::Effect::None`];
    /// when every op is one and no text changes, `update` is `None`.
    pub fn edit_applied(&mut self, client: ClientId, edits: &[Edit]) -> Result<Edited, DocError> {
        Ok(self.edit_made(client, edits)?.edited)
    }

    /// [`Doc::edit_applied`], with each text hunk's first inserted clock as the engine
    /// applied it ([`crate::engine::Made`]): what the session's provenance and clock spans
    /// name the change's elements by (never predicted after the fact).
    pub(crate) fn edit_made(
        &mut self,
        client: ClientId,
        edits: &[Edit],
    ) -> Result<crate::engine::Made, DocError> {
        // every edit path's shared body (`edit_as`, `edit_applied`, the session's `edit_made`)
        timed!(EditAs);
        check_client(client)?;
        let mut text = false;
        for e in edits {
            match e {
                Edit::Text { root, hunks } => {
                    // checked by the engine: one that reads a range of a text checks each
                    // hunk's ends, not the whole text
                    self.root(root, Kind::Text)?;
                    self.inner.check_hunks(root, hunks)?;
                    text |= !hunks.is_empty();
                }
                Edit::List { root, .. } => self.root(root, Kind::MovableList)?,
                Edit::Map { root, .. } => self.root(root, Kind::Map)?,
            }
        }
        if !text && edits.iter().all(|e| matches!(e, Edit::Text { .. })) {
            return Ok(crate::engine::Made {
                edited: Edited {
                    update: None,
                    applied: Vec::new(),
                },
                firsts: vec![Vec::new(); edits.len()],
            });
        }
        self.inner.edit_as(client, edits)
    }

    /// [`Doc::edit_made`] planned on the session's `texts` (v0.24): a Yrs doc keeps no copy
    /// of its own ([`Doc::set_session_texts`]); a native doc plans on its own engine.
    pub(crate) fn edit_made_with_texts(
        &mut self,
        client: ClientId,
        edits: &[Edit],
        texts: &[(&'static str, crate::SharedText)],
    ) -> Result<crate::engine::Made, DocError> {
        if self.is_native() {
            return self.edit_made(client, edits);
        }
        // `edit_made`'s checks, then the edit planned on `texts`
        timed!(EditAs);
        check_client(client)?;
        let mut text = false;
        for e in edits {
            match e {
                Edit::Text { root, hunks } => {
                    self.root(root, Kind::Text)?;
                    // checked on the text it is planned on (a walk of the doc otherwise)
                    match texts.iter().find(|(r, _)| *r == root.as_str()) {
                        Some((_, t)) => crate::text::diff::validate(t, hunks)?,
                        None => self.inner.check_hunks(root, hunks)?,
                    }
                    text |= !hunks.is_empty();
                }
                Edit::List { root, .. } => self.root(root, Kind::MovableList)?,
                Edit::Map { root, .. } => self.root(root, Kind::Map)?,
            }
        }
        if !text && edits.iter().all(|e| matches!(e, Edit::Text { .. })) {
            return Ok(crate::engine::Made {
                edited: Edited {
                    update: None,
                    applied: Vec::new(),
                },
                firsts: vec![Vec::new(); edits.len()],
            });
        }
        match &mut self.inner {
            Engine::Yrs(y) => y.edit_as_supplied(client, edits, texts),
            #[cfg(feature = "native")]
            Engine::Native(_) => unreachable!("a native doc returned above"),
        }
    }

    /// Tests only (v0.24): the bytes of text a Yrs doc caches (0 on the native engine).
    #[cfg(test)]
    pub(crate) fn text_cache_bytes_for_tests(&self) -> usize {
        match &self.inner {
            Engine::Yrs(y) => y.text_cache_bytes_for_tests(),
            #[cfg(feature = "native")]
            Engine::Native(_) => 0,
        }
    }

    /// The session holds this doc's texts (v0.24): a Yrs doc keeps no copy of its own from
    /// now on (its reads walk the doc; its edits are planned on the session's texts). No
    /// effect on a native doc.
    pub(crate) fn set_session_texts(&mut self, on: bool) {
        match &mut self.inner {
            Engine::Yrs(y) => y.set_session_texts(on),
            #[cfg(feature = "native")]
            Engine::Native(_) => {}
        }
    }

    /// Sample one edit in `every` for the runtime check of the edit path and the engine's
    /// text cache (0: never; default [`DEFAULT_EDIT_CHECK_EVERY`]; tests use 1). A sampled
    /// edit costs a full encode and a throwaway replica, O(doc), as every edit did before
    /// v0.9.3.
    pub fn set_edit_check_every(&mut self, every: u32) {
        self.inner.set_check_every(every);
    }

    /// The runtime check's adaptive interval (v0.9.7): a sampled edit costs O(the doc's
    /// history), so past `units` of history (UTF-16 units: the sum of the state vector's
    /// clocks, every unit ever inserted) the interval grows in proportion to it, `every x
    /// history / units` edits, never fewer than `every` ([`Doc::set_edit_check_every`]). The
    /// check's amortised cost per edit stays bounded; a doc below `units` is checked one edit
    /// in `every`. 0: a fixed rate. Default [`DEFAULT_EDIT_CHECK_SCALE_UNITS`]. Both setters
    /// (the session calls them after every load) place the next sample from the doc's
    /// history alone: `every` edits away below `units`, and past it at a phase spread over
    /// the interval, so the long-run rate is one edit in the interval however often the doc
    /// is reloaded.
    pub fn set_edit_check_scale(&mut self, units: u64) {
        self.inner.set_check_scale(units);
    }

    /// The engine's position index (v0.9.7) finds a text position from a recent one (a
    /// marker) instead of walking the text from its start. One marker lookup in `every` also
    /// walks and compares (0: never; default [`DEFAULT_POSITION_CHECK_EVERY`]; tests use 1); a
    /// mismatch uses the walk, drops the text's markers and is reported.
    pub fn set_position_check_every(&mut self, every: u32) {
        self.inner.set_position_every(every);
    }

    /// The engine's position index counters since this doc was made or loaded (test-only:
    /// the soak's hit rate, v0.9.7).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn position_index_stats(&self) -> crate::differential::PositionIndexStats {
        let [lookups, marker_hits, walks, shadow_checks, mismatches, stale_markers] =
            self.yrs_only().position_stats();
        crate::differential::PositionIndexStats {
            lookups,
            marker_hits,
            walks,
            shadow_checks,
            mismatches,
            stale_markers,
        }
    }

    /// Test-only: the doc's history in UTF-16 units, the runtime check's measure of its size
    /// ([`Doc::set_edit_check_scale`]; the soak prints it, v0.9.7).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn history_units_for_tests(&self) -> u64 {
        self.yrs_only().history_units_for_tests()
    }

    /// Test-only: each text root's text read afresh from the engine (not the cache), sorted
    /// by root (the soak's diagnosis, v0.9.7).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn engine_texts_for_tests(&self) -> Vec<(&'static str, String)> {
        self.yrs_only().texts_for_tests()
    }

    /// Test-only: plant a bug in the engine's position index (until the doc is reloaded).
    #[cfg(feature = "planted-position-bugs")]
    #[doc(hidden)]
    pub fn plant_position_bug(&self, bug: crate::differential::PlantedPositionBug) {
        self.yrs_only().plant_position_bug(bug.into());
    }

    /// What the runtime check found since the last call (the session reports each).
    pub(crate) fn take_engine_checks(&mut self) -> Vec<crate::engine::EngineCheck> {
        self.inner.take_checks()
    }

    /// Whether the runtime check switched this doc to the throwaway path (until reloaded).
    pub fn edit_path_fallback(&self) -> bool {
        self.inner.on_fallback()
    }

    /// Test-only (the `differential` feature): make the engine's cached text of `root` say
    /// `text`, as a bug in the cache would.
    #[cfg(any(test, feature = "differential"))]
    pub fn corrupt_text_cache_for_tests(&mut self, root: &str, text: &str) {
        self.yrs_only_mut().corrupt_text_cache(root, text);
    }

    /// Test builds only (feature `native`): a native doc's memory takes a change its records
    /// never get ([`crate::engine::NativeDoc::rewrite_unrecorded_for_tests`]).
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn rewrite_unrecorded_for_tests(
        &mut self,
        root: &str,
        by: ClientId,
    ) -> Result<(), DocError> {
        self.inner
            .native_mut()
            .expect("a native doc")
            .rewrite_unrecorded_for_tests(root, by)
    }

    /// How many clock units `client` has inserted into this doc: a change by `client`
    /// occupies the clocks between this before it and this after it (blame's index).
    pub(crate) fn clock_of(&self, client: ClientId) -> u64 {
        self.inner.clock_of(client)
    }

    /// The largest clock the doc's engine makes ([`EngineDoc::max_clock`]): the bound on
    /// clocks the store holds for it.
    pub(crate) fn max_clock(&self) -> u64 {
        self.inner.max_clock()
    }

    /// The doc's engine units ([`crate::engine::Units`]): what its clocks count.
    pub(crate) fn units(&self) -> crate::engine::Units {
        self.inner.units()
    }

    /// Whether the doc runs on the native engine (always false without feature `native`).
    #[cfg(feature = "native")]
    pub(crate) fn is_native(&self) -> bool {
        self.inner.native().is_some()
    }

    /// Whether the doc runs on the native engine: never, without feature `native`.
    #[cfg(not(feature = "native"))]
    pub(crate) fn is_native(&self) -> bool {
        false
    }

    /// What a copy of this doc needs, taken under the session's lock: the copy itself
    /// ([`DocCopier::load`]) is made off it (blame's sampled check). A Yrs doc's copy loads
    /// its encoded state; a native doc's, its records under its own keys, by the engine's own
    /// load in the single-writer mode ([`crate::engine::NativeDoc::copier`]): no relay.
    pub(crate) fn copier(&self) -> Result<DocCopier, DocError> {
        #[cfg(feature = "native")]
        if let Some(n) = self
            .inner
            .native()
            .filter(|_| !crate::beta_plant::planted("copy-via-yrs"))
        {
            return Ok(DocCopier {
                schema: self.schema,
                from: CopyFrom::Native(Box::new(n.copier()?)),
            });
        }
        Ok(DocCopier {
            schema: self.schema,
            from: CopyFrom::Yrs(self.encode_state()?),
        })
    }

    /// A new, empty doc on the native engine under `keys`, whose engine records stay in memory
    /// until the host writes them with the doc ([`Doc::native_first_records`], then
    /// [`Doc::bind_native_store`]): the native import's one transaction. Text roots only
    /// ([`DocError::RootKindNotNative`]). Returns the doc and the position its first cut stands
    /// for.
    #[cfg(feature = "native")]
    pub(crate) fn new_native_detached(
        schema: Schema,
        keys: crate::NativeKeys,
    ) -> Result<(Self, u64), DocError> {
        check_schema(&schema)?;
        let EngineChoice::Native {
            digest_key,
            store_secret,
        } = EngineChoice::from(keys)
        else {
            unreachable!("native keys choose the native engine")
        };
        crate::engine::native_roots(&schema)?;
        let (d, base) = crate::engine::NativeDoc::new_detached(&schema, digest_key, store_secret)?;
        Ok((
            Self {
                inner: Engine::Native(d),
                schema,
            },
            base,
        ))
    }

    /// Whether a live instance other than this doc's holds it open in its store (a native doc
    /// a store holds; `false` otherwise): an engine switch waits for it.
    #[cfg(feature = "native")]
    pub(crate) fn native_open_elsewhere(&self) -> bool {
        self.inner.native().is_some_and(|d| d.open_elsewhere())
    }

    /// The native adapter's own view of this doc (`None` on Yrs).
    #[cfg(feature = "native")]
    fn native_doc(&self) -> Result<&crate::engine::NativeDoc, DocError> {
        self.inner
            .native()
            .ok_or_else(|| DocError::Malformed("a Yrs doc has no engine records".into()))
    }

    #[cfg(feature = "native")]
    fn native_doc_mut(&mut self) -> Result<&mut crate::engine::NativeDoc, DocError> {
        self.inner
            .native_mut()
            .ok_or_else(|| DocError::Malformed("a Yrs doc has no engine records".into()))
    }

    /// A doc made by [`Doc::new_native_detached`]: every record it holds, in order, for the
    /// host's first write of them.
    #[cfg(feature = "native")]
    pub(crate) fn native_first_records(&self) -> Result<Vec<Vec<u8>>, DocError> {
        Ok(self.native_doc()?.first_records())
    }

    /// How many of [`Doc::native_first_records`], from the first, are the doc's cut.
    #[cfg(feature = "native")]
    pub(crate) fn native_first_cut(&self) -> Result<usize, DocError> {
        Ok(self.native_doc()?.first_cut())
    }

    /// Cut a doc whose engine records are in memory again, after the changes it took: its
    /// records become the cut alone (a checkpoint of its text), as a new stored native doc's
    /// first generation is. Returns the position the cut stands for. Switching a doc's engine
    /// ends its native target so.
    #[cfg(feature = "native")]
    pub(crate) fn native_recut_detached(&mut self) -> Result<u64, DocError> {
        self.native_doc_mut()?.recut_detached()
    }

    /// A new, empty native doc on this native doc's schema and under its keys, its records in
    /// memory ([`Doc::new_native_detached`]), with the position its cut stands for.
    #[cfg(feature = "native")]
    pub(crate) fn native_detached_like(&self) -> Result<(Doc, u64), DocError> {
        let (d, base) = self.native_doc()?.keyed().new_detached()?;
        Ok((
            Doc {
                inner: Engine::Native(d),
                schema: self.schema,
            },
            base,
        ))
    }

    /// A native doc from its engine records in memory (record 0 its header), under `keys`:
    /// the engine's own record load of them, with nothing read from or written to a store
    /// (the old copy a switch parked, as a revert decodes it). `writer` is the encoded writer's
    /// config they were written under, `base` the position their cut stands for and `cut` how
    /// many of them are the cut.
    #[cfg(feature = "native")]
    #[cfg_attr(not(test), allow(dead_code))] // a revert's decode of the parked copy calls it
    pub(crate) fn native_from_records(
        schema: Schema,
        keys: crate::NativeKeys,
        records: &[Vec<u8>],
        writer: &[u8],
        base: u64,
        cut: usize,
    ) -> Result<Self, DocError> {
        check_schema(&schema)?;
        crate::engine::native_roots(&schema)?;
        let EngineChoice::Native {
            digest_key,
            store_secret,
        } = EngineChoice::from(keys)
        else {
            unreachable!("native keys choose the native engine")
        };
        let d = crate::engine::NativeDoc::load_detached(
            &schema,
            digest_key,
            store_secret,
            records,
            writer,
            base,
            cut,
        )?;
        Ok(Self {
            inner: Engine::Native(d),
            schema,
        })
    }

    /// [`Doc::native_from_records`] under this native doc's own keys: a decode of exactly the
    /// records it is about to have written.
    #[cfg(feature = "native")]
    pub(crate) fn native_from_records_like(
        &self,
        records: &[Vec<u8>],
        writer: &[u8],
        base: u64,
        cut: usize,
    ) -> Result<Self, DocError> {
        let d = self
            .native_doc()?
            .keyed()
            .load_records(records, writer, base, cut)?;
        Ok(Self {
            inner: Engine::Native(d),
            schema: self.schema,
        })
    }

    /// The key the doc's generation row is sealed with in its store: what a commit of its
    /// records passes the store.
    #[cfg(feature = "native")]
    pub(crate) fn native_gens_key(&self) -> Result<crate::store::GensKey, DocError> {
        Ok(self.native_doc()?.gens_key())
    }

    /// The engine config the doc's records are written under, encoded for the store.
    #[cfg(feature = "native")]
    pub(crate) fn native_writer_config(&self) -> Result<Vec<u8>, DocError> {
        Ok(self.native_doc()?.writer_config())
    }

    /// The doc's changes in total: the apply position of the last change it took.
    #[cfg(feature = "native")]
    pub(crate) fn native_changes(&self) -> Result<u64, DocError> {
        Ok(self.native_doc()?.changes())
    }

    /// The host wrote the doc's first records as doc `id`'s generation `gen`: the doc reads
    /// them from the store from now on.
    #[cfg(feature = "native")]
    pub(crate) fn bind_native_store(
        &mut self,
        store: std::sync::Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        gen: crate::store::NativeGen,
    ) -> Result<(), DocError> {
        self.native_doc_mut()?.bind_store(store, id, gen);
        Ok(())
    }

    /// The engine records the host's next commit writes, with each one's change position
    /// (`None`: no change of its own), in order ([`crate::store::DocStore::commit_native_changes_with`]).
    #[cfg(feature = "native")]
    pub(crate) fn native_pending(&self) -> Result<NativePending, DocError> {
        let d = self.native_doc()?;
        Ok((d.pending_records(), d.pending_positions()))
    }

    /// The generation a native doc last saw its store hold: what its pending records are made
    /// on, the host's commit of them names it as expected.
    #[cfg(feature = "native")]
    pub(crate) fn native_stored_gen(&self) -> Result<crate::store::NativeGen, DocError> {
        self.native_doc()?
            .stored_gen()
            .ok_or_else(|| DocError::Malformed("a native doc no store holds".into()))
    }

    /// The host's commit wrote the pending records: the store now holds generation `gen`.
    #[cfg(feature = "native")]
    pub(crate) fn native_committed(
        &mut self,
        gen: crate::store::NativeGen,
    ) -> Result<(), DocError> {
        self.native_doc_mut()?.committed(gen)
    }

    /// Whether a native doc is due a cut, and why, with its changes since its last cut
    /// (the adapter's due check: O(1), it cuts nothing); `None` on Yrs and when nothing is due.
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_due(&self) -> Option<(crate::session::CutDue, u64)> {
        let d = self.inner.native()?;
        d.due_for_cut().map(|due| (due, d.changes_since_cut()))
    }

    /// A native doc's changes since its last cut (0 on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_changes_since_cut(&self) -> u64 {
        self.inner
            .native()
            .map_or(0, crate::engine::NativeDoc::changes_since_cut)
    }

    /// The cut queue's job on a native doc (the adapter's idle cut): a cut when there is a change
    /// since its last one, the generation its store then holds; `None` when there is none.
    #[cfg(feature = "native")]
    pub(crate) fn native_cut(
        &mut self,
    ) -> Result<Option<crate::store::NativeGen>, crate::engine::CutError> {
        self.native_doc_mut()?.cut_at_idle()
    }

    /// A clean unload's cut of a native doc (the adapter's unload cut), as [`Doc::native_cut`].
    #[cfg(feature = "native")]
    pub(crate) fn native_unload_cut(
        &mut self,
    ) -> Result<Option<crate::store::NativeGen>, crate::engine::CutError> {
        self.native_doc_mut()?.cut_on_unload()
    }

    /// The generation a native doc's store holds for it, as the doc reads it (`None` on Yrs or
    /// a doc no store holds).
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn native_gen(&self) -> Option<crate::store::NativeGen> {
        self.inner.native()?.stored_gen()
    }

    /// The engine's heap figure for a native doc (`Meter::heap_bytes`; `None` on Yrs).
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn native_heap_bytes(&self) -> Option<u64> {
        self.inner
            .native()
            .map(crate::engine::NativeDoc::heap_bytes)
    }

    /// The codec limits a native doc's records are written under (`None` on Yrs): the engine's
    /// defaults for every doc the kit makes (it never changes them).
    #[cfg(feature = "native")]
    pub(crate) fn native_limits(&self) -> Option<kessel_crdt::codec::Limits> {
        self.inner.native().map(crate::engine::NativeDoc::limits)
    }

    /// Erase every deleted element of a native doc's text, as `by` (a session's purge,
    /// the adapter's purge of the deleted text): `false` when nothing is deleted.
    #[cfg(feature = "native")]
    pub(crate) fn native_purge_deleted(&mut self, by: ClientId) -> Result<bool, DocError> {
        self.native_doc_mut()?.erase_deleted(by)
    }

    /// The content bytes a native doc holds, live and deleted (the engine's `doc_bytes`).
    #[cfg(feature = "native")]
    pub(crate) fn native_doc_bytes(&self) -> Result<u64, DocError> {
        Ok(self.native_doc()?.doc_bytes())
    }

    /// A native doc's engine adapter (its pending purge, for the host's commit).
    #[cfg(feature = "native")]
    pub(crate) fn native_engine(&self) -> Result<&crate::engine::NativeDoc, DocError> {
        self.native_doc()
    }

    /// Give a native doc the host's cut cadence (`Config::native_cut_cadence`); nothing on Yrs.
    #[cfg(feature = "native")]
    pub(crate) fn set_native_cut_cadence(&mut self, c: crate::session::CutCadence) {
        // the plant: the doc keeps the cadence it was made with, not the host's
        if crate::beta_plant::planted("cadence-not-taken") {
            return;
        }
        if let Some(d) = self.inner.native_mut() {
            d.set_cut_cadence(c);
        }
    }

    /// Test builds only: a native doc's cut cadence; `None` on Yrs.
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn native_cut_cadence(&self) -> Option<crate::session::CutCadence> {
        self.inner
            .native()
            .map(crate::engine::NativeDoc::cut_cadence)
    }

    /// How the doc's engine numbers what a change inserts ([`crate::engine::IdOrder`]): the
    /// prediction undo's planner uses before anything is applied.
    pub(crate) fn id_order(&self) -> crate::engine::IdOrder {
        self.inner.id_order()
    }

    /// Whether this doc and `other` have the same state vector (the same inserts; deletes
    /// aren't in it). O(clients). The disk replica's marker (v0.9.4).
    pub(crate) fn same_state_vector(&self, other: &Doc) -> bool {
        self.inner.same_state_vector(&other.inner)
    }

    /// Whether this doc and `other` hold the same content: the same inserts (state
    /// vectors), the same deletions (delete sets) and the same texts, whatever their block
    /// layouts. Two docs given the same changes may split equal content into blocks
    /// differently, so they can encode differently: compare docs with this, not with their
    /// encodings. O(doc). (v0.9.7)
    pub fn same_content(&self, other: &Doc) -> bool {
        self.inner.same_content(&other.inner)
    }

    /// Whether this doc holds updates it couldn't integrate (missing dependencies) or is
    /// poisoned: the no-pending check (v0.9.5). O(1).
    pub(crate) fn unresolved(&self) -> bool {
        self.inner.unresolved()
    }

    /// Text root `root`'s live text as runs of the client (and clocks) that inserted it, in
    /// order, covering the text exactly. **O(doc) per call** (a throwaway replica); leaves
    /// this doc as it was. Fails on a poisoned doc.
    pub(crate) fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        self.root(root, Kind::Text)?;
        self.inner.blame_runs(root)
    }

    /// The state vector as sorted `(client, clock)` pairs. The kit's unit tests only.
    #[cfg(test)]
    pub(crate) fn clocks_for_tests(&self) -> Vec<(ClientId, u32)> {
        self.yrs_only().snapshot_for_tests().1
    }

    /// Deliver everything `from` has that this doc lacks: two of this kit's docs in one
    /// process, kit-made bytes only (the concurrency tests' merge). Unit tests only.
    #[cfg(test)]
    pub(crate) fn merge_from(&mut self, from: &Doc) -> Result<(), DocError> {
        self.inner.catch_up_from(&from.inner)
    }

    /// Test builds only: a doc on `inner` as it is (the rows of list and map roots on the native
    /// engine: a native doc under the structured root rule, which no real open makes).
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn on_engine_for_tests(schema: Schema, inner: Engine) -> Self {
        Self { inner, schema }
    }

    /// The native doc this doc is (feature `native`), `None` on Yrs.
    #[cfg(feature = "native")]
    // called by the replica side's rows today; the session's native wiring (with the sync
    // daemon) calls it
    #[allow(dead_code)]
    pub(crate) fn native(&self) -> Option<&crate::engine::NativeDoc> {
        self.inner.native()
    }

    #[cfg(test)]
    pub(crate) fn engine(&self) -> &crate::engine::YrsDoc {
        self.yrs_only()
    }

    /// Deliver everything `from` has that this doc lacks. Both docs are this kit's, in one
    /// process: the diff is encoded against this doc's own state vector and applied as
    /// trusted bytes. Test-only ([`crate::conformance::replica`]).
    #[cfg(feature = "conformance")]
    pub(crate) fn sync_from_local(&mut self, from: &Doc) -> Result<(), DocError> {
        self.inner.catch_up_from(&from.inner)
    }

    /// The state vector as sorted `(client, clock)` pairs (the native engine: its version
    /// vector, each agent's next seq). Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn state_clocks(&self) -> Vec<(ClientId, u64)> {
        #[cfg(feature = "native")]
        if let Some(n) = self.inner.native() {
            return n.state_clocks();
        }
        self.yrs_only()
            .state_clocks()
            .into_iter()
            .map(|(c, k)| (c, u64::from(k)))
            .collect()
    }

    /// What this doc has past `clocks`, a state it has seen. Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn events_since(&self, clocks: &[(ClientId, u64)]) -> Result<Vec<u8>, DocError> {
        #[cfg(feature = "native")]
        if self.inner.native().is_some() {
            return Err(DocError::NativeOneReplica);
        }
        let mut c32 = Vec::with_capacity(clocks.len());
        for &(c, k) in clocks {
            let k = u32::try_from(k)
                .map_err(|_| DocError::Malformed(format!("a Yrs clock past u32: {k}")))?;
            c32.push((c, k));
        }
        self.yrs_only().events_since(&c32)
    }

    /// Deliver an update another of this kit's docs made in this process, refusing one that
    /// skips ahead of a client's history. Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn deliver_local(&mut self, update: &[u8]) -> Result<(), DocError> {
        #[cfg(feature = "native")]
        if self.inner.native().is_some() {
            return Err(DocError::NativeOneReplica);
        }
        self.yrs_only_mut().deliver_local(update)
    }

    /// This doc loaded from what it keeps at rest: on Yrs its encoded state; on the native
    /// engine its records, with its digest key (the engine's own load). Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn reloaded(&self) -> Result<Doc, DocError> {
        #[cfg(feature = "native")]
        if let Some(n) = self.inner.native() {
            return Ok(Doc {
                schema: self.schema,
                inner: crate::engine::Engine::Native(n.reload()?),
            });
        }
        Doc::load(self.schema, &self.encode_state()?)
    }

    /// Hardening (test-only): the next apply after a passed check on a native doc errs after
    /// the engine applied it. `false` on a doc on Yrs (no such hook there).
    #[cfg(feature = "conformance")]
    pub(crate) fn fail_next_apply(&mut self) -> bool {
        #[cfg(feature = "native")]
        if let Some(n) = self.inner.native_mut() {
            n.fail_next_apply();
            return true;
        }
        false
    }

    /// How many times a native doc's replica was reopened after an apply error (test-only);
    /// `None` on Yrs.
    #[cfg(feature = "conformance")]
    pub(crate) fn reopens(&self) -> Option<u32> {
        #[cfg(feature = "native")]
        if let Some(n) = self.inner.native() {
            return Some(n.reopens());
        }
        None
    }

    /// How many runs the current places of `keys` form in list root `root` (adjacent slots,
    /// consecutive engine IDs); `None` when a key was never inserted. Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn slot_runs(&self, root: &str, keys: &[Key]) -> Result<Option<usize>, DocError> {
        self.root(root, Kind::MovableList)?;
        self.yrs_only().slot_runs(root, keys)
    }

    /// A relative position at byte offset `at` of text root `root`, stuck to the character
    /// after it (`right`) or before it. `None` when there is no character on that side.
    /// Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn sticky(
        &self,
        root: &str,
        at: usize,
        right: bool,
    ) -> Result<Option<crate::engine::Sticky>, DocError> {
        let text = self.text(root)?;
        if at > text.len() || !text.is_char_boundary(at) {
            return Ok(None);
        }
        let at16 = text[..at].encode_utf16().count() as u32;
        Ok(self.yrs_only().sticky(root, at16, right))
    }

    /// Where `pos` is now, as a byte offset of text root `root`. Test-only.
    #[cfg(feature = "conformance")]
    pub(crate) fn resolve_sticky(
        &self,
        root: &str,
        pos: &crate::engine::Sticky,
    ) -> Result<Option<usize>, DocError> {
        let text = self.text(root)?;
        let Some(at16) = self.yrs_only().resolve_sticky(pos) else {
            return Ok(None);
        };
        let (mut n16, mut byte) = (0u32, 0usize);
        for ch in text.chars() {
            if n16 >= at16 {
                break;
            }
            n16 += ch.len_utf16() as u32;
            byte += ch.len_utf8();
        }
        // an offset inside a surrogate pair, or past the end, is not a position of the text
        Ok((n16 == at16).then_some(byte))
    }

    /// On the native engine: a relative position at byte offset `at` of text root `root`
    /// (the engine's own), stuck to the character after it (`right`) or before it. `None`
    /// when `at` isn't a character boundary or there is no character on that side.
    /// Test-only.
    #[cfg(all(feature = "conformance", feature = "native"))]
    pub(crate) fn native_rel_pos(
        &self,
        root: &str,
        at: usize,
        right: bool,
    ) -> Result<Option<kessel_crdt::text::RelPos>, DocError> {
        let text = self.text(root)?;
        if at > text.len() || !text.is_char_boundary(at) {
            return Ok(None);
        }
        self.native_doc()?.rel_pos(root, at, right)
    }

    /// On the native engine: where `pos` is now, as a byte offset of text root `root`.
    /// Test-only.
    #[cfg(all(feature = "conformance", feature = "native"))]
    pub(crate) fn native_resolve(
        &self,
        root: &str,
        pos: &kessel_crdt::text::RelPos,
    ) -> Result<Option<usize>, DocError> {
        self.native_doc()?.resolve_rel(root, pos)
    }

    /// On the native engine: purge byte range `range` of text root `root`'s live text as
    /// `by`: the engine's purge of the span's element IDs (the deleted elements strictly
    /// inside it included), one change and one record, its record rewrites applied to the
    /// doc's in-memory records at once. Test-only.
    #[cfg(all(feature = "conformance", feature = "native"))]
    pub(crate) fn native_purge_span(
        &mut self,
        by: ClientId,
        root: &str,
        range: std::ops::Range<usize>,
    ) -> Result<(), DocError> {
        self.native_doc_mut()?.purge(by, &[(root, range)])
    }

    /// On the native engine: everything the doc keeps at rest (every record, then its
    /// encoded state), for a byte scan. Test-only.
    #[cfg(all(feature = "conformance", feature = "native"))]
    pub(crate) fn native_kept(&self) -> Result<Vec<Vec<u8>>, DocError> {
        self.native_doc()?.kept_bytes()
    }

    /// Replace a text root with `new` as participant `client`, through a minimal diff that
    /// pairs lines first ([`crate::text::lines::edit_hunks`], v0.9.8, as the session's edits
    /// do): a line deleted or inserted next to a line with the same start is that line, so
    /// the neighbour keeps its own elements. One text applied to the text it replaces: there
    /// is no other side and nothing merges.
    pub fn replace_text_as(
        &mut self,
        client: ClientId,
        root: &str,
        new: &str,
    ) -> Result<Option<Vec<u8>>, DocError> {
        let hunks = crate::text::lines::edit_hunks(&self.text(root)?, new);
        self.edit_as(
            client,
            &[Edit::Text {
                root: root.to_owned(),
                hunks,
            }],
        )
    }
}

#[cfg(test)]
thread_local! {
    /// The Yrs updates [`Doc::from_store`] has replayed on this thread (the store rows'
    /// replay counter).
    pub(crate) static YRS_REPLAYS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::diff;

    const ONE_TEXT: Schema = Schema {
        name: "t",
        roots: &[("source", Kind::Text)],
    };
    const TWO_TEXT: Schema = Schema {
        name: "t2",
        roots: &[("body", Kind::Text), ("notes", Kind::Text)],
    };

    #[test]
    fn unimplemented_primitives_are_refused_loudly() {
        const S: Schema = Schema {
            name: "x",
            roots: &[("t", Kind::Text), ("tree", Kind::Tree)],
        };
        assert!(matches!(
            Doc::new(S),
            Err(DocError::Unsupported(Kind::Tree))
        ));
    }

    #[test]
    fn roots_are_checked() {
        let mut d = Doc::new(ONE_TEXT).unwrap();
        assert!(matches!(d.text("nope"), Err(DocError::NoRoot { .. })));
        assert!(matches!(
            d.replace_text_as(5, "nope", "x"),
            Err(DocError::NoRoot { .. })
        ));
    }

    #[test]
    fn several_roots_in_one_change() {
        let mut d = Doc::new(TWO_TEXT).unwrap();
        d.edit_as(
            7,
            &[
                Edit::Text {
                    root: "body".into(),
                    hunks: diff::hunks("", "# Body\n"),
                },
                Edit::Text {
                    root: "notes".into(),
                    hunks: diff::hunks("", "n1\n"),
                },
            ],
        )
        .unwrap()
        .unwrap();
        assert_eq!(d.text("body").unwrap(), "# Body\n");
        assert_eq!(d.text("notes").unwrap(), "n1\n");
        let l = Doc::load(TWO_TEXT, &d.encode_state().unwrap()).unwrap();
        assert_eq!(l.text("notes").unwrap(), "n1\n");
    }

    /// `replace_text_as` pairs lines first (v0.9.8): deleting `seed:2` keeps every element of
    /// `seed:1` and `seed:3` (a character diff deleted `2\nseed:` and left `seed:3` built from
    /// the deleted line's `seed:`), and a line inserted before `seed:3` is whole, at its start.
    #[test]
    fn replace_text_pairs_lines_first() {
        let run = |bytes, client, clock| BlameRun {
            bytes,
            client,
            clock,
        };
        let mut d = Doc::new(ONE_TEXT).unwrap();
        d.replace_text_as(7, "source", "seed:1\nseed:2\nseed:3\n")
            .unwrap();
        d.replace_text_as(8, "source", "seed:1\nseed:3\n").unwrap();
        assert_eq!(
            d.blame_runs("source").unwrap(),
            vec![run(7, 7, 0), run(7, 7, 14)]
        );
        d.replace_text_as(9, "source", "seed:1\nseed:9\nseed:3\n")
            .unwrap();
        assert_eq!(
            d.blame_runs("source").unwrap(),
            vec![run(7, 7, 0), run(7, 9, 0), run(7, 7, 14)]
        );
    }

    #[test]
    fn invalid_hunks_change_nothing() {
        let mut d = Doc::new(ONE_TEXT).unwrap();
        d.replace_text_as(7, "source", "héllo").unwrap();
        let bad = Edit::Text {
            root: "source".into(),
            hunks: vec![Hunk {
                start: 2,
                end: 2,
                insert: "x".into(),
            }],
        };
        assert!(matches!(d.edit_as(7, &[bad]), Err(DocError::Hunk(_))));
        assert_eq!(d.text("source").unwrap(), "héllo");
    }
}
