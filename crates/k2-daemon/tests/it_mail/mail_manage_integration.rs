//! Workspace hosted-mail manage toggle — TCP dispatcher gates (M10 / M24).
//!
//! Template: `skin_agents_can_manage_skin_toggle_gates_mutations`.
//! Auth tests run on Mac (no skip-if-linux). Enable may 409 `unsupported`.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

const OWNER_TOKEN: &str = "owner-token-deadbeef-mail-manage";

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .expect("set read timeout");
    // The daemon keeps HTTP/1.1 connections alive (0.39.7, routes/http.rs).
    // This reader reads to EOF, so ask the server to close; without it
    // every request sat out the full read timeout (a ~15 min suite).
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");

    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // With Connection: close a timeout means the daemon hung — fail
            // loudly instead of parsing whatever arrived.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!(
                    "{method} {path_and_query}: no EOF within 15s; got {:?}",
                    String::from_utf8_lossy(&raw)
                )
            }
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
    let text = String::from_utf8_lossy(&raw);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("could not parse status from response: {text:?}"));
    let body = match text.split_once("\r\n\r\n") {
        Some((_h, b)) => b.to_string(),
        None => String::new(),
    };
    Resp { status, body }
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

fn with_temp_home<F: FnOnce()>(f: F) {
    let prev = std::env::var_os("HOME");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!(
        "k2-mail-manage-it-{}-{}",
        std::process::id(),
        nanos
    ));
    std::fs::create_dir_all(&tmp).expect("create temp HOME");
    std::env::set_var("HOME", &tmp);
    f();
    match prev {
        Some(p) => std::env::set_var("HOME", p),
        None => std::env::remove_var("HOME"),
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {body:?}"))
}

fn login(port: u16, username: &str, password: &str) -> String {
    let r = http(
        port,
        "POST",
        "/cli/auth/login",
        Some(&format!(
            r#"{{"username":"{username}","password":"{password}"}}"#
        )),
    );
    assert_eq!(r.status, 200, "login must succeed; body={}", r.body);
    json(&r.body)["token"]
        .as_str()
        .expect("login token")
        .to_string()
}

fn provision_role(port: u16, username: &str, password: &str, role: &str) -> String {
    let r = http(
        port,
        "POST",
        &format!("/cli/users/add?token={OWNER_TOKEN}"),
        Some(&format!(
            r#"{{"username":"{username}","password":"{password}","mustChangePassword":false}}"#
        )),
    );
    assert_eq!(r.status, 200, "users/add({username}); {}", r.body);
    if role != "member" {
        let r = http(
            port,
            "POST",
            &format!("/cli/users/set-role?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"{username}","role":"{role}"}}"#)),
        );
        assert_eq!(r.status, 200, "set-role; {}", r.body);
    }
    login(port, username, password)
}

fn seed_ws(handle: &str) -> (String, String) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let path = format!("/tmp/mail-manage-{handle}-{id}");
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, path],
    )
    .expect("seed project");
    (id, path)
}

fn mint_scoped_hook_for(workspace_uuid: &str) -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal {
            workspace_uuid: workspace_uuid.to_string(),
            agent_address: "mail-it-agent".to_string(),
        },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

/// The owner's toggle. Turning it on takes the owner's confirm (the vault's
/// `agent-access-on`, bound to `<workspace id>:mail_manage`; `project` is
/// the workspace id here).
fn set_mail_manage(port: u16, project: &str, enable: i64) -> Resp {
    let confirm = if enable == 1 {
        if k2_daemon::vault::get().is_err() {
            k2_daemon::vault::boot(&k2_core::paths::k2_home());
        }
        let t = k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(&format!("{project}:mail_manage")), "owner", "local-auth");
        format!(r#","confirmToken":"{t}""#)
    } else {
        String::new()
    };
    http(
        port,
        "POST",
        &format!("/cli/mail-manage?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"project":"{project}","enable":{enable}{confirm}}}"#)),
    )
}

fn assert_owner_only(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    assert!(
        r.body.contains("owner_only"),
        "{label} must teach owner_only: {}",
        r.body
    );
    assert!(
        !r.body.contains("Invalid or missing auth token"),
        "{label} must not look like a broken passport: {}",
        r.body
    );
}

/// A Connect LOGIN below the route's floor is refused by the route policy
/// table with `role_required` (prd-remove-viewer-role-v1.md RV11) — not the
/// classic invalid-token text and not the agent `owner_only` teaching.
fn assert_login_role_refused(r: &Resp, label: &str, required: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("{label}: body is not JSON ({e}): {}", r.body));
    assert_eq!(v["error"], "role_required", "{label}: {}", r.body);
    assert_eq!(v["required"], required, "{label}: {}", r.body);
    assert!(!r.body.contains("owner_only"), "{label} must not be owner_only: {}", r.body);
}

fn assert_classic_forbidden(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    assert!(
        r.body.contains("Invalid or missing auth token"),
        "{label} must stay classic forbidden: {}",
        r.body
    );
    assert!(
        !r.body.contains("owner_only"),
        "{label} must not be owner_only: {}",
        r.body
    );
}

/// 0.45.0: an IT agent (mail-manage on) tried to loosen the rules on its
/// OWN sends — its own mailbox's secret, its own queued send, its own
/// agentSend/always-BCC. The gate let it through; the handler refuses
/// with the owner-only self-elevation hint.
fn assert_self_elevation(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    let v = json(&r.body);
    assert_eq!(v["error"]["code"], "owner_only", "{label}: {}", r.body);
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("can't loosen mail rules on its own sends"),
        "{label}: {}",
        r.body
    );
    assert!(!r.body.contains("\"secret\""), "{label}: {}", r.body);
    assert!(!r.body.contains("\"password\""), "{label}: {}", r.body);
}

fn assert_not_owner_only(r: &Resp, label: &str) {
    assert!(
        !r.body.contains("owner_only"),
        "{label} must not be owner_only: {}",
        r.body
    );
    assert_ne!(r.status, 403, "{label} must not 403; {}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_manage_toggle_gates_m5_not_m6() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let a_handle = format!("maila{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let b_handle = format!("mailb{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (a_id, a_path) = seed_ws(&a_handle);
        let (b_id, _b_path) = seed_ws(&b_handle);

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let col: i64 = conn
                .query_row(
                    "SELECT mail_manage_enabled FROM projects WHERE id = ?1",
                    params![a_id],
                    |r| r.get(0),
                )
                .expect("column on k2so.db projects");
            assert_eq!(col, 0, "existing projects row must default 0");
        }

        let hook_a = mint_scoped_hook_for(&a_id);
        let hook_b = mint_scoped_hook_for(&b_id);

        let status_open = http(
            port,
            "GET",
            &format!("/cli/mail/status?token={hook_a}"),
            None,
        );
        assert_eq!(
            status_open.status, 200,
            "status stays agent-open toggle-off; {}",
            status_open.body
        );
        let config_open = http(
            port,
            "GET",
            &format!("/cli/mail/config?token={hook_a}"),
            None,
        );
        assert_eq!(
            config_open.status, 200,
            "GET config stays agent-open toggle-off; {}",
            config_open.body
        );

        let disable_off = http(
            port,
            "POST",
            &format!("/cli/mail/server/disable?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&disable_off, "default OFF agent disable");
        let renew_off = http(
            port,
            "POST",
            &format!("/cli/mail/cert/renew?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&renew_off, "default OFF agent cert renew");
        let rotate_off = http(
            port,
            "POST",
            &format!("/cli/mail/server/rotate-admin?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&rotate_off, "default OFF agent rotate-admin");
        let catchall_off = http(
            port,
            "GET",
            &format!("/cli/mail/catchall?token={hook_a}"),
            None,
        );
        assert_owner_only(&catchall_off, "default OFF agent catchall");
        let alias_off = http(
            port,
            "POST",
            &format!("/cli/mail/alias?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&alias_off, "default OFF agent alias");
        let forward_off = http(
            port,
            "POST",
            &format!("/cli/mail/forward?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&forward_off, "default OFF agent forward");
        let dkim_off = http(
            port,
            "GET",
            &format!("/cli/mail/dkim?token={hook_a}"),
            None,
        );
        assert_owner_only(&dkim_off, "default OFF agent dkim show");
        assert!(
            dkim_off
                .body
                .contains("Let this agent manage hosted mail"),
            "flag-off dkim names Settings: {}",
            dkim_off.body
        );
        let dmarc_off = http(
            port,
            "POST",
            &format!("/cli/mail/dmarc/report-to?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&dmarc_off, "default OFF agent dmarc report-to");
        let ptr_off = http(
            port,
            "GET",
            &format!("/cli/mail/ptr?token={hook_a}"),
            None,
        );
        assert_owner_only(&ptr_off, "default OFF agent ptr show");
        assert!(
            ptr_off
                .body
                .contains("Let this agent manage hosted mail"),
            "flag-off ptr names Settings: {}",
            ptr_off.body
        );
        let ptr_set_get = http(
            port,
            "GET",
            &format!("/cli/mail/ptr/set?token={hook_a}"),
            None,
        );
        // Flag OFF still hits the manage gate before method; when flag ON
        // (below) GET set is 405. Here owner_only is also acceptable.
        assert!(
            ptr_set_get.status == 403 || ptr_set_get.status == 405,
            "GET ptr/set without manage: {}",
            ptr_set_get.body
        );
        assert!(
            disable_off
                .body
                .contains("Let this agent manage hosted mail"),
            "manage OFF hint must name the Settings row: {}",
            disable_off.body
        );

        let list_off = http(
            port,
            "GET",
            &format!("/cli/mail/domain/list?token={hook_a}"),
            None,
        );
        assert_owner_only(&list_off, "default OFF agent domain list");

        let missing = http(port, "POST", "/cli/mail/server/disable", Some("{}"));
        assert_classic_forbidden(&missing, "missing token disable");
        let garbage = http(
            port,
            "POST",
            "/cli/mail/server/disable?token=not-a-real-passport",
            Some("{}"),
        );
        assert_classic_forbidden(&garbage, "garbage token disable");

        let get_toggle = http(port, "GET", "/cli/mail-manage", None);
        assert_eq!(
            get_toggle.status, 405,
            "GET toggle writer 405; {}",
            get_toggle.body
        );

        let agent_toggle = http(
            port,
            "POST",
            &format!("/cli/mail-manage?token={hook_a}"),
            Some(&format!(r#"{{"project":"{a_id}","enable":1}}"#)),
        );
        assert_owner_only(&agent_toggle, "agent cannot flip the toggle");
        assert!(
            !agent_toggle
                .body
                .contains("Let this agent manage hosted mail"),
            "writer self-grant must not promise the agent can flip: {}",
            agent_toggle.body
        );

        let member = provision_role(port, "mailmember", "hunter2-strong-9", "member");
        let member_toggle = http(
            port,
            "POST",
            &format!("/cli/mail-manage?token={member}"),
            Some(&format!(r#"{{"project":"{a_id}","enable":1}}"#)),
        );
        assert_login_role_refused(&member_toggle, "Connect member toggle", "admin");
        let member_disable = http(
            port,
            "POST",
            &format!("/cli/mail/server/disable?token={member}"),
            Some("{}"),
        );
        assert_login_role_refused(&member_disable, "Connect member cannot drive M5", "admin");

        let admin = provision_role(port, "mailadmin", "hunter2-strong-9", "admin");
        let admin_disable_off = http(
            port,
            "POST",
            &format!("/cli/mail/server/disable?token={admin}"),
            Some("{}"),
        );
        assert_not_owner_only(&admin_disable_off, "Admin drives M5 with flag off");

        let ws_set = http(
            port,
            "POST",
            &format!("/cli/workspace/set?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"project":"{a_id}","fields":{{"mail_manage_enabled":1}}}}"#
            )),
        );
        assert_eq!(
            ws_set.status, 400,
            "workspace/set unknown field; {}",
            ws_set.body
        );
        {
            let db = k2_core::db::shared();
            let col: i64 = db
                .lock()
                .query_row(
                    "SELECT mail_manage_enabled FROM projects WHERE id = ?1",
                    params![a_id],
                    |r| r.get(0),
                )
                .expect("column");
            assert_eq!(col, 0, "workspace/set must not write the column");
        }

        let on = set_mail_manage(port, &a_id, 1);
        assert_eq!(on.status, 200, "owner enable; {}", on.body);
        let on_v = json(&on.body);
        assert_eq!(on_v["mailManageEnabled"], true, "{}", on.body);

        let disable_on = http(
            port,
            "POST",
            &format!("/cli/mail/server/disable?token={hook_a}"),
            Some("{}"),
        );
        assert_not_owner_only(&disable_on, "flag ON agent disable");

        let enable_on = http(
            port,
            "POST",
            &format!("/cli/mail/server/enable?token={hook_a}"),
            Some(r#"{"hostname":"mail.example.test"}"#),
        );
        assert_not_owner_only(&enable_on, "flag ON agent enable");
        if !cfg!(target_os = "linux") {
            assert_eq!(enable_on.status, 409, "Mac enable 409; {}", enable_on.body);
            assert!(
                json(&enable_on.body)["error"]["code"] == "unsupported"
                    || enable_on.body.contains("unsupported"),
                "Mac enable is unsupported not owner_only: {}",
                enable_on.body
            );
        }

        let list_on = http(
            port,
            "GET",
            &format!("/cli/mail/domain/list?token={hook_a}"),
            None,
        );
        assert_not_owner_only(&list_on, "flag ON domain list");
        assert_eq!(list_on.status, 200, "{}", list_on.body);

        let add_on = http(
            port,
            "POST",
            &format!("/cli/mail/domain/add?token={hook_a}"),
            Some("{}"),
        );
        assert_not_owner_only(&add_on, "flag ON domain add");

        let check_on = http(
            port,
            "POST",
            &format!("/cli/mail/domain/check?token={hook_a}"),
            Some("{}"),
        );
        assert_not_owner_only(&check_on, "flag ON domain check");

        let show_on = http(
            port,
            "GET",
            &format!("/cli/mail/domain/show?token={hook_a}"),
            None,
        );
        assert_not_owner_only(&show_on, "flag ON domain show");

        let uninstall = http(
            port,
            "POST",
            &format!("/cli/mail/server/uninstall?token={hook_a}"),
            Some("{}"),
        );
        assert_owner_only(&uninstall, "flag ON uninstall stays M6");
        assert!(
            !uninstall
                .body
                .contains("Let this agent manage hosted mail"),
            "M6 hint must not name the toggle: {}",
            uninstall.body
        );

        let remove = http(
            port,
            "POST",
            &format!("/cli/mail/domain/remove?token={hook_a}"),
            Some(r#"{"domain":"example.test","confirm":true}"#),
        );
        assert_owner_only(&remove, "flag ON domain remove stays M6");

        for (method, path, body) in [
            ("GET", "/cli/mail/oauth-config", None),
            ("POST", "/cli/mail/oauth-config/set", Some("{}")),
            ("POST", "/cli/mail/link/oauth/start", Some("{}")),
            ("POST", "/cli/mail/external/add", Some("{}")),
        ] {
            let r = http(port, method, &format!("{path}?token={hook_a}"), body);
            assert_owner_only(&r, &format!("flag ON leftover M6 must not open {path}"));
            assert!(
                !r.body
                    .contains("Let this agent manage hosted mail"),
                "C33 leftover M6 names the verb, not Settings: {} {}",
                path,
                r.body
            );
        }

        for (method, path, body) in [
            ("POST", "/cli/mail/access/grant", Some("{}")),
            ("POST", "/cli/mail/access/set-manage", Some("{}")),
            ("POST", "/cli/mail/doctor", Some("{}")),
            ("GET", "/cli/mail/doctor", None),
            ("GET", "/cli/mail/approvals/list", None),
            ("GET", "/cli/mail/approvals/show", None),
            // approvals approve/deny + config/set agentSend are asserted
            // below: the gate opens, the handler refuses agents (0.45.0).
            ("POST", "/cli/mail/config/set", Some("{}")),
            ("POST", "/cli/mail/import", Some("{}")),
            ("POST", "/cli/mail/quota", Some("{}")),
            ("GET", "/cli/mail/quota", None),
            ("POST", "/cli/mail/catchall", Some("{}")),
            ("GET", "/cli/mail/catchall", None),
            ("POST", "/cli/mail/alias", Some("{}")),
            ("GET", "/cli/mail/alias", None),
            ("POST", "/cli/mail/alias/remove", Some("{}")),
            ("POST", "/cli/mail/forward", Some("{}")),
            ("GET", "/cli/mail/forward", None),
            ("POST", "/cli/mail/forward/unset", Some("{}")),
            ("POST", "/cli/mail/ooo", Some("{}")),
            ("GET", "/cli/mail/ooo", None),
            ("POST", "/cli/mail/ooo/unset", Some("{}")),
            ("POST", "/cli/mail/footer", Some("{}")),
            ("GET", "/cli/mail/footer", None),
            ("POST", "/cli/mail/footer/unset", Some("{}")),
            // POST /cli/mail/app-password (add) is asserted below: the
            // gate opens, the handler refuses agents (0.45.0).
            ("GET", "/cli/mail/app-password", None),
            ("POST", "/cli/mail/app-password/revoke", Some("{}")),
            ("POST", "/cli/mail/cert/renew", Some("{}")),
            ("POST", "/cli/mail/server/rotate-admin", Some("{}")),
            ("GET", "/cli/mail/dkim", None),
            ("POST", "/cli/mail/dkim", Some("{}")),
            ("POST", "/cli/mail/dkim/rotate", Some("{}")),
            ("POST", "/cli/mail/dkim/retire", Some("{}")),
            ("GET", "/cli/mail/dmarc", None),
            ("POST", "/cli/mail/dmarc", Some("{}")),
            ("POST", "/cli/mail/dmarc/report-to", Some("{}")),
            // POST set without hostname is usage 400 (no network). Do not
            // GET|POST /cli/mail/ptr show here — it dials what-is-my-ip/DNS.
            ("POST", "/cli/mail/ptr/set", Some("{}")),
        ] {
            let r = http(port, method, &format!("{path}?token={hook_a}"), body);
            assert_not_owner_only(&r, &format!("C5b flag ON opens {path}"));
        }
        // 0.45.0: with the toggle ON this is an IT agent, as capable as
        // the owner for mail. The credential verbs pass the gate (an
        // unknown mailbox is a plain 404, never a refusal)…
        for path in [
            "/cli/mail/app-password",
            "/cli/mail/address/password",
            "/cli/mail/credentials/keep",
            "/cli/mail/address/person",
        ] {
            let r = http(
                port,
                "POST",
                &format!("{path}?token={hook_a}"),
                Some(r#"{"address":"any@example.test","person":true}"#),
            );
            assert_eq!(r.status, 404, "flag ON IT agent {path}; {}", r.body);
        }
        // …it may decide queued mail (an unknown id passes the gate)…
        for (path, body) in [
            ("/cli/mail/approvals/approve", r#"{"id":"out_any000000001"}"#),
            ("/cli/mail/approvals/deny", r#"{"id":"out_any000000001","note":"no"}"#),
        ] {
            let r = http(port, "POST", &format!("{path}?token={hook_a}"), Some(body));
            assert_ne!(r.status, 403, "flag ON IT agent {path}; {}", r.body);
        }
        // …and set agent mail policy for ANOTHER workspace…
        let other_handle = format!("oth{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (_other_id, other_path) = seed_ws(&other_handle);
        let r = http(
            port,
            "POST",
            &format!("/cli/mail/config/set?token={hook_a}"),
            Some(&format!(
                r#"{{"workspace":"{other_path}","alwaysBcc":"audit@example.test"}}"#
            )),
        );
        assert_eq!(r.status, 200, "IT agent sets another workspace's always-BCC; {}", r.body);
        // …but never loosens the rules on its OWN sends. "Let this agent
        // send email" on is a switch only a person turns on: the switch
        // gate answers an agent first.
        let body = format!(r#"{{"workspace":"{a_path}","agentSend":"on"}}"#);
        let r = http(
            port,
            "POST",
            &format!("/cli/mail/config/set?token={hook_a}"),
            Some(&body),
        );
        assert_eq!(r.status, 403, "own config/set {body}; {}", r.body);
        assert_eq!(json(&r.body)["error"]["code"], "person_required", "own config/set {body}: {}", r.body);
        let body = format!(r#"{{"workspace":"{a_path}","alwaysBcc":""}}"#);
        let r = http(
            port,
            "POST",
            &format!("/cli/mail/config/set?token={hook_a}"),
            Some(&body),
        );
        assert_self_elevation(&r, &format!("own config/set {body}"));
        let retire_get = http(
            port,
            "GET",
            &format!("/cli/mail/dkim/retire?token={hook_a}"),
            None,
        );
        assert_eq!(
            retire_get.status, 405,
            "GET /cli/mail/dkim/retire 405; {}",
            retire_get.body
        );
        let dkim_get = http(
            port,
            "GET",
            &format!("/cli/mail/dkim?token={hook_a}"),
            None,
        );
        assert_ne!(dkim_get.status, 405, "GET dkim show; {}", dkim_get.body);

        let ptr_set_get_on = http(
            port,
            "GET",
            &format!("/cli/mail/ptr/set?token={hook_a}"),
            None,
        );
        assert_eq!(
            ptr_set_get_on.status, 405,
            "GET /cli/mail/ptr/set 405; {}",
            ptr_set_get_on.body
        );
        let ptr_set_post_on = http(
            port,
            "POST",
            &format!("/cli/mail/ptr/set?token={hook_a}"),
            Some("{}"),
        );
        assert_eq!(
            ptr_set_post_on.status, 400,
            "flag ON ptr set without hostname is usage (no network); {}",
            ptr_set_post_on.body
        );
        assert!(
            !ptr_set_post_on.body.contains("owner_only"),
            "flag ON ptr set must not owner_only; {}",
            ptr_set_post_on.body
        );

        let import_get = http(
            port,
            "GET",
            &format!("/cli/mail/import?token={hook_a}"),
            None,
        );
        assert_eq!(
            import_get.status, 405,
            "GET import 405; {}",
            import_get.body
        );
        let quota_get = http(
            port,
            "GET",
            &format!("/cli/mail/quota?token={hook_a}"),
            None,
        );
        assert_ne!(
            quota_get.status, 405,
            "GET /cli/mail/quota is the engine read, not POST-only; {}",
            quota_get.body
        );
        assert_eq!(
            quota_get.status, 400,
            "GET quota without address is usage; {}",
            quota_get.body
        );
        let alias_rm = http(
            port,
            "GET",
            &format!("/cli/mail/alias/remove?token={hook_a}"),
            None,
        );
        assert_eq!(
            alias_rm.status, 405,
            "GET alias/remove 405; {}",
            alias_rm.body
        );
        let fwd_unset = http(
            port,
            "GET",
            &format!("/cli/mail/forward/unset?token={hook_a}"),
            None,
        );
        assert_eq!(
            fwd_unset.status, 405,
            "GET forward/unset 405; {}",
            fwd_unset.body
        );
        let catchall_get = http(
            port,
            "GET",
            &format!("/cli/mail/catchall?token={hook_a}"),
            None,
        );
        assert_ne!(
            catchall_get.status, 405,
            "GET /cli/mail/catchall is show; {}",
            catchall_get.body
        );
        let ooo_get = http(port, "GET", &format!("/cli/mail/ooo?token={hook_a}"), None);
        assert_ne!(
            ooo_get.status, 405,
            "GET /cli/mail/ooo is show; {}",
            ooo_get.body
        );
        assert_eq!(
            ooo_get.status, 400,
            "GET ooo without address; {}",
            ooo_get.body
        );
        let ooo_unset_get = http(
            port,
            "GET",
            &format!("/cli/mail/ooo/unset?token={hook_a}"),
            None,
        );
        assert_eq!(
            ooo_unset_get.status, 405,
            "GET ooo/unset 405; {}",
            ooo_unset_get.body
        );
        let footer_unset_get = http(
            port,
            "GET",
            &format!("/cli/mail/footer/unset?token={hook_a}"),
            None,
        );
        assert_eq!(
            footer_unset_get.status, 405,
            "GET footer/unset 405; {}",
            footer_unset_get.body
        );
        let renew_get = http(
            port,
            "GET",
            &format!("/cli/mail/cert/renew?token={hook_a}"),
            None,
        );
        assert_eq!(
            renew_get.status, 405,
            "GET cert/renew 405; {}",
            renew_get.body
        );
        let rotate_get = http(
            port,
            "GET",
            &format!("/cli/mail/server/rotate-admin?token={hook_a}"),
            None,
        );
        assert_eq!(
            rotate_get.status, 405,
            "GET rotate-admin 405; {}",
            rotate_get.body
        );

        let create = http(
            port,
            "POST",
            &format!("/cli/mail/address/create?token={hook_a}"),
            Some(&format!(
                r#"{{"project":"{a_path}","localPart":"bot","domain":"pending.example.test"}}"#
            )),
        );
        assert!(
            !create.body.contains("owner_only"),
            "create must not become owner_only: {}",
            create.body
        );
        assert!(
            create.body.contains("not_ready") || create.status == 503 || create.status == 400,
            "pending/unverified mint stays not_ready (or usage); {}",
            create.body
        );

        let spoof = http(
            port,
            "POST",
            &format!("/cli/mail/server/disable?token={hook_b}&project={a_id}"),
            Some("{}"),
        );
        assert_owner_only(&spoof, "scoped B cannot use project=A");
        {
            let db = k2_core::db::shared();
            let col: i64 = db
                .lock()
                .query_row(
                    "SELECT mail_manage_enabled FROM projects WHERE id = ?1",
                    params![a_id],
                    |r| r.get(0),
                )
                .expect("column");
            assert_eq!(col, 1, "B spoof must not change A's row");
            let col_b: i64 = db
                .lock()
                .query_row(
                    "SELECT mail_manage_enabled FROM projects WHERE id = ?1",
                    params![b_id],
                    |r| r.get(0),
                )
                .expect("column b");
            assert_eq!(col_b, 0, "B stays off");
        }

        let listed = http(
            port,
            "GET",
            &format!("/cli/projects/list?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(listed.status, 200, "{}", listed.body);
        assert!(
            listed.body.contains("mailManageEnabled"),
            "projects list JSON camelCase: {}",
            listed.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_address_password_rotate_auth_and_pending_row() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let a_handle = format!("pwa{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (a_id, _a_path) = seed_ws(&a_handle);
        let hook_a = mint_scoped_hook_for(&a_id);

        let addr = format!("precut@{a_handle}.example");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_domains (id, domain, stalwart_domain_id, status, send_mode, created_at) \
                 VALUES (?1, ?2, 'stw-p', 'pending', 'receive-only', 100)",
                params![uuid::Uuid::new_v4().to_string(), format!("{a_handle}.example")],
            )
            .expect("seed pending domain");
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at, primary_can_manage, primary_can_delete) \
                 VALUES (?1, ?2, 'dom-x', 'acc-p', ?3, 'active', 100, 1, 1)",
                params![uuid::Uuid::new_v4().to_string(), addr, a_id],
            )
            .expect("seed pending active row with canManage");
        }

        let owner_get = http(
            port,
            "GET",
            &format!("/cli/mail/address/password?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(owner_get.status, 405, "GET 405; {}", owner_get.body);

        let off = http(
            port,
            "POST",
            &format!("/cli/mail/address/password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_owner_only(&off, "M5 off password rotate");

        // canManage on the hosted row does not open rotate (not quota
        // authorize_address / not inbox canManage).
        let can_manage_only = http(
            port,
            "POST",
            &format!("/cli/mail/address/password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_eq!(can_manage_only.status, 403, "{}", can_manage_only.body);
        assert!(
            can_manage_only.body.contains("owner_only"),
            "canManage-only must 403 owner_only: {}",
            can_manage_only.body
        );

        let on = set_mail_manage(port, &a_id, 1);
        assert_eq!(on.status, 200, "{}", on.body);

        // 0.45.0: the toggle makes this an IT agent. Its OWN workspace's
        // mailbox stays the owner's call…
        let manage = http(
            port,
            "POST",
            &format!("/cli/mail/address/password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_self_elevation(&manage, "IT agent rotates its own workspace's mailbox");
        // …another workspace's mailbox is not (no live Stalwart here, so
        // the handler gets past every gate and answers not_ready).
        let other_addr = format!("other@{a_handle}.example");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at) \
                 VALUES (?1, ?2, 'dom-x', 'acc-o', ?3, 'active', 100)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    other_addr,
                    uuid::Uuid::new_v4().to_string()
                ],
            )
            .expect("seed another workspace's mailbox");
        }
        let for_other = http(
            port,
            "POST",
            &format!("/cli/mail/address/password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{other_addr}"}}"#)),
        );
        assert_not_owner_only(&for_other, "IT agent rotates another workspace's mailbox");
        assert!(!for_other.body.contains("agent_send_path_only"), "{}", for_other.body);
        assert_ne!(for_other.status, 404, "{}", for_other.body);

        let owner = http(
            port,
            "POST",
            &format!("/cli/mail/address/password?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_not_owner_only(&owner, "owner rotates pending active row");
        assert_ne!(owner.status, 404, "{}", owner.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_ooo_footer_auth_unminted_and_get_405() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let a_handle = format!("oooa{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (a_id, _a_path) = seed_ws(&a_handle);
        let hook_a = mint_scoped_hook_for(&a_id);
        let addr = format!("ooo@{a_handle}.example");

        let off = http(
            port,
            "POST",
            &format!("/cli/mail/ooo?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}","text":"away"}}"#)),
        );
        assert_owner_only(&off, "M5 off ooo set");
        let footer_off = http(
            port,
            "POST",
            &format!("/cli/mail/footer?token={hook_a}"),
            Some(r#"{"text":"Acme"}"#),
        );
        assert_owner_only(&footer_off, "M5 off footer set");

        let on = set_mail_manage(port, &a_id, 1);
        assert_eq!(on.status, 200, "{}", on.body);

        let missing = http(
            port,
            "POST",
            &format!("/cli/mail/ooo?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}","text":"away"}}"#)),
        );
        assert_not_owner_only(&missing, "mail_manage ooo unminted");
        assert_eq!(missing.status, 404, "unminted ooo 404; {}", missing.body);
        assert!(missing.body.contains("not_found"), "{}", missing.body);

        let days = http(
            port,
            "POST",
            &format!("/cli/mail/ooo?token={hook_a}"),
            Some(&format!(
                r#"{{"address":"{addr}","text":"away","days":99}}"#
            )),
        );
        assert_eq!(days.status, 400, "days out of range; {}", days.body);

        let domain = http(
            port,
            "POST",
            &format!("/cli/mail/footer?token={hook_a}"),
            Some(r#"{"text":"Acme","domain":"acme.test"}"#),
        );
        assert_eq!(domain.status, 400, "--domain 400; {}", domain.body);

        let html = http(
            port,
            "POST",
            &format!("/cli/mail/footer?token={hook_a}"),
            Some(r#"{"text":"<html>nope</html>"}"#),
        );
        assert_eq!(html.status, 400, "HTML footer 400; {}", html.body);

        let owner_ooo = http(
            port,
            "GET",
            &format!("/cli/mail/ooo/unset?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(owner_ooo.status, 405, "GET ooo/unset; {}", owner_ooo.body);
        let owner_ft = http(
            port,
            "GET",
            &format!("/cli/mail/footer/unset?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(owner_ft.status, 405, "GET footer/unset; {}", owner_ft.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_app_password_auth_lookup_and_methods() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let a_handle = format!("apa{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (a_id, _a_path) = seed_ws(&a_handle);
        let hook_a = mint_scoped_hook_for(&a_id);

        let addr = format!("precut@{a_handle}.example");
        let no_engine_addr = format!("noid@{a_handle}.example");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_domains (id, domain, stalwart_domain_id, status, send_mode, created_at) \
                 VALUES (?1, ?2, 'stw-p', 'pending', 'receive-only', 100)",
                params![uuid::Uuid::new_v4().to_string(), format!("{a_handle}.example")],
            )
            .expect("seed pending domain");
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at, primary_can_manage, primary_can_delete) \
                 VALUES (?1, ?2, 'dom-x', 'acc-p', ?3, 'active', 100, 1, 1)",
                params![uuid::Uuid::new_v4().to_string(), addr, a_id],
            )
            .expect("seed pending active row");
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at, primary_can_manage, primary_can_delete) \
                 VALUES (?1, ?2, 'dom-x', NULL, ?3, 'active', 100, 1, 1)",
                params![uuid::Uuid::new_v4().to_string(), no_engine_addr, a_id],
            )
            .expect("seed row without stalwart_account_id");
        }

        let owner_revoke_get = http(
            port,
            "GET",
            &format!("/cli/mail/app-password/revoke?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(
            owner_revoke_get.status, 405,
            "GET revoke 405; {}",
            owner_revoke_get.body
        );

        let off = http(
            port,
            "POST",
            &format!("/cli/mail/app-password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_owner_only(&off, "M5 off app-password add");

        let off_list = http(
            port,
            "GET",
            &format!("/cli/mail/app-password?token={hook_a}&address={addr}"),
            None,
        );
        assert_owner_only(&off_list, "M5 off app-password list");

        let on = set_mail_manage(port, &a_id, 1);
        assert_eq!(on.status, 200, "{}", on.body);

        let list_on = http(
            port,
            "GET",
            &format!("/cli/mail/app-password?token={hook_a}&address={addr}"),
            None,
        );
        assert_not_owner_only(&list_on, "mail_manage GET list");
        assert_ne!(list_on.status, 405, "{}", list_on.body);
        assert_ne!(list_on.status, 403, "{}", list_on.body);
        assert_ne!(
            list_on.status, 404,
            "pending active row is hosted: {}",
            list_on.body
        );

        let noid = http(
            port,
            "GET",
            &format!("/cli/mail/app-password?token={hook_a}&address={no_engine_addr}"),
            None,
        );
        assert_eq!(noid.status, 502, "missing stalwart_account_id: {}", noid.body);
        assert!(
            noid.body.contains("engine"),
            "502 engine not quota not_ready: {}",
            noid.body
        );

        let ghost = http(
            port,
            "GET",
            &format!("/cli/mail/app-password?token={hook_a}&address=ghost@{a_handle}.example"),
            None,
        );
        assert_eq!(ghost.status, 404, "{}", ghost.body);

        // 0.45.0: an IT agent can't add an app password to its OWN
        // workspace's mailbox.
        let add_on = http(
            port,
            "POST",
            &format!("/cli/mail/app-password?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_self_elevation(&add_on, "IT agent app-password add on its own mailbox");

        // The owner passes the refusal (no live Stalwart here → not 403).
        let owner_add = http(
            port,
            "POST",
            &format!("/cli/mail/app-password?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_not_owner_only(&owner_add, "owner app-password add");
        assert!(
            !owner_add.body.contains("agent_send_path_only"),
            "owner must never get the agent refusal: {}",
            owner_add.body
        );

        // keep: the IT agent can't clear the flag on its own mailbox; the
        // owner marks the mailbox password reviewed (no engine needed for
        // the mailbox kind).
        let agent_keep = http(
            port,
            "POST",
            &format!("/cli/mail/credentials/keep?token={hook_a}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_self_elevation(&agent_keep, "IT agent keep on its own mailbox");
        let keep_get = http(
            port,
            "GET",
            &format!("/cli/mail/credentials/keep?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(keep_get.status, 405, "GET keep 405; {}", keep_get.body);
        let owner_keep = http(
            port,
            "POST",
            &format!("/cli/mail/credentials/keep?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_eq!(owner_keep.status, 200, "owner keep; {}", owner_keep.body);
        assert_eq!(json(&owner_keep.body)["kind"], "mailbox", "{}", owner_keep.body);
        let member = provision_role(port, &format!("mem{a_handle}"), "hunter2-strong-9", "member");
        let member_keep = http(
            port,
            "POST",
            &format!("/cli/mail/credentials/keep?token={member}"),
            Some(&format!(r#"{{"address":"{addr}"}}"#)),
        );
        assert_login_role_refused(&member_keep, "member credentials/keep", "admin");

        let owner_list = http(
            port,
            "GET",
            &format!("/cli/mail/app-password?token={OWNER_TOKEN}&address={addr}"),
            None,
        );
        assert_not_owner_only(&owner_list, "owner lists app passwords");
        assert_ne!(owner_list.status, 403, "{}", owner_list.body);
    });
}
