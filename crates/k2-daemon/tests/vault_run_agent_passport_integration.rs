//! `k2 vault run` for an agent, end to end on the daemon's own doors: a
//! real cell socket (`cell_server::serve_cell`, the agent-verb gate in front
//! of every handler), the real TCP dispatcher, and a vault under a temp
//! `$HOME` (file key; never the keychain or the real `~/.k2`).
//!
//! From 0.46.11 to 0.46.20 `/cli/vault/run` and `/cli/vault/run-helper` were
//! not agent verbs, so an agent's passport was refused at the gate
//! (`owner_only` ... "It can't be requested.") before the vault saw it; the
//! route tests called the handler directly and never noticed. Here:
//!
//! - the agent's passport on its own socket gets the helper, a granted
//!   secret (audited under `run:<session>`) and, for a name that isn't
//!   there, `no such secret` (404, the CLI's exit 4); TCP answers the same;
//! - another workspace's passport is refused on this socket, this passport
//!   on the other's, and the other workspace's agent can't read the secret
//!   by name (no such secret) or by `--scope ws:<this workspace>`
//!   (secret_out_of_reach, as for a name that isn't there);
//! - the owner-only vault routes stay refused for the passport.

#![cfg(unix)]

#[path = "support/app_fixture.rs"]
mod app_fixture;

use std::path::{Path, PathBuf};
use std::time::Duration;

use app_fixture::*;
use base64::Engine as _;
use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_vault::SecretStore;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const VALUE: &str = "k2test-run-gate-value-not-real-4417";
const NOPE: &str = "K2_AUDIT_PROBE_NOPE";

struct Cell {
    sid: String,
    passport: String,
    sock: PathBuf,
}

/// A harness passport for `ws` and its own cell socket, served.
fn cell_for(ws: &Ws) -> Cell {
    let sid = SessionId::new();
    let passport = k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: "agent".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let listener = k2_daemon::cell_uds::bind_cell_socket(&sid).expect("bind cell socket");
    let sock = k2_daemon::cell_uds::cell_socket_path(&sid);
    k2_daemon::cell_server::serve_cell(sid, listener, None);
    Cell { sid: sid.to_string(), passport, sock }
}

/// One request on a cell socket, as the CLI and the run helper send it
/// (`Authorization: Bearer <passport>`).
async fn on_cell(sock: &Path, method: &str, path: &str, bearer: &str, body: Option<Value>) -> Resp {
    let raw = match body {
        Some(b) => {
            let b = b.to_string();
            format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                b.len()
            )
        }
        None => format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nConnection: close\r\n\r\n"),
    };
    let mut s = tokio::net::UnixStream::connect(sock).await.unwrap_or_else(|e| panic!("connect {}: {e}", sock.display()));
    s.write_all(raw.as_bytes()).await.expect("write request");
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), s.read_to_end(&mut out)).await.expect("answer in time").expect("read answer");
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("no status line on {path}: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn run_body(name: &str) -> Value {
    json!({ "secrets": [{ "name": name }], "cmd": "true" })
}

fn assert_no_value(what: &str, r: &Resp) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(VALUE);
    assert!(!r.body.contains(VALUE) && !r.body.contains(&b64), "{what} carried the value: {} {}", r.status, r.body);
}

/// The vault routes that are a person's (KV14 DENY, VS2, VU-B1, handoff
/// H19, carry export): an agent's passport never gets past them.
const OWNER_ONLY: &[&str] = &[
    "/cli/vault/reveal",
    "/cli/vault/rekey",
    "/cli/vault/rollback",
    "/cli/vault/restore",
    "/cli/vault/backup",
    "/cli/vault/backup/recipient",
    "/cli/vault/kek/rotate",
    "/cli/vault/recovery/show-once",
    "/cli/vault/recovery/confirm",
    "/cli/vault/recovery/rotate",
    "/cli/vault/confirm/start",
    "/cli/vault/confirm/finish",
    "/cli/vault/confirm-password/set",
    "/cli/vault/open",
    "/cli/vault/systemd-cred",
    "/cli/vault/systemd-cred/remove",
    "/cli/vault/carry/export",
    "/cli/vault/incoming/decide",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_passport_runs_its_own_secrets_and_nothing_more() {
    let env = setup(&[]);
    let d = k2_daemon::test_harness::start(OWNER).await;
    let mine = seed_ws(&env, "runagent");
    let theirs = seed_ws(&env, "runother");
    k2_daemon::vault::boot(&k2_core::paths::k2_home());
    let vault = k2_daemon::vault::get().expect("the test vault is open");
    let a = cell_for(&mine);
    let b = cell_for(&theirs);
    tokio::time::sleep(Duration::from_millis(80)).await;

    // The agent keeps a secret in its own workspace (an agent verb since KV14).
    let set = json!({
        "name": "PROBE_KEY",
        "delivery": "env",
        "ceiling": "env",
        "valueB64": base64::engine::general_purpose::STANDARD.encode(VALUE),
    });
    let r = on_cell(&a.sock, "POST", "/cli/vault/set", &a.passport, Some(set)).await;
    assert_eq!(r.status, 200, "vault set: {}", r.body);

    // ── the passport reaches the run routes on its own socket ──────────
    let r = on_cell(&a.sock, "GET", "/cli/vault/run-helper", &a.passport, None).await;
    assert_eq!(r.status, 200, "run-helper: {}", r.body);
    let v = r.json();
    let helper = v["helper"].as_str().unwrap_or_else(|| panic!("no helper: {v}"));
    assert!(Path::new(helper).is_file(), "the helper is a file: {v}");
    assert_eq!(v["tokenFd"], json!(true), "the helper takes the passport on a pipe: {v}");

    let r = on_cell(&a.sock, "POST", "/cli/vault/run", &a.passport, Some(run_body("PROBE_KEY"))).await;
    assert_eq!(r.status, 200, "run with a granted secret: {}", r.body);
    let v = r.json();
    let item = v["items"].as_array().and_then(|i| i.iter().find(|x| x["name"] == "PROBE_KEY")).unwrap_or_else(|| panic!("no PROBE_KEY item: {v}"));
    assert_eq!(item["how"], "env", "{v}");
    assert_eq!(item["env"], "PROBE_KEY", "{v}");
    assert_eq!(item["valueB64"], base64::engine::general_purpose::STANDARD.encode(VALUE), "{v}");
    vault.flush_rollups();
    let rows = vault.audit(&k2_vault::AuditQuery::default(), &k2_vault::Actor::Owner).expect("audit");
    let consumer = format!("run:{}", a.sid);
    assert!(rows.iter().any(|row| row.consumer.as_deref() == Some(consumer.as_str())), "no audit row for {consumer} in {} rows", rows.len());

    let r = on_cell(&a.sock, "POST", "/cli/vault/run", &a.passport, Some(run_body(NOPE))).await;
    assert_eq!(r.status, 404, "a missing secret: {}", r.body);
    assert_eq!(r.code(), "not_found", "{}", r.body);
    assert!(r.body.contains("no such secret"), "{}", r.body);

    // TCP answers the same passport the same way.
    let r = post(d.port, "/cli/vault/run", &a.passport, run_body(NOPE)).await;
    assert_eq!(r.status, 404, "TCP, a missing secret: {}", r.body);
    assert!(r.body.contains("no such secret"), "{}", r.body);
    let r = get(d.port, "/cli/vault/run-helper", &a.passport, "").await;
    assert_eq!(r.status, 200, "TCP run-helper: {}", r.body);

    // ── another workspace's passport ───────────────────────────────────
    let r = on_cell(&a.sock, "POST", "/cli/vault/run", &b.passport, Some(run_body("PROBE_KEY"))).await;
    assert_eq!(r.status, 403, "the other workspace's passport on this socket: {}", r.body);
    assert_no_value("the other passport on this socket", &r);
    let r = on_cell(&b.sock, "POST", "/cli/vault/run", &a.passport, Some(run_body("PROBE_KEY"))).await;
    assert_eq!(r.status, 403, "this passport on the other workspace's socket: {}", r.body);
    assert_no_value("this passport on the other socket", &r);
    let r = on_cell(&b.sock, "POST", "/cli/vault/run", &b.passport, Some(run_body("PROBE_KEY"))).await;
    assert_eq!(r.status, 404, "the other agent asking for this workspace's secret: {}", r.body);
    assert_no_value("the other agent by name", &r);
    let scoped = json!({ "secrets": [{ "name": "PROBE_KEY" }], "scope": format!("ws:{}", mine.handle), "cmd": "true" });
    let r = on_cell(&b.sock, "POST", "/cli/vault/run", &b.passport, Some(scoped)).await;
    // Named by its scope: the one answer fetch, env-file and file give for
    // another workspace's name it can't reach. Refused, never served.
    assert_eq!(r.status, 403, "the other agent naming this workspace: {}", r.body);
    assert_eq!(r.code(), "secret_out_of_reach", "{}", r.body);
    assert!(r.json().get("items").is_none(), "{}", r.body);
    assert_no_value("the other agent by scope", &r);
    let r = post(d.port, "/cli/vault/run", &b.passport, run_body("PROBE_KEY")).await;
    assert_eq!(r.status, 404, "TCP, the other agent: {}", r.body);
    assert_no_value("TCP, the other agent", &r);

    // ── the owner token is no passport here, and people use reveal ─────
    let r = on_cell(&a.sock, "POST", "/cli/vault/run", OWNER, Some(run_body("PROBE_KEY"))).await;
    assert_eq!(r.status, 403, "the owner token on a cell socket: {}", r.body);
    assert_no_value("the owner token on the socket", &r);
    let r = post(d.port, "/cli/vault/run", OWNER, run_body("PROBE_KEY")).await;
    assert_eq!(r.status, 403, "the owner token on TCP: {}", r.body);
    assert_eq!(r.code(), "use_run_as_agent", "{}", r.body);

    // ── the owner-only vault routes stay a person's ────────────────────
    for path in OWNER_ONLY {
        let body = json!({ "name": "PROBE_KEY", "scope": "workspace" });
        let r = on_cell(&a.sock, "POST", path, &a.passport, Some(body.clone())).await;
        assert_eq!(r.status, 403, "{path} on the agent's socket: {}", r.body);
        assert_no_value(path, &r);
        let r = post(d.port, path, &a.passport, body).await;
        assert_eq!(r.status, 403, "{path} over TCP with the passport: {}", r.body);
        assert_no_value(path, &r);
    }
}
