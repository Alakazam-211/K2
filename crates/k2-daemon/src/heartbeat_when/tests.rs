//! Wake-when heartbeats in the daemon (prd-heartbeat-when-v1 §9 "daemon
//! unit"): the pair's add/edit (one transaction, the refusals), the job
//! passport rule, the `paired_check` refusals, and a check run's result,
//! hold and cooldown. No agent is ever woken here (the integration pass
//! does that, headless).

use std::collections::HashMap;

use chrono::Utc;
use k2_core::db::schema::AgentHeartbeat;
use k2_core::heartbeats::checks;
use serde_json::Value;

use super::routes::{intercept, job_guard};
use crate::session_token::HookPrincipal;

fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A registered workspace with a WAKEUP-less folder. (path, project id)
fn workspace(label: &str) -> (String, String) {
    k2_core::db::init_for_tests();
    let dir = std::env::temp_dir().join(format!("k2-hbw-{label}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("scripts")).expect("mkdir");
    let path = dunce::canonicalize(&dir).expect("canon").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'hbw', ?2)", rusqlite::params![id, path]).expect("project");
    (path, id)
}

fn body(r: crate::cli_response::CliResponse) -> (String, Value) {
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
    (r.status.to_string(), v)
}

fn add(path: &str, extra: &[(&str, &str)]) -> (String, Value) {
    let mut p = params(&[("name", "n"), ("when", "exit 1")]);
    for (k, v) in extra {
        p.insert(k.to_string(), v.to_string());
    }
    body(intercept("/cli/heartbeat/add", path, &p).expect("add is the pair's"))
}

fn row(id: &str, name: &str) -> Option<AgentHeartbeat> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    AgentHeartbeat::get_by_name(&conn, id, name).expect("query")
}

fn job(id: &str, name: &str) -> Option<k2_core::jobs::Job> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::jobs::get_by_name(&conn, id, name).expect("query")
}

#[test]
fn add_makes_the_heartbeat_its_check_job_and_the_pairing_in_one_go() {
    let (path, id) = workspace("add");
    let (status, v) = add(&path, &[("checkEvery", "5m"), ("cooldown", "30m"), ("instructions", "Read what it found.")]);
    assert_eq!(status, "200 OK", "{v}");
    let hb = row(&id, "n").expect("heartbeat row");
    assert_eq!((hb.frequency.as_str(), hb.spec_json.as_str(), hb.enabled), ("when", "{}", true));
    let j = job(&id, "n.when").expect("check job");
    assert_eq!(j.argv, vec!["sh".to_string(), "-c".into(), "exit 1".into()]);
    assert_eq!(j.schedule, k2_core::jobs::Schedule::Every(300));
    assert_eq!(j.timeout_secs, checks::DEFAULT_TIMEOUT_SECS, "the 1m default time limit");
    let c = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        checks::get(&conn, &hb.id).expect("q").expect("pairing")
    };
    assert_eq!((c.job_id.as_str(), c.cooldown_secs, c.fail_after, c.kind.as_str()), (j.id.as_str(), 1800, 3, "shell"));
    let text: Vec<String> = serde_json::from_value(v["text"].clone()).expect("text lines");
    assert_eq!(text[0], "Created wake-when heartbeat: n");
    assert!(text[1].starts_with("Check:      exit 1, every 5m (time limit 1m), as job n.when"), "{text:?}");
    assert!(text[2].ends_with("at most once per 30m"), "{text:?}");
    assert_eq!(v["when"]["job"], "n.when");
    assert_eq!(v["when"]["scheduleText"], "Checks every 5m");
    assert_eq!(v["waitReason"], "waiting_for_check");
    // The list carries the same `when` object.
    let (_, list) = body(intercept("/cli/heartbeat/list", &path, &params(&[])).expect("list"));
    let listed = list.as_array().expect("rows").iter().find(|r| r["name"] == "n").expect("listed").clone();
    assert_eq!(listed["when"]["cooldownSecs"], 1800);
    assert!(listed["when"]["lines"][0].as_str().expect("line").starts_with("    when: exit 1 finds something (cooldown 30m)"));
}

#[test]
fn add_refuses_a_clock_a_long_name_a_name_clash_and_bad_flags_and_leaves_nothing() {
    let (path, id) = workspace("refuse");
    let (s, v) = add(&path, &[("frequency", "daily"), ("spec", r#"{"time":"09:00"}"#)]);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").starts_with("A wake-when heartbeat has no clock"));
    let long = "a".repeat(60);
    let (s, v) = body(intercept("/cli/heartbeat/add", &path, &params(&[("name", &long), ("when", "true")])).expect("add"));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    for (k, bad) in [("cooldown", "8d"), ("timeout", "11m"), ("failAfter", "0"), ("checkEvery", "10s")] {
        let (s, v) = add(&path, &[(k, bad)]);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{k}={bad}: {v}");
    }
    let (s, v) = add(&path, &[("whenFile", "scripts/x.sh")]);
    assert_eq!(v["error"]["code"], "usage", "both --when and --when-file: {s} {v}");
    assert!(row(&id, "n").is_none(), "no heartbeat row after a refusal");
    // A plain job already named n.when: 409, and no heartbeat row.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::insert(
            &conn,
            k2_core::jobs::NewJob {
                workspace_id: id.clone(),
                name: "n.when".into(),
                schedule: k2_core::jobs::Schedule::Every(900),
                argv: vec!["true".into()],
                cwd: String::new(),
                timeout_secs: 60,
                created_by: "owner".into(),
            },
            Utc::now(),
        )
        .expect("plain job");
    }
    let (s, v) = add(&path, &[]);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("job_exists")), "{v}");
    assert!(row(&id, "n").is_none(), "the clash left no heartbeat row");
    // A flag that goes with --when, without it.
    let (s, v) = body(intercept("/cli/heartbeat/add", &path, &params(&[("name", "m"), ("frequency", "daily"), ("cooldown", "5m")])).expect("add"));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
}

#[cfg(unix)]
#[test]
fn a_when_file_must_be_an_executable_inside_the_workspace() {
    use std::os::unix::fs::PermissionsExt;
    let (path, id) = workspace("file");
    let script = std::path::Path::new(&path).join("scripts/check.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 1\n").expect("script");
    let (_, v) = add(&path, &[("when", ""), ("whenFile", "scripts/check.sh")]);
    // `when` given (even empty) and `whenFile`: one or the other.
    assert_eq!(v["error"]["code"], "usage", "{v}");
    let p = params(&[("name", "f"), ("whenFile", "scripts/check.sh")]);
    let (_, v) = body(intercept("/cli/heartbeat/add", &path, &p).expect("add"));
    assert!(v["error"]["hint"].as_str().expect("hint").contains("chmod +x scripts/check.sh"), "{v}");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let (s, v) = body(intercept("/cli/heartbeat/add", &path, &p).expect("add"));
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(job(&id, "f.when").expect("job").argv, vec!["./scripts/check.sh".to_string()]);
    assert_eq!(v["when"]["command"], "scripts/check.sh");
    assert_eq!(v["when"]["kind"], "file");
    let outside = params(&[("name", "g"), ("whenFile", "/bin/sh")]);
    let (_, v) = body(intercept("/cli/heartbeat/add", &path, &outside).expect("add"));
    assert!(v["error"]["hint"].as_str().expect("hint").contains("inside the workspace"), "{v}");
}

#[test]
fn edit_changes_the_check_and_keeps_the_two_kinds_apart() {
    let (path, id) = workspace("edit");
    add(&path, &[]);
    let (s, v) = body(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "n"), ("checkEvery", "1h"), ("failAfter", "5")])).expect("edit"));
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(job(&id, "n.when").expect("job").schedule, k2_core::jobs::Schedule::Every(3600));
    assert_eq!(v["when"]["failAfter"], 5);
    let (s, v) = body(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "n"), ("frequency", "daily")])).expect("edit"));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    // A clock heartbeat with --when: usage, and nothing changed.
    crate::heartbeat_routes::dispatch_get(
        "/cli/heartbeat/add",
        &path,
        &params(&[("name", "clock"), ("frequency", "daily"), ("spec", r#"{"time":"09:00"}"#)]),
    )
    .expect("clock add");
    let (s, v) = body(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "clock"), ("when", "true")])).expect("edit"));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    assert_eq!(row(&id, "clock").expect("row").frequency, "daily");
    // A clock heartbeat's own edits are the heartbeat routes' (not ours).
    assert!(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "clock"), ("instructions", "x")])).is_none());
}

fn as_job<R>(ws: &str, job: &str, f: impl FnOnce() -> R) -> R {
    crate::caller_workspace::with_request_principal(
        Some(HookPrincipal { workspace_uuid: ws.to_string(), agent_address: format!("job:{job}") }),
        f,
    )
}

#[test]
fn a_job_passport_may_fire_and_read_but_never_change_heartbeats() {
    let (path, id) = workspace("passport");
    add(&path, &[]);
    for write in [
        "/cli/heartbeat/add",
        "/cli/heartbeat/edit",
        "/cli/heartbeat/archive",
        "/cli/heartbeat/enable",
        "/cli/heartbeat/rename",
        "/cli/heartbeat/restart",
        "/cli/heartbeat/set-session",
        "/cli/heartbeat/check",
        "/cli/heartbeat/reminder/add",
        "/cli/heartbeat/reminder/snooze",
    ] {
        let r = as_job(&id, "plain", || job_guard(write, &params(&[("name", "n")]))).unwrap_or_else(|| panic!("{write} admitted a job"));
        let (s, v) = body(r);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("job_cannot_manage_heartbeats")), "{write}: {v}");
    }
    for read in ["/cli/heartbeat/list", "/cli/heartbeat/show", "/cli/heartbeat/status", "/cli/heartbeat/reminder/list"] {
        assert!(as_job(&id, "plain", || job_guard(read, &params(&[("name", "n")]))).is_none(), "{read} is a read");
    }
    // A plain job may fire any heartbeat; a check never its own.
    assert!(as_job(&id, "plain", || job_guard("/cli/heartbeat/fire", &params(&[("name", "n")]))).is_none());
    let (s, v) = body(as_job(&id, "n.when", || job_guard("/cli/heartbeat/fire", &params(&[("name", "n")]))).expect("refused"));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("check_fires_itself")), "{v}");
    assert!(as_job(&id, "n.when", || job_guard("/cli/heartbeat/fire", &params(&[("name", "other")]))).is_none(), "another heartbeat is fine");
    // Not a job: no opinion.
    assert!(job_guard("/cli/heartbeat/add", &params(&[("name", "n")])).is_none());
}

#[test]
fn the_check_job_is_changed_through_its_heartbeat_only() {
    let (path, id) = workspace("paired");
    add(&path, &[]);
    let agent = crate::vault::actor::VaultCaller {
        actor: k2_vault::Actor::Agent(k2_vault::AgentActor { workspace_id: id.clone(), session_id: Some("s-1".into()), shell: false, vault_manage: false }),
        channel: crate::vault::actor::Channel::Plain,
        session_id: Some("s-1".into()),
    };
    for route in [crate::jobs::routes::EDIT, crate::jobs::routes::ENABLE, crate::jobs::routes::DISABLE, crate::jobs::routes::REMOVE, crate::jobs::routes::PAUSE, crate::jobs::routes::RESUME] {
        let r = crate::jobs::routes::handle(route, Ok(agent.clone()), br#"{"name":"n.when","every":"5m"}"#, &HashMap::new());
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!((r.status, v["error"]["code"].as_str()), ("409 Conflict", Some("paired_check")), "{route}: {v}");
        assert!(v["error"]["hint"].as_str().expect("hint").contains("heartbeat edit n"), "{v}");
    }
    let r = crate::jobs::routes::handle(crate::jobs::routes::SHOW, Ok(agent), b"", &params(&[("name", "n.when")]));
    assert_eq!(r.status, "200 OK", "show works: {}", r.body);
    assert!(job(&id, "n.when").is_some());
}

/// A check run through the runner's hooks, without a process: `begin`, the
/// tee, `finished`, `on_result`.
fn run_check(job: &k2_core::jobs::Job, out: &str, outcome: &str, exit: Option<i64>) -> String {
    let run_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::insert_run(&conn, &run_id, &job.id, "running", "schedule", None, "daemon", Utc::now()).expect("run row");
    }
    let c = super::run::begin(job, &run_id, "schedule").expect("a paired job");
    c.tee.lock().push(out.as_bytes());
    let f = super::run::finished(&run_id, outcome, exit).expect("a check");
    assert_eq!(f.job_outcome, k2_core::heartbeats::checks::job_outcome(outcome, exit));
    super::run::on_result(f);
    run_id
}

fn check_row(id: &str) -> checks::Check {
    let db = k2_core::db::shared();
    let conn = db.lock();
    checks::for_heartbeat(&conn, id, "n").expect("q").expect("pair").1
}

fn fires(id: &str, decision: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = ?1 AND schedule_name = 'n' AND mode = 'when' AND decision = ?2",
        rusqlite::params![id, decision],
        |r| r.get(0),
    )
    .expect("count")
}

#[test]
fn a_check_run_stamps_its_result_and_a_find_waits_out_the_cooldown() {
    let (path, id) = workspace("runs");
    add(&path, &[("instructions", "Look.")]);
    let job = job(&id, "n.when").expect("job");
    let run = run_check(&job, "noise", "failed", Some(1));
    let c = check_row(&id);
    assert_eq!((c.last_result.as_deref(), c.last_exit, c.held_text.as_deref()), (Some("nothing"), Some(1), None));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let r: Option<String> = conn.query_row("SELECT check_result FROM job_runs WHERE id = ?1", rusqlite::params![run], |r| r.get(0)).expect("q");
        assert_eq!(r.as_deref(), Some("nothing"));
        // The agent woke a minute ago: the cooldown (10m) holds a find.
        checks::stamp_woke(&conn, &c.heartbeat_id, Utc::now() - chrono::Duration::seconds(60)).expect("woke");
    }
    run_check(&job, "3 new messages\n", "ok", Some(0));
    let c = check_row(&id);
    assert_eq!(c.last_result.as_deref(), Some("found"));
    let held = c.held_text.clone().expect("held");
    assert!(held.starts_with("[check n found something at ") && held.ends_with("3 new messages"), "{held}");
    assert_eq!(c.held_why.as_deref(), Some(checks::WHY_COOLDOWN));
    assert_eq!(fires(&id, "fired"), 0, "nobody was woken during the cooldown");
    // A second find joins the first.
    run_check(&job, "1 more\n", "ok", Some(0));
    let c = check_row(&id);
    assert!(c.held_text.as_deref().is_some_and(|h| h.contains("3 new messages") && h.ends_with("1 more")), "{:?}", c.held_text);
    // Failures under fail_after: one check_failed row at the first.
    run_check(&job, "", "failed", Some(2));
    run_check(&job, "", "timeout", None);
    let c = check_row(&id);
    assert_eq!(c.consecutive_failures, 2);
    assert_eq!(fires(&id, checks::DECISION_CHECK_FAILED), 1, "a row at 1, not at 2");
    // An interrupted run is neutral.
    run_check(&job, "", "interrupted", None);
    assert_eq!(check_row(&id).consecutive_failures, 2);
    // Nothing new ends the streak.
    run_check(&job, "", "ok", Some(0));
    assert_eq!(check_row(&id).consecutive_failures, 0);
    let (_, shown) = body(intercept("/cli/heartbeat/show", &path, &params(&[("name", "n")])).expect("show"));
    assert_eq!(shown["when"]["held"]["why"], "cooldown", "{shown}");
    assert!(shown["when"]["held"]["until"].is_string(), "held.until: the cooldown's end: {shown}");
}

#[test]
fn a_dry_run_changes_nothing() {
    let (path, id) = workspace("dry");
    add(&path, &[]);
    let job = job(&id, "n.when").expect("job");
    let rx = super::run::expect(&job.id, true);
    let run_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::insert_run(&conn, &run_id, &job.id, "running", "manual", None, "owner", Utc::now()).expect("run row");
    }
    let c = super::run::begin(&job, &run_id, "manual").expect("paired");
    c.tee.lock().push(b"found it\n");
    super::run::on_result(super::run::finished(&run_id, "ok", Some(0)).expect("check"));
    let o = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the waiter hears");
    assert!(o.dry_run);
    assert_eq!(o.verdict, checks::Verdict::Found("found it".into()));
    assert_eq!(o.release, None);
    let c = check_row(&id);
    assert_eq!((c.last_check_at, c.held_text, c.last_found_at), (None, None, None), "a try touches nothing");
}

#[test]
fn purge_removes_the_job_and_the_pairing_archive_keeps_them() {
    let (path, id) = workspace("purge");
    add(&path, &[]);
    let (s, _) = body(intercept("/cli/heartbeat/archive", &path, &params(&[("name", "n")])).expect("archive"));
    assert_eq!(s, "200 OK");
    assert!(job(&id, "n.when").is_some(), "archive keeps the job");
    assert!(super::run::slot_off(&job(&id, "n.when").expect("job")), "an archived pair's slots don't run");
    crate::heartbeat_routes::dispatch_get("/cli/heartbeat/unarchive", &path, &params(&[("name", "n")])).expect("unarchive");
    assert!(!super::run::slot_off(&job(&id, "n.when").expect("job")));
    let (s, v) = body(intercept("/cli/heartbeat/remove", &path, &params(&[("name", "n")])).expect("remove"));
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["job"], "n.when");
    assert!(row(&id, "n").is_none() && job(&id, "n.when").is_none(), "the pair is gone");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM heartbeat_checks WHERE project_id = ?1", rusqlite::params![id], |r| r.get(0))
        .expect("count");
    assert_eq!(left, 0);
}

/// Steward 1, no door around jobs: a Member login may use the heartbeat
/// routes (their floor is Member) but may not make a job, so a wake-when
/// add, edit or check is refused with the jobs routes' own refusal.
/// Bite: the refusal is the one `/cli/jobs/add` gives that caller.
#[test]
fn a_caller_who_cant_add_a_job_cant_add_a_check_either() {
    let (path, id) = workspace("member");
    add(&path, &[]);
    let user = format!("hbw-member-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let new = k2_core::connect_users::NewLogin { role: None, must_change_password: false, shares: Default::default(), fixed_password: false };
    k2_core::connect_users::add_user_with_role(&user, "k2test-Member-pw-0f3a9b", None, None, &new).expect("member login");
    let as_member = |route: &str, p: HashMap<String, String>| {
        crate::heartbeat_routes::with_request_actor(Some(format!("user:{user}")), || intercept(route, &path, &p)).expect("ours")
    };
    let jobs = crate::jobs::routes::handle(
        crate::jobs::routes::ADD,
        crate::vault::actor::from_caller(crate::sidecar_routes::Caller::Login { username: user.clone() }, None),
        br#"{"name":"x","every":"15m","argv":["true"]}"#,
        &params(&[("workspace", id.as_str())]),
    );
    let jobs: Value = serde_json::from_str(&jobs.body).expect("json");
    for (route, p) in [
        ("/cli/heartbeat/add", params(&[("name", "m"), ("when", "true")])),
        ("/cli/heartbeat/edit", params(&[("name", "n"), ("cooldown", "5m")])),
        ("/cli/heartbeat/check", params(&[("name", "n"), ("dryRun", "1")])),
    ] {
        let (s, v) = body(as_member(route, p));
        assert_eq!(s, "403 Forbidden", "{route}: {v}");
        assert_eq!(v["error"]["code"], jobs["error"]["code"], "{route}: the jobs routes' refusal: {v} vs {jobs}");
        assert_eq!(v["error"]["hint"], jobs["error"]["hint"], "{route}: the jobs routes' words");
    }
    assert!(row(&id, "m").is_none(), "nothing made");
    assert_eq!(job(&id, "n.when").expect("job").schedule, k2_core::jobs::Schedule::Every(checks::DEFAULT_CHECK_EVERY_SECS), "nothing changed");
    // An App pass is no job writer either.
    let (s, _) = body(
        crate::heartbeat_routes::with_request_actor(Some("app:guest".into()), || {
            intercept("/cli/heartbeat/add", &path, &params(&[("name", "g"), ("when", "true")]))
        })
        .expect("ours"),
    );
    assert_eq!(s, "403 Forbidden");
}

/// Steward 2: pairing gives the check job no secret, and a rename moves its
/// grants (keyed by the job's id) and says so, never silently.
#[test]
fn a_check_job_has_no_secret_until_granted_and_a_rename_says_where_its_grants_went() {
    use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    let _env = k2_core::test_env::lock();
    let v = crate::vault::ensure_test_vault();
    let (path, id) = workspace("grants");
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(id.clone()), "IMAP_PASS", Kind::Generic);
    r.default_delivery = Some(Delivery::Env);
    v.put(r, SecretBytes::from_slice(b"k2test-imap-9c41"), &Actor::Owner).expect("put");
    add(&path, &[]);
    let j = job(&id, "n.when").expect("job");
    assert!(crate::jobs::routes::job_grants(&j).is_empty(), "paired, not granted");
    let mut env = HashMap::new();
    crate::vault::spawn::materialize_job(&mut env, &id, &j.id, &j.name, &format!("job-{}", uuid::Uuid::new_v4()));
    assert!(!env.contains_key("IMAP_PASS"), "the workspace's secret doesn't reach a check: {env:?}");
    v.grant(
        GrantRequest {
            selector: k2_vault::Selector::user(Scope::workspace(id.clone()), "IMAP_PASS"),
            consumer: Consumer::job(&id, &j.id),
            delivery: Delivery::Env,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        &Actor::Owner,
    )
    .expect("grant");
    let (s, out) = body(intercept("/cli/heartbeat/rename", &path, &params(&[("from", "n"), ("to", "m")])).expect("ours"));
    assert_eq!(s, "200 OK", "{out}");
    assert_eq!(out["checkJob"], "m.when");
    assert_eq!(out["grantsMoved"], serde_json::json!(["IMAP_PASS"]), "the reply names the grants that moved");
    assert!(job(&id, "n.when").is_none(), "no job keeps the old name");
    let moved = job(&id, "m.when").expect("renamed job");
    assert_eq!(moved.id, j.id, "the same job, so the same grants");
    let names: Vec<String> = crate::jobs::routes::job_grants(&moved).iter().map(|g| g["secret"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(names, vec!["IMAP_PASS".to_string()]);
    // A name another job holds: refused, visibly, and nothing moves.
    add(&path, &[("name", "k")]);
    let (s, out) = body(intercept("/cli/heartbeat/rename", &path, &params(&[("from", "m"), ("to", "k")])).expect("ours"));
    assert_ne!(s, "200 OK", "{out}");
    assert!(job(&id, "m.when").is_some());
}

/// Steward 4: A's check fires B and B's check fires A. `check_fires_itself`
/// only catches A to A; the agent's hourly wake budget stops the loop: each
/// fire past it is refused (409 wake_budget, an `agent_cap` row), and the
/// person is told once.
#[test]
fn checks_that_fire_each_other_stop_at_the_wake_budget() {
    let (path, id) = workspace("loop");
    add(&path, &[("name", "a")]);
    add(&path, &[("name", "b")]);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Job fires count as automatic wakes; spend the hour with them.
        for i in 0..i64::from(k2_core::wake_budget::AGENT_WAKES_PER_HOUR) {
            let at = Utc::now() - chrono::Duration::seconds(30 + i);
            conn.execute(
                "INSERT INTO heartbeat_fires (project_id, fired_at, mode, decision, schedule_name, actor) VALUES (?1, ?2, 'daily', 'fired', 'b', 'job:a.when')",
                rusqlite::params![id, at.to_rfc3339()],
            )
            .expect("fire row");
        }
        assert!(!k2_core::wake_budget::has_room(&conn, &id, Utc::now().timestamp()).expect("room"), "a job's fires count");
    }
    for (job_name, target) in [("a.when", "b"), ("b.when", "a"), ("a.when", "b")] {
        let r = as_job(&id, job_name, || intercept("/cli/heartbeat/fire", &path, &params(&[("name", target)]))).expect("a job's fire is ours");
        let (s, v) = body(r);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("wake_budget")), "{job_name} → {target}: {v}");
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let capped: i64 = conn
        .query_row("SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = ?1 AND decision = 'agent_cap'", rusqlite::params![id], |r| r.get(0))
        .expect("count");
    assert_eq!(capped, 3, "each refused fire is recorded");
    let fired: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = ?1 AND decision = 'fired' AND schedule_name IN ('a', 'b') AND actor LIKE 'job:%' AND mode <> 'daily'",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(fired, 0, "no fire went through past the budget");
    drop(conn);
    // The person is told, once an hour per heartbeat.
    let lines: Vec<String> = k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == "heartbeat-when-loop")
        .filter_map(|l| l["outcome"].as_str().map(str::to_string))
        .filter(|o| o.contains(&path))
        .collect();
    assert_eq!(lines.iter().filter(|o| o.ends_with(" b")).count(), 1, "one line for b, though it was refused twice: {lines:?}");
    assert_eq!(lines.iter().filter(|o| o.ends_with(" a")).count(), 1, "{lines:?}");
}

/// A rename changes the name only: one that also carries what runs (the
/// check's command, its folder) or a schedule is refused, and nothing moves.
#[test]
fn a_rename_that_also_changes_what_runs_is_refused() {
    let (path, id) = workspace("rename-only");
    add(&path, &[]);
    for (k, v) in [("when", "rm -rf ."), ("whenFile", "scripts/x.sh"), ("cwd", "scripts"), ("checkEvery", "1m"), ("frequency", "daily")] {
        let (s, out) = body(intercept("/cli/heartbeat/rename", &path, &params(&[("from", "n"), ("to", "m"), (k, v)])).expect("ours"));
        assert_eq!((s.as_str(), out["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{k}: {out}");
    }
    assert!(row(&id, "n").is_some() && row(&id, "m").is_none(), "not renamed");
    assert_eq!(job(&id, "n.when").expect("job").argv, vec!["sh".to_string(), "-c".into(), "exit 1".into()], "the command is as it was");
    let (s, out) = body(intercept("/cli/heartbeat/rename", &path, &params(&[("from", "n"), ("to", "m")])).expect("ours"));
    assert_eq!(s, "200 OK", "a name-only rename works: {out}");
}

/// The check's edit is a job edit: a new command asks for the check's
/// secrets again, a schedule edit keeps them.
#[test]
fn a_check_edit_that_changes_what_runs_asks_for_its_secrets_again() {
    use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    let _env = k2_core::test_env::lock();
    let v = crate::vault::ensure_test_vault();
    let (path, id) = workspace("check-edit-grants");
    add(&path, &[]);
    let j = job(&id, "n.when").expect("job");
    let mut put = PutRequest::new(Namespace::User, Scope::workspace(id.clone()), "WW_TOKEN", Kind::Password);
    put.default_delivery = Some(Delivery::Env);
    v.put(put, SecretBytes::from_slice(b"k2test-ww-token-81f2"), &Actor::Owner).expect("put");
    v.grant(
        GrantRequest {
            selector: k2_vault::Selector::user(Scope::workspace(id.clone()), "WW_TOKEN"),
            consumer: Consumer::job(&id, &j.id),
            delivery: Delivery::Env,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        &Actor::Owner,
    )
    .expect("grant");
    let (s, out) = body(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "n"), ("checkEvery", "1h")])).expect("ours"));
    assert_eq!(s, "200 OK", "{out}");
    assert_eq!(out["grantsSuspended"], serde_json::json!([]), "a schedule edit keeps the secret: {out}");
    assert_eq!(crate::jobs::routes::job_grants(&j).len(), 1);
    let (s, out) = body(intercept("/cli/heartbeat/edit", &path, &params(&[("name", "n"), ("when", "exit 0")])).expect("ours"));
    assert_eq!(s, "200 OK", "{out}");
    assert_eq!(out["grantsSuspended"][0]["secret"], "WW_TOKEN", "{out}");
    assert!(crate::jobs::routes::job_grants(&j).is_empty(), "the share is off the job until a person confirms it");
    assert!(out["text"].as_array().expect("text").iter().any(|l| l.as_str().is_some_and(|l| l.contains("confirm them again"))), "{out}");
}
