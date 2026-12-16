//! The reboot card and the release guard (prd-compute-care-0476 6a), on a
//! scoped DB, a temp HOME and real Thread cards (posted, replaced,
//! withdrawn and answered through the production paths), with fake live
//! offers (never a real node).

use std::collections::{BTreeMap, HashMap};

use k2_core::ci::{self as ci, run_state};
use k2_core::compute::proto::frames::{self, Control, JobLimits, Plan, Refusal};
use k2_core::compute::proto::health::{ExecutorFact, Updates};
use k2_core::compute::proto::host::HostFacts;
use k2_core::compute::proto::refusal::{self as prefusal, NodeView, FOREIGN_LOCK};
use k2_core::compute::reboot_round::{answer, SETTLE_SECS};
use k2_core::db::schema::WorkspaceSession;

use super::*;

const NOW: i64 = 2_000_000_000;

struct Ws {
    id: String,
    handle: String,
    conv: String,
}

struct Fx {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
    a: Ws,
    b: Ws,
}

/// A workspace with its pinned Chat (the Thread the card goes on).
fn seed(tag: &str) -> Ws {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let id = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    with_conn(|c| {
        c.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, format!("/tmp/k2-reboot-test/{handle}")])
            .unwrap();
        WorkspaceSession::upsert(c, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").unwrap();
    });
    Ws { id, handle, conv }
}

/// Temp HOME, a scoped DB, two workspaces; the alerts go to `a` (or
/// nowhere yet).
fn fx_with(target: bool) -> Fx {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let (a, b) = (seed("opsa"), seed("opsb"));
    if target {
        set_target(&a);
    }
    Fx { _db: db, _home: home, a, b }
}

fn fx() -> Fx {
    fx_with(true)
}

fn set_target(ws: &Ws) {
    with_conn(|c| admin::set_setting(c, admin::ALERTS_TO, Some(&ws.id), "owner", 1).unwrap());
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

/// The offer of a 0.47.6+ node that holds `lock` (`host.foreign_lock`).
fn holding(mut o: Offer, lock: &str) -> Offer {
    o.host.as_mut().expect("host facts").foreign_lock = Some(lock.into());
    o
}

/// The refusal a node really sends: `node_refusal` over its live view
/// (one refusal, in the node's order).
fn node_sends(control: Control, unavailable: &[String], lock: Option<&str>) -> Option<Refusal> {
    let tools = BTreeMap::new();
    let none: [String; 0] = [];
    prefusal::node_refusal(&NodeView {
        control,
        unavailable,
        foreign_lock: lock,
        disk_free_bytes: 100 << 30,
        disk_floor_bytes: 30 << 30,
        workspaces_allow: &none,
        tools: &tools,
        running: 0,
        parallel_max: 2,
        exclusive_running: false,
        free_cpu_millis: 8000,
        free_mem_bytes: 16 << 30,
        network_none: false,
        network_none_enforced: false,
        free_gpus: 0,
    })
}

/// Fake live sessions: node id → (connected, offer). Others are offline.
type Lives = HashMap<String, (bool, Option<Offer>)>;

fn tick(now: i64, lives: &Lives) {
    tick_with(now, &|id| lives.get(id).cloned().unwrap_or((false, None)));
}

fn guard(lives: &Lives) -> Option<String> {
    with_conn(|c| guard::release_active_with(c, &|id| lives.get(id).cloned().unwrap_or((false, None))))
}

/// The reboot cards waiting on `ws`'s Thread.
fn waiting(ws: &Ws) -> Vec<String> {
    waiting_on(&ws.conv)
}

fn waiting_on(conv: &str) -> Vec<String> {
    overlay::pending_action_cards(conv, CARD_ACTION, DEDUPE, overlay::now_secs()).unwrap()
}

fn choice(ws: &Ws, card: &str) -> k2_core::overlay::doc::ChoiceBody {
    overlay::get_thread_doc(&ws.conv, card).unwrap().unwrap_or_else(|| panic!("card {card}")).choice.expect("a choice")
}

fn status(ws: &Ws, card: &str) -> String {
    choice(ws, card).status
}

fn one_card(ws: &Ws) -> String {
    let w = waiting(ws);
    assert_eq!(w.len(), 1, "one reboot card on {}: {w:?}", ws.handle);
    w[0].clone()
}

/// A person's answer on the Thread route (`POST /cli/thread/answer`).
fn tap(author: &str, ws: &Ws, card: &str, label: &str) -> (String, J) {
    let b = json!({ "addr": ws.handle, "id": card, "answer": label, "client": "phone" });
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), author);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn events(kind: &str) -> i64 {
    with_conn(|c| c.query_row("SELECT COUNT(*) FROM compute_events WHERE kind = ?1", [kind], |r| r.get(0)).unwrap())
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
/// card naming all six; the same six stay quiet; a seventh replaces it.
#[test]
fn six_nodes_raise_one_card_and_no_per_node_alerts() {
    let f = fx();
    let ids: Vec<String> = (1..=6).map(|i| format!("n{i}")).collect();
    with_conn(|c| ids.iter().for_each(|id| add_node(c, id)));
    for id in &ids {
        crate::compute_admin::on_health(id, health("b1", true));
    }
    let alerts = crate::compute_admin::test_seams::take_messages(&f.a.id);
    assert!(alerts.is_empty(), "a pending reboot is no alert of its own: {alerts:?}");

    let lives = Lives::new();
    tick(NOW, &lives);
    let first = one_card(&f.a);
    let c = choice(&f.a, &first);
    assert!(c.prompt.starts_with("6 compute nodes need a reboot"), "{}", c.prompt);
    for id in &ids {
        assert!(c.prompt.contains(&format!("box-{id}")), "{}", c.prompt);
    }
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), answer::ALL);
    for t in [NOW + 60, NOW + 120, NOW + 3600] {
        tick(t, &lives);
    }
    assert_eq!(one_card(&f.a), first, "the same six: the same card");

    with_conn(|c| add_node(c, "n7"));
    crate::compute_admin::on_health("n7", health("b1", true));
    tick(NOW + 7200, &lives);
    let second = one_card(&f.a);
    assert_ne!(second, first, "a seventh node: a new card");
    assert_eq!(status(&f.a, &first), "voided", "the old card is gone");
    assert!(choice(&f.a, &second).prompt.starts_with("7 compute nodes need a reboot"));
    assert_eq!(events("reboot_card"), 2, "each card is audited once, when it went out");
}

/// A live offer's host flag counts; a health report from before the
/// node's current boot does not, also when the node is offline and its
/// last offer is from after the reboot; a node shared with this server (a
/// tenant: its owner's to reboot) never joins the list.
#[test]
fn the_pending_list_reads_the_offer_and_this_boot_only() {
    let _f = fx();
    with_conn(|c| ["live", "old", "same", "tenant", "clean", "gone", "quiet"].iter().for_each(|id| add_node(c, id)));
    with_conn(|c| {
        admin::store_health(c, "old", NOW, &health("boot-before", true)).unwrap();
        admin::store_health(c, "same", NOW, &health("boot-now", true)).unwrap();
        admin::store_health(c, "tenant", NOW, &health("b", true)).unwrap();
        admin::store_health(c, "clean", NOW, &health("boot-now", false)).unwrap();
        admin::store_health(c, "gone", NOW, &health("boot-before", true)).unwrap();
        admin::store_health(c, "quiet", NOW, &health("boot-before", true)).unwrap();
        let after = serde_json::to_string(&offer("boot-after", false, None)).unwrap();
        c.execute("UPDATE compute_nodes SET last_offer_json = ?2 WHERE id = ?1", rusqlite::params!["gone", after]).unwrap();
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
    let mut ids: Vec<(&str, bool)> = got.iter().map(|n| (n.id.as_str(), n.online)).collect();
    ids.sort();
    assert_eq!(ids, [("live", true), ("quiet", false), ("same", true)], "gone: its last offer is from after the reboot");
}

/// Every release signal, each read the way the node really sends it.
#[test]
fn the_guard_sees_every_release_signal_and_fails_closed() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "rel");
        add_node(c, "spare");
        k2_core::compute::server_labels::change(c, "rel", &["release".into()], &[], "owner", 1).unwrap();
    });
    let mut lives = Lives::new();
    assert_eq!(guard(&lives), None, "nothing running: no release");

    // 1. A release CI run (a checks run is none).
    let sha = "a".repeat(40);
    with_conn(|c| {
        ci::insert_run(
            c,
            &ci::NewRun { id: "0123456789abcdef", workspace_id: &f.a.id, sha: &sha, git_ref: None, trigger: "manual", state: run_state::RUNNING, detail: None, created_by: "owner", tier: "ci", statuses: None, at: 5 },
        )
        .unwrap()
    });
    assert_eq!(guard(&lives), None, "a checks run is no release");
    with_conn(|c| k2_core::ci_release::mark_release(c, "0123456789abcdef", "1.0.0", "proj", &sha, "seat").unwrap());
    assert_eq!(guard(&lives).as_deref(), Some("release run 01234567 is running"));
    with_conn(|c| ci::set_run_state(c, "0123456789abcdef", run_state::PASSED, None, Some(NOW)));

    // 2. A job for a version; a CI job on a release node (elsewhere: none).
    with_conn(|c| job(c, "jobforversion000", "spare", &f.a.id, "normal", Some("1.0.0")));
    assert_eq!(guard(&lives).as_deref(), Some("job jobforve for 1.0.0 is running"));
    with_conn(|c| c.execute("UPDATE compute_jobs SET state = 'done' WHERE id = 'jobforversion000'", []).unwrap());
    with_conn(|c| job(c, "cijobelsewhere00", "spare", &f.a.id, "ci", None));
    assert_eq!(guard(&lives), None, "a CI job on a node without the release label");
    with_conn(|c| job(c, "cijobonrelease00", "rel", &f.a.id, "ci", None));
    assert_eq!(guard(&lives).as_deref(), Some("CI job cijobonr is running on a release node"));
    with_conn(|c| c.execute("UPDATE compute_jobs SET state = 'done'", []).unwrap());

    // 3. A release lock, as node_refusal picks it.
    let release_lock = Some("/var/tmp/k2-release.lock");
    lives.insert("spare".into(), (true, Some(offer("b", false, node_sends(Control::Active, &[], Some("/var/tmp/vm-job.lock"))))));
    assert_eq!(guard(&lives), None, "another tool's lock on a plain node is no release");
    lives.insert("spare".into(), (true, Some(offer("b", false, node_sends(Control::Active, &[], release_lock)))));
    assert_eq!(guard(&lives).as_deref(), Some("box-spare holds a release lock"));
    lives.remove("spare");
    lives.insert("rel".into(), (true, Some(offer("r", false, node_sends(Control::Active, &[], Some("/x.lock"))))));
    assert_eq!(guard(&lives).as_deref(), Some("box-rel holds a release lock"), "any foreign lock on a release node");
    // A paused, draining or busy release node sends that first. A 0.47.6+
    // node still shows the held lock; an older one can't (its pause wins),
    // and a pause, a drain or its owner at the keyboard alone is no release.
    for (control, busy) in [(Control::Paused, vec![]), (Control::Draining, vec![]), (Control::Active, vec![prefusal::OWNER_ACTIVE.to_string()])] {
        let sent = node_sends(control, &busy, release_lock);
        let code = sent.as_ref().map(|r| r.code.clone()).unwrap();
        assert_ne!(code, FOREIGN_LOCK, "the node really sends {code} first");
        lives.insert("rel".into(), (true, Some(holding(offer("r", false, sent.clone()), "/var/tmp/k2-release.lock"))));
        assert_eq!(guard(&lives).as_deref(), Some("box-rel holds a release lock"), "{code}: the held lock still counts");
        lives.insert("rel".into(), (true, Some(offer("r", false, sent))));
        assert_eq!(guard(&lives), None, "{code} from an older node, or with no lock: no release");
        let plain = node_sends(control, &busy, None);
        lives.insert("rel".into(), (true, Some(offer("r", false, plain))));
        assert_eq!(guard(&lives), None, "{code} alone is no release");
    }
    lives.insert("spare".into(), (true, Some(holding(offer("b", false, node_sends(Control::Draining, &[], None)), "/var/tmp/vm-job.lock"))));
    assert_eq!(guard(&lives), None, "another tool's lock on a plain node is no release, even when shown apart");
    lives.insert("spare".into(), (true, Some(holding(offer("b", false, node_sends(Control::Paused, &[], None)), "/var/tmp/k2-release.lock"))));
    assert_eq!(guard(&lives).as_deref(), Some("box-spare holds a release lock"), "a lock path naming a release");
    lives.remove("spare");
    lives.insert("rel".into(), (false, Some(offer("r", false, node_sends(Control::Active, &[], release_lock)))));
    assert_eq!(guard(&lives), None, "a disconnected node's last offer holds nothing");
    lives.insert("rel".into(), (true, Some(offer("r", false, None))));
    assert_eq!(guard(&lives), None);

    // 4. The server-wide hold (an empty value is no hold).
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, Some("  "), "owner", 1).unwrap());
    assert_eq!(guard(&lives), None);
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, Some("cutting 1.2.0"), "owner", 1).unwrap());
    assert_eq!(guard(&lives).as_deref(), Some("a release hold is set (cutting 1.2.0)"));
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, None, "owner", 1).unwrap());
    assert_eq!(guard(&lives), None);

    // A database error is a release (fail closed): here a label row that
    // doesn't parse.
    with_conn(|c| admin::set_setting(c, &k2_core::compute::server_labels::key("spare"), Some("not json"), "owner", 1).unwrap());
    assert!(guard(&lives).is_some_and(|w| w.starts_with("the release state couldn't be read")), "{:?}", guard(&lives));
}

/// The card's whole life on real Threads: it moves with the target, comes
/// down during a release even from an old target or a Thread that lost
/// its pin (a failed withdrawal is tried again), an old card's tap
/// changes nothing, and the card comes back once the release has settled.
#[test]
fn the_card_follows_the_target_and_comes_down_for_a_release() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "a1");
        admin::store_health(c, "a1", NOW, &health("b", true)).unwrap();
    });
    let lives = Lives::new();
    tick(NOW, &lives);
    let on_a = one_card(&f.a);

    // The target moves to b while a's card can't be withdrawn.
    set_target(&f.b);
    test_seams::fail_voids(1);
    tick(NOW + 60, &lives);
    let on_b = one_card(&f.b);
    assert_eq!(status(&f.a, &on_a), "pending", "the failed withdrawal left it");
    let (s, v) = tap("owner", &f.a, &on_a, answer::DEFER);
    assert_eq!(s, "409 Conflict", "{v}");
    assert!(v.to_string().contains("This reboot card is out of date"), "{v}");
    let st = with_conn(|c| rr::load(c));
    assert_eq!((st.deferred_until, st.answered), (None, None), "an old card's tap changed nothing");
    tick(NOW + 120, &lives);
    assert_eq!(status(&f.a, &on_a), "voided", "tried again and taken down");
    assert_eq!(one_card(&f.b), on_b);

    // b's Thread loses its pin; then a release starts: the card on the old
    // conversation still comes down (one failed try first).
    with_conn(|c| c.execute("UPDATE workspace_sessions SET session_id = NULL WHERE project_id = ?1", [&f.b.id]).unwrap());
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, Some("release in progress"), "owner", 1).unwrap());
    test_seams::fail_voids(1);
    tick(NOW + 180, &lives);
    assert_eq!(waiting_on(&f.b.conv), vec![on_b.clone()], "not yet");
    tick(NOW + 240, &lives);
    assert!(waiting_on(&f.b.conv).is_empty(), "no card is up during a release");
    assert_eq!(events("reboot_card_withdrawn"), 2);
    tick(NOW + 3600, &lives);
    assert!(crate::compute_admin::test_seams::take_messages(&f.b.id).is_empty(), "nothing during the release");

    // The release ends: settle, then one note (b has no Thread now).
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, None, "owner", 1).unwrap());
    let quiet = NOW + 3660;
    tick(quiet, &lives);
    tick(quiet + SETTLE_SECS - 1, &lives);
    assert!(crate::compute_admin::test_seams::take_messages(&f.b.id).is_empty(), "settling");
    tick(quiet + SETTLE_SECS, &lives);
    let notes = crate::compute_admin::test_seams::take_messages(&f.b.id);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("box-a1") && notes[0].contains("No release was running when this was sent."), "{notes:?}");
    tick(quiet + SETTLE_SECS + 60, &lives);
    assert!(crate::compute_admin::test_seams::take_messages(&f.b.id).is_empty(), "one note");
}

/// Nothing is asked into the void: with no target yet the ask waits and
/// goes once one is set; a failed post is retried with a backoff; a save
/// that happened before a crash still delivers on the next tick.
#[test]
fn an_ask_waits_for_a_target_and_a_failed_post_is_retried() {
    let f = fx_with(false);
    with_conn(|c| {
        add_node(c, "a1");
        admin::store_health(c, "a1", NOW, &health("b", true)).unwrap();
    });
    let lives = Lives::new();
    tick(NOW, &lives);
    assert_eq!(events("reboot_card"), 0, "no target: no card and no audit of one");
    set_target(&f.a);
    test_seams::fail_posts(1);
    tick(NOW + 60, &lives);
    assert!(waiting(&f.a).is_empty(), "the post failed");
    tick(NOW + 61, &lives);
    assert!(waiting(&f.a).is_empty(), "backing off");
    tick(NOW + 120, &lives);
    one_card(&f.a);
    assert_eq!(events("reboot_card"), 1);

    // A crash after the ask was saved and before the post: the next tick
    // posts it (the card that waited came down in the meantime).
    let card = one_card(&f.a);
    with_conn(|c| {
        let mut st = rr::load(c);
        add_node(c, "a2");
        admin::store_health(c, "a2", NOW, &health("b", true)).unwrap();
        let pending = pending_with(c, &|_| (false, None));
        assert!(matches!(rr::decide(&mut st, pending, None, NOW + 180), rr::Decision::Ask(_)));
        rr::save(c, &st, NOW + 180).unwrap();
    });
    tick(NOW + 181, &lives);
    let next = one_card(&f.a);
    assert_ne!(next, card);
    assert!(choice(&f.a, &next).prompt.starts_with("2 compute nodes need"));
}

/// The card's own steps drain the node at the machine: a drain on a
/// release node (no lock held) keeps the card up and changes nothing.
#[test]
fn draining_a_release_node_for_its_reboot_keeps_the_card() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "rel");
        k2_core::compute::server_labels::change(c, "rel", &["release".into()], &[], "owner", 1).unwrap();
    });
    let mut lives = Lives::new();
    lives.insert("rel".into(), (true, Some(offer("r", true, None))));
    tick(NOW, &lives);
    let card = one_card(&f.a);
    lives.insert("rel".into(), (true, Some(offer("r", true, node_sends(Control::Draining, &[], None)))));
    tick(NOW + 60, &lives);
    tick(NOW + 120, &lives);
    assert_eq!(one_card(&f.a), card, "the drain is no release: the card stays");
    let st = with_conn(|c| rr::load(c));
    assert_eq!((st.release_seen_at, st.release_on), (None, false));
}

/// A node leaving before the first card went out keeps the alert: with no
/// Thread it still goes as one note, audited once; a quiet refresh with
/// no Thread sends and audits nothing.
#[test]
fn an_undelivered_alert_still_alerts_after_a_node_leaves() {
    let f = fx();
    set_target(&f.b);
    with_conn(|c| {
        c.execute("UPDATE workspace_sessions SET session_id = NULL WHERE project_id = ?1", [&f.b.id]).unwrap();
        for id in ["a1", "a2"] {
            add_node(c, id);
            admin::store_health(c, id, NOW, &health("b", true)).unwrap();
        }
    });
    let lives = Lives::new();
    test_seams::fail_posts(1);
    tick(NOW, &lives);
    assert!(crate::compute_admin::test_seams::take_messages(&f.b.id).is_empty(), "the post failed");
    with_conn(|c| admin::store_health(c, "a2", NOW, &health("b2", false)).unwrap());
    tick(NOW + 60, &lives);
    let notes = crate::compute_admin::test_seams::take_messages(&f.b.id);
    assert_eq!(notes.len(), 1, "the alert went out after all: {notes:?}");
    assert!(notes[0].contains("1 compute node needs a reboot") && notes[0].contains("box-a1"), "{notes:?}");
    assert_eq!(events("reboot_card"), 1);

    with_conn(|c| {
        add_node(c, "a3");
        admin::store_health(c, "a3", NOW, &health("b", true)).unwrap();
    });
    tick(NOW + 120, &lives);
    assert_eq!(crate::compute_admin::test_seams::take_messages(&f.b.id).len(), 1, "a3 joined: a note");
    with_conn(|c| admin::store_health(c, "a3", NOW, &health("b2", false)).unwrap());
    tick(NOW + 180, &lives);
    assert!(crate::compute_admin::test_seams::take_messages(&f.b.id).is_empty(), "a quiet refresh with no Thread: nothing");
    assert_eq!(events("reboot_card"), 2, "and nothing audited for it");
}

/// A tap answers only for the nodes its card named: when one rebooted and
/// another joined after the card went out (no tick in between), every
/// option is refused and nothing changes; the next tick sends the new list.
#[test]
fn a_tap_for_a_list_that_changed_changes_nothing() {
    let f = fx();
    with_conn(|c| {
        for id in ["na", "nb"] {
            add_node(c, id);
        }
        admin::store_health(c, "na", NOW, &health("b", true)).unwrap();
    });
    let lives = Lives::new();
    let live = |id: &str| lives.get(id).cloned().unwrap_or((false, None));
    tick(NOW, &lives);
    let card = one_card(&f.a);
    let params = choice(&f.a, &card).action.expect("an action").params;
    with_conn(|c| {
        admin::store_health(c, "na", NOW, &health("b2", false)).unwrap();
        admin::store_health(c, "nb", NOW, &health("b", true)).unwrap();
    });
    let before = with_conn(|c| rr::load(c));
    for a in answer::ALL {
        let e = run_card_with(&params, a, "owner", NOW + 10, &live).unwrap_err();
        assert!(e.starts_with("The nodes that need a reboot changed since this card was sent"), "{a}: {e}");
    }
    assert_eq!(with_conn(|c| rr::load(c)), before, "nothing changed");
    with_conn(|c| admin::store_health(c, "nb", NOW, &health("b2", false)).unwrap());
    assert!(run_card_with(&params, answer::ACK, "owner", NOW + 20, &live).unwrap_err().starts_with("The nodes that need a reboot changed"), "an empty list too");
    with_conn(|c| admin::store_health(c, "nb", NOW, &health("b", true)).unwrap());
    tick(NOW + 60, &lives);
    let next = one_card(&f.a);
    assert_ne!(next, card);
    let p = choice(&f.a, &next).prompt;
    assert!(p.starts_with("1 compute node needs a reboot to finish installing updates: box-nb"), "{p}");
    assert_eq!(events("reboot_card_answer"), 0);
}

/// Answers on the real route: only the owner; the answer is kept; during
/// a release (one only the tap saw) or its settle nothing changes, and the
/// card comes back after it.
#[test]
fn answers_are_the_owners_and_wait_out_a_release() {
    let f = fx();
    with_conn(|c| {
        add_node(c, "a1");
        admin::store_health(c, "a1", NOW, &health("b", true)).unwrap();
    });
    let lives = Lives::new();
    tick(NOW, &lives);
    let card = one_card(&f.a);
    let member = format!("member{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    k2_core::connect_users::add_user(&member, "password-for-c5-reboot").unwrap();
    let (s, v) = tap(&member, &f.a, &card, answer::ACK);
    assert_ne!(s, "200 OK", "a Member login can't answer: {v}");
    assert_eq!(status(&f.a, &card), "pending");

    // A release starts between ticks: the tap sees it, keeps it, changes
    // nothing; a second tap before the next tick is still refused.
    let params = choice(&f.a, &card).action.expect("an action").params;
    let live = |id: &str| lives.get(id).cloned().unwrap_or((false, None));
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, Some("cutting"), "owner", 1).unwrap());
    let e = run_card_with(&params, answer::ACK, "owner", NOW + 10, &live).unwrap_err();
    assert!(e.starts_with("A release is running (a release hold is set (cutting))"), "{e}");
    with_conn(|c| admin::set_setting(c, guard::HOLD_KEY, None, "owner", 1).unwrap());
    let e = run_card_with(&params, answer::ACK, "owner", NOW + 20, &live).unwrap_err();
    assert!(e.starts_with("A release only just ended"), "{e}");
    assert_eq!(with_conn(|c| rr::load(c)).answered, None);

    // The next tick settles (the card comes down), then a new card.
    tick(NOW + 60, &lives);
    assert!(waiting(&f.a).is_empty(), "settling: no card up");
    tick(NOW + 60 + SETTLE_SECS, &lives);
    let again = one_card(&f.a);
    test_seams::set_now(Some(NOW + 70 + SETTLE_SECS));
    let (s, v) = tap("owner", &f.a, &again, answer::ACK);
    test_seams::set_now(None);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(status(&f.a, &again), "answered");
    assert!(v.to_string().contains("Noted. Reboot one at a time, as the card says: box-a1 (offline)."), "{v}");
    let params = choice(&f.a, &again).action.expect("an action").params;
    assert!(run_card_with(&params, answer::DEFER, "owner", NOW + 400, &live).unwrap_err().contains("out of date"), "answered once");
    assert_eq!(events("reboot_card_answer"), 1);
    tick(NOW + 460, &lives);
    assert!(waiting(&f.a).is_empty(), "an answered card isn't asked again");

    // Everything rebooted: nothing more, and an answer says so.
    with_conn(|c| admin::store_health(c, "a1", NOW, &health("b2", false)).unwrap());
    tick(NOW + 520, &lives);
    assert!(waiting(&f.a).is_empty());
    assert!(with_conn(|c| rr::load(c)).posted.is_empty(), "the answered card is forgotten once the list is empty");
}
