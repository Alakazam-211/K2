//! Sessions that were running before this daemon started, in a folder the
//! previous daemon trusted and a stricter rule now holds (a product
//! update, a server move or a Mac switch): the watcher's first look holds
//! the folder but leaves those sessions running until the owner decides.
//! Everything else about a held folder stays: no new start, "Don't trust"
//! and a change seen while running stop them, sessions this daemon started
//! stop, and a folder that wasn't trusted before stops as before.

use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use k2_core::cli_folder_trust::gate::{self, Door, Outcome};
use k2_core::terminal::DaemonPtySession;

struct Env {
    home: PathBuf,
    _t: k2_core::test_env::TempHome,
}

fn env() -> Env {
    let t = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    install();
    let home = dunce::canonicalize(t.path()).unwrap();
    Env { home, _t: t }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(["-c", "user.email=k2@test", "-c", "user.name=k2", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("run git")
        .success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

fn register(path: &Path) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, s(path), format!("ftk-{}", &id[..8])],
    )
    .unwrap();
    id
}

fn row(scope: &str) -> Option<gate::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    gate::load_row(&conn, scope).expect("read the folder_trust row")
}

/// A git workspace that is clean under every rule (`.claude/` ignored).
fn clean_repo(home: &Path, name: &str) -> PathBuf {
    let ws = home.join(name);
    std::fs::create_dir_all(&ws).unwrap();
    let ws = dunce::canonicalize(&ws).unwrap();
    git(&ws, &["init", "-q"]);
    std::fs::write(ws.join(".gitignore"), ".claude/\n").unwrap();
    git(&ws, &["add", ".gitignore"]);
    git(&ws, &["commit", "-q", "-m", "init"]);
    ws
}

/// A workspace the previous daemon trusted as clean: K2's grants on, no
/// decision (what the boot sweep of the older rule leaves).
fn trusted_before(home: &Path, name: &str) -> PathBuf {
    let ws = clean_repo(home, name);
    match gate::ensure(&s(&ws), Door::Sweep, &Actor::by("sweep"), None) {
        Outcome::Granted { clean: true, .. } => {}
        other => panic!("fixture: a clean folder is granted, got {other:?}"),
    }
    let r = row(&s(&ws)).expect("fixture: a row for the granted folder");
    assert!(r.k2_granted, "fixture: K2's grants are on");
    assert_eq!(r.decision, None, "fixture: no person's decision");
    ws
}

/// What the stricter rule holds and the older one didn't: a worktree
/// copied from another computer (its `.git` points at a path that isn't
/// here, so its index can't be read and its local settings count as
/// committed) with MCP approvals in `.claude/settings.local.json`.
fn add_copied_worktree(ws: &Path, servers: &str) {
    let wt = ws.join(".claude/worktrees/agent-copied");
    std::fs::create_dir_all(wt.join(".claude")).unwrap();
    std::fs::write(wt.join(".git"), "gitdir: /nonexistent/elsewhere/.git/worktrees/agent-copied\n").unwrap();
    std::fs::write(wt.join(".claude/settings.local.json"), format!(r#"{{"enabledMcpjsonServers":[{servers}]}}"#)).unwrap();
}

/// The boot sweep of this daemon (the stricter rule): held, K2's grants off.
fn sweep_holds(ws: &Path) {
    let eval = gate::evaluate(&s(ws)).expect("evaluate");
    assert!(eval.findings.iter().any(|f| f.what == "enabledMcpjsonServers"), "fixture: the copied worktree's approvals are a finding: {:?}", eval.findings);
    match gate::ensure(&s(ws), Door::Sweep, &Actor::by("sweep"), None) {
        Outcome::Held(_) => {}
        other => panic!("the sweep holds the folder, got {other:?}"),
    }
    let r = row(&s(ws)).expect("the row stays");
    assert!(!r.k2_granted, "grants come off on hold");
    assert_eq!(r.decision, None, "nothing is decided for the owner");
}

/// A live gated session in `cwd` under a fresh key (a harmless `cat`).
fn live(cwd: &Path, tag: &str) -> (String, Arc<DaemonPtySession>) {
    let key = format!("tab-ftk-{tag}-{}", uuid::Uuid::new_v4().simple());
    let session = DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: k2_core::session::SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
    })
    .expect("spawn a live session");
    assert!(session_is_gated(&key, session.program.as_deref(), &session.args), "fixture: the session is gated");
    crate::v2_session_map::register(key.clone(), session.clone());
    (key, session)
}

fn running(key: &str) -> bool {
    crate::v2_session_map::lookup_by_agent_name(key).is_some_and(|s| s.is_child_alive())
}

fn end(sessions: &[&(String, Arc<DaemonPtySession>)]) {
    for (key, s) in sessions {
        crate::v2_session_map::unregister(key);
        s.kill();
    }
}

/// The fault: an adopted session in a folder the previous daemon trusted
/// and this one holds is not stopped at the watcher's first look; one this
/// daemon started there is; the folder stays held (new starts and
/// heartbeats refused, status and card say what keeps running); a risky
/// change seen while it runs then stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_session_keeps_running_in_a_folder_held_at_boot() {
    let e = env();
    let ws = trusted_before(&e.home, "kept");
    let pid = register(&ws);
    assert!(gate::remember_trust_at_boot() >= 1, "the boot note reads the previous daemon's trust");
    assert!(gate::trusted_at_boot(&s(&ws)));
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);

    let adopted = live(&ws, "adopted");
    mark_adopted_for_tests(&adopted.0);
    let started_here = live(&ws, "new");
    assert_eq!(running_before_boot_in(&s(&ws)), 1);

    let fp = crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(fp.is_some(), "risky: a fingerprint");
    assert!(running(&adopted.0), "the adopted session is not stopped at the first look");
    assert!(crate::v2_session_map::lookup_by_agent_name(&started_here.0).is_none(), "a session this daemon started there is stopped");

    // Held all the same, with nothing decided for the owner.
    let st = gate::status(&s(&ws)).unwrap();
    assert!(st.state == "pending" || st.state == "undecided", "{}", st.state);
    assert_eq!(st.decision, None);
    assert!(st.trusted_by.is_empty(), "no grant: {:?}", st.trusted_by);
    let r = gate_spawn(Some("claude"), &[], &HashMap::new(), &s(&ws), None, Some(&pid), "test").expect_err("a new start there is refused");
    assert_eq!(r.error, gate::PENDING);
    assert!(heartbeat_hold_for(&s(&ws), &pid, "claude").is_some(), "heartbeats are held");

    // The status and the card say what keeps running.
    assert_eq!(kept_running_in(&s(&ws)), 1);
    let v = status_json(&pid, &st);
    assert_eq!(v["kept_running"], 1, "{v}");
    let eval = gate::evaluate(&s(&ws)).unwrap();
    let words = card_prompt("An agent", &eval, &Actor { kept_running: 2, tool: Some("claude".into()), ..Default::default() }, &[]);
    assert!(words.contains("2 sessions that were running there before") && words.contains("Don't trust stops them"), "{words}");

    // The same fingerprint again: still running.
    assert_eq!(crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid)), fp);
    assert!(running(&adopted.0));

    // A risky change seen while it runs stops it (A-M1 unchanged).
    add_copied_worktree(&ws, r#""k2","other""#);
    let now = crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid));
    assert_ne!(now, fp);
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none(), "a change seen while running stops the adopted session");
    assert_eq!(kept_running_in(&s(&ws)), 0);
    end(&[&adopted, &started_here]);
}

/// "Don't trust" stops the adopted session too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dont_trust_stops_an_adopted_session() {
    let e = env();
    let ws = trusted_before(&e.home, "kept-deny");
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);
    let adopted = live(&ws, "adopted-deny");
    mark_adopted_for_tests(&adopted.0);
    crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(running(&adopted.0), "kept at the first look");

    let d = gate::decide(&s(&ws), Decision::Deny, "owner", None).expect("the owner decides");
    assert_eq!(after_decision(&d.scope, Decision::Deny, d.granted), 1, "Don't trust stops it");
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none());
    assert!(!gate::trusted_at_boot(&s(&ws)), "the owner's decision replaces the boot note");
    end(&[&adopted]);
}

/// A folder the previous daemon had NOT trusted: the adopted session
/// stops at the first look, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_session_stops_where_the_folder_was_not_trusted_before() {
    let e = env();
    let ws = clean_repo(&e.home, "not-trusted-before");
    let pid = register(&ws);
    add_copied_worktree(&ws, r#""k2""#);
    assert!(row(&s(&ws)).is_none(), "fixture: no trust recorded before");
    gate::remember_trust_at_boot();
    assert!(!gate::trusted_at_boot(&s(&ws)));
    let adopted = live(&ws, "adopted-untrusted");
    mark_adopted_for_tests(&adopted.0);
    assert_eq!(running_before_boot_in(&s(&ws)), 0);
    crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none(), "stopped as before");
    end(&[&adopted]);
}

/// A session started after boot in a trusted folder that then becomes
/// risky while the watcher follows it is stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_started_after_boot_stops_when_its_folder_becomes_held() {
    let e = env();
    let ws = trusted_before(&e.home, "becomes-held");
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    let started_here = live(&ws, "after-boot");
    let fp = crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert_eq!(fp, None, "clean: no fingerprint");
    assert!(running(&started_here.0), "a clean folder keeps it");
    add_copied_worktree(&ws, r#""k2""#);
    crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid));
    assert!(crate::v2_session_map::lookup_by_agent_name(&started_here.0).is_none(), "stopped when the folder became held");
    end(&[&started_here]);
}

/// The status's line agrees with its count.
#[test]
fn the_kept_running_note_agrees_with_its_count() {
    let p = k2_core::brand::PRODUCT_NAME;
    assert_eq!(
        kept_running_note(1),
        format!("1 session that was running before {p} started keeps running here until you decide; Don't trust stops it.")
    );
    assert_eq!(
        kept_running_note(2),
        format!("2 sessions that were running before {p} started keep running here until you decide; Don't trust stops them.")
    );
}
