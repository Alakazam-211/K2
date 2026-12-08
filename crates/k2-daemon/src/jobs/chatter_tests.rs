//! Job notices in Chatter (the owner, 12-07), end to end on one workspace with
//! a pinned Thread: a job's add, a secret shared with it and its removal
//! land in Chatter and never on the Thread; a failed unattended run lands
//! on the Thread (once per streak); a message a job's run posts itself
//! stays on the Thread.

use std::collections::HashMap;

use k2_core::db::schema::WorkspaceSession;
use k2_core::jobs as store;
use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
use serde_json::Value;

use crate::vault::actor::{Channel, VaultCaller};

/// A workspace (a real folder, a handle) with a pinned Thread: `(id, handle)`.
fn workspace(label: &str) -> (String, String) {
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let dir = std::env::temp_dir().join(format!("k2-job-chatter-{label}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dunce::canonicalize(&dir).expect("canon").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("jc{label}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path]).expect("project");
    let session = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{session}"), &id, None, Some(&session), "claude", "system", "running").expect("pin");
    (id, handle)
}

fn agent(ws: &str) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(k2_vault::AgentActor { workspace_id: ws.into(), session_id: Some("s-jc".into()), shell: false, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some("s-jc".into()),
    }
}

fn jobs(route: &str, c: VaultCaller, body: &str) -> Value {
    let r = super::routes::handle(route, Ok(c), body.as_bytes(), &HashMap::new());
    assert_eq!(r.status, "200 OK", "{route}: {}", r.body);
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{route}: not JSON ({e}): {}", r.body))
}

fn collection(route: &str, handle: &str) -> Vec<Value> {
    let params: HashMap<String, String> = [("addr".to_string(), handle.to_string())].into();
    let r = crate::overlay_routes::dispatch(route, &params).expect(route);
    assert_eq!(r.status, "200 OK", "{route}: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    v["items"].as_array().expect("items").iter().map(|i| i["doc"].clone()).collect()
}

fn thread(handle: &str) -> Vec<Value> {
    collection("/cli/thread", handle)
}

fn chatter(handle: &str) -> Vec<Value> {
    collection("/cli/chatter", handle)
}

fn bodies(docs: &[Value]) -> Vec<String> {
    docs.iter().map(|d| d["body"].as_str().unwrap_or_default().to_string()).collect()
}

#[test]
fn a_jobs_add_share_and_removal_land_in_chatter_never_the_thread() {
    let _env = k2_core::test_env::lock();
    let (ws, handle) = workspace("life");
    let thread_before = thread(&handle).len();

    let out = jobs(super::routes::ADD, agent(&ws), r#"{"name":"collect","every":"15m","argv":["true"]}"#);
    assert_eq!((out["threadNote"].as_bool(), out["lineIn"].as_str()), (Some(true), Some("chatter")), "{out}");

    // The agent shares a workspace secret it set with its job.
    let v = crate::vault::ensure_test_vault();
    let mut put = PutRequest::new(Namespace::User, Scope::workspace(ws.clone()), "JC_SECRET_NAME", Kind::Password);
    put.default_delivery = Some(Delivery::Env);
    v.put(put, SecretBytes::from_slice(b"k2test-jc-value-4b1f"), &agent(&ws).actor).expect("put");
    let body = serde_json::json!({ "scope": "workspace", "workspace": ws, "name": "JC_SECRET_NAME", "to": "job:collect", "as": "env" });
    let r = crate::vault_routes::handle(crate::vault_routes::GRANT, Ok(agent(&ws)), body.to_string().as_bytes(), &HashMap::new(), "test");
    assert_eq!(r.status, "200 OK", "share: {}", r.body);

    let out = jobs(super::routes::REMOVE, agent(&ws), r#"{"name":"collect"}"#);
    assert_eq!(out["lineIn"], "chatter", "{out}");

    let lines = chatter(&handle);
    let texts = bodies(&lines);
    use k2_core::brand::PRODUCT_NAME;
    assert!(texts.iter().any(|t| t.starts_with(&format!("{PRODUCT_NAME}: job **collect** added by "))), "the add: {texts:?}");
    assert!(texts.iter().any(|t| t == &format!("{PRODUCT_NAME}: a secret was shared with job **collect** (env) by this workspace's agent.")), "the share: {texts:?}");
    assert!(texts.iter().any(|t| t.starts_with(&format!("{PRODUCT_NAME}: job **collect** removed by "))), "the removal: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("JC_SECRET_NAME") || t.contains("k2test-jc-value")), "Chatter never names the secret: {texts:?}");
    for d in lines.iter().filter(|d| d["via"] == super::chatter::VIA) {
        assert_eq!((d["from"].as_str(), d["senderKind"].as_str()), (Some(PRODUCT_NAME), Some("system")), "from the product: {d}");
    }
    assert_eq!(lines.iter().filter(|d| d["via"] == super::chatter::VIA).count(), 3, "one line each: {texts:?}");

    let after = thread(&handle);
    assert_eq!(after.len(), thread_before, "nothing new on the Thread: {:?}", bodies(&after));
    assert!(!bodies(&after).iter().any(|t| t.contains("collect")), "{:?}", bodies(&after));
    // The Access Audit still names the secret (Settings → Logs).
    let audited = k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .any(|l| l["event"] == "job-grant" && l["outcome"].as_str().is_some_and(|o| o.contains("collect JC_SECRET_NAME")));
    assert!(audited, "the share's audit row names the secret");
}

/// A run row for `job`, finished with `outcome` (`trigger`: schedule or
/// manual), then what the run says.
fn finish(job: &store::Job, outcome: &str, code: Option<i64>, trigger: &str, at: chrono::DateTime<chrono::Utc>) -> super::chatter::RunNote {
    let run_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_run(&conn, &run_id, &job.id, "running", trigger, None, "daemon", at).expect("run");
        store::finish_run(&conn, &run_id, outcome, code, 0, at).expect("finish");
    }
    super::chatter::run_finished(&job.id, &run_id)
}

#[test]
fn a_failed_run_lands_on_the_thread_once_and_working_again_in_chatter() {
    use super::chatter::RunNote;
    let _env = k2_core::test_env::lock();
    let (ws, handle) = workspace("fail");
    let out = jobs(super::routes::ADD, agent(&ws), r#"{"name":"nightly","every":"1m","argv":["false"]}"#);
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get(&conn, out["job"]["id"].as_str().expect("id")).expect("q").expect("job")
    };
    let t0 = chrono::Utc::now();
    let m = chrono::Duration::minutes;
    assert_eq!(finish(&job, "ok", Some(0), "schedule", t0), RunNote::Quiet);
    let before = thread(&handle).len();

    assert_eq!(finish(&job, "failed", Some(3), "schedule", t0 + m(1)), RunNote::Failed);
    assert_eq!(finish(&job, "failed", Some(3), "schedule", t0 + m(2)), RunNote::Quiet, "the next failure in a row is quiet");
    assert_eq!(finish(&job, "failed", Some(3), "manual", t0 + m(3)), RunNote::Quiet, "a run by hand never posts");

    let after = thread(&handle);
    assert_eq!(after.len(), before + 1, "one Thread line for the streak: {:?}", bodies(&after));
    let line = after.last().expect("the failure line");
    assert!(line["body"].as_str().is_some_and(|b| b.starts_with(&format!("{}: job **nightly** failed (exit 3).", k2_core::brand::PRODUCT_NAME))), "{line}");
    assert_eq!(line["systemNotice"]["kind"], "action", "it waits on a person (counts as unread): {line}");
    assert_eq!(line["systemNotice"]["code"], super::chatter::FAILED_CODE, "{line}");
    assert_eq!(line["systemNotice"]["subject"], "nightly", "{line}");
    assert_eq!(line["via"], "k2-job", "{line}");

    assert_eq!(finish(&job, "ok", Some(0), "schedule", t0 + m(4)), RunNote::WorksAgain);
    assert_eq!(thread(&handle).len(), before + 1, "working again is not a Thread line");
    let texts = bodies(&chatter(&handle));
    assert!(texts.iter().any(|t| t.starts_with(&format!("{}: job **nightly** works again", k2_core::brand::PRODUCT_NAME))), "{texts:?}");

    assert_eq!(finish(&job, "timeout", None, "schedule", t0 + m(5)), RunNote::Failed, "a new streak posts again");
    let last = thread(&handle).pop().expect("line");
    assert!(last["body"].as_str().is_some_and(|b| b.contains("ran past its") && b.contains("time limit")), "{last}");
}

/// What a job's run sends on purpose (`k2 thread` with the run's
/// passport) is its own post: it stays on the Thread.
#[test]
fn a_message_a_jobs_run_sends_stays_on_the_thread() {
    let _env = k2_core::test_env::lock();
    let (ws, handle) = workspace("own");
    let params: HashMap<String, String> = [
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string()),
        ("project_id".to_string(), ws.clone()),
        ("from".to_string(), handle.clone()),
    ]
    .into();
    let body = serde_json::json!({ "addr": handle, "text": "nightly report: 3 new orders" });
    let r = crate::overlay_routes::dispatch_post("/cli/thread/post", &params, body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(bodies(&thread(&handle)).iter().any(|t| t == "nightly report: 3 new orders"), "on the Thread");
    assert!(!bodies(&chatter(&handle)).iter().any(|t| t.contains("nightly report")), "not moved to Chatter");
}
