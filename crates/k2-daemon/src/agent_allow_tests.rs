//! `agent_allow` (0.47.2): every "Let agent" route answers an agent's
//! passport on its own workspace, refuses one naming another (query or
//! body), and the table stays what the dispatcher and the cell socket read.

use super::*;

/// Three workspaces: the passport's own, one connected to it, one not.
struct Fixture {
    own: (String, String),
    peer: (String, String),
    other: (String, String),
}

impl Fixture {
    fn new() -> Self {
        let mk = |name: &str| {
            let id = uuid::Uuid::new_v4().to_string();
            (id.clone(), format!("/fixture/agent-allow/{name}-{id}"))
        };
        let f = Fixture { own: mk("own"), peer: mk("peer"), other: mk("other") };
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (i, (id, path)) in [&f.own, &f.peer, &f.other].into_iter().enumerate() {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("allow-{i}-{id}"), path])
                .expect("a workspace");
        }
        conn.execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES (?1, ?2, ?3, 'collaborator')",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), f.own.0, f.peer.0],
        )
        .expect("own and peer connected");
        f
    }

    fn principal(&self) -> HookPrincipal {
        HookPrincipal { workspace_uuid: self.own.0.clone(), agent_address: "allow-agent".into() }
    }
}

fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn code(r: &CliResponse) -> String {
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
    v["error"]["code"].as_str().unwrap_or_default().to_string()
}

#[test]
fn routes_are_sorted_unique_and_match_their_policy_rows() {
    for w in ROUTES.windows(2) {
        assert!(w[0].path < w[1].path, "ROUTES must be sorted and unique: {} then {}", w[0].path, w[1].path);
    }
    for r in ROUTES {
        assert!(r.row.starts_with("C-"), "{}: names its audit row", r.path);
        assert!(route(r.path, r.post).is_some() && route(r.path, !r.post).is_none(), "{}: one method only", r.path);
        // `k2 agent whois` has no login floor (no login reaches it: the
        // owner token only, and now a passport for its own processes).
        if r.path == crate::agent_isolation::WHOIS_ROUTE {
            assert!(crate::routes::route_policy::lookup(r.path).is_none(), "whois gained a policy row: check its floor here");
            continue;
        }
        let row = crate::routes::route_policy::lookup(r.path).unwrap_or_else(|| panic!("{} has no route policy row", r.path));
        if r.post {
            assert!(row.post.is_some(), "{}: a POST route needs a POST policy row", r.path);
        } else {
            assert!(row.get.is_some(), "{}: a GET route needs a GET policy row", r.path);
        }
    }
}

/// The cell socket admits exactly the `cell` routes; the rest stay off the
/// agent verbs (the logins' list stays R1's: never a cell-socket verb).
#[test]
fn only_the_cell_routes_are_agent_verbs() {
    for r in ROUTES {
        assert_eq!(crate::session_token::is_agent_verb(r.path), r.cell, "{}: agent verb iff served on the cell socket", r.path);
        assert_eq!(on_cell(r.path), r.cell, "{}", r.path);
    }
    assert!(on_cell("/cli/projects/list"), "k2 workspace list asks the socket first");
}

/// The neighbours of every opened route stay shut: writes, the owner's
/// views and every other workspace's traffic.
#[test]
fn the_neighbours_stay_people_only() {
    for p in [
        "/cli/users/add",
        "/cli/users/audit",
        "/cli/users/set-role",
        "/cli/tunnel/start",
        "/cli/tunnel/subdomains/claim",
        "/cli/api-keys/create",
        "/cli/remote-session/enable",
        "/cli/remote-session/grant",
        "/cli/federation/outbox",
        "/cli/federation/pair/confirm",
        "/cli/daemon/restart",
        "/cli/daemon/update/apply",
        "/cli/mail/oauth-config/set",
        "/cli/power/keep-awake",
        "/cli/presence/kick",
        "/cli/claude-auth/install-scheduler",
        "/cli/projects/activate",
        "/cli/k5-handover/arm",
        // The owner's setup list is a read only: its changes stay theirs.
        "/cli/first-run/hide",
        "/cli/first-run/show",
        "/cli/first-run/skip",
        "/cli/first-run/restart",
        "/cli/first-run/offer/dismiss",
    ] {
        assert!(!is_route(p), "{p} must not be admitted here");
    }
    // The policy write is the owner's; only its read is here.
    assert!(route("/cli/users/policy", true).is_none());
    assert!(route("/cli/tunnel/config", true).is_none());
}

/// Every opened route: another workspace named in the query (`project`,
/// `project_path`, `project_id`, `workspace`) or the body is refused with
/// 403 `own_workspace_only`, before any handler runs.
#[test]
fn every_route_refuses_another_workspace_by_query_or_body() {
    let _db = k2_core::db::scoped_for_test();
    let f = Fixture::new();
    let p = f.principal();
    for r in ROUTES {
        for (key, value) in [("project", f.other.1.as_str()), ("project_path", f.other.1.as_str()), ("project_id", f.other.0.as_str()), ("workspace", f.other.0.as_str())] {
            let q = serve_request(r.path, r.post, map(&[(key, value)]), HashMap::new(), &p);
            assert_eq!((q.status, code(&q).as_str()), ("403 Forbidden", "own_workspace_only"), "{} query {key}: {}", r.path, q.body);
            let b = serve_request(r.path, r.post, HashMap::new(), map(&[(key, value)]), &p);
            assert_eq!((b.status, code(&b).as_str()), ("403 Forbidden", "own_workspace_only"), "{} body {key}: {}", r.path, b.body);
        }
        // Its own query can't cover another workspace in the body.
        let both = serve_request(r.path, r.post, map(&[("project", f.own.1.as_str())]), map(&[("project", f.other.1.as_str())]), &p);
        assert_eq!(both.status, "403 Forbidden", "{}: {}", r.path, both.body);
        // A connected workspace is still another workspace.
        let peer = serve_request(r.path, r.post, map(&[("project", f.peer.1.as_str())]), HashMap::new(), &p);
        assert_eq!(code(&peer), "own_workspace_only", "{}: {}", r.path, peer.body);
        // The cell socket's stamped params keep the request's own claim.
        if r.cell {
            let stamped = map(&[("project", f.own.1.as_str()), (crate::caller_workspace::CLIENT_PROJECT_KEY, f.other.1.as_str())]);
            assert_eq!(code(&serve_cell(r.path, r.post, &stamped, &p)), "own_workspace_only", "{} on the cell", r.path);
        }
    }
}

/// Every opened route admits its own workspace at the gate: by path, by id,
/// a folder inside it or no claim at all. A passport whose workspace isn't
/// known is refused.
#[test]
fn every_route_admits_its_own_workspace() {
    let _db = k2_core::db::scoped_for_test();
    let f = Fixture::new();
    let p = f.principal();
    for r in ROUTES {
        assert!(route(r.path, r.post).is_some(), "{}", r.path);
        for claim in [
            map(&[]),
            map(&[("project", f.own.1.as_str())]),
            map(&[("project_id", f.own.0.as_str()), ("workspace", f.own.0.as_str())]),
            map(&[("project", format!("{}/src", f.own.1).as_str())]),
        ] {
            assert!(other_workspace(&claim, &p).is_none(), "{} {claim:?}", r.path);
        }
    }
    let stranger = HookPrincipal { workspace_uuid: "no-such-workspace".into(), agent_address: "x".into() };
    assert_eq!(code(&other_workspace(&map(&[]), &stranger).expect("refused")), "own_workspace_only");
    let blank = HookPrincipal { workspace_uuid: String::new(), agent_address: "x".into() };
    assert!(other_workspace(&map(&[]), &blank).is_some(), "no workspace, no answer");
}

/// The reads run end to end for a passport on its own workspace: 200, and
/// the two workspace lists hold its own and its connected workspace only.
#[test]
fn own_workspace_reads_answer_200() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let f = Fixture::new();
    let p = f.principal();
    let own_q = || map(&[("project", f.own.1.as_str())]);
    for path in ["/cli/projects/list", "/cli/companion/projects"] {
        let r = serve_request(path, false, own_q(), HashMap::new(), &p);
        assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        let ids: Vec<&str> = v.as_array().expect("rows").iter().filter_map(|row| row["id"].as_str()).collect();
        assert!(ids.contains(&f.own.0.as_str()) && ids.contains(&f.peer.0.as_str()), "{path}: own and connected: {ids:?}");
        assert!(!ids.contains(&f.other.0.as_str()), "{path}: never another workspace: {ids:?}");
    }
    for path in [
        "/cli/api-keys/hire-ceiling-options",
        "/cli/api-keys/list",
        "/cli/cli-usage",
        "/cli/daemon/handoff/status",
        "/cli/daemon/update/latest",
        "/cli/federation/pubkey",
        "/cli/hooks/status",
        "/cli/k5-handover/status",
        "/cli/mail/oauth-config",
        "/cli/presence/roster",
        "/cli/push/e2e",
        "/cli/push/log",
        "/cli/remote-session/grants",
        "/cli/remote-session/status",
        "/cli/tunnel/account-db",
        "/cli/tunnel/subdomains",
        "/cli/users",
        "/cli/users/policy",
    ] {
        let r = serve_request(path, false, own_q(), HashMap::new(), &p);
        assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
    }
    // These read the box as they are (a temp home has no tunnel, no
    // subscriptions, no Claude login): the handler answers, never the gate.
    for path in ["/cli/claude-auth/status", "/cli/first-run/status", "/cli/power/status", "/cli/presence/summary", "/cli/push/devices", "/cli/tunnel/config", "/cli/usage/subscriptions"] {
        let r = serve_request(path, false, own_q(), HashMap::new(), &p);
        assert!(!r.body.contains("own_workspace_only") && r.body != CliResponse::forbidden().body, "{path}: the gate refused: {} {}", r.status, r.body);
    }
    // A GET route's POST (and a POST route's GET) is 405, not the handler.
    assert_eq!(serve_request("/cli/users", true, own_q(), HashMap::new(), &p).status, "405 Method Not Allowed");
    assert_eq!(serve_request("/cli/tunnel/subdomains/refresh", false, own_q(), HashMap::new(), &p).status, "405 Method Not Allowed");
}

/// `k2 agent whois` keeps to the passport's own workspace's processes.
#[test]
fn whois_answers_only_for_its_own_workspace() {
    let ok = |ws: &str| CliResponse::ok_json(serde_json::json!({ "pid": 7, "workspaceId": ws }).to_string());
    assert_eq!(own_process("ws-a", ok("ws-a")).status, "200 OK");
    for (mine, theirs) in [("ws-a", ok("ws-b")), ("ws-a", CliResponse::ok_json(r#"{"pid":7}"#.into())), ("", ok(""))] {
        let r = own_process(mine, theirs);
        assert_eq!((r.status, code(&r).as_str()), ("403 Forbidden", "own_workspace_only"), "{}", r.body);
        assert!(!r.body.contains("ws-b"), "says nothing about another workspace: {}", r.body);
    }
    let bad = CliResponse::bad_request("give pid=<process id>");
    assert_eq!(own_process("ws-a", bad).status, "400 Bad Request", "the handler's own refusal passes as it is");
}

/// The narrowing keeps only reachable rows and never answers the whole
/// list when it can't read one.
#[test]
fn reachable_keeps_own_and_connected_rows_only() {
    let _db = k2_core::db::scoped_for_test();
    let f = Fixture::new();
    let rows = serde_json::json!([{ "id": f.own.0 }, { "id": f.peer.0 }, { "id": f.other.0 }, { "name": "no id" }]).to_string();
    let r = reachable(&f.own.0, CliResponse::ok_json(rows.clone()));
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v, serde_json::json!([{ "id": f.own.0 }, { "id": f.peer.0 }]));
    let wrapped = reachable(&f.own.0, CliResponse::ok_json(format!(r#"{{"projects":{rows}}}"#)));
    assert_eq!(serde_json::from_str::<Value>(&wrapped.body).expect("json")["projects"].as_array().map(Vec::len), Some(2));
    assert_eq!(reachable("", CliResponse::ok_json(rows)).body, "[]", "no workspace: nothing");
    assert_eq!(reachable(&f.own.0, CliResponse::ok_json(r#"{"other":1}"#.into())).status, "500 Internal Server Error");
}

/// Key names that hold a secret: a string under one is a leak. A
/// fingerprint of one (`tokenFingerprint`) is public; a flag (`tokenSet`)
/// isn't a string.
const SECRET_KEYS: &[&str] = &["token", "secret", "password", "hash", "key_b64", "keyb64", "private_key", "privatekey"];

/// Every secret-shaped spot in an answer: a non-empty string under a
/// secret-named key, or a value holding a K2 token prefix
/// (`k2_core::token_prefixes::ALL`, the registry every redaction list reads)
/// or another service's token shape (`secret_paths::secret_line`).
fn secret_shapes(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let lk = k.to_ascii_lowercase();
                let named = SECRET_KEYS.iter().any(|s| lk.contains(s)) && !lk.contains("fingerprint");
                if named && x.as_str().is_some_and(|s| !s.is_empty()) {
                    out.push(format!("{at}.{k}: a string under a secret-named key"));
                }
                secret_shapes(x, &format!("{at}.{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                secret_shapes(x, &format!("{at}[{i}]"), out);
            }
        }
        Value::String(s) => {
            if k2_core::token_prefixes::ALL.iter().any(|p| s.contains(p)) || k2_core::secret_paths::secret_line(s).is_some() {
                out.push(format!("{at}: a secret-shaped value"));
            }
        }
        _ => {}
    }
}

/// The scanner itself catches each kind (so a clean walk means something).
#[test]
fn the_secret_scanner_catches_names_and_shapes() {
    let mut out = Vec::new();
    let sample = serde_json::json!({
        "ok": true,
        "tokenSet": true,
        "tokenFingerprint": "ab12cd34",
        "nested": [{ "pushToken": "abc" }, { "note": k2_core::token_prefixes::sample_43("k2rs_") }],
        "keyHash": "deadbeef",
        "vendor": "ghp_0123456789abcdefABCDEF0123",
    });
    secret_shapes(&sample, "$", &mut out);
    assert_eq!(out.len(), 4, "pushToken, the k2rs_ value, keyHash and the GitHub token: {out:?}");
    let mut clean = Vec::new();
    secret_shapes(&serde_json::json!({ "ok": true, "tokenSet": false, "fingerprint": "ab:cd", "rows": [] }), "$", &mut clean);
    assert!(clean.is_empty(), "{clean:?}");
}

/// Steward ask (0.47.2): every `View::Shared` route, answered for an agent
/// on its own workspace, holds no secret-shaped field or value. Seeded
/// with a login and the owner's notice address so the people reads aren't
/// empty.
#[test]
fn every_shared_answer_holds_no_secret_shaped_field() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let f = Fixture::new();
    let p = f.principal();
    k2_core::connect_users::add_user("allow-scan", "a password 12345").expect("a login");
    let mut walked = 0;
    let mut leaks = Vec::new();
    for r in ROUTES.iter().filter(|r| r.view == View::Shared) {
        let resp = serve_request(r.path, r.post, map(&[("project", f.own.1.as_str())]), HashMap::new(), &p);
        assert!(!resp.body.contains("own_workspace_only"), "{}: the gate refused its own workspace: {}", r.path, resp.body);
        let v: Value = serde_json::from_str(&resp.body).unwrap_or_else(|_| Value::String(resp.body.clone()));
        secret_shapes(&v, r.path, &mut leaks);
        walked += 1;
    }
    assert!(walked >= 30, "every Shared route walked: {walked}");
    assert!(leaks.is_empty(), "secret-shaped answers to an agent:\n{}", leaks.join("\n"));
}

#[test]
fn a_post_body_is_a_form_or_a_json_object_and_never_carries_the_token() {
    assert_eq!(body_params(b"project=%2Fa&token=t"), map(&[("project", "/a")]));
    assert_eq!(body_params(br#"{"workspace":"w","token":"t","n":1}"#), map(&[("workspace", "w")]));
    assert!(body_params(b"").is_empty() && body_params(b"{not json").is_empty());
}
