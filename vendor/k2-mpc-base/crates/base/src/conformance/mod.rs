//! Primitive conformance: the kit's merge semantics, as rules every engine must pass.
//!
//! The rules live in the separate, never-published crate `k2-mpc-conformance`
//! (`crates/conformance`), generic over engines: the same rules run on this crate's
//! [`crate::Doc`] (Yrs) and on the reference model `kessel-crdt-model`. Where an engine can't meet
//! a rule, the deviation is in **that engine's** list with its reason, and the rule asserts
//! the deviation **still happens**: fixing it (or swapping the engine) makes the test fail
//! until the entry is removed. A new engine must have an empty list.
//!
//! This module keeps what belongs to this crate's engine:
//! - [`KNOWN_DEVIATIONS`], the list for [`crate::Doc`];
//! - with the off-by-default `conformance` feature, `replica` (no link: the module exists only
//!   with that feature): the two hooks the suite
//!   needs to drive several replicas of a [`crate::Doc`] in one process. No host enables it.
//!
//! Rules that need this crate's own machinery (wire bytes, `untrusted-wire`, the store,
//! sessions) stay in this crate's tests.

/// (rule id, why [`crate::Doc`]'s engine deviates). Empty for a conforming engine.
///
/// Fifteen entries today. Text: the two YATA orders, three delivery rules, `core.authorship`
/// and `core.steady_plain`. (`prov.record` left the list: the change record names the author's
/// kind, `ChangeInfo::author_kind`; this release reads and keeps it and records it from the
/// next, so the rule awaits on the kit, and its strict check runs on a test config with the
/// recording on.)
/// Structured kinds (CSV seam design §5.3): concurrent register writes ordered by client ID
/// (`mlist.move_lww`, `map.lww`, `table.cell_lww`), a set surviving a concurrent delete
/// (`map.delete_vs_set`), overwrite stubs (`map.steady_bounded`), YATA's order of list slots
/// (`mlist.yata_separating_case`), a dropped key the list forgets (`mlist.drop_key_retired`: the
/// kit's minters keep it from coming back), and no write identity for a merged removal
/// (`stream.merged_writes`). None of the structured ones reaches production on the interim:
/// a structured doc has no CRDT path there (every change is the kit's, applied by key in
/// daemon order), so they show only in this suite. An earlier entry, `text.no_interleave_backward_multi`, was wrong: its expectation (three
/// contiguous runs) is unsatisfiable for any engine meeting the strong list spec on that
/// script, and Yrs, Yjs, Diamond Types and Loro all give the same order (cross-checked
/// 2026-10-27). The real Yrs-vs-FugueMax separating case is `text.yata_separating_case`.
pub const KNOWN_DEVIATIONS: &[(&str, &str)] = &[
    (
        "text.yata_separating_case",
        "yrs (YATA) orders the separating script [pfae], splitting one writer's run `fe`; \
     FugueMax gives [apfe]. Wire-format bound: fixed only by a FugueMax-class engine.",
    ),
    (
        "text.yata_paper_a19",
        "yrs (YATA) orders the Fugue paper's A.1.9 example `axb` (as the paper reports for \
         Yjs); FugueMax gives `xab`. Wire-format bound.",
    ),
    (
        "core.causal",
        "the kit checks an update's dependencies per client (each client's clocks must \
         continue the doc's), which refuses a skipped own predecessor with MissingDeps; an \
         event whose parent is another client's event the doc lacks passes that check, yrs \
         holds it as pending, and the kit then poisons the doc (Pending: reload from the \
         store) instead of refusing it with nothing changed. The native engine checks every \
         parent.",
    ),
    (
        "core.refused_no_trace",
        "Hardening; pinned on Yrs. A host calling Doc::apply_client_update directly must reload \
         on Pending; a session does it itself.",
    ),
    (
        "core.no_equivocation",
        "Pinned on Yrs. The native engine conforms.",
    ),
    (
        "core.authorship",
        "Hardening; pinned on Yrs. The native engine conforms.",
    ),
    (
        "core.steady_plain",
        "Pinned on Yrs: the budget is the native engine's target.",
    ),
    (
        "mlist.move_lww",
        "a move writes the element's position register, a yrs map entry, and yrs orders \
         concurrent writes of one map entry by client ID (YATA's tie-break), not by \
         (lamport, agent): a move made after more of its writer's own changes can lose. \
         Wire-format bound.",
    ),
    (
        "mlist.yata_separating_case",
        "the list's slots are a yrs array, so YATA orders them: the separating script gives \
         [lb p f a e rb], splitting one writer's run `f e`; FugueMax gives [lb a p f e rb] \
         (as text.yata_separating_case). Wire-format bound.",
    ),
    (
        "mlist.drop_key_retired",
        "the list forgets a dropped key (its registers leave the doc), so an insert of it in \
         a later change is accepted as a new element; only the dropping change itself refuses \
         it (key_exists). The kit's minters keep a dropped key from coming back: a table's \
         counters, the retired marks of tagged keys, and a version restore or an outside save \
         re-keying what the live doc dropped. The native engine keeps the dropped key and \
         refuses it.",
    ),
    (
        "map.lww",
        "yrs orders concurrent sets of one map key by client ID (YATA's tie-break), not by \
         (lamport, agent). Wire-format bound.",
    ),
    (
        "map.delete_vs_set",
        "a yrs map delete removes only the entry it saw, so a concurrent set always survives \
         it, whatever (lamport, agent) say. (A list element's delete is a set of its delete \
         flag, and wins.)",
    ),
    (
        "map.steady_bounded",
        "each overwrite of a map key leaves a content-free item stub (content is \
         garbage-collected), in the live doc and in a doc loaded from its state \
         (the stored v2 state compresses a regular run of them). Bounded on the interim by \
         the CSV caps.",
    ),
    (
        "table.cell_lww",
        "cells are a kit Map, so concurrent sets of one cell are ordered by client ID \
         (map.lww).",
    ),
    (
        "stream.merged_writes",
        "a merged update's stream (`Doc::applied_since`, a keyed diff) names each write by \
         the facet's winner; on yrs a restore removes the delete flag and a map delete \
         removes the entry, and yrs keeps no identity for a removal, so those two ops carry \
         no write (`None`), as `winner(Existence)` of a live element is `None`. The native \
         engine reports every merged op's event ID.",
    ),
];

/// Test-only hooks for driving several replicas of a [`crate::Doc`] in one process
/// (feature `conformance`, off by default). Not part of the kit's API for hosts.
///
/// Every byte these hooks decode was made by one of this kit's docs in the same process
/// ([`replica::sync`], [`replica::events_since`]); nothing from outside is decoded, and
/// `untrusted-wire` is not needed.
#[cfg(feature = "conformance")]
pub mod replica {
    use crate::{ClientId, Doc, DocError, Key};

    /// A relative position in a text root, from [`anchor`]: valid on every replica of the
    /// doc. Opaque.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Anchor(At);

    /// The engine's own relative position.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum At {
        Yrs(crate::engine::Sticky),
        #[cfg(feature = "native")]
        Native(kessel_crdt::text::RelPos),
    }

    /// Which character an [`Anchor`] follows.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Stick {
        /// The character before the offset: the anchor stays just after it.
        Left,
        /// The character after the offset: the anchor stays just before it.
        Right,
    }

    /// Everything `doc` has past `version` (a state `doc` has seen, as from [`state`]), as
    /// one update: the inserts past each client's clock, plus every delete `doc` knows.
    pub fn events_since(doc: &Doc, version: &[(ClientId, u64)]) -> Result<Vec<u8>, DocError> {
        doc.events_since(version)
    }

    /// Deliver an update from [`events_since`], or a change's own update (`Doc::edit_as`),
    /// made by another of this kit's docs in this process. An update that skips ahead of a
    /// client's history is refused with [`DocError::MissingDeps`] and changes nothing;
    /// otherwise it is applied, and anything already known in it is skipped.
    pub fn deliver(doc: &mut Doc, update: &[u8]) -> Result<(), DocError> {
        doc.deliver_local(update)
    }

    /// Text root `root`'s live text as runs `(bytes, client, clock)`: the client that
    /// inserted each run and the clock of its first character (in the engine's units:
    /// UTF-16 code units on Yrs), in order, covering the text exactly (what the kit's blame
    /// reads).
    pub fn blame(doc: &Doc, root: &str) -> Result<Vec<(usize, ClientId, u64)>, DocError> {
        Ok(doc
            .blame_runs(root)?
            .into_iter()
            .map(|r| (r.bytes, r.client, r.clock))
            .collect())
    }

    /// A relative position at byte offset `at` of text root `root`, following the
    /// character on side `stick` of it. `None` when `at` isn't a character boundary of the
    /// text or there is no character on that side to follow.
    pub fn anchor(
        doc: &Doc,
        root: &str,
        at: usize,
        stick: Stick,
    ) -> Result<Option<Anchor>, DocError> {
        #[cfg(feature = "native")]
        if doc.is_native() {
            return Ok(doc
                .native_rel_pos(root, at, stick == Stick::Right)?
                .map(|p| Anchor(At::Native(p))));
        }
        Ok(doc
            .sticky(root, at, stick == Stick::Right)?
            .map(|s| Anchor(At::Yrs(s))))
    }

    /// Where `anchor` is now in text root `root`, as a byte offset. A deleted character's
    /// anchor resolves to the gap where it was. An anchor made on a doc on another engine is
    /// refused (`DocError::Malformed`).
    pub fn resolve(doc: &Doc, root: &str, anchor: &Anchor) -> Result<Option<usize>, DocError> {
        let other = || {
            Err(DocError::Malformed(
                "an anchor made on a doc on another engine".into(),
            ))
        };
        #[cfg(feature = "native")]
        if let At::Native(p) = &anchor.0 {
            return if doc.is_native() {
                doc.native_resolve(root, p)
            } else {
                other()
            };
        }
        match &anchor.0 {
            At::Yrs(s) if !doc.is_native() => doc.resolve_sticky(root, s),
            _ => other(),
        }
    }

    /// On the native engine: purge byte range `range` of text root `root`'s live text as
    /// client `by`, by the element IDs the span covers (the deleted elements strictly inside
    /// it included): the engine's purge, one change and one record, which deletes what is live
    /// of the span and erases its content from every record the doc keeps. A refusal is the
    /// engine's, typed, and changes nothing. A doc on Yrs is refused (`DocError::Malformed`):
    /// the kit's purge there is a session's.
    #[cfg(feature = "native")]
    pub fn purge_span(
        doc: &mut Doc,
        by: ClientId,
        root: &str,
        range: std::ops::Range<usize>,
    ) -> Result<(), DocError> {
        doc.native_purge_span(by, root, range)
    }

    /// On the native engine: everything the doc keeps at rest, for a byte scan: every record
    /// it holds, then its encoded state. A doc on Yrs is refused (`DocError::Malformed`).
    #[cfg(feature = "native")]
    pub fn kept(doc: &Doc) -> Result<Vec<Vec<u8>>, DocError> {
        doc.native_kept()
    }

    /// Deliver everything `from` has that `to` lacks. Both docs are this kit's: the diff is
    /// encoded against `to`'s own state vector and applied as trusted bytes (no
    /// `untrusted-wire` needed, nothing from outside is decoded).
    pub fn sync(from: &Doc, to: &mut Doc) -> Result<(), DocError> {
        to.sync_from_local(from)
    }

    /// Check an update from [`events_since`] (made by another of this kit's docs in this
    /// process) as if it came from a connection that owns client `allowed`, without applying
    /// it: the kit's own client check, the same code as `Doc::check_client_update` (which
    /// exists only with `untrusted-wire`), not a copy of it. New content only from
    /// `allowed` ([`DocError::ForeignClient`] otherwise); `inserts_from` lists the clients
    /// with new content. For `core.authorship`; nothing from outside is decoded.
    pub fn check_from(
        doc: &Doc,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<crate::UpdateInfo, DocError> {
        doc.client_checked(update, allowed)
    }

    /// [`check_from`], then apply: the same code as `Doc::apply_client_update`. Nothing is
    /// applied unless every check passed.
    pub fn deliver_from(
        doc: &mut Doc,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<crate::UpdateInfo, DocError> {
        doc.client_applied(update, allowed)
    }

    /// What `doc` has, as sorted `(client, clock)` pairs: equal on replicas that hold the
    /// same inserts (the native engine: the same events, deletes included). Comparable
    /// across replicas of one engine only.
    pub fn state(doc: &Doc) -> Vec<(ClientId, u64)> {
        doc.state_clocks()
    }

    /// `doc` loaded from what it keeps at rest (a steady state, `core.steady_plain`): on Yrs
    /// its encoded state, on the native engine its records.
    pub fn reloaded(doc: &Doc) -> Result<Doc, DocError> {
        doc.reloaded()
    }

    /// Hardening (test-only): on a doc on the native engine, the next apply after a passed
    /// check (a delivery, a client's update) errs after the engine applied it, as an engine
    /// error would: the doc must drop its replica and reopen it from its records, with
    /// nothing of that apply left. `false` on a doc on Yrs (no such hook there).
    pub fn fail_next_apply(doc: &mut Doc) -> bool {
        doc.fail_next_apply()
    }

    /// How many times a native doc's replica was reopened after an apply error; `None` on
    /// Yrs.
    pub fn reopens(doc: &Doc) -> Option<u32> {
        doc.reopens()
    }

    /// How many runs of the engine's ID index the current places of `keys` (in this order)
    /// take in MovableList root `root`: 1 when they are adjacent slots with consecutive
    /// engine IDs (a forward chain, `elem::chain` / `elem::reorder`). `None` when a key was
    /// never inserted.
    pub fn slot_runs(doc: &Doc, root: &str, keys: &[Key]) -> Result<Option<usize>, DocError> {
        doc.slot_runs(root, keys)
    }
}

/// Test-only hooks for a native doc kept in the kit's store (features `conformance` and
/// `native`, off by default): the conformance suite's rows that load a store through the
/// engine's own record load, as a host's open does. Not part of the kit's API for hosts.
#[cfg(all(feature = "conformance", feature = "native"))]
pub mod native_store {
    use std::path::Path;
    use std::sync::Arc;

    use crate::engine::{EngineDoc as _, NativeDoc};
    use crate::store::{DocId, DocKey, DocMeta, DocStore};
    use crate::{ClientId, DocError, Edit, Schema, StoreSecret};

    /// A kit store holding one native doc whose current generation is a cut: the engine's
    /// header as record 0, then record 1 a text checkpoint (with its parts) and the S record
    /// the cut keeps, as the kit's cut writes it. Its store file stays where [`cut_store`] made
    /// it.
    pub struct CutStore {
        store: Arc<DocStore>,
        id: DocId,
        schema: Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
    }

    /// A new kit store in the file `db` (made here; it must not exist) with one native doc of
    /// `schema`, its text root `root` holding `text` written by `client`, committed with its log
    /// row, then cut by the kit's own cut (`NativeDoc::cut`: S at the head, the engine's cut and
    /// its adoption, the new generation written in one transaction that drops the old one). The
    /// generation is the cut alone: nothing of the edit's own record is left in it.
    pub fn cut_store(
        db: &Path,
        schema: Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        root: &str,
        client: ClientId,
        text: &str,
    ) -> Result<CutStore, DocError> {
        let load = |e: crate::store::StoreError| DocError::Load(e.to_string());
        let store = Arc::new(DocStore::open(db).map_err(load)?);
        let id = store
            .create(&DocMeta {
                key: DocKey {
                    space: "conformance".into(),
                    path: "cut.txt".into(),
                },
                pack: schema.name.into(),
                engine: crate::engine::NATIVE_ENGINE_NAME.into(),
                engine_format: crate::engine::NATIVE_ENGINE_FORMAT,
                codec: Vec::new(),
                created_ms: 0,
                synced_hash: None,
                synced_seq: 0,
                declined: None,
            })
            .map_err(load)?;
        let mut doc = NativeDoc::new_stored(&schema, key, store_secret.clone(), store.clone(), id)?;
        doc.edit_as(
            client,
            &[Edit::Text {
                root: root.into(),
                hunks: vec![crate::text::diff::Hunk {
                    start: 0,
                    end: 0,
                    insert: text.into(),
                }],
            }],
        )?;
        commit_pending(&store, id, &mut doc, client).map_err(load)?;
        doc.cut()?;
        Ok(CutStore {
            store,
            id,
            schema,
            key,
            store_secret,
        })
    }

    /// The host's commit of `doc`'s pending records, in one transaction, with a log row and a
    /// change row for each change among them (by `client`, naming its apply position).
    fn commit_pending(
        store: &DocStore,
        id: DocId,
        doc: &mut NativeDoc,
        client: ClientId,
    ) -> Result<(), crate::store::StoreError> {
        use crate::store::{
            ChangeInfo, ChangeKind, EntryBody, LogEntry, NativeRef, NewChange, RevertRecord,
        };
        let pending = doc.pending_records();
        let mut entries = Vec::new();
        let mut changes = Vec::new();
        for at in doc.pending_positions().into_iter().flatten() {
            entries.push(LogEntry {
                author: "conformance".into(),
                client,
                at_ms: 0,
                via: "cli".into(),
                body: EntryBody::Native(NativeRef { at }),
                on_behalf_of: None,
            });
            changes.push(NewChange {
                info: ChangeInfo::new(ChangeKind::Edit, "conformance", "cli", 0),
                record: RevertRecord {
                    author: "conformance".into(),
                    on_behalf_of: None,
                    at_ms: 0,
                    roots: Vec::new(),
                    elems: Vec::new(),
                },
                span: None,
                provenance: Vec::new(),
                authored: None,
                row_marks: Vec::new(),
                col_remap: false,
                note_rows: Vec::new(),
                blob_refs: Default::default(),
            });
        }
        let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
        let key = doc.gens_key();
        let from = doc.stored_gen().ok_or(crate::store::StoreError::Corrupt(
            "a native doc no store holds",
        ))?;
        let (_, gen) =
            store.commit_native_changes(&key, id, &from, &entries, &changes, &[], &refs)?;
        doc.committed(gen).map_err(|_| {
            crate::store::StoreError::Corrupt("the commit is out of step with the doc")
        })
    }

    impl CutStore {
        /// How many records the doc's current generation holds (the header included).
        pub fn records(&self) -> Result<u64, DocError> {
            let g = self
                .store
                .native_gen(&crate::engine::native_gens_key(&self.key), self.id)
                .map_err(|e| DocError::Load(e.to_string()))?;
            Ok(g.map_or(0, |g| g.count))
        }

        /// The doc loaded from the store, as a host's open loads it: the engine's own record
        /// load of the current generation, under the writer's config, with the write-back
        /// sample at the kit's default rate. A load the engine refuses is the kit's typed
        /// error carrying the engine's refusal (code and message), nothing written.
        pub fn load(&self) -> Result<(), DocError> {
            NativeDoc::from_store(
                &self.schema,
                self.key,
                self.store_secret.clone(),
                self.store.clone(),
                self.id,
            )
            .map(|_| ())
        }
    }

    /// The native doc at `key` in `store` (as a session left it: its records, cut at the
    /// session's cadence), loaded as a host's open loads it: the engine's own record load of
    /// its current generation, under the keys the host gave it (`keys`). A doc on Yrs, or one
    /// the store doesn't hold, is refused (`DocError::Load`). For the steady-state rule's
    /// measurement of a stored doc (`core.steady_plain`).
    pub fn load_stored(
        store: &Arc<DocStore>,
        key: &DocKey,
        schema: Schema,
        keys: crate::NativeKeys,
    ) -> Result<crate::Doc, DocError> {
        let load = |e: crate::store::StoreError| DocError::Load(e.to_string());
        let id = store
            .find(key)
            .map_err(load)?
            .ok_or_else(|| DocError::Load(format!("no doc at {key:?}")))?;
        crate::Doc::from_native_store(schema, keys.into(), store.clone(), id)
    }

    /// Run `f` with the native adapter's plant `name` planted on this thread when
    /// `MPC_ADAPTER_PLANT` names it (the variable is printed either way); a name that is no plant
    /// is refused. The suite's rows name their plant as the kit's own rows do.
    pub fn under_plant<R>(name: &str, f: impl FnOnce() -> R) -> R {
        crate::engine::under_adapter_plant(name, f)
    }
}
