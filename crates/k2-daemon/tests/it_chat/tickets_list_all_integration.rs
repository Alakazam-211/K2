//! prd-tickets-badge-orphans — `GET /cli/feedback/list-all` through the
//! REAL dispatcher (`k2_daemon::test_harness::start`).
//!
//!   1. A Member login reads it, and it returns a ticket whose workspace
//!      was removed with `linked: false` and a null workspace.
//!   2. An agent passport (scoped session token) is refused.
//!   3. A POST is 405 (the route is GET-only in `route_policy`).
//!   4. `list?all=1` without `project` is a 400 that points to `list-all`.
//!   5. `waiting-count` counts `waiting` + `needs_discussion`, and `me=1`
//!      scopes it to the calling login (feature `tickets-badge-me`).
//!
//! The app (skin) 404 lives in `publish_skin_gateway.rs`, next to the
//! `waiting-count` 404.
//!
//! ISOLATION: connect-user stores, `$HOME` and the in-memory DB are
//! process-wide, so every test serializes on `TEST_LOCK`. Assertions on
//! the shared DB check membership by id, never a row count.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_core::session::SessionId;
use k2_daemon::session_token::{self, HookPrincipal};
use k2_daemon::test_harness;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

const OWNER_TOKEN: &str = "owner-token-tickets-list-all";

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");
    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(resp) = try_parse(&raw) {
            return resp;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break
            }
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    try_parse(&raw).unwrap_or_else(|| {
        panic!("incomplete response: {:?}", String::from_utf8_lossy(&raw))
    })
}

fn try_parse(raw: &[u8]) -> Option<Resp> {
    let text = String::from_utf8_lossy(raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let status = headers
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())?;
    let content_len = headers.lines().find_map(|l| {
        l.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    })?;
    if body.len() < content_len {
        return None;
    }
    Some(Resp { status, body: body.to_string() })
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {body:?}"))
}

fn with_temp_home<F: FnOnce()>(f: F) {
    let prev = std::env::var_os("HOME");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let tmp = std::env::temp_dir().join(format!("k2-tickets-list-all-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&tmp).expect("create temp HOME");
    std::env::set_var("HOME", &tmp);
    let _ = k2_core::db::init_for_tests();

    f();

    match prev {
        Some(p) => std::env::set_var("HOME", p),
        None => std::env::remove_var("HOME"),
    }
    k2_core::test_env::remove_test_dir(&tmp);
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// A ticket on a workspace that is then removed (its `projects` row is
/// deleted, as `remove_workspace_db_only` does). Returns the ticket id.
fn seed_unlinked_ticket(title: &str) -> String {
    let uid = uuid::Uuid::new_v4();
    let project_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![project_id, format!("gone-{uid}"), format!("/tmp/tb-gone-{uid}")],
        )
        .expect("insert project");
    }
    let item = k2_core::feedback::create(k2_core::feedback::NewFeedback {
        project_id: project_id.clone(),
        agent_name: "scout".to_string(),
        title: title.to_string(),
        ..Default::default()
    })
    .expect("create ticket");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![project_id])
        .expect("delete project");
    item.id
}

fn items(body: &str) -> Vec<serde_json::Value> {
    let v = json(body);
    assert_eq!(v["ok"], serde_json::json!(true), "{body}");
    v["items"].as_array().expect("items array").clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_reads_list_all_with_the_unlinked_ticket() {
    let _g = lock();
    with_temp_home(|| {
        let id = seed_unlinked_ticket("Approve PR");
        connect_users::add_user("tla_member", "password123").expect("add_user");
        let member = connect_users::create_session("tla_member");
        assert_eq!(connect_users::role_for_user("tla_member"), Some(Role::Member));
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        for (who, tok) in [("owner", OWNER_TOKEN), ("member", member.as_str())] {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?token={tok}"), None);
            assert_eq!(r.status, 200, "{who} list-all; body={}", r.body);
            let row = items(&r.body)
                .into_iter()
                .find(|row| row["id"] == id.as_str())
                .unwrap_or_else(|| panic!("{who}: list-all must contain {id}: {}", r.body));
            assert_eq!(row["linked"], serde_json::json!(false), "{row}");
            assert_eq!(row["projectName"], serde_json::Value::Null, "{row}");
            assert_eq!(row["projectPath"], serde_json::Value::Null, "{row}");
            assert_eq!(row["title"], serde_json::json!("Approve PR"), "{row}");
            assert_eq!(row["agentName"], serde_json::json!("scout"), "{row}");
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_passport_is_refused_list_all() {
    let _g = lock();
    with_temp_home(|| {
        let id = seed_unlinked_ticket("Deploy?");
        let sid = SessionId::new();
        let principal = HookPrincipal {
            workspace_uuid: "ws-tickets-list-all".to_string(),
            agent_address: "agent-tickets-list-all".to_string(),
        };
        let passport = session_token::mint_session_token(
            &sid,
            "pane-1",
            principal,
            session_token::CredMode::ApiKey,
            session_token::Provider::Anthropic,
        );
        assert!(session_token::validate_hook(&passport).is_some(), "passport validates");
        assert!(!session_token::is_agent_verb("/cli/feedback/list-all"));
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        for q in ["", "me=1&", "me=1&all=1&"] {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?{q}token={passport}"), None);
            assert_eq!(r.status, 403, "agent passport must be refused ({q}); body={}", r.body);
            assert!(!r.body.contains(&id), "refusal must not leak tickets: {}", r.body);
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_list_all_is_405_and_list_all_flag_without_project_is_400() {
    let _g = lock();
    with_temp_home(|| {
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        let r = http(d.port, "POST", &format!("/cli/feedback/list-all?token={OWNER_TOKEN}"), Some("{}"));
        assert_eq!(r.status, 405, "POST list-all; body={}", r.body);

        let r = http(d.port, "GET", &format!("/cli/feedback/list?all=1&token={OWNER_TOKEN}"), None);
        assert_eq!(r.status, 400, "list?all=1 without project; body={}", r.body);
        let v = json(&r.body);
        assert_eq!(
            v["error"]["hint"],
            serde_json::json!("all=1 requires project=; use /cli/feedback/list-all"),
            "{}",
            r.body
        );
    });
}

/// A ticket on a workspace that stays registered, set to `status` and
/// assigned to `assignees`. Returns the ticket id.
fn seed_linked_ticket(title: &str, status: &str, assignees: &[&str]) -> String {
    let uid = uuid::Uuid::new_v4();
    let project_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![project_id, format!("live-{uid}"), format!("/tmp/tb-live-{uid}")],
        )
        .expect("insert project");
    }
    let item = k2_core::feedback::create(k2_core::feedback::NewFeedback {
        project_id,
        agent_name: "scout".to_string(),
        title: title.to_string(),
        ..Default::default()
    })
    .expect("create ticket");
    if status != "waiting" {
        k2_core::feedback::set_status(&item.id, status).expect("set status");
    }
    if !assignees.is_empty() {
        let names: Vec<String> = assignees.iter().map(|s| s.to_string()).collect();
        k2_core::feedback::set_assignees(&item.id, &names).expect("assign");
    }
    item.id
}

/// The badge counts `waiting` + `needs_discussion`; `me=1` scopes it to
/// the calling login: the owner token is `owner` + the owner's display
/// name, a Connect-user session is its username. Answered tickets and
/// other people's tickets never count. Deltas, not totals: the DB is
/// process-wide (every test here holds `TEST_LOCK`, so the delta is ours).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_count_counts_needs_discussion_and_me_scopes_to_the_login() {
    let _g = lock();
    with_temp_home(|| {
        k2_core::app_settings::update(serde_json::json!({ "ownerDisplayName": "Rosita Test" }))
            .expect("set owner display name");
        connect_users::add_user("tlb_member", "password123").expect("add_user");
        let member = connect_users::create_session("tlb_member");
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        let read = |q: &str, tok: &str, scope: &str| -> i64 {
            let r = http(d.port, "GET", &format!("/cli/feedback/waiting-count?{q}token={tok}"), None);
            assert_eq!(r.status, 200, "waiting-count {q}; body={}", r.body);
            let v = json(&r.body);
            assert_eq!(v["scope"], serde_json::json!(scope), "{}", r.body);
            v["count"].as_i64().unwrap_or_else(|| panic!("count must be a number: {}", r.body))
        };
        let host_before = read("", OWNER_TOKEN, "host");
        let owner_before = read("me=1&", OWNER_TOKEN, "me");
        let member_before = read("me=1&", member.as_str(), "me");

        seed_linked_ticket("owner waiting", "waiting", &["owner"]);
        seed_linked_ticket("owner by display name", "needs_discussion", &["ROSITA TEST"]);
        seed_linked_ticket("owner answered", "answered", &["owner"]);
        seed_linked_ticket("owner resolved", "resolved", &["owner"]);
        seed_linked_ticket("member talk", "needs_discussion", &["tlb_member"]);
        seed_linked_ticket("nobody's", "waiting", &[]);

        assert_eq!(read("", OWNER_TOKEN, "host") - host_before, 4, "host-wide: 2 waiting + 2 needs_discussion");
        assert_eq!(read("", member.as_str(), "host") - host_before, 4, "host-wide is the same for a member");
        assert_eq!(read("me=1&", OWNER_TOKEN, "me") - owner_before, 2, "owner: owner + display name");
        assert_eq!(read("me=1&", member.as_str(), "me") - member_before, 1, "member: their own ticket only");
    });
}

/// 0.46.0 smoke: a ticket assigned to `zoe`, the
/// Connect login the owner linked as "This is me (owner)", must be "Waiting on
/// me" for the owner token. Unlinked, the owner counts only `owner`
/// assignments. Linked, the owner token AND the `zoe` session count it,
/// and whoami's `ticketMe` (the board's "me") carries the same names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_linked_account_tickets_are_waiting_on_the_owner() {
    let _g = lock();
    with_temp_home(|| {
        // The in-memory DB is process-wide, and an earlier test in this
        // file leaves waiting tickets assigned to the wire `owner`. Linking
        // makes tlbzoe count `owner` tickets too, so those leftovers
        // used to land in its delta whenever that test ran first (the
        // order-dependent flake). Start from an empty ticket table (we hold
        // TEST_LOCK; comments and briefs cascade) so the counts below are
        // exactly the tickets this test seeds.
        k2_core::db::shared().lock().execute("DELETE FROM feedback", []).expect("clear tickets");
        k2_core::app_settings::update(serde_json::json!({ "ownerDisplayName": "Rosita Link" }))
            .expect("set owner display name");
        connect_users::add_user("tlbzoe", "password123").expect("add_user");
        // 0.46.20: only an Owner or Admin login counts as the owner's own.
        connect_users::set_role("tlbzoe", connect_users::Role::Admin).expect("admin");
        let linked = connect_users::create_session("tlbzoe");
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        let read = |tok: &str| -> i64 {
            let r = http(d.port, "GET", &format!("/cli/feedback/waiting-count?me=1&token={tok}"), None);
            assert_eq!(r.status, 200, "waiting-count; body={}", r.body);
            let v = json(&r.body);
            assert_eq!(v["scope"], serde_json::json!("me"), "{}", r.body);
            v["count"].as_i64().unwrap_or_else(|| panic!("count must be a number: {}", r.body))
        };
        let ticket_me = |tok: &str| -> serde_json::Value {
            let r = http(d.port, "GET", &format!("/cli/auth/whoami?token={tok}"), None);
            assert_eq!(r.status, 200, "whoami; body={}", r.body);
            json(&r.body)["ticketMe"].clone()
        };

        // Unlinked: the owner is `owner` + display name; zoe is zoe.
        assert_eq!(ticket_me(OWNER_TOKEN), serde_json::json!(["owner", "rosita link"]));
        assert_eq!(ticket_me(linked.as_str()), serde_json::json!(["tlbzoe"]));
        let owner_before = read(OWNER_TOKEN);
        let linked_before = read(linked.as_str());
        seed_linked_ticket("assigned to the linked login", "waiting", &["TLBzoe "]);
        seed_linked_ticket("assigned to owner", "needs_discussion", &["owner"]);
        // A legacy ticket assigned by the old owner display name.
        seed_linked_ticket("assigned by the old display name", "waiting", &["Rosita Link"]);
        assert_eq!(read(OWNER_TOKEN) - owner_before, 2, "unlinked owner: the `owner` + legacy display-name tickets");
        assert_eq!(read(linked.as_str()) - linked_before, 1, "unlinked zoe: only their own ticket");

        // Link zoe as the owner (Settings → People → "This is me (owner)").
        let r = http(
            d.port,
            "POST",
            &format!("/cli/owner/accounts?token={OWNER_TOKEN}"),
            Some(r#"{"accounts":["tlbzoe"]}"#),
        );
        assert_eq!(r.status, 200, "link owner account; body={}", r.body);

        let both = serde_json::json!(["owner", "rosita link", "tlbzoe"]);
        assert_eq!(ticket_me(OWNER_TOKEN), both, "owner token: owner + display + linked");
        assert_eq!(ticket_me(linked.as_str()), both, "linked login: the same person");
        assert_eq!(read(OWNER_TOKEN) - owner_before, 3, "linked owner: all three tickets");
        assert_eq!(
            read(linked.as_str()) - linked_before,
            3,
            "linked login: all three, including the legacy display-name ticket"
        );
        // With the table cleared at the start, the absolute counts are the
        // seeded tickets exactly (no leftovers from other tests).
        assert_eq!((owner_before, linked_before), (0, 0));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_passport_is_refused_waiting_count() {
    let _g = lock();
    with_temp_home(|| {
        let principal = HookPrincipal {
            workspace_uuid: "ws-tickets-badge".to_string(),
            agent_address: "agent-tickets-badge".to_string(),
        };
        let passport = session_token::mint_session_token(
            &SessionId::new(),
            "pane-1",
            principal,
            session_token::CredMode::ApiKey,
            session_token::Provider::Anthropic,
        );
        assert!(!session_token::is_agent_verb("/cli/feedback/waiting-count"));
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        for q in ["", "me=1&"] {
            let r = http(d.port, "GET", &format!("/cli/feedback/waiting-count?{q}token={passport}"), None);
            assert_eq!(r.status, 403, "agent passport must be refused ({q}); body={}", r.body);
        }
        let r = http(d.port, "GET", "/cli/feedback/waiting-count?me=1", None);
        assert_eq!(r.status, 403, "no token must be refused; body={}", r.body);
    });
}

// ── list-all?me=1 (feature tickets-list-me, Home Tickets across servers) ──

fn ids_of(body: &str, scope: &str) -> Vec<String> {
    let v = json(body);
    assert_eq!(v["ok"], serde_json::json!(true), "{body}");
    assert_eq!(v["scope"], serde_json::json!(scope), "{body}");
    v["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|i| i["id"].as_str().expect("id string").to_string())
        .collect()
}

/// T3: `me` comes from the token. Each login gets only the tickets
/// assigned to one of ITS names; a name sent in the request (any spelling
/// a client might try) is never read. Answered tickets stay in (the
/// agent's turn); resolved ones need `all=1`. A ticket assigned to nobody
/// is no one's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_all_me_takes_the_names_from_the_token_only() {
    let _g = lock();
    with_temp_home(|| {
        k2_core::db::shared().lock().execute("DELETE FROM feedback", []).expect("clear tickets");
        k2_core::app_settings::update(serde_json::json!({ "ownerDisplayName": "Owner Shown" }))
            .expect("set owner display name");
        connect_users::add_user("tlm_member", "password123").expect("add_user");
        connect_users::add_user("tlm_other", "password123").expect("add_user");
        let member = connect_users::create_session("tlm_member");
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        let owner_waiting = seed_linked_ticket("owner waiting", "waiting", &["owner"]);
        let owner_by_name = seed_linked_ticket("owner by display name", "needs_discussion", &[" OWNER SHOWN "]);
        let owner_answered = seed_linked_ticket("owner answered", "answered", &["owner"]);
        let owner_resolved = seed_linked_ticket("owner resolved", "resolved", &["owner"]);
        let member_t = seed_linked_ticket("member talk", "needs_discussion", &["TLM_Member"]);
        let shared = seed_linked_ticket("both", "waiting", &["owner", "tlm_member"]);
        let other = seed_linked_ticket("someone else's", "waiting", &["tlm_other"]);
        let nobody = seed_linked_ticket("nobody's", "waiting", &[]);

        let get = |q: &str, tok: &str| -> Resp {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?{q}token={tok}"), None);
            assert_eq!(r.status, 200, "list-all {q}; body={}", r.body);
            r
        };
        let sorted = |mut v: Vec<String>| -> Vec<String> {
            v.sort();
            v
        };

        let owner = sorted(ids_of(&get("me=1&", OWNER_TOKEN).body, "me"));
        let want_owner = sorted(vec![
            owner_waiting.clone(),
            owner_by_name.clone(),
            owner_answered.clone(),
            shared.clone(),
        ]);
        assert_eq!(owner, want_owner, "owner token: owner + display name, open statuses");

        let owner_all = sorted(ids_of(&get("me=1&all=1&", OWNER_TOKEN).body, "me"));
        let mut want_all = want_owner.clone();
        want_all.push(owner_resolved.clone());
        assert_eq!(owner_all, sorted(want_all), "all=1 adds the resolved one, still only the owner's");

        let mine = sorted(ids_of(&get("me=1&", member.as_str()).body, "me"));
        let want_member = sorted(vec![member_t.clone(), shared.clone()]);
        assert_eq!(mine, want_member, "member: their own tickets only");

        // Names in the request are ignored: every key a client might send.
        for forged in [
            "me_names=owner&",
            "names=owner,tlm_other&",
            "assignee=owner&",
            "assignees=owner&",
            "username=owner&",
            "user=tlm_other&",
            "ticketMe=owner&",
        ] {
            let q = format!("me=1&{forged}");
            let got = sorted(ids_of(&get(&q, member.as_str()).body, "me"));
            assert_eq!(got, want_member, "member with {forged}: still only the member's");
        }

        // Without me=1 the host list is unchanged (no scope key, everything).
        let host = json(&get("", member.as_str()).body);
        assert_eq!(host["scope"], serde_json::Value::Null, "no me=1, no scope: {host}");
        let host_ids: Vec<&str> = host["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|i| i["id"].as_str().expect("id"))
            .collect();
        for id in [&owner_waiting, &member_t, &other, &nobody] {
            assert!(host_ids.contains(&id.as_str()), "host list has {id}: {host}");
        }
        for (who, list) in [("owner", &owner), ("member", &mine)] {
            assert!(!list.contains(&nobody), "{who}: an unassigned ticket is no one's");
            assert!(!list.contains(&other), "{who}: someone else's ticket");
        }
    });
}

/// T3 (linked) and T4: an unlinked Admin login is not the owner, so
/// `owner` tickets are not its; once linked they are. K2's own notices
/// stay out of a Member login's `me=1` list even with its name on one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_all_me_follows_owner_links_and_keeps_notices_from_members() {
    let _g = lock();
    with_temp_home(|| {
        k2_core::db::shared().lock().execute("DELETE FROM feedback", []).expect("clear tickets");
        connect_users::add_user("tlm_admin", "password123").expect("add_user");
        connect_users::set_role("tlm_admin", Role::Admin).expect("admin");
        connect_users::add_user("tlm_mem2", "password123").expect("add_user");
        let admin = connect_users::create_session("tlm_admin");
        let member = connect_users::create_session("tlm_mem2");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let list = |tok: &str| -> Vec<String> {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?me=1&token={tok}"), None);
            assert_eq!(r.status, 200, "list-all me=1; body={}", r.body);
            ids_of(&r.body, "me")
        };

        let owner_t = seed_linked_ticket("owner's", "waiting", &["owner"]);
        assert!(!list(admin.as_str()).contains(&owner_t), "unlinked Admin login is not the owner");

        let r = http(
            d.port,
            "POST",
            &format!("/cli/owner/accounts?token={OWNER_TOKEN}"),
            Some(r#"{"accounts":["tlm_admin"]}"#),
        );
        assert_eq!(r.status, 200, "link owner account; body={}", r.body);
        assert!(list(admin.as_str()).contains(&owner_t), "linked login: the owner's tickets are its");

        // A notice (the audit sentinel's ticket) with the Member's name on it.
        let notice = k2_core::feedback::create(k2_core::feedback::NewFeedback {
            project_id: k2_core::db::AUDIT_SENTINEL_IDS[0].to_string(),
            agent_name: "k2-disk".to_string(),
            title: "Disk nearly full".to_string(),
            ..Default::default()
        })
        .expect("create notice");
        k2_core::feedback::set_assignees(&notice.id, &["tlm_mem2".to_string(), "tlm_admin".to_string()])
            .expect("assign notice");
        assert!(!list(member.as_str()).contains(&notice.id), "a Member never sees K2's notices");
        assert!(list(admin.as_str()).contains(&notice.id), "an Admin login does");
    });
}

/// `me=1` with no usable token is refused like the plain list, never
/// answered with a list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_all_me_without_a_token_is_refused() {
    let _g = lock();
    with_temp_home(|| {
        let id = seed_linked_ticket("someone's", "waiting", &["owner"]);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        for q in ["me=1", "me=1&token=not-a-session"] {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?{q}"), None);
            assert_eq!(r.status, 403, "{q}; body={}", r.body);
            assert!(!r.body.contains(&id), "refusal must not leak tickets: {}", r.body);
        }
    });
}

/// Pinned (Kessel Steward S5): a Member login whose username is the same
/// string as the owner's old display name. Legacy tickets assigned to the
/// owner BY THAT DISPLAY NAME carry a plain name, so both the owner token and
/// that Member match them in `me=1` (as the waiting-count badge already
/// does); tickets assigned to `owner` stay the owner's only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_all_me_a_member_named_like_the_owner_display_name() {
    let _g = lock();
    with_temp_home(|| {
        k2_core::db::shared().lock().execute("DELETE FROM feedback", []).expect("clear tickets");
        k2_core::app_settings::update(serde_json::json!({ "ownerDisplayName": "tlmsame" }))
            .expect("set owner display name");
        connect_users::add_user("tlmsame", "password123").expect("add_user");
        let member = connect_users::create_session("tlmsame");
        assert_eq!(connect_users::role_for_user("tlmsame"), Some(Role::Member));
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let list = |tok: &str| -> Vec<String> {
            let r = http(d.port, "GET", &format!("/cli/feedback/list-all?me=1&token={tok}"), None);
            assert_eq!(r.status, 200, "list-all me=1; body={}", r.body);
            let mut v = ids_of(&r.body, "me");
            v.sort();
            v
        };
        let by_name = seed_linked_ticket("assigned by the shared name", "waiting", &["TLMsame"]);
        let owners = seed_linked_ticket("assigned to owner", "waiting", &["owner"]);
        // The shared name is the Member's username, so it is theirs alone:
        // the owner's display name stops matching once a login has it.
        assert_eq!(list(OWNER_TOKEN), vec![owners.clone()], "owner: `owner` only, the shared name is the Member's");
        assert_eq!(list(member.as_str()), vec![by_name.clone()], "member: its username only, never `owner`");
        // With no login of that name, an old ticket assigned to the display
        // name is still the owner's.
        connect_users::remove_user("tlmsame").expect("remove_user");
        let mut both = vec![by_name, owners];
        both.sort();
        // (the removed login's session is gone; only the owner reads now)
        let mut got = list(OWNER_TOKEN);
        got.sort();
        assert_eq!(got, both, "owner: `owner` + its display name when no login has it");
    });
}
