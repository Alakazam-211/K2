//! Plan 4b v6 in the daemon: a Claude spawn of a workspace that accepted
//! carries `--settings <const>` (both spawn paths, fenced or not, exec argv
//! only, in no log line), and a Claude started that way that stops at start
//! is told on its Thread, in words that never quote its screen. The "Claude"
//! is a fake (`K2_TEST_AGENT_SHIM_DIR`): it writes its argv to a file, then
//! prints a managed-policy refusal and exits 1, or stays running.
//!
//! **The managed-policy case (plan v6: "a policy file in the temp HOME, if
//! Claude honours one there; otherwise say so").** Claude Code reads its
//! managed policy only from a system path (`/etc/claude-code/managed-settings.json`
//! on Linux, `/Library/Application Support/ClaudeCode/managed-settings.json`
//! on a Mac), never from under HOME, and a compute node's tests run as an
//! ordinary user who can't (and mustn't) write there. So no daemon test
//! runs a real policy: the fake's refusal stands in for Claude's words. What
//! a real Claude does with the same key (`permissions.disableBypassPermissionsMode`)
//! in the temp HOME's own settings is the probe's `policy` row
//! (`tests/compute/claude_bypass_settings_probe.sh`). On 2.1.292 and
//! 2.1.337 Claude honours it there without exiting: it starts in manual
//! mode, no menu, so no stop at start and nothing stuck.

use super::*;
use k2_core::cli_folder_trust::bypass_consent::{self, SETTINGS_FLAG, SKIP_PROMPT_SETTINGS};
use k2_core::db::schema::WorkspaceSession;

/// What the fake Claude prints before it exits: Claude's kind of words and
/// a mark found nowhere else, so a test can look for either in the row.
const REFUSAL: &str = "Bypass Permissions mode is disabled by your organization's managed settings. screen-mark-7f3a91";
const ROW: &str = "Claude stopped at start.";

#[test]
fn the_row_says_claude_stopped_at_start_and_nothing_more() {
    assert_eq!(notice_text(Tool::Claude), ROW);
}

#[test]
fn only_a_spawn_with_the_pair_and_only_a_failing_exit_inside_the_window() {
    let interactive = vec!["--dangerously-skip-permissions".to_string()];
    let w = Watch::for_spawn("tab-x", Some("w-1"), &interactive).expect("a spawn with the pair is watched");
    let now = Instant::now();
    assert!(w.stopped_at_start(Some(1), now));
    assert!(!w.stopped_at_start(Some(0), now), "a clean exit says nothing");
    assert!(!w.stopped_at_start(None, now), "a session K2 ended (a signal) says nothing");
    assert!(!w.stopped_at_start(Some(1), now + START_WINDOW + Duration::from_secs(1)), "later is not at start");
    assert!(Watch::for_spawn("tab-x", None, &interactive).is_none(), "no pair, no watch");
    assert!(Watch::for_spawn("ws:hb:daily", Some("w-1"), &interactive).is_none(), "a heartbeat lane has its own notice");
    assert!(Watch::for_spawn("api-owner-1", Some("w-1"), &interactive).is_none());
    assert!(Watch::for_spawn("tab-x", Some("w-1"), &["--dangerously-skip-permissions".to_string(), "--print".to_string()]).is_none(), "a one-shot run");
}

/// A registered workspace with a pinned chat (its Thread), under the temp HOME.
fn workspace(home: &crate::test_support::TempHome, tag: &str) -> (String, String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let path = dunce::canonicalize(&dir).expect("canonical").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path],
    )
    .expect("insert project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    (id, path, handle)
}

/// The fake Claude: argv (NUL-separated) to `<dir>/argv-<n>`, the refusal, exit 1.
fn fake_claude(home: &crate::test_support::TempHome) -> (k2_core::test_env::EnvVar, std::path::PathBuf) {
    fake_claude_then(home, &format!("echo \"{REFUSAL}\"\nsleep 1\nexit 1"))
}

/// The fake Claude that writes its argv and stays running (until killed).
fn fake_claude_running(home: &crate::test_support::TempHome) -> (k2_core::test_env::EnvVar, std::path::PathBuf) {
    fake_claude_then(home, "exec cat")
}

/// The fake Claude: argv (NUL-separated) to `<dir>/argv-<n>`, then `rest`.
fn fake_claude_then(home: &crate::test_support::TempHome, rest: &str) -> (k2_core::test_env::EnvVar, std::path::PathBuf) {
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    let out = home.path().join("argv");
    std::fs::create_dir_all(&out).expect("argv dir");
    // `--help` is K2 asking the CLI what it takes (a sidecar's start), not a session.
    let script = format!("#!/bin/sh\n[ \"$1\" = \"--help\" ] && exit 0\nprintf '%s\\0' \"$@\" > \"{}/argv-$$\"\n{rest}\n", out.display());
    k2_core::test_env::write_executable(&dir.join("claude"), &script);
    (k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir), out)
}

/// The argv the fake was started with, once it wrote it.
fn argv_written(dir: &std::path::Path, before: &[std::path::PathBuf]) -> Vec<String> {
    for _ in 0..100 {
        let now: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| !before.contains(p)).collect();
        if let Some(p) = now.first() {
            std::thread::sleep(Duration::from_millis(100));
            let raw = std::fs::read(p).expect("argv");
            return raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the fake claude never started");
}

fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect()
}

/// K2's rows on `handle`'s Thread with the stop-at-start code.
fn stop_rows(handle: &str) -> Vec<serde_json::Value> {
    let params: std::collections::HashMap<String, String> = [("addr".to_string(), handle.to_string())].into_iter().collect();
    let Some(r) = crate::overlay_routes::dispatch("/cli/thread", &params) else {
        return Vec::new();
    };
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
    v["items"]
        .as_array()
        .map(|a| a.iter().filter(|i| i["doc"]["systemNotice"]["code"] == NOTICE_CODE).cloned().collect())
        .unwrap_or_default()
}

fn wait_for_row(handle: &str) -> serde_json::Value {
    for _ in 0..100 {
        if let Some(r) = stop_rows(handle).into_iter().next() {
            return r;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no stop-at-start row on {handle}'s Thread");
}

/// The row is K2's one plain line with "Open its terminal", and nothing the
/// fake printed is anywhere in it: not in its body, its notice or its
/// button, nor in anything else the Thread serves with it.
fn assert_plain_row(addr: &str, row: &serde_json::Value) {
    assert_eq!(row["doc"]["body"], ROW, "{row}");
    assert_eq!(row["doc"]["systemNotice"]["actions"][0]["id"], "open_terminal", "{row}");
    let params: std::collections::HashMap<String, String> = [("addr".to_string(), addr.to_string())].into_iter().collect();
    let served = crate::overlay_routes::dispatch("/cli/thread", &params).expect("the thread route").body;
    assert!(served.contains(ROW), "{served}");
    for screen in ["screen-mark-7f3a91", "Bypass Permissions", "managed settings"] {
        assert!(!row.to_string().contains(screen), "the row quotes the screen ({screen}): {row}");
        assert!(!served.contains(screen), "the Thread quotes the screen ({screen}): {served}");
    }
}

fn pair_at(args: &[String]) -> Option<usize> {
    args.iter().position(|a| a == SETTINGS_FLAG)
}

/// A spawn through `v2_spawn.rs` (a tab of `cwd`'s workspace): its session id.
fn v2_tab(cwd: &str) -> (String, String) {
    let agent = format!("tab-{}", uuid::Uuid::new_v4());
    let sid = v2_spawn_as(&agent, cwd);
    (agent, sid)
}

/// A spawn through `v2_spawn.rs` of the session `agent` in `cwd`, as its
/// caller names them: its session id.
fn v2_spawn_as(agent: &str, cwd: &str) -> String {
    let body = serde_json::json!({
        "agent_name": agent,
        "cwd": cwd,
        "command": "claude",
        "args": ["--dangerously-skip-permissions"],
    });
    let r = crate::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["sessionId"].as_str().unwrap_or_default().to_string()
}

/// The live session under `agent` until it is gone (the fake exited).
fn wait_gone(agent: &str) {
    for _ in 0..100 {
        if crate::v2_session_map::lookup_by_agent_name(agent).is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn kill(agent: &str) {
    if let Some(s) = crate::v2_session_map::unregister(agent) {
        s.kill();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_workspace_spawns_with_the_pair_and_a_stop_at_start_reaches_the_thread() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);

    // The pinned chat's path (spawn.rs), with the accept: exactly the pair,
    // byte-equal to the const, right after the bypass flag.
    let (id, path, handle) = workspace(&home, "bpa");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let started = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: id.clone(),
        project_id: Some(id.clone()),
        cwd: path.clone(),
        command: Some("claude".into()),
        args: Some(vec!["--dangerously-skip-permissions".into()]),
        cols: 120,
        rows: 40,
        ..Default::default()
    });
    assert!(started.is_ok(), "{:?}", started.err());
    let argv = argv_written(&out, &before);
    let i = pair_at(&argv).unwrap_or_else(|| panic!("no {SETTINGS_FLAG}: {argv:?}"));
    assert_eq!(argv[i - 1], "--dangerously-skip-permissions", "{argv:?}");
    assert_eq!(argv[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{argv:?}");
    assert_eq!(argv.iter().filter(|a| a.as_str() == SETTINGS_FLAG).count(), 1);
    let row = wait_for_row(&handle);
    assert_plain_row(&handle, &row);
    assert_eq!(row["doc"]["author"], serde_json::json!({"kind": "system", "login": "k2"}), "{row}");
    assert_eq!(stop_rows(&handle).len(), 1, "one row");
}

/// `v2_spawn.rs` (a Claude tab of a workspace whose accept stands): exactly
/// the pair after the bypass flag, and its stop at start reaches the Thread
/// its agent reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_workspace_spawned_through_v2_spawn_carries_the_pair_and_its_stop_reaches_its_thread() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (id, path, handle) = workspace(&home, "bpv");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let (_agent, sid) = v2_tab(&path);
    // While it runs: the Thread its agent reads (a tab of Claude is a
    // sidecar with its own Thread, else the workspace's).
    let thread = crate::cell_identity::sidecar_thread_addr(&id, &sid).unwrap_or_else(|| handle.clone());
    let argv = argv_written(&out, &before);
    let i = pair_at(&argv).unwrap_or_else(|| panic!("no {SETTINGS_FLAG}: {argv:?}"));
    assert_eq!(argv[i - 1], "--dangerously-skip-permissions", "{argv:?}");
    assert_eq!(argv[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{argv:?}");
    assert_eq!(argv.iter().filter(|a| a.as_str() == SETTINGS_FLAG).count(), 1, "{argv:?}");
    let row = wait_for_row(&thread);
    assert_plain_row(&thread, &row);
    assert_eq!(stop_rows(&thread).len(), 1, "one row");
}

/// A workspace with no accept: no pair, and a Claude that stops at start
/// posts nothing (the notice is for the bypass case only).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_without_the_accept_gets_no_pair_and_no_stop_at_start_notice() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (id, path, handle) = workspace(&home, "bpn");
    // A different workspace's accept never counts for this one.
    let (accepted, _, _) = workspace(&home, "bpy");
    bypass_consent::accept(&accepted, "rosita").expect("accept");

    // The pinned chat (spawn.rs).
    let before = files(&out);
    crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: id.clone(),
        project_id: Some(id.clone()),
        cwd: path.clone(),
        command: Some("claude".into()),
        args: Some(vec!["--dangerously-skip-permissions".into()]),
        cols: 120,
        rows: 40,
        ..Default::default()
    })
    .expect("spawn");
    let argv = argv_written(&out, &before);
    assert!(pair_at(&argv).is_none(), "no record, no option: {argv:?}");
    assert_eq!(argv[0], "--dangerously-skip-permissions", "{argv:?}");
    wait_gone(&id);

    // A tab (v2_spawn.rs).
    let before = files(&out);
    let (agent, sid) = v2_tab(&path);
    let thread = crate::cell_identity::sidecar_thread_addr(&id, &sid).unwrap_or_else(|| handle.clone());
    let argv = argv_written(&out, &before);
    assert!(pair_at(&argv).is_none(), "no record, no option: {argv:?}");
    wait_gone(&agent);

    // Both exited 1 within the window; a while later, still nothing.
    std::thread::sleep(Duration::from_secs(2));
    assert!(stop_rows(&handle).is_empty(), "no notice on the workspace's Thread: {:?}", stop_rows(&handle));
    assert!(stop_rows(&thread).is_empty(), "no notice on the tab's Thread: {:?}", stop_rows(&thread));
}

/// A folder inside an accepted workspace is no workspace's folder: a Claude
/// started there gets no pair, so its stop at start posts no row either.
/// The watch takes the spawn's own answer, never a look at the folder above.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_started_in_a_subfolder_gets_no_pair_and_posts_no_row() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (id, path, handle) = workspace(&home, "bps");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let sub = std::path::Path::new(&path).join("sub");
    std::fs::create_dir_all(&sub).expect("subfolder");
    let before = files(&out);
    let (agent, _) = v2_tab(&sub.to_string_lossy());
    let argv = argv_written(&out, &before);
    assert_eq!(argv[0], "--dangerously-skip-permissions", "in bypass mode: {argv:?}");
    assert!(pair_at(&argv).is_none(), "a subfolder isn't the workspace: {argv:?}");
    wait_gone(&agent);
    std::thread::sleep(Duration::from_secs(2));
    assert!(stop_rows(&handle).is_empty(), "no pair, no notice: {:?}", stop_rows(&handle));
}

/// `v2_spawn.rs`'s durable argv (the session's args, what a restart
/// replays) and its adoption meta never carry the pair; the exec argv does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_v2_durable_argv_never_carries_the_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _handle) = workspace(&home, "bpr");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let (agent, _sid) = v2_tab(&path);
    let argv = argv_written(&out, &before);
    assert!(pair_at(&argv).is_some(), "the exec argv carries it: {argv:?}");
    let live = crate::v2_session_map::lookup_by_agent_name(&agent).expect("live");
    assert!(pair_at(&live.args).is_none(), "session args are the durable argv: {:?}", live.args);
    assert!(!live.args.iter().any(|a| a.contains("skipDangerousModePermissionPrompt")), "{:?}", live.args);
    let meta = live.ptyd_meta().map(|m| m.to_string()).unwrap_or_default();
    assert!(!meta.contains(SETTINGS_FLAG) && !meta.contains("skipDangerousModePermissionPrompt"), "the adoption meta never carries it: {meta}");
    drop(live);
    kill(&agent);
}

/// Plan v6: "Fenced and unfenced spawns are the same." One accepted
/// workspace, its folder fence off then on: both spawns carry exactly the
/// pair. The fenced spawn starts through the exec helper (`<helper>
/// --agent-exec -- claude …`); here a stand-in helper that runs the rest of
/// its argv, so the test sees what the real helper would hand Claude. It
/// needs Landlock (the fence refuses to start without it): on a box with
/// none (a Mac, an old kernel) only the unfenced half runs, and it says so.
///
/// The home is a fresh folder in this checkout's `target/k2t/`, never in a
/// shared temp folder: a home under a system folder (`/tmp`, `/var`) makes
/// the fence list what sits beside it on the way down. Under the test temp
/// dir that was every other test's temp folder (tens of thousands in a full
/// run: nightly soak, every shuffled k2-daemon seed, 12-14/12-15), and right
/// under `/tmp` it was the machine's `/tmp` (2,414 rules on a busy compute
/// node, 12-16). Either way, past what a session start can carry, and
/// whether it was depended on the machine.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_and_unfenced_spawns_both_carry_the_pair() {
    let home = crate::test_support::TempHome::in_checkout();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _handle) = workspace(&home, "bpf");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let set_mode = |mode: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, id]).expect("isolation mode");
    };

    set_mode("off");
    let before = files(&out);
    let (agent, _) = v2_tab(&path);
    let unfenced = argv_written(&out, &before);
    kill(&agent);
    let i = pair_at(&unfenced).unwrap_or_else(|| panic!("unfenced: no {SETTINGS_FLAG}: {unfenced:?}"));
    assert_eq!(unfenced[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes());

    if let Err(why) = k2_core::agent_fence::landlock_abi() {
        eprintln!("fenced half skipped: {why}");
        return;
    }
    // The stand-in helper keeps the spec it was handed (the fence's view
    // is in it), then runs the rest of its argv.
    let helper = home.path().join("exec-helper");
    let spec = home.path().join("helper-spec.json");
    k2_core::test_env::write_executable(
        &helper,
        &format!(
            "#!/bin/sh\nprintf '%s' \"${}\" > \"{}\"\n[ \"$1\" = \"{}\" ] && shift\n[ \"$1\" = \"--\" ] && shift\nexec \"$@\"\n",
            k2_core::agent_fence::ENV_SPEC,
            spec.display(),
            k2_core::agent_fence::ARG
        ),
    );
    k2_core::agent_cgroup::set_exec_helper(helper);
    set_mode("fence");
    let before = files(&out);
    let (agent, _) = v2_tab(&path);
    let fenced = argv_written(&out, &before);
    kill(&agent);
    let handed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&spec).expect("the helper ran")).expect("spec json");
    assert!(handed["fence"].is_object(), "the second spawn was fenced: {handed}");
    let j = pair_at(&fenced).unwrap_or_else(|| panic!("fenced: no {SETTINGS_FLAG}: {fenced:?}"));
    assert_eq!(fenced[j + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{fenced:?}");
    assert_eq!((j, &fenced[j - 1]), (i, &unfenced[i - 1]), "the same place, after the bypass flag: {fenced:?} {unfenced:?}");
    assert_eq!(fenced.iter().filter(|a| a.as_str() == SETTINGS_FLAG).count(), 1, "{fenced:?}");
}

/// An accept is one workspace's. A worktree inside the accepted workspace's
/// folder that is **opened as a workspace of its own** has its own id and no
/// accept, so its Claude gets no pair, while the accepted workspace's own
/// tab does. (A sidecar K2 starts in a worktree is the workspace's own
/// session and does follow its accept.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_opened_as_its_own_workspace_gets_no_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _handle) = workspace(&home, "bpw");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let wt_dir = std::path::Path::new(&path).join(".worktrees").join("feature");
    std::fs::create_dir_all(&wt_dir).expect("worktree dir");
    let wt_path = dunce::canonicalize(&wt_dir).expect("canonical").to_string_lossy().into_owned();
    let wt_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let wt_handle = format!("bpwt{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![wt_id, wt_handle, wt_path],
        )
        .expect("insert worktree workspace");
    }

    let before = files(&out);
    let (wt_agent, _) = v2_tab(&wt_path);
    let argv = argv_written(&out, &before);
    kill(&wt_agent);
    assert!(pair_at(&argv).is_none(), "a worktree's spawn carries nothing of its parent's accept: {argv:?}");
    assert!(bypass_consent::read(&wt_id).expect("read").is_none(), "the worktree has no record of its own");

    // The accepted workspace's own tab still does.
    let before = files(&out);
    let (agent, _) = v2_tab(&path);
    let argv = argv_written(&out, &before);
    kill(&agent);
    assert!(pair_at(&argv).is_some(), "the accepted workspace's tab carries it: {argv:?}");
}

/// The rule `apply_to_spawn` states, on `spawn.rs`: the accept a session
/// starts under is its passport's workspace's, whatever folder it runs in.
/// Only A has accepted, so a pair means A's accept was used; the passport
/// must then name A. Reading either id from anywhere else fails a row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_accept_used_is_the_passports_workspaces_whatever_the_folder() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (a, a_path, _) = workspace(&home, "bpia");
    let (b, b_path, _) = workspace(&home, "bpib");
    bypass_consent::accept(&a, "rosita").expect("accept");
    let elsewhere = home.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("folder");
    let elsewhere = elsewhere.to_string_lossy().into_owned();
    // (the workspace named, the folder, the passport's workspace)
    for (named, cwd, passport) in [
        (Some(&a), &a_path, &a),
        (Some(&a), &elsewhere, &a),
        (Some(&a), &b_path, &a),
        (None, &a_path, &a),
        (Some(&b), &a_path, &b),
        (None, &b_path, &b),
    ] {
        let agent = format!("tab-{}", uuid::Uuid::new_v4());
        let before = files(&out);
        let started = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
            agent_name: agent.clone(),
            project_id: named.cloned(),
            cwd: cwd.clone(),
            command: Some("claude".into()),
            args: Some(vec!["--dangerously-skip-permissions".into()]),
            cols: 80,
            rows: 24,
            canonical_key: Some(agent.clone()),
            ..Default::default()
        })
        .expect("spawn");
        let argv = argv_written(&out, &before);
        let holds = crate::session_token::workspace_for_session(&started.session_id.to_string());
        kill(&agent);
        assert_eq!(holds.as_ref(), Some(passport), "the passport of {named:?} in {cwd}");
        assert_eq!(pair_at(&argv).is_some(), holds.as_ref() == Some(&a), "the pair follows the passport ({named:?} in {cwd}): {argv:?}");
    }
}

/// The same rule on `v2_spawn.rs`, where the caller names the session and
/// the folder apart: the pair goes on only when the folder's workspace is
/// the one the passport names. The pinned chat (the session named by the
/// workspace's id) and a tab in that folder still get it; one workspace's
/// id with the other's folder never does, whichever of the two accepted,
/// nor does a session whose folder is no workspace's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn through_v2_spawn_the_folder_and_the_passport_must_be_one_workspaces() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (a, a_path, _) = workspace(&home, "bpva");
    let (b, b_path, _) = workspace(&home, "bpvb");
    bypass_consent::accept(&a, "rosita").expect("accept");
    let elsewhere = home.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("folder");
    let elsewhere = elsewhere.to_string_lossy().into_owned();
    let tab = || format!("tab-{}", uuid::Uuid::new_v4());
    // Only A has accepted. (what it is, the session, the folder, the pair)
    for (what, agent, cwd, pair) in [
        ("A's pinned chat", a.clone(), &a_path, true),
        ("a tab of A", tab(), &a_path, true),
        ("B's id in A's folder", b.clone(), &a_path, false),
        ("A's id in B's folder", a.clone(), &b_path, false),
        ("B's pinned chat", b.clone(), &b_path, false),
        ("A's id in a folder of no workspace", a.clone(), &elsewhere, false),
        ("a tab in a folder of no workspace", tab(), &elsewhere, false),
    ] {
        let before = files(&out);
        let sid = v2_spawn_as(&agent, cwd);
        let argv = argv_written(&out, &before);
        let holds = crate::session_token::workspace_for_session(&sid);
        kill(&agent);
        assert_eq!(argv[0], "--dangerously-skip-permissions", "{what}: in bypass mode: {argv:?}");
        assert_eq!(pair_at(&argv).is_some(), pair, "{what}: {argv:?}");
        if pair {
            assert_eq!(holds.as_deref(), Some(a.as_str()), "{what}: the pair's accept is its passport's workspace's");
        }
    }
}

/// B's id in accepted A's folder: with no pair it isn't watched either, so
/// its stop at start posts on neither Thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_workspaces_session_in_an_accepted_folder_is_not_watched() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (a, a_path, a_handle) = workspace(&home, "bpna");
    let (b, _, b_handle) = workspace(&home, "bpnb");
    bypass_consent::accept(&a, "rosita").expect("accept");
    let before = files(&out);
    v2_spawn_as(&b, &a_path);
    let argv = argv_written(&out, &before);
    assert!(pair_at(&argv).is_none(), "{argv:?}");
    wait_gone(&b);
    std::thread::sleep(Duration::from_secs(2));
    assert!(stop_rows(&a_handle).is_empty() && stop_rows(&b_handle).is_empty(), "no pair, no notice");
}

/// The pinned chat as the Chat tab opens it through `v2_spawn.rs`: the
/// workspace's id and folder, no command (the daemon fills it in).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pinned_chat_opened_with_no_command_carries_its_workspaces_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _) = workspace(&home, "bpc");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let r = crate::v2_spawn::handle_v2_spawn(serde_json::json!({ "agent_name": id, "cwd": path }).to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let argv = argv_written(&out, &before);
    kill(&id);
    let i = pair_at(&argv).unwrap_or_else(|| panic!("no {SETTINGS_FLAG}: {argv:?}"));
    assert_eq!(argv[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{argv:?}");
}

/// Make `ws` a git repository on `main` with one commit, as `sidecar new
/// --worktree` needs.
fn make_repo(id: &str, path: &str) {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    std::fs::write(std::path::Path::new(path).join("a.txt"), "one\n").expect("file");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", rusqlite::params![uuid::Uuid::new_v4().to_string(), id])
        .expect("workspaces row");
}

/// `k2 sidecar new <name> --worktree` as the owner, through its route: the
/// answer (`address`, `sessionId`, `paneGroupId`).
fn new_worktree_sidecar(handle: &str, name: &str) -> serde_json::Value {
    let body = serde_json::json!({ "workspace": handle, "name": name, "harness": "claude", "worktree": true }).to_string();
    let r = crate::sidecar_routes::handle("/cli/sidecar/new", crate::sidecar_routes::Caller::Owner, body.as_bytes(), &std::collections::HashMap::new(), "test");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert!(v["worktree"]["dir"].is_string(), "it runs in a worktree of its own: {v}");
    v
}

/// A sidecar K2 starts in a worktree is its workspace's own session: with
/// the workspace's accept it carries the pair (its passport names the
/// workspace, its folder doesn't), and it is watched: its stop at start
/// reaches its own Thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_sidecar_of_an_accepted_workspace_carries_the_pair_and_is_watched() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (id, path, handle) = workspace(&home, "bpwa");
    make_repo(&id, &path);
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let made = new_worktree_sidecar(&handle, "feature");
    let holds = crate::session_token::workspace_for_session(made["sessionId"].as_str().expect("session"));
    let argv = argv_written(&out, &before);
    let i = pair_at(&argv).unwrap_or_else(|| panic!("no {SETTINGS_FLAG}: {argv:?}"));
    assert_eq!(argv[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{argv:?}");
    assert_eq!(holds.as_deref(), Some(id.as_str()), "its passport is the workspace's");
    let thread = made["address"].as_str().expect("address");
    let row = wait_for_row(thread);
    assert_plain_row(thread, &row);
    assert!(stop_rows(&handle).is_empty(), "told on its own Thread only");
}

/// The same sidecar of a workspace that hasn't accepted, while another one
/// has: no pair, and no row when it stops at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_sidecar_of_a_workspace_without_the_accept_gets_no_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);
    let (accepted, _, _) = workspace(&home, "bpwy");
    bypass_consent::accept(&accepted, "rosita").expect("accept");
    let (id, path, handle) = workspace(&home, "bpwn");
    make_repo(&id, &path);
    let before = files(&out);
    let made = new_worktree_sidecar(&handle, "feature");
    let argv = argv_written(&out, &before);
    assert!(argv.iter().any(|a| a == "--dangerously-skip-permissions"), "in bypass mode: {argv:?}");
    assert!(pair_at(&argv).is_none(), "another workspace's accept is not its own: {argv:?}");
    wait_gone(&format!("tab-{}", made["paneGroupId"].as_str().expect("pane group")));
    std::thread::sleep(Duration::from_secs(2));
    assert!(stop_rows(made["address"].as_str().expect("address")).is_empty() && stop_rows(&handle).is_empty(), "no pair, no notice");
}

/// "Ask again" while a Claude of the workspace runs: the running session
/// keeps the argv it was started with (nothing reaches into a live
/// process); the next spawn reads the record again and has no pair.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_ask_again_the_next_spawn_has_no_pair_and_a_running_one_is_left_as_it_started() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _handle) = workspace(&home, "bpk");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let before = files(&out);
    let (running, _) = v2_tab(&path);
    let first = argv_written(&out, &before);
    assert!(pair_at(&first).is_some(), "started with the pair: {first:?}");

    assert!(bypass_consent::remove(&id).expect("ask again").is_some(), "the record was there");
    assert!(crate::v2_session_map::lookup_by_agent_name(&running).is_some(), "the running session is left running");

    let before = files(&out);
    let (next, _) = v2_tab(&path);
    let second = argv_written(&out, &before);
    kill(&next);
    kill(&running);
    assert!(pair_at(&second).is_none(), "the next spawn after Ask again has no pair: {second:?}");
    assert!(!second.iter().any(|a| a.contains("skipDangerousModePermissionPrompt")), "{second:?}");
}

/// No log line carries the pair, at run time: the daemon's log (its
/// stderr) during an accepted spawn on both paths holds neither the
/// constant nor its key, only the flag's name.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_log_line_carries_the_pair_at_run_time() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude_running(&home);
    let (id, path, _handle) = workspace(&home, "bpl");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let capture = home.path().join("stderr.log");
    let (log, canonical, tab) = {
        let redirect = StderrTo::file(&capture);
        let before = files(&out);
        crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
            agent_name: id.clone(),
            project_id: Some(id.clone()),
            cwd: path.clone(),
            command: Some("claude".into()),
            args: Some(vec!["--dangerously-skip-permissions".into()]),
            cols: 80,
            rows: 24,
            ..Default::default()
        })
        .expect("spawn");
        let canonical = argv_written(&out, &before);
        let before = files(&out);
        let (agent, _) = v2_tab(&path);
        let tab = argv_written(&out, &before);
        kill(&agent);
        kill(&id);
        std::thread::sleep(Duration::from_millis(300));
        drop(redirect);
        (std::fs::read_to_string(&capture).expect("the captured log"), canonical, tab)
    };
    assert!(pair_at(&canonical).is_some() && pair_at(&tab).is_some(), "both spawns carried it: {canonical:?} {tab:?}");
    assert!(log.contains("[bypass-consent] workspace"), "the capture holds the daemon's log lines:\n{log}");
    assert!(!log.contains(SKIP_PROMPT_SETTINGS), "a log line carries the constant:\n{log}");
    assert!(!log.contains("skipDangerousModePermissionPrompt"), "a log line carries the key:\n{log}");
}

/// Points the process's stderr (fd 2, where `log_debug!` writes) at a file
/// until dropped. Each nextest test is its own process.
#[cfg(unix)]
struct StderrTo {
    saved: i32,
}

#[cfg(unix)]
impl StderrTo {
    fn file(path: &std::path::Path) -> StderrTo {
        use std::os::unix::io::AsRawFd;
        let f = std::fs::File::create(path).expect("capture file");
        // SAFETY: fd 2 and the file's fd are open; dup/dup2 only renumber.
        let saved = unsafe { libc::dup(2) };
        assert!(saved >= 0, "dup stderr");
        assert!(unsafe { libc::dup2(f.as_raw_fd(), 2) } >= 0, "dup2 stderr");
        StderrTo { saved }
    }
}

#[cfg(unix)]
impl Drop for StderrTo {
    fn drop(&mut self) {
        // SAFETY: `saved` is the dup of the original fd 2.
        unsafe {
            libc::dup2(self.saved, 2);
            libc::close(self.saved);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_durable_argv_never_carries_the_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    k2_core::test_env::write_executable(&dir.join("claude"), "#!/bin/sh\nexec cat\n");
    let _shim = k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir);
    let (id, path, _handle) = workspace(&home, "bpd");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let out = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: id.clone(),
        project_id: Some(id.clone()),
        cwd: path,
        command: Some("claude".into()),
        args: Some(vec!["--dangerously-skip-permissions".into()]),
        cols: 80,
        rows: 24,
        ..Default::default()
    })
    .expect("spawn");
    let live = crate::v2_session_map::lookup_by_agent_name(&id).expect("live");
    assert!(pair_at(&live.args).is_none(), "session args are the durable argv: {:?}", live.args);
    let meta = live.ptyd_meta().map(|m| m.to_string()).unwrap_or_default();
    assert!(!meta.contains(SETTINGS_FLAG), "the adoption meta never carries it: {meta}");
    let _ = out;
    if let Some(s) = crate::v2_session_map::unregister(&id) {
        s.kill();
    }
}

/// No log line carries the pair: in `spawn.rs` the exec argv is logged
/// before the pair is added, and in `v2_spawn.rs` nothing after the add
/// logs the exec argv (only the durable argv is read after it).
#[test]
fn no_log_line_carries_the_pair() {
    let spawn = include_str!("spawn.rs");
    let logged = spawn.find("[daemon/spawn] v2 exec canonical_key=").expect("the exec log line");
    let added = spawn.find("bypass_consent::apply_to_spawn(").expect("the add");
    assert!(logged < added, "spawn.rs logs the exec argv before the pair is added");
    let v2 = include_str!("v2_spawn.rs");
    let added = v2.find("bypass_consent::apply_to_spawn(").expect("the add");
    let rest = &v2[added..];
    let end = rest.find("\n}\n").unwrap_or(rest.len());
    let after = &rest[..end];
    for (i, _) in after.match_indices("log_debug!(") {
        let call = &after[i..after[i..].find(");").map_or(after.len(), |e| i + e)];
        assert!(!call.contains("cfg.args"), "v2_spawn.rs logs the exec argv after the add: {call}");
    }
}
