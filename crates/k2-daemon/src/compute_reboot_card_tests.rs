//! The reboot card and the release guard (prd-compute-care-0476 6a), on a
//! scoped DB with fake live offers (never a real node, never a real Thread).

use std::collections::{BTreeMap, HashMap};

use k2_core::ci::{self as ci, run_state};
use k2_core::compute::proto::crypto;
use k2_core::compute::proto::frames::{self, Control, JobLimits, Offer, Plan, Refusal};
use k2_core::compute::proto::health::{ExecutorFact, Health, Updates};
use k2_core::compute::proto::host::HostFacts;
use k2_core::compute::proto::refusal::FOREIGN_LOCK;
use k2_core::compute::reboot_round::{answer, SETTLE_SECS};
use rusqlite::Connection;

use super::*;

const NOW: i64 = 2_000_000_000;

struct Fx {
    _db: k2_core::db::TestDbGuard,
    ws: String,
}

/// A scoped DB, a workspace the alerts go to.
fn fx() -> Fx {
    let db = k2_core::db::scoped_for_test();
    let ws = format!("ws-reboot-{}", crypto::random_id().unwrap());
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![ws, format!("it-{ws}"), format!("/tmp/k2-reboot-test/{ws}")],
    )
    .unwrap();
    admin::set_setting(&conn, admin::ALERTS_TO, Some(&ws), "owner", 1).unwrap();
    Fx { _db: db, ws }
}

fn with_conn<T>(f: impl FnOnce(&Connection) -> T) -> T {
    let h = k2_core::db::shared();
    let conn = h.lock();
    f(&conn)
}

fn add_node(conn: &Connection, id: &str) {
    store::insert_pending_node(conn, id, &format!("box-{id}"), &format!("fp-{id}"), "pem", &BTreeMap::new(), "owner", "123456", 1).unwrap();
    store::confirm_node(conn, id, "owner", 2).unwrap();
}

/// A health report from boot `boot`; `reboot`: its update list says so.
fn health(boot: &str, reboot: bool) -> Health {
    Health {
        at: NOW,
        boot_id: boot.into(),
        executor: ExecutorFact { reachable: true, ..Default::default() },
        updates: Some(Updates { pending: Some(1), security: Some(0), reboot_required: Some(reboot), checked_at: 1, source: "apt".into() }),
        ..Default::default()
    }
}

fn offer(boot: &str, reboot: bool, refusal: Option<Refusal>) -> Offer {
    Offer {
        share: None,
        revision: 1,
        control: Control::Active,
        control_by: None,
        control_at: None,
        availability: frames::Availability { ok: true, reasons: vec![] },
        caps: frames::Caps { cpu_millis: 8000, mem_bytes: 1 << 34, disk_budget_bytes: 1 << 36, hard: true, gpus: 0 },
        free: frames::Free { cpu_millis: 8000, mem_bytes: 1 << 34, disk_free_bytes: 1 << 38, gpus: 0 },
        slots: vec![],
        running: 0,
        parallel_max: 2,
        refusal,
        labels: Default::default(),
        tools: Default::default(),
        protocol: 12,
        boot_id: boot.into(),
        ledger_id: "l".into(),
        node_version: "0.47.6".into(),
        features: vec![],
        host: Some(HostFacts { os: "linux".into(), arch: "x86_64".into(), reboot_required: reboot, ..Default::default() }),
        pkg: None,
        sim: None,
    }
}

/// Fake live sessions: node id → (connected, offer). Others are offline.
type Lives = HashMap<String, (bool, Option<Offer>)>;

fn tick(now: i64, lives: &Lives) {
    tick_with(now, &|id| lives.get(id).cloned().unwrap_or((false, None)));
}

fn guard(lives: &Lives) -> Option<String> {
    with_conn(|c| guard::release_active_with(c, &|id| lives.get(id).cloned().unwrap_or((false, None))))
}

fn names_on(card: &(String, J)) -> usize {
    card.1["nodes"].as_array().expect("nodes param").len()
}

fn job(conn: &Connection, id: &str, node: &str, ws: &str, tier: &str, for_version: Option<&str>) {
    let plan = Plan {
        class: None,
        session_id: None,
        est_secs: None,
        est_p90_secs: None,
        ws_max_running: None,
        job_id: id.into(),
        node_id: node.into(),
        workspace_id: ws.into(),
        workspace_label: ws.into(),
        requested_by: format!("agent:{ws}"),
        argv: vec!["true".into()],
        env: BTreeMap::new(),
        cwd: None,
        limits: JobLimits { max_secs: 3600, cpu_millis: Some(1000), mem_bytes: Some(1 << 30), disk_bytes: 1, log_cap_bytes: 1 },
        src: None,
        exclusive: false,
        created_at: 1,
        needs: Vec::new(),
        artifacts: Vec::new(),
        stall_secs: None,
        secret_env: Vec::new(),
        tier: None,
        cache: None,
        src_path: None,
        submitter: None,
        submitter_max_running: None,
        packages: Vec::new(),
        git_access: Vec::new(),
        receipt_v: None,
        gpu: None,
        gpu_mem: None,
        cache_commit: None,
        cache_ref: None,
        setup: Vec::new(),
        cpus_burst: None,
        provenance: None,
        network: None,
        userns: false,
        no_addr_filter: false,
        vm: None,
        with: Vec::new(),
    };
    let ctl = store::JobCtl { for_version: for_version.map(str::to_string), retries: 1, ..Default::default() };
    store::insert_job(conn, &store::NewJob { plan: &plan, client_job_id: id, session_id: None, request_sha256: "h", detach: false, retry_interrupted: false, ctl }).unwrap();
    conn.execute("UPDATE compute_jobs SET tier = ?2, state = 'running' WHERE id = ?1", rusqlite::params![id, tier]).unwrap();
}

/// Six nodes whose updates need a reboot: no per-node alert at all, one
/// card naming all six; the same six stay quiet; a seventh asks once more.
#[test]
fn six_nodes_raise_one_card_and_no_per_node_alerts() {
    let f = fx();
    let ids: Vec<String> = (1..=6).map(|i| format!("n{i}")).collect();
    with_conn(|c| ids.iter().for_each(|id| add_node(c, id)));
    for id in &ids {
        crate::compute_admin::on_health(id, health("b1", true));
    }
    let alerts = crate::compute_admin::test_seams::take_messages(&f.ws);
    assert!(alerts.is_empty(), "a pending reboot is no alert of its own: {alerts:?}");

    let lives = Lives::new();
    tick(NOW, &lives);
    let cards = test_seams::take_cards(&f.ws);
    assert_eq!(cards.len(), 1, "one card, not six: {cards:?}");
    assert_eq!(names_on(&cards[0]), 6);
    for id in &ids {
        assert!(cards[0].0.contains(&format!("box-{id}")), "{}", cards[0].0);
    }
    assert!(cards[0].0.starts_with("6 compute nodes need a reboot"), "{}", cards[0].0);
    for t in [NOW + 60, NOW + 120, NOW + 3600] {
        tick(t, &lives);
    }
    assert!(test_seams::take_cards(&f.ws).is_empty(), "the same six: quiet");

    with_conn(|c| add_node(c, "n7"));
    crate::compute_admin::on_health("n7", health("b1", true));
    tick(NOW + 7200, &lives);
    let cards = test_seams::take_cards(&f.ws);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(names_on(&cards[0]), 7, "a seventh node asks again, with every node");
    let events: i64 = with_conn(|c| c.query_row("SELECT COUNT(*) FROM compute_events WHERE kind = 'reboot_card'", [], |r| r.get(0)).unwrap());
    assert_eq!(events, 2, "each card is audited once");
}

/// A live offer's host flag counts; a health report from before the
/// node's current boot does not; a node shared with this server (a
/// tenant: its owner's to reboot) never joins the list.
#[test]
fn the_pending_list_reads_the_live_offer_and_this_boot_only() {
    let _f = fx();
    with_conn(|c| ["live", "old", "same", "tenant", "clean"].iter().for_each(|id| add_node(c, id)));
    with_conn(|c| {
        admin::store_health(c, "old", NOW, &health("boot-before", true)).unwrap();
        admin::store_health(c, "same", NOW, &health("boot-now", true)).unwrap();
        admin::store_health(c, "tenant", NOW, &health("b", true)).unwrap();
        admin::store_health(c, "clean", NOW, &health("boot-now", false)).unwrap();
        store::set_tenant_of(c, "tenant", "another server").unwrap();
        assert!(store::node_by_id(c, "tenant").unwrap().is_tenant());
    });
    let mut lives = Lives::new();
    lives.insert("live".into(), (true, Some(offer("boot-now", true, None))));
    lives.insert("old".into(), (true, Some(offer("boot-now", false, None))));
    lives.insert("same".into(), (true, Some(offer("boot-now", false, None))));
    lives.insert("tenant".into(), (true, Some(offer("b", true, None))));
    lives.insert("clean".into(), (true, Some(offer("boot-now", false, None))));
    let got = with_conn(|c| pending_with(c, &|id| lives.get(id).cloned().unwrap_or((false, None))));
    let mut ids: Vec<&str> = got.iter().map(|n| n.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["live", "same"]);
    assert!(got.iter().all(|n| n.online));
}

/// Every release signal holds the card, a waiting card comes down when
/// a release starts, and the card comes once the release has settled.
#[test]
fn no_card_while_a_release_is_active_then_one_after_it() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "rel");
        add_node(c, "spare");
        k2_core::compute::server_labels::change(c, "rel", &["release".into()], &[], "owner", 1).unwrap();
        admin::store_health(c, "spare", NOW, &health("b", true)).unwrap();
    });
    let mut lives = Lives::new();
    assert_eq!(guard(&lives), None, "nothing running: no release");

    // 1. A release CI run.
    let sha = "a".repeat(40);
    with_conn(|c| {
        ci::insert_run(
            c,
            &ci::NewRun { id: "0123456789abcdef", workspace_id: &f.ws, sha: &sha, git_ref: None, trigger: "manual", state: run_state::RUNNING, detail: None, created_by: "owner", tier: "ci", statuses: None, at: 5 },
        )
        .unwrap()
    });
    assert_eq!(guard(&lives), None, "a checks run is no release");
    with_conn(|c| k2_core::ci_release::mark_release(c, "0123456789abcdef", "1.0.0", "proj", &sha, "seat").unwrap());
    assert_eq!(guard(&lives).as_deref(), Some("release run 01234567 is running"));
    tick(NOW, &lives);
    assert!(test_seams::take_cards(&f.ws).is_empty(), "no card during a release run");
    assert_eq!(test_seams::take_take_downs(&f.ws), 1, "the release's first tick takes a waiting card down");
    tick(NOW + 60, &lives);
    assert_eq!(test_seams::take_take_downs(&f.ws), 0, "once");
    let err = run_card_with(answer::ACK, "owner", NOW + 61, &|id| lives.get(id).cloned().unwrap_or((false, None))).unwrap_err();
    assert!(err.starts_with("A release is running (release run 01234567 is running)"), "{err}");
    with_conn(|c| ci::set_run_state(c, "0123456789abcdef", run_state::PASSED, None, Some(NOW + 100)));

    // 2. A job for a version.
    with_conn(|c| job(c, "jobforversion000", "spare", &f.ws, "normal", Some("1.0.0")));
    assert_eq!(guard(&lives).as_deref(), Some("job jobforve for 1.0.0 is running"));
    tick(NOW + 120, &lives);
    with_conn(|c| c.execute("UPDATE compute_jobs SET state = 'done' WHERE id = 'jobforversion000'", []).unwrap());

    // 3. A CI job on a release node (a CI job elsewhere is no release).
    with_conn(|c| job(c, "cijobelsewhere00", "spare", &f.ws, "ci", None));
    assert_eq!(guard(&lives), None, "a CI job on a node without the release label");
    with_conn(|c| job(c, "cijobonrelease00", "rel", &f.ws, "ci", None));
    assert_eq!(guard(&lives).as_deref(), Some("CI job cijobonr is running on a release node"));
    tick(NOW + 180, &lives);
    with_conn(|c| c.execute("UPDATE compute_jobs SET state = 'done' WHERE id IN ('cijobelsewhere00', 'cijobonrelease00')", []).unwrap());

    // 4. A release lock: on a release node, or a lock path naming a release.
    lives.insert("spare".into(), (true, Some(offer("b", false, Some(Refusal::new(FOREIGN_LOCK, "another tool holds /var/tmp/vm-job.lock"))))));
    assert_eq!(guard(&lives), None, "another tool's lock on a plain node is no release");
    lives.insert("spare".into(), (true, Some(offer("b", false, Some(Refusal::new(FOREIGN_LOCK, "another tool holds /var/tmp/k2-release.lock"))))));
    assert_eq!(guard(&lives).as_deref(), Some("box-spare holds a release lock"));
    lives.insert("spare".into(), (true, Some(offer("b", false, None))));
    lives.insert("rel".into(), (true, Some(offer("r", false, Some(Refusal::new(FOREIGN_LOCK, "another tool holds /var/tmp/vm-job.lock"))))));
    assert_eq!(guard(&lives).as_deref(), Some("box-rel holds a release lock"), "any foreign lock on a release node");
    lives.insert("rel".into(), (false, Some(offer("r", false, Some(Refusal::new(FOREIGN_LOCK, "another tool holds /x.lock"))))));
    assert_eq!(guard(&lives), None, "a disconnected node's last offer holds nothing");
    lives.insert("rel".into(), (true, Some(offer("r", false, Some(Refusal::new(FOREIGN_LOCK, "another tool holds /x.lock"))))));
    let last = NOW + 240;
    tick(last, &lives);
    assert!(test_seams::take_cards(&f.ws).is_empty(), "no card through four kinds of release");
    assert_eq!(test_seams::take_take_downs(&f.ws), 0, "one release run of signals: taken down once");

    // The release ends: the card waits out the settle, then comes once.
    lives.insert("rel".into(), (true, Some(offer("r", false, None))));
    assert_eq!(guard(&lives), None);
    tick(last + 60, &lives);
    assert!(test_seams::take_cards(&f.ws).is_empty(), "settling");
    tick(last + SETTLE_SECS, &lives);
    let cards = test_seams::take_cards(&f.ws);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(cards[0].0.contains("box-spare") && cards[0].0.contains("No release is running."), "{}", cards[0].0);
    tick(last + SETTLE_SECS + 60, &lives);
    assert!(test_seams::take_cards(&f.ws).is_empty());
}

/// The answers: the person is told what was kept; "Remind me tomorrow"
/// holds the card a day; an empty list takes the card down.
#[test]
fn answers_are_kept_and_an_empty_list_takes_the_card_down() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "a");
        admin::store_health(c, "a", NOW, &health("b", true)).unwrap();
    });
    let lives = Lives::new();
    let live = |id: &str| lives.get(id).cloned().unwrap_or((false, None));
    tick(NOW, &lives);
    assert_eq!(test_seams::take_cards(&f.ws).len(), 1);

    let ack = run_card_with(answer::ACK, "owner", NOW + 10, &live).unwrap();
    assert_eq!(ack["message"], "Noted. Reboot one at a time: box-a (offline).");
    let later = run_card_with(answer::DEFER, "owner", NOW + 20, &live).unwrap();
    assert_eq!(later["message"], "You'll be asked again tomorrow.");
    tick(NOW + 86_400, &lives);
    assert!(test_seams::take_cards(&f.ws).is_empty(), "deferred: a day after the last card, still quiet");
    tick(NOW + 20 + 86_400, &lives);
    assert_eq!(test_seams::take_cards(&f.ws).len(), 1, "the deferral ended");
    assert_eq!(run_card_with("Reboot now", "owner", NOW, &live).unwrap_err(), "'Reboot now' isn't an answer to this card");
    let answers: i64 = with_conn(|c| c.query_row("SELECT COUNT(*) FROM compute_events WHERE kind = 'reboot_card_answer'", [], |r| r.get(0)).unwrap());
    assert_eq!(answers, 2);

    with_conn(|c| admin::store_health(c, "a", NOW, &health("b2", false)).unwrap());
    tick(NOW + 2 * 86_400 + 60, &lives);
    assert_eq!(test_seams::take_take_downs(&f.ws), 1, "nothing left to reboot: the card comes down");
    assert_eq!(run_card_with(answer::ACK, "owner", NOW + 2 * 86_400 + 61, &live).unwrap()["message"], "No node needs a reboot any more.");
}
