//! A fenced session's Claude Code config folder (`~/.claude`, or its login
//! slot): of `projects/` only its own workspace's folder is opened, never
//! the folder that lists every workspace's, and never one whose name
//! another registered workspace's path gives too.

use super::*;
use std::os::unix::fs::symlink;

/// `<base>/k2-claude-<tag>-<uuid>`: a home, its `.k2`, two workspaces and a
/// temp dir. Returns (root, home, k2, ws_a, ws_b, tmp).
fn scratch_in(base: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-claude-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, a, b, tmp) = (home.join(".k2"), home.join("ws/A"), home.join("ws/B"), root.join("tmp"));
    for d in [&a, &b, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, a, b, tmp)
}

fn name_of(ws: &Path) -> String {
    crate::chat_history::claude_project_hash(&s(&canon(ws)))
}

/// A Claude Code config folder at `dir` with a project folder for each of
/// `wss` (each holding `memory/MEMORY.md`), a `todos/` folder and a
/// `settings.json`.
fn claude_dir(dir: &Path, wss: &[&Path]) {
    for ws in wss {
        let m = dir.join("projects").join(name_of(ws)).join("memory");
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join("MEMORY.md"), "notes").unwrap();
    }
    std::fs::create_dir_all(dir.join("todos")).unwrap();
    std::fs::write(dir.join("settings.json"), "{}").unwrap();
}

fn view_of(home: &Path, k2: &Path, ws: &Path, tmp: &Path, env: &BTreeMap<String, String>, workspaces: Option<&[PathBuf]>) -> FenceView {
    let i = ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: env, own_secrets: None, launchers: &[], workspaces };
    default_view_in(&i, &[]).expect("the fenced view")
}

/// Does any rule open `p` (it or a folder above it)?
fn opens(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().chain(&v.ro).any(|r| p.starts_with(r))
}

/// The view opens its own project folder in `~/.claude` and in a login
/// slot, and neither `projects/` nor another workspace's folder there;
/// the config folder's other entries stay open as they were.
#[test]
fn a_fenced_view_opens_only_its_own_claude_project_folder() {
    let (root, home, k2, a, b, tmp) = scratch_in(&std::env::temp_dir(), "view");
    let slot = k2.join("llm-accounts/claude/acct-1");
    claude_dir(&home.join(".claude"), &[&a, &b]);
    claude_dir(&slot, &[&a, &b]);
    let both = vec![a.clone(), b.clone()];
    for (what, cfg, env) in [
        ("~/.claude", home.join(".claude"), BTreeMap::new()),
        ("a slot", slot.clone(), BTreeMap::from([(CLAUDE_VAR.to_string(), s(&slot))])),
    ] {
        let v = view_of(&home, &k2, &a, &tmp, &env, Some(both.as_slice()));
        let (own, other) = (cfg.join("projects").join(name_of(&a)), cfg.join("projects").join(name_of(&b)));
        assert!(v.rw.contains(&s(&canon(&own))), "{what}: its own project folder, read-write: {:?}", v.rw);
        assert!(!opens(&v, &cfg.join("projects")), "{what}: the folder listing every workspace's stays out: {:?}", v.rw);
        assert!(!opens(&v, &other.join("memory/MEMORY.md")), "{what}: another workspace's memory stays out: {:?}", v.rw);
        assert!(!v.rw.iter().chain(&v.ro).any(|r| Path::new(r) == canon(&cfg)), "{what}: never the config folder as a whole");
        assert!(opens(&v, &cfg.join("todos/x.json")) && opens(&v, &cfg.join("settings.json")), "{what}: its other entries: {:?}", v.rw);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Does a read-write rule open `p`?
fn writes(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().any(|r| p.starts_with(r))
}

/// What sets the commands other sessions run (settings, hooks, plugins,
/// `.claude.json`) and what steers them (skills, agents, commands,
/// CLAUDE.md) is read, never written, in `~/.claude` and in a slot's own
/// entries; the rest stays read-write.
#[test]
fn a_fenced_view_only_reads_claude_settings_and_hooks() {
    let (root, home, k2, a, _b, tmp) = scratch_in(&std::env::temp_dir(), "settings");
    let slot = k2.join("llm-accounts/claude/acct-1");
    for cfg in [home.join(".claude"), slot.clone()] {
        claude_dir(&cfg, &[&a]);
        for d in ["hooks", "plugins", "skills", "agents", "commands", "local", "shell-snapshots", "session-env"] {
            std::fs::create_dir_all(cfg.join(d)).unwrap();
        }
        for f in ["settings.local.json", "CLAUDE.md"] {
            std::fs::write(cfg.join(f), "{}").unwrap();
        }
    }
    std::fs::write(home.join(".claude.json"), "{}").unwrap();
    std::fs::write(slot.join(".claude.json"), "{}").unwrap();
    let only_a = vec![a.clone()];
    for (what, cfg, beside, env) in [
        ("~/.claude", home.join(".claude"), home.join(".claude.json"), BTreeMap::new()),
        ("a slot", slot.clone(), slot.join(".claude.json"), BTreeMap::from([(CLAUDE_VAR.to_string(), s(&slot))])),
    ] {
        let v = view_of(&home, &k2, &a, &tmp, &env, Some(only_a.as_slice()));
        for name in CLAUDE_READ_ONLY_ENTRIES.iter().filter(|n| **n != ".claude.json") {
            let p = cfg.join(name);
            assert!(opens(&v, &p) && !writes(&v, &p), "{what}: {name} is read, never written: ro {:?} rw {:?}", v.ro, v.rw);
        }
        assert!(opens(&v, &beside) && !writes(&v, &beside), "{what}: .claude.json is read, never written: {:?}", v.rw);
        assert!(writes(&v, &cfg.join("todos/x.json")) && writes(&v, &cfg.join("projects").join(name_of(&a))), "{what}: {:?}", v.rw);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Claude Code names a project folder by the path with every character but
/// a letter or digit as `-`, so `/w/a-b` and `/w/a/b` share one. Such a
/// folder is opened for neither; nor any when the registered workspaces
/// aren't known, or when the name is longer than Claude Code uses as is.
#[test]
fn a_claude_project_name_another_workspace_shares_is_never_opened() {
    let (root, home, k2, a, _b, tmp) = scratch_in(&std::env::temp_dir(), "same");
    let (x, y) = (home.join("c/x-y"), home.join("c/x/y"));
    for d in [&x, &y] {
        std::fs::create_dir_all(d).unwrap();
    }
    assert_eq!(name_of(&x), name_of(&y), "the two paths share a project name");
    claude_dir(&home.join(".claude"), &[&y]);
    let env = BTreeMap::new();
    let shared = home.join(".claude/projects").join(name_of(&y));
    let both = vec![x.clone(), y.clone()];
    for ws in [&x, &y] {
        let v = view_of(&home, &k2, ws, &tmp, &env, Some(both.as_slice()));
        assert!(!opens(&v, &shared.join("memory/MEMORY.md")), "{}: a shared name is opened for neither: {:?}", ws.display(), v.rw);
    }
    // Registered alone, its folder is its own.
    let v = view_of(&home, &k2, &x, &tmp, &env, Some(vec![x.clone()].as_slice()));
    assert!(opens(&v, &shared), "its own folder: {:?}", v.rw);
    // A second row whose path links to the same folder is another workspace.
    symlink(&x, home.join("x-link")).unwrap();
    let v = view_of(&home, &k2, &x, &tmp, &env, Some(vec![x.clone(), home.join("x-link")].as_slice()));
    assert!(!opens(&v, &shared), "a second row for the same folder: {:?}", v.rw);
    // Unknown registered workspaces: none.
    let v = view_of(&home, &k2, &a, &tmp, &env, None);
    assert!(!v.rw.iter().any(|r| r.contains("/projects")), "{:?}", v.rw);
    // A name longer than Claude Code uses as is: none.
    let long = home.join("l".repeat(CLAUDE_PROJECT_NAME_MAX));
    std::fs::create_dir_all(&long).unwrap();
    let v = view_of(&home, &k2, &long, &tmp, &env, Some(&[]));
    assert!(!v.rw.iter().any(|r| r.contains("/projects")), "{:?}", v.rw);
    let _ = std::fs::remove_dir_all(&root);
}

/// A link where its project folder (or `projects/`) should be, as a session
/// could have made before its fence went on, opens nothing; nor does a link
/// at the top of the config folder.
#[test]
fn a_link_for_the_claude_project_folder_opens_nothing() {
    let (root, home, k2, a, b, tmp) = scratch_in(&std::env::temp_dir(), "link");
    let cfg = home.join(".claude");
    claude_dir(&cfg, &[&b]);
    let env = BTreeMap::new();
    let both = vec![a.clone(), b.clone()];
    let other = cfg.join("projects").join(name_of(&b));
    symlink(&other, cfg.join("projects").join(name_of(&a))).unwrap();
    symlink(home.join(".ssh"), cfg.join("keys")).unwrap();
    let v = view_of(&home, &k2, &a, &tmp, &env, Some(both.as_slice()));
    assert!(!opens(&v, &other.join("memory/MEMORY.md")), "a link to another's folder: {:?}", v.rw);
    assert!(!opens(&v, &home.join(".ssh")), "a link at the top: {:?}", v.rw);
    // `projects/` itself a link.
    std::fs::remove_file(cfg.join("projects").join(name_of(&a))).unwrap();
    std::fs::rename(cfg.join("projects"), home.join("elsewhere")).unwrap();
    symlink(home.join("elsewhere"), cfg.join("projects")).unwrap();
    let v = view_of(&home, &k2, &a, &tmp, &env, Some(both.as_slice()));
    assert!(!v.rw.iter().any(|r| r.contains(&name_of(&a))), "{:?}", v.rw);
    let _ = std::fs::remove_dir_all(&root);
}

/// Before the view: its own project folder and the folders Claude Code
/// writes each run are made, never through a link, never for a shared name.
#[test]
fn prepare_makes_its_own_project_folder_and_never_through_a_link() {
    let (root, home, k2, a, b, tmp) = scratch_in(&std::env::temp_dir(), "prep");
    let env = BTreeMap::new();
    let both = vec![a.clone(), b.clone()];
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &a, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(both.as_slice()) };
    prepare_claude_home(&i);
    let cfg = home.join(".claude");
    assert!(cfg.join("projects").join(name_of(&a)).is_dir());
    for d in CLAUDE_SESSION_DIRS {
        assert!(cfg.join(d).is_dir(), "{d}");
    }
    assert!(!cfg.join("projects").join(name_of(&b)).exists(), "only its own");
    // A link for `projects/`: nothing is made through it.
    let (root2, home2, k2b, a2, _b2, tmp2) = scratch_in(&std::env::temp_dir(), "prep-link");
    std::fs::create_dir_all(home2.join(".claude")).unwrap();
    std::fs::create_dir_all(home2.join("target")).unwrap();
    symlink(home2.join("target"), home2.join(".claude/projects")).unwrap();
    let i = ViewInputs { home: &home2, k2_home: &k2b, workspace: &a2, tmp_dir: &tmp2, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_claude_home(&i);
    assert_eq!(std::fs::read_dir(home2.join("target")).unwrap().count(), 0, "nothing made through the link");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&root2);
}

/// One file operation in the fenced child: `read`, `append`, `create`,
/// `list` or `mkdir`. `Ok` or the error kind.
#[cfg(target_os = "linux")]
fn op(kind: &str, p: &Path) -> Result<(), String> {
    use std::io::Write;
    let r = match kind {
        "read" => std::fs::read(p).map(|_| ()),
        "append" => std::fs::OpenOptions::new().append(true).open(p).and_then(|mut f| f.write_all(b"x")),
        "create" => std::fs::OpenOptions::new().write(true).create_new(true).open(p).and_then(|mut f| f.write_all(b"x")),
        "list" => std::fs::read_dir(p).map(|_| ()),
        "mkdir" => std::fs::create_dir(p),
        other => panic!("op {other}"),
    };
    r.map_err(|e| format!("{:?}", e.kind()))
}

/// On a real kernel: a process fenced with the view reads and writes its
/// own Claude Code project folder (in `~/.claude` and in a login slot) and
/// is refused listing `projects/`, reading, writing or adding to another
/// workspace's folder, making a new one, and a folder whose name another
/// registered workspace shares.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_reaches_only_its_own_claude_project_folder_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_CLAUDE_FENCE_VIEW";
    const OPS: &str = "K2_TEST_CLAUDE_FENCE_OPS";
    const OUT: &str = "K2_TEST_CLAUDE_FENCE_OUT";
    if let (Ok(view), Ok(ops), Ok(out)) = (std::env::var(VIEW), std::env::var(OPS), std::env::var(OUT)) {
        use std::io::Write;
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let ops: Vec<(String, PathBuf)> = serde_json::from_str(&ops).expect("the ops");
        // The results file is opened before the fence (it is outside it).
        let mut f = std::fs::File::create(&out).expect("the results file");
        apply_fence(&view).expect("the fence applies");
        for (kind, p) in ops {
            let got = match op(&kind, &p) {
                Ok(()) => "ok".to_string(),
                Err(e) => e,
            };
            writeln!(f, "{kind} {} {got}", p.display()).expect("a result line");
        }
        std::process::exit(0);
    }
    landlock_abi().expect("this kernel has Landlock");
    // In the build's target folder, not the temp folder (a job sandbox may
    // mount it at /tmp, under the /tmp system rule).
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-claude-fence-tests");
    let (root, home, k2, a, b, tmp) = scratch_in(&base, "ll");
    let (x, y) = (home.join("c/x-y"), home.join("c/x/y"));
    for d in [&x, &y] {
        std::fs::create_dir_all(d).unwrap();
    }
    let slot = k2.join("llm-accounts/claude/acct-1");
    let workspaces = vec![a.clone(), b.clone(), x.clone(), y.clone()];
    // Runs `ops` fenced with the view of `ws`; each op's result, in order.
    let run = |ws: &Path, env: &BTreeMap<String, String>, ops: &[(&str, PathBuf)]| -> Vec<String> {
        let i = ViewInputs { home: &home, k2_home: &k2, workspace: ws, tmp_dir: &tmp, given: env, own_secrets: None, launchers: &[], workspaces: Some(workspaces.as_slice()) };
        prepare_claude_home(&i);
        let view = default_view_in(&i, &[]).expect("the fenced view");
        let ops_json: Vec<(String, PathBuf)> = ops.iter().map(|(k, p)| (k.to_string(), p.clone())).collect();
        let results = root.join(format!("results-{}", uuid::Uuid::new_v4().simple()));
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agent_fence::claude_tests::a_fenced_process_reaches_only_its_own_claude_project_folder_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
            .env(VIEW, serde_json::to_string(&view).unwrap())
            .env(OPS, serde_json::to_string(&ops_json).unwrap())
            .env(OUT, &results)
            .output()
            .expect("the child runs");
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "the child failed: {said}");
        let text = std::fs::read_to_string(&results).unwrap_or_else(|e| panic!("the child wrote no results ({e}): {said}"));
        let got: Vec<String> = text.lines().map(|l| l.rsplit(' ').next().unwrap().to_string()).collect();
        assert_eq!(got.len(), ops.len(), "one line per op: {text}");
        eprintln!("fenced child ({}):\n{text}", ws.display());
        got
    };
    for (what, cfg, beside, env) in [
        ("~/.claude", home.join(".claude"), home.join(".claude.json"), BTreeMap::new()),
        ("a slot", slot.clone(), slot.join(".claude.json"), BTreeMap::from([(CLAUDE_VAR.to_string(), s(&slot))])),
    ] {
        claude_dir(&cfg, &[&b]);
        for d in ["hooks", "shell-snapshots", "ide"] {
            std::fs::create_dir_all(cfg.join(d)).unwrap();
        }
        std::fs::write(cfg.join("shell-snapshots/snapshot-bash-1.sh"), "true\n").unwrap();
        std::fs::write(cfg.join("ide/7777.lock"), "{}").unwrap();
        std::fs::write(&beside, "{}").unwrap();
        let own = cfg.join("projects").join(name_of(&a));
        let other = cfg.join("projects").join(name_of(&b));
        let ops = vec![
            ("create", own.join("s1.jsonl")),
            ("mkdir", own.join("memory")),
            ("create", own.join("memory/MEMORY.md")),
            ("read", own.join("memory/MEMORY.md")),
            ("list", own.clone()),
            ("create", cfg.join("todos/t.json")),
            ("list", cfg.join("projects")),
            ("list", other.clone()),
            ("read", other.join("memory/MEMORY.md")),
            ("append", other.join("memory/MEMORY.md")),
            ("create", other.join("memory/added.md")),
            ("mkdir", cfg.join("projects/-new")),
            ("read", home.join(".claude/projects").join(name_of(&b)).join("memory/MEMORY.md")),
            // Settings, hooks and .claude.json: read, never written.
            ("read", cfg.join("settings.json")),
            ("append", cfg.join("settings.json")),
            ("create", cfg.join("hooks/run.sh")),
            ("append", beside.clone()),
            // Another session's shell snapshot: read-only; IDE tokens: closed.
            ("append", cfg.join("shell-snapshots/snapshot-bash-1.sh")),
            ("read", cfg.join("ide/7777.lock")),
        ];
        let got = run(&a, &env, &ops);
        for (n, ((kind, p), r)) in ops.iter().zip(&got).enumerate() {
            let want_ok = n < 6 || n == 13;
            assert_eq!(r == "ok", want_ok, "{what}: {kind} {}: {r} (want {})", p.display(), if want_ok { "ok" } else { "refused" });
        }
        assert_eq!(std::fs::read_to_string(other.join("memory/MEMORY.md")).unwrap(), "notes", "{what}: another workspace's memory is unchanged");
        assert_eq!(std::fs::read_to_string(cfg.join("settings.json")).unwrap(), "{}", "{what}: settings.json is unchanged");
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), "{}", "{what}: .claude.json is unchanged");
    }
    // A shared project name: refused for the workspace whose path gives it.
    let shared = home.join(".claude/projects").join(name_of(&y));
    let ops = vec![("read", shared.join("memory/MEMORY.md")), ("append", shared.join("memory/MEMORY.md")), ("list", shared.clone())];
    claude_dir(&home.join(".claude"), &[&y]);
    let got = run(&x, &BTreeMap::new(), &ops);
    assert!(got.iter().all(|r| r != "ok"), "a project name another workspace shares: {got:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Lines of `text` that say a file operation was refused.
#[cfg(target_os = "linux")]
fn refusal_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            ["eacces", "eperm", "erofs", "permission denied", "operation not permitted", "read-only file system"].iter().any(|k| l.contains(k))
        })
        .map(|l| l.chars().take(300).collect())
        .collect()
}

/// On a real kernel, Claude Code itself, fenced as a session in the default
/// home: three turns (`-p`, then `-p --continue` twice) against a local
/// stand-in for the Messages API. Each turn answers, the transcript lands
/// in its own project folder, and `.claude.json`, `settings.json` and
/// another workspace's memory are unchanged. Every refused file operation
/// Claude Code reports (its output and `~/.claude/debug`) is printed.
///
/// Run by `scripts/ci/fence-claude-code-run.sh` (it installs Claude Code
/// from npm and starts `tests/data/fence/stub_messages.py`), which sets
/// `K2_TEST_CLAUDE_BIN`, `K2_TEST_CLAUDE_STUB` and `K2_TEST_CLAUDE_RO`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "runs Claude Code under a real Landlock fence: scripts/ci/fence-claude-code-run.sh"]
fn fenced_claude_code_runs_turns_on_a_real_kernel() {
    use std::os::unix::process::CommandExt;
    const VIEW: &str = "K2_TEST_CC_FENCE_VIEW";
    const ARGV: &str = "K2_TEST_CC_ARGV";
    if let (Ok(view), Ok(argv)) = (std::env::var(VIEW), std::env::var(ARGV)) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let argv: Vec<String> = serde_json::from_str(&argv).expect("the argv");
        apply_fence(&view).expect("the fence applies");
        let e = std::process::Command::new(&argv[0]).args(&argv[1..]).env_remove(VIEW).env_remove(ARGV).exec();
        eprintln!("exec {}: {e}", argv[0]);
        std::process::exit(127);
    }
    let need = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} isn't set: run scripts/ci/fence-claude-code-run.sh"));
    let (bin, stub) = (need("K2_TEST_CLAUDE_BIN"), need("K2_TEST_CLAUDE_STUB"));
    let extra_ro: Vec<String> = need("K2_TEST_CLAUDE_RO").split(':').filter(|p| !p.is_empty()).map(str::to_string).collect();
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-claude-code-fence-tests");
    let (root, home, k2, a, b, tmp) = scratch_in(&base, "cc");
    let cfg = home.join(".claude");
    claude_dir(&cfg, &[&b]);
    let key = serde_json::to_string(&s(&canon(&a))).unwrap();
    let claude_json = format!("{{\"hasCompletedOnboarding\":true,\"projects\":{{{key}:{{\"hasTrustDialogAccepted\":true}}}}}}");
    std::fs::write(home.join(".claude.json"), &claude_json).unwrap();
    let workspaces = vec![a.clone(), b.clone()];
    let env = BTreeMap::new();
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &a, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(workspaces.as_slice()) };
    prepare_claude_home(&i);
    let mut view = default_view_in(&i, &[]).expect("the fenced view");
    // Node and the npm install, wherever the box keeps them.
    view.ro.extend(extra_ro);
    let mut said_all = String::new();
    for (n, turn) in [vec!["-p", "turn one"], vec!["-p", "--continue", "turn two: run the tool", "--allowedTools", "Bash"], vec!["-p", "--continue", "turn three"]].iter().enumerate() {
        let mut argv = vec![bin.clone()];
        argv.extend(turn.iter().map(|x| x.to_string()));
        argv.push("--debug".into());
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agent_fence::claude_tests::fenced_claude_code_runs_turns_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
            .env(VIEW, serde_json::to_string(&view).unwrap())
            .env(ARGV, serde_json::to_string(&argv).unwrap())
            .env("HOME", &home)
            .env("TMPDIR", &tmp)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("ANTHROPIC_API_KEY", "sk-ant-api03-fence-test")
            .env("ANTHROPIC_BASE_URL", &stub)
            .env("DISABLE_AUTOUPDATER", "1")
            .env("DISABLE_TELEMETRY", "1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .current_dir(&a)
            .output()
            .expect("the child runs");
        let said = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let short: Vec<&str> = said.lines().filter(|l| !l.contains("[DEBUG]")).collect();
        eprintln!("──── turn {} (exit {:?}) ────\n{}", n + 1, out.status.code(), short.join("\n"));
        assert!(out.status.success(), "turn {}: Claude Code failed fenced: {said}", n + 1);
        assert!(String::from_utf8_lossy(&out.stdout).contains("pong from the stub"), "turn {}: no answer: {said}", n + 1);
        said_all.push_str(&said);
    }
    let own = cfg.join("projects").join(name_of(&a));
    let transcripts: Vec<PathBuf> =
        std::fs::read_dir(&own).expect("its own project folder").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    assert!(!transcripts.is_empty(), "a transcript in its own project folder: {}", own.display());
    // Turn two ran a Bash command (its shell, with the shell snapshot Claude
    // Code makes) and the result is in the transcript.
    let text: String = transcripts.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(text.contains("tool-ran-ok"), "the Bash tool ran fenced: {}", own.display());
    assert_eq!(std::fs::read_to_string(home.join(".claude.json")).unwrap(), claude_json, ".claude.json is unchanged");
    assert_eq!(std::fs::read_to_string(cfg.join("settings.json")).unwrap(), "{}", "settings.json is unchanged");
    assert_eq!(std::fs::read_to_string(cfg.join("projects").join(name_of(&b)).join("memory/MEMORY.md")).unwrap(), "notes");
    let mut debug = String::new();
    if let Ok(rd) = std::fs::read_dir(cfg.join("debug")) {
        for e in rd.flatten() {
            debug.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    let refused = refusal_lines(&format!("{said_all}\n{debug}"));
    eprintln!("──── refused file operations Claude Code reported ({}) ────\n{}", refused.len(), refused.join("\n"));
    let _ = std::fs::remove_dir_all(&root);
}
