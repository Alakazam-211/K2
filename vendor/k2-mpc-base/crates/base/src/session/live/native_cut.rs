//! A native doc's cut in its session (feature `native`): what a commit tells the manager's cut
//! queue, and the cuts the manager runs through the session.
//!
//! - **After each commit** of a native doc's records (a change, an outside save, a purge), the
//!   session stamps the commit's time in the manager's inbox and asks the doc whether a cut is
//!   due (the native engine says when a cut is due, in O(1); it cuts nothing). A due doc goes in
//!   the inbox with its reason and tail. No cut runs on an edit's path.
//! - **The queue's job** ([`Session::cut_now`]) runs under the session lock, between edits: the
//!   doc's cut when there is a change since its last one (the native engine's cut on its idle
//!   tick).
//! - **A clean unload** ([`Session::unload_cut`]) cuts a doc with a change since its last cut
//!   before it leaves memory (the native engine's cut before it unloads).

use std::sync::Arc;

use super::Session;
#[cfg(feature = "native")]
use super::State;
use crate::session::cut_queue::NativeCutInbox;
#[cfg(feature = "native")]
use crate::session::cut_queue::{CutWhy, DueCut};
#[cfg(feature = "native")]
use crate::session::error::{Result, SessionError};

/// How a session's cut ended ([`Session::cut_now`], [`Session::unload_cut`]).
#[cfg(feature = "native")]
#[derive(Debug)]
pub(crate) enum CutRun {
    /// Cut, with `tail` changes since the last cut folded in.
    Cut { tail: u64 },
    /// Nothing since the last cut (or not a native doc): no cut.
    NothingSince,
    /// Refused for now (`MPC-E524` changes pending, `MPC-E525` another live instance): retried.
    Refused { tail: u64 },
    /// Failed: the doc was reopened from the generation its store holds (the cut's own rule),
    /// the error for the host's report.
    Failed { error: SessionError },
}

impl Session {
    /// The manager's cut inbox (module docs), set once at open.
    pub(crate) fn set_cut_inbox(&self, inbox: Arc<NativeCutInbox>) {
        let _ = self.cut_inbox.set(inbox);
    }

    /// The doc's id in its store (the cut queue's key: a rename keeps it).
    #[cfg(feature = "native")]
    pub(crate) fn store_doc_id(&self) -> crate::store::DocId {
        self.doc_id
    }

    /// The store wrote the doc's pending records as generation `gen` (module docs).
    #[cfg(feature = "native")]
    pub(super) fn native_committed(
        &self,
        st: &mut State,
        gen: crate::store::NativeGen,
    ) -> Result<()> {
        st.doc.native_committed(gen)?;
        let Some(inbox) = self.cut_inbox.get() else {
            return Ok(());
        };
        let now = self.host.now_ms();
        // the plant: no check after a commit, so nothing is queued
        let due = match crate::beta_plant::planted("cut-due-check-skipped") {
            true => None,
            false => st.doc.native_cut_due(),
        };
        inbox.committed(
            now,
            due.map(|(due, tail)| DueCut {
                doc: self.doc_id,
                why: CutWhy::of(due),
                tail,
                at_ms: now,
            }),
        );
        Ok(())
    }

    /// The cut queue's job (module docs): the doc's cut, under the session lock.
    #[cfg(feature = "native")]
    pub(crate) fn cut_now(&self) -> CutRun {
        let mut st = match self.lock() {
            Ok(st) => st,
            // closed meanwhile: its unload made its cut, or there is nothing to cut
            Err(_) => return CutRun::NothingSince,
        };
        if !st.doc.is_native() {
            return CutRun::NothingSince;
        }
        let tail = st.doc.native_changes_since_cut();
        let r = st.doc.native_cut();
        Self::cut_run(tail, r)
    }

    /// A clean unload's cut (module docs), before the session closes.
    #[cfg(feature = "native")]
    pub(crate) fn unload_cut(&self) -> CutRun {
        let mut st = match self.lock() {
            Ok(st) => st,
            Err(_) => return CutRun::NothingSince,
        };
        if !st.doc.is_native() {
            return CutRun::NothingSince;
        }
        let tail = st.doc.native_changes_since_cut();
        let r = st.doc.native_unload_cut();
        Self::cut_run(tail, r)
    }

    #[cfg(feature = "native")]
    fn cut_run(
        tail: u64,
        r: std::result::Result<Option<crate::store::NativeGen>, crate::engine::CutError>,
    ) -> CutRun {
        use crate::engine::CutError;
        use crate::store::StoreError;
        match r {
            Ok(Some(_)) => CutRun::Cut { tail },
            Ok(None) => CutRun::NothingSince,
            Err(CutError::Store(
                StoreError::CutPendingRecords { .. } | StoreError::CutDocOpen { .. },
            )) => CutRun::Refused { tail },
            Err(CutError::Store(e)) => CutRun::Failed { error: e.into() },
            Err(CutError::Doc(e)) => CutRun::Failed { error: e.into() },
        }
    }
}
