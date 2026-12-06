//! The K5 Admin Agent's guard core, daemon side: the identity rules
//! (T-C8), the fence of the session (T-C3, session part) and the writer
//! table's coverage and money scan (T-C1, T-C2).

#![allow(unused_imports)]

use std::collections::HashMap;

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::{self as cu, Role as R};
use serde_json::{json, Value};

use super::fixture_tests::*;
use super::routes::{self, Request};
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::vault_routes::presence;

/// T-C3 (session part, C-3.4, G1): a fence setting is not a fenced
/// session. Bite: check the workspace's fence setting instead of the
/// session's and this goes red.
#[test]
fn a_session_started_before_the_fence_is_refused() {
    let e = env();
    let _f = fence_box::set(true);
    let (a, _) = seed(&e, "ses");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = ?1", [&a]).expect("fence");
    }
    let old = k2_core::session::SessionId::new();
    crate::session_fence::record(old, false);
    assert_eq!(fence_refusal(&a, Some(&old)).map(|r| r.code), Some(Some(codes::SESSION_UNFENCED)));
    let new = k2_core::session::SessionId::new();
    crate::session_fence::record(new, true);
    assert_eq!(fence_refusal(&a, Some(&new)), None);
    let unknown = k2_core::session::SessionId::new();
    assert_eq!(fence_refusal(&a, Some(&unknown)).map(|r| r.code), Some(Some(codes::SESSION_UNFENCED)), "no record: not fenced");
    let _g = fence_box::set(false);
    assert_eq!(fence_refusal(&a, Some(&old)).map(|r| r.code), Some(Some(codes::CANT_FENCE)), "a box that can't fence: no admin agent (the Steward, 12-04)");
}

// ── T-C8: identity ──────────────────────────────────────────────────

fn shims(e: &Env) -> k2_core::test_env::EnvVar {
    let dir = e.home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    k2_core::test_env::write_executable(&dir.join("grok"), "#!/bin/sh\nexec cat\n");
    k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir)
}

/// A live `exec cat` session of workspace `ws` under map key `key`.
fn live(ws: &str, path: &str, key: &str) -> String {
    let handle = std::path::Path::new(path).file_name().expect("name").to_string_lossy().to_string();
    let out = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: handle,
        project_id: Some(ws.to_string()),
        cwd: path.to_string(),
        command: Some("grok".into()),
        args: Some(Vec::new()),
        cols: 80,
        rows: 24,
        canonical_key: Some(key.to_string()),
        ..Default::default()
    })
    .expect("a live session");
    out.session_id.to_string()
}

fn end(key: &str) {
    if let Some(s) = crate::v2_session_map::unregister(key) {
        s.kill();
    }
}

fn refused(r: Result<AdminAgentCaller, Refusal>) -> Option<&'static str> {
    r.expect_err("refused").code
}

/// T-C8: only the live main session of an admin agent, over loopback,
/// becomes the admin-agent caller; everything else is refused, and the
/// caller is made only then (its counter).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_admin_agents_live_main_session_is_identified() {
    let e = env();
    let _shim = shims(&e);
    let _f = fence_box::set(true);
    let _i = identity_box::set(false);
    let (a, path) = seed(&e, "ida");
    {
        let conv = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &a, None, Some(&conv), "grok", "system", "running").expect("pin");
    }
    let main = live(&a, &path, &crate::canonical_session::canonical_key_for(&a));
    let side = format!("{a}:helper");
    live(&a, &path, &side);
    let before = constructed();
    // A build read as missing its rules: refused before anything.
    {
        let _off = core::prereqs::forced::set(false);
        assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::NOT_AVAILABLE));
    }

    let _on = core::prereqs::forced::set(true);
    assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::OFF));
    server(true);
    assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), None, "not an admin agent: codeless");
    flag(&a, true);
    for c in [
        Caller::Owner,
        Caller::Login { username: "own".into() },
        Caller::Shell { project_id: a.clone() },
        Caller::WrongCredential,
        Caller::Invalid,
        Caller::Agent(AgentCaller { project_id: a.clone(), map_key: None, args: Vec::new(), sandboxed: false }),
        Caller::Agent(AgentCaller { project_id: a.clone(), map_key: Some(side.clone()), args: Vec::new(), sandboxed: false }),
        Caller::Agent(AgentCaller { project_id: a.clone(), map_key: Some(a.clone()), args: Vec::new(), sandboxed: true }),
    ] {
        assert_eq!(refused(identify(&c, Ingress::Loopback)), None, "{c:?}");
    }
    for ingress in [Ingress::TUNNEL_UPSTREAM, Ingress::TUNNEL_DAEMON_TLS, Ingress::Lan, Ingress::App] {
        assert_eq!(refused(identify(&agent(&a), ingress)), None, "{ingress:?}");
    }
    {
        let _i = identity_box::set(true);
        assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::NEEDS_IDENTITY), "an unbound passport");
    }
    {
        // The Steward (12-04): a computer that can't fence has no admin agent.
        let _f = fence_box::set(false);
        assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::CANT_FENCE));
    }
    set_fence(&a, false);
    assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::NEEDS_FENCE), "its fence off");
    set_fence(&a, true);
    let main_sid = k2_core::session::SessionId::parse(&main).expect("session id");
    crate::session_fence::record(main_sid, false);
    assert_eq!(refused(identify(&agent(&a), Ingress::Loopback)), Some(codes::SESSION_UNFENCED), "its chat started unfenced");
    crate::session_fence::record(main_sid, true);
    assert_eq!(constructed(), before, "no caller made for any refusal");
    let me = identify(&agent(&a), Ingress::Loopback).expect("its live main session");
    assert_eq!((me.workspace_id(), me.session_id()), (a.as_str(), main.as_str()));
    assert_eq!(constructed(), before + 1, "made once, by identify");
    // C-8.3: self by id and by path, both ways; another admin agent; a
    // target K2 can't place.
    let (b, _) = seed(&e, "idb");
    let nested = std::path::Path::new(&path).join("inner");
    std::fs::create_dir_all(&nested).expect("nested");
    let n = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'inner', ?2)", rusqlite::params![n, nested.to_string_lossy()]).expect("nested ws");
    }
    assert_eq!(target_of(&me, &a), core::Target::Itself);
    assert_eq!(target_of(&me, &n), core::Target::Itself, "nested inside it");
    assert_eq!(target_of(&me, &b), core::Target::Managed);
    flag(&b, true);
    assert_eq!(target_of(&me, &b), core::Target::AdminAgent, "matched by workspace id");
    assert_eq!(target_of(&me, &uuid::Uuid::new_v4().to_string()), core::Target::AdminAgent, "unknown: never managed");
    end(&side);
    end(&crate::canonical_session::canonical_key_for(&a));
}

// ── T-C2 / T-C1: the writer table ───────────────────────────────────

/// T-C2 (the walker): every per-agent writer the daemon has is classified,
/// either a row of the policy table or a hard-coded limit: the
/// agent-access toggles, the route toggles, the Agent-tab switch writers
/// and their catalog actions, and the named writers. Bite: drop a row
/// (or a `never` writer) and this goes red.
#[test]
fn the_writer_table_covers_every_per_agent_writer() {
    use crate::permission::actions::switches::{Writer, SWITCHES};
    let mut missing = Vec::new();
    for t in crate::sidecar_routes::AGENT_ACCESS_TOGGLES.iter().chain(crate::agent_access::ROUTE_TOGGLES.iter()) {
        let w = core::writer_for_switch(t);
        if !core::classified(&w) {
            missing.push(w);
        }
    }
    for s in SWITCHES.iter() {
        let w = match s.writer {
            // A route toggle's switch (remote_instruct) is its route
            // writer's row, as `act` names it.
            Writer::Access(t) => core::writer_for_switch(t),
            Writer::AppCore => "access:app_core".to_string(),
            Writer::Dns => "dns-manage".to_string(),
            Writer::MailManage => "mail-manage".to_string(),
            Writer::MailSendMode => "mail-send-mode".to_string(),
            Writer::DbAccess => "db-agent-access".to_string(),
        };
        if !core::classified(&w) {
            missing.push(w);
        }
        for id in [s.on.id, s.off.id] {
            if !core::TABLE.iter().any(|r| r.catalog.contains(&id)) {
                missing.push(format!("catalog {id}"));
            }
        }
    }
    for w in [
        "agents-create-connections",
        "mail-send-mode:on",
        "workspace.skip-permissions",
        "workspace.api-keys",
        "agents-manage-skin",
        "agent.principal",
        "agent.folder-grants",
        "agent.it-tier",
        "agent.port-grants",
        "workspace.remote-instruct",
        "mail.bcc",
        "mail.address-caps",
        "agent.quotas",
        "db.caps",
        "dns.manage-server",
        "agent.instructions",
        "agent.admin-agent",
        "connection.self",
        "vault.use",
        "vault.send",
        "vault.delivery",
        "vault.share-service",
        "vault.grant-server",
        "vault.accept-from",
        "people.logins",
        "people.roles",
        "people.passwords",
        "people.phones",
        "server.settings",
    ] {
        if !core::classified(w) {
            missing.push(w.to_string());
        }
    }
    assert!(missing.is_empty(), "writers missing from the admin-agent policy: {missing:?}");
}

/// T-C1 (C-1.3): what an admin agent does itself is never about money:
/// the catalog's words and walls of every direct direction carry no
/// budget, quota, egress, purchase, payment, billing or invoice (those
/// are owner cards or a person's).
#[test]
fn nothing_it_does_itself_is_about_money() {
    let mut hits = Vec::new();
    for r in core::TABLE {
        for (i, class) in [r.on, r.off].into_iter().enumerate() {
            if class != core::Class::Direct {
                continue;
            }
            let Some(id) = r.catalog.get(i) else { continue };
            // Words that name money only to say it stays with the owner
            // ("New caps, open services and bigger budgets still wait for
            // the owner"): not a grant of it.
            if *id == "apps.build" {
                let ws = &crate::permission::actions::find(id).expect("apps.build").spec.words;
                let w = format!("{} {} {}", ws.setting, ws.what_changes, ws.consequences);
                assert!(w.contains("bigger budgets still wait for the owner"), "apps.build's words changed: read them again for money: {w}");
                continue;
            }
            let reg = crate::permission::actions::find(id).unwrap_or_else(|| panic!("{} names {id}, which isn't in the catalog", r.writer));
            let w = &reg.spec.words;
            let walls: Vec<&str> = reg.spec.walls.iter().map(|w| w.route_prefix).collect();
            for text in [*id, w.setting, w.what_changes, w.consequences].into_iter().chain(walls) {
                if let Some(m) = core::money_hit(text) {
                    hits.push(format!("{} / {id}: {m} in {text:?}", r.writer));
                }
            }
        }
    }
    assert!(hits.is_empty(), "money words: {hits:#?}");
}
