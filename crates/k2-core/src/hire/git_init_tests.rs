//! The hire's git-init step (0.46.19): a new agent's folder becomes a
//! repo on `main` with K2's private files ignored, `git: false` makes
//! neither, a folder inside a repo is skipped and the repo above it is
//! never touched, a folder's own `.gitignore` is kept, a re-run changes
//! nothing, and the dry runs say what would happen. Real `git` (a missing
//! git fails loudly), the shared test DB, a temp HOME.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::git_fixture as fx;
use crate::hire::converge::{converge, ConvergeAuthority, ConvergeOutcome, ConvergeRequest};
use crate::hire::template::{apply, ApplyRequest};
use crate::hire::HireCaller;

/// Paths K2 writes into a workspace that must never reach a commit.
const PRIVATE: &[&str] = &[
    ".k2/inbox/2026-11-25-note.md",
    ".k2/inbox/m1.files/photo.png",
    ".k2/downloads/report.pdf",
    ".k2/downloads/projects/desk/plan.pdf",
    ".k2/session-archive/claude/ws/s1.jsonl",
    ".k2/sessions/s1/archive.ndjson",
    ".k2/caps/s1.json",
    ".k2/sidecars/brief/BRIEF.md",
    ".k2/handoffs/CANONICAL-HANDOFF.md",
    ".k2/vault/secret.env",
    ".k2/db/dumps/2026-11-25.dump",
    ".k2/conflicts/notes (sam's version).md",
    ".k2/context/catalog/users-roster.md",
    ".k2/tmp/msg-inbox/x",
    ".k2/logs/adoption-conflicts.log",
    ".k2/backups/2026-11-25/manifest.json",
    ".k2/migration/legacy/CLAUDE.md",
    ".k2/sim/shots/a.png",
    ".k2/agent/agent.log",
    ".k2/agent/agent-backups/agent-1.md",
    ".k2/reservations.json",
    ".k2/git-deferred.json",
    ".k2/.last-skill-regen",
    ".k2/.unification-0.37.0-done",
    ".k2/agent/.ROLE.md.k2-tmp.1.2.3",
    ".k2/.AGENTS.md.k2-tmp.1.2.3",
    // The composed AGENTS.md files hold the rosters (local folders,
    // other servers' addresses); common secret files.
    ".k2/AGENTS.md",
    "AGENTS.md",
    ".env",
    ".env.local",
    "certs/server.pem",
    "deploy/id.key",
];

/// The agent's own work, and what K2 makes from it, which stay in.
const KEPT: &[&str] = &[
    ".k2/agent/ROLE.md",
    ".k2/agent/template.lock",
    ".k2/wiki/Home.md",
    ".k2/wiki/_Index.md",
    ".k2/context/desk.md",
    ".k2/context/catalog/manager.md",
    ".k2/skills/plan-index/SKILL.md",
    ".k2/heartbeats/digest/WAKEUP.md",
    ".k2/db/migrations/0001_init.sql",
    ".k2/PROJECT.md",
    ".k2/ci.toml",
    ".env.example",
    "notes.md",
];

fn uniq(tag: &str) -> String {
    format!("{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn canon(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|e| panic!("canonicalize {}: {e}", p.display()))
}

/// A temp HOME (outside any repo, or every test here would only see the
/// skip) and the shared test DB.
fn setup() -> crate::test_env::TempHome {
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    assert_eq!(
        held_by_repo(home.path()),
        None,
        "the test's temp HOME {} sits inside a git repo: run these tests with TMPDIR outside any repo",
        home.path().display()
    );
    home
}

/// `k2 agent hire <path>` as the owner, with `extra` in the body.
fn hire(path: &Path, extra: serde_json::Value) -> ConvergeOutcome {
    let mut body = json!({ "path": s(path) });
    for (k, v) in extra.as_object().expect("an object") {
        body[k] = v.clone();
    }
    let req: ConvergeRequest = serde_json::from_value(body).expect("a converge body");
    converge(&req, &HireCaller::Owner, &ConvergeAuthority::unrestricted()).expect("the hire")
}

fn git_step(out: &ConvergeOutcome) -> &StepReport {
    out.steps.iter().find(|x| x.step == STEP).unwrap_or_else(|| panic!("no git-init step: {:?}", out.steps))
}

/// Every file under `dir` with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap_or_else(|e| panic!("read_dir {}: {e}", d.display())) {
            let p = e.expect("entry").path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.insert(p.clone(), fs::read(&p).expect("read"));
            }
        }
    }
    out
}

/// `git check-ignore` in `repo`: is `rel` ignored?
fn ignored(repo: &Path, rel: &str) -> bool {
    let st = fx::git_cmd(repo).args(["check-ignore", "-q", "--", rel]).status().expect("run git check-ignore");
    match st.code() {
        Some(0) => true,
        Some(1) => false,
        other => panic!("git check-ignore {rel} in {}: {other:?}", repo.display()),
    }
}

/// The path a skip reason names.
fn named_repo(reason: &str) -> PathBuf {
    let at = reason.strip_prefix("already inside a repo at ").unwrap_or_else(|| panic!("not a repo skip: {reason}"));
    canon(Path::new(at))
}

#[test]
fn a_new_folder_gets_a_repo_on_main_and_the_gitignore() {
    let home = setup();
    let path = home.path().join("agents").join(uniq("new"));
    let out = hire(&path, json!({}));
    assert!(out.created && out.changed);
    assert_eq!(git_step(&out), &StepReport { step: STEP, status: "done", reason: None });
    // Right after register, before the persona and the wiki.
    let order: Vec<&str> = out.steps.iter().map(|x| x.step).collect();
    let at = |name: &str| order.iter().position(|x| *x == name).unwrap_or_else(|| panic!("{name} in {order:?}"));
    assert_eq!(at(STEP), at("register-workspace") + 1, "{order:?}");

    assert!(path.join(".git").is_dir(), "a .git folder");
    assert_eq!(canon(Path::new(&fx::git(&path, &["rev-parse", "--show-toplevel"]))), canon(&path), "its own repo");
    assert_eq!(fx::git(&path, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(fx::git(&path, &["rev-list", "--all"]), "", "no commit is made");
    assert_eq!(fs::read_to_string(path.join(".gitignore")).expect(".gitignore"), gitignore());
    for rel in PRIVATE {
        assert!(ignored(&path, rel), "{rel} must be ignored");
    }
    for rel in KEPT {
        assert!(!ignored(&path, rel), "{rel} must stay in");
    }
    // What the hire wrote itself: the persona and the wiki go in, nothing
    // of K2's private state is waiting to be added.
    let untracked = fx::git(&path, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(untracked.contains(".k2/agent/ROLE.md") && untracked.contains(".k2/wiki/Home.md"), "{untracked}");
    assert!(untracked.contains(".gitignore"), "{untracked}");
}

#[test]
fn no_git_makes_neither_the_repo_nor_the_gitignore() {
    let home = setup();
    let path = home.path().join("agents").join(uniq("nogit"));
    let out = hire(&path, json!({ "git": false }));
    assert!(out.created);
    assert_eq!(git_step(&out), &StepReport { step: STEP, status: "skipped", reason: Some(NO_GIT.into()) });
    assert!(fs::symlink_metadata(path.join(".git")).is_err(), "no .git");
    assert!(fs::symlink_metadata(path.join(".gitignore")).is_err(), "no .gitignore");
    assert_eq!(held_by_repo(&path), None);
    // `git: true` is the default spelled out.
    let on = home.path().join("agents").join(uniq("on"));
    assert_eq!(git_step(&hire(&on, json!({ "git": true }))).status, "done");
}

#[test]
fn a_folder_inside_a_repo_is_skipped_and_the_repo_above_is_untouched() {
    let home = setup();
    let parent = home.path().join(uniq("parent"));
    fs::create_dir_all(&parent).unwrap();
    fx::init_at(&parent);
    fs::write(parent.join("README.md"), "the parent's\n").unwrap();
    let before = snapshot(&parent);

    let child = parent.join("team").join(uniq("agent"));
    let out = hire(&child, json!({}));
    assert!(out.created, "the hire itself goes ahead");
    let step = git_step(&out);
    assert_eq!(step.status, "skipped", "{step:?}");
    assert_eq!(named_repo(step.reason.as_deref().unwrap()), canon(&parent), "{step:?}");
    assert!(fs::symlink_metadata(child.join(".git")).is_err(), "no nested repo");
    assert!(fs::symlink_metadata(child.join(".gitignore")).is_err(), "no .gitignore in the child");
    assert!(fs::symlink_metadata(parent.join(".gitignore")).is_err(), "none in the parent either");
    let after = snapshot(&parent);
    let parent_git = |m: &BTreeMap<PathBuf, Vec<u8>>| m.iter().filter(|(p, _)| p.starts_with(parent.join(".git"))).map(|(p, b)| (p.clone(), b.clone())).collect::<BTreeMap<_, _>>();
    assert_eq!(parent_git(&after), parent_git(&before), "the parent's .git is untouched");
    assert_eq!(after.get(&parent.join("README.md")), before.get(&parent.join("README.md")));

    // A folder that is a repo itself: skipped, its .git as it was.
    let own = home.path().join(uniq("own"));
    fs::create_dir_all(&own).unwrap();
    fx::init_at(&own);
    let own_before = snapshot(&own);
    let out = hire(&own, json!({}));
    let step = git_step(&out);
    assert_eq!(named_repo(step.reason.as_deref().unwrap()), canon(&own), "{step:?}");
    let own_git = |m: &BTreeMap<PathBuf, Vec<u8>>| m.iter().filter(|(p, _)| p.starts_with(own.join(".git"))).map(|(p, b)| (p.clone(), b.clone())).collect::<BTreeMap<_, _>>();
    assert_eq!(own_git(&snapshot(&own)), own_git(&own_before));
    assert!(fs::symlink_metadata(own.join(".gitignore")).is_err(), "no .gitignore added to someone's repo");
}

#[test]
fn an_existing_gitignore_is_left_alone() {
    let home = setup();
    let path = home.path().join(uniq("mine"));
    fs::create_dir_all(&path).unwrap();
    let mine = "node_modules/\n# mine\n";
    fs::write(path.join(".gitignore"), mine).unwrap();
    let out = hire(&path, json!({}));
    assert_eq!(
        git_step(&out),
        &StepReport { step: STEP, status: "done", reason: Some("kept the folder's .gitignore".into()) }
    );
    assert!(path.join(".git").is_dir());
    assert_eq!(fs::read_to_string(path.join(".gitignore")).unwrap(), mine, "never replaced");
}

#[test]
fn a_rerun_changes_nothing() {
    let home = setup();
    let path = home.path().join("agents").join(uniq("again"));
    hire(&path, json!({}));
    let before = snapshot(&path.join(".git"));
    let again = hire(&path, json!({}));
    assert!(!again.changed, "{:?}", again.steps);
    assert_eq!(git_step(&again), &StepReport { step: STEP, status: "skipped", reason: Some(ALREADY_A_WORKSPACE.into()) });
    assert_eq!(snapshot(&path.join(".git")), before);
    // An agent hired before (or with git: false) gets no repo on a re-run.
    let old = home.path().join("agents").join(uniq("old"));
    hire(&old, json!({ "git": false }));
    let again = hire(&old, json!({}));
    assert_eq!(git_step(&again).reason.as_deref(), Some(ALREADY_A_WORKSPACE));
    assert!(fs::symlink_metadata(old.join(".git")).is_err());
}

#[test]
fn the_dry_runs_plan_the_step_and_write_nothing() {
    let home = setup();
    let fresh = home.path().join("agents").join(uniq("dry"));
    let p = s(&fresh);
    assert_eq!(plan(&p, false, true), StepReport { step: STEP, status: "pending", reason: None });
    assert_eq!(plan(&p, true, true).reason.as_deref(), Some(NO_GIT));
    assert_eq!(plan(&p, false, false).reason.as_deref(), Some(ALREADY_A_WORKSPACE));
    let repo = home.path().join(uniq("repo"));
    fs::create_dir_all(&repo).unwrap();
    fx::init_at(&repo);
    let inside = plan(&s(&repo.join("deep").join("agent")), false, true);
    assert_eq!(named_repo(inside.reason.as_deref().unwrap()), canon(&repo), "{inside:?}");
    assert!(!fresh.exists(), "a plan writes nothing");

    // A template's review (the app's Create an agent sheet, --template).
    let row = |r: &crate::hire::template::ApplyReport| -> (&'static str, Option<String>) {
        let g: Vec<_> = r.rows.iter().filter(|x| x.step == "git").collect();
        assert_eq!(g.len(), 1, "one git row: {:?}", r.rows);
        (g[0].status, g[0].reason.clone())
    };
    let mut r = ApplyRequest { path: Some(p.clone()), dry_run: true, ..ApplyRequest::new("writer") };
    assert_eq!(row(&apply(&r, &HireCaller::Owner).expect("dry run")), ("write", None));
    r.no_git = true;
    assert_eq!(row(&apply(&r, &HireCaller::Owner).expect("dry run")), ("skip", Some("left off".into())));
    assert!(!fresh.exists(), "a dry run writes nothing");
    // The real template hire makes it, and says so on the same row.
    r.no_git = false;
    r.dry_run = false;
    assert_eq!(row(&apply(&r, &HireCaller::Owner).expect("hire")), ("done", None));
    assert!(fresh.join(".git").is_dir() && fresh.join(".gitignore").is_file());
    let mut r2 = ApplyRequest { path: Some(s(&home.path().join("agents").join(uniq("tplno")))), no_git: true, ..ApplyRequest::new("writer") };
    let out = apply(&r2, &HireCaller::Owner).expect("hire");
    assert_eq!(row(&out), ("skip", Some("left off".into())));
    assert!(fs::symlink_metadata(Path::new(&out.path).join(".git")).is_err());
    r2.no_git = false;
    r2.dry_run = true;
    assert_eq!(row(&apply(&r2, &HireCaller::Owner).expect("dry run")), ("skip", Some(ALREADY_A_WORKSPACE.into())));
}

/// macOS: one workspace, both spellings of the system temp folder. A hire
/// registered under `/private/var/…` (or `/var/…`) and a later dry run
/// naming it the other way find the same registration: "already a
/// workspace", never 404 "workspace not registered" (the template steps
/// look the path up exactly, by the row's own spelling).
#[cfg(target_os = "macos")]
#[test]
fn a_hire_is_found_through_either_spelling_of_the_system_folders() {
    let home = setup();
    let real = canon(home.path());
    let short = |p: &Path| -> String {
        let p = s(p);
        for (short, long) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
            if let Some(rest) = p.strip_prefix(long) {
                return format!("{short}{rest}");
            }
        }
        panic!("the test home {p} is not under /private/var or /private/tmp");
    };
    let row = |r: &crate::hire::template::ApplyReport| -> (&'static str, Option<String>) {
        let g: Vec<_> = r.rows.iter().filter(|x| x.step == "git").collect();
        assert_eq!(g.len(), 1, "one git row: {:?}", r.rows);
        (g[0].status, g[0].reason.clone())
    };
    for made_short in [true, false] {
        let leaf = real.join(uniq("agent"));
        let (made, asked) = if made_short { (short(&leaf), s(&leaf)) } else { (s(&leaf), short(&leaf)) };
        let out = apply(&ApplyRequest { path: Some(made.clone()), no_git: true, ..ApplyRequest::new("writer") }, &HireCaller::Owner).expect("hire");
        assert_eq!(canon(Path::new(&out.path)), leaf, "the hire made the folder");
        let again = ApplyRequest { path: Some(asked.clone()), dry_run: true, ..ApplyRequest::new("writer") };
        let r = apply(&again, &HireCaller::Owner).unwrap_or_else(|e| panic!("dry run of {asked} (made as {made}): {e:?}"));
        assert_eq!(row(&r), ("skip", Some(ALREADY_A_WORKSPACE.into())), "made as {made}, asked as {asked}");
    }
}

/// A hire's repo is made with no template (`--template=`: no
/// hooks copied from a global `init.templateDir`) and recorded as K2-made;
/// a rollback forgets the record, so a repo made at the same path later
/// (even byte for byte the same) never inherits it. Bite: a folder removed
/// without forgetting leaves the record for the next repo there.
#[test]
fn a_rollback_forgets_the_k2_made_record_and_no_template_is_used() {
    let home = setup();
    let tpl = home.path().join("tpl");
    fs::create_dir_all(tpl.join("hooks")).expect("template");
    fs::write(tpl.join("hooks").join("post-checkout"), "#!/bin/sh\nexit 0\n").expect("hook");
    fs::write(home.path().join(".gitconfig"), format!("[init]\n\ttemplateDir = {}\n", tpl.display())).expect("global");
    let path = home.path().join("agents").join(uniq("rollback"));
    fs::create_dir_all(&path).expect("mkdir");
    assert_eq!(run(&s(&path), false, true).status, "done");
    assert!(!path.join(".git").join("hooks").join("post-checkout").exists(), "no template copied");
    let k2_made = |p: &Path| crate::git_write_guard::is_k2_made(&crate::gitx::open(p).expect("open"));
    assert!(k2_made(&path));
    let plain_init = |p: &Path| {
        fs::create_dir_all(p).expect("mkdir");
        fx::git(p, &["init", "-q", "--template=", "-b", "main"]);
    };

    crate::hire::apply::trash_created_folder(&path).expect("rollback");
    plain_init(&path);
    assert!(!k2_made(&path), "a later repo at the same path isn't K2-made");

    // Bite: removed without forgetting, the record carries over.
    let other = home.path().join("agents").join(uniq("bite"));
    fs::create_dir_all(&other).expect("mkdir");
    assert_eq!(run(&s(&other), false, true).status, "done");
    fs::remove_dir_all(&other).expect("rm");
    plain_init(&other);
    assert!(k2_made(&other), "bite: without forgetting, the next repo there inherits the record");
}
