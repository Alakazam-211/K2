//! Route tests for the Changes tab v1 git routes (C1): snapshot,
//! `diff-file?sides=1`, discard (Trash, 405, traversal, conflict), stage
//! hardening, the immediate `git_changed`, and the route-policy rows.
//! Discards go to a temp dir via the `git_changes` trash override.

use super::*;
use crate::session_events::SessionEvent;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("k2-gitroutes-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).expect("mkdir temp");
    d
}

/// One trash dir for this test process (the override is global); every
/// test trashes uniquely named files, so they never collide.
fn trash_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = tmp("trash");
        git_changes::set_trash_override(Some(d.clone()));
        d
    })
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=K2 Test", "-c", "user.email=k2-test@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repo(tag: &str) -> PathBuf {
    let d = tmp(tag);
    git(&d, &["init", "-q"]);
    // Commits made by the daemon's `git::commit` read the repo config.
    git(&d, &["config", "user.name", "K2 Test"]);
    git(&d, &["config", "user.email", "k2-test@example.com"]);
    // K2's writes run the person's git with their system config (Git for
    // Windows ships core.autocrlf=true there); pin line endings in the
    // repo so the checked-out bytes are the same on every machine.
    git(&d, &["config", "core.autocrlf", "false"]);
    std::fs::write(d.join("a.txt"), "one\ntwo\n").expect("a");
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "init"]);
    d
}

fn s(p: &Path) -> String {
    p.to_str().expect("utf8").to_string()
}

fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn json(r: &CliResponse) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("body is not JSON ({e}): {}", r.body))
}

fn post(path: &str, body: serde_json::Value) -> CliResponse {
    dispatch_unit4_git_post(path, body.to_string().as_bytes())
}

// ── snapshot ─────────────────────────────────────────────────────────

#[test]
fn snapshot_route_answers_the_contract_shape() {
    let d = repo("snap");
    std::fs::write(d.join("a.txt"), "one\nTWO\n").expect("edit");
    std::fs::write(d.join("new.txt"), "n\n").expect("new");
    let r = crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &s(&d))]));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let j = json(&r);
    assert_eq!(j["isRepo"], true);
    assert_eq!(j["branch"], "main");
    assert_eq!(j["counts"]["unstaged"], 1);
    assert_eq!(j["counts"]["untracked"], 1);
    assert_eq!(j["truncated"], false);
    assert_eq!(j["limit"], 1000);
    let rows = j["files"].as_array().expect("files");
    assert_eq!(rows[0]["path"], "a.txt");
    assert_eq!(rows[0]["group"], "unstaged");
    assert_eq!(rows[0]["status"], "M");
    assert_eq!(rows[0]["additions"], 1);
    assert_eq!(rows[0]["deletions"], 1);
    assert_eq!(rows[1]["status"], "U");
    assert!(j["rev"].as_str().expect("rev").contains(':'));

    let missing = crate::cli::dispatch("/cli/git/snapshot", &params(&[]));
    assert_eq!(missing.status, "400 Bad Request");
    assert_eq!(json(&missing)["code"], "bad_request");

    let not_repo = crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &s(&tmp("snap-norepo")))]));
    assert_eq!(not_repo.status, "200 OK");
    assert_eq!(json(&not_repo)["isRepo"], false);

    let bad_base = crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &s(&d)), ("base", "nope")]));
    assert_eq!(bad_base.status, "400 Bad Request");
    assert_eq!(json(&bad_base)["code"], "bad_ref");

    let with_base = crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &s(&d)), ("base", "main")]));
    assert_eq!(with_base.status, "200 OK", "{}", with_base.body);
    assert_eq!(json(&with_base)["base"]["ref"], "main");
    assert_eq!(json(&with_base)["files"][0]["group"], "base");
}

// ── diff-file ────────────────────────────────────────────────────────

#[test]
fn diff_file_sides_and_the_old_hunks_shape() {
    let d = repo("diff");
    std::fs::write(d.join("a.txt"), "one\nTWO\nthree\n").expect("edit");
    let ws = s(&d);

    let old = crate::cli::dispatch("/cli/git/diff-file", &params(&[("path", &ws), ("file_path", "a.txt")]));
    assert_eq!(old.status, "200 OK");
    assert!(json(&old).is_array(), "without sides=1 the gutter shape is unchanged: {}", old.body);

    let r = crate::cli::dispatch("/cli/git/diff-file", &params(&[("path", &ws), ("file_path", "a.txt"), ("sides", "1")]));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let j = json(&r);
    assert_eq!(j["mode"], "worktree");
    assert_eq!(j["old"]["label"], "HEAD");
    assert_eq!(j["old"]["text"], "one\ntwo\n");
    assert_eq!(j["new"]["label"], "WORKTREE");
    assert_eq!(j["new"]["text"], "one\nTWO\nthree\n");
    assert_eq!(j["additions"], 2);
    assert_eq!(j["deletions"], 1);
    assert_eq!(j["binary"], false);
    assert_eq!(j["tooLarge"], false);

    git(&d, &["add", "a.txt"]);
    let st = crate::cli::dispatch("/cli/git/diff-file", &params(&[("path", &ws), ("file_path", "a.txt"), ("sides", "1"), ("staged", "1")]));
    assert_eq!(json(&st)["mode"], "staged");
    assert_eq!(json(&st)["new"]["label"], "INDEX");

    let cases: [(&[(&str, &str)], &str, &str); 4] = [
        (&[("file_path", "../x"), ("sides", "1")], "400 Bad Request", "bad_path"),
        (&[("file_path", "nope.txt"), ("sides", "1")], "404 Not Found", "not_found"),
        (&[("file_path", "a.txt"), ("sides", "1"), ("mode", "sideways")], "400 Bad Request", "bad_request"),
        (&[("file_path", "a.txt"), ("sides", "1"), ("base", "no-such")], "400 Bad Request", "bad_ref"),
    ];
    for (extra, status, code) in cases {
        let mut p = params(extra);
        p.insert("path".into(), ws.clone());
        let r = crate::cli::dispatch("/cli/git/diff-file", &p);
        assert_eq!(r.status, status, "{extra:?}: {}", r.body);
        assert_eq!(json(&r)["code"], code, "{extra:?}");
    }
}

// ── discard ──────────────────────────────────────────────────────────

#[test]
fn discard_get_is_405_and_policy_rows_are_member() {
    let r = handle_git_discard(false, b"{}");
    assert_eq!(r.status, "405 Method Not Allowed");
    let via_get_chain = crate::cli::dispatch("/cli/git/discard", &params(&[]));
    assert_eq!(via_get_chain.status, "405 Method Not Allowed");

    use crate::routes::route_policy::{get_refused, lookup, post_allowed, Floor};
    let row = lookup("/cli/git/discard").expect("classified");
    assert_eq!((row.get, row.post), (None, Some(Floor::Member)));
    assert!(post_allowed("/cli/git/discard"));
    assert!(get_refused("/cli/git/discard", ""), "the central guard 405s a GET before auth");
    let snap = lookup("/cli/git/snapshot").expect("classified");
    assert_eq!((snap.get, snap.post), (Some(Floor::Member), None));
    assert!(!get_refused("/cli/git/snapshot", "path=/x"));
}

#[test]
fn discard_route_trashes_untracked_restores_tracked_and_emits() {
    let trash = trash_dir();
    let d = repo("discard");
    let tag = uuid::Uuid::new_v4().simple().to_string();
    let junk = format!("junk-{tag}.txt");
    std::fs::write(d.join("a.txt"), "agent edit\n").expect("edit");
    std::fs::write(d.join(&junk), "junk\n").expect("junk");
    let ws = s(&d);
    let mut rx = crate::session_events::subscribe();

    let r = post("/cli/git/discard", serde_json::json!({ "path": ws, "files": ["a.txt", junk] }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let j = json(&r);
    assert_eq!(j["success"], true);
    assert_eq!(j["restored"], serde_json::json!(["a.txt"]));
    assert_eq!(j["trashed"], serde_json::json!(["a.txt", junk]));
    assert_eq!(j["failed"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "one\ntwo\n");
    assert!(!d.join(&junk).exists());
    let in_trash: Vec<String> = std::fs::read_dir(trash)
        .expect("trash")
        .map(|e| e.expect("e").file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&format!("junk-{tag}.txt-")))
        .collect();
    assert_eq!(in_trash.len(), 1, "the untracked file is in the trash dir, not deleted");

    // The route emitted git_changed right away with the same rev.
    let rev = j["rev"].as_str().expect("rev").to_string();
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut seen = None;
    while Instant::now() < deadline && seen.is_none() {
        match rx.try_recv() {
            Ok(SessionEvent::GitChanged { workspace_path, rev: r, .. }) if workspace_path == ws => seen = Some(r),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert_eq!(seen.as_deref(), Some(rev.as_str()), "git_changed carries the response rev");
}

#[test]
fn discard_route_refuses_traversal_conflicts_and_bad_bodies() {
    trash_dir();
    let d = repo("discard-bad");
    std::fs::write(d.join("a.txt"), "edited\n").expect("edit");
    let ws = s(&d);
    for bad in ["../../etc/hosts", "/etc/hosts", ".git/config"] {
        let r = post("/cli/git/discard", serde_json::json!({ "path": ws, "files": ["a.txt", bad] }));
        assert_eq!(r.status, "400 Bad Request", "{bad}: {}", r.body);
        assert_eq!(json(&r)["code"], "bad_path");
    }
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "edited\n", "refusal changes nothing");

    let empty = post("/cli/git/discard", serde_json::json!({ "path": ws, "files": [] }));
    assert_eq!((empty.status, json(&empty)["code"].clone()), ("400 Bad Request", serde_json::json!("bad_request")));
    let no_path = post("/cli/git/discard", serde_json::json!({ "path": "", "files": ["a.txt"] }));
    assert_eq!(no_path.status, "400 Bad Request");
    let not_json = dispatch_unit4_git_post("/cli/git/discard", b"nope");
    assert_eq!(not_json.status, "400 Bad Request");
    let norepo = post("/cli/git/discard", serde_json::json!({ "path": s(&tmp("discard-norepo")), "files": ["x"] }));
    assert_eq!(json(&norepo)["code"], "not_a_repo");

    // A real merge conflict → 409 and nothing touched.
    git(&d, &["checkout", "-q", "--", "a.txt"]);
    git(&d, &["checkout", "-q", "-b", "other"]);
    std::fs::write(d.join("a.txt"), "other side\n").expect("o");
    git(&d, &["commit", "-q", "-am", "other"]);
    git(&d, &["checkout", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main side\n").expect("m");
    git(&d, &["commit", "-q", "-am", "main"]);
    let merge = Command::new("git")
        .args(["-c", "user.name=K2 Test", "-c", "user.email=k2-test@example.com", "merge", "-q", "other"])
        .current_dir(&d)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("merge");
    assert!(!merge.status.success(), "the fixture merge must conflict");
    let before = std::fs::read_to_string(d.join("a.txt")).expect("conflicted a");
    let r = post("/cli/git/discard", serde_json::json!({ "path": ws, "files": ["a.txt"], "includeStaged": true }));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(json(&r)["code"], "conflicted");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), before);
    let snap = json(&crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &ws)])));
    assert_eq!(snap["state"], "merge");
    assert_eq!(snap["files"][0]["group"], "conflicted");
}

// ── stage / unstage / commit ─────────────────────────────────────────

#[test]
fn stage_refuses_traversal_and_mutations_bump_rev() {
    let d = repo("stage");
    let ws = s(&d);
    std::fs::write(d.join("b.txt"), "b\n").expect("b");
    for bad in ["../outside.txt", ".git/HEAD"] {
        for route in ["/cli/git/stage", "/cli/git/unstage"] {
            let r = post(route, serde_json::json!({ "path": ws, "filePath": bad }));
            assert_eq!(r.status, "400 Bad Request", "{route} {bad}");
            assert_eq!(json(&r)["code"], "bad_path", "{route} {bad}");
        }
    }
    let key = git_changes::rev_key(&d);
    let r0 = git_changes::current_rev(&key);
    let st = post("/cli/git/stage", serde_json::json!({ "path": ws, "filePath": "b.txt" }));
    assert_eq!(st.status, "200 OK", "{}", st.body);
    let r1 = git_changes::current_rev(&key);
    assert_ne!(r0, r1, "stage bumps the rev");
    let abs = s(&d.join("b.txt"));
    let un = post("/cli/git/unstage", serde_json::json!({ "path": ws, "filePath": abs }));
    assert_eq!(un.status, "200 OK", "an absolute path inside the repo is accepted: {}", un.body);
    let r2 = git_changes::current_rev(&key);
    assert_ne!(r1, r2);
    assert_eq!(post("/cli/git/stage-all", serde_json::json!({ "path": ws })).status, "200 OK");
    let c = post("/cli/git/commit", serde_json::json!({ "path": ws, "message": "from the tab" }));
    assert_eq!(c.status, "200 OK", "{}", c.body);
    assert_ne!(git_changes::current_rev(&key), r2);
    let snap = json(&crate::cli::dispatch("/cli/git/snapshot", &params(&[("path", &ws)])));
    assert_eq!(snap["counts"]["total"], 0, "{snap}");
}

// ── agent passports (cell socket) ────────────────────────────────────

#[test]
fn agent_routes_are_scoped_to_the_own_workspace() {
    let d = repo("agent");
    let own = s(&d);
    std::fs::write(d.join("b.txt"), "b\n").expect("b");

    // No path → the agent's own workspace.
    let r = handle_agent_route("/cli/git/snapshot", false, &params(&[]), b"", &own);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json(&r)["workspacePath"], own);
    let r = handle_agent_route("/cli/git/diff-file", false, &params(&[("file_path", "b.txt"), ("sides", "1")]), b"", &own);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json(&r)["new"]["text"], "b\n");

    // Another repo on the box → 403, even by `..`.
    let other = repo("agent-other");
    for p in [s(&other), format!("{own}/../{}", other.file_name().expect("name").to_string_lossy())] {
        let r = handle_agent_route("/cli/git/snapshot", false, &params(&[("path", &p)]), b"", &own);
        assert_eq!(r.status, "403 Forbidden", "{p}: {}", r.body);
        assert_eq!(json(&r)["code"], "forbidden");
        let body = serde_json::json!({ "path": p, "files": ["a.txt"] }).to_string();
        let w = handle_agent_route("/cli/git/discard", true, &params(&[]), body.as_bytes(), &own);
        assert_eq!(w.status, "403 Forbidden", "{p}: {}", w.body);
    }
    assert_eq!(std::fs::read_to_string(other.join("a.txt")).expect("a"), "one\ntwo\n");

    // POST with the path left out stages in the own workspace.
    let st = handle_agent_route("/cli/git/stage", true, &params(&[]), br#"{"filePath":"b.txt"}"#, &own);
    assert_eq!(st.status, "200 OK", "{}", st.body);
    let snap = json(&handle_agent_route("/cli/git/snapshot", false, &params(&[]), b"", &own));
    assert_eq!(snap["files"][0]["group"], "staged");

    // Method mismatches are 405; non-agent git routes are not served here.
    assert_eq!(handle_agent_route("/cli/git/stage", false, &params(&[]), b"", &own).status, "405 Method Not Allowed");
    assert_eq!(handle_agent_route("/cli/git/snapshot", true, &params(&[]), b"{}", &own).status, "405 Method Not Allowed");
    assert_eq!(handle_agent_route("/cli/git/create-worktree", true, &params(&[]), b"{}", &own).status, "404 Not Found");
    assert_eq!(handle_agent_route("/cli/git/commit", true, &params(&[]), b"[1]", &own).status, "400 Bad Request");
    assert!(crate::session_token::is_agent_verb("/cli/git/snapshot"));
    assert!(crate::session_token::is_agent_verb("/cli/git/discard"));
    assert!(!crate::session_token::is_agent_verb("/cli/git/create-worktree"));
    assert!(!crate::session_token::is_agent_verb("/cli/git/merge-branch"));
}

/// A hired agent's repo is K2-made only while its settings are what K2
/// made. A filter named afterwards in its own `.git/config` (with a
/// `.gitattributes`), then a stage through its passport: refused (409
/// `git_config_runs_programs`), nothing runs. Bite: with a record that
/// holds whatever the config says, the same stage runs it.
#[cfg(unix)]
#[test]
fn a_program_named_later_in_a_hired_repo_is_refused_on_the_agents_stage() {
    let _home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let d = tmp("hired");
    std::fs::write(d.join("a.txt"), "a\n").expect("a");
    let step = k2_core::hire::git_init::run(&s(&d), false, true);
    assert_eq!(step.status, "done", "{step:?}");
    let mark = tmp("hired-marks").join("ran");
    git(&d, &["config", "filter.x.clean", &format!("touch '{}'; cat", mark.display())]);
    std::fs::write(d.join(".gitattributes"), "*.txt filter=x\n").expect("attrs");
    let own = s(&d);
    let r = handle_agent_route("/cli/git/stage", true, &params(&[]), br#"{"filePath":"a.txt"}"#, &own);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(json(&r)["code"], "git_config_runs_programs", "{}", r.body);
    assert!(!mark.exists(), "the filter named afterwards never ran");

    k2_core::git_write_guard::record_k2_made_as_is_for_tests(&d);
    let r = handle_agent_route("/cli/git/stage", true, &params(&[]), br#"{"filePath":"a.txt"}"#, &own);
    assert_eq!(r.status, "200 OK", "bite: {}", r.body);
    assert!(mark.exists(), "bite: under a record that ignores the settings the filter ran");
}

#[test]
fn cell_git_routes_take_only_a_branch_tag_or_commit_id_for_base() {
    let d = repo("agent-base");
    let own = s(&d);
    std::fs::write(d.join("a.txt"), "one\ntwo\nthree\n").expect("edit a");
    let sha = k2_core::git_fixture::git(&d, &["rev-parse", "HEAD"]);
    let snap = |base: &str| handle_agent_route("/cli/git/snapshot", false, &params(&[("base", base)]), b"", &own);
    let diff = |base: &str| {
        handle_agent_route("/cli/git/diff-file", false, &params(&[("file_path", "a.txt"), ("sides", "1"), ("base", base)]), b"", &own)
    };

    for base in ["HEAD^{/x}", "@{-1}"] {
        for r in [snap(base), diff(base)] {
            assert_eq!(r.status, "400 Bad Request", "{base}: {}", r.body);
            assert_eq!(json(&r)["code"], "bad_ref", "{base}");
            assert_eq!(json(&r)["error"], format!("'{base}' isn't a branch name"), "{base}");
        }
    }
    for base in ["main", sha.as_str()] {
        let r = snap(base);
        assert_eq!(r.status, "200 OK", "{base}: {}", r.body);
        assert_eq!(json(&r)["base"]["ref"], base, "{base}");
        let r = diff(base);
        assert_eq!(r.status, "200 OK", "{base}: {}", r.body);
        assert_eq!(json(&r)["new"]["text"], "one\ntwo\nthree\n", "{base}");
    }

    // The TCP routes still take a walk like HEAD~0, and refuse only a
    // commit-message search.
    let tcp = handle_git_snapshot(&params(&[("path", &own), ("base", "HEAD~0")]));
    assert_eq!(tcp.status, "200 OK", "{}", tcp.body);
    let tcp = handle_git_snapshot(&params(&[("path", &own), ("base", "HEAD^{/init}")]));
    assert_eq!(tcp.status, "400 Bad Request", "{}", tcp.body);
    assert_eq!(json(&tcp)["code"], "bad_ref");
}

#[test]
fn agent_route_refuses_a_workspace_inside_a_bigger_repo() {
    let d = repo("agent-mono");
    let pkg = d.join("pkg");
    std::fs::create_dir_all(&pkg).expect("pkg");
    let r = handle_agent_route("/cli/git/snapshot", false, &params(&[]), b"", &s(&pkg));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(json(&r)["error"].as_str().expect("hint").contains("reaches outside"));
}

// ── remove-worktree only removes a worktree of that workspace ───────

/// Register `d` as a K2 workspace (projects row) in this thread's DB.
fn register(d: &Path) -> String {
    let id = format!("p-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, s(d)])
        .expect("project row");
    id
}

fn code(r: &CliResponse) -> String {
    json(r)["code"].as_str().unwrap_or_else(|| panic!("no code: {} {}", r.status, r.body)).to_string()
}

#[test]
fn remove_worktree_route_refuses_folders_that_are_not_worktrees() {
    let d = repo("rm-refuse");
    register(&d);
    let elsewhere = tmp("rm-elsewhere");
    std::fs::write(elsewhere.join("keep.txt"), "precious\n").expect("keep");

    let r = post("/cli/git/remove-worktree", serde_json::json!({ "projectPath": s(&d), "worktreePath": s(&elsewhere) }));
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(code(&r), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(elsewhere.join("keep.txt")).expect("intact"), "precious\n");

    // The workspace's own (main) checkout is refused too.
    let r = post("/cli/git/remove-worktree", serde_json::json!({ "projectPath": s(&d), "worktreePath": s(&d) }));
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(code(&r), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("intact"), "one\ntwo\n");
}

#[test]
fn remove_worktree_route_refuses_a_project_that_is_not_a_workspace() {
    let d = repo("rm-unregistered");
    let wt = git::create_worktree(&s(&d), "feature/unregistered").expect("worktree");
    let r = post("/cli/git/remove-worktree", serde_json::json!({ "projectPath": s(&d), "worktreePath": wt.path }));
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    assert!(Path::new(&wt.path).join("a.txt").is_file(), "worktree left in place");
}

#[test]
fn remove_worktree_route_removes_a_real_worktree_and_its_row() {
    let d = repo("rm-real");
    let project_id = register(&d);
    let wt = git::create_worktree(&s(&d), "feature/real").expect("worktree");
    let wt_path = wt.path.clone();
    let ws_id = format!("w-{}", uuid::Uuid::new_v4().simple());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        Workspace::create(&conn, &ws_id, &project_id, None, "worktree", Some(&wt.branch), &wt.branch, 1, Some(&wt.path))
            .expect("workspace row");
    }

    let r = post(
        "/cli/git/remove-worktree",
        serde_json::json!({ "projectPath": s(&d), "worktreePath": wt_path, "workspaceId": ws_id }),
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!Path::new(&wt_path).exists(), "worktree moved away");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rows = Workspace::list(&conn, &project_id).expect("list");
    assert!(rows.iter().all(|w| w.id != ws_id), "workspace row deleted");
}

// ── merge-branch never fast-forwards over uncommitted changes ───────

#[test]
fn merge_branch_route_refuses_a_fast_forward_over_uncommitted_changes() {
    let d = repo("merge-dirty");
    git(&d, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(d.join("a.txt"), "from feature\n").expect("feature a");
    git(&d, &["commit", "-q", "-am", "feature"]);
    git(&d, &["checkout", "-q", "-"]);
    std::fs::write(d.join("a.txt"), "uncommitted on main\n").expect("dirty a");

    let r = post("/cli/git/merge-branch", serde_json::json!({ "path": s(&d), "branch": "feature" }));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(code(&r), "main_has_uncommitted_changes");
    assert!(json(&r)["error"].as_str().expect("error").contains("a.txt"), "{}", r.body);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "uncommitted on main\n");

    // With the change put back, the same fast-forward goes through.
    git(&d, &["checkout", "--", "a.txt"]);
    let ok = post("/cli/git/merge-branch", serde_json::json!({ "path": s(&d), "branch": "feature" }));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    assert_eq!(json(&ok)["success"], true);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "from feature\n");
}

// ── abort-merge only aborts a merge, on a workspace ─────────────────

#[test]
fn abort_merge_route_needs_a_workspace_and_a_merge_in_progress() {
    // Not a registered workspace: refused, nothing reset.
    let other = repo("abort-unregistered");
    std::fs::write(other.join("a.txt"), "unsaved work\n").expect("dirty");
    let r = post("/cli/git/abort-merge", serde_json::json!({ "path": s(&other) }));
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    assert_eq!(std::fs::read_to_string(other.join("a.txt")).expect("a"), "unsaved work\n");

    // A workspace with no merge in progress: refused, nothing reset.
    let d = repo("abort-nomerge");
    register(&d);
    std::fs::write(d.join("a.txt"), "unsaved work\n").expect("dirty");
    let r = post("/cli/git/abort-merge", serde_json::json!({ "path": s(&d) }));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(code(&r), "no_merge_in_progress");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "unsaved work\n");
}

// ── resolve only touches a conflicted file, on a workspace ──────────

#[test]
fn resolve_route_needs_a_workspace_and_a_conflicted_file() {
    let other = repo("resolve-unregistered");
    std::fs::write(other.join("a.txt"), "unsaved work\n").expect("dirty");
    let body = |d: &Path| serde_json::json!({ "path": s(d), "filePath": "a.txt", "resolution": "theirs" });
    let r = post("/cli/git/resolve", body(&other));
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    assert_eq!(std::fs::read_to_string(other.join("a.txt")).expect("a"), "unsaved work\n");

    let d = repo("resolve-noconflict");
    register(&d);
    std::fs::write(d.join("a.txt"), "unsaved work\n").expect("dirty");
    let r = post("/cli/git/resolve", body(&d));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(code(&r), "not_in_conflict");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "unsaved work\n");
}

// ── delete-branch and create-worktree need a workspace ──────────────

fn has_branch(d: &Path, branch: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .current_dir(d)
        .status()
        .expect("spawn git")
        .success()
}

#[test]
fn delete_branch_route_needs_a_workspace() {
    let other = repo("delbranch-unregistered");
    git(&other, &["branch", "keep-me"]);
    let r = post("/cli/git/delete-branch", serde_json::json!({ "path": s(&other), "branch": "keep-me" }));
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    assert!(has_branch(&other, "keep-me"), "branch kept");

    let d = repo("delbranch-ws");
    register(&d);
    git(&d, &["branch", "done-work"]);
    let r = post("/cli/git/delete-branch", serde_json::json!({ "path": s(&d), "branch": "done-work" }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!has_branch(&d, "done-work"), "branch deleted on a workspace");
}

#[test]
fn create_worktree_route_needs_its_own_workspace() {
    let other = repo("mkwt-unregistered");
    let other_id = format!("p-{}", uuid::Uuid::new_v4().simple());
    let r = post(
        "/cli/git/create-worktree",
        serde_json::json!({ "projectPath": s(&other), "branch": "feature/x", "projectId": other_id }),
    );
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    assert!(!other.join(".worktrees").exists() && !other.join(".gitignore").exists(), "nothing created");

    let d = repo("mkwt-ws");
    let id = register(&d);
    let elsewhere = repo("mkwt-elsewhere");
    let elsewhere_id = register(&elsewhere);
    // The row would land under another workspace: refused.
    let r = post(
        "/cli/git/create-worktree",
        serde_json::json!({ "projectPath": s(&d), "branch": "feature/y", "projectId": elsewhere_id }),
    );
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(code(&r), "project_mismatch");
    assert!(!d.join(".worktrees").exists(), "nothing created");

    let ok = post("/cli/git/create-worktree", serde_json::json!({ "projectPath": s(&d), "branch": "feature/y", "projectId": id }));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let path = json(&ok)["path"].as_str().expect("path").to_string();
    assert!(Path::new(&path).join("a.txt").is_file(), "worktree checked out");
}

/// A fenced agent's passport never gets a worktree from K2: the
/// create-worktree route (new branch and existing branch) and the
/// work-item delegate answer 403 `fenced_agent_git` before anything is
/// made. Bite: the same requests from an unfenced passport get the answer
/// they always got.
#[test]
fn a_fenced_passport_gets_no_worktree_from_the_route_or_the_delegate() {
    let fenced = repo("fenced-wt");
    let fenced_id = register(&fenced);
    let open = repo("open-wt");
    let open_id = register(&open);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = ?1", rusqlite::params![fenced_id]).expect("fence on");
        conn.execute("UPDATE projects SET isolation_mode = 'off' WHERE id = ?1", rusqlite::params![open_id]).expect("fence off");
    }
    let as_passport = |ws: &str, f: &dyn Fn() -> CliResponse| {
        let p = crate::session_token::HookPrincipal { workspace_uuid: ws.to_string(), agent_address: "a".into() };
        crate::caller_workspace::with_request_principal(Some(p), f)
    };
    for (branch, existing) in [("feature/f", false), ("side", true)] {
        let body = serde_json::json!({ "projectPath": s(&fenced), "branch": branch, "projectId": fenced_id, "existingBranch": existing });
        let r = as_passport(&fenced_id, &|| post("/cli/git/create-worktree", body.clone()));
        assert_eq!(r.status, "403 Forbidden", "{branch}: {}", r.body);
        assert_eq!(code(&r), crate::agent_isolation::FENCED_GIT);
    }
    assert!(!fenced.join(".worktrees").exists() && !fenced.join(".gitignore").exists(), "nothing was made");
    let r = as_passport(&open_id, &|| {
        post("/cli/git/create-worktree", serde_json::json!({ "projectPath": s(&open), "branch": "feature/o", "projectId": open_id }))
    });
    assert_eq!(r.status, "200 OK", "bite: unfenced, the route answers as always: {}", r.body);

    // The delegate (params stamped with the passport's workspace).
    let stamped = |ws: &str| params(&[("target", "worker"), ("file", "/nowhere/task.md"), ("project_id", ws), (crate::caller_workspace::PRINCIPAL_BOUND_KEY, "1")]);
    let r = crate::agents_routes::handle_agents_delegate(&stamped(&fenced_id), &s(&fenced));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(code(&r), crate::agent_isolation::FENCED_GIT);
    let r = crate::agents_routes::handle_agents_delegate(&stamped(&open_id), &s(&open));
    assert_eq!(r.status, "400 Bad Request", "bite: unfenced, the delegate answers as always: {}", r.body);
    assert!(r.body.contains("delegate failed"), "{}", r.body);
}

// ── workspace rows: only this workspace's worktree rows ─────────────

/// A worktree row for `project_id` at `path` (which need not exist).
fn worktree_row(project_id: &str, path: &str) -> String {
    let id = format!("w-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    Workspace::create(&conn, &id, project_id, None, "worktree", Some("b"), "b", 1, Some(path)).expect("workspace row");
    id
}

fn row_exists(id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    Workspace::get(&conn, id).is_ok()
}

#[test]
fn remove_worktree_route_only_drops_its_own_worktree_row() {
    let d = repo("rm-row");
    let project_id = register(&d);
    let wt = git::create_worktree(&s(&d), "feature/row").expect("worktree");
    let own_row = worktree_row(&project_id, &wt.path);

    // Another workspace's row, and this workspace's row for another checkout.
    let other = repo("rm-row-other");
    let other_id = register(&other);
    let foreign_row = worktree_row(&other_id, &s(&other.join(".worktrees/x")));
    let sibling_row = worktree_row(&project_id, &s(&d.join(".worktrees/other")));
    for row in [&foreign_row, &sibling_row] {
        let r = post(
            "/cli/git/remove-worktree",
            serde_json::json!({ "projectPath": s(&d), "worktreePath": wt.path, "workspaceId": row }),
        );
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert_eq!(code(&r), "workspace_mismatch");
        assert!(row_exists(row), "row kept");
        assert!(Path::new(&wt.path).join("a.txt").is_file(), "worktree left in place");
    }

    let r = post(
        "/cli/git/remove-worktree",
        serde_json::json!({ "projectPath": s(&d), "worktreePath": wt.path, "workspaceId": own_row }),
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!row_exists(&own_row), "its own row dropped");
    assert!(row_exists(&foreign_row) && row_exists(&sibling_row), "other rows kept");
}

#[test]
fn prune_worktrees_route_only_prunes_that_workspaces_rows() {
    let d = repo("prune-ws");
    let project_id = register(&d);
    let other = repo("prune-other");
    let other_id = register(&other);
    let other_stale = worktree_row(&other_id, &s(&other.join(".worktrees/gone")));

    // Unregistered folder, then a registered folder with another projectId.
    let loose = repo("prune-loose");
    let r = post("/cli/git/prune-worktrees", serde_json::json!({ "projectPath": s(&loose), "projectId": other_id }));
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert_eq!(code(&r), "not_found");
    let r = post("/cli/git/prune-worktrees", serde_json::json!({ "projectPath": s(&d), "projectId": other_id }));
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(code(&r), "project_mismatch");
    assert!(row_exists(&other_stale), "other workspace's row kept");

    // Its own workspace: stale rows go, live ones stay.
    let wt = git::create_worktree(&s(&d), "feature/live").expect("worktree");
    let live = worktree_row(&project_id, &wt.path);
    let stale = worktree_row(&project_id, &s(&d.join(".worktrees/gone")));
    let r = post("/cli/git/prune-worktrees", serde_json::json!({ "projectPath": s(&d), "projectId": project_id }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!row_exists(&stale), "stale row pruned");
    assert!(row_exists(&live), "live row kept");
    assert!(row_exists(&other_stale), "other workspace's row still kept");
}

/// No git on the machine: a write route answers 409 with the code
/// `git_not_installed` and the plain message with its install hint (the
/// writes themselves are proven to refuse before running anything in
/// k2-core's write tests); a discard's error gets the same status.
/// A repository whose own config names a program, in a workspace nobody
/// trusted: stage, stage-all, commit, merge and discard answer 409
/// `git_config_runs_programs` naming the key, never its value.
#[cfg(unix)]
#[test]
fn repo_programs_need_trust_on_the_wire() {
    let _home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let d = repo("guard-wire");
    // A side branch that diverged, so the merge is a real one.
    git(&d, &["checkout", "-q", "-b", "side"]);
    std::fs::write(d.join("b.txt"), "b\n").expect("b");
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "side"]);
    git(&d, &["checkout", "-q", "main"]);
    std::fs::write(d.join("c.txt"), "c\n").expect("c");
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "main"]);
    git(&d, &["config", "filter.x.smudge", "/bin/echo secret-value"]);
    let ws = s(&d);
    let merge = post("/cli/git/merge-branch", serde_json::json!({ "path": ws, "branch": "side" }));
    std::fs::write(d.join("a.txt"), "one\nTWO\n").expect("edit");
    for (route, r) in [
        ("/cli/git/merge-branch", merge),
        ("/cli/git/stage", post("/cli/git/stage", serde_json::json!({ "path": ws, "filePath": "a.txt" }))),
        ("/cli/git/stage-all", post("/cli/git/stage-all", serde_json::json!({ "path": ws }))),
        ("/cli/git/commit", post("/cli/git/commit", serde_json::json!({ "path": ws, "message": "m" }))),
        ("/cli/git/discard", post("/cli/git/discard", serde_json::json!({ "path": ws, "files": ["a.txt"] }))),
    ] {
        assert_eq!(r.status, "409 Conflict", "{route}: {}", r.body);
        let j = json(&r);
        assert_eq!(j["code"], "git_config_runs_programs", "{route}: {}", r.body);
        assert!(r.body.contains("filter.x.smudge") && !r.body.contains("secret-value"), "{route}: {}", r.body);
    }
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).expect("a"), "one\nTWO\n", "nothing was discarded");

    // A new worktree (new branch or an existing one) is refused
    // the same way, before `.worktrees` or `.gitignore` is touched, and the
    // answer carries the folder's trust ask.
    let id = register(&d);
    for (branch, existing) in [("feature/z", false), ("side", true)] {
        let r = post(
            "/cli/git/create-worktree",
            serde_json::json!({ "projectPath": ws, "branch": branch, "projectId": id, "existingBranch": existing }),
        );
        assert_eq!(r.status, "409 Conflict", "create-worktree {branch}: {}", r.body);
        let j = json(&r);
        assert_eq!(j["code"], "git_config_runs_programs", "{}", r.body);
        assert!(r.body.contains("filter.x.smudge") && !r.body.contains("secret-value"), "{}", r.body);
        assert!(j["trust"].is_object(), "the trust ask rides along: {}", r.body);
    }
    assert!(!d.join(".worktrees").exists() && !d.join(".gitignore").exists(), "nothing was made");
}

#[test]
fn git_not_installed_reaches_the_wire_as_409_with_its_code() {
    let e = format!("{}: {}", git::refusal::GIT_NOT_INSTALLED, k2_core::git_safe::not_installed_hint());
    for r in [unit_ok(Err(e.clone())), serialized::<()>(Err(e.clone()))] {
        assert_eq!(r.status, "409 Conflict", "{}", r.body);
        let j = json(&r);
        assert_eq!(j["code"], "git_not_installed", "{}", r.body);
        assert!(j["error"].as_str().expect("error text").contains("this needs git"), "{}", r.body);
    }
    let c = changes_error(git_changes::ChangesError::new(git_changes::codes::GIT_NOT_INSTALLED, "this needs git"));
    assert_eq!(c.status, "409 Conflict");
    assert_eq!(json(&c)["code"], "git_not_installed");
    // Any other write error stays a plain 400, as before.
    assert_eq!(unit_ok(Err("Failed to stage file: nope".into())).status, "400 Bad Request");
}
