//! 0.46.20: what a Member login may change on the server, through the REAL
//! dispatcher (`k2_daemon::test_harness::start`).
//!
//! - Server-wide settings keys (`keepDaemonOnQuit`, `terminal.ptyd`, the
//!   timer, the mail defaults, keep awake, the wake scheduler, the Claude
//!   sign-in refresh): a Member gets 403 `admin_required` with nothing
//!   written; an Admin and the owner write them. A Member still writes
//!   other keys, and a `terminal` object that leaves `ptyd` as it is.
//! - Host names and certificates: people need Admin (403 `role_required`
//!   for a Member); an agent keeps its workspace's `dns_manage` gate.
//! - LLM tokens: a Member renames and removes only the tokens they added;
//!   anyone else's is Admin and above (403 `admin_required`).
//! - The Claude sign-in scheduler install and removal: Admin.
//! - Nested addresses (`/cli/tunnel/subdomains/*` and, for a login,
//!   `/cli/publish/subdomain/*` claim and unclaim): a Member login that
//!   names a workspace gets 403 `admin_required`; Admins, the owner and an
//!   agent's own passport keep them. `ownerDisplayName`: the Owner only.
//!
//! ISOLATION: the login store and `$HOME` are process-wide, so every test
//! holds `TEST_LOCK` and runs in a fresh temp `$HOME`.

#![allow(clippy::await_holding_lock)]

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use serde_json::Value;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const OWNER_TOKEN: &str = "owner-token-member-server-writes-46-20";
const PW: &str = "password123";

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {:?}", self.body))
    }
}

fn http(port: u16, method: &str, path_and_query: &str, bearer: Option<&str>, body: Option<&str>) -> Resp {
    let auth = bearer.map(|b| format!("Authorization: Bearer {b}\r\n")).unwrap_or_default();
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\n\r\n"),
    };
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("set read timeout");
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof) => break,
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("could not parse status from response: {text:?}"));
    let body = match text.split_once("\r\n\r\n") {
        Some((_, b)) => b.to_string(),
        None => panic!("no header/body split in {text:?}"),
    };
    Resp { status, body }
}

fn post(port: u16, path: &str, token: &str, body: &str) -> Resp {
    http(port, "POST", &format!("{path}?token={token}"), None, Some(body))
}

fn get(port: u16, path: &str, token: &str) -> Resp {
    http(port, "GET", &format!("{path}?token={token}"), None, None)
}

/// A POST with an agent's passport as the bearer.
fn post_passport(port: u16, path: &str, passport: &str, body: &str) -> Resp {
    http(port, "POST", path, Some(passport), Some(body))
}

struct HomeEnv {
    prev_home: Option<std::ffi::OsString>,
    tmp_home: std::path::PathBuf,
}

impl HomeEnv {
    fn set() -> Self {
        let prev_home = std::env::var_os("HOME");
        let tmp_home = std::env::temp_dir().join(format!("k2-member-writes-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_home).expect("create temp HOME");
        std::env::set_var("HOME", &tmp_home);
        Self { prev_home, tmp_home }
    }
}

impl Drop for HomeEnv {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.tmp_home);
    }
}

fn add_login(name: &str, role: Role) -> String {
    connect_users::add_user(name, PW).expect("add_user");
    if role != Role::Member {
        connect_users::set_role(name, role).expect("set_role");
    }
    connect_users::create_session(name)
}

fn settings(port: u16) -> Value {
    let r = get(port, "/cli/settings/get", OWNER_TOKEN);
    assert_eq!(r.status, 200, "owner settings get: {}", r.body);
    r.json()
}

/// The server-wide keys, each with a value that differs from the default.
fn server_wide_writes() -> Vec<(&'static str, &'static str)> {
    vec![
        ("keepDaemonOnQuit", r#"{"keepDaemonOnQuit":false}"#),
        ("terminal.ptyd", r#"{"terminal":{"ptyd":"off"}}"#),
        ("timer", r#"{"timer":{"visible":false,"timezone":"Pacific/Auckland","skipMemo":true}}"#),
        ("mailAddressCap", r#"{"mailAddressCap":1}"#),
        ("mailQuotaBytes", r#"{"mailQuotaBytes":5}"#),
        ("mailQuotaMessages", r#"{"mailQuotaMessages":7}"#),
        ("keepAwake", r#"{"keepAwake":{"mode":"always"}}"#),
        ("wakeScheduler", r#"{"wakeScheduler":{"wakeForHeartbeats":false}}"#),
        ("claudeAuthAutoRefresh", r#"{"claudeAuthAutoRefresh":true}"#),
        ("mailDefaultDomain", r#"{"mailDefaultDomain":"member-writes.test"}"#),
    ]
}

/// The stored value a write in [`server_wide_writes`] changes.
fn stored(s: &Value, key: &str) -> Value {
    match key {
        "terminal.ptyd" => s["terminal"]["ptyd"].clone(),
        "timer" => s["timer"]["timezone"].clone(),
        "keepAwake" => s["keepAwake"]["mode"].clone(),
        "wakeScheduler" => s["wakeScheduler"]["wakeForHeartbeats"].clone(),
        k => s[k].clone(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_is_refused_server_wide_settings_keys() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_member", Role::Member);

    let before = settings(port);
    for (key, body) in server_wide_writes() {
        let r = post(port, "/cli/settings/update", &member, body);
        assert_eq!(r.status, 403, "{key}: a Member is refused: {}", r.body);
        let v = r.json();
        assert_eq!(v["code"], "admin_required", "{key}: {v}");
        assert_eq!(v["key"], key, "{key}: the refusal names the key: {v}");
        assert!(v["error"].as_str().is_some_and(|e| e.contains("Owner or Admin")), "{key}: {v}");
        assert_eq!(stored(&settings(port), key), stored(&before, key), "{key}: nothing written");
    }

    // A mixed write is refused whole: the plain key beside it isn't kept.
    let r = post(port, "/cli/settings/update", &member, r#"{"completionSoundEnabled":false,"timer":{"visible":false}}"#);
    assert_eq!(r.status, 403, "mixed write: {}", r.body);
    assert_eq!(settings(port)["completionSoundEnabled"], before["completionSoundEnabled"], "atomic");

    // Other keys stay a Member's.
    let r = post(port, "/cli/settings/update", &member, r#"{"completionSoundEnabled":false}"#);
    assert_eq!(r.status, 200, "a plain key: {}", r.body);
    assert_eq!(settings(port)["completionSoundEnabled"], Value::Bool(false));

    // `terminal`: the whole object, as the app sends it for a font change,
    // passes while `ptyd` keeps its stored value; changing `ptyd` doesn't.
    let r = post(port, "/cli/settings/update", OWNER_TOKEN, r#"{"terminal":{"ptyd":"on"}}"#);
    assert_eq!(r.status, 200, "owner sets ptyd: {}", r.body);
    let mut terminal = settings(port)["terminal"].clone();
    assert_eq!(terminal["ptyd"], "on");
    terminal["fontSize"] = Value::from(17);
    let r = post(port, "/cli/settings/update", &member, &serde_json::json!({ "terminal": terminal }).to_string());
    assert_eq!(r.status, 200, "font change with ptyd unchanged: {}", r.body);
    assert_eq!(settings(port)["terminal"]["fontSize"], Value::from(17));
    let r = post(port, "/cli/settings/update", &member, r#"{"terminal":{"fontSize":18}}"#);
    assert_eq!(r.status, 200, "font change without ptyd: {}", r.body);
    terminal["fontSize"] = Value::from(19);
    terminal["ptyd"] = Value::from("off");
    let r = post(port, "/cli/settings/update", &member, &serde_json::json!({ "terminal": terminal }).to_string());
    assert_eq!(r.status, 403, "ptyd changed inside the whole object: {}", r.body);
    assert_eq!(r.json()["key"], "terminal.ptyd");
    let s = settings(port);
    assert_eq!((&s["terminal"]["ptyd"], &s["terminal"]["fontSize"]), (&Value::from("on"), &Value::from(18)), "nothing written");
    let r = post(port, "/cli/settings/update", &member, r#"{"terminal":{"ptyd":""}}"#);
    assert_eq!(r.status, 403, "clearing ptyd is a change too: {}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_and_the_owner_write_server_wide_settings_keys() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let admin = add_login("msw_admin", Role::Admin);
    let owner_login = add_login("msw_owner", Role::Owner);

    let before = settings(port);
    for (key, body) in server_wide_writes() {
        let r = post(port, "/cli/settings/update", &admin, body);
        assert_eq!(r.status, 200, "{key}: an Admin writes it: {}", r.body);
        assert_ne!(stored(&settings(port), key), stored(&before, key), "{key}: stored");
    }
    let r = post(port, "/cli/settings/update", OWNER_TOKEN, r#"{"keepDaemonOnQuit":true,"terminal":{"ptyd":"on"}}"#);
    assert_eq!(r.status, 200, "the owner token: {}", r.body);
    let r = post(port, "/cli/settings/update", &owner_login, r#"{"keepDaemonOnQuit":false,"terminal":{"ptyd":"off"}}"#);
    assert_eq!(r.status, 200, "an Owner login: {}", r.body);
    let s = settings(port);
    assert_eq!((&s["keepDaemonOnQuit"], &s["terminal"]["ptyd"]), (&Value::Bool(false), &Value::from("off")));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_sets_the_owner_display_name() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_odn_member", Role::Member);
    let admin = add_login("msw_odn_admin", Role::Admin);
    let owner_login = add_login("msw_odn_owner", Role::Owner);

    let before = settings(port)["ownerDisplayName"].clone();
    for (who, token) in [("member", member.as_str()), ("admin", admin.as_str())] {
        let r = post(port, "/cli/settings/update", token, r#"{"ownerDisplayName":"msw someone else"}"#);
        assert_eq!(r.status, 403, "{who}: {}", r.body);
        assert!(r.json()["error"].as_str().is_some_and(|e| e.contains("requires the Owner role")), "{who}: {}", r.body);
        assert_eq!(settings(port)["ownerDisplayName"], before, "{who}: nothing written");
    }
    let r = post(port, "/cli/settings/update", &owner_login, r#"{"ownerDisplayName":"msw owner login"}"#);
    assert_eq!(r.status, 200, "an Owner login: {}", r.body);
    assert_eq!(settings(port)["ownerDisplayName"], "msw owner login");
    let r = post(port, "/cli/settings/update", OWNER_TOKEN, r#"{"ownerDisplayName":"msw owner token"}"#);
    assert_eq!(r.status, 200, "the owner token: {}", r.body);
    assert_eq!(settings(port)["ownerDisplayName"], "msw owner token");
}

fn seed_name(host: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::domains::upsert_name(&conn, host, "member-writes.test", "web").expect("seed a name");
}

fn name_exists(host: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::domains::get_name(&conn, host).expect("read name").is_some()
}

fn assert_role_required_admin(what: &str, r: &Resp) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    let v = r.json();
    assert_eq!((&v["error"], &v["required"], &v["role"]), (&Value::from("role_required"), &Value::from("admin"), &Value::from("member")), "{what}: {v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn host_names_and_certificates_need_an_admin() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_dns_member", Role::Member);
    let admin = add_login("msw_dns_admin", Role::Admin);

    seed_name("www.member-writes.test");
    let r = post(port, "/cli/domains/names/remove", &member, r#"{"hostname":"www.member-writes.test"}"#);
    assert_role_required_admin("names/remove (member)", &r);
    assert!(name_exists("www.member-writes.test"), "the name stays");
    let r = post(port, "/cli/domains/names", &member, r#"{"hostname":"mail.member-writes.test","role":"mail"}"#);
    assert_role_required_admin("names add (member)", &r);
    assert!(!name_exists("mail.member-writes.test"), "nothing added");
    for p in ["/cli/certs/issue", "/cli/certs/renew"] {
        let r = post(port, p, &member, r#"{"hostname":"www.member-writes.test"}"#);
        assert_role_required_admin(&format!("{p} (member)"), &r);
    }

    // Reading stays a Member's.
    let r = get(port, "/cli/domains", &member);
    assert_eq!(r.status, 200, "domains list (member): {}", r.body);

    // An Admin and the owner reach the handler.
    let r = post(port, "/cli/domains/names/remove", &admin, r#"{"hostname":"www.member-writes.test"}"#);
    assert_eq!(r.status, 200, "names/remove (admin): {}", r.body);
    assert!(!name_exists("www.member-writes.test"), "removed by the Admin");
    let owner_issue = post(port, "/cli/certs/issue", OWNER_TOKEN, r#"{"hostname":"nope.member-writes.test"}"#);
    let admin_issue = post(port, "/cli/certs/issue", &admin, r#"{"hostname":"nope.member-writes.test"}"#);
    assert_ne!(owner_issue.status, 403, "owner certs/issue reaches the handler: {}", owner_issue.body);
    assert_eq!((admin_issue.status, admin_issue.json()), (owner_issue.status, owner_issue.json()), "an Admin is answered like the owner");
    let r = post(port, "/cli/certs/issue", "not-a-real-token", r#"{"hostname":"nope.member-writes.test"}"#);
    assert_eq!(r.status, 403, "a bad token: {}", r.body);
}

/// A registered workspace and its agent's passport.
fn agent_workspace(tag: &str) -> (String, String) {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let path = home.join(tag);
    std::fs::create_dir_all(&path).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, tag, path.to_string_lossy()],
        )
        .expect("insert project");
    }
    let passport = k2_daemon::session_token::mint_session_token(
        &k2_core::session::SessionId::new(),
        &format!("pane-{tag}"),
        HookPrincipal { workspace_uuid: id.clone(), agent_address: tag.to_string() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    (id, passport)
}

fn set_dns_manage(project_id: &str, on: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET dns_manage_enabled = ?2 WHERE id = ?1", rusqlite::params![project_id, on as i64])
        .expect("set dns_manage");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_keeps_its_own_gates() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let (ws_id, passport) = agent_workspace("mswagent");

    // Host names: the workspace's dns_manage switch decides, as before.
    seed_name("agent.member-writes.test");
    let r = post_passport(port, "/cli/domains/names/remove", &passport, r#"{"hostname":"agent.member-writes.test"}"#);
    assert_eq!(r.status, 403, "dns_manage off: {}", r.body);
    assert!(r.body.contains("dns_manage_disabled"), "the agent's own refusal: {}", r.body);
    assert!(name_exists("agent.member-writes.test"));
    set_dns_manage(&ws_id, true);
    let r = post_passport(port, "/cli/domains/names/remove", &passport, r#"{"hostname":"agent.member-writes.test"}"#);
    assert_eq!(r.status, 200, "dns_manage on: {}", r.body);
    assert!(!name_exists("agent.member-writes.test"), "removed by the agent");

    // LLM tokens: an agent only reads them, as before.
    let r = post_passport(port, "/cli/llm/accounts/rename", &passport, r#"{"id":"any","label":"x"}"#);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.json()["error"]["code"], "owner_only", "{}", r.body);

    // Settings: an agent never writes them, as before.
    let r = post_passport(port, "/cli/settings/update", &passport, r#"{"keepDaemonOnQuit":false}"#);
    assert_eq!(r.status, 403, "{}", r.body);
}

fn add_key(port: u16, token: &str, label: &str) -> String {
    let r = post(
        port,
        "/cli/llm/accounts/add-key",
        token,
        &format!(r#"{{"tool":"claude","label":"{label}","key":"sk-test-0123456789abcdef"}}"#),
    );
    assert_eq!(r.status, 200, "add-key {label}: {}", r.body);
    r.json()["account"]["id"].as_str().expect("account id").to_string()
}

fn token_listed(port: u16, id: &str) -> bool {
    let r = get(port, "/cli/llm/accounts/list", OWNER_TOKEN);
    assert_eq!(r.status, 200, "owner list: {}", r.body);
    r.body.contains(id)
}

fn default_id(port: u16) -> Value {
    let r = get(port, "/cli/llm/accounts/list", OWNER_TOKEN);
    assert_eq!(r.status, 200, "owner list: {}", r.body);
    r.json()["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .find(|t| t["tool"] == "claude")
        .map(|t| t["activeId"].clone())
        .expect("claude row")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_renames_and_removes_only_their_own_tokens() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_tok_member", Role::Member);
    let admin = add_login("msw_tok_admin", Role::Admin);

    let owner_a = add_key(port, OWNER_TOKEN, "owner-key-a");
    let owner_b = add_key(port, OWNER_TOKEN, "owner-key-b");
    let owner_c = add_key(port, OWNER_TOKEN, "owner-key-c");
    let mine = add_key(port, &member, "member-key");
    let default = default_id(port);
    let others: Vec<&String> = [&owner_a, &owner_b, &owner_c].into_iter().filter(|i| Value::from(i.as_str()) != default).collect();
    assert!(others.len() >= 2, "two of the owner's tokens are not the default ({default})");
    assert_ne!(Value::from(mine.as_str()), default, "the Member's token is not the default");

    // Someone else's: refused, untouched.
    let r = post(port, "/cli/llm/accounts/rename", &member, &format!(r#"{{"id":"{}","label":"renamed-by-member"}}"#, others[0]));
    assert_eq!(r.status, 403, "rename the owner's (member): {}", r.body);
    assert_eq!(r.json()["error"]["code"], "admin_required", "{}", r.body);
    let r = post(port, "/cli/llm/accounts/remove", &member, &format!(r#"{{"id":"{}"}}"#, others[0]));
    assert_eq!(r.status, 403, "remove the owner's (member): {}", r.body);
    assert_eq!(r.json()["error"]["code"], "admin_required", "{}", r.body);
    assert!(token_listed(port, others[0]), "still there");
    let list = get(port, "/cli/llm/accounts/list", OWNER_TOKEN);
    assert!(!list.body.contains("renamed-by-member"), "not renamed: {}", list.body);

    // Their own: allowed.
    let r = post(port, "/cli/llm/accounts/rename", &member, &format!(r#"{{"id":"{mine}","label":"member-key-2"}}"#));
    assert_eq!(r.status, 200, "rename own (member): {}", r.body);
    let r = post(port, "/cli/llm/accounts/remove", &member, &format!(r#"{{"id":"{mine}"}}"#));
    assert_eq!(r.status, 200, "remove own (member): {}", r.body);
    assert!(!token_listed(port, &mine), "removed");

    // A token that doesn't exist answers as before (not a refusal).
    let r = post(port, "/cli/llm/accounts/remove", &member, r#"{"id":"no-such-token"}"#);
    assert_ne!(r.status, 403, "{}", r.body);
    assert_ne!(r.status, 200, "{}", r.body);

    // An Admin renames and removes anyone's.
    let r = post(port, "/cli/llm/accounts/rename", &admin, &format!(r#"{{"id":"{}","label":"renamed-by-admin"}}"#, others[0]));
    assert_eq!(r.status, 200, "rename the owner's (admin): {}", r.body);
    let r = post(port, "/cli/llm/accounts/remove", &admin, &format!(r#"{{"id":"{}"}}"#, others[0]));
    assert_eq!(r.status, 200, "remove the owner's (admin): {}", r.body);
    assert!(!token_listed(port, others[0]), "removed by the Admin");
    let r = post(port, "/cli/llm/accounts/remove", OWNER_TOKEN, &format!(r#"{{"id":"{}"}}"#, others[1]));
    assert_eq!(r.status, 200, "remove (owner token): {}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_claude_sign_in_scheduler_needs_an_admin() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_sched_member", Role::Member);
    for p in [
        "/cli/claude-auth/install-scheduler",
        "/cli/claude-auth/uninstall-scheduler",
        "/cli/heartbeat/apply-wake-scheduler",
    ] {
        let r = post(port, p, &member, "{}");
        assert_role_required_admin(&format!("{p} (member)"), &r);
    }
}

/// A registered workspace (no agent), by id.
fn workspace(tag: &str) -> String {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let path = home.join(tag);
    std::fs::create_dir_all(&path).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, tag, path.to_string_lossy()],
    )
    .expect("insert project");
    id
}

/// The folder of [`workspace`]`(tag)`, ready for a query string.
fn workspace_query_path(tag: &str) -> String {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    home.join(tag).to_string_lossy().replace('%', "%25").replace(' ', "%20").replace('&', "%26")
}

fn label_holder(label: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::SubdomainWorkspace::owner_of(&conn, label).expect("read attribution")
}

fn hold_label(label: &str, project_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::SubdomainWorkspace::claim(&conn, label, project_id).expect("seed attribution");
}

/// `/cli/tunnel/subdomains/{claim,unclaim}` with its params on the query.
fn subdomain(port: u16, verb: &str, token: &str, query: &str) -> Resp {
    http(port, "POST", &format!("/cli/tunnel/subdomains/{verb}?token={token}&{query}"), None, Some(""))
}

fn assert_member_refused(what: &str, r: &Resp) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    let v = r.json();
    assert_eq!(v["code"], "admin_required", "{what}: {v}");
    assert!(v["hint"].as_str().is_some_and(|h| h.contains("Owner or Admin")), "{what}: {v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_names_no_workspace_on_nested_addresses() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_sub_member", Role::Member);
    let ws_a = workspace("mswsuba");
    let ws_b = workspace("mswsubb");
    let held = "msw-held";
    let free = "msw-free";
    hold_label(held, &ws_a);

    // Releasing another workspace's address, or naming one for a label: refused.
    let r = subdomain(port, "unclaim", &member, &format!("label={held}&project={ws_a}"));
    assert_member_refused("unclaim with project (member)", &r);
    assert_eq!(label_holder(held).as_deref(), Some(ws_a.as_str()), "the other workspace keeps it");
    let r = subdomain(port, "unclaim", &member, &format!("label={held}&project_path={ws_a}"));
    assert_member_refused("unclaim with project_path (member)", &r);
    let r = subdomain(port, "claim", &member, &format!("label={held}&project={ws_b}"));
    assert_member_refused("claim a held address (member)", &r);
    let r = subdomain(port, "claim", &member, &format!("label={free}&project={ws_b}"));
    assert_member_refused("claim a free address (member)", &r);
    let path_b = workspace_query_path("mswsubb");
    let r = subdomain(port, "claim", &member, &format!("label={free}&project={path_b}"));
    assert_member_refused("claim a free address by folder (member)", &r);
    assert_eq!(label_holder(free), None, "nothing claimed");
    let r = subdomain(port, "claim", &member, &format!("label={free}&project_path={ws_b}"));
    assert_member_refused("claim with project_path (member)", &r);
    // A blank or empty workspace key is refused the same way: the check
    // looks at the key, not its value.
    for verb in ["claim", "unclaim"] {
        for key in ["project", "project_path"] {
            for value in ["%20", ""] {
                let r = subdomain(port, verb, &member, &format!("label={held}&{key}={value}"));
                assert_member_refused(&format!("{verb} with {key}='{value}' (member)"), &r);
            }
        }
    }
    // Without a workspace: owner/admin only, as before.
    let r = subdomain(port, "unclaim", &member, &format!("label={held}"));
    assert_eq!(r.status, 403, "unclaim without project (member): {}", r.body);
    assert_eq!(label_holder(held).as_deref(), Some(ws_a.as_str()), "nothing changed");
    assert_eq!(label_holder(free), None, "nothing claimed");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_and_the_owner_name_workspaces_on_nested_addresses() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let admin = add_login("msw_sub_admin", Role::Admin);
    let owner_login = add_login("msw_sub_owner", Role::Owner);
    let ws_a = workspace("mswsubma");
    let ws_b = workspace("mswsubmb");
    let label = "msw-managed";
    hold_label(label, &ws_a);

    for (who, token, from, to) in [
        ("admin", admin.as_str(), &ws_a, &ws_b),
        ("owner login", owner_login.as_str(), &ws_b, &ws_a),
        ("owner token", OWNER_TOKEN, &ws_a, &ws_b),
    ] {
        let r = subdomain(port, "unclaim", token, &format!("label={label}&project={from}"));
        assert_eq!(r.status, 200, "unclaim ({who}): {}", r.body);
        assert_eq!(r.json()["removed"], Value::Bool(true), "unclaim ({who})");
        assert_eq!(label_holder(label), None, "released ({who})");
        let r = subdomain(port, "claim", token, &format!("label={label}&project={to}"));
        assert_eq!(r.status, 200, "claim ({who}): {}", r.body);
        assert_eq!(label_holder(label).as_deref(), Some(to.as_str()), "claimed ({who})");
    }
}

/// `/cli/publish/subdomain/{claim,unclaim}` with a login, params on the query.
fn publish_subdomain(port: u16, verb: &str, token: &str, query: &str) -> Resp {
    http(port, "POST", &format!("/cli/publish/subdomain/{verb}?token={token}&{query}"), None, Some(""))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_names_no_workspace_on_the_publish_subdomain_routes() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let member = add_login("msw_pub_member", Role::Member);
    let ws_a = workspace("mswpuba");
    let ws_b = workspace("mswpubb");
    let held = "msw-pub-held";
    let free = "msw-pub-free";
    hold_label(held, &ws_a);
    let (path_a, path_b) = (workspace_query_path("mswpuba"), workspace_query_path("mswpubb"));

    // By the workspace's folder (inside a workspace, so the login's folder
    // check lets it through): the address stays where it is.
    let r = publish_subdomain(port, "unclaim", &member, &format!("label={held}&project={path_a}"));
    assert_member_refused("publish unclaim by folder (member)", &r);
    assert_eq!(label_holder(held).as_deref(), Some(ws_a.as_str()), "the other workspace keeps it");
    let r = publish_subdomain(port, "claim", &member, &format!("label={free}&project={path_b}"));
    assert_member_refused("publish claim by folder (member)", &r);
    assert_eq!(label_holder(free), None, "nothing claimed");

    for (verb, label, ws, path) in [
        ("unclaim", held, &ws_a, &path_a),
        ("claim", held, &ws_b, &path_b),
        ("claim", free, &ws_b, &path_b),
    ] {
        for key in ["project", "project_path"] {
            for value in [ws.as_str(), path.as_str(), "%20", ""] {
                let r = publish_subdomain(port, verb, &member, &format!("label={label}&{key}={value}"));
                assert_member_refused(&format!("publish {verb} {label} with {key}='{value}' (member)"), &r);
            }
        }
    }
    let r = publish_subdomain(port, "claim", &member, &format!("label={free}&project={ws_b}&check=1"));
    assert_member_refused("publish claim check=1 (member)", &r);
    assert_eq!(label_holder(held).as_deref(), Some(ws_a.as_str()), "the other workspace keeps it");
    assert_eq!(label_holder(free), None, "nothing claimed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_publish_subdomain_routes_keep_agents_admins_and_the_owner() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let admin = add_login("msw_pub_admin", Role::Admin);
    let owner_login = add_login("msw_pub_owner", Role::Owner);
    let (agent_ws, passport) = agent_workspace("mswpubagent");
    let ws_a = workspace("mswpubma");

    // An agent's passport claims and releases its own workspace's label.
    let own = "msw-pub-agent";
    let r = http(port, "POST", &format!("/cli/publish/subdomain/claim?label={own}"), Some(&passport), Some(""));
    assert_eq!(r.status, 200, "agent claim: {}", r.body);
    assert_eq!(label_holder(own).as_deref(), Some(agent_ws.as_str()), "the agent's own workspace");
    let r = http(port, "POST", &format!("/cli/publish/subdomain/unclaim?label={own}"), Some(&passport), Some(""));
    assert_eq!(r.status, 200, "agent unclaim: {}", r.body);
    assert_eq!(r.json()["removed"], Value::Bool(true), "agent unclaim");
    assert_eq!(label_holder(own), None, "released by the agent");

    // Owner and Admin logins and the owner token name a workspace, as before.
    let label = "msw-pub-managed";
    for (who, token) in [("admin", admin.as_str()), ("owner login", owner_login.as_str()), ("owner token", OWNER_TOKEN)] {
        let r = publish_subdomain(port, "claim", token, &format!("label={label}&project={ws_a}"));
        assert_eq!(r.status, 200, "claim ({who}): {}", r.body);
        assert_eq!(label_holder(label).as_deref(), Some(ws_a.as_str()), "claimed ({who})");
        let r = publish_subdomain(port, "unclaim", token, &format!("label={label}&project={ws_a}"));
        assert_eq!(r.status, 200, "unclaim ({who}): {}", r.body);
        assert_eq!(r.json()["removed"], Value::Bool(true), "unclaim ({who})");
        assert_eq!(label_holder(label), None, "released ({who})");
    }
}
