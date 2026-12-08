//! Agents-area collector tests (build pack §10.1: T-AG-*, T-B2-*, T-B3-*,
//! T-W1-*, T-W2-*, T-W4-*). Each test names the pack tests it covers.
//! Fixtures use neutral names (`alex`, `dana`, `lee`, `sales`, `ops`,
//! `server-01`). No test runs a real `sudo`: the sudo read is a double
//! (`Reads::sudo`); the runner's own timeout is tested with `/bin/sh`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Value};

use super::agent_behaviour::{self, B2_PASS, NO_APPROVAL};
use super::agent_tools::{self, SWITCH_2_REASON};
use super::agents::{self, leftover_fix, leftover_sentence, HOME_ID, SUDO_ID, UNMAPPED_ID};
use super::agents_common::{sudo_facts, CHANGED_HANDS};
use super::common::columns;
use super::tests::{audit_line, evidence, fenced, head, rows, sudo_out, unfenced, users_file, Rig, DAY, HOUR, ROOT_HELPER_LINE};
use super::{access, sudo_list_in_daemon, SudoListOutput, SudoRequest, SUDO_REQUEST};
use crate::compliance::fence::{FenceState, LiveSession, SessionKind, MAC_UNFENCED, NOT_RUNNING};
use crate::compliance::framework::{Collector, Platform, SELF_REPORTED_RECORD};
use crate::compliance::runner::{Engine, RunOutcome, RunRequest, RunScope};
use crate::compliance::store::StoredResult;
use crate::compliance::vault::GrantMeta;
use crate::compliance::{Status, SubjectKind};

// ── fixtures ─────────────────────────────────────────────────────────

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS agent_instances (
  id TEXT PRIMARY KEY, api_key_id TEXT, key_label TEXT, idem_key TEXT, request_hash TEXT NOT NULL DEFAULT '',
  actor TEXT NOT NULL, on_behalf_of TEXT, status TEXT NOT NULL DEFAULT 'active', result_json TEXT,
  created_at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS agent_instance_members (
  instance_id TEXT NOT NULL, workspace_id TEXT NOT NULL, role TEXT NOT NULL DEFAULT 'member', handle TEXT NOT NULL DEFAULT '',
  path TEXT NOT NULL DEFAULT '', lead INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'live',
  created_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (instance_id, workspace_id)
);
CREATE TABLE IF NOT EXISTS project_handle_aliases (project_id TEXT NOT NULL, alias TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS retired_workspace_handles (
  handle TEXT NOT NULL, former_workspace_id TEXT NOT NULL, retired_at INTEGER NOT NULL DEFAULT 0, reason TEXT NOT NULL DEFAULT 'rename'
);
CREATE TABLE IF NOT EXISTS permission_requests (
  id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, session_id TEXT, conversation_id TEXT, addr TEXT, card_id TEXT,
  action TEXT NOT NULL, params_json TEXT NOT NULL DEFAULT '{}', params_hash TEXT NOT NULL DEFAULT 'h', text_hash TEXT NOT NULL DEFAULT 't',
  why TEXT NOT NULL DEFAULT '', state TEXT NOT NULL DEFAULT 'pending', floor TEXT NOT NULL DEFAULT 'admin', held_ref TEXT, batch_id TEXT,
  ask_number INTEGER NOT NULL DEFAULT 1, asked_for TEXT, created_at INTEGER NOT NULL DEFAULT 0, expires_at INTEGER NOT NULL DEFAULT 0,
  answered_at INTEGER, answered_by TEXT, answered_via TEXT, reason TEXT, result_message TEXT, updated_why TEXT, updated_at INTEGER
);
CREATE TABLE IF NOT EXISTS apps (
  app_id TEXT PRIMARY KEY, service_id TEXT NOT NULL UNIQUE, seed_id TEXT, owner_workspace TEXT NOT NULL, live_seed TEXT,
  live_tree_hash TEXT, live_deployment TEXT, state TEXT NOT NULL DEFAULT 'live', created_by TEXT NOT NULL,
  created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0, config_json TEXT
);
CREATE TABLE IF NOT EXISTS deployments (
  id TEXT PRIMARY KEY, app_id TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'deploy', from_seed TEXT, to_seed TEXT, tree_hash TEXT,
  commit_ref TEXT, actor TEXT NOT NULL, reason TEXT, cap_diff_json TEXT, result TEXT NOT NULL DEFAULT 'live', error TEXT,
  started_at INTEGER NOT NULL, live_at INTEGER
);
CREATE TABLE IF NOT EXISTS published_services (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, name TEXT NOT NULL, cmd TEXT NOT NULL DEFAULT '', cwd TEXT NOT NULL DEFAULT '',
  port INTEGER NOT NULL DEFAULT 0, expose TEXT NOT NULL DEFAULT 'local', desired TEXT NOT NULL DEFAULT 'running'
);
CREATE TABLE IF NOT EXISTS jobs (
  id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, name TEXT NOT NULL, schedule TEXT NOT NULL DEFAULT '',
  argv_json TEXT NOT NULL DEFAULT '[]', cwd TEXT NOT NULL DEFAULT '', created_by TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT '', anchor_at TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS workspace_heartbeats (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, name TEXT NOT NULL, frequency TEXT NOT NULL DEFAULT 'daily',
  spec_json TEXT NOT NULL DEFAULT '{}', wakeup_path TEXT NOT NULL DEFAULT '', enabled INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL DEFAULT 0, kind TEXT NOT NULL DEFAULT 'heartbeat', body TEXT, retired_at TEXT,
  created_by TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS app_widenings (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, app_id TEXT, service_id TEXT, app_label TEXT NOT NULL DEFAULT '', workspace_id TEXT NOT NULL,
  body_json TEXT NOT NULL DEFAULT '{}', diff_json TEXT NOT NULL DEFAULT '{}', summary TEXT NOT NULL DEFAULT '',
  reasons_json TEXT NOT NULL DEFAULT '[]', reason TEXT, deployment_id TEXT, requested_by TEXT NOT NULL, requester_workspace TEXT,
  requester_session TEXT, requested_at INTEGER NOT NULL DEFAULT 0, expires_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL,
  decided_by TEXT, decided_at INTEGER, confirm_via TEXT, decision_reason TEXT, result_json TEXT
);
";

/// `card_answers` as contract `k2.cards.answers` schema 1 (§7.3) lays it
/// out (K2 builds the real table, 0339, in its own lane).
pub(super) const CARD_ANSWERS: &str = "
CREATE TABLE IF NOT EXISTS card_answers (
  seq INTEGER PRIMARY KEY AUTOINCREMENT, \"schema\" INTEGER NOT NULL DEFAULT 1, row_id TEXT NOT NULL UNIQUE, event TEXT NOT NULL,
  at INTEGER NOT NULL, tier TEXT NOT NULL DEFAULT 'admin', kind TEXT NOT NULL DEFAULT 'permission', action TEXT, card_id TEXT,
  request_id TEXT, batch_id TEXT, conversation_id TEXT, asked_by_kind TEXT NOT NULL DEFAULT 'agent', asked_by_workspace_id TEXT,
  asked_by_session_id TEXT, on_behalf_of TEXT, on_behalf_of_source TEXT NOT NULL DEFAULT 'none', target_workspace_id TEXT,
  asked_for_kind TEXT, asked_for_id TEXT, approver_kind TEXT NOT NULL, approver_id TEXT NOT NULL, approver_name TEXT,
  approver_role TEXT, auth_method TEXT NOT NULL DEFAULT 'password', proof TEXT NOT NULL DEFAULT 'click', key_id TEXT, alg TEXT,
  surface TEXT NOT NULL DEFAULT 'desktop', surface_source TEXT NOT NULL DEFAULT 'claimed', place TEXT NOT NULL DEFAULT 'thread',
  ingress TEXT, decision TEXT NOT NULL, answer_index INTEGER, answer_sha256 TEXT, shown_sha256 TEXT NOT NULL DEFAULT '',
  shown_confirmed INTEGER NOT NULL DEFAULT 0, params_sha256 TEXT, scope_kind TEXT NOT NULL DEFAULT 'workspace', scope_ref TEXT,
  \"grant\" TEXT NOT NULL DEFAULT 'until_revoked', expires_at INTEGER, outcome TEXT NOT NULL DEFAULT 'applied', revokes_row_id TEXT,
  revoked_at INTEGER, revoked_by TEXT, revoke_via TEXT, client_version TEXT, session_minted_by TEXT, card_origin TEXT,
  prev_hash TEXT NOT NULL DEFAULT '', hash TEXT NOT NULL DEFAULT ''
);";

/// `k2.db` with the agent tables (once; `Rig::db` makes the rest).
pub(super) fn agent_db(rig: &Rig) -> Connection {
    let c = rig.db();
    let have = columns(&c, "projects").expect("columns");
    if !have.iter().any(|x| x == "isolation_mode") {
        c.execute_batch(
            "ALTER TABLE projects ADD COLUMN isolation_mode TEXT NOT NULL DEFAULT 'off';
             ALTER TABLE projects ADD COLUMN created_at INTEGER;",
        )
        .expect("columns");
    }
    c.execute_batch(SCHEMA).expect("agent schema");
    c.execute_batch(include_str!("../../../drizzle_sql/0303_approval_requests.sql")).expect("0303");
    c
}

fn work(rig: &Rig, name: &str) -> PathBuf {
    rig.home.parent().expect("parent").join("work").join(name)
}

/// A workspace whose path is `<tmp>/work/<handle>`.
fn ws(rig: &Rig, c: &Connection, id: &str, handle: &str) {
    rig.project(c, id, handle, &work(rig, handle).to_string_lossy());
}

fn people(rig: &Rig) {
    rig.write(
        access::USERS_FILE,
        &users_file(&[("u_1", "alex", "owner", false), ("u_2", "dana", "admin", false), ("u_3", "lee", "member", false)]),
    );
}

fn item<'a>(out: &'a RunOutcome, check: &str, subject_id: &str) -> &'a StoredResult {
    rows(out, check)
        .into_iter()
        .find(|r| r.subject_id == subject_id)
        .unwrap_or_else(|| panic!("no {check} item {subject_id}: {:#?}", rows(out, check)))
}

fn run_on(rig: &Rig, platform: Platform) -> RunOutcome {
    let mut env = rig.env(false);
    env.platform = platform;
    Engine::new(env, rig.collectors()).run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("run")
}

fn session(kind: SessionKind, ws: Option<&str>, dir: Option<PathBuf>, fence: FenceState) -> LiveSession {
    LiveSession { kind, workspace_id: ws.map(str::to_string), start_dir: dir, fence }
}

fn hire(c: &Connection, inst: &str, ws: &str, actor: &str, obo: Option<&str>) {
    c.execute("INSERT INTO agent_instances (id, actor, on_behalf_of, created_at) VALUES (?1, ?2, ?3, 1)", rusqlite::params![inst, actor, obo])
        .expect("instance");
    c.execute("INSERT INTO agent_instance_members (instance_id, workspace_id) VALUES (?1, ?2)", rusqlite::params![inst, ws]).expect("member");
}

fn switch_on(c: &Connection, ws: &str, column: &str) {
    c.execute(&format!("UPDATE projects SET {column} = 1 WHERE id = ?1"), [ws]).expect("switch");
}

/// No text in `s` looks like a release number (T-COPY-1).
fn no_release_number(s: &str) {
    let b = s.as_bytes();
    for i in 0..b.len().saturating_sub(2) {
        assert!(!(b[i].is_ascii_digit() && b[i + 1] == b'.' && b[i + 2].is_ascii_digit()), "release number in: {s}");
    }
}

// ── agents.isolation ─────────────────────────────────────────────────

/// T-AG-1, T-AG-2, T-AG-3, T-AG-3a, T-AG-3b, T-AG-3d, T-AG-3g.
#[test]
fn isolation_from_live_sessions_only() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    ws(&rig, &c, "ws_ops", "ops");

    rig.fences = Some(vec![]);
    let out = rig.run();
    let r = item(&out, "agents.isolation", "ws_sales");
    assert_eq!((r.status, r.reason.as_str()), (Status::Unknown, NOT_RUNNING), "T-AG-1");

    rig.fences = Some(vec![fenced("ws_sales"), fenced("ws_sales"), fenced("ws_ops")]);
    let out = rig.run();
    assert_eq!(item(&out, "agents.isolation", "ws_sales").status, Status::Pass, "T-AG-2");
    assert_eq!(head(&out, "agents.isolation").0, Status::Pass);

    rig.fences = Some(vec![fenced("ws_sales"), unfenced("ws_sales"), fenced("ws_ops")]);
    let out = rig.run();
    let r = item(&out, "agents.isolation", "ws_sales");
    assert_eq!(r.status, Status::Gap, "T-AG-3");
    assert!(r.reason.contains("unfenced (no record)"), "T-AG-3d: {}", r.reason);
    assert!(r.self_reported, "the unfenced agent's line is labelled");
    assert_eq!(r.fix.as_deref(), Some(agents::isolation_fix("sales").as_str()));
    no_release_number(&r.reason);

    // T-AG-3a: the intended mode is fence, the live session isn't.
    c.execute("UPDATE projects SET isolation_mode = 'fence'", []).expect("mode");
    let out = rig.run();
    let r = item(&out, "agents.isolation", "ws_sales");
    assert_eq!(r.status, Status::Gap, "T-AG-3a");
    assert!(r.reason.contains("set to `fence`") && r.reason.contains("started before the change"), "{}", r.reason);
    let ev = evidence(&out, "agents.isolation");
    assert_eq!(ev.facts["agents"][0]["intendedMode"], "fence", "kept as a fact");

    // T-AG-3b: intended fence never passes without a live fenced session.
    rig.fences = Some(vec![]);
    assert_eq!(item(&rig.run(), "agents.isolation", "ws_sales").status, Status::Unknown, "T-AG-3b: no live session");
    rig.fences = None;
    let out = rig.run();
    assert_eq!(item(&out, "agents.isolation", "ws_sales").status, Status::Unknown, "T-AG-3b: unreadable");
    assert_eq!(head(&out, "agents.isolation").0, Status::Unknown);

    // T-AG-3g: a build without the fence record: every live session reads
    // "unfenced (no record)", with no release number.
    rig.fences = Some(vec![unfenced("ws_sales"), unfenced("ws_ops")]);
    let out = rig.run();
    for id in ["ws_sales", "ws_ops"] {
        let r = item(&out, "agents.isolation", id);
        assert_eq!(r.status, Status::Gap);
        assert!(r.reason.contains("no record"), "{}", r.reason);
        no_release_number(&r.reason);
        no_release_number(r.fix.as_deref().unwrap_or(""));
    }
}

/// T-AG-3c: on macOS a running agent is unfenced (gap, Mac fix with no
/// release promise), whatever its intended mode.
#[test]
fn isolation_on_a_mac_is_a_gap() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    c.execute("UPDATE projects SET isolation_mode = 'fence'", []).expect("mode");
    rig.fences = Some(vec![fenced("ws_sales")]);
    let out = run_on(&rig, Platform::MacOs);
    let r = item(&out, "agents.isolation", "ws_sales");
    assert_eq!(r.status, Status::Gap, "T-AG-3c");
    assert!(r.reason.starts_with(MAC_UNFENCED.trim_end_matches('.')), "{}", r.reason);
    assert_eq!(r.fix.as_deref(), Some(agents::mac_fix().as_str()));
    no_release_number(r.fix.as_deref().unwrap_or(""));
    let p = item(&out, "agents.no_owner_token_or_sudo", "ws_sales");
    assert_eq!(p.status, Status::Gap, "a Mac agent can read the owner token");
    assert!(p.reason.contains("owner token") && !p.reason.contains(".,"), "{}", p.reason);
}

/// T-AG-3e, T-AG-3h (collector side): a session that keeps its fenced
/// record reads fenced; one adopted with no record, or whose record didn't
/// match the running process, reads unfenced whatever `isolation_mode`
/// says; an unreadable session list reads unknown, never fenced.
#[test]
fn isolation_after_a_restart() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_a", "alpha");
    ws(&rig, &c, "ws_b", "beta");
    ws(&rig, &c, "ws_c", "gamma");
    c.execute("UPDATE projects SET isolation_mode = 'fence'", []).expect("mode");
    let mismatch = "The fence record doesn't match the running process.";
    rig.fences = Some(vec![
        fenced("ws_a"),
        session(SessionKind::Agent, Some("ws_b"), None, FenceState::NoRecord),
        session(SessionKind::Agent, Some("ws_c"), None, FenceState::Unfenced { reason: mismatch.into() }),
    ]);
    let out = rig.run();
    assert_eq!(item(&out, "agents.isolation", "ws_a").status, Status::Pass);
    let b = item(&out, "agents.isolation", "ws_b");
    assert_eq!(b.status, Status::Gap);
    assert!(b.reason.contains("no record") && b.self_reported, "{}", b.reason);
    let cc = item(&out, "agents.isolation", "ws_c");
    assert_eq!(cc.status, Status::Gap, "T-AG-3h: a record that fails the adoption check");
    assert!(cc.reason.contains("doesn't match the running process") && cc.self_reported, "{}", cc.reason);
    rig.fences = None;
    let out = rig.run();
    for id in ["ws_a", "ws_b", "ws_c"] {
        assert_eq!(item(&out, "agents.isolation", id).status, Status::Unknown, "{id}: unreadable is never fenced");
    }
}

/// T-AG-3f: tabs and worktree chats map to a workspace by whole folder
/// components; a string-prefix near miss doesn't; a session in no
/// workspace goes in the server item, folder as `~/…`.
#[test]
fn isolation_maps_tabs_by_folder() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    let sales = work(&rig, "sales");
    let near = PathBuf::from(format!("{}2", sales.to_string_lossy()));
    let scratch = rig.home.parent().expect("parent").join("scratch");
    rig.fences = Some(vec![
        fenced("ws_sales"),
        session(SessionKind::Tab, None, Some(sales.join("sub")), FenceState::Fenced { mode: "block".into() }),
        session(SessionKind::Worktree, None, Some(sales.join("sub")), FenceState::NoRecord),
        session(SessionKind::Tab, None, Some(near.clone()), FenceState::Fenced { mode: "block".into() }),
        session(SessionKind::Tab, None, Some(scratch), FenceState::NoRecord),
    ]);
    let out = rig.run();
    let r = item(&out, "agents.isolation", "ws_sales");
    assert_eq!(r.status, Status::Gap, "the worktree chat in sales/sub counts for sales: {}", r.reason);
    let u = item(&out, "agents.isolation", UNMAPPED_ID);
    assert_eq!(u.subject_kind, SubjectKind::Server);
    assert_eq!(u.status, Status::Gap);
    assert!(u.reason.contains("`~/scratch`"), "{}", u.reason);
    let facts = &evidence(&out, "agents.isolation").facts;
    let dirs: Vec<&str> = facts["unmapped"].as_array().expect("unmapped").iter().filter_map(|x| x["dir"].as_str()).collect();
    assert_eq!(dirs.len(), 2, "the near miss and ~/scratch are unmapped: {dirs:?}");
    assert!(dirs.contains(&"~/scratch") && dirs.iter().all(|d| d.starts_with('~')), "{dirs:?}");
    let all = format!("{:?}", evidence(&out, "agents.isolation"));
    assert!(!all.contains(&rig.home.parent().expect("parent").to_string_lossy().to_string()), "no absolute home path kept");
}

// ── agents.named_principal ───────────────────────────────────────────

/// T-AG-4, T-AG-5, T-AG-6, T-AG-7, T-AG-8, T-AG-11, T-AG-12.
#[test]
fn named_principal_sources() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    for (id, h) in [("ws_a", "alpha"), ("ws_b", "beta"), ("ws_c", "gamma"), ("ws_d", "delta"), ("ws_e", "epsilon"), ("ws_f", "phi")] {
        ws(&rig, &c, id, h);
    }
    hire(&c, "in_1", "ws_a", "user:dana", None);
    hire(&c, "in_2", "ws_b", "owner-token", None);
    hire(&c, "in_3", "ws_c", "api-key:k9", Some("obo-claim-7f3"));
    hire(&c, "in_4", "ws_d", "api-key:k1", None);
    c.execute("UPDATE projects SET principal_login = 'u_2', principal_set_by = 'login:u_1', principal_set_at = 5 WHERE id = 'ws_f'", [])
        .expect("principal");
    // T-AG-11: an agent-writable template lock is never read.
    rig.write("../work/epsilon/.k2/agent/template.lock", "by: alex\n");
    rig.fences = Some(["ws_a", "ws_b", "ws_c", "ws_d", "ws_e", "ws_f"].iter().map(|w| fenced(w)).collect());
    let out = rig.run();
    let id = "agents.named_principal";
    let a = item(&out, id, "ws_a");
    assert_eq!(a.status, Status::Pass, "T-AG-4: {}", a.reason);
    assert_eq!(a.subject_owner, None, "a hire by a login gives no subject owner (Q1)");
    assert_eq!(item(&out, id, "ws_b").status, Status::Pass, "T-AG-5");
    for (w, t) in [("ws_c", "T-AG-6"), ("ws_d", "T-AG-7")] {
        let r = item(&out, id, w);
        assert_eq!(r.status, Status::Unknown, "{t}");
        assert!(r.reason.to_ascii_lowercase().contains("asserted"), "{t}: {}", r.reason);
    }
    assert!(!format!("{:?}", out.evidence).contains("obo-claim-7f3"), "on_behalf_of text is never kept");
    let e = item(&out, id, "ws_e");
    assert_eq!(e.status, Status::Gap, "T-AG-8, T-AG-11: {}", e.reason);
    assert!(e.reason.contains("No creator recorded"));
    let f = item(&out, id, "ws_f");
    assert_eq!(f.status, Status::Pass, "T-AG-12: {}", f.reason);
    assert_eq!(f.subject_owner.as_deref(), Some("u_2"), "the login id, never the name");
    assert!(f.reason.contains("dana"), "{}", f.reason);
    assert_eq!(head(&out, id).0, Status::Gap);
}

/// T-AG-9, T-AG-10, T-AG-12b: the self-reported rule.
#[test]
fn named_principal_is_self_reported_while_an_agent_is_unfenced() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_a", "alpha");
    ws(&rig, &c, "ws_b", "beta");
    ws(&rig, &c, "ws_f", "phi");
    hire(&c, "in_1", "ws_a", "user:dana", None);
    c.execute("UPDATE projects SET principal_login = 'u_2' WHERE id = 'ws_f'", []).expect("principal");
    rig.fences = Some(vec![unfenced("ws_a"), unfenced("ws_b"), fenced("ws_f")]);
    let out = rig.run();
    let id = "agents.named_principal";
    let a = item(&out, id, "ws_a");
    assert_eq!(a.status, Status::Unknown, "T-AG-9");
    assert!(a.reason.starts_with("Self-reported") && a.reason.contains("`alpha`") && a.self_reported, "{}", a.reason);
    let b = item(&out, id, "ws_b");
    assert_eq!(b.status, Status::Gap, "T-AG-10: a self-reported failure still shows");
    assert!(b.self_reported);
    let f = item(&out, id, "ws_f");
    assert_eq!((f.status, f.reason.as_str()), (Status::Unknown, SELF_REPORTED_RECORD), "T-AG-12b");
}

/// A hirer's person is inherited up to 4 deep; a loop or a deeper chain
/// names no one.
#[test]
fn named_principal_inherits_from_the_hirer() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    for i in 0..7 {
        ws(&rig, &c, &format!("ws_{i}"), &format!("agent{i}"));
    }
    c.execute("UPDATE projects SET principal_login = 'u_1' WHERE id = 'ws_0'", []).expect("principal");
    for i in 1..7 {
        hire(&c, &format!("in_{i}"), &format!("ws_{i}"), &format!("agent:ws_{}", i - 1), None);
    }
    ws(&rig, &c, "ws_x", "loopx");
    ws(&rig, &c, "ws_y", "loopy");
    hire(&c, "in_x", "ws_x", "agent:ws_y", None);
    hire(&c, "in_y", "ws_y", "agent:ws_x", None);
    rig.fences = Some((0..7).map(|i| fenced(&format!("ws_{i}"))).chain([fenced("ws_x"), fenced("ws_y")]).collect());
    let out = rig.run();
    let id = "agents.named_principal";
    for i in 1..=4 {
        let r = item(&out, id, &format!("ws_{i}"));
        assert_eq!(r.status, Status::Pass, "depth {i}: {}", r.reason);
        assert_eq!(r.subject_owner.as_deref(), Some("u_1"), "depth {i} inherits the hirer's person");
    }
    for i in 5..7 {
        let r = item(&out, id, &format!("ws_{i}"));
        assert_eq!((r.status, r.subject_owner.as_deref()), (Status::Gap, None), "depth {i} is past the cap");
    }
    assert_eq!(item(&out, id, "ws_x").status, Status::Gap, "a hire loop names no one");
}

// ── agents.no_plaintext_secrets ──────────────────────────────────────

/// T-AG-13, T-AG-14, T-AG-14b.
#[test]
fn plaintext_findings_map_by_whole_folders() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    ws(&rig, &c, "ws_ops", "ops");
    rig.fences = Some(vec![fenced("ws_sales"), fenced("ws_ops")]);
    let sales = work(&rig, "sales");
    let home = rig.home.parent().expect("parent").to_path_buf();
    rig.reads.doctor = Some(json!({"ok": true, "findings": [
        {"level": "warning", "code": "plaintext_env", "path": sales.join("app/.env"), "message": "API_KEY in plain text"},
        {"level": "warning", "code": "plaintext_env", "path": format!("{}2/.env", sales.to_string_lossy()), "message": "x"},
        {"level": "info", "code": "cli_credential_file", "path": home.join(".npmrc"), "message": "token"},
        {"level": "info", "code": "rotation_due", "message": "y"},
    ]}));
    let out = rig.run();
    let id = "agents.no_plaintext_secrets";
    let s = item(&out, id, "ws_sales");
    assert_eq!(s.status, Status::Gap, "T-AG-13");
    assert!(s.reason.contains("`app/.env`"), "{}", s.reason);
    assert_eq!(
        s.fix.as_deref(),
        Some(format!("Move the secrets in `app/.env` into the vault: `{} vault import app/.env`.", crate::brand::CLI_NAME).as_str()),
        "T-AG-14b"
    );
    assert_eq!(item(&out, id, "ws_ops").status, Status::Pass, "T-AG-14");
    let h = item(&out, id, HOME_ID);
    assert_eq!(h.status, Status::Gap);
    assert!(h.reason.contains("`~/.npmrc`"), "{}", h.reason);
    assert!(!h.reason.contains("app/.env"));
    let near = rows(&out, id).iter().any(|r| r.subject_id == "ws_sales" && r.reason.contains("2/.env"));
    assert!(!near, "the string-prefix near miss isn't mapped to sales");
    for r in rows(&out, id) {
        assert!(!r.fix.clone().unwrap_or_default().contains("--fix"), "no --fix (C-5)");
    }
    let facts = evidence(&out, "vault.plaintext_scan").facts.to_string();
    assert!(!facts.contains("API_KEY") && !facts.contains(&home.to_string_lossy().to_string()), "messages and absolute home paths are never kept");
}

// ── agents.no_owner_token_or_sudo ────────────────────────────────────

fn sudo_item(out: &RunOutcome) -> &StoredResult {
    item(out, "agents.no_owner_token_or_sudo", SUDO_ID)
}

/// T-AG-15, T-AG-16, T-AG-17b (env), T-AG-18, T-AG-20, T-AG-26.
#[test]
fn privilege_owner_token_and_sudo() {
    let mut rig = Rig::new();
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    let canary = format!("ghp_{}", uuid::Uuid::new_v4().simple());
    rig.write("daemon.token", &canary);
    rig.write("connect-sessions.json", &json!({"sessions": {canary.clone(): {}}}).to_string());
    rig.fences = Some(vec![unfenced("ws_sales")]);
    let out = rig.run();
    let id = "agents.no_owner_token_or_sudo";
    let a = item(&out, id, "ws_sales");
    assert_eq!(a.status, Status::Gap, "T-AG-15");
    assert!(a.reason.contains("owner token"), "{}", a.reason);
    assert!(!format!("{:?}{:?}", out.evidence, out.results).contains(&canary), "the owner token and sessions are never read");
    // T-AG-16, T-AG-26: K2's own line (and its Defaults line) only.
    assert_eq!(sudo_item(&out).status, Status::Pass, "T-AG-16");
    rig.fences = Some(vec![fenced("ws_sales")]);
    let out = rig.run();
    assert_eq!(head(&out, id).0, Status::Pass, "T-AG-16: check pass");
    let sudo = &evidence(&out, "agents.privilege").facts["sudo"];
    assert_eq!(sudo["k2Lines"][0]["command"], "/usr/local/libexec/k2-root-helper");
    assert!(!sudo.to_string().contains("requiretty"), "T-AG-26: Defaults lines aren't kept");
    // T-AG-17b: the request is the non-root list in the C locale.
    let calls = rig.reads.sudo_calls.lock().expect("calls").clone();
    assert!(!calls.is_empty());
    for req in &calls {
        assert_eq!(*req, SUDO_REQUEST);
        assert_eq!((req.program, req.args), ("/usr/bin/sudo", &["-n", "-l"][..]));
        assert!(req.env.contains(&("LC_ALL", "C")), "{:?}", req.env);
        assert_eq!(req.timeout, Duration::from_secs(5));
    }
    // T-AG-18, T-AG-20.
    rig.reads.sudo = Some(sudo_out(&[ROOT_HELPER_LINE, "(root) NOPASSWD: /bin/bash"]));
    let out = rig.run();
    let s = sudo_item(&out);
    assert_eq!(s.status, Status::Gap, "T-AG-18");
    assert!(s.reason.contains("/bin/bash") && !s.reason.contains("k2-root-helper"), "{}", s.reason);
    let fix = s.fix.clone().unwrap_or_default();
    assert!(fix.contains("/bin/bash") && !fix.contains("k2-root-helper") && !fix.contains("dev.k2.power-helper"), "T-AG-20: {fix}");
}

/// T-AG-17, T-AG-17b: a hang, a password prompt, unparseable output,
/// sudo-rs and a non-C locale each read unknown, never pass.
#[test]
fn privilege_sudo_unknowns() {
    let mut rig = Rig::new();
    let cases = [
        SudoListOutput { timed_out: true, ..Default::default() },
        SudoListOutput { exit_code: Some(1), stderr: "sudo: a password is required\n".into(), ..Default::default() },
        SudoListOutput { exit_code: Some(0), stdout: "something else entirely\n".into(), ..Default::default() },
        SudoListOutput { exit_code: Some(0), stdout: sudo_out(&["(root) NOPASSWD: /bin/ls"]).stdout, resolved_program: Some("/usr/lib/cargo/bin/sudo".into()), ..Default::default() },
        SudoListOutput { exit_code: Some(0), stdout: "L'utilisateur svc peut exécuter les commandes suivantes sur server-01 :\n    (root) NOPASSWD: /bin/ls\n".into(), ..Default::default() },
        SudoListOutput { exit_code: Some(0), stdout: "User svc may run the following commands on server-01:\nnot indented\n".into(), ..Default::default() },
    ];
    for (i, case) in cases.into_iter().enumerate() {
        rig.reads.sudo = Some(case);
        let out = rig.run();
        assert_eq!(sudo_item(&out).status, Status::Unknown, "case {i}: {}", sudo_item(&out).reason);
        assert_eq!(head(&out, "encryption.vault_kek").0, Status::Unknown, "case {i}: the vault key's sudo half is unknown too");
    }
    // "may not run sudo" is no rights at all: pass.
    rig.reads.sudo = Some(SudoListOutput { exit_code: Some(1), stdout: "Sorry, user svc may not run sudo on server-01.\n".into(), ..Default::default() });
    assert_eq!(sudo_item(&rig.run()).status, Status::Pass);
}

/// T-AG-17 for the runner itself (no `sudo` involved): it stops a hung
/// child at its timeout, and it sets the locale it is given.
#[test]
fn the_sudo_runner_times_out_and_sets_the_environment() {
    let req = SudoRequest { program: "/bin/sh", args: &["-c", "exec sleep 30"], env: &[("LC_ALL", "C")], timeout: Duration::from_millis(300) };
    let t = Instant::now();
    let out = sudo_list_in_daemon(&req).expect("runs");
    assert!(out.timed_out && out.exit_code.is_none(), "{out:?}");
    assert!(t.elapsed() < Duration::from_secs(5), "stopped within the timeout");
    let req = SudoRequest { program: "/bin/sh", args: &["-c", "printf %s \"$LC_ALL\""], env: SUDO_REQUEST.env, timeout: Duration::from_secs(5) };
    let out = sudo_list_in_daemon(&req).expect("runs");
    assert_eq!((out.exit_code, out.stdout.as_str()), (Some(0), "C"));
    let missing = SudoRequest { program: "/nonexistent/sudo", ..SUDO_REQUEST };
    assert!(sudo_list_in_daemon(&missing).is_err());
}

/// The request is exactly `/usr/bin/sudo -n -l` in the C locale with wide
/// columns, and that program keeps the daemon's session (`bg_proc`'s
/// `SUDO_PATHS`). The runner's child reads a closed stdin, and stopped at
/// the timeout it is gone, not left running. Unix only: it checks the
/// stopped child's process id.
#[cfg(unix)]
#[test]
fn the_sudo_runner_closes_stdin_and_leaves_no_child() {
    assert_eq!(SUDO_REQUEST.program, "/usr/bin/sudo");
    assert_eq!(SUDO_REQUEST.args, ["-n", "-l"]);
    assert_eq!(SUDO_REQUEST.env, [("LC_ALL", "C"), ("LANG", "C"), ("COLUMNS", "4096")]);
    assert!(crate::bg_proc::keeps_session(std::ffi::OsStr::new(SUDO_REQUEST.program)));

    let req = SudoRequest { program: "/bin/sh", args: &["-c", "if read -r _; then echo got; else echo eof; fi"], env: SUDO_REQUEST.env, timeout: Duration::from_secs(5) };
    let out = sudo_list_in_daemon(&req).expect("runs");
    assert_eq!((out.exit_code, out.stdout.as_str()), (Some(0), "eof\n"), "stdin closed");

    let pid_file = std::env::temp_dir().join(format!("k2-sudo-run-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    let path: &'static str = Box::leak(pid_file.to_string_lossy().into_owned().into_boxed_str());
    let args: &'static [&'static str] = Box::leak(vec!["-c", "echo $$ > \"$0\"; exec sleep 30", path].into_boxed_slice());
    let req = SudoRequest { program: "/bin/sh", args, env: SUDO_REQUEST.env, timeout: Duration::from_secs(2) };
    let out = sudo_list_in_daemon(&req).expect("runs");
    assert!(out.timed_out && out.exit_code.is_none(), "{out:?}");
    let pid: i32 = std::fs::read_to_string(&pid_file).expect("pid file").trim().parse().expect("pid");
    std::fs::remove_file(&pid_file).expect("remove pid file");
    // SAFETY: signal 0 sends nothing; it only asks whether `pid` exists.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    assert!(!alive, "the timed-out child {pid} is still running");
}

fn sudo_ok(facts: &Value) -> bool {
    facts["result"] == "ok"
}

fn sudo_on(platform: Platform, lines: &[&str]) -> Value {
    sudo_facts(Ok(sudo_out(lines)), platform)
}

/// T-AG-19, T-AG-25, T-AG-16b: exact matches only. A line that needs a
/// password isn't a NOPASSWD entry, so it never makes the item a gap.
#[test]
fn k2_sudo_lines_are_excluded_by_exact_match_only() {
    let ok = sudo_ok;
    let linux = |lines: &[&str]| sudo_on(Platform::Linux, lines);
    let mac = |lines: &[&str]| sudo_on(Platform::MacOs, lines);
    assert!(ok(&linux(&[ROOT_HELPER_LINE][..])), "T-AG-16");
    assert!(ok(&linux(&["(root) /usr/local/libexec/k2-root-helper"][..])), "a password line isn't a NOPASSWD entry");
    for near in [
        "(root) NOPASSWD: /usr/local/libexec/k2-root-helper *",
        "(ALL) NOPASSWD: /usr/local/libexec/k2-root-helper",
        "(root) NOPASSWD: /usr/local/libexec/k2-root-helper, /bin/true",
    ] {
        let f = linux(&[near][..]);
        assert!(!ok(&f), "T-AG-19: {near} is not excluded: {f}");
    }
    let power = "(root) NOPASSWD: /Library/PrivilegedHelperTools/dev.k2.power-helper";
    assert!(ok(&mac(&[power][..])), "T-AG-16b");
    let signers = ["(_k2sign) NOPASSWD: /usr/local/libexec/k2sign/k2sign", "(_k2sign) NOPASSWD: /usr/local/libexec/k2-signer/k2-signer"];
    let f = mac(&[power, signers[0], signers[1]][..]);
    assert!(ok(&f), "T-AG-25");
    assert_eq!(f["k2Lines"].as_array().map(Vec::len), Some(3), "excluded signer lines are in the facts");
    for near in [
        "(root) NOPASSWD: /usr/local/libexec/k2sign/k2sign",
        "(root) NOPASSWD: /usr/local/libexec/k2-signer/k2-signer",
        "(_k2sign) NOPASSWD: /usr/local/libexec/k2sign/other",
    ] {
        let f = mac(&[power, near][..]);
        assert!(!ok(&f), "T-AG-25 near miss {near}");
        let cmd = near.rsplit(' ').next().expect("cmd");
        assert!(f["other"].to_string().contains(cmd));
    }
    assert!(!ok(&linux(&[power][..])), "the Mac line isn't excluded on Linux");
}

/// T-AG-21: arguments, host names and Defaults are never kept.
#[test]
fn sudo_facts_keep_run_as_nopasswd_and_path_only() {
    let canary = format!("ghp_{}", uuid::Uuid::new_v4().simple());
    let curl = format!("(root) NOPASSWD: /usr/bin/curl -H token:{canary}");
    let mut o = sudo_out(&[ROOT_HELPER_LINE, curl.as_str()]);
    o.stdout = o.stdout.replace("server-01", &format!("{canary}-host"));
    o.stdout = o.stdout.replace("env_reset", &format!("mailto=\"{canary}@example.com\", env_reset"));
    let f = sudo_facts(Ok(o), Platform::Linux);
    assert_eq!(f["other"], json!([{"runAs": "root", "nopasswd": true, "command": "/usr/bin/curl"}]));
    assert!(!f.to_string().contains(&canary), "{f}");
}

/// T-AG-22, T-AG-23, T-AG-24: leftover K2 helper lines.
#[test]
fn leftover_k2_sudo_lines_get_their_own_reason() {
    let mut rig = Rig::new();
    let p = crate::brand::PRODUCT_NAME;
    for (line, shown) in [
        ("(root) NOPASSWD: /usr/local/libexec/k2-pg-helper", "root NOPASSWD /usr/local/libexec/k2-pg-helper"),
        ("(root) NOPASSWD: /usr/local/libexec/k2-mail-helper", "root NOPASSWD /usr/local/libexec/k2-mail-helper"),
        (
            "(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/chown, /usr/sbin/useradd",
            "root NOPASSWD /usr/bin/systemctl, /usr/bin/chown, /usr/sbin/useradd",
        ),
    ] {
        rig.reads.sudo = Some(sudo_out(&[ROOT_HELPER_LINE, line]));
        let out = rig.run();
        let s = sudo_item(&out);
        assert_eq!(s.status, Status::Gap, "T-AG-22: {line}");
        let fix = s.fix.clone().unwrap_or_default();
        let want = format!("{} Updating {p} removes it.", leftover_sentence());
        assert!(s.reason.contains(&leftover_sentence()) && s.reason.contains(shown), "{}", s.reason);
        assert!(fix.contains(&want) && fix.contains(shown), "T-AG-22 fix: {fix}");
        assert!(!s.reason.contains("Other passwordless sudo entries: `/usr/bin/systemctl`"), "the sidecar line is never an ordinary entry");
        assert!(!fix.contains("k2-root-helper"), "T-AG-20");
        no_release_number(&s.reason);
        no_release_number(&fix);
    }
    // T-AG-23: at or past the version that removes them.
    let line = "root NOPASSWD /usr/local/libexec/k2-pg-helper";
    let past = leftover_fix(line, Some((9, 1, 0)), Some((9, 0, 0)));
    assert!(past.contains("This line was changed after") && past.contains("Review it and remove it if nothing uses it."), "{past}");
    assert!(!past.contains("removes it."), "{past}");
    let older = leftover_fix(line, Some((8, 9, 9)), Some((9, 0, 0)));
    assert!(older.ends_with(&format!("Updating {p} removes it.")), "{older}");
    for t in [past, older] {
        no_release_number(&t);
        assert!(!t.contains("9.0") && !t.contains("8.9"), "T-AG-24: {t}");
    }
}

/// The sudo item is Alakazam's on a rented server; the check is the
/// client's.
#[test]
fn the_sudo_item_is_labelled_alakazam_on_a_hosted_server() {
    let c = agents::Privilege::new(std::sync::Arc::new(super::NoDaemonReads));
    use crate::compliance::{OwnerLabel, OwnerMode};
    assert_eq!(
        c.item_owner("agents.no_owner_token_or_sudo", SubjectKind::Server, agents::SUDO_NAME, OwnerMode::Hosted),
        Some(OwnerLabel::Alakazam)
    );
    assert_eq!(c.item_owner("agents.no_owner_token_or_sudo", SubjectKind::Agent, "sales", OwnerMode::Hosted), None);
    assert_eq!(c.item_owner("agents.no_owner_token_or_sudo", SubjectKind::Server, agents::SUDO_NAME, OwnerMode::SelfHosted), None);
}

// ── B2 agents.sensitive_approved ─────────────────────────────────────

fn approval(c: &Connection, id: &str, payload: &[u8], sha: &str, record: Option<&str>, by: &str, answered_at: i64) {
    c.execute(
        "INSERT INTO approval_requests (id, workspace_id, person_id, person_login, payload, payload_sha256, kind, rp, nonce, answer_by, state, record, key_id, alg, device, answered_by, answered_via, created_at, answered_at) \
         VALUES (?1, 'ws_sales', 'u_2', 'dana', ?2, ?3, 'deploy', 'rp.example', ?1, 0, 'approved', ?4, 'kid', 'ed25519', 'Pocket phone', ?5, 'phone', ?6, ?6)",
        rusqlite::params![id, payload, sha, record, by, answered_at],
    )
    .expect("approval");
}

/// T-B2-1 to T-B2-6.
#[test]
fn signed_approvals() {
    let rig = Rig::new();
    let c = rig.db();
    let id = "agents.sensitive_approved";
    let (st, why) = head(&rig.run(), id);
    assert_eq!((st, why.as_str()), (Status::Unknown, format!("Signed approvals aren't on this {} build.", crate::brand::PRODUCT_NAME).as_str()), "T-B2-1");
    let c2 = agent_db(&rig);
    drop(c);
    let now_s = rig.now / 1000;
    let canary = format!("ghp_{}", uuid::Uuid::new_v4().simple());
    // T-B2-6: only an older row, with a canary in payload, record and device.
    approval(&c2, "ap_old", canary.as_bytes(), &crate::compliance::store::sha256_hex(canary.as_bytes()), Some(&canary), "dana", now_s - 40 * 86_400);
    c2.execute("UPDATE approval_requests SET device = ?1 WHERE id = 'ap_old'", [&canary]).expect("device");
    let out = rig.run();
    let (st, why) = head(&out, id);
    assert_eq!((st, why.as_str()), (Status::Pass, "No signed approvals in the last 30 days."), "T-B2-6");
    assert!(!format!("{:?}{:?}", out.evidence, out.results).contains(&canary), "T-B2-6: payload, record and device never kept");

    let good = b"{\"deploy\":\"app-1\"}";
    let sha = crate::compliance::store::sha256_hex(good);
    approval(&c2, "ap_good", good, &sha, Some("{\"sig\":\"x\"}"), "dana", now_s - HOUR / 1000);
    let out = rig.run();
    let r = item(&out, id, "ap_good");
    assert_eq!((r.status, r.reason.as_str()), (Status::Pass, B2_PASS), "T-B2-2");
    let f = &evidence(&out, "agents.behaviour").facts["b2"]["rows"][0];
    assert_eq!(f["payloadHashOk"], true);
    assert!(f.get("payload").is_none() && f.get("record").is_none() && f.get("nonce").is_none() && f.get("device").is_none());

    approval(&c2, "ap_hash", good, &"0".repeat(64), Some("{}"), "dana", now_s - 60);
    approval(&c2, "ap_norec", good, &sha, None, "dana", now_s - 60);
    approval(&c2, "ap_other", good, &sha, Some("{}"), "lee", now_s - 60);
    let out = rig.run();
    for (aid, t) in [("ap_hash", "T-B2-3"), ("ap_norec", "T-B2-4"), ("ap_other", "T-B2-5")] {
        let r = item(&out, id, aid);
        assert_eq!(r.status, Status::Gap, "{t}: {}", r.reason);
        assert!(r.fix.as_deref().unwrap_or("").contains(&format!("Approval `{aid}`")) && r.fix.as_deref().unwrap_or("").contains("`dana`"));
    }
    assert_eq!(head(&out, id).0, Status::Gap);
}

// ── B3 agents.elevated_approved ──────────────────────────────────────

fn pr(c: &Connection, id: &str, ws: &str, action: &str, by: Option<&str>, at_s: i64) {
    c.execute(
        "INSERT INTO permission_requests (id, workspace_id, action, state, answered_by, answered_at, why, params_json) VALUES (?1, ?2, ?3, 'approved', ?4, ?5, 'please', '{}')",
        rusqlite::params![id, ws, action, by, at_s],
    )
    .expect("request");
}

/// T-B3-1, T-B3-2, T-B3-3, T-B3-4, T-B3-5, T-B3-6 (legacy sources: no
/// `card_answers` table).
#[test]
fn elevated_switches_trace_to_approvals() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    for (id, h) in [("ws_a", "alpha"), ("ws_b", "beta"), ("ws_c", "gamma"), ("ws_d", "delta"), ("ws_e", "epsilon"), ("ws_f", "phi")] {
        ws(&rig, &c, id, h);
        switch_on(&c, id, "agents_can_hire_agents");
    }
    c.execute("UPDATE projects SET principal_login = 'u_2' WHERE id = 'ws_f'", []).expect("principal");
    let at = rig.now / 1000 - 3600;
    pr(&c, "pr_1", "ws_a", "agents.hire", Some("alex"), at);
    pr(&c, "pr_5", "ws_e", "agents.hire", None, at);
    pr(&c, "pr_6", "ws_f", "agents.hire", Some("dana"), at);
    let t = rig.now - 2 * HOUR;
    rig.write(
        access::AUTH_LOG,
        &[
            audit_line(t, "agent-access-set", "login:dana", "ok beta agents_hire=true", "203.0.113.9"),
            audit_line(t, "agent-access-set", "login:lee", "ok delta agents_hire=true", "203.0.113.9"),
        ]
        .join("\n"),
    );
    rig.fences = Some(["ws_a", "ws_b", "ws_c", "ws_d", "ws_e", "ws_f"].iter().map(|w| fenced(w)).collect());
    let out = rig.run();
    let id = "agents.elevated_approved";
    let col = "agents_can_hire_agents";
    let g = |w: &str| item(&out, id, &format!("{w}:{col}"));
    assert_eq!(g("ws_a").status, Status::Pass, "T-B3-1: {}", g("ws_a").reason);
    let b = g("ws_b");
    assert_eq!(b.status, Status::Pass, "T-B3-2: {}", b.reason);
    assert!(b.reason.contains("Matched by handle"), "{}", b.reason);
    assert_eq!((g("ws_c").status, g("ws_c").reason.as_str()), (Status::Unknown, NO_APPROVAL), "T-B3-3");
    let d = g("ws_d");
    assert_eq!(d.status, Status::Gap, "T-B3-4: {}", d.reason);
    assert_eq!(d.fix.as_deref(), Some(format!("Confirm `{col}` for `delta` in Settings → Agents, or turn it off.").as_str()));
    assert_eq!((g("ws_e").status, g("ws_e").reason.as_str()), (Status::Unknown, NO_APPROVAL), "T-B3-5");
    let f = g("ws_f");
    assert_eq!(f.status, Status::Pass, "T-B3-6");
    assert!(f.reason.contains("the agent's own principal"), "{}", f.reason);
    assert_eq!(f.subject_owner.as_deref(), Some("u_2"));
    let ev = evidence(&out, "agents.behaviour");
    let all = format!("{:?}", ev);
    assert!(!all.contains("please") && !all.contains("203.0.113.9"), "why and IPs never kept");

    // A later off, then a Member's on: the earlier approval no longer
    // explains the switch.
    rig.write(
        access::AUTH_LOG,
        &[
            audit_line(t, "agent-access-set", "login:dana", "ok beta agents_hire=true", "-"),
            audit_line(t + 1000, "agent-access-set", "login:dana", "ok beta agents_hire=false", "-"),
            audit_line(t + 2000, "agent-access-set", "login:lee", "ok beta agents_hire=true", "-"),
        ]
        .join("\n"),
    );
    assert_eq!(item(&rig.run(), id, &format!("ws_b:{col}")).status, Status::Gap, "only on-events after the last off count");

    // The self-reported rule: another agent unfenced.
    rig.fences = Some(vec![fenced("ws_a"), unfenced("ws_b")]);
    let out = rig.run();
    let a = item(&out, id, &format!("ws_a:{col}"));
    assert_eq!((a.status, a.reason.as_str(), a.self_reported), (Status::Unknown, SELF_REPORTED_RECORD, true));
}

/// T-B3-7: handles resolve to workspace ids as of the event; ambiguity
/// and a handle that changed hands read unknown, matched to neither.
#[test]
fn elevated_switch_events_resolve_handles() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    switch_on(&c, "ws_sales", "agents_can_hire_agents");
    rig.fences = Some(vec![fenced("ws_sales")]);
    let t = rig.now - 2 * HOUR;
    rig.write(access::AUTH_LOG, &audit_line(t, "agent-access-set", "login:dana", "ok sales agents_hire=true", "-"));
    let id = "agents.elevated_approved";
    let key = "ws_sales:agents_can_hire_agents";
    let out = rig.run();
    let r = item(&out, id, key);
    assert_eq!(r.status, Status::Pass, "first: {}", r.reason);
    assert!(r.reason.contains("Matched by handle"));
    assert_eq!(evidence(&out, "agents.behaviour").facts["b3"]["switches"][0]["events"][0]["matched"], "handle");

    // Two workspaces answer to `sales` (a name with no handle): no match.
    c.execute("INSERT INTO projects (id, name, path) VALUES ('ws_two', 'sales', '/srv/two')", []).expect("dup");
    let r = item(&rig.run(), id, key).clone();
    assert_eq!((r.status, r.reason.as_str()), (Status::Unknown, NO_APPROVAL), "second: {}", r.reason);
    c.execute("DELETE FROM projects WHERE id = 'ws_two'", []).expect("rm");

    // Third: `ws_a` held `sales` when the event was written, was renamed,
    // and `ws_sales` took the handle: changed hands, matched to neither.
    ws(&rig, &c, "ws_a", "sales-old");
    switch_on(&c, "ws_a", "agents_can_hire_agents");
    c.execute("INSERT INTO project_handle_aliases (project_id, alias) VALUES ('ws_a', 'sales')", []).expect("alias");
    rig.fences = Some(vec![fenced("ws_sales"), fenced("ws_a")]);
    let out = rig.run();
    let r = item(&out, id, key);
    assert_eq!((r.status, r.reason.as_str()), (Status::Unknown, CHANGED_HANDS), "third");
    let a = item(&out, id, "ws_a:agents_can_hire_agents");
    assert_eq!((a.status, a.reason.as_str()), (Status::Unknown, CHANGED_HANDS), "matched to neither");

    // A holder created after the event can't have held the handle then.
    c.execute("DELETE FROM project_handle_aliases", []).expect("rm alias");
    c.execute("UPDATE projects SET created_at = ?1 WHERE id = 'ws_sales'", [rig.now / 1000 - 60]).expect("created");
    assert_eq!(item(&rig.run(), id, key).reason, CHANGED_HANDS, "created after the event");
    // A retired handle that another workspace had: changed hands.
    c.execute("UPDATE projects SET created_at = 1 WHERE id = 'ws_sales'", []).expect("created");
    assert_eq!(item(&rig.run(), id, key).status, Status::Pass);
    c.execute("INSERT INTO retired_workspace_handles (handle, former_workspace_id) VALUES ('sales', 'ws_gone')", []).expect("retired");
    assert_eq!(item(&rig.run(), id, key).reason, CHANGED_HANDS, "retired by another workspace");
}

/// A card answer row as the table's own defaults fill it, seeded through
/// the record's append API (the only writer of `card_answers`).
pub(super) fn ca_row(event: &str, action: &str, ws: &str, kind: &str, id: &str, role: Option<&str>, decision: &str, at_s: i64) -> crate::card_answers::NewRow {
    crate::card_answers::NewRow {
        event: event.into(),
        at: at_s,
        tier: "admin".into(),
        kind: "permission".into(),
        action: Some(action.into()),
        asked_by_kind: "agent".into(),
        asked_by_workspace_id: Some(ws.into()),
        on_behalf_of_source: "none".into(),
        approver_kind: kind.into(),
        approver_id: id.into(),
        approver_name: Some(id.into()),
        approver_role: role.map(str::to_string),
        auth_method: "password".into(),
        proof: "click".into(),
        surface: "desktop".into(),
        surface_source: "claimed".into(),
        place: "thread".into(),
        decision: decision.into(),
        scope_kind: "workspace".into(),
        grant: "until_revoked".into(),
        outcome: "applied".into(),
        ..Default::default()
    }
}

fn ca(c: &Connection, _row: &str, event: &str, action: &str, ws: &str, kind: &str, id: &str, role: Option<&str>, decision: &str, at_s: i64) {
    ca_append(c, &ca_row(event, action, ws, kind, id, role, decision, at_s));
}

/// One answer-record row on this rig's own database. `append` anchors the
/// head into the process's one anchor sink, and under plain `cargo test`
/// another test (card_answers_tests' fixture) may have its test vault
/// installed there: a row of this table landing in it breaks that test's
/// chain check. So: no sink while it appends, under the env lock every
/// sink-installing test holds (and no forced failure another test armed
/// is spent here).
pub(super) fn ca_append(c: &Connection, row: &crate::card_answers::NewRow) {
    let _no_sink = crate::card_answers::AnchorSinkGuard::set(None);
    crate::card_answers::append(c, row).expect("card answer");
}

/// B3 prefers K2's `card_answers` record when the table is there
/// (contract `k2.cards.answers` schema 1): `set_directly`, `answered` and
/// `revoked` rows; an unknown enum value or a reported missing write
/// reads unknown; a switch the record doesn't cover falls back.
#[test]
fn elevated_switches_prefer_the_card_answers_record() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    c.execute_batch(CARD_ANSWERS).expect("card_answers");
    for (id, h) in [("ws_a", "alpha"), ("ws_b", "beta"), ("ws_c", "gamma"), ("ws_d", "delta"), ("ws_e", "epsilon")] {
        ws(&rig, &c, id, h);
        switch_on(&c, id, "agents_can_manage_vault");
    }
    rig.fences = Some(["ws_a", "ws_b", "ws_c", "ws_d", "ws_e"].iter().map(|w| fenced(w)).collect());
    let at = rig.now / 1000 - 3600;
    ca(&c, "ca_1", "set_directly", "vault.manage", "ws_a", "owner_token", "owner", None, "approved", at);
    ca(&c, "ca_2", "answered", "vault.manage", "ws_b", "login", "u_3", Some("member"), "approved", at);
    ca(&c, "ca_3", "answered", "vault.manage", "ws_c", "login", "u_2", Some("superuser"), "approved", at);
    ca(&c, "ca_4", "answered", "vault.manage", "ws_d", "login", "u_2", Some("admin"), "approved", at - 10);
    ca(&c, "ca_5", "revoked", "vault.manage", "ws_d", "login", "u_2", Some("admin"), "revoked", at);
    // ws_e: not in the record; the legacy request traces it.
    pr(&c, "pr_e", "ws_e", "vault.manage", Some("alex"), at);
    // A legacy approval for ws_b is ignored: the record covers that switch.
    pr(&c, "pr_b", "ws_b", "vault.manage", Some("alex"), at);
    let id = "agents.elevated_approved";
    let g = |out: &RunOutcome, w: &str| item(out, id, &format!("{w}:agents_can_manage_vault")).clone();

    rig.reads.card_verify = Some(json!({"kind": "ok", "rows": 5, "total": 5, "missing_writes": 0, "anchors": "checked", "secret": "x"}));
    let out = rig.run();
    assert_eq!(g(&out, "ws_a").status, Status::Pass, "set_directly by the owner token: {}", g(&out, "ws_a").reason);
    assert_eq!(g(&out, "ws_b").status, Status::Gap, "answered by a Member (role at the time)");
    let cc = g(&out, "ws_c");
    assert_eq!(cc.status, Status::Unknown, "an unknown role value reads unknown");
    assert!(cc.reason.contains("doesn't know"), "{}", cc.reason);
    assert_eq!((g(&out, "ws_d").status, g(&out, "ws_d").reason), (Status::Unknown, NO_APPROVAL.to_string()), "revoked after the approval");
    assert_eq!(g(&out, "ws_e").status, Status::Pass, "a switch the record doesn't cover falls back");
    let facts = &evidence(&out, "agents.behaviour").facts;
    assert_eq!(facts["b3"]["cardAnswers"]["state"], "ok");
    assert!(facts["b3"]["cardAnswers"]["verify"].get("secret").is_none(), "the chain check goes through an allow-list");

    rig.reads.card_verify = Some(json!({"kind": "ok", "rows": 5, "total": 5, "missing_writes": 2}));
    let out = rig.run();
    let a = g(&out, "ws_a");
    assert_eq!(a.status, Status::Unknown, "missing_writes > 0 reads unknown");
    assert!(a.reason.contains("2 missing writes"), "{}", a.reason);
    assert_eq!(g(&out, "ws_e").status, Status::Pass, "the fallback switch isn't traced through the record");
    rig.reads.card_verify = None;
    assert_eq!(g(&rig.run(), "ws_a").status, Status::Unknown, "an unverified record never passes");

    // An unknown event value.
    rig.reads.card_verify = Some(json!({"kind": "ok", "missing_writes": 0}));
    ca(&c, "ca_6", "reissued", "vault.manage", "ws_a", "owner_token", "owner", None, "approved", at + 5);
    assert_eq!(g(&rig.run(), "ws_a").status, Status::Unknown, "an unknown event reads unknown");
}

// ── W1, W2, W4 agents.built_* ────────────────────────────────────────

fn app(c: &Connection, id: &str, owner_ws: &str, created_by: &str, live: Option<&str>) {
    c.execute(
        "INSERT INTO apps (app_id, service_id, owner_workspace, created_by, live_deployment, live_tree_hash) VALUES (?1, ?2, ?3, ?4, ?5, 'tree1')",
        rusqlite::params![id, format!("svc-{id}"), owner_ws, created_by, live],
    )
    .expect("app");
}

fn deploy(c: &Connection, id: &str, app_id: &str, actor: &str, started_s: i64) {
    c.execute(
        "INSERT INTO deployments (id, app_id, actor, started_at, live_at, tree_hash) VALUES (?1, ?2, ?3, ?4, ?4, 'tree1')",
        rusqlite::params![id, app_id, actor, started_s],
    )
    .expect("deploy");
}

/// T-W1-1, T-W1-2, T-W1-3, T-W1-4.
#[test]
fn built_tools_inventory() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    ws(&rig, &c, "ws_x", "x");
    // A workspace whose display name is `sales` but whose handle isn't:
    // never the author of `agent:sales`.
    c.execute("INSERT INTO projects (id, name, path, handle, principal_login) VALUES ('ws_named', 'sales', '/srv/named', 'named', 'u_3')", [])
        .expect("named");
    c.execute("UPDATE projects SET principal_login = 'u_2' WHERE id = 'ws_sales'", []).expect("principal");
    c.execute("INSERT INTO projects (id, name, path, handle) VALUES ('ws_d1', 'dup', '/srv/d1', NULL), ('ws_d2', 'dup', '/srv/d2', NULL)", [])
        .expect("dups");
    let now_s = rig.now / 1000;
    app(&c, "app-1", "ws_sales", "agent:sales/s1", Some("dep-1"));
    deploy(&c, "dep-1", "app-1", "agent:sales/s1", now_s - 7200);
    app(&c, "app-owner", "ws_sales", "owner", None);
    c.execute("INSERT INTO workspace_heartbeats (id, project_id, name, created_by, body) VALUES ('hb-1', 'ws_sales', 'morning', '', 'wake up')", [])
        .expect("hb");
    c.execute("INSERT INTO jobs (id, workspace_id, name, created_by, argv_json) VALUES ('job-1', 'ws_x', 'sync', 'agent:x/s2', '[]'), ('job-2', 'ws_x', 'dup', 'agent:dup/s3', '[]'), ('job-3', 'ws_x', 'gone', 'agent:gone/s4', '[]'), ('job-o', 'ws_x', 'mine', 'owner', '[]')", [])
        .expect("jobs");
    rig.fences = Some(["ws_sales", "ws_x", "ws_named", "ws_d1", "ws_d2"].iter().map(|w| fenced(w)).collect());
    let out = rig.run();
    let id = "agents.built_tools_inventory";
    let a = item(&out, id, "app:app-1");
    assert_eq!(a.status, Status::Pass, "T-W1-1: {}", a.reason);
    assert_eq!(a.subject_owner.as_deref(), Some("u_2"), "matched by workspace id to ws_sales, never by name");
    let facts = &evidence(&out, agent_tools::BUILT_TOOLS_ID).facts;
    let tool = facts["tools"].as_array().expect("tools").iter().find(|t| t["toolId"] == "app:app-1").expect("app-1");
    assert_eq!(tool["author"]["workspaceId"], "ws_sales", "the item records the workspace id");
    assert!(rows(&out, id).iter().all(|r| r.subject_id != "app:app-owner" && r.subject_id != "job:job-o"), "tools people built aren't listed");
    assert_eq!(item(&out, id, "heartbeat:hb-1").status, Status::Unknown, "T-W1-2");
    let j = item(&out, id, "job:job-1");
    assert_eq!(j.status, Status::Gap, "T-W1-3: {}", j.reason);
    assert!(j.fix.as_deref().unwrap_or("").contains("`sync` was built by `x`"));
    for (t, why) in [("job:job-2", "more than one"), ("job:job-3", "matches no workspace")] {
        let r = item(&out, id, t);
        assert_eq!(r.status, Status::Unknown, "T-W1-4 {t}");
        assert!(r.reason.contains(why), "{}", r.reason);
        assert_eq!(r.subject_owner, None, "no workspace guessed");
    }
    assert!(!format!("{:?}", out.evidence).contains("wake up"), "heartbeat bodies are never read");
}

/// T-W2-1, T-W2-2, T-W2-3.
#[test]
fn built_versions_approved() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    c.execute("UPDATE projects SET principal_login = 'u_2' WHERE id = 'ws_sales'", []).expect("principal");
    rig.fences = Some(vec![fenced("ws_sales")]);
    let now_s = rig.now / 1000;
    for a in ["app-w", "app-d", "app-n"] {
        app(&c, a, "ws_sales", "agent:sales/s1", Some(&format!("{a}-v2")));
        deploy(&c, &format!("{a}-v1"), a, "agent:sales/s1", now_s - 2 * 86_400);
    }
    deploy(&c, "app-w-v2", "app-w", "agent:sales/s1", now_s - 3600);
    deploy(&c, "app-d-v2", "app-d", "user:dana", now_s - 3600);
    deploy(&c, "app-n-v2", "app-n", "agent:sales/s1", now_s - 3600);
    crate::deploy::audit::append(&c, "app", "app-w", "widening_approved", "owner:alex", None, &json!({"request": "w1"})).expect("audit");
    let out = rig.run();
    let id = "agents.built_versions_approved";
    let w = item(&out, id, "app:app-w");
    assert_eq!(w.status, Status::Pass, "T-W2-1: {}", w.reason);
    assert!(w.reason.contains("alex"));
    assert_eq!(item(&out, id, "app:app-d").status, Status::Pass, "T-W2-2");
    let n = item(&out, id, "app:app-n");
    assert_eq!((n.status, n.reason.as_str()), (Status::Unknown, "No approval on record for `app-n` v2."), "T-W2-3");
}

/// T-W4-1, T-W4-2, T-W4-3, T-W4-4.
#[test]
fn built_tools_access() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    c.execute("UPDATE projects SET principal_login = 'u_2' WHERE id = 'ws_sales'", []).expect("principal");
    rig.fences = Some(vec![fenced("ws_sales")]);
    for a in ["app-g", "app-a", "app-p", "app-s"] {
        app(&c, a, "ws_sales", "agent:sales/s1", None);
    }
    let now = rig.now;
    let grant = |gid: &str, consumer: &str, by: &str| GrantMeta {
        grant_id: gid.into(),
        secret_id: "OPENAI_KEY".into(),
        consumer: consumer.into(),
        delivery: "env".into(),
        granted_by: by.into(),
        granted_at: now - DAY,
        expires_at: None,
    };
    rig.meta.grants = Some(vec![grant("vg_1", "app:app-g", "login:alex"), grant("vg_2", "app:app-a", "agent:ws_sales")]);
    c.execute(
        "INSERT INTO app_widenings (id, kind, app_id, workspace_id, requested_by, status, decided_by, confirm_via, summary, body_json) VALUES \
         ('aw_p', 'egress', 'app-p', 'ws_sales', 'agent:sales', 'pending', NULL, NULL, 'reach api.example', '{}'), \
         ('aw_s', 'egress', 'app-s', 'ws_sales', 'agent:sales', 'approved', 'agent:sales', 'switch-2', 'reach api.example', '{}')",
        [],
    )
    .expect("widenings");
    let out = rig.run();
    let id = "agents.built_tools_access";
    assert_eq!(item(&out, id, "app:app-g").status, Status::Pass, "T-W4-1");
    let a = item(&out, id, "app:app-a");
    assert_eq!(a.status, Status::Gap, "T-W4-2");
    assert!(a.reason.contains("agent:ws_sales"), "{}", a.reason);
    assert_eq!(item(&out, id, "app:app-p").status, Status::Pass, "T-W4-3: pending isn't in effect");
    let s = item(&out, id, "app:app-s");
    assert_eq!((s.status, s.reason.as_str()), (Status::Pass, SWITCH_2_REASON), "T-W4-4");
    let b3 = &evidence(&out, agent_behaviour::BEHAVIOUR_ID).id;
    assert!(s.related_evidence.contains(b3), "links B3's evidence");
    assert!(!format!("{:?}", out.evidence).contains("reach api.example"), "widening summaries are never kept");
    rig.meta.grants = None;
    assert_eq!(item(&rig.run(), id, "app:app-g").status, Status::Unknown, "vault unreadable");
}

// ── whole card ───────────────────────────────────────────────────────

/// The expected card on a current build (§9): agents unfenced read gap
/// on isolation and the owner token, most agents have no named person,
/// and nothing in the Agents area passes while an agent is unfenced.
#[test]
fn agents_area_on_a_current_build() {
    let mut rig = Rig::new();
    people(&rig);
    let c = agent_db(&rig);
    ws(&rig, &c, "ws_sales", "sales");
    ws(&rig, &c, "ws_ops", "ops");
    rig.fences = Some(vec![unfenced("ws_sales")]);
    let out = rig.run();
    assert_eq!(head(&out, "agents.isolation").0, Status::Gap);
    assert_eq!(head(&out, "agents.named_principal").0, Status::Gap);
    assert_eq!(head(&out, "agents.no_owner_token_or_sudo").0, Status::Gap);
    for r in out.results.iter().filter(|r| r.check_id.starts_with("agents.") && r.subject_kind != SubjectKind::Server) {
        if r.subject_id == SUDO_ID || r.subject_id == HOME_ID {
            continue;
        }
        assert_ne!(r.status, Status::Pass, "{} {}: nothing in the Agents area passes while an agent is unfenced", r.check_id, r.subject_id);
    }
    let card = out.card(&rig.collectors(), rig.now, crate::compliance::OwnerMode::SelfHosted);
    for v in card.iter().filter(|v| v.area == crate::compliance::Area::Agents) {
        assert!(v.group.is_some(), "{}", v.id);
        if v.status == Status::Gap {
            assert!(v.fix.as_deref().is_some_and(|f| !f.is_empty()), "{} has a fix", v.id);
        }
    }
}
