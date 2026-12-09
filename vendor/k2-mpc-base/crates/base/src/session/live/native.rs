//! The native engine (a Beta) in sessions: where a native doc's keys come from, and how a doc
//! is loaded on the engine its stamp names. A native doc has one replica, the host's: people,
//! agents and readers join it through the session's verbs, each participant its own writer, as
//! on Yrs; nothing here takes or gives sync bytes. Its log isn't folded into a kit snapshot: its
//! compaction is the engine's cut, which the manager's cut queue runs (`native_cut.rs`). Its disk
//! replica is text only (`text_replica.rs`), and its live text is capped (`text_cap.rs`).

use std::collections::VecDeque;
use std::sync::Arc;

use super::{check_engine, State, StoredEngine, AUTHORS_KEPT};
use crate::doc::Doc;
use crate::schema::{Kind, Schema};
use crate::session::config::Config;
use crate::session::error::Result;
use crate::store::{DocId, DocMeta, DocStore, Seq};

/// Where a session gets its native docs' keys (feature `native`): the manager's
/// [`crate::session::NativeKeysFor`], when it was given one. Without it every native doc is
/// refused (`MPCE-E566`) and nothing is written.
#[cfg(feature = "native")]
#[derive(Clone, Default)]
pub(crate) struct KeysSource {
    keys: Option<Arc<dyn crate::session::NativeKeysFor>>,
}

/// Where a session would get its native docs' keys: a build without the native engine has none.
#[cfg(not(feature = "native"))]
#[derive(Clone, Default)]
pub(crate) struct KeysSource {}

#[cfg(feature = "native")]
impl KeysSource {
    pub(crate) fn new(keys: Arc<dyn crate::session::NativeKeysFor>) -> Self {
        Self { keys: Some(keys) }
    }

    /// The keys of doc `doc` of `store`, now at `key`, asked of the host by the doc's
    /// [`crate::NativeDocId`] (the store's salt, minted at its first call, and the doc's id); or
    /// the engine's refusal (`MPCE-E566` `store_secret_missing`) when the host has none for it.
    pub(super) fn keys_for(
        &self,
        schema: &Schema,
        store: &DocStore,
        key: &crate::store::DocKey,
        doc: DocId,
    ) -> Result<crate::NativeKeys> {
        let Some(k) = self.keys.as_ref() else {
            return Err(crate::engine::NativeDoc::keys_missing(schema).into());
        };
        let id = crate::NativeDocId::new(store.native_salt()?, doc);
        k.keys(key, &id)
            .ok_or_else(|| crate::engine::NativeDoc::keys_missing(schema).into())
    }

    /// [`KeysSource::keys_for`] for an engine switch: on a store with no salt yet, the salt is
    /// made in memory and not written (returned, for the switch's own transaction to write:
    /// `SwitchPlan::set_salt`), so a switch refused before its commit leaves none. The plant
    /// `switch-salt-before-commit` makes and writes it here, as a load does.
    pub(super) fn keys_for_switch(
        &self,
        schema: &Schema,
        store: &DocStore,
        key: &crate::store::DocKey,
        doc: DocId,
    ) -> Result<(crate::NativeKeys, [u8; 16], bool)> {
        if self.keys.is_none() {
            return Err(crate::engine::NativeDoc::keys_missing(schema).into());
        }
        let (salt, new) = match crate::beta_plant::planted("switch-salt-before-commit") {
            true => (store.native_salt()?, false),
            false => store.native_salt_or_new()?,
        };
        Ok((self.keys_under(schema, key, doc, salt)?, salt, new))
    }

    /// The doc's keys asked of the host under the store salt `salt` (written or not).
    pub(super) fn keys_under(
        &self,
        schema: &Schema,
        key: &crate::store::DocKey,
        doc: DocId,
        salt: [u8; 16],
    ) -> Result<crate::NativeKeys> {
        self.keys
            .as_ref()
            .and_then(|k| k.keys(key, &crate::NativeDocId::new(salt, doc)))
            .ok_or_else(|| crate::engine::NativeDoc::keys_missing(schema).into())
    }
}

/// A stored doc as a load reads it, on the engine its stamp names.
pub(super) struct LoadedDoc {
    pub doc: Doc,
    pub version: Seq,
    /// The log since the snapshot: (entries, bytes).
    pub log: (u64, u64),
    pub state_bytes: u64,
    pub authors: VecDeque<(Seq, String)>,
}

/// Load doc `doc_id` (its metadata `meta`) on the engine its stamp names: a Yrs doc from its
/// snapshot and log; a native doc by the engine's own record load, under the keys the host gives
/// for it (`MPCE-E566` without them, nothing written). A stamp this build doesn't read is
/// refused before anything is read ([`check_engine`]).
pub(super) fn load_doc(
    store: &Arc<DocStore>,
    doc_id: DocId,
    meta: &DocMeta,
    schema: Schema,
    config: &Config,
    keys: &KeysSource,
) -> Result<LoadedDoc> {
    let engine = check_engine(meta)?;
    let loaded = {
        timed!(LoadStoreRead);
        read_log(store, doc_id, &engine)?
    };
    #[cfg(feature = "native")]
    let mut doc = match engine {
        StoredEngine::Yrs => Doc::from_store(schema, &loaded)?,
        StoredEngine::Native => {
            let k = keys.keys_for(&schema, store, &meta.key, doc_id)?;
            Doc::from_native_store(schema, k.into(), store.clone(), doc_id)?
        }
    };
    #[cfg(not(feature = "native"))]
    let mut doc = {
        let (StoredEngine::Yrs, _) = (engine, keys);
        Doc::from_store(schema, &loaded)?
    };
    doc.set_edit_check_every(config.edit_check_every);
    doc.set_edit_check_scale(config.edit_check_scale_units);
    doc.set_position_check_every(config.position_check_every);
    #[cfg(feature = "native")]
    doc.set_native_cut_cadence(config.native_cut_cadence);
    let snap_seq = loaded.snapshot.as_ref().map_or(0, |(s, _)| *s);
    let version = loaded.updates.last().map_or(snap_seq, |(s, _)| *s);
    let log_bytes: u64 = loaded.updates.iter().map(|(_, e)| e.body.yrs_len()).sum();
    let state_bytes = if doc.is_native() {
        // no kit snapshot or log bytes: the doc's live text stands in for its size
        text_bytes(&doc, &schema)?
    } else {
        loaded.snapshot.as_ref().map_or(0, |(_, s)| s.len() as u64) + log_bytes
    };
    let mut authors: VecDeque<(Seq, String)> = loaded
        .updates
        .iter()
        .map(|(s, e)| (*s, e.author.clone()))
        .collect();
    while authors.len() > AUTHORS_KEPT {
        authors.pop_front();
    }
    Ok(LoadedDoc {
        doc,
        version,
        log: (loaded.updates.len() as u64, log_bytes),
        state_bytes,
        authors,
    })
}

/// A stored doc's log as its load reads it: a Yrs doc's snapshot and every row after it; a
/// native doc's newest rows only (`DocStore::load_tail`), whose positions and authors are all
/// its session reads of them (its state is its engine's records).
#[cfg(feature = "native")]
fn read_log(
    store: &DocStore,
    doc_id: DocId,
    engine: &StoredEngine,
) -> Result<crate::store::Loaded> {
    Ok(match engine {
        StoredEngine::Native => store.load_tail(doc_id, AUTHORS_KEPT)?,
        StoredEngine::Yrs => store.load(doc_id)?,
    })
}

/// A stored doc's log as its load reads it: its snapshot and every row after it.
#[cfg(not(feature = "native"))]
fn read_log(store: &DocStore, doc_id: DocId, _: &StoredEngine) -> Result<crate::store::Loaded> {
    Ok(store.load(doc_id)?)
}

/// The stamp of a doc made on the native engine (`native`) or on Yrs: its engine's name and
/// stored format.
pub(super) fn stamp(native: bool) -> (&'static str, u32) {
    #[cfg(feature = "native")]
    if native {
        return (
            crate::engine::NATIVE_ENGINE_NAME,
            crate::engine::NATIVE_ENGINE_FORMAT,
        );
    }
    let _ = native;
    (crate::engine::ENGINE_NAME, crate::engine::ENGINE_FORMAT)
}

/// Every text root's bytes, together.
fn text_bytes(doc: &Doc, schema: &Schema) -> Result<u64> {
    let mut n = 0u64;
    for (r, k) in schema.roots {
        if *k == Kind::Text {
            n += doc.text(r)?.len() as u64;
        }
    }
    Ok(n)
}

/// A native doc's pending engine records, and the position of each change among them.
pub(super) type Pending = (Vec<Vec<u8>>, Vec<u64>);

impl super::Session {
    /// A native doc's pending engine records (what its next commit writes) and the position of
    /// each change among them, in order, checked against `changes` (the changes the commit
    /// logs: one position each). `None` on Yrs. A count that doesn't match is a bug: refused
    /// before anything is written.
    pub(super) fn native_pending(&self, st: &State, changes: usize) -> Result<Option<Pending>> {
        #[cfg(feature = "native")]
        if st.doc.is_native() {
            let (records, positions) = st.doc.native_pending()?;
            let positions: Vec<u64> = positions.into_iter().flatten().collect();
            if positions.len() != changes {
                return Err(crate::doc::DocError::Malformed(format!(
                    "the engine holds {} pending changes; the commit logs {changes}",
                    positions.len()
                ))
                .into());
            }
            return Ok(Some((records, positions)));
        }
        let _ = (st, changes);
        Ok(None)
    }
}
