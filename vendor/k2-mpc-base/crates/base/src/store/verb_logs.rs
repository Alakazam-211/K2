//! A file type's **verb log** of a tier-0 version (`docs/SESSIONS.md`, "The verb log of a
//! version"): the calls a pack's verbs made that version with, **with their arguments**, the
//! nodes each read and wrote, the version the caller read (`base`) and the one they ran on.
//! Opt-in per pack (`BlobPack::keeps_verb_log`); the pack hands it over once the version is
//! made (`BlobSession::record_verb_log`).
//!
//! One additive per-doc table, **without a format bump**, on the terms of `blob_verbs`
//! (`verbs.rs`):
//!
//! - `blob_verb_logs`: `(doc, version)` → the log (record version 1). Created lazily, by the
//!   first log a pack records; a store without it, or a version without a row, has no log.
//!
//! **Unlike `blob_verbs`, a row holds content**: a call's arguments can be a layer's name, text,
//! a value. That is why `blob_verbs` keeps names only, and why this table goes wherever the
//! version's content goes, and never stays behind it:
//!
//! - **A purge** of the version (`BlobSession::purge`, a promoted doc's tier-0 purge) removes its
//!   row in the purge's own transaction, before the store file's rewrite: a purged version has
//!   no log. (`blob_verbs`, names only, stays with a purge; this table doesn't.)
//! - **Erasure** of a participant removes the rows of the versions they made or that were made
//!   on their behalf, as it removes those versions' verbs and turns, in the erasure's own
//!   transaction. (A text doc promoted from tier 0 reaches its kept tier-0 history only with a
//!   tier-0 purge, as it does for the versions' other data: its erasure says so,
//!   `NotReached::Tier0History`.)
//! - **Retention** (`delete_blob_version`) and a **doc delete** remove it with the version.
//! - A row is written only for a version that exists, isn't purged, was made by a pack's verb
//!   (it has its `blob_verbs` row) and whose author is the caller, in one transaction that
//!   checks all four: a purge or an erasure that lands first leaves nothing to write it on.
//! - **At every open**, a row whose version is gone or purged is removed (what an older kit's
//!   retention, which doesn't know the table, leaves), and the store file's rewrite is asked
//!   for when one was.
//!
//! **An older kit** reads and writes such a store as before (it writes no logs), refuses a
//! rewrite, and so a purge or an erasure, before changing anything (`StoreError::NewerData`,
//! `MPC-E502`, naming `blob_verb_logs`; never a silent drop), and leaves the rows of a doc it
//! deletes (every open here removes them: `sweep_orphans`) and of a version its retention
//! deletes (removed at the next open here, above).

use redb::{ReadableTable, TableDefinition, WriteTransaction};

use super::enc::{R, W};
use super::turns::ReadTurns;
use super::{DocId, StoreError, VersionId};

/// `(doc, version)` → a tier-0 version's verb log (record version 1).
pub(super) const BLOB_VERB_LOGS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("blob_verb_logs");

/// The most bytes one version's log takes, encoded: a larger one is refused
/// ([`crate::session::SessionError::VerbTooLarge`]), never cut.
pub const VERB_LOG_MAX_BYTES: usize = 1 << 20;

/// The most calls one log holds (a batch's), as a version's verb record holds.
pub const VERB_LOG_CALLS_MAX: usize = super::verbs::CALLS_MAX;

/// One call of a [`VerbLog`]: the verb's words and its arguments, and the nodes it read and
/// wrote, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoggedCall {
    /// The verb's words, then its arguments (as the call gave them).
    pub argv: Vec<String>,
    /// The nodes it read, by key.
    pub read: Vec<String>,
    /// The nodes it wrote, by key.
    pub wrote: Vec<String>,
}

impl LoggedCall {
    /// A call: its words and arguments, and the nodes it read and wrote.
    pub fn new(argv: Vec<String>, read: Vec<String>, wrote: Vec<String>) -> Self {
        LoggedCall { argv, read, wrote }
    }
}

/// A file type's verb log of one tier-0 version: enough to run its calls again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerbLog {
    /// The version the calls were made on (what the caller read; their `--base`), when the
    /// caller gave one.
    pub base: Option<VersionId>,
    /// The version they ran on (the doc's head then; the one before the version made).
    pub ran_on: VersionId,
    /// The calls, in order.
    pub calls: Vec<LoggedCall>,
}

impl VerbLog {
    /// A log of calls made on `base` that ran on `ran_on`.
    pub fn new(base: Option<VersionId>, ran_on: VersionId, calls: Vec<LoggedCall>) -> Self {
        VerbLog {
            base,
            ran_on,
            calls,
        }
    }
}

/// A version's verb log as read back ([`crate::session::BlobSession::verb_log`]): the version,
/// its author (the version's, as the history shows it), and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerbLogEntry {
    pub version: VersionId,
    /// Who made the version: its author's pid.
    pub agent: String,
    pub log: VerbLog,
}

/// Record version 1: `1`, `base` (0: none; a version is never 0), `ran_on`, the call count,
/// then each call's `argv`, `read` and `wrote`.
pub(super) fn enc(log: &VerbLog) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u64(log.base.unwrap_or(0)).u64(log.ran_on);
    w.u32(u32::try_from(log.calls.len()).unwrap_or(u32::MAX));
    for c in &log.calls {
        w.strs(&c.argv).strs(&c.read).strs(&c.wrote);
    }
    w.0
}

/// `None` for a record this kit can't read (another version, too many calls): read as no log.
pub(super) fn dec(b: &[u8]) -> Option<VerbLog> {
    let mut r = R::new(b, "verb log");
    if r.u8().ok()? != 1 {
        return None;
    }
    let base = r.u64().ok()?;
    let ran_on = r.u64().ok()?;
    let n = r.u32().ok()? as usize;
    // each call is at least its three counts
    if n > VERB_LOG_CALLS_MAX || n > r.left() / 12 {
        return None;
    }
    let mut calls = Vec::with_capacity(n);
    for _ in 0..n {
        calls.push(LoggedCall {
            argv: r.strs().ok()?,
            read: r.strs().ok()?,
            wrote: r.strs().ok()?,
        });
    }
    r.end().ok()?;
    Some(VerbLog {
        base: (base != 0).then_some(base),
        ran_on,
        calls,
    })
}

/// Why [`super::DocStore::put_blob_verb_log`] wrote nothing (the session's refusal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogRefused {
    /// The version is purged.
    Purged,
    /// No pack verb made it (no `blob_verbs` row).
    NotByVerb,
    /// Its author isn't the caller.
    NotAuthor,
    /// It has a log already: a log is written once.
    Written,
    /// Over [`VERB_LOG_MAX_BYTES`] or [`VERB_LOG_CALLS_MAX`] calls.
    TooLarge { size: u64, limit: u64 },
}

/// The planted fault [`crate::differential::Tier0VerbMutant::VerbLogKeptOnPurge`].
fn planted_kept_on_purge() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::VerbLogKeptOnPurge)
    )
}

/// The planted fault [`crate::differential::Tier0VerbMutant::VerbLogKeptOnErase`].
pub(super) fn planted_kept_on_erase() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::VerbLogKeptOnErase)
    )
}

/// The planted fault [`crate::differential::Tier0VerbMutant::VerbLogKeptOnDelete`].
pub(super) fn planted_kept_on_delete() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::VerbLogKeptOnDelete)
    )
}

/// The planted fault [`crate::differential::Tier0VerbMutant::VerbLogStaleKept`].
fn planted_stale_kept() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::VerbLogStaleKept)
    )
}

/// The planted fault [`crate::differential::Tier0VerbMutant::VerbLogNotStored`].
fn planted_not_stored() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::VerbLogNotStored)
    )
}

/// A purge's removal of version `vid`'s log, in the purge's transaction `w`.
pub(super) fn purge_in(w: &WriteTransaction, id: DocId, vid: VersionId) -> Result<(), StoreError> {
    if planted_kept_on_purge() {
        return Ok(());
    }
    super::turns::remove_in(w, BLOB_VERB_LOGS, id, &[vid])?;
    Ok(())
}

/// The log of `(id, vid)` in a table [`super::turns::open_read`] gave for [`BLOB_VERB_LOGS`].
pub(super) fn get(t: &ReadTurns, id: DocId, vid: VersionId) -> Result<Option<VerbLog>, StoreError> {
    let Some(t) = t else {
        return Ok(None);
    };
    Ok(t.get((id, vid))?.and_then(|v| dec(v.value())))
}

/// At open: remove every row whose version is gone (an older kit's retention) or purged.
/// Returns how many went. A store without the table costs one lookup.
pub(super) fn sweep_stale(w: &WriteTransaction) -> Result<u64, StoreError> {
    use redb::TableHandle;
    if planted_stale_kept() || !super::history::has_table(w, BLOB_VERB_LOGS.name())? {
        return Ok(0);
    }
    let stale: Vec<(u64, u64)> = {
        let logs = w.open_table(BLOB_VERB_LOGS)?;
        let versions = w.open_table(super::blob::BLOB_VERSIONS)?;
        let mut out = Vec::new();
        for kv in logs.iter()? {
            let (k, _) = kv?;
            let key = k.value();
            let live = match versions.get(key)? {
                // one that doesn't decode is that version's damage, never the whole store's: its log
                // stays with it. A purge naming such a version is refused whole before it changes
                // anything (`blob_purge_versions_with`), so none says it took the log and left it
                Some(v) => match super::blob::dec_version(v.value()) {
                    Ok(v) => !v.redacted,
                    Err(e) if crate::beta_plant::planted("damaged-version-shuts-the-store") => {
                        return Err(e);
                    }
                    Err(_) => true,
                },
                None => false,
            };
            if !live {
                out.push(key);
            }
        }
        out
    };
    if stale.is_empty() {
        return Ok(0);
    }
    let mut t = w.open_table(BLOB_VERB_LOGS)?;
    for k in &stale {
        t.remove(*k)?;
    }
    Ok(stale.len() as u64)
}

impl super::DocStore {
    /// **Record version `vid`'s verb log** (module docs), for its author `by`, in one
    /// transaction that checks the version exists ([`StoreError::NoVersion`]), isn't purged,
    /// was made by a pack's verb, is `by`'s, and has no log yet; and the log's size. `Ok(Err)`:
    /// refused, nothing written.
    pub(crate) fn put_blob_verb_log(
        &self,
        id: DocId,
        vid: VersionId,
        by: &str,
        log: &VerbLog,
    ) -> Result<Result<(), LogRefused>, StoreError> {
        let bytes = enc(log);
        if bytes.len() > VERB_LOG_MAX_BYTES || log.calls.len() > VERB_LOG_CALLS_MAX {
            let (size, limit) = if log.calls.len() > VERB_LOG_CALLS_MAX {
                (log.calls.len() as u64, VERB_LOG_CALLS_MAX as u64)
            } else {
                (bytes.len() as u64, VERB_LOG_MAX_BYTES as u64)
            };
            return Ok(Err(LogRefused::TooLarge { size, limit }));
        }
        let w = self.begin_write()?;
        {
            let v = {
                let t = w.open_table(super::blob::BLOB_VERSIONS)?;
                let g = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
                super::blob::dec_version(g.value())?
            };
            if v.redacted {
                return Ok(Err(LogRefused::Purged));
            }
            if v.author != by {
                return Ok(Err(LogRefused::NotAuthor));
            }
            use redb::TableHandle;
            let by_verb = super::history::has_table(&w, super::verbs::BLOB_VERBS.name())?
                && w.open_table(super::verbs::BLOB_VERBS)?
                    .get((id, vid))?
                    .is_some();
            if !by_verb {
                return Ok(Err(LogRefused::NotByVerb));
            }
            let mut t = w.open_table(BLOB_VERB_LOGS)?;
            if t.get((id, vid))?.is_some() {
                return Ok(Err(LogRefused::Written));
            }
            if !planted_not_stored() {
                t.insert((id, vid), bytes.as_slice())?;
            }
        }
        w.commit()?;
        Ok(Ok(()))
    }

    /// Version `vid`'s verb log and its author, or `None` (no log; a purged version has
    /// none). [`StoreError::NoVersion`] for a version the doc doesn't have.
    pub(crate) fn blob_verb_log(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<VerbLogEntry>, StoreError> {
        let r = self.begin_read()?;
        let v = {
            let t = r.open_table(super::blob::BLOB_VERSIONS)?;
            let g = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
            super::blob::dec_version(g.value())?
        };
        if v.redacted {
            return Ok(None);
        }
        let t = super::turns::open_read(&r, BLOB_VERB_LOGS)?;
        Ok(get(&t, id, vid)?.map(|log| VerbLogEntry {
            version: vid,
            agent: v.author,
            log,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> VerbLog {
        VerbLog::new(
            Some(3),
            5,
            vec![
                LoggedCall::new(
                    vec!["layer".into(), "rename".into(), "@l:2".into(), "Sky".into()],
                    vec!["@l:2".into()],
                    vec!["@l:2".into()],
                ),
                LoggedCall::new(vec!["layer".into(), "hide".into()], vec![], vec![]),
            ],
        )
    }

    /// A log round-trips through its record; another record version, a short record and
    /// trailing bytes read as no log.
    #[test]
    fn a_log_round_trips_and_another_record_reads_as_none() {
        let l = sample();
        assert_eq!(dec(&enc(&l)), Some(l.clone()), "row: the log round-trips");
        let none = VerbLog::new(None, 1, vec![]);
        assert_eq!(dec(&enc(&none)), Some(none), "row: no base, no calls");
        let mut other = enc(&l);
        other[0] = 2;
        assert_eq!(dec(&other), None, "row: another record version is no log");
        let b = enc(&l);
        assert_eq!(
            dec(&b[..b.len() - 1]),
            None,
            "row: a short record is no log"
        );
        let mut long = enc(&l);
        long.push(0);
        assert_eq!(dec(&long), None, "row: trailing bytes are no log");
    }

    /// A blob doc in space `ws`: version 1 (the import), version 2 (current).
    fn blob_doc(s: &super::super::DocStore) -> DocId {
        use crate::blob::BlobId;
        use crate::store::{BlobReason, BlobVersion, DocKey, DocMeta};
        let k = s.blob_space_or_create("ws", [7; 32]).unwrap();
        let id = |b: u8| BlobId::from_slice(&[b; 32]).unwrap();
        s.blob_index(k.no, &id(1), 3, 1).unwrap();
        s.blob_index(k.no, &id(2), 3, 1).unwrap();
        let meta = DocMeta {
            key: DocKey {
                space: "ws".into(),
                path: "p".into(),
            },
            pack: crate::store::BLOB_DOC_PACK.into(),
            engine: crate::engine::NO_ENGINE.to_owned(),
            engine_format: 0,
            codec: Vec::new(),
            created_ms: 1,
            synced_hash: None,
            synced_seq: 0,
            declined: None,
        };
        let v = BlobVersion::new(
            id(1),
            3,
            1,
            "kit:import",
            "import",
            "disk",
            BlobReason::Import,
        );
        let (doc, _) = s.create_blob_doc(&meta, &v, None).unwrap();
        let v2 = BlobVersion::new(id(2), 3, 2, "a", "a", "cli", BlobReason::Write);
        s.commit_blob_versions(doc, "ws", 1, &[v2], None).unwrap();
        doc
    }

    /// verb_log_retention_and_open: retention (`delete_blob_version`) removes a version's verb
    /// log with it, and every open removes a log whose version is gone (what an older kit's
    /// retention leaves) while keeping a live version's. Plants: `verb-log-kept-on-delete`,
    /// `verb-log-stale-kept`.
    #[test]
    fn verb_log_retention_and_open() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "k2mb-verb-logs-unit-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("docs.redb");
        let s = super::super::DocStore::open(&path).unwrap();
        let doc = blob_doc(&s);
        let w = s.begin_write().unwrap();
        {
            let mut t = w.open_table(BLOB_VERB_LOGS).unwrap();
            for vid in [1u64, 2, 99] {
                t.insert((doc, vid), enc(&sample()).as_slice()).unwrap();
            }
        }
        w.commit().unwrap();
        let has = |s: &super::super::DocStore, vid: u64| -> bool {
            let r = s.begin_read().unwrap();
            let t = r.open_table(BLOB_VERB_LOGS).unwrap();
            let found = t.get((doc, vid)).unwrap().is_some();
            drop((t, r));
            found
        };
        s.delete_blob_version(doc, 1, 9).unwrap();
        assert!(
            !has(&s, 1),
            "row: retention removes the version's verb log with it"
        );
        assert!(
            has(&s, 99),
            "the gone version's row is there before the open"
        );
        drop(s);
        let s = super::super::DocStore::open(&path).unwrap();
        assert_eq!(
            (has(&s, 99), has(&s, 2)),
            (false, true),
            "row: an open removes a log whose version is gone, and keeps a live version's"
        );
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
