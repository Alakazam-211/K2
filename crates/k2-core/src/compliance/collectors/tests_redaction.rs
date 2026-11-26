//! Redaction tests for the R0 collectors (pack §2.5, §10.4): the planted
//! secret test (T-RED-1) widened to every source these collectors read or
//! sit next to, with a second pass of forced failures; the JSON allow-lists
//! (T-RED-7); and source checks (no network, no session or token files, no
//! `{:?}` that could print a `TunnelConfig`).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::access;
use super::encryption;
use super::tests::{audit_line, cert_pem, fenced, sudo_out, users_file, Rig, DAY, HOUR, ROOT_HELPER_LINE};
use super::tests_agents::{agent_db, CARD_ANSWERS};
use crate::compliance::runner::{Engine, RunOutcome, RunRequest, RunScope};
use crate::compliance::vault::GrantMeta;

/// A canary in a real provider key's shape (C-h): `ghp_` + 36 characters.
fn canary() -> String {
    let a = uuid::Uuid::new_v4().simple().to_string();
    let b = uuid::Uuid::new_v4().simple().to_string();
    format!("ghp_{}{}", &a[..20], &b[..16])
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    files_under(dir)
        .into_iter()
        .filter(|p| {
            let b = std::fs::read(p).expect("read file");
            b.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
        .collect()
}

/// Everything a run produced that a person or route could see: evidence
/// rows (facts, query, redactions, error), results and raw blobs' text.
fn visible(out: &RunOutcome) -> String {
    format!("{:?}\n{:?}", out.evidence, out.results)
}

/// T-RED-1 (collectors): a canary in every source the R0 collectors read
/// or sit next to never reaches `~/.k2/compliance/` (blobs, db, WAL), the
/// run's evidence and results, or any `error` column. Then again with
/// forced failures (broken files, missing daemon reads). Also checks the
/// full client IP, the `token_epoch` value, workspace paths and an
/// extra field in each daemon JSON body (T-RED-6, T-RED-7, R-4).
#[test]
fn planted_canaries_never_reach_the_compliance_store() {
    let c = canary();
    let typed = canary();
    let epoch: u64 = 987_654_321_987;
    let mut rig = Rig::new();
    let home = rig.home.clone();

    // connect-users.json: a password hash, an extra secret field, the
    // token_epoch value.
    let mut users: Value = serde_json::from_str(&users_file(&[("u_1", "alex", "owner", false), ("u_2", "dana", "admin", false)])).expect("json");
    users["users"][0]["password_hash"] = json!(c);
    users["users"][0]["token_epoch"] = json!(epoch);
    users["users"][1]["totp_secret"] = json!(c);
    users["retired_ids"] = json!([c]);
    rig.write(access::USERS_FILE, &users.to_string());
    // Never opened: sessions (with a typed password as a lock key) and the
    // owner token.
    rig.write(
        "connect-sessions.json",
        &json!({"sessions": {c.clone(): {"username": "alex", "created_ip": "198.51.100.23"}}, "locks": {typed.clone(): {"failures": 3}}}).to_string(),
    );
    rig.write("daemon.token", &c);
    // The login log: a typed password in the username box, full client
    // IPs, the client field and a detail object.
    let at = rig.now - 3 * HOUR;
    let mut detail_line: Value = serde_json::from_str(&audit_line(at + 5, "set-password", "alex", "ok", "198.51.100.24")).expect("json");
    detail_line["detail"] = json!({"note": c});
    detail_line["client"] = json!(c);
    rig.write(
        access::AUTH_LOG,
        &[
            audit_line(at, "login", &typed, "bad_creds", "198.51.100.23"),
            audit_line(at + 1, "device-pair", &typed, "bad_creds", "2001:db8:5:6::7"),
            detail_line.to_string(),
            audit_line(at + 2, "agent-access-set", "login:alex", "ok sales vault_manage=true", "198.51.100.24"),
        ]
        .join("\n"),
    );
    // Tunnel: the token in tunnel.json (read through TunnelConfig), the key
    // file next to the public cert.
    rig.write("tunnel.json", &json!({"token": c, "server_addr": "relay.example", "enabled": true, "e2e": true}).to_string());
    rig.reads.tunnel_json = Some(home.join("tunnel.json"));
    rig.write(encryption::CERT_FILE, &cert_pem(60));
    rig.write("tunnel-key.pem", &format!("-----BEGIN PRIVATE KEY-----\n{c}\n-----END PRIVATE KEY-----\n"));
    // Disk guard settings with a who field.
    rig.write("disk-guard.json", &json!({"mode": "on", "updatedBy": c}).to_string());
    // A workspace .env with an innocently named secret.
    rig.write("work/sales/.env", &format!("COLOR_THEME={c}\n"));
    // Daemon JSON bodies with an extra canary field each (R-10).
    rig.reads.boot = Some(json!({"version": "0.47.0", "listen": {"lan": false}, "instanceId": "inst-1", "ownerToken": c}));
    rig.reads.update = Some(json!({
        "current": "0.47.0", "installKind": "standalone", "token": c,
        "latestKnown": {"version": "0.47.0", "checkedAt": rig.now / 1000 - 60, "url": c},
    }));
    rig.reads.doctor = Some(json!({"ok": false, "findings": [
        {"level": "warn", "code": "plaintext_env", "message": format!("API_KEY={c}"), "path": format!("/home/{c}/x/.env")},
        {"level": "info", "code": "cli_credential_file", "message": c, "path": "/home/qwimby/.npmrc"},
    ]}));
    // Vault grant metadata (never a value; nothing secret can be in it).
    rig.meta.grants = Some(vec![GrantMeta {
        grant_id: "vg_1".into(),
        secret_id: "OPENAI_KEY".into(),
        consumer: "ws_sales".into(),
        delivery: "fetch".into(),
        granted_by: "login:alex".into(),
        granted_at: rig.now - 40 * DAY,
        expires_at: None,
    }]);
    // k2.db: a workspace path holding the canary (paths are never kept),
    // dropped columns of llm_accounts and agent_presets, a deploy payload.
    let db = rig.db();
    db.execute(
        "INSERT INTO projects (id, name, path, handle, agents_can_manage_vault) VALUES ('ws_sales', 'sales', ?1, 'sales', 1)",
        [format!("/srv/{c}/sales")],
    )
    .expect("project");
    db.execute(
        "INSERT INTO llm_accounts (id, tool, label, created_at, state, email, org, detail, usage_json) VALUES ('la_1', 'claude', ?1, 1, 'signed_in', ?1, ?1, ?1, ?1)",
        [c.as_str()],
    )
    .expect("account");
    db.execute("INSERT INTO agent_presets (id, label, command, env) VALUES ('p_1', 'Claude Code', ?1, ?1)", [c.as_str()]).expect("preset");
    crate::deploy::audit::append(&db, "app", "app-1", "deployed", "login:alex", None, &json!({"secret": c})).expect("deploy");
    // The Agents-area sources (B-3h, B-3i): every dropped column holds the
    // canary (R-3, R-4), and so do the sudo list's arguments, host name and
    // Defaults line (R-8).
    let adb = agent_db(&rig);
    adb.execute_batch(CARD_ANSWERS).expect("card_answers");
    let now_s = rig.now / 1000;
    adb.execute(
        "INSERT INTO approval_requests (id, workspace_id, person_id, person_login, payload, payload_sha256, kind, rp, nonce, answer_by, state, record, key_id, alg, device, answered_by, answered_via, created_at, answered_at, session_id, conversation_id, card_id) \
         VALUES ('ap_1', 'ws_sales', 'u_1', 'alex', ?1, 'feed', 'deploy', 'rp.example', ?2, 0, 'approved', ?2, 'kid', 'ed25519', ?2, 'alex', 'phone', ?3, ?3, ?2, ?2, ?2)",
        rusqlite::params![c.as_bytes(), c, now_s - 60],
    )
    .expect("approval");
    adb.execute(
        "INSERT INTO permission_requests (id, workspace_id, action, state, answered_by, answered_at, params_json, why, reason, result_message, updated_why) \
         VALUES ('pr_1', 'ws_sales', 'vault.manage', 'approved', 'alex', ?2, ?1, ?1, ?1, ?1, ?1)",
        rusqlite::params![c, now_s - 60],
    )
    .expect("request");
    adb.execute(
        "INSERT INTO card_answers (row_id, event, at, action, asked_by_workspace_id, approver_kind, approver_id, approver_name, approver_role, decision, answer_sha256, shown_sha256) \
         VALUES ('ca_1', 'answered', ?2, 'vault.manage', 'ws_sales', 'login', 'u_1', 'alex', 'owner', 'approved', ?1, ?1)",
        rusqlite::params![c, now_s - 30],
    )
    .expect("card answer");
    adb.execute(
        "INSERT INTO apps (app_id, service_id, owner_workspace, created_by, live_deployment, config_json) VALUES ('app-1', 'svc-1', 'ws_sales', 'agent:sales/s1', 'dep-1', ?1)",
        [c.as_str()],
    )
    .expect("app");
    adb.execute(
        "INSERT INTO deployments (id, app_id, actor, started_at, live_at, reason, cap_diff_json, error) VALUES ('dep-1', 'app-1', 'agent:sales/s1', ?2, ?2, ?1, ?1, ?1)",
        rusqlite::params![c, now_s - 600],
    )
    .expect("deployment");
    adb.execute("INSERT INTO published_services (id, project_id, name, cmd, cwd) VALUES ('svc-1', 'ws_sales', 'site', ?1, ?1)", [c.as_str()])
        .expect("service");
    adb.execute("INSERT INTO jobs (id, workspace_id, name, created_by, argv_json, cwd) VALUES ('job-1', 'ws_sales', 'sync', 'agent:sales/s1', ?1, ?1)", [c.as_str()])
        .expect("job");
    adb.execute("INSERT INTO workspace_heartbeats (id, project_id, name, created_by, body) VALUES ('hb-1', 'ws_sales', 'morning', 'agent:sales/s1', ?1)", [c.as_str()])
        .expect("heartbeat");
    adb.execute(
        "INSERT INTO app_widenings (id, kind, app_id, workspace_id, app_label, body_json, diff_json, summary, reasons_json, reason, requested_by, status, decided_by, confirm_via, decision_reason, result_json) \
         VALUES ('aw_1', 'egress', 'app-1', 'ws_sales', ?1, ?1, ?1, ?1, ?1, ?1, 'agent:sales', 'approved', 'login:alex', 'password', ?1, ?1)",
        [c.as_str()],
    )
    .expect("widening");
    rig.reads.card_verify = Some(json!({"kind": "ok", "missing_writes": 0, "note": c}));
    let curl = format!("(root) NOPASSWD: /usr/bin/curl -H token:{c}");
    let mut sudo = sudo_out(&[ROOT_HELPER_LINE, curl.as_str()]);
    sudo.stdout = sudo.stdout.replace("server-01", &format!("{c}-host")).replace("env_reset", &format!("mailto=\"{c}@example.com\", env_reset"));
    sudo.stderr = c.clone();
    rig.reads.sudo = Some(sudo);
    rig.fences = Some(vec![fenced("ws_sales")]);
    // App audit: a call whose verb and seed hold the canary.
    let app = crate::app_audit::open(&home.join("apps").join("app-audit.db")).expect("app audit");
    let mut call = crate::app_audit::Call {
        at_ms: rig.now - HOUR,
        app_id: "app-1".into(),
        seed: Some(c.clone()),
        actor: "app".into(),
        on_behalf_of: None,
        verb: format!("GET /x?pass={c}"),
        room: None,
        result: 200,
        code: None,
        bytes_in: 1,
        bytes_out: 1,
        latency_ms: 1,
    };
    crate::app_audit::append(&app, &[call.clone()]).expect("call");
    call.at_ms += 1;
    crate::app_audit::append(&app, &[call]).expect("call");

    let store_root = home.join(crate::compliance::DIR_NAME);
    let run = |rig: &Rig| -> RunOutcome {
        let engine = Engine::new(rig.env(true), rig.collectors());
        let out = engine.run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run");
        let store = engine.existing_store().expect("store query").expect("store");
        store.checkpoint_truncate().expect("checkpoint");
        out
    };
    let check = |out: &RunOutcome, pass: &str| {
        let seen = visible(out);
        for (what, needle) in [
            ("canary", c.as_str()),
            ("typed password", typed.as_str()),
            ("full IPv4", "198.51.100.23"),
            ("full IPv4", "198.51.100.24"),
            ("full IPv6", "2001:db8:5:6::7"),
            ("another user's home name", "qwimby"),
        ] {
            assert!(!seen.contains(needle), "{pass}: {what} reached the run's output");
            let hits = files_containing(&store_root, needle);
            assert!(hits.is_empty(), "{pass}: {what} in {hits:?}");
        }
        assert!(!seen.contains(&epoch.to_string()), "{pass}: the token_epoch value reached the output");
        for e in &out.evidence {
            assert!(!e.error.clone().unwrap_or_default().contains(&c), "{pass}: error column of {}", e.collector_id);
        }
    };

    // Pass 1: every source readable.
    let out = run(&rig);
    check(&out, "pass 1");
    assert_eq!(out.collectors_failed, 0, "every collector read its source: {:#?}", out.evidence.iter().filter(|e| e.error.is_some()).map(|e| (&e.collector_id, &e.error)).collect::<Vec<_>>());
    // The extra daemon fields were dropped and listed (T-RED-7).
    let reds: Vec<String> = out.evidence.iter().flat_map(|e| e.redactions.clone()).collect();
    for want in ["boot-status:ownerToken", "update-check:token", "update-check:latestKnown.url", "vault-doctor:findings[].message", "vault-doctor:findings[].path"] {
        assert!(reds.iter().any(|r| r == want), "{want} not listed in redactions: {reds:?}");
    }
    let users_ev = out.evidence.iter().find(|e| e.collector_id == "access.users").expect("users");
    assert!(users_ev.redactions.iter().any(|r| r == "users[].password_hash"));
    assert_eq!(users_ev.facts["users"][0]["tokenEpochChanged"], true, "token_epoch kept as changed yes/no");
    let ue = out.evidence.iter().find(|e| e.collector_id == "access.user_events").expect("events");
    assert_eq!(ue.facts["events"][0]["user"], access::UNKNOWN_USERNAME);

    // Pass 2: forced failures. Broken files hold the canary; daemon reads
    // fail. Every check still gets a row, and no canary leaks through an
    // error.
    rig.write(access::USERS_FILE, &format!("{{\"users\": [{c}"));
    rig.write(access::AUTH_LOG, &format!("{c}\n{{\"ts\": {c}\n"));
    rig.write("tunnel.json", &format!("{{\"token\": {c}"));
    rig.write(encryption::CERT_FILE, &format!("-----BEGIN CERTIFICATE-----\n{c}\n-----END CERTIFICATE-----\n"));
    rig.write("disk-guard.json", &format!("{{{c}"));
    rig.reads.boot = None;
    rig.reads.update = None;
    rig.reads.doctor = None;
    rig.reads.sudo = Some(crate::compliance::SudoListOutput { exit_code: Some(1), stderr: c.clone(), stdout: c.clone(), ..Default::default() });
    rig.reads.card_verify = None;
    rig.meta.grants = None;
    rig.meta.status = None;
    let out = run(&rig);
    check(&out, "pass 2");
    assert!(out.collectors_failed > 0, "the forced failures failed");
    for coll in rig.collectors() {
        for d in coll.checks() {
            assert!(out.results.iter().any(|r| r.check_id == d.id), "{} has no row after failures", d.id);
        }
    }
    // Pass 1's evidence is still in the store, and still clean.
    assert!(files_containing(&store_root, &c).is_empty());
}

/// Collector sources (not tests) never name the session file, the owner
/// token file or the session store; never debug-print anything (`{:?}`
/// could print `TunnelConfig` with its token, C-a); and never reach the
/// network (§3.1).
#[test]
fn collector_sources_never_touch_sessions_tokens_or_the_network() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("compliance").join("collectors");
    let mut checked = 0;
    for f in files_under(&dir) {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if !name.ends_with(".rs") || name.starts_with("tests") {
            continue;
        }
        checked += 1;
        let text = std::fs::read_to_string(&f).expect("read source");
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for banned in [
            "connect-sessions",
            "sessions_store_path",
            "daemon.token",
            "{:?}",
            "{:#?}",
            "reqwest",
            "ureq",
            "TcpStream",
            "UdpSocket",
            "hyper::",
            "http://",
            "https://",
            "tunnel-key",
            "key_path",
            "log_debug!",
            "println!",
            "eprintln!",
        ] {
            assert!(!code.contains(banned), "{name} contains {banned:?}");
        }
    }
    assert!(checked >= 9, "the scan found the collector files ({checked})");
}
