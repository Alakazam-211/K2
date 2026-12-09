//! A session's purge of a doc on the native engine (a Beta). The kit's tables are purged as for
//! a Yrs doc (`live/purge.rs`); what differs is the doc's own state. A Yrs doc keeps no deleted
//! content (it is re-encoded with garbage collection on); a native doc's records keep it, for
//! history, until a purge erases it. So a purge of a native doc, whatever its scope, has the
//! engine erase **every deleted element** of the doc's text, everywhere its records hold it
//! (the native engine purges deleted records), leaving its live text as it is, as on Yrs:
//!
//! - the engine's purge is one change: the session logs it as a change of no text by the
//!   purging owner (a log row naming its position, and a change row with an empty record);
//! - its record, the rewrites of every earlier record that held erased content, its marker(s),
//!   the log and change rows and the kit's purge of its tables are written in **one** store
//!   transaction (`DocStore::commit_native_purge`): a process that stops part-way leaves all of it
//!   or none;
//! - after the engine's purge, and before anything is written, the doc must hold no deleted
//!   bytes (its content bytes equal its live text's); a doc that still does is refused, and
//!   the staged purge is dropped by reloading the doc from its store, nothing written;
//! - another live instance of the doc refuses it (`MPC-E523` `purge_doc_open`), nothing
//!   written.
//!
//! Under the native engine's host durability contract, a purge's rewrites are durable before its
//! marker. redb's single write transaction makes the records, rewrites, markers and the MAC'd
//! generation row commit together, and the load reads them in one read transaction and
//! cross-checks the row's count and bytes, so the kit's keyed load never sees a torn purge or a
//! torn record short of a damaged file. (The purge's transaction: `DocStore::commit_native_purge`,
//! from its `begin_barrier` to its one `commit`; the load: `DocStore::native_snapshot`, its
//! `begin_read` and `cross_check`.) The engine refuses the doc's edits from its purge until the
//! purge's store switch is released, which the doc does when the session reports that commit
//! (`NativeDoc::committed`, through `native_committed`); on a failed commit the session loads
//! the doc again from its store, which opens ready for edits.

use super::*;
use crate::store::{DocPurge, PurgeCounts};

impl Session {
    /// The store part of a purge of native doc `st.doc` by member `i` (module docs): returns
    /// what the purge of the kit's tables did and the blobs it released, as
    /// [`DocStore::purge_doc`] does for a Yrs doc. `i` is the purging owner's position in
    /// `st.members` as it is now, after an erasure removed the erased person's connections:
    /// the purge is logged under that member's pid, client, surface and author kind.
    #[cfg(feature = "native")]
    pub(super) fn purge_native_records(
        &self,
        st: &mut State,
        store: &Arc<DocStore>,
        i: usize,
        purge: &DocPurge<'_>,
        now: u64,
    ) -> Result<(PurgeCounts, Vec<crate::store::PurgedBlob>)> {
        let (client, by, via, author_kind) = {
            let m = &st.members[i];
            (
                m.client,
                m.p.pid.clone(),
                m.p.via.clone(),
                self.author_kind(m.p.kind.into()),
            )
        };
        let staged = match st.doc.native_purge_deleted(client) {
            Ok(s) => s,
            Err(e) => {
                // a refused erasure: the doc is loaded again as its store holds it, then the
                // refusal returned (the published engine already rolls a refused local purge back,
                // so this reload changes nothing it can see; it stays as the kit's own guarantee)
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        if !staged {
            // nothing deleted: the kit's tables alone, in one transaction
            return Ok(store.purge_doc(self.doc_id, purge)?);
        }
        // every deleted byte erased: the doc holds its live text and nothing else
        let live: u64 = st.texts.iter().map(|(_, t)| t.len() as u64).sum();
        let held = st.doc.native_doc_bytes()?;
        if held != live {
            let e = DocError::Malformed(format!(
                "a native purge left {} deleted bytes the doc's records hold",
                held.saturating_sub(live)
            ));
            self.recover(st, &e.to_string());
            return Err(e.into());
        }
        let (records, positions) = st.doc.native_pending()?;
        let mut entries = Vec::new();
        let mut changes = Vec::new();
        for at in positions.iter().flatten() {
            entries.push(LogEntry {
                author: by.clone(),
                client,
                at_ms: now,
                via: via.clone(),
                body: crate::store::EntryBody::Native(crate::store::NativeRef { at: *at }),
                on_behalf_of: None,
            });
            changes.push(NewChange {
                info: ChangeInfo {
                    author_kind,
                    ..ChangeInfo::new(ChangeKind::Edit, &by, &via, now)
                },
                record: RevertRecord {
                    author: by.clone(),
                    on_behalf_of: None,
                    at_ms: now,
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
        let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let gens = st.doc.native_gens_key()?;
        let written = {
            let engine = st.doc.native_engine()?;
            let Some(p) = engine.pending_purge() else {
                return Err(DocError::Malformed("a native purge staged no records".into()).into());
            };
            store.commit_native_purge(
                self.doc_id,
                &crate::store::NativePurgeWrite {
                    entries: &entries,
                    changes: &changes,
                    records: &refs,
                    split: p.split,
                    rewrites: &p.rewrites,
                    purge,
                    hold: p.hold,
                    key: &gens,
                    expected: p.from,
                },
            )
        };
        let done = match written {
            Ok(d) => d,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        // a store out of step with the doc (`NativeDoc::committed`): loaded again from it
        if let Err(e) = self.native_committed(st, done.gen) {
            self.recover(st, &e.to_string());
            return Err(e);
        }
        if let Some(&last) = done.seqs.last() {
            st.version = last;
            for &seq in &done.seqs {
                st.authors.push_back((seq, by.clone()));
            }
            while st.authors.len() > AUTHORS_KEPT {
                st.authors.pop_front();
            }
        }
        Ok((done.counts, done.released))
    }

    /// Without the native engine no doc is native: never reached.
    #[cfg(not(feature = "native"))]
    pub(super) fn purge_native_records(
        &self,
        _: &mut State,
        _: &Arc<DocStore>,
        _: usize,
        _: &DocPurge<'_>,
        _: u64,
    ) -> Result<(PurgeCounts, Vec<crate::store::PurgedBlob>)> {
        Err(
            DocError::Malformed("a native purge on a build without the native engine".into())
                .into(),
        )
    }
}
