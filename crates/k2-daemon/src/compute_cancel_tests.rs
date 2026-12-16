//! 0.47.6 (prd-compute-care-0476 item 4, NEON's review): who cancelled a
//! job, through `cancel_one_why` and a split run's end.

use super::*;
use crate::compute_ws::tests::job_on;
use k2_core::compute::cancel_info::{source, CancelInfo};

fn node(conn: &rusqlite::Connection) {
    store::insert_pending_node(conn, "n1", "n1", "fp", "pem", &BTreeMap::new(), "owner", "123456", 1).expect("node");
}

fn running(id: &str) -> store::JobRow {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let j = job_on(&conn, id, "n1");
    assert!(store::assign_if_queued(&conn, &j.id, 20).expect("assign"));
    let _ = store::set_job_state(&conn, &j.id, JobState::Running, None, None, 21);
    store::job_by_id(&conn, &j.id).expect("row")
}

fn row(id: &str) -> store::JobRow {
    store::job_by_id(&k2_core::db::shared().lock(), id).expect("row")
}

fn agent() -> Who {
    Who::Agent { project_id: "ws".into(), session_id: "sess-other".into() }
}

/// P1-2: a second cancel (another caller, no --why) never rewrites the
/// first one's who and why. P1-4: the requester's refused cancel (no
/// --force on a started job) leaves no mark; its taking one does.
#[test]
fn the_first_cancel_says_who_and_a_refused_one_marks_nothing() {
    let _db = k2_core::db::scoped_for_test();
    node(&k2_core::db::shared().lock());
    // `job_on`'s requester is "owner".
    let j = running("aaaa11110123456789abcdef01234567");
    let e = cancel_one_why(&Who::Owner, &j, true, Some("only if queued")).expect_err("a started job without --force");
    assert_eq!(e.code, JOB_STARTED);
    let r = row(&j.id);
    assert_eq!((r.ctl.cancel.as_ref(), r.ctl.cancelled_by_requester), (None, false), "a refused cancel leaves nothing: {:?}", r.ctl);
    cancel_one_why(&agent(), &j, false, Some("hotfix needs the node")).expect("forced");
    cancel_one_why(&Who::Owner, &j, false, None).expect("forced again");
    let r = row(&j.id);
    let c = r.ctl.cancel.clone().expect("a record");
    assert_eq!((c.by.as_str(), c.source.as_str(), c.why.as_deref()), ("agent:ws", source::API, Some("hotfix needs the node")), "{c:?}");
    assert!(r.ctl.cancelled_by_requester, "the requester's own forced cancel took");
    // A supersede's record stays when someone then cancels the job.
    let k = running("bbbb22220123456789abcdef01234567");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let ctl = store::JobCtl { replaced_by: Some("newjob99".into()), cancel: Some(CancelInfo::superseded("agent:ws", 5, "newjob99", "ci/main")), ..Default::default() };
        store::set_job_ctl(&conn, &k.id, &ctl).expect("ctl");
    }
    cancel_one_why(&Who::Owner, &row(&k.id), false, Some("later")).expect("forced");
    let r = row(&k.id);
    assert_eq!((r.ctl.cancel.as_ref().map(|c| c.source.as_str()), r.ctl.replaced_by.as_deref()), (Some(source::SUPERSEDE), Some("newjob99")));
}

/// P1-3: a split run whose shards were cancelled ends with their record.
#[test]
fn a_cancelled_split_run_says_who_cancelled_it() {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    node(&db.lock());
    let parent = "cccc33330123456789abcdef01234567";
    let kids = ["cccc33330123456789abcdef0000a001", "cccc33330123456789abcdef0000a002"];
    {
        let conn = db.lock();
        job_on(&conn, parent, "n1");
        let ctl = store::JobCtl { shards: kids.iter().map(|k| k.to_string()).collect(), ..Default::default() };
        store::set_job_ctl(&conn, parent, &ctl).expect("parent");
        for (i, k) in kids.iter().enumerate() {
            job_on(&conn, k, "n1");
            let ctl = store::JobCtl { shard: Some(store::ShardRef { parent: parent.into(), index: i as u32 + 1, of: 2 }), ..Default::default() };
            store::set_job_ctl(&conn, k, &ctl).expect("kid");
        }
    }
    let rec = CancelInfo::new("login:pat", 30, source::API, Some("rc.6"));
    for k in kids {
        let conn = db.lock();
        assert!(store::cancel_if_queued(&conn, k, 30).expect("cancel"));
        k2_core::compute::cancel_info::take(&conn, k, rec.clone(), false);
    }
    crate::compute_shards::child_ended(parent);
    let r = row(parent);
    assert_eq!((r.state.as_str(), r.ctl.cancel.as_ref()), ("cancelled", Some(&rec)), "{:?}", r.ctl);
    assert_eq!(k2_core::compute::cancel_info::view(&r).expect("shown")["why"], "rc.6");
    // NEON re-check: a retry reopens the run; its old record goes with it,
    // so the next cancel's record is the one it ends with.
    {
        let conn = db.lock();
        let mut ctl = r.ctl.clone();
        ctl.cancelled_by_requester = true;
        store::set_job_ctl(&conn, parent, &ctl).expect("mark");
        store::set_parent_running(&conn, parent).expect("reopen");
    }
    let r = row(parent);
    assert_eq!((r.state.as_str(), r.ctl.cancel.as_ref(), r.ctl.cancelled_by_requester), ("running", None, false), "{:?}", r.ctl);
}
