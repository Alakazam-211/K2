//! Rows of the native engine's store switches (feature `native`; `engine/native.rs`'s module
//! docs: store switches): a purge, a relayed purge's rewrite and a cut's adoption each open a
//! switch, and the engine refuses the doc's head-changing calls (`MPCE-E584`) until the kit
//! releases it, which the kit does only once the new generation is durable: a stored doc's purge
//! at the host's commit of it ([`NativeDoc::committed`]), a cut after
//! [`DocStore::commit_native_cut`], a new stored doc's first cut after its first generation's
//! write ([`DocStore::put_native_store`]), and a doc whose records are in memory at once. So no
//! flow of the kit leaves a doc refusing its next edit.
//!
//! Plants (`MPC_ADAPTER_PLANT`), each caught alone by exactly its rows here, at their own
//! asserts: `purge-switch-never-released` (the doc refuses the edit after the purge's commit;
//! the trace lacks the release), `purge-switch-released-at-stage` (the edit before the commit is
//! taken; the release precedes the commit), `cut-switch-never-released` (the edit after a cut is
//! refused), `cut-switch-released-before-commit` (the release precedes the store's write). The
//! session's row is `session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken`.

use super::native_cut::{CutWritten, CUT_TRACE};
use super::native_purge::{Written, PURGE_TRACE};
use super::native_purge_tests::commit_purge;
use super::native_tests::{commit_pending, keys, single, stored, text, TmpDir, S};
use crate::doc::DocError;
use crate::engine::adapter_plant::{under, AdapterPlant};
use crate::engine::{EngineDoc, Made, NativeDoc};

/// The text once `SECRET` is purged from [`purge_ready`]'s doc.
const WANT: &str = "keep  keep\nmore\n";

/// A stored native doc with two edits by two clients committed, the first holding `SECRET`.
fn purge_ready(t: &TmpDir) -> (std::sync::Arc<super::DocStore>, super::DocId, NativeDoc) {
    let (s, id, mut d) = stored(t);
    d.edit_as(2, &text(0, 0, "keep SECRET keep\n")).unwrap();
    d.edit_as(3, &text(17, 17, "more\n")).unwrap();
    commit_pending(&s, id, &mut d);
    (s, id, d)
}

/// Purge the live span `SECRET` as client 4.
fn purge_secret(d: &mut NativeDoc) {
    let at = d.text("t").unwrap().find("SECRET").unwrap();
    d.purge(4, &[("t", at..at + "SECRET".len())]).unwrap();
}

/// Whether an edit was refused by the engine's store switch (`MPCE-E584`).
fn e584(r: &Result<Made, DocError>) -> bool {
    matches!(
        r,
        Err(DocError::Engine {
            code: "MPCE-E584",
            ..
        })
    )
}

/// A purge's trace ends with the store's commit, then the doc's one release of its switch.
fn released_after_commit(trace: &[Written]) -> bool {
    trace.ends_with(&[Written::Commit, Written::Switched])
        && trace.iter().filter(|w| **w == Written::Switched).count() == 1
}

/// Between a stored doc's purge and the host's commit of it, the doc refuses an edit with
/// `MPCE-E584`, nothing changed (its text and its pending records as they were); after the
/// commit the next edit is taken, and the store holds both. Plants: `purge-switch-never-released`
/// fails at "after the purge's commit is taken"; `purge-switch-released-at-stage` at "refused
/// MPCE-E584".
#[test]
fn an_edit_between_a_purge_and_its_commit_is_refused_then_taken() {
    under(AdapterPlant::PurgeSwitchNeverReleased, || {
        under(AdapterPlant::PurgeSwitchReleasedAtStage, || {
            let t = TmpDir::new("switch-purge");
            let (s, id, mut d) = purge_ready(&t);
            purge_secret(&mut d);
            let (text0, pending0) = (d.text("t").unwrap(), d.pending_records());
            let r = d.edit_as(2, &text(0, 0, "early "));
            assert!(
                e584(&r),
                "row: an edit before the purge's commit is refused MPCE-E584: {:?}",
                r.err()
            );
            assert_eq!(
                d.text("t").unwrap(),
                text0,
                "row: the refused edit changed no text"
            );
            assert_eq!(
                d.pending_records(),
                pending0,
                "row: the refused edit kept no record"
            );
            commit_purge(&s, id, &mut d).expect("control: the purge commits");
            let r = d.edit_as(2, &text(0, 0, "late "));
            assert!(
                r.is_ok(),
                "row: an edit after the purge's commit is taken: {:?}",
                r.err()
            );
            commit_pending(&s, id, &mut d);
            drop(d);
            let (key, store_secret) = keys(0);
            let back = NativeDoc::from_store(&S, key, store_secret, s, id).unwrap();
            assert_eq!(
                back.text("t").unwrap(),
                format!("late {WANT}"),
                "row: the store holds the purge and the edit after it"
            );
        })
    });
}

/// The kit releases a stored doc's purge switch once, after the store's commit of the purge
/// (`Written::Switched` after `Written::Commit`, in one trace). Plants:
/// `purge-switch-never-released` (no release) and `purge-switch-released-at-stage` (the release
/// before the purge's first write) each fail at the trace.
#[test]
fn a_purges_switch_is_released_after_its_commit() {
    under(AdapterPlant::PurgeSwitchNeverReleased, || {
        under(AdapterPlant::PurgeSwitchReleasedAtStage, || {
            let t = TmpDir::new("switch-purge-trace");
            let (s, id, mut d) = purge_ready(&t);
            PURGE_TRACE.take();
            purge_secret(&mut d);
            commit_purge(&s, id, &mut d).expect("control: the purge commits");
            let trace = PURGE_TRACE.take();
            assert!(
                released_after_commit(&trace),
                "row: the purge's switch released once, after the store's commit: {trace:?}"
            );
        })
    });
}

/// A doc whose records are in memory (no store holds them) takes an edit right after a purge:
/// its records are replaced in place, so its switch is released at once. Plant
/// `purge-switch-never-released` fails at the edit.
#[test]
fn a_purge_of_a_doc_no_store_holds_takes_the_next_edit() {
    under(AdapterPlant::PurgeSwitchNeverReleased, || {
        let mut d = single(1);
        d.edit_as(2, &text(0, 0, "keep SECRET keep\n")).unwrap();
        purge_secret(&mut d);
        let r = d.edit_as(2, &text(0, 0, ">"));
        assert!(
            r.is_ok(),
            "row: an edit after a purge of a doc no store holds is taken: {:?}",
            r.err()
        );
        assert_eq!(d.text("t").unwrap(), ">keep  keep\n", "row: the text");
    });
}

/// A new doc begins cut, stored ([`NativeDoc::new_stored`]) or in memory
/// ([`NativeDoc::new_detached`]): its first edit is taken. Plant `cut-switch-never-released`
/// fails at the first edit.
#[test]
fn a_new_doc_takes_edits_after_its_first_cut() {
    under(AdapterPlant::CutSwitchNeverReleased, || {
        let t = TmpDir::new("switch-new");
        let (s, id, mut d) = stored(&t);
        let r = d.edit_as(2, &text(0, 0, "one\n"));
        assert!(
            r.is_ok(),
            "row: an edit after the kit's cut is taken (new stored doc): {:?}",
            r.err()
        );
        commit_pending(&s, id, &mut d);
        let mut m = single(1);
        let r = m.edit_as(2, &text(0, 0, "one\n"));
        assert!(
            r.is_ok(),
            "row: an edit after the kit's cut is taken (new doc in memory): {:?}",
            r.err()
        );
        let base = m
            .recut_detached()
            .expect("control: the doc in memory cut again");
        assert!(base > 0, "control: the cut folds the edit");
        let r = m.edit_as(2, &text(4, 4, "two\n"));
        assert!(
            r.is_ok(),
            "row: an edit after the kit's cut is taken (doc in memory cut again): {:?}",
            r.err()
        );
        assert_eq!(m.text("t").unwrap(), "one\ntwo\n");
    });
}

/// A stored doc takes its next edit after each of the kit's cuts: [`NativeDoc::cut`], the
/// queue's [`NativeDoc::cut_at_idle`] and [`NativeDoc::cut_on_unload`]; the store reloads with
/// every edit. Plant `cut-switch-never-released` fails at the first edit after a cut.
#[test]
fn a_stored_doc_takes_edits_after_each_kind_of_cut() {
    under(AdapterPlant::CutSwitchNeverReleased, || {
        let t = TmpDir::new("switch-cuts");
        let (s, id, mut d) = stored(&t);
        let mut want = String::new();
        for how in ["direct", "idle", "unload"] {
            let line = format!("{how}\n");
            let at = want.len();
            let r = d.edit_as(2, &text(at, at, &line));
            assert!(
                r.is_ok(),
                "row: an edit after the kit's cut is taken (before the {how} cut): {:?}",
                r.err()
            );
            want.push_str(&line);
            commit_pending(&s, id, &mut d);
            let gen = match how {
                "direct" => d.cut().map(Some),
                "idle" => d.cut_at_idle(),
                _ => d.cut_on_unload(),
            };
            assert!(
                matches!(gen, Ok(Some(_))),
                "control: the {how} cut ran: {gen:?}"
            );
            let at = want.len();
            let r = d.edit_as(3, &text(at, at, "x\n"));
            assert!(
                r.is_ok(),
                "row: an edit after the kit's cut is taken (after the {how} cut): {:?}",
                r.err()
            );
            want.push_str("x\n");
            commit_pending(&s, id, &mut d);
        }
        drop(d);
        let (key, store_secret) = keys(0);
        let back = NativeDoc::from_store(&S, key, store_secret, s, id).unwrap();
        assert_eq!(
            back.text("t").unwrap(),
            want,
            "row: the store holds every edit"
        );
    });
}

/// The kit releases a cut's switch once, after the store's commit of its new generation: a new
/// stored doc's after its first generation's write, a later cut's after
/// [`DocStore::commit_native_cut`]. Plant `cut-switch-released-before-commit` fails at the first
/// trace.
#[test]
fn a_cuts_switch_is_released_after_the_stores_commit() {
    under(AdapterPlant::CutSwitchReleasedBeforeCommit, || {
        let t = TmpDir::new("switch-cut-trace");
        CUT_TRACE.take();
        let (s, id, mut d) = stored(&t);
        let first = CUT_TRACE.take();
        assert_eq!(
            first,
            [CutWritten::FirstGeneration, CutWritten::Switched],
            "row: the first cut's switch released after the store's write"
        );
        d.edit_as(2, &text(0, 0, "one\n"))
            .expect("control: the edit");
        commit_pending(&s, id, &mut d);
        d.cut().expect("control: the cut");
        let trace = CUT_TRACE.take();
        assert_eq!(
            trace,
            [CutWritten::Commit, CutWritten::Switched],
            "row: the cut's switch released after the store's commit"
        );
    });
}
