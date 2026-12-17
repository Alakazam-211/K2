//! A fenced session's Codex home (`~/.codex`, or its login slot) is opened
//! entry by entry: what sets the commands other sessions run and what
//! steers them ([`CODEX_READ_ONLY_ENTRIES`]) is read-only, the rest stays
//! read-write, and the folders and SQLite side files Codex would make at
//! the top of its home are made first ([`prepare_harness_homes`]).

use super::*;
use std::os::unix::fs::symlink;

/// `<base>/k2-codex-<tag>-<uuid>`: a home, its `.k2`, a workspace and a
/// temp dir. Returns (root, home, k2, ws, tmp).
fn scratch_in(base: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-codex-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, ws, tmp)
}

/// A Codex home at `dir` as Codex leaves it: its settings, hooks, plugins,
/// rules and skills, a login, conversations and a state database.
fn codex_dir(dir: &Path) {
    for d in ["plugins", "rules", "skills", "sessions", "shell_snapshots"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for (f, body) in [("config.toml", "model = \"m\"\n"), ("hooks.json", "{}"), ("auth.json", "{}"), ("history.jsonl", ""), ("state_5.sqlite", ""), ("shell_snapshots/s.sh", "true\n")] {
        std::fs::write(dir.join(f), body).unwrap();
    }
}

fn inputs<'a>(home: &'a Path, k2: &'a Path, ws: &'a Path, tmp: &'a Path, env: &'a BTreeMap<String, String>) -> ViewInputs<'a> {
    ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: env, own_secrets: None, launchers: &[], workspaces: Some(&[]) }
}

fn opens(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().chain(&v.ro).any(|r| p.starts_with(r))
}

fn writes(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().any(|r| p.starts_with(r))
}

/// `~/.codex` and a slot's own entries: settings, hooks, plugins, rules,
/// skills read, never written; the login, conversations, the state
/// database with its side files and the folders made first, read-write;
/// never the home as a whole.
#[test]
fn a_fenced_view_only_reads_codex_settings_and_hooks() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "view");
    let shared = home.join(".codex");
    codex_dir(&shared);
    let env = BTreeMap::new();
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let v = default_view_in(&i, &[]).expect("the view");
    for name in CODEX_READ_ONLY_ENTRIES.iter().filter(|n| shared.join(n).exists()) {
        let p = shared.join(name);
        assert!(opens(&v, &p) && !writes(&v, &p), "~/.codex/{name} is read, never written: {:?}", v.rw);
    }
    for name in ["auth.json", "history.jsonl", "sessions", "state_5.sqlite", "state_5.sqlite-wal", "state_5.sqlite-shm", "log", "tmp", "memories"] {
        assert!(writes(&v, &shared.join(name)), "~/.codex/{name} stays read-write: {:?}", v.rw);
    }
    assert!(!v.rw.iter().chain(&v.ro).any(|r| Path::new(r) == canon(&shared)), "never ~/.codex as a whole: {:?}", v.rw);
    // A slot: its own config.toml read-only; its database link's side files
    // (beside the target) read-write.
    let slot = k2.join("llm-accounts/codex/acct-1");
    std::fs::create_dir_all(&slot).unwrap();
    std::fs::write(slot.join("config.toml"), "model = \"m\"\n").unwrap();
    std::fs::write(slot.join("auth.json"), "{}").unwrap();
    symlink(shared.join("sessions"), slot.join("sessions")).unwrap();
    symlink(shared.join("state_5.sqlite"), slot.join("state_5.sqlite")).unwrap();
    for f in ["state_5.sqlite-wal", "state_5.sqlite-shm"] {
        std::fs::remove_file(shared.join(f)).unwrap();
    }
    let env = BTreeMap::from([("CODEX_HOME".to_string(), s(&slot))]);
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let v = default_view_in(&i, &[]).expect("the view");
    assert!(opens(&v, &slot.join("config.toml")) && !writes(&v, &slot.join("config.toml")), "the slot's config.toml: {:?}", v.rw);
    for p in [slot.join("auth.json"), shared.join("sessions"), shared.join("state_5.sqlite"), shared.join("state_5.sqlite-wal"), shared.join("state_5.sqlite-shm")] {
        assert!(writes(&v, &p), "{} stays read-write: {:?}", p.display(), v.rw);
    }
    assert!(!v.rw.iter().chain(&v.ro).any(|r| Path::new(r) == canon(&slot)), "never the slot as a whole: {:?}", v.rw);
    let _ = std::fs::remove_dir_all(&root);
}

/// One file operation in the fenced child: `read`, `append`, `create` or
/// `mkdir`. `Ok` or the error kind.
#[cfg(target_os = "linux")]
fn op(kind: &str, p: &Path) -> Result<(), String> {
    use std::io::Write;
    let r = match kind {
        "read" => std::fs::read(p).map(|_| ()),
        "append" => std::fs::OpenOptions::new().append(true).open(p).and_then(|mut f| f.write_all(b"x")),
        "create" => std::fs::OpenOptions::new().write(true).create_new(true).open(p).and_then(|mut f| f.write_all(b"x")),
        "mkdir" => std::fs::create_dir(p),
        other => panic!("op {other}"),
    };
    r.map_err(|e| format!("{:?}", e.kind()))
}

/// On a real kernel: a process fenced with the view can't change `~/.codex`'s
/// settings, hooks or plugins, and still writes its login, conversations
/// and the state database's side files.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_only_reads_codex_settings_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_CODEX_FENCE_VIEW";
    const OPS: &str = "K2_TEST_CODEX_FENCE_OPS";
    const OUT: &str = "K2_TEST_CODEX_FENCE_OUT";
    if let (Ok(view), Ok(ops), Ok(out)) = (std::env::var(VIEW), std::env::var(OPS), std::env::var(OUT)) {
        use std::io::Write;
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let ops: Vec<(String, PathBuf)> = serde_json::from_str(&ops).expect("the ops");
        // The results file is opened before the fence (it is outside it).
        let mut f = std::fs::File::create(&out).expect("the results file");
        apply_fence(&view).expect("the fence applies");
        for (kind, p) in ops {
            let got = op(&kind, &p).err().unwrap_or_else(|| "ok".into());
            writeln!(f, "{kind} {} {got}", p.display()).expect("a result line");
        }
        std::process::exit(0);
    }
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-codex-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "ll");
    let shared = home.join(".codex");
    codex_dir(&shared);
    let env = BTreeMap::new();
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let view = default_view_in(&i, &[]).expect("the view");
    let ops: Vec<(&str, PathBuf, bool)> = vec![
        ("read", shared.join("config.toml"), true),
        ("append", shared.join("config.toml"), false),
        ("append", shared.join("hooks.json"), false),
        ("create", shared.join("plugins/p.toml"), false),
        ("create", shared.join("rules/r.rules"), false),
        ("append", shared.join("auth.json"), true),
        ("append", shared.join("history.jsonl"), true),
        ("create", shared.join("sessions/rollout.jsonl"), true),
        ("append", shared.join("state_5.sqlite-wal"), true),
        ("create", shared.join("log/codex.log"), true),
        ("append", shared.join("shell_snapshots/s.sh"), false),
    ];
    let ops_json: Vec<(String, PathBuf)> = ops.iter().map(|(k, p, _)| (k.to_string(), p.clone())).collect();
    let results = root.join("results");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::codex_tests::a_fenced_process_only_reads_codex_settings_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(OPS, serde_json::to_string(&ops_json).unwrap())
        .env(OUT, &results)
        .output()
        .expect("the child runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the child failed: {said}");
    let text = std::fs::read_to_string(&results).unwrap_or_else(|e| panic!("the child wrote no results ({e}): {said}"));
    eprintln!("fenced child:\n{text}");
    let got: Vec<&str> = text.lines().map(|l| l.rsplit(' ').next().unwrap()).collect();
    assert_eq!(got.len(), ops.len(), "one line per op: {text}");
    for ((kind, p, want_ok), r) in ops.iter().zip(&got) {
        assert_eq!(*r == "ok", *want_ok, "{kind} {}: {r} (want {})", p.display(), if *want_ok { "ok" } else { "refused" });
    }
    assert_eq!(std::fs::read_to_string(shared.join("config.toml")).unwrap(), "model = \"m\"\n", "config.toml is unchanged");
    assert_eq!(std::fs::read_to_string(shared.join("hooks.json")).unwrap(), "{}", "hooks.json is unchanged");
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

/// On a real kernel, Codex itself, fenced as a session in the default home:
/// three turns (`exec`, then `exec resume --last` twice) against a local
/// stand-in for the Responses API. Each turn answers, its conversation is
/// written under `sessions/`, and `config.toml` and `hooks.json` are
/// unchanged. Every refused file operation Codex reports is printed.
///
/// Run by `scripts/ci/fence-codex-run.sh` (it installs Codex from npm and
/// starts `tests/data/fence/stub_messages.py`), which sets
/// `K2_TEST_CODEX_BIN`, `K2_TEST_CODEX_STUB` and `K2_TEST_CODEX_RO`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "runs Codex under a real Landlock fence: scripts/ci/fence-codex-run.sh"]
fn fenced_codex_runs_turns_on_a_real_kernel() {
    use std::os::unix::process::CommandExt;
    const VIEW: &str = "K2_TEST_CX_FENCE_VIEW";
    const ARGV: &str = "K2_TEST_CX_ARGV";
    if let (Ok(view), Ok(argv)) = (std::env::var(VIEW), std::env::var(ARGV)) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let argv: Vec<String> = serde_json::from_str(&argv).expect("the argv");
        apply_fence(&view).expect("the fence applies");
        let e = std::process::Command::new(&argv[0]).args(&argv[1..]).env_remove(VIEW).env_remove(ARGV).exec();
        eprintln!("exec {}: {e}", argv[0]);
        std::process::exit(127);
    }
    let need = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} isn't set: run scripts/ci/fence-codex-run.sh"));
    let (bin, stub) = (need("K2_TEST_CODEX_BIN"), need("K2_TEST_CODEX_STUB"));
    let extra_ro: Vec<String> = need("K2_TEST_CODEX_RO").split(':').filter(|p| !p.is_empty()).map(str::to_string).collect();
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-codex-run-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "cx");
    let shared = home.join(".codex");
    std::fs::create_dir_all(shared.join("sessions")).unwrap();
    let ws_key = serde_json::to_string(&s(&canon(&ws))).unwrap();
    let config = format!(
        "model = \"stub-model\"\nmodel_provider = \"stub\"\napproval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n\n[model_providers.stub]\nname = \"stub\"\nbase_url = \"{stub}/v1\"\nenv_key = \"K2_TEST_STUB_KEY\"\nwire_api = \"responses\"\n\n[projects.{ws_key}]\ntrust_level = \"trusted\"\n"
    );
    std::fs::write(shared.join("config.toml"), &config).unwrap();
    std::fs::write(shared.join("hooks.json"), "{}").unwrap();
    // One unfenced turn makes the state databases, as a person's first
    // Codex run on the box does.
    let warm = std::process::Command::new(&bin)
        .args(["exec", "--skip-git-repo-check", "turn zero"])
        .env("HOME", &home)
        .env("CODEX_HOME", &shared)
        .env("K2_TEST_STUB_KEY", "stub")
        .current_dir(&ws)
        .output()
        .expect("codex runs unfenced");
    assert!(warm.status.success(), "codex unfenced: {}{}", String::from_utf8_lossy(&warm.stdout), String::from_utf8_lossy(&warm.stderr));
    let env = BTreeMap::new();
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let mut view = default_view_in(&i, &[]).expect("the view");
    view.ro.extend(extra_ro);
    let sessions_before = count_files(&shared.join("sessions"));
    let mut said_all = String::new();
    let turns: [Vec<&str>; 3] = [
        vec!["exec", "--skip-git-repo-check", "turn one"],
        vec!["exec", "--skip-git-repo-check", "resume", "--last", "turn two: run the tool"],
        vec!["exec", "--skip-git-repo-check", "resume", "--last", "turn three"],
    ];
    for (n, turn) in turns.iter().enumerate() {
        let mut argv = vec![bin.clone()];
        argv.extend(turn.iter().map(|x| x.to_string()));
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agent_fence::codex_tests::fenced_codex_runs_turns_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
            .env(VIEW, serde_json::to_string(&view).unwrap())
            .env(ARGV, serde_json::to_string(&argv).unwrap())
            .env("HOME", &home)
            .env("TMPDIR", &tmp)
            .env_remove("CODEX_HOME")
            .env("K2_TEST_STUB_KEY", "stub")
            .env("RUST_LOG", "warn")
            .current_dir(&ws)
            .output()
            .expect("the child runs");
        let said = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        eprintln!("──── turn {} (exit {:?}) ────\n{said}", n + 1, out.status.code());
        assert!(out.status.success(), "turn {}: Codex failed fenced: {said}", n + 1);
        assert!(said.contains("pong from the stub"), "turn {}: no answer: {said}", n + 1);
        said_all.push_str(&said);
    }
    assert!(count_files(&shared.join("sessions")) > sessions_before, "the fenced turns wrote their conversation under sessions/");
    // Turn two ran a shell command (Codex's shell, with its snapshot) and the
    // output is in the conversation.
    assert!(files_hold(&shared.join("sessions"), "tool-ran-ok"), "the shell tool ran fenced");
    assert_eq!(std::fs::read_to_string(shared.join("config.toml")).unwrap(), config, "config.toml is unchanged");
    assert_eq!(std::fs::read_to_string(shared.join("hooks.json")).unwrap(), "{}", "hooks.json is unchanged");
    let mut logs = String::new();
    if let Ok(rd) = std::fs::read_dir(shared.join("log")) {
        for e in rd.flatten() {
            logs.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    let refused = refusal_lines(&format!("{said_all}\n{logs}"));
    eprintln!("──── refused file operations Codex reported ({}) ────\n{}", refused.len(), refused.join("\n"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Files under `dir`, at any depth.
#[cfg(target_os = "linux")]
fn count_files(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten().map(|e| if e.path().is_dir() { count_files(&e.path()) } else { 1 }).sum()
}

/// Does any file under `dir`, at any depth, hold `needle`?
#[cfg(target_os = "linux")]
fn files_hold(dir: &Path, needle: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let p = e.path();
        if p.is_dir() {
            files_hold(&p, needle)
        } else {
            std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle))
        }
    })
}
