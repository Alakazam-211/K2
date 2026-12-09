//! Test builds only: what the native engine Beta's rows (`session/native_beta_tests.rs`) read
//! of a session.

use crate::session::error::Result;

impl super::Session {
    /// Whether the session's doc runs on the native engine.
    pub(crate) fn is_native_for_tests(&self) -> Result<bool> {
        Ok(self.lock()?.doc.is_native())
    }

    /// The codec limits the session's native doc's records are written under (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_limits_for_tests(&self) -> Result<Option<kessel_crdt::codec::Limits>> {
        Ok(self.lock()?.doc.native_limits())
    }

    /// The engine records the store holds for the session's native doc, its current
    /// generation's, in index order (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_records_for_tests(&self) -> Result<Option<Vec<Vec<u8>>>> {
        let st = self.lock()?;
        if !st.doc.is_native() {
            return Ok(None);
        }
        let store = self.store(&st)?;
        let gens = st.doc.native_gens_key()?;
        let Some(g) = store.native_gen(&gens, self.doc_id)? else {
            return Ok(Some(Vec::new()));
        };
        let rows = store.native_rows(self.doc_id, g.gen)?;
        Ok(Some(rows.into_iter().map(|(_, b)| b).collect()))
    }

    /// The session's native doc as its cuts left it (`None` on Yrs): the generation its store
    /// holds, its changes in total and its changes since its last cut.
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_state_for_tests(
        &self,
    ) -> Result<Option<(crate::store::NativeGen, u64, u64)>> {
        let st = self.lock()?;
        let Some(g) = st.doc.native_gen() else {
            return Ok(None);
        };
        Ok(Some((
            g,
            st.doc.native_changes()?,
            st.doc.native_changes_since_cut(),
        )))
    }

    /// Whether the session's native doc is due a cut, and why (`None` on Yrs or when nothing
    /// is due).
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_due_for_tests(&self) -> Result<Option<super::super::CutDue>> {
        Ok(self.lock()?.doc.native_cut_due().map(|(due, _)| due))
    }

    /// The engine's heap figure for the session's native doc (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_heap_for_tests(&self) -> Result<Option<u64>> {
        Ok(self.lock()?.doc.native_heap_bytes())
    }

    /// The cut cadence the session's native doc runs under (`None` on Yrs).
    #[cfg(feature = "native")]
    pub(crate) fn native_cut_cadence_for_tests(&self) -> Result<Option<super::super::CutCadence>> {
        Ok(self.lock()?.doc.native_cut_cadence())
    }
}

/// Whether `bytes` are a text-only disk replica's stored form.
pub(crate) fn is_text_replica_for_tests(bytes: &[u8]) -> bool {
    super::text_replica::is_text_replica(bytes)
}
