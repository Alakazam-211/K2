//! Guided tours end to end through the real dispatcher (`test_harness`):
//! a Member reads and writes only their own person's tours, whatever the
//! body names, and a guest's pass and a shell tab's passport get none.
//! `tests/compute/first_run_tours_person_bite.sh` runs these against a
//! read that leaks another person's rows and expects them to fail.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{json, Value};

use crate::test_harness;

const OWNER: &str = "owner-token-first-run-tours-e2e";
#[cfg(unix)]
const PW: &str = "s3cret-horse-staple";
const STATUS: &str = "/cli/first-run/status";
const TOUR: &str = "/cli/first-run/tour";
const STOP: &str = "/cli/first-run/tour/stop";
const FINISH: &str = "/cli/first-run/tour/finish";

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{}: {e}: {}", self.status, self.body))
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn http(port: u16, method: &str, path: &str, token: &str, body: Option<&Value>) -> Resp {
    let pq = format!("{path}?token={}", enc(token));
    let body = body.map(Value::to_string).unwrap_or_default();
    let req = format!(
        "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tokio::task::block_in_place(|| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
        s.write_all(req.as_bytes()).expect("write");
        let mut raw = Vec::new();
        let _ = s.read_to_end(&mut raw);
        let text = String::from_utf8_lossy(&raw).to_string();
        let status = text
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("{method} {path}: no status line in {text:?}"));
        Resp { status, body: text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default() }
    })
}

fn tag() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

/// A Member login and its session token.
fn member(name: &str) -> String {
    use k2_core::connect_users as cu;
    tokio::task::block_in_place(|| {
        cu::add_user(name, "a-long-password-1").expect("add");
        cu::create_session(name)
    })
}

/// `person`'s stored tours, as the table holds them.
fn rows_of(person: &str) -> Vec<(String, i64, Option<i64>, Option<i64>, Option<i64>)> {
    tokio::task::block_in_place(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn
            .prepare("SELECT tour_id, step, started_at, stopped_at, finished_at FROM first_run_tour WHERE person_key = ?1 ORDER BY tour_id")
            .expect("prepare");
        let rows = st
            .query_map([person], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows");
        rows
    })
}

fn tour_of(status: &Value, id: &str) -> Value {
    status["tours"].as_array().expect("tours").iter().find(|t| t["id"] == json!(id)).cloned().unwrap_or_else(|| panic!("no {id}: {status}"))
}

/// Two Members: each sees and changes only their own person's tours. A
/// body naming the other (`person`, `personKey`, `person_key`, `key`,
/// `login`, `user`, `username`) changes nothing about who.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_run_tours_e2e_a_member_reads_and_writes_only_their_own_person() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let d = test_harness::start(OWNER).await;
    let t = tag();
    let (a_name, b_name) = (format!("ta{t}"), format!("tb{t}"));
    let (a, b) = (member(&a_name), member(&b_name));
    let ok = |r: Resp, what: &str| -> Value {
        assert_eq!(r.status, 200, "{what}: {}", r.body);
        r.json()
    };
    ok(http(d.port, "POST", TOUR, &a, Some(&json!({ "tour": "tour_app", "step": 3 }))), "A starts");
    ok(http(d.port, "POST", TOUR, &b, Some(&json!({ "tour": "tour_app", "step": 7 }))), "B starts");
    ok(http(d.port, "POST", STOP, &b, Some(&json!({ "tour": "tour_make_agent", "step": 5 }))), "B stops another");
    let b_rows = rows_of(&b_name);
    assert_eq!(b_rows.iter().map(|r| (r.0.as_str(), r.1)).collect::<Vec<_>>(), vec![("tour_app", 7), ("tour_make_agent", 5)]);

    // A's status: A's progress only.
    let v = ok(http(d.port, "GET", STATUS, &a, None), "A reads");
    assert_eq!(tour_of(&v, "tour_app")["step"], json!(3), "A's own step, never B's 7: {v}");
    let mk = tour_of(&v, "tour_make_agent");
    assert_eq!((mk["step"].clone(), mk.get("stoppedAt"), mk.get("startedAt")), (json!(0), None, None), "B's stopped tour is not A's: {v}");
    let v = ok(http(d.port, "GET", STATUS, &b, None), "B reads");
    assert_eq!(tour_of(&v, "tour_app")["step"], json!(7));

    // A's writes, each body naming B every way it could: A's rows change,
    // B's stay as they were.
    let naming_b = |mut body: Value| {
        for k in ["person", "personKey", "person_key", "key", "login", "user", "username"] {
            body[k] = json!(b_name);
        }
        body
    };
    let v = ok(http(d.port, "POST", TOUR, &a, Some(&naming_b(json!({ "tour": "tour_app", "step": 4 })))), "A moves on");
    assert_eq!(tour_of(&v, "tour_app")["step"], json!(4));
    let v = ok(http(d.port, "POST", STOP, &a, Some(&naming_b(json!({ "tour": "tour_make_agent", "step": 2 })))), "A stops");
    assert_eq!(tour_of(&v, "tour_make_agent")["step"], json!(2));
    let v = ok(http(d.port, "POST", FINISH, &a, Some(&naming_b(json!({ "tour": "tour_app" })))), "A finishes");
    assert_eq!(tour_of(&v, "tour_app")["finished"], json!(true));
    assert_eq!(rows_of(&b_name), b_rows, "B's rows are untouched by A's writes");
    let a_rows = rows_of(&a_name);
    assert_eq!(a_rows.iter().map(|r| (r.0.as_str(), r.1, r.4.is_some())).collect::<Vec<_>>(), vec![("tour_app", 0, true), ("tour_make_agent", 2, false)]);
    let v = ok(http(d.port, "GET", STATUS, &b, None), "B reads again");
    assert_eq!((tour_of(&v, "tour_app")["step"].clone(), tour_of(&v, "tour_app")["finished"].clone()), (json!(7), json!(false)), "{v}");
    // Only these two people have rows.
    let people: Vec<String> = tokio::task::block_in_place(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT DISTINCT person_key FROM first_run_tour ORDER BY person_key").expect("prepare");
        let rows = st.query_map([], |r| r.get(0)).expect("query").collect::<Result<Vec<_>, _>>().expect("rows");
        rows
    });
    assert_eq!(people, vec![a_name.clone(), b_name.clone()]);
}

/// A guest's App pass and a shell tab's passport: 403 on the status read
/// and on all three tour writes, no tours in the answer, nothing stored.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_run_tours_e2e_a_guest_and_a_shell_tab_are_refused() {
    use k2_core::session::SessionId;
    use k2_core::terminal::{DaemonPtyConfig, LabelSource};
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let d = test_harness::start(OWNER).await;
    let t = tag();

    // A guest on the box: a skin login with its own password and a role.
    let (guest, role) = (format!("tg{t}"), format!("tr{t}"));
    for (path, body) in [
        ("/cli/skin/roles", json!({ "name": role })),
        ("/cli/skin/users", json!({ "username": guest })),
    ] {
        let r = http(d.port, "POST", path, OWNER, Some(&body));
        assert_eq!(r.status, 200, "{path}: {}", r.body);
    }
    tokio::task::block_in_place(|| test_harness::guest_with_own_password(&guest, PW));
    let r = http(d.port, "POST", "/cli/skin/roles/assign", OWNER, Some(&json!({ "username": guest, "role": role })));
    assert_eq!(r.status, 200, "assign: {}", r.body);
    let r = http(d.port, "POST", "/cli/skin/login", "", Some(&json!({ "username": guest, "password": PW })));
    assert_eq!(r.status, 200, "guest login: {}", r.body);
    let pass = r.json()["token"].as_str().expect("pass").to_string();
    assert!(pass.starts_with("k2skn_"), "{pass}");

    // A person's plain shell tab: a live session K2 recorded as one, and
    // the passport minted for it (how a terminal in K2 authenticates).
    let session = tokio::task::block_in_place(|| {
        k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cols: 80,
            rows: 24,
            cwd: Some(std::path::PathBuf::from("/tmp")),
            program: Some("bash".to_string()),
            args: vec!["--norc".to_string(), "--noprofile".to_string()],
            durable_args: None,
            env: Default::default(),
            drain_on_exit: true,
            label: String::new(),
            label_source: LabelSource::Pty,
            sandbox: k2_core::terminal::SandboxSpec::Passthrough,
            cell_uid: None,
            overlay: None,
            survive: false,
            ptyd_meta: None,
            isolation: None,
        })
        .expect("spawn a shell")
    });
    crate::session_origin::record(session.session_id, crate::session_origin::SessionOrigin::PersonShellTab);
    let key = format!("tab-tours-{t}");
    crate::v2_session_map::register(key.clone(), session.clone());
    let tab = crate::session_token::mint_session_token(
        &session.session_id,
        "pane-shell-tab",
        crate::session_token::HookPrincipal { workspace_uuid: "w-tours".into(), agent_address: "shell-tab".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );

    // The table is the binary's one test DB: a member's tours from the
    // other test here stay in it (nightly soak, shuffled k2-daemon seeds
    // 1–3, 12-15: 4 rows). Every test that writes it holds the env lock, as
    // this one does, so only these calls could move the count.
    let tour_rows = || -> i64 {
        tokio::task::block_in_place(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT COUNT(*) FROM first_run_tour", [], |r| r.get(0)).expect("count")
        })
    };
    let before = tour_rows();
    let mut seen = Vec::new();
    for (who, token) in [("guest", pass.as_str()), ("shell tab", tab.as_str())] {
        for (method, path, body) in [
            ("GET", STATUS, None),
            ("POST", TOUR, Some(json!({ "tour": "tour_app", "step": 1 }))),
            ("POST", STOP, Some(json!({ "tour": "tour_app", "step": 1 }))),
            ("POST", FINISH, Some(json!({ "tour": "tour_app" }))),
        ] {
            let r = http(d.port, method, path, token, body.as_ref());
            assert_eq!(r.status, 403, "{who} {method} {path}: {}", r.body);
            assert!(!r.body.contains("\"tours\""), "{who} {method} {path}: no tours: {}", r.body);
            let code = serde_json::from_str::<Value>(&r.body)
                .ok()
                .and_then(|v| v["error"]["code"].as_str().or_else(|| v["code"].as_str()).map(str::to_string))
                .unwrap_or_else(|| r.body.chars().take(80).collect());
            seen.push(format!("{who} {method} {path}: 403 {code}"));
        }
    }
    eprintln!("refusals:\n  {}", seen.join("\n  "));
    assert_eq!(tour_rows(), before, "nothing stored for either");
    crate::v2_session_map::unregister(&key);
    session.kill();
}
