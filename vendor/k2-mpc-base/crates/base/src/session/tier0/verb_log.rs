//! The **verb log of a version** on a blob doc (`docs/SESSIONS.md`, "The verb log of a
//! version"): a file type that keeps one ([`BlobPack::keeps_verb_log`]) records, once a call of
//! its verbs made a version, the calls with their arguments and the nodes each read and wrote
//! ([`BlobSession::record_verb_log`]); anyone with history reads it back
//! ([`BlobSession::verb_log`]). The store keeps it beside the version and removes it with the
//! version's content: a purge, an erasure, retention (`store/verb_logs.rs`).

use super::*;
use crate::store::{VerbLog, VerbLogEntry};

impl BlobSession {
    /// **Record the verb log of version `version`**, which this caller's call of the file
    /// type's verbs made (the version [`crate::tools::ToolOutput::version_made`] gave). Needs
    /// edit. Written once, in one transaction that checks the version is there, isn't purged,
    /// was made by a pack's verb, and is the caller's own. Refused, with nothing written:
    ///
    /// - a pack that keeps no verb log ([`BlobPack::keeps_verb_log`]), a version no verb made, a
    ///   version that isn't the caller's, or one that has its log already:
    ///   [`SessionError::BadEdit`];
    /// - a purged version: [`StoreError::PurgedVersion`]; a version the doc doesn't have:
    ///   [`StoreError::NoVersion`];
    /// - a log over [`crate::store::VERB_LOG_MAX_BYTES`] encoded, or with more than
    ///   [`crate::store::VERB_LOG_CALLS_MAX`] calls: [`SessionError::VerbTooLarge`].
    pub fn record_verb_log(&self, conn: ConnId, version: VersionId, log: &VerbLog) -> Result<()> {
        let now = self.now();
        let (store, pid) = {
            let mut st = self.lock()?;
            let i = self.admit(&mut st, conn, Need::Edit, Action::Edit, now)?;
            (Self::store(&st)?, st.members[i].p.pid.clone())
        };
        if !self.pack.keeps_verb_log() {
            return Err(SessionError::BadEdit(
                "this file type keeps no verb log".to_owned(),
            ));
        }
        use crate::store::LogRefused as R;
        match store.put_blob_verb_log(self.doc_id, version, &pid, log)? {
            Ok(()) => Ok(()),
            Err(R::Purged) => Err(StoreError::PurgedVersion(self.doc_id, version).into()),
            Err(R::NotByVerb) => Err(SessionError::BadEdit(format!(
                "v{version} wasn't made by a verb: only a verb's version has a verb log"
            ))),
            Err(R::NotAuthor) => Err(SessionError::BadEdit(format!(
                "v{version} isn't yours: only the version's author records its verb log"
            ))),
            Err(R::Written) => Err(SessionError::BadEdit(format!(
                "v{version} has its verb log already: a log is written once"
            ))),
            Err(R::TooLarge { size, limit }) => Err(SessionError::VerbTooLarge {
                what: "verb log",
                size,
                limit,
            }),
        }
    }

    /// **Version `version`'s verb log**, or `None`: the version has none (no verb made it, the
    /// pack keeps none, it was made before this kit, its log was never recorded), or it was
    /// purged, or its author (or the person it was made for) was erased. Needs history, as
    /// [`BlobSession::read_version`]: a log holds content. [`StoreError::NoVersion`] for a
    /// version the doc doesn't have. An App viewer sees the author by handle.
    pub fn verb_log(&self, conn: ConnId, version: VersionId) -> Result<Option<VerbLogEntry>> {
        let out = self.verb_log_inner(conn, version);
        self.for_viewer(conn, out, |l, e| {
            e.map(|mut e| {
                e.agent = l.pid(&e.agent);
                e
            })
        })
    }

    fn verb_log_inner(&self, conn: ConnId, version: VersionId) -> Result<Option<VerbLogEntry>> {
        let now = self.now();
        let store = {
            let mut st = self.lock()?;
            self.admit(&mut st, conn, Need::History, Action::Versions, now)?;
            Self::store(&st)?
        };
        Ok(store.blob_verb_log(self.doc_id, version)?)
    }
}
