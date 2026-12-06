//! Workspace rename notices between two servers in one process: each "box"
//! is its own HOME (identity key, peer store, outbox, audit log) and its
//! own in-memory database, swapped in for the call. The dial between them
//! is the outbox drain with `handle_inbound` of the other box as transport.
//! No network.

use super::*;
use std::path::PathBuf;
use std::sync::Arc;

use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
use k2_core::test_env::{EnvVar, TempHome};

use crate::federation_drain::DrainOutcome;
use crate::federation_routes::handle_inbound;

/// One simulated server.
struct Server {
    home: PathBuf,
    db: Arc<k2_core::db::DbLock>,
}

impl Server {
    fn new(tag: &str) -> Self {
        let home = k2_core::test_env::unique_temp_path(tag);
        std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("mk home");
        let db = k2_core::db::scoped_for_test().handle();
        Server { home, db }
    }

    /// Run `f` as this server: its HOME and its database.
    fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        let _h = EnvVar::set("HOME", self.home.to_string_lossy().to_string());
        k2_core::db::with_scoped_handle(self.db.clone(), f)
    }

    fn fingerprint(&self) -> String {
        self.run(|| federation::local_fingerprint().expect("fingerprint"))
    }

    fn key_pem(&self) -> String {
        self.run(|| federation::identity::load_or_create().expect("identity").public_key_pem())
    }

    fn ws_dir(&self, name: &str) -> String {
        let p = self.home.join("ws").join(name);
        std::fs::create_dir_all(&p).expect("mk ws");
        p.to_string_lossy().into_owned()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Pin `pem` as Trusted with inbound + roster at `subdomain` in this
/// server's store. Returns the fingerprint.
fn pin(server: &Server, pem: &str, subdomain: &str) -> String {
    server.run(|| {
        let mut store = PeerStore::load().expect("load");
        let fp = store.upsert(FederationPeer::pin(subdomain, subdomain, pem).expect("pin"));
        store.set_trust(&fp, PeerTrust::Trusted);
        store.grant(&fp, "inbound");
        store.grant(&fp, "roster");
        store.save().expect("save");
        fp
    })
}

/// A workspace whose agent is configured and listed to peers (the
/// per-workspace "Let agents on other servers message this agent" on).
fn register_listed_ws(server: &Server, handle: &str, name: &str) -> (String, String) {
    let path = server.ws_dir(handle);
    server.run(|| {
        let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&path);
        std::fs::create_dir_all(persona.parent().expect("parent")).expect("mk persona");
        std::fs::write(&persona, format!("---\nname: {handle}\ndisplay_name: {name}\n---\n# {name}\n"))
            .expect("persona");
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id, name, path, handle],
            )
            .expect("insert project");
        }
        k2_core::workspace::settings::update_project_setting(&path, "allow_remote_instruct", "1")
            .expect("listed");
        (id, path.clone())
    })
}

/// A connection on `server` from `source_id` to `agent::host`, bound to
/// the peer workspace `remote_ws` (as a roster fetch would have bound it).
fn bound_row(server: &Server, source_id: &str, agent: &str, host: &str, peer_fp: &str, remote_ws: &str, display: &str) {
    server.run(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        WorkspaceRemoteConnection::create(&conn, &id, source_id, &format!("{agent}::{host}"), host, agent, Some(peer_fp))
            .expect("create row");
        WorkspaceRemoteConnection::set_binding(&conn, &id, Some(remote_ws), Some(agent), Some(display))
            .expect("bind row");
    });
}

fn rows(server: &Server, source_id: &str) -> Vec<WorkspaceRemoteConnection> {
    server.run(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceRemoteConnection::list_for_source(&conn, source_id).expect("rows")
    })
}

/// `k2 connections list` on `server` for the workspace at `path`: the
/// remote entries.
fn listed_remotes(server: &Server, path: &str) -> Vec<serde_json::Value> {
    server.run(|| {
        let raw = k2_core::connections::connections(path, "list", None, None).expect("list");
        let v: serde_json::Value = serde_json::from_str(&raw).expect("json");
        v["connections"]
            .as_array()
            .expect("connections")
            .iter()
            .filter(|c| c["remote"] == true)
            .cloned()
            .collect()
    })
}

fn status_code(r: &CliResponse) -> u16 {
    r.status.split(' ').next().and_then(|c| c.parse().ok()).expect("status code")
}

/// The dial A → B: B's `handle_inbound`, run as B.
fn deliver_to(b: &Server) -> impl FnMut(&str, &[u8]) -> Result<(u16, String), String> + '_ {
    move |_base: &str, bytes: &[u8]| {
        let r = b.run(|| handle_inbound(bytes));
        Ok((status_code(&r), r.body))
    }
}

fn audit_lines(server: &Server) -> Vec<serde_json::Value> {
    server.run(|| k2_core::auth_audit::tail(50).expect("audit"))
        .into_iter()
        .filter(|l| l["event"] == AUDIT_EVENT)
        .collect()
}

/// The two-server fixture of the live report: A has the workspace
/// `k2-gardener` ("K2 Gardener"); B's workspace `watcher` has a connection
/// `k2-gardener::rosson.k2.dev` bound to it.
struct Pair {
    _lock: TempHome,
    // Both servers came from K2: they hold k2.dev names (a K5 build too).
    _k2: k2_core::federation::dial::SharedNamesForTest,
    _no_base: EnvVar,
    _no_airgap: EnvVar,
    a: Server,
    b: Server,
    fp_a: String,
    fp_b: String,
    a_ws: String,
    a_path: String,
    b_ws: String,
    b_path: String,
}

fn pair() -> Pair {
    let lock = TempHome::new();
    let k2 = k2_core::federation::dial::share_k2_dev_names_for_test();
    reset_unverified_limiter();
    let no_base = EnvVar::remove("K2_FEDERATION_INBOUND_BASE");
    let no_airgap = EnvVar::remove("K2_AIRGAP");
    let a = Server::new("fed-rename-a");
    let b = Server::new("fed-rename-b");
    let (pem_a, pem_b) = (a.key_pem(), b.key_pem());
    let fp_a = a.fingerprint();
    let fp_b = b.fingerprint();
    assert_ne!(fp_a, fp_b);
    assert_eq!(pin(&b, &pem_a, "rosson"), fp_a);
    assert_eq!(pin(&a, &pem_b, "bbox"), fp_b);
    let (a_ws, a_path) = register_listed_ws(&a, "k2-gardener", "K2 Gardener");
    let (b_ws, b_path) = register_listed_ws(&b, "watcher", "Watcher");
    bound_row(&b, &b_ws, "k2-gardener", "rosson.k2.dev", &fp_a, &a_ws, "K2 Gardener");
    Pair { _lock: lock, _k2: k2, _no_base: no_base, _no_airgap: no_airgap, a, b, fp_a, fp_b, a_ws, a_path, b_ws, b_path }
}

/// On A: the first pass (a baseline), then the owner's rename to
/// `k5-gardener` / "K5 Gardener" through the same writes the routes use,
/// then a pass that queues the notices. Returns the queued pairs.
fn rename_on_a(p: &Pair) -> Vec<(String, String)> {
    p.a.run(|| {
        let first = sweep_once().expect("pass").expect("ran");
        assert!(matches!(first.outcome, ObserveOutcome::Baseline(_)), "{first:?}");
        assert!(first.queued.is_empty(), "a baseline sends nothing: {first:?}");
        crate::workspace_routes::apply_workspace_handle(&p.a_path, "k5-gardener").expect("set handle");
        crate::workspace_routes::apply_agent_display_name(&p.a_path, "K5 Gardener").expect("set name");
        let second = sweep_once().expect("pass").expect("ran");
        second.queued
    })
}

fn b_row_names(p: &Pair) -> (String, Option<String>, Option<String>) {
    let r = rows(&p.b, &p.b_ws);
    assert_eq!(r.len(), 1, "one connection, never a second one: {r:?}");
    (r[0].remote_addr.clone(), r[0].remote_handle.clone(), r[0].remote_display_name.clone())
}

/// B seals a live message from `watcher` to `name` in A's workspace; A
/// receives it. Returns A's answer.
fn b_messages_a(p: &Pair, name: &str) -> CliResponse {
    let bytes = p.b.run(|| {
        let key = federation::identity::load_or_create().expect("B key");
        let signal = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId(p.b_ws.clone()), name: "watcher".into() },
            AgentAddress::Agent { workspace: WorkspaceId(p.a_ws.clone()), name: name.into() },
            SignalKind::Msg { text: format!("hello {name}") },
        );
        federation::seal(&signal, &key, "rosson", 8).expect("seal")
    });
    p.a.run(|| handle_inbound(&bytes))
}

#[test]
fn a_rename_on_one_server_reaches_the_peers_connection_list_and_both_names_still_send() {
    let p = pair();
    let queued = rename_on_a(&p);
    assert_eq!(queued, vec![(p.a_ws.clone(), p.fp_b.clone())], "one notice, to B");
    assert_eq!(p.a.run(|| outbox::list_for_peer(&p.fp_b).len()), 1, "queued durably before any dial");

    // A's outbox drain delivers it to B.
    let outcome = p.a.run(|| crate::federation_drain::drain_peer_with(&p.fp_b, deliver_to(&p.b)));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });
    assert!(p.a.run(|| outbox::list_for_peer(&p.fp_b).is_empty()), "nothing left queued");

    // B's `k2 connections list` shows the new handle and name, and only them.
    let listed = listed_remotes(&p.b, &p.b_path);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["address"], "k5-gardener::rosson.k2.dev", "{listed:?}");
    assert_eq!(listed[0]["agent"], "k5-gardener", "{listed:?}");
    assert_eq!(listed[0]["handle"], "k5-gardener", "{listed:?}");
    assert_eq!(listed[0]["displayName"], "K5 Gardener", "{listed:?}");
    assert_eq!(listed[0]["remoteWorkspaceId"], p.a_ws.as_str(), "{listed:?}");
    assert_eq!(listed[0]["remoteWorkspaceGone"], false, "{listed:?}");

    // B's send gate passes for the new handle AND the old one: the
    // connection is to the workspace.
    p.b.run(|| {
        let store = PeerStore::load().expect("B store");
        let peer_a = store.get(&p.fp_a).expect("A pinned at B");
        for name in ["k5-gardener", "k2-gardener"] {
            assert!(
                crate::federation_routes::remote_send_gate_check(&p.b_path, peer_a, &p.a_ws, name).is_ok(),
                "B may send to {name}::rosson.k2.dev"
            );
        }
    });

    // The old handle still resolves: A's roster lists it as an alias of the
    // same workspace, which is how a sender resolves `k2-gardener::host`.
    let roster = p.a.run(federation::build_local_roster);
    let entry = roster.agents.iter().find(|e| e.workspace_id == p.a_ws).expect("A lists the workspace");
    assert_eq!(entry.agent, "k5-gardener");
    assert_eq!(entry.workspace_name, "K5 Gardener");
    assert!(entry.aliases.iter().any(|a| a == "k2-gardener"), "{entry:?}");
    let body = serde_json::json!({ "roster": roster }).to_string();
    for name in ["k5-gardener", "k2-gardener"] {
        assert_eq!(
            crate::federation_routes::workspace_id_from_roster_body(&body, name).as_deref(),
            Ok(p.a_ws.as_str()),
            "{name} resolves to the renamed workspace"
        );
    }

    // And A takes a message from B under either name.
    for name in ["k5-gardener", "k2-gardener"] {
        let r = b_messages_a(&p, name);
        assert_eq!(r.status, "200 OK", "{name}: {}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["mode"], "live", "{name}: {v}");
    }

    // B audited the accepted rename.
    let audit = audit_lines(&p.b);
    assert!(
        audit.iter().any(|l| l["outcome"].as_str().is_some_and(|o| o.starts_with("ok:") && o.contains("k2-gardener->k5-gardener"))),
        "{audit:?}"
    );
}

#[test]
fn a_peer_that_is_offline_gets_the_notice_when_it_is_back() {
    let p = pair();
    rename_on_a(&p);

    // B is unreachable: the notice stays queued, B is unchanged.
    let outcome = p.a.run(|| {
        crate::federation_drain::drain_peer_with(&p.fp_b, |_, _| Err("connect: connection refused".to_string()))
    });
    assert_eq!(outcome, DrainOutcome::Stalled { delivered: 0, dead_lettered: 0, remaining: 1 });
    assert_eq!(p.a.run(|| outbox::list_for_peer(&p.fp_b).len()), 1, "still queued");
    assert_eq!(
        b_row_names(&p),
        ("k2-gardener::rosson.k2.dev".to_string(), Some("k2-gardener".to_string()), Some("K2 Gardener".to_string()))
    );

    // A later pass of A's names queues nothing new (the change is recorded).
    let again = p.a.run(|| sweep_once().expect("pass").expect("ran"));
    assert!(again.queued.is_empty(), "{again:?}");

    // B is back: the queued notice (re-sealed, fresh nonce and time) lands.
    let outcome = p.a.run(|| crate::federation_drain::drain_peer_with(&p.fp_b, deliver_to(&p.b)));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });
    assert_eq!(
        b_row_names(&p),
        ("k5-gardener::rosson.k2.dev".to_string(), Some("k5-gardener".to_string()), Some("K5 Gardener".to_string()))
    );
}

/// A rename signal sealed by `key`.
fn sealed_notice(key: &rcgen::KeyPair, signal: &AgentSignal) -> Vec<u8> {
    federation::seal(signal, key, "bbox", 8).expect("seal")
}

fn notice_for(ws: &str) -> RenameNotice {
    RenameNotice {
        v: k2_core::federation::rename_notice::RENAME_NOTICE_VERSION,
        workspace_id: ws.to_string(),
        handle: "evil".into(),
        display_name: "Evil".into(),
        previous_handle: "k2-gardener".into(),
        previous_display_name: "K2 Gardener".into(),
        seq: u64::MAX / 2,
    }
}

fn error_code(r: &CliResponse) -> String {
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    v["code"].as_str().unwrap_or_default().to_string()
}

#[test]
fn a_forged_or_mismatched_notice_is_refused_audited_and_changes_nothing() {
    let p = pair();
    let unchanged =
        ("k2-gardener::rosson.k2.dev".to_string(), Some("k2-gardener".to_string()), Some("K2 Gardener".to_string()));

    // C: another server B has paired (Trusted, inbound), which claims A's
    // workspace id. B binds that id only under A, so C may not rename it.
    let c_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("C key");
    pin(&p.b, &c_key.public_key_pem(), "cbox");
    let r = p.b.run(|| handle_inbound(&sealed_notice(&c_key, &notice_for(&p.a_ws).signal())));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(error_code(&r), "not_your_workspace", "{}", r.body);
    assert_eq!(b_row_names(&p), unchanged);

    // A itself, but the payload's workspace is not the envelope's sender.
    let a_key = p.a.run(|| federation::identity::load_or_create().expect("A key"));
    let mut s = notice_for(&p.a_ws).signal();
    s.from = AgentAddress::Agent { workspace: WorkspaceId("some-other-ws".into()), name: "evil".into() };
    let r = p.b.run(|| handle_inbound(&sealed_notice(&a_key, &s)));
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(error_code(&r), "rename_mismatch", "{}", r.body);
    assert_eq!(b_row_names(&p), unchanged);

    // A stranger nobody pinned.
    let stranger = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("stranger key");
    let r = p.b.run(|| handle_inbound(&sealed_notice(&stranger, &notice_for(&p.a_ws).signal())));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(b_row_names(&p), unchanged);

    // A forged signature: A's fingerprint on bytes the stranger signed.
    let forged = {
        let bytes = sealed_notice(&stranger, &notice_for(&p.a_ws).signal());
        let mut env: serde_json::Value = serde_json::from_slice(&bytes).expect("env");
        env["payload"]["from_fingerprint"] = serde_json::Value::from(p.fp_a.clone());
        env.to_string().into_bytes()
    };
    let r = p.b.run(|| handle_inbound(&forged));
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(b_row_names(&p), unchanged);

    // Every refusal is in B's audit log.
    let outcomes: Vec<String> =
        audit_lines(&p.b).iter().filter_map(|l| l["outcome"].as_str().map(str::to_string)).collect();
    for want in [
        format!("refused:not_your_workspace:{}", p.a_ws),
        format!("refused:rename_mismatch:{}", p.a_ws),
        "refused:unknown_peer".to_string(),
        "refused:bad_signature".to_string(),
    ] {
        assert!(outcomes.iter().any(|o| o == &want), "missing {want}: {outcomes:?}");
    }
    assert!(!outcomes.iter().any(|o| o.starts_with("ok:")), "{outcomes:?}");

    // Control: the same fixture takes A's genuine notice.
    rename_on_a(&p);
    let outcome = p.a.run(|| crate::federation_drain::drain_peer_with(&p.fp_b, deliver_to(&p.b)));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });
    assert_eq!(b_row_names(&p).1.as_deref(), Some("k5-gardener"));
}

#[test]
fn a_notice_never_touches_a_row_of_another_peer_or_an_unbound_row_by_name() {
    let p = pair();
    // On B: a row to another server D that happens to use the same handle,
    // and an unbound row to A under the old name.
    let d_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("D key");
    let fp_d = pin(&p.b, &d_key.public_key_pem(), "dbox");
    bound_row(&p.b, &p.b_ws, "k2-gardener", "dbox.k2.dev", &fp_d, "d-workspace", "K2 Gardener");
    let (other_ws, _) = register_listed_ws(&p.b, "other", "Other");
    p.b.run(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceRemoteConnection::create(
            &conn,
            &uuid::Uuid::new_v4().to_string(),
            &other_ws,
            "k2-gardener::rosson.k2.dev",
            "rosson.k2.dev",
            "k2-gardener",
            Some(&p.fp_a),
        )
        .expect("unbound row");
    });

    rename_on_a(&p);
    let outcome = p.a.run(|| crate::federation_drain::drain_peer_with(&p.fp_b, deliver_to(&p.b)));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });

    let watcher = rows(&p.b, &p.b_ws);
    let to_a = watcher.iter().find(|r| r.host == "rosson.k2.dev").expect("row to A");
    assert_eq!(to_a.remote_addr, "k5-gardener::rosson.k2.dev");
    let to_d = watcher.iter().find(|r| r.host == "dbox.k2.dev").expect("row to D");
    assert_eq!(to_d.remote_addr, "k2-gardener::dbox.k2.dev", "D's row is D's");
    assert_eq!(to_d.remote_handle.as_deref(), Some("k2-gardener"));
    let unbound = rows(&p.b, &other_ws);
    assert_eq!(unbound[0].remote_addr, "k2-gardener::rosson.k2.dev", "an unbound row is never renamed by name");
    assert!(unbound[0].remote_workspace_id.is_none());
}

#[test]
fn a_hidden_workspace_is_announced_to_no_one() {
    let p = pair();
    p.a.run(|| {
        k2_core::workspace::settings::update_project_setting(&p.a_path, "allow_remote_instruct", "0").expect("hide");
    });
    let queued = rename_on_a(&p);
    assert!(queued.is_empty(), "a workspace not on the roster is not announced: {queued:?}");
    assert!(p.a.run(|| outbox::list_for_peer(&p.fp_b).is_empty()));
}

#[test]
fn renames_delivered_out_of_order_end_at_the_newest() {
    let p = pair();
    // A: k2-gardener -> k5-gardener, then -> k6-gardener, each pass queueing
    // its own notice.
    rename_on_a(&p);
    p.a.run(|| {
        crate::workspace_routes::apply_workspace_handle(&p.a_path, "k6-gardener").expect("set handle");
        crate::workspace_routes::apply_agent_display_name(&p.a_path, "K6 Gardener").expect("set name");
        let third = sweep_once().expect("pass").expect("ran");
        assert_eq!(third.queued.len(), 1, "{third:?}");
    });
    let items = p.a.run(|| outbox::list_for_peer_ordered(&p.fp_b));
    assert_eq!(items.len(), 2, "two notices queued");

    // The newer one (k6) lands first, then the older one (k5).
    let newer = p.b.run(|| handle_inbound(&items[1].bytes));
    assert_eq!(newer.status, "200 OK", "{}", newer.body);
    assert_eq!(b_row_names(&p).1.as_deref(), Some("k6-gardener"));
    let older = p.b.run(|| handle_inbound(&items[0].bytes));
    assert_eq!(older.status, "200 OK", "a stale notice is answered, not retried: {}", older.body);

    // The row ends at the newest names.
    assert_eq!(
        b_row_names(&p),
        ("k6-gardener::rosson.k2.dev".to_string(), Some("k6-gardener".to_string()), Some("K6 Gardener".to_string()))
    );
    let v: serde_json::Value = serde_json::from_str(&older.body).expect("json");
    assert_eq!(v["stale"], true, "{v}");
    let audit = audit_lines(&p.b);
    assert!(
        audit.iter().any(|l| l["outcome"].as_str().is_some_and(|o| o.starts_with(&format!("stale:{}:", p.a_ws)))),
        "{audit:?}"
    );
}

#[test]
fn a_burst_of_unverified_notices_writes_a_bounded_number_of_audit_rows() {
    let p = pair();
    // Many senders nobody pinned, and one of them many times.
    let one = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
    for i in 0..60 {
        let fresh;
        let key: &rcgen::KeyPair = if i % 2 == 0 {
            fresh = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
            &fresh
        } else {
            &one
        };
        let r = p.b.run(|| handle_inbound(&sealed_notice(key, &notice_for(&p.a_ws).signal())));
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    }
    let rows: Vec<serde_json::Value> = audit_lines(&p.b)
        .into_iter()
        .filter(|l| l["user"].as_str().is_some_and(|u| u.starts_with("unverified")))
        .collect();
    assert!(
        !rows.is_empty() && rows.len() <= UNVERIFIED_ROWS_PER_WINDOW,
        "a burst of 60 wrote {} rows: {rows:?}",
        rows.len()
    );
    assert_eq!(b_row_names(&p).1.as_deref(), Some("k2-gardener"), "nothing changed");
}

#[test]
fn suppressed_unverified_refusals_are_summed_in_the_next_window() {
    let t0 = std::time::Instant::now();
    let mut l = UnverifiedLimiter::default();
    let mut rows = Vec::new();
    for i in 0..30 {
        rows.extend(l.note(t0, &format!("unverified:{:016x}", i % 7), "unknown_peer"));
    }
    // One row per claimed sender, at most the cap.
    assert_eq!(rows.len(), UNVERIFIED_ROWS_PER_WINDOW, "{rows:?}");
    // The same sender again in the window: counted, not written.
    assert!(l.note(t0 + Duration::from_secs(30), "unverified:0000000000000000", "bad_signature").is_empty());
    // The next window opens with the summary of what was held back.
    let next = l.note(t0 + UNVERIFIED_WINDOW, "unverified:00000000000000aa", "unknown_peer");
    assert_eq!(next.len(), 2, "{next:?}");
    assert_eq!(next[0].1, "suppressed:26 unverified rename notices from 7 claimed senders in the last minute");
    assert_eq!(next[1], ("unverified:00000000000000aa".to_string(), "refused:unknown_peer".to_string()));
}
