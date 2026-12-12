//! Bypass consent (plan 4b v6): the record, the spawn's two arguments and
//! the per-workspace lock. Each test keys its own workspace id, so tests
//! sharing the database never see each other's records.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

fn ws() -> String {
    crate::db::init_for_tests();
    uuid::Uuid::new_v4().to_string()
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

const CLAUDE_ARGV: &[&str] = &["--dangerously-skip-permissions", "--session-id", "0d6c1e9e-0000-4000-8000-000000000001"];

#[test]
fn the_constant_is_exactly_claudes_key() {
    assert_eq!(SKIP_PROMPT_SETTINGS, "{\"skipDangerousModePermissionPrompt\":true}");
    let v: serde_json::Value = serde_json::from_str(SKIP_PROMPT_SETTINGS).expect("valid JSON");
    assert_eq!(v, serde_json::json!({ "skipDangerousModePermissionPrompt": true }), "one key, nothing else");
}

#[test]
fn with_a_record_the_spawn_carries_exactly_the_pair_after_the_bypass_flag() {
    let w = ws();
    accept(&w, "rosita").expect("accept");
    let mut args = argv(CLAUDE_ARGV);
    assert!(apply_to_spawn(Some(&w), Some("claude"), &mut args));
    assert_eq!(args.len(), CLAUDE_ARGV.len() + 2, "exactly two arguments added: {args:?}");
    assert_eq!(args[0], "--dangerously-skip-permissions");
    assert_eq!(args[1], SETTINGS_FLAG);
    assert_eq!(args[2].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "byte-equal to the const");
    assert_eq!(&args[3..], &argv(&CLAUDE_ARGV[1..])[..], "the rest unchanged and in order");
    // A path to Claude is Claude too.
    let mut args = argv(CLAUDE_ARGV);
    assert!(apply_to_spawn(Some(&w), Some("/opt/tools/bin/claude"), &mut args));
    // `--permission-mode bypassPermissions` is bypass mode too; the pair goes after its value.
    let mut args = argv(&["--permission-mode", "bypassPermissions", "hello"]);
    assert!(apply_to_spawn(Some(&w), Some("claude"), &mut args));
    assert_eq!(args, argv(&["--permission-mode", "bypassPermissions", SETTINGS_FLAG, SKIP_PROMPT_SETTINGS, "hello"]));
}

#[test]
fn without_a_record_nothing_is_added() {
    let w = ws();
    let mut args = argv(CLAUDE_ARGV);
    assert!(!apply_to_spawn(Some(&w), Some("claude"), &mut args));
    assert_eq!(args, argv(CLAUDE_ARGV));
    // No workspace, or one that isn't an id: nothing either.
    assert!(!apply_to_spawn(None, Some("claude"), &mut args));
    assert!(!apply_to_spawn(Some("../x"), Some("claude"), &mut args));
    assert_eq!(args, argv(CLAUDE_ARGV));
}

#[test]
fn another_workspace_never_gets_it() {
    let (a, b) = (ws(), ws());
    accept(&a, "rosita").expect("accept a");
    let mut args = argv(CLAUDE_ARGV);
    assert!(!apply_to_spawn(Some(&b), Some("claude"), &mut args), "b has no record");
    assert_eq!(args, argv(CLAUDE_ARGV));
    assert!(read(&b).expect("read b").is_none());
    assert!(read(&a).expect("read a").is_some());
}

/// The spawn finds its workspace by its cwd, exactly (`projects.path`): a
/// folder inside the accepted workspace (a worktree, a subfolder) or a
/// sibling named like it resolves to no workspace, so it has no accept.
#[test]
fn only_the_workspaces_own_folder_resolves_to_its_accept() {
    let w = ws();
    let path = format!("/srv/bypass-scope-{w}");
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            params![w, format!("bps{}", &w[..8]), path],
        )
        .expect("insert project");
    }
    accept(&w, "rosita").expect("accept");
    let resolve = |cwd: &str| {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::workspace::agent_identity::resolve_project_id(&conn, cwd)
    };
    let mut args = argv(CLAUDE_ARGV);
    assert!(apply_to_spawn(resolve(&path).as_deref(), Some("claude"), &mut args), "its own folder carries it");
    for cwd in [format!("{path}/.worktrees/feature"), format!("{path}/sub"), format!("{path}-wt"), format!("{path}/")] {
        let found = resolve(&cwd);
        assert!(found.is_none(), "{cwd} resolves to no workspace: {found:?}");
        let mut args = argv(CLAUDE_ARGV);
        assert!(!apply_to_spawn(found.as_deref(), Some("claude"), &mut args), "{cwd}");
        assert_eq!(args, argv(CLAUDE_ARGV));
    }
}

#[test]
fn a_tool_other_than_claude_never_gets_it() {
    let w = ws();
    accept(&w, "rosita").expect("accept");
    for program in ["codex", "grok", "gemini", "/usr/bin/claude-wrapper", "bash", "claudex", ""] {
        let mut args = argv(CLAUDE_ARGV);
        assert!(!apply_to_spawn(Some(&w), Some(program), &mut args), "{program}");
        assert_eq!(args, argv(CLAUDE_ARGV), "{program}");
    }
    let mut args = argv(CLAUDE_ARGV);
    assert!(!apply_to_spawn(Some(&w), None, &mut args));
}

#[test]
fn claude_without_bypass_mode_or_with_its_own_settings_gets_nothing() {
    let w = ws();
    accept(&w, "rosita").expect("accept");
    for a in [
        argv(&["--resume", "x"]),
        argv(&["--permission-mode", "plan"]),
        argv(&["--", "--dangerously-skip-permissions"]),
        argv(&["--dangerously-skip-permissions", "--settings", "/home/me/mine.json"]),
        argv(&["--settings={\"x\":1}", "--dangerously-skip-permissions"]),
    ] {
        let mut args = a.clone();
        assert!(!apply_to_spawn(Some(&w), Some("claude"), &mut args), "{a:?}");
        assert_eq!(args, a);
    }
}

#[test]
fn nothing_in_the_argument_comes_from_the_workspace_or_the_agent() {
    // A workspace whose id is hostile is refused outright; a real id's
    // record carries hostile who-text; the agent's argv is full of JSON and
    // quotes. The added argument is still the const, byte for byte.
    assert!(!valid_workspace_id("ws\",\"hooks\":{}"));
    assert!(accept("a\"b", "rosita").is_err());
    let w = ws();
    accept(&w, "\"},\"hooks\":{\"x\":\"rm -rf /\"},\"a\":{\"").expect("accept");
    let hostile = argv(&[
        "--dangerously-skip-permissions",
        "--append-system-prompt",
        "{\"skipDangerousModePermissionPrompt\":false,\"hooks\":{}}'\"`$(id)`",
        "--session-id",
        "\"'{}",
    ]);
    let mut args = hostile.clone();
    assert!(apply_to_spawn(Some(&w), Some("claude"), &mut args));
    let i = args.iter().position(|a| a == SETTINGS_FLAG).expect("flag");
    assert_eq!(args[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes());
    let mut without = args.clone();
    without.drain(i..i + 2);
    assert_eq!(without, hostile, "everything else is the agent's argv, untouched");
    assert_eq!(args.iter().filter(|a| a.as_str() == SETTINGS_FLAG).count(), 1);
}

#[test]
fn the_record_says_who_when_and_the_tool_and_ask_again_removes_it() {
    let w = ws();
    assert!(read(&w).unwrap().is_none());
    let before = chrono::Utc::now().timestamp();
    let rec = accept(&w, "rosita").expect("accept");
    assert_eq!(rec.by, "rosita");
    assert_eq!(rec.tool, TOOL_CLAUDE);
    assert!(rec.at >= before);
    assert_eq!(read(&w).unwrap(), Some(rec.clone()));
    // Accepting again keeps one record, the latest.
    let again = accept(&w, "sam").expect("accept again");
    assert_eq!(read(&w).unwrap().map(|r| r.by), Some("sam".to_string()));
    assert_eq!(remove(&w).expect("remove"), Some(again));
    assert!(read(&w).unwrap().is_none());
    assert_eq!(remove(&w).expect("remove again"), None, "nothing to remove");
    let mut args = argv(CLAUDE_ARGV);
    assert!(!apply_to_spawn(Some(&w), Some("claude"), &mut args), "the next spawn has no option");
}

#[test]
fn the_record_never_reads_as_a_folder_decision() {
    let w = ws();
    accept(&w, "rosita").expect("accept");
    let db = crate::db::shared();
    let conn = db.lock();
    let row = super::super::gate::load_row(&conn, &format!("{SCOPE_PREFIX}{w}")).expect("load").expect("row");
    assert!(row.decision.is_none(), "no folder decision");
    assert!(!row.upgrade && !row.k2_granted, "never swept as a folder");
}

#[test]
fn ask_again_waits_for_a_spawn_read_in_progress() {
    let w = ws();
    accept(&w, "rosita").expect("accept");
    let (inside_tx, inside_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let removed = std::sync::Arc::new(AtomicBool::new(false));
    let w1 = w.clone();
    let spawn_read = std::thread::spawn(move || {
        with_record(&w1, |r| {
            let saw = r.is_some();
            inside_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            saw
        })
        .unwrap()
    });
    inside_rx.recv().unwrap();
    let (w2, flag) = (w.clone(), removed.clone());
    let ask_again = std::thread::spawn(move || {
        let was = remove(&w2).unwrap();
        flag.store(true, Ordering::SeqCst);
        was
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!removed.load(Ordering::SeqCst), "Ask again waits while the spawn reads");
    release_tx.send(()).unwrap();
    assert!(spawn_read.join().unwrap(), "the spawn saw the record from before the removal");
    assert!(ask_again.join().unwrap().is_some());
    assert!(removed.load(Ordering::SeqCst));
    assert!(read(&w).unwrap().is_none(), "and the next read sees none");
}

#[test]
fn applies_to_answers_as_the_spawn_would_and_changes_nothing() {
    let (w, other) = (ws(), ws());
    accept(&w, "rosita").expect("accept");
    let args = argv(CLAUDE_ARGV);
    assert!(applies_to(Some(&w), Some("claude"), &args));
    assert_eq!(args, argv(CLAUDE_ARGV), "nothing added");
    assert!(!applies_to(Some(&other), Some("claude"), &args), "no record");
    assert!(!applies_to(Some(&w), Some("codex"), &args), "not Claude");
    assert!(!applies_to(Some(&w), Some("claude"), &argv(&["--resume", "x"])), "not in bypass mode");
    assert!(!applies_to(Some(&w), Some("claude"), &argv(&["--dangerously-skip-permissions", "--settings", "/m.json"])), "its own settings");
    assert!(!applies_to(None, Some("claude"), &args));
    remove(&w).expect("ask again");
    assert!(!applies_to(Some(&w), Some("claude"), &args), "after Ask again");
}
