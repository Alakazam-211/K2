//! `compute_stall`'s unit tests.

use super::*;
use std::time::Duration;

use crate::compute_ws::{test_sink_peek, test_sink_register, test_sink_take};

fn feats(f: &[&str]) -> Vec<String> {
    f.iter().map(|s| s.to_string()).collect()
}

/// 0.47.6: a node that offers `stall-alert` warns itself (it sees the
/// CPU), so this server's output-only watch never warns about its jobs,
/// even 26 min into a 30 min window; any other node keeps the watch.
#[test]
fn the_sweep_leaves_a_stall_alert_nodes_jobs_to_the_node() {
    let w = |q: i64, f: &[&str]| sweep_warns(q, 1800, Some(feats(f).as_slice()));
    assert_eq!(w(1560, &["stall", FEATURE_STALL_CPU, FEATURE_STALL_ALERT]), None, "the node decides");
    assert_eq!(w(1560, &["stall", FEATURE_STALL_CPU]), Some(true), "an older CPU-aware node: as before");
    assert_eq!(w(1560, &["stall"]), Some(false), "an output-only node: as before");
    assert_eq!(w(1400, &["stall"]), None, "before the warning point");
    assert_eq!(w(1800, &["stall"]), None, "past the limit the node has ended it");
    // A node that just reattached (online, no offer yet): no warning on
    // a guess, since it may be one that warns itself.
    assert_eq!(sweep_warns(1560, 1800, None), None, "no offer yet: nothing decided");
    assert_eq!(WELCOME_FEATURES, &[FEATURE_STALL_ALERT], "the server says it takes the frame");
}

/// CE-10: the warning goes out 5 min before the limit (half of a
/// short one), once, in words that teach the flag.
#[test]
fn stall_warning_timing_and_words() {
    assert_eq!(stall_warn_after(1800), 1500);
    assert_eq!(stall_warn_after(240), 120);
    assert_eq!(
        stall_warning_text("ab12cd34ffff", 1560, 1800, false),
        format!(
            "[compute] job ab12cd34 has printed nothing for about 26m00s; it ends at 30m00s of silence. A quiet job that is still working: pass --stall-timeout off (or a longer one) next time. {} compute get ab12cd34",
            k2_core::brand::CLI_NAME
        )
    );
    assert!(stall_warning_text("ab12cd34ffff", 1560, 1800, true).contains("unless it is using CPU"));
    let w = StallWarning { job_id: "ab12cd34ffff".into(), generation: 1, quiet_secs: 1600, idle_secs: 1500, stall_secs: 1800, cpu_known: true };
    assert_eq!(
        node_stall_warning_text("ab12cd34ffff", &w, 1800),
        format!(
            "[compute] job ab12cd34 has printed nothing and used no CPU for about 25m00s; it ends at 30m00s of both. A quiet job that is still working: pass --stall-timeout off (or a longer one) next time. {} compute get ab12cd34",
            k2_core::brand::CLI_NAME
        )
    );
    let blind = StallWarning { cpu_known: false, ..w };
    assert!(node_stall_warning_text("ab12cd34ffff", &blind, 1800).contains("its node can't read its CPU"));
}

/// 0.47.6: a node's `stall_warning` tells the job's session once per
/// attempt and marks it warned; a repeat, another node's frame, a stale
/// generation and a job with no stall limit say nothing.
#[test]
fn a_node_stall_warning_tells_the_session_once() {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    {
        let conn = db.lock();
        store::insert_pending_node(&conn, "n1", "n1", "fp", "pem", &std::collections::BTreeMap::new(), "owner", "123456", 1).expect("node");
    }
    let mk = |id: &str, sid: &str, stall: Option<u64>| {
        let conn = db.lock();
        let j = crate::compute_ws::tests::job_on(&conn, id, "n1");
        conn.execute(
            "UPDATE compute_jobs SET session_id = ?2, detach = 1, state = 'running', started_at = 20, plan_json = json_set(plan_json, '$.stall_secs', ?3) WHERE id = ?1",
            rusqlite::params![j.id, sid, stall.map(|s| s as i64)],
        )
        .expect("running");
        store::job_by_id(&conn, &j.id).expect("row")
    };
    let sid = "sess-stall-node";
    test_sink_register(sid);
    let j = mk("aaaaaaaa0123456789abcdef01234567", sid, Some(1800));
    assert_eq!(j.plan().and_then(|p| p.stall_secs), Some(1800));
    let w = |job: &str, generation: u32| StallWarning { job_id: job.into(), generation, quiet_secs: 1500, idle_secs: 1500, stall_secs: 1800, cpu_known: true };
    let g = j.generation as u32;
    on_stall_warning("n2", w(&j.id, g));
    on_stall_warning("n1", w(&j.id, g + 1));
    std::thread::sleep(Duration::from_millis(200));
    assert!(test_sink_peek(sid).is_empty(), "another node's frame and a stale attempt's say nothing");
    assert_eq!(store::job_by_id(&db.lock(), &j.id).expect("row").ctl.stall_warned_gen, None);

    on_stall_warning("n1", w(&j.id, g));
    let t0 = std::time::Instant::now();
    while test_sink_peek(sid).is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "the session is told");
        std::thread::sleep(Duration::from_millis(20));
    }
    on_stall_warning("n1", w(&j.id, g));
    std::thread::sleep(Duration::from_millis(200));
    let got = test_sink_take(sid);
    assert_eq!(got.len(), 1, "once per attempt: {got:?}");
    assert!(got[0].contains("has printed nothing and used no CPU for about 25m00s"), "{}", got[0]);
    assert_eq!(store::job_by_id(&db.lock(), &j.id).expect("row").ctl.stall_warned_gen, Some(j.generation));

    let sid2 = "sess-stall-none";
    test_sink_register(sid2);
    let off = mk("bbbbbbbb0123456789abcdef01234567", sid2, None);
    on_stall_warning("n1", w(&off.id, off.generation as u32));
    std::thread::sleep(Duration::from_millis(200));
    assert!(test_sink_take(sid2).is_empty(), "a job with no stall limit is never warned");
}
