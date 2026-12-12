//! Sessions in the Thread S2b: the roster's optional `model` (the last
//! model K2 knows a live session is on), and a Member login reading the
//! roster (the pane's only list), fail loud.

use super::*;
use crate::sidecar_routes::Caller;
use k2_core::connect_users::{self, Role};
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession, LabelSource, SandboxSpec};

fn website(scratch: &crate::test_support::Scratch) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::create(
        &conn,
        &id,
        "website",
        &scratch.path().to_string_lossy(),
        "#888888",
        0,
        0,
        None,
        None,
    )
    .expect("insert website");
    id
}

/// A live session that stays up (`sh -c 'sleep 60'`); `tail` lands after
/// the script as `$0 $1 …`, where a `--model` flag reads like a harness's.
fn live(cwd: &std::path::Path, tail: &[&str]) -> Arc<DaemonPtySession> {
    let mut args = vec!["-c".to_string(), "sleep 60".to_string()];
    args.extend(tail.iter().map(|s| s.to_string()));
    DaemonPtySession::spawn(DaemonPtyConfig {
        session_id: SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some("/bin/sh".to_string()),
        args,
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: LabelSource::Pty,
        sandbox: SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
    })
    .expect("spawn a live session")
}

fn main_row(project_id: &str) -> RosterRow {
    let roster = workspace_roster(project_id, &RosterOpts::default()).expect("roster");
    roster.rows.into_iter().find(|r| r.role == "main").expect("a live main row")
}

/// Registering a live session starts its activity watch, so a runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guard_roster_model_is_the_known_model_and_absent_otherwise() {
    let _db = k2_core::db::scoped_for_test();
    let scratch = crate::test_support::Scratch::new();
    let pid = website(&scratch);

    // No --model and no K2 switch: unknown, so the JSON has no key at all.
    let plain = live(scratch.path(), &[]);
    crate::v2_session_map::register(pid.clone(), plain.clone());
    let row = main_row(&pid);
    crate::v2_session_map::unregister(&pid);
    plain.kill();
    assert_eq!(row.model, None);
    let json = row.to_json();
    assert!(json.get("model").is_none(), "absent, not null: {json}");

    // The model its argv names.
    let flagged = live(scratch.path(), &["--model", "opus-test"]);
    let sid = flagged.session_id.to_string();
    crate::v2_session_map::register(pid.clone(), flagged.clone());
    let row = main_row(&pid);
    assert_eq!(row.model.as_deref(), Some("opus-test"));
    assert_eq!(row.to_json()["model"], "opus-test");

    // K2's last live switch wins over the argv.
    crate::session_model::note_switched(&sid, "sonnet-test");
    let row = main_row(&pid);
    crate::v2_session_map::unregister(&pid);
    flagged.kill();
    assert_eq!(row.model.as_deref(), Some("sonnet-test"));
    assert_eq!(row.to_json()["model"], "sonnet-test");
}

#[test]
fn guard_known_model_reads_both_flag_forms_and_ignores_an_empty_one() {
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let fresh = || SessionId::new().to_string();
    assert_eq!(crate::session_model::known_model(&fresh(), &args(&["--model=haiku-test"])).as_deref(), Some("haiku-test"));
    assert_eq!(crate::session_model::known_model(&fresh(), &args(&["--model", "a", "--model", "b"])).as_deref(), Some("b"), "the last flag wins");
    assert_eq!(crate::session_model::known_model(&fresh(), &args(&["--model="])), None);
    assert_eq!(crate::session_model::known_model(&fresh(), &args(&["--model"])), None);
    assert_eq!(crate::session_model::known_model(&fresh(), &args(&["--resume", "x"])), None);
}

#[test]
fn guard_a_member_can_read_the_roster() {
    let route = crate::routes::route_policy::lookup(crate::workspace_sessions_routes::ROSTER).expect("roster is classified");
    assert_eq!(route.get, Some(crate::routes::route_policy::Floor::Member), "the roster's floor is Member");
    crate::test_support::with_temp_home(|| {
        let owner = "roster-owner-token";
        connect_users::add_user("alice", "password123").expect("add alice");
        let member = connect_users::create_session("alice");
        assert_eq!(connect_users::validate_session_role(&member).map(|(_, r)| r), Some(Role::Member));
        let gate = crate::routes::route_policy::role_gate(
            "GET",
            crate::workspace_sessions_routes::ROSTER,
            &format!("token={member}"),
            owner,
        );
        assert!(gate.is_none(), "a Member passes the role gate: {:?}", gate.map(|r| r.body));
    });

    let _db = k2_core::db::scoped_for_test();
    let scratch = crate::test_support::Scratch::new();
    let pid = website(&scratch);
    let params = HashMap::from([("workspace".to_string(), pid.clone())]);
    let resp = crate::workspace_sessions_routes::handle(
        crate::workspace_sessions_routes::ROSTER,
        Caller::Login { username: "alice".to_string() },
        b"",
        &params,
        "test",
    );
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let v: Value = serde_json::from_str(&resp.body).expect("json");
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["workspace"]["id"], pid.as_str(), "{v}");
    assert!(v["sessions"].is_array(), "{v}");
}
