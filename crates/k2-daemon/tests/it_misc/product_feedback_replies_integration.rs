//! Replies and statuses from the makers (docs/product-feedback-replies-v1.md,
//! 0.46.20) through the REAL dispatcher under a temp HOME, against a
//! loopback **fake relay** (`POST /api/identity/assert`, `K2_CONNECT_BASE`)
//! and a loopback **fake intake** (`POST /v1/submissions`, `GET
//! /v1/replies`, `POST /v1/replies`, `K2_PRODUCT_FEEDBACK_URL`). Nothing is
//! ever sent to the real relay or intake.
//!
//! - the fetch: nothing asked while nothing is followed; a send the intake
//!   takes asks for the after-send fetch; each request names only this
//!   server's own tickets, has a fresh relay token and the stored cursor,
//!   page after page while `more`; an event about another server's report
//!   is never kept; an event seen again is kept once; `401` mints once
//!   more; `429` with `retry-after` holds every fetch; at most 8 an hour;
//!   air-gap and sending off ask nothing;
//! - list and show carry the status ("Planned for 0.46.21") and the news;
//! - routing: the person who sent it and the owner read it; another
//!   Member and an Admin read nothing of it; an agent gets an inbox note
//!   once, a person a notice assigned to them alone; a `received` status
//!   alone tells nobody; read marks are per side;
//! - answering (`POST /cli/product-feedback/reply`): only the sender or the
//!   owner; it goes to the intake with the box token and exactly the
//!   contract's fields; a closed report is 409; without a relay token
//!   (no proof) nothing ever reaches the intake;
//! - `follows` on `send`: a ticket of a report the caller may read goes to
//!   the intake as `follows`; anyone else's, or a made-up one, is 400
//!   `bad_follows` and nothing is saved.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use k2_core::connect_users;
use k2_core::db::schema::WorkspaceSession;
use k2_core::product_feedback::replies::{self, Stop};
use k2_core::session::SessionId;
use k2_core::test_env::{EnvVar, TempHome};
use k2_daemon::product_feedback_drain as drain;
use k2_daemon::product_feedback_replies::{self as fetchloop, AnswersRan, Ran, Why};
use k2_daemon::session_token::{self, CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};

const OWNER: &str = "owner-token-feedback-replies";

// ── loopback fakes (with response headers) ───────────────────────────

#[derive(Debug, Clone)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn json(&self) -> J {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("fake got non-JSON ({e}): {}", self.body))
    }
}

/// `(status, body, extra headers)`.
type Answer = (u16, String, Vec<(String, String)>);
type Reply = Box<dyn Fn(&Req) -> Answer + Send>;

struct Fake {
    base: String,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Fake {
    fn start(reply: impl Fn(&Req) -> Answer + Send + 'static) -> Fake {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fake");
        let port = listener.local_addr().expect("addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let rep: Arc<Mutex<Reply>> = Arc::new(Mutex::new(Box::new(reply)));
        let rec = seen.clone();
        std::thread::spawn(move || {
            while let Ok((mut sock, _)) = listener.accept() {
                sock.set_read_timeout(Some(Duration::from_secs(10))).expect("timeout");
                let mut raw = Vec::new();
                let mut buf = [0u8; 65536];
                let req = loop {
                    let n = sock.read(&mut buf).expect("fake read");
                    if n == 0 {
                        break None;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&raw[..at]).to_string();
                    let mut lines = head.split("\r\n");
                    let first: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
                        .collect();
                    let clen: usize = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .map(|(_, v)| v.parse().expect("clen"))
                        .unwrap_or(0);
                    if raw.len() < at + 4 + clen {
                        continue;
                    }
                    break Some(Req {
                        method: first.first().unwrap_or(&"").to_string(),
                        path: first.get(1).unwrap_or(&"").to_string(),
                        headers,
                        body: String::from_utf8_lossy(&raw[at + 4..at + 4 + clen]).to_string(),
                    });
                };
                let Some(req) = req else { continue };
                let (status, body, extra) = (rep.lock().expect("reply"))(&req);
                rec.lock().expect("seen").push(req);
                let extra: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        Fake { base: format!("http://127.0.0.1:{port}"), seen }
    }

    fn requests(&self) -> Vec<Req> {
        self.seen.lock().expect("seen").clone()
    }

    fn gets(&self) -> Vec<Req> {
        self.requests().into_iter().filter(|r| r.method == "GET").collect()
    }

    /// The answers posted (`POST /v1/replies`).
    fn answers(&self) -> Vec<Req> {
        self.requests().into_iter().filter(|r| r.method == "POST" && r.path == "/v1/replies").collect()
    }
}

/// A relay that mints a different token each time (`…t<n>`).
fn relay_counting() -> impl Fn(&Req) -> Answer + Send + 'static {
    let n = AtomicUsize::new(0);
    move |_| {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        (200, json!({ "token": format!("eyJhbGciOiJFUzI1NiJ9.eyJleHAiOjQxMDI0NDQ4MDB9.t{i}"), "expiresAt": 4_102_444_800i64 }).to_string(), vec![])
    }
}

/// A relay that vouches for nobody.
fn relay_refusing() -> impl Fn(&Req) -> Answer + Send + 'static {
    |_| (403, json!({ "error": "bad_token" }).to_string(), vec![])
}

/// The intake: submissions take `ticket-<clientId>`; answers take
/// `m-<messageId>`; news fetches get the queued answers in order (then an
/// empty page).
fn intake(queue: Arc<Mutex<VecDeque<Answer>>>) -> impl Fn(&Req) -> Answer + Send + 'static {
    move |r| {
        if r.method == "POST" && r.path == "/v1/submissions" {
            let id = format!("ticket-{}", r.header("Idempotency-Key").unwrap_or("none"));
            return (201, json!({ "id": id }).to_string(), vec![]);
        }
        if r.method == "POST" && r.path == "/v1/replies" {
            // The live intake's rules (K2 Web, k2-connect 969f3a5): any
            // miss is 400, so a test that expects `sent` enforces them.
            if let Err(why) = intake_answer_ok(r) {
                return (400, json!({ "code": "bad_request", "why": why }).to_string(), vec![]);
            }
            let id = format!("m-{}", r.header("Idempotency-Key").unwrap_or("none"));
            return (201, json!({ "id": id }).to_string(), vec![]);
        }
        assert!(r.method == "GET" && r.path.starts_with("/v1/replies"), "unexpected intake request {} {}", r.method, r.path);
        if r.path.matches("ticket=").count() > 100 {
            return (400, json!({ "code": "bad_request" }).to_string(), vec![]);
        }
        queue
            .lock()
            .expect("queue")
            .pop_front()
            .unwrap_or_else(|| (200, json!({"cursor": "end", "more": false, "replies": []}).to_string(), vec![]))
    }
}

/// The live intake's checks on `POST /v1/replies`: the Idempotency-Key
/// header equal to messageId; exactly the five fields; messageId `pfm_` +
/// 22 base62; senderKind person or agent; text not blank, at most 4000
/// bytes, no NUL; the whole body at most 8 KB.
fn intake_answer_ok(r: &Req) -> Result<(), String> {
    if r.body.len() > 8 * 1024 {
        return Err("body over 8 KB".into());
    }
    let v: J = serde_json::from_str(&r.body).map_err(|e| format!("not JSON: {e}"))?;
    let o = v.as_object().ok_or("not an object")?;
    let mut keys: Vec<&str> = o.keys().map(String::as_str).collect();
    keys.sort();
    if keys != ["clientId", "messageId", "senderKind", "text", "ticketId"] {
        return Err(format!("fields {keys:?}"));
    }
    let s = |k: &str| o[k].as_str().unwrap_or("");
    let mid = s("messageId");
    if !(mid.len() == 26 && mid.starts_with("pfm_") && mid[4..].bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Err(format!("messageId {mid:?}"));
    }
    if r.header("Idempotency-Key") != Some(mid) {
        return Err("Idempotency-Key is not the messageId".into());
    }
    if !matches!(s("senderKind"), "person" | "agent") {
        return Err("senderKind".into());
    }
    let text = s("text");
    if text.trim().is_empty() || text.len() > 4000 || text.contains('\0') {
        return Err("text".into());
    }
    Ok(())
}

fn page(cursor: &str, more: bool, events: Vec<J>) -> Answer {
    (200, json!({ "cursor": cursor, "more": more, "replies": events }).to_string(), vec![])
}

/// A staff message (v1.1), with the status after it.
fn staff(id: &str, ticket: &str, client: &str, text: &str, status: &str) -> J {
    json!({
        "reply_id": id,
        "kind": "reply",
        "ticket_id": ticket,
        "client_id": client,
        "created_at": "2026-11-24T12:00:00Z",
        "author": "K2 team",
        "text": text,
        "status": status,
    })
}

/// A status change alone (v1.1).
fn status_ev(id: &str, ticket: &str, client: &str, status: &str, version: Option<&str>, at: &str) -> J {
    json!({
        "reply_id": id,
        "kind": "status",
        "ticket_id": ticket,
        "client_id": client,
        "created_at": at,
        "status": status,
        "version": version,
    })
}

// ── HTTP client to the daemon ────────────────────────────────────────

fn call(port: u16, method: &str, path: &str, body: Option<J>) -> (u16, J) {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect daemon");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = String::new();
    s.read_to_string(&mut raw).expect("read");
    let status: u16 = raw.split_whitespace().nth(1).expect("status").parse().expect("num");
    let text = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let v = if text.trim().is_empty() { J::Null } else { serde_json::from_str(text).unwrap_or_else(|_| json!({ "raw": text })) };
    (status, v)
}

fn q(path: &str, tok: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}token={tok}")
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

fn seed_tunnel(token: &str) {
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: token.to_string(),
        subdomain: "rosson".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel config");
}

fn login(username: &str, role: Option<connect_users::Role>) -> String {
    connect_users::add_user(username, "password123").unwrap_or_else(|e| panic!("add_user {username}: {e:?}"));
    if let Some(r) = role {
        connect_users::set_role(username, r).unwrap_or_else(|e| panic!("set_role {username}: {e:?}"));
    }
    connect_users::create_session(username)
}

fn passport(workspace: &str) -> String {
    session_token::mint_session_token(
        &SessionId::new(),
        &format!("pane-{workspace}"),
        HookPrincipal { workspace_uuid: workspace.into(), agent_address: format!("agent-{workspace}") },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

/// A registered workspace in a real folder under the temp HOME, with a
/// pinned Chat: `(id, folder)`.
fn seed_workspace(home: &TempHome, handle: &str) -> (String, std::path::PathBuf) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let path = home.path().join(format!("ws-{handle}"));
    std::fs::create_dir_all(&path).expect("workspace folder");
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, path.to_string_lossy().to_string()],
    )
    .expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    (id, path)
}

/// An outbox row the intake took just now (`ticket-<id>`).
fn sent_row(id: &str, sender: &str, kind: &str) {
    let now = k2_core::product_feedback::now_ms();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO product_feedback_outbox (id, created_at, queued_at, updated_at, sender_kind, sender, client, category, body, \
         meta_json, state, attempts, next_attempt_at, remote_id, sent_at) \
         VALUES (?1, ?6, ?6, ?6, ?2, ?3, 'cli', 'bug', ?4, '{}', 'sent', 1, ?6, ?5, ?6)",
        params![id, kind, sender, format!("feedback from {sender}"), format!("ticket-{id}"), now],
    )
    .expect("seed outbox row");
}

struct Env {
    home: TempHome,
    relay: Fake,
    intake: Fake,
    queue: Arc<Mutex<VecDeque<Answer>>>,
    _vars: Vec<EnvVar>,
    port: u16,
    _d: test_harness::TestDaemon,
}

impl Env {
    fn answer(&self, a: Answer) {
        self.queue.lock().expect("queue").push_back(a);
    }
}

fn setup() -> Env {
    setup_with(relay_counting())
}

fn setup_with(relay: impl Fn(&Req) -> Answer + Send + 'static) -> Env {
    k2_core::test_isolation::assert_no_prod_env();
    let home = TempHome::new();
    let _ = k2_core::db::init_for_tests();
    seed_tunnel("tun-tok-replies");
    let d = futures_block(test_harness::start(OWNER));
    let relay = Fake::start(relay);
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let intake = Fake::start(intake(queue.clone()));
    let vars = vec![
        EnvVar::remove("K2_AIRGAP"),
        EnvVar::set("K2_CONNECT_BASE", &relay.base),
        EnvVar::set("K2_PRODUCT_FEEDBACK_URL", &intake.base),
    ];
    drain::reset_for_tests();
    let _ = fetchloop::take_wanted();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute_batch(
            "DELETE FROM product_feedback_replies; DELETE FROM product_feedback_answers; DELETE FROM product_feedback_screenshots; \
             DELETE FROM product_feedback_outbox; DELETE FROM feedback WHERE project_id = '_orphan'; \
             UPDATE product_feedback_reply_fetch SET cursor = NULL, last_attempt_at = NULL, last_ok_at = NULL, last_result = NULL, \
             recent_fetches = '[]', hold_until = 0;",
        )
        .expect("clean");
    }
    Env { home, relay, intake, queue, _vars: vars, port: d.port, _d: d }
}

fn run(why: Why) -> Ran {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let r = tokio::task::block_in_place(|| fetchloop::run_once(why));
        if r != Ran::InFlight {
            return r;
        }
        assert!(Instant::now() < deadline, "the fetch stayed in flight");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The send's own kick sends it: wait until the intake took it.
fn wait_sent(port: u16, tok: &str, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (s, v) = call(port, "GET", &q(&format!("/cli/product-feedback/show?id={id}"), tok), None);
        assert_eq!(s, 200, "{v}");
        if v["item"]["state"] == json!("sent") {
            return;
        }
        if Instant::now() >= deadline {
            panic!("{id} was never sent: {v}");
        }
        let _ = tokio::task::block_in_place(|| drain::drain_once(true));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What the drain asked of the fetch loop after a send.
fn wait_wanted(want: Why) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if fetchloop::take_wanted() == Some(want) {
            return;
        }
        assert!(Instant::now() < deadline, "the loop was never asked for {want:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An answer's state once an attempt ended (the kick or a sweep tries it):
/// `sent`, `refused`, or `queued` again after a failed attempt.
fn wait_answer(message_id: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (st, attempts) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let a = replies::answers::get(&conn, message_id).expect("read").expect("the answer");
            (a.state.as_str().to_string(), a.attempts)
        };
        if st != "sending" && (st != "queued" || attempts > 0) {
            return st;
        }
        if Instant::now() >= deadline {
            return st;
        }
        let _ = tokio::task::block_in_place(fetchloop::send_answers_once);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn polled(r: Ran) -> replies::Polled {
    match r {
        Ran::Polled(p) => p,
        other => panic!("expected a fetch, got {other:?}"),
    }
}

fn fetch_state() -> replies::FetchState {
    let db = k2_core::db::shared();
    let conn = db.lock();
    replies::load_state(&conn).expect("state")
}

fn replies_for(port: u16, tok: &str) -> J {
    let (s, v) = call(port, "GET", &q("/cli/product-feedback/replies", tok), None);
    assert_eq!(s, 200, "{v}");
    v
}

fn reply_ids(v: &J) -> Vec<String> {
    let mut out: Vec<String> = v["tickets"]
        .as_array()
        .unwrap_or_else(|| panic!("no tickets: {v}"))
        .iter()
        .flat_map(|t| t["replies"].as_array().expect("replies").iter().map(|r| r["replyId"].as_str().expect("id").to_string()))
        .collect();
    out.sort();
    out
}

/// The Tickets notices filed for product feedback, `(title, assignees)`.
fn notices() -> Vec<(String, Vec<String>)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let items: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, title FROM feedback WHERE project_id = '_orphan' AND agent_name = 'product-feedback' \
                 ORDER BY created_at, id",
            )
            .expect("prepare");
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).expect("query");
        rows.map(|r| r.expect("row")).collect()
    };
    items
        .into_iter()
        .map(|(id, title)| {
            let mut stmt = conn.prepare("SELECT username FROM feedback_assignees WHERE feedback_id = ?1 ORDER BY username").expect("prepare");
            let who: Vec<String> = stmt.query_map([&id], |r| r.get(0)).expect("query").map(|r| r.expect("row")).collect();
            (title, who)
        })
        .collect()
}

// ── 1. the fetch ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fetch_names_only_own_tickets_and_pages_with_fresh_tokens() {
    let e = setup();
    let port = e.port;

    // Nothing sent: nothing followed, nothing asked.
    assert_eq!(run(Why::AfterSend), Ran::NothingToAsk);
    assert!(e.intake.requests().is_empty() && e.relay.requests().is_empty());

    let (s, v) = call(port, "POST", &q("/cli/product-feedback/send", OWNER), Some(json!({"text": "the tab froze", "category": "bug"})));
    assert_eq!(s, 200, "{v}");
    let id = v["id"].as_str().expect("id").to_string();
    wait_sent(port, OWNER, &id);
    wait_wanted(Why::AfterSend);
    assert!(e.intake.gets().is_empty(), "the send itself fetched nothing");

    // Two pages: the cursor moves, each request has its own token and names
    // only this server's ticket. The intake slips in another server's event:
    // it is never kept.
    let ticket = format!("ticket-{id}");
    e.answer(page(
        "c1",
        true,
        vec![
            staff("r-1", &ticket, &id, "Thanks. Which version were you on?", "need_more_info"),
            staff("r-x", "ticket-elsewhere", "pf_elsewhere0000000000000", "Another server's.", "received"),
        ],
    ));
    e.answer(page("c2", false, vec![status_ev("r-2", &ticket, &id, "planned", Some("0.46.21"), "2026-11-25T12:00:00Z")]));
    let relay_before = e.relay.requests().len();
    let p = polled(run(Why::AfterSend));
    assert_eq!((p.requests, p.stop.clone(), p.new.clone(), p.not_ours), (2, Stop::Done, vec!["r-1".to_string(), "r-2".to_string()], 1));
    let gets = e.intake.gets();
    assert_eq!(gets.len(), 2);
    assert_eq!(gets[0].path, format!("/v1/replies?ticket={ticket}"), "no cursor yet; only the own ticket");
    assert_eq!(gets[1].path, format!("/v1/replies?since=c1&ticket={ticket}"));
    let auth: Vec<&str> = gets.iter().map(|g| g.header("Authorization").expect("auth")).collect();
    assert!(auth.iter().all(|a| a.starts_with("K2-Box eyJ")), "{auth:?}");
    assert_ne!(auth[0], auth[1], "a fresh token per request");
    let relay_all = e.relay.requests();
    let minted = &relay_all[relay_before..];
    assert_eq!(minted.len(), 2, "one relay token per request");
    assert_eq!(minted[0].json(), json!({ "aud": e.intake.base }), "the same audience as a send");
    assert_eq!(minted[0].header("Authorization"), Some("Bearer tun-tok-replies"));
    assert!(!gets.iter().any(|g| g.header("Authorization").unwrap().contains("tun-tok")), "the tunnel token never goes to the intake");
    assert_eq!(fetch_state().cursor.as_deref(), Some("c2"));

    // Seen again: kept once, from the stored cursor.
    e.answer(page("c3", false, vec![staff("r-1", &ticket, &id, "a changed copy", "need_more_info")]));
    let p = polled(run(Why::AfterSend));
    assert_eq!((p.requests, p.new.len()), (1, 0));
    assert_eq!(e.intake.gets().last().unwrap().path, format!("/v1/replies?since=c2&ticket={ticket}"));

    // list: the status by itself; show: the whole timeline.
    let (s, v) = call(port, "GET", &q("/cli/product-feedback/list", OWNER), None);
    assert_eq!(s, 200, "{v}");
    let it = &v["items"][0];
    assert_eq!(
        (it["status"].clone(), it["statusLine"].clone(), it["replyCount"].clone(), it["canReply"].clone(), it["closed"].clone()),
        (json!("planned"), json!("Planned for 0.46.21"), json!(1), json!(true), json!(false)),
        "{v}"
    );
    let (s, v) = call(port, "GET", &q(&format!("/cli/product-feedback/show?id={id}"), OWNER), None);
    assert_eq!(s, 200, "{v}");
    let news = v["item"]["news"].as_array().expect("news");
    let kinds: Vec<&str> = news.iter().map(|n| n["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["reply", "status"], "{v}");
    assert_eq!(news[0]["text"], json!("Thanks. Which version were you on?"), "the first copy stays: {v}");
    assert_eq!((news[1]["text"].clone(), news[1]["statusLine"].clone()), (J::Null, json!("Planned for 0.46.21")));
    assert_eq!(v["item"]["ticketId"], json!(ticket));
    assert_eq!(reply_ids(&replies_for(port, OWNER)), ["r-1", "r-2"], "another server's event is nowhere");

    // Daily, and on demand every 10 minutes: neither is due now.
    assert_eq!(run(Why::Regular), Ran::NotDue);
    assert_eq!(run(Why::OnDemand), Ran::NotDue);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_401_mints_again_a_429_holds_and_eight_an_hour() {
    let e = setup();
    sent_row("pf_0123456789012345678901", "owner", "person");

    e.answer((401, json!({"code": "replayed"}).to_string(), vec![]));
    e.answer(page("c1", false, vec![]));
    let p = polled(run(Why::AfterSend));
    assert_eq!((p.requests, p.stop.clone()), (2, Stop::Done));
    let gets = e.intake.gets();
    assert_ne!(gets[0].header("Authorization"), gets[1].header("Authorization"), "a new token after the 401");

    e.answer((429, String::new(), vec![("Retry-After".into(), "120".into())]));
    let p = polled(run(Why::AfterSend));
    assert!(matches!(p.stop, Stop::RateLimited { .. }), "{p:?}");
    let held = fetch_state().hold_until;
    let now = k2_core::product_feedback::now_ms();
    assert!(held >= now + 100_000 && held <= now + 121_000, "held about 120 s: {held} vs {now}");
    let n = e.intake.gets().len();
    let p = polled(run(Why::AfterSend));
    assert!(matches!(p.stop, Stop::Held { .. }), "{p:?}");
    assert_eq!((p.requests, e.intake.gets().len()), (0, n), "nothing asked inside the hold");

    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE product_feedback_reply_fetch SET hold_until = 0", []).unwrap();
    }
    let used = replies::in_window(&fetch_state().recent, k2_core::product_feedback::now_ms()).len();
    assert_eq!(used, 3);
    for _ in used..replies::CAP_PER_HOUR {
        assert_eq!(polled(run(Why::AfterSend)).requests, 1);
    }
    let before = (e.intake.gets().len(), e.relay.requests().len());
    let p = polled(run(Why::AfterSend));
    assert_eq!((p.requests, p.stop.clone()), (0, Stop::Capped));
    assert_eq!((e.intake.gets().len(), e.relay.requests().len()), before, "the cap asks nothing and mints nothing");
}

/// A cursor the intake no longer reads (`400 bad_request`) starts over once;
/// `403 box_blocked` stops every fetch for a week and the replies route
/// says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_400_starts_over_and_a_blocked_server_stops_and_says_so() {
    let e = setup();
    sent_row("pf_0123456789012345678901", "owner", "person");
    e.answer(page("c1", false, vec![]));
    polled(run(Why::AfterSend));
    e.answer((400, json!({"code": "bad_request"}).to_string(), vec![]));
    e.answer(page("c2", false, vec![]));
    let p = polled(run(Why::AfterSend));
    assert_eq!((p.requests, p.stop.clone()), (2, Stop::Done));
    let gets = e.intake.gets();
    assert!(gets[gets.len() - 2].path.contains("since=c1"), "{:?}", gets[gets.len() - 2].path);
    assert!(!gets[gets.len() - 1].path.contains("since="), "from the start: {:?}", gets[gets.len() - 1].path);

    e.answer((403, json!({"code": "box_blocked"}).to_string(), vec![]));
    let p = polled(run(Why::AfterSend));
    assert!(matches!(p.stop, Stop::Blocked { .. }), "{p:?}");
    let now = k2_core::product_feedback::now_ms();
    assert!(fetch_state().hold_until >= now + replies::BLOCKED_HOLD_MS - 60_000);
    let n = (e.intake.gets().len(), e.relay.requests().len());
    let p = polled(run(Why::AfterSend));
    assert!(matches!(p.stop, Stop::Held { .. }), "{p:?}");
    assert_eq!((e.intake.gets().len(), e.relay.requests().len()), n, "nothing asked, no token");
    let v = replies_for(e.port, OWNER);
    assert_eq!((v["fetch"]["result"].clone(), v["fetch"]["blocked"].clone()), (json!("box_blocked"), json!(true)), "{v}");
    assert!(v["fetch"]["message"].as_str().unwrap_or("").contains("blocked"), "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn air_gap_and_sending_off_ask_nothing() {
    let e = setup();
    sent_row("pf_0123456789012345678901", "owner", "person");
    {
        let _gap = EnvVar::set("K2_AIRGAP", "1");
        assert_eq!(run(Why::AfterSend), Ran::Held("airgap"));
    }
    let (s, v) = call(e.port, "POST", &q("/cli/product-feedback/settings", OWNER), Some(json!({"enabled": false})));
    assert_eq!(s, 200, "{v}");
    assert_eq!(run(Why::AfterSend), Ran::Held("disabled"));
    assert_eq!(run(Why::OnDemand), Ran::Held("disabled"));
    assert!(e.intake.requests().is_empty() && e.relay.requests().is_empty());
}

// ── 2. who reads it, and who is told ─────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sender_and_the_owner_read_it_and_the_sender_is_told() {
    let e = setup();
    let port = e.port;
    let alice = login("fr-alice", None);
    let bob = login("fr-bob", None);
    let carol = login("fr-carol", Some(connect_users::Role::Admin));
    let olga = login("fr-olga", Some(connect_users::Role::Owner));
    let (ws, ws_path) = seed_workspace(&e.home, "fr-agent");
    let agent = passport(&ws);
    let other_agent = passport("fr-other-ws");

    sent_row("pf_alice00000000000000000", "login:fr-alice", "person");
    sent_row("pf_agent00000000000000000", &format!("agent:{ws}"), "agent");
    sent_row("pf_owner00000000000000000", "owner", "person");
    sent_row("pf_bobqt00000000000000000", "login:fr-bob", "person");
    e.answer(page(
        "c1",
        false,
        vec![
            staff("r-alice", "ticket-pf_alice00000000000000000", "pf_alice00000000000000000", "Alice: we see it.", "need_more_info"),
            status_ev("r-agent", "ticket-pf_agent00000000000000000", "pf_agent00000000000000000", "fixed", Some("0.46.21"), "2026-11-25T00:00:00Z"),
            staff("r-owner", "ticket-pf_owner00000000000000000", "pf_owner00000000000000000", "Owner: planned.", "planned"),
            // A received status alone says nothing new: kept, nobody told.
            status_ev("r-bob", "ticket-pf_bobqt00000000000000000", "pf_bobqt00000000000000000", "received", None, "2026-11-25T00:00:00Z"),
        ],
    ));
    let p = polled(run(Why::AfterSend));
    assert_eq!(p.new.len(), 4, "{p:?}");

    assert_eq!(reply_ids(&replies_for(port, OWNER)), ["r-agent", "r-alice", "r-bob", "r-owner"]);
    assert_eq!(reply_ids(&replies_for(port, &olga)), ["r-agent", "r-alice", "r-bob", "r-owner"], "an Owner login reads every one");
    assert_eq!(reply_ids(&replies_for(port, &alice)), ["r-alice"]);
    assert_eq!(reply_ids(&replies_for(port, &agent)), ["r-agent"]);
    for (who, tok) in [("an Admin", &carol), ("another agent", &other_agent)] {
        let v = replies_for(port, tok);
        assert_eq!((v["tickets"].clone(), v["unread"].clone()), (json!([]), json!(0)), "{who} reads nothing: {v}");
    }
    let (s, v) = call(port, "GET", &q("/cli/product-feedback/replies", "k2skn_0123456789abcdef0123456789abcdef"), None);
    assert_eq!((s, v["error"].clone()), (403, json!("product_feedback_wrong_credential")), "{v}");

    // The agent: one inbox note with the status and how to see it.
    let items = k2_core::inbox::list_root(&ws_path);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].title, format!("Your feedback to {}: Fixed in 0.46.21", k2_core::brand::PRODUCT_NAME));
    let note = k2_core::inbox::read_by_id(&ws_path, &items[0].id).expect("note");
    assert!(note.contains("send-feedback show pf_agent00000000000000000"), "{note}");
    assert!(note.contains("--follows ticket-pf_agent00000000000000000"), "a fixed report offers follows: {note}");
    // People: a notice assigned to the sender alone; the owner's own
    // report goes to the Owner logins; Bob's quiet status tells nobody.
    let n = notices();
    let company = k2_core::brand::COMPANY_NAME;
    assert_eq!(n.len(), 2, "{n:?}");
    assert!(n.iter().all(|(t, _)| *t == format!("{company} replied to your feedback")), "{n:?}");
    assert!(n.iter().any(|(_, who)| *who == ["fr-alice".to_string()]), "Alice's is hers alone: {n:?}");
    let owners = n.iter().find(|(_, who)| !who.contains(&"fr-alice".to_string())).expect("the owner's notice");
    assert!(owners.1.contains(&"fr-olga".to_string()), "the owner's report goes to the Owner logins: {n:?}");
    for other in ["fr-alice", "fr-bob", "fr-carol"] {
        assert!(!owners.1.contains(&other.to_string()), "{other} isn't told about the owner's report: {n:?}");
    }
    // Never twice.
    fetchloop::after_store(&[]);
    assert_eq!(k2_core::inbox::list_root(&ws_path).len(), 1);
    assert_eq!(notices().len(), 2);

    // Read marks: per side; nobody marks what they can't read.
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/replies/read", &bob), Some(json!({"replyIds": ["r-alice"]})));
    assert_eq!((s, v["marked"].clone()), (200, json!(0)), "{v}");
    assert_eq!(replies_for(port, &alice)["unread"], json!(1));
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/replies/read", &alice), Some(json!({"all": true})));
    assert_eq!((s, v["marked"].clone(), v["unread"].clone()), (200, json!(1), json!(0)), "{v}");
    assert_eq!(replies_for(port, OWNER)["unread"], json!(4), "Alice reading hers leaves it unread for the owner");
    let (s, v) = call(port, "GET", &q("/cli/product-feedback/replies/read", OWNER), None);
    assert_eq!(s, 405, "{v}");

    let (_, b) = call(port, "GET", "/boot-status", None);
    assert!(b["features"].as_array().unwrap().iter().any(|f| f == "product-feedback-replies-v1"), "{b}");
}

// ── 3. answering ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_goes_with_the_box_token_only_from_the_sender_or_the_owner() {
    let e = setup();
    let port = e.port;
    let alice = login("fa-alice", None);
    let bob = login("fa-bob", None);
    let carol = login("fa-carol", Some(connect_users::Role::Admin));
    let id = "pf_alice00000000000000000";
    let ticket = "ticket-pf_alice00000000000000000";
    sent_row(id, "login:fa-alice", "person");
    e.answer(page("c1", false, vec![staff("r-1", ticket, id, "Which version?", "need_more_info")]));
    polled(run(Why::AfterSend));

    // Bob can't see it at all; an Admin sees the row but may not answer.
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &bob), Some(json!({"id": id, "text": "me too"})));
    assert_eq!((s, v["error"].clone()), (404, json!("not_found")), "{v}");
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &carol), Some(json!({"id": id, "text": "me too"})));
    assert_eq!((s, v["error"].clone()), (403, json!("not_your_report")), "{v}");
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &alice), Some(json!({"id": id, "text": "   "})));
    assert_eq!((s, v["error"].clone()), (400, json!("text_required")), "{v}");
    let (s, v) = call(port, "GET", &q("/cli/product-feedback/reply", &alice), None);
    assert_eq!(s, 405, "POST-only: {v}");
    assert!(e.intake.answers().is_empty(), "nothing refused here went out");

    // Alice answers: the intake gets exactly the contract's fields.
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &alice), Some(json!({"id": id, "text": "0.46.20 on macOS"})));
    assert_eq!(s, 200, "{v}");
    let mid = v["messageId"].as_str().expect("messageId").to_string();
    assert!(replies::answers::is_message_id(&mid), "{mid}");
    assert_eq!(wait_answer(&mid), "sent");
    let posts = e.intake.answers();
    assert_eq!(posts.len(), 1);
    let p = &posts[0];
    assert_eq!(p.header("Idempotency-Key"), Some(mid.as_str()));
    assert!(p.header("Authorization").expect("auth").starts_with("K2-Box eyJ"), "the box token");
    assert_eq!(
        p.json(),
        json!({"messageId": mid, "ticketId": ticket, "clientId": id, "senderKind": "person", "text": "0.46.20 on macOS"})
    );
    assert!(!p.body.contains("fa-alice"), "who wrote it stays here: {}", p.body);
    let (_, v) = call(port, "GET", &q(&format!("/cli/product-feedback/show?id={id}"), &alice), None);
    let news = v["item"]["news"].as_array().expect("news");
    assert_eq!(news.iter().map(|n| n["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["reply", "answer"], "{v}");
    assert_eq!(news[1]["state"], json!("sent"), "{v}");

    // A NUL never leaves (the intake refuses it): it is taken out here.
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &alice), Some(json!({"id": id, "text": "and\u{0} on Linux"})));
    assert_eq!(s, 200, "{v}");
    let mid2 = v["messageId"].as_str().expect("messageId").to_string();
    assert_eq!(wait_answer(&mid2), "sent", "the intake took it, so it met its rules");
    assert_eq!(e.intake.answers().last().unwrap().json()["text"], json!("and on Linux"));

    // Closed: the answer is refused here, with the way to follow it.
    e.answer(page("c2", false, vec![status_ev("r-2", ticket, id, "fixed", Some("0.46.21"), "2026-11-26T00:00:00Z")]));
    polled(run(Why::AfterSend));
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", &alice), Some(json!({"id": id, "text": "thanks"})));
    assert_eq!((s, v["error"].clone()), (409, json!("ticket_closed")), "{v}");
    assert!(v["message"].as_str().unwrap().contains(&format!("--follows {ticket}")), "{v}");
    assert_eq!(e.intake.answers().len(), 2, "nothing more went out");
}

/// The bite: without a relay token (no proof of which server this is)
/// neither an answer nor a news fetch ever reaches the intake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_reaches_the_intake_without_proof() {
    let e = setup_with(relay_refusing());
    let port = e.port;
    let id = "pf_owner00000000000000000";
    sent_row(id, "owner", "person");
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", OWNER), Some(json!({"id": id, "text": "more detail"})));
    assert_eq!(s, 200, "{v}");
    let mid = v["messageId"].as_str().expect("messageId").to_string();
    assert_eq!(wait_answer(&mid), "queued", "it waits; it is never sent without a token");
    let a = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        replies::answers::get(&conn, &mid).unwrap().unwrap()
    };
    assert!(a.last_error.as_deref().unwrap_or("").starts_with("relay_refused"), "{a:?}");
    let p = polled(run(Why::AfterSend));
    assert!(matches!(p.stop, Stop::NoToken(_)), "{p:?}");
    assert!(e.intake.requests().is_empty(), "the intake saw nothing: {:?}", e.intake.requests());
    // No K2 Connect pairing at all: refused at once, nothing saved.
    seed_tunnel("");
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/reply", OWNER), Some(json!({"id": id, "text": "again"})));
    assert_eq!((s, v["error"].clone()), (409, json!("needs_connect")), "{v}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE product_feedback_answers SET next_attempt_at = 0", []).unwrap();
    }
    assert_eq!(tokio::task::block_in_place(fetchloop::send_answers_once), AnswersRan::Held("needs_connect"));
    assert!(e.intake.requests().is_empty());
}

// ── 4. "Still happening" ─────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follows_goes_to_the_intake_only_for_a_ticket_the_caller_may_read() {
    let e = setup();
    let port = e.port;
    let alice = login("fs-alice", None);
    let bob = login("fs-bob", None);
    sent_row("pf_alice00000000000000000", "login:fs-alice", "person");
    let ticket = "ticket-pf_alice00000000000000000";

    for (tok, t) in [(&bob, ticket), (&alice, "ticket-nobody"), (&alice, "bad ticket;x")] {
        let (s, v) = call(port, "POST", &q("/cli/product-feedback/send", tok), Some(json!({"text": "still broken", "follows": t})));
        assert_eq!((s, v["error"].clone()), (400, json!("bad_follows")), "{t}: {v}");
    }
    let n: i64 = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT COUNT(*) FROM product_feedback_outbox", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(n, 1, "nothing saved for a refused follows");

    let (s, v) = call(port, "POST", &q("/cli/product-feedback/send", &alice), Some(json!({"text": "still broken", "follows": ticket, "client": "desktop"})));
    assert_eq!(s, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    wait_sent(port, &alice, &id);
    let sub = e.intake.requests().into_iter().rev().find(|r| r.method == "POST" && r.path == "/v1/submissions").expect("a submission");
    assert_eq!(sub.header("Idempotency-Key"), Some(id.as_str()));
    assert_eq!(sub.json()["follows"], json!(ticket), "{}", sub.body);
    let (s, v) = call(port, "POST", &q("/cli/product-feedback/send", &alice), Some(json!({"text": "another"})));
    assert_eq!(s, 200, "{v}");
    let id2 = v["id"].as_str().unwrap().to_string();
    wait_sent(port, &alice, &id2);
    let sub = e.intake.requests().into_iter().rev().find(|r| r.method == "POST" && r.path == "/v1/submissions").expect("a submission");
    assert_eq!(sub.header("Idempotency-Key"), Some(id2.as_str()));
    assert!(sub.json().get("follows").is_none(), "{}", sub.body);
}
