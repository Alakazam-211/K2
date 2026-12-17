//! A fenced session's Grok home (`~/.grok`) is opened entry by entry, like
//! Codex's: what sets the commands other sessions run, what steers them,
//! and Grok's own install are read-only ([`GROK_READ_ONLY_ENTRIES`]); the
//! rest stays read-write, and the folders it makes at the top of its home
//! are made first ([`prepare_harness_homes`]). Gemini's (`~/.gemini`)
//! stays one read-write rule: a fenced Gemini doesn't run with its home
//! opened entry by entry (see `carved_home`).

use super::*;

fn scratch_in(base: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-cli-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, ws, tmp)
}

/// A Grok home as Grok leaves it: settings, plugins, skills, folder trust,
/// its install, sessions and logs.
fn grok_dir(dir: &Path) {
    for d in ["installed-plugins", "skills", "bin", "downloads", "sessions", "logs"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for (f, body) in [("config.toml", "model = \"m\"\n"), ("trusted_folders.toml", ""), ("downloads/grok-linux-x86_64", "#!/bin/sh\n"), ("agent_id", "a")] {
        std::fs::write(dir.join(f), body).unwrap();
    }
}

/// A Gemini home as Gemini leaves it: settings, extensions, commands,
/// policies, folder trust, the projects list, per-project temp and history.
fn gemini_dir(dir: &Path) {
    for d in ["extensions", "commands", "policies", "tmp/a", "history/a"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for (f, body) in [("settings.json", "{}"), ("trustedFolders.json", "{}"), ("projects.json", "{}"), ("oauth_creds.json", "{}")] {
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

/// `~/.grok`: its settings, plugins, trust and install read, never
/// written; sessions, logs, its login and the folders made first,
/// read-write; never the home as a whole. `~/.gemini`: one read-write rule.
#[test]
fn a_fenced_view_only_reads_grok_settings() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "view");
    let (grok, gemini) = (home.join(".grok"), home.join(".gemini"));
    grok_dir(&grok);
    gemini_dir(&gemini);
    let env = BTreeMap::new();
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let v = default_view_in(&i, &[]).expect("the view");
    for (dir, read_only, writable) in [
        (&grok, GROK_READ_ONLY_ENTRIES, &["sessions", "logs", "agent_id", "memory", "upload_queue"][..]),
    ] {
        for name in read_only.iter().filter(|n| dir.join(n).exists()) {
            let p = dir.join(name);
            assert!(opens(&v, &p) && !writes(&v, &p), "{} is read, never written: {:?}", p.display(), v.rw);
        }
        for name in writable {
            assert!(writes(&v, &dir.join(name)), "{} stays read-write: {:?}", dir.join(name).display(), v.rw);
        }
        assert!(!v.rw.iter().chain(&v.ro).any(|r| Path::new(r) == canon(dir)), "never {} as a whole: {:?}", dir.display(), v.rw);
    }
    // Gemini's home stays one read-write rule (see carved_home), and only a
    // session that runs Gemini gets it: this one (no launcher) can't reach it.
    assert!(!opens(&v, &gemini.join("settings.json")), "~/.gemini is closed to a session that doesn't run Gemini: {:?}", v.rw);
    // A Gemini launcher that is there (a plain file in ~/.local/bin).
    std::fs::create_dir_all(home.join(".local/bin")).unwrap();
    std::fs::write(home.join(".local/bin/gemini"), "#!/bin/sh\n").unwrap();
    let launchers = [home.join(".local/bin/gemini")];
    let v = default_view_in(&ViewInputs { launchers: &launchers, ..inputs(&home, &k2, &ws, &tmp, &env) }, &[]).expect("the view");
    assert!(v.rw.contains(&s(&canon(&gemini))), "a Gemini session: ~/.gemini is one read-write rule: {:?}", v.rw);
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

/// On a real kernel: a process fenced with the view can't change Grok's
/// settings, plugins or trust, or its install, and still writes its
/// sessions and logs.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_only_reads_grok_settings_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_CLI_FENCE_VIEW";
    const OPS: &str = "K2_TEST_CLI_FENCE_OPS";
    const OUT: &str = "K2_TEST_CLI_FENCE_OUT";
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
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-cli-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "ll");
    let grok = home.join(".grok");
    grok_dir(&grok);
    gemini_dir(&home.join(".gemini"));
    let env = BTreeMap::new();
    let i = inputs(&home, &k2, &ws, &tmp, &env);
    prepare_harness_homes(&i);
    let view = default_view_in(&i, &[]).expect("the view");
    let ops: Vec<(&str, PathBuf, bool)> = vec![
        ("read", grok.join("config.toml"), true),
        ("append", grok.join("config.toml"), false),
        ("create", grok.join("installed-plugins/p.toml"), false),
        ("append", grok.join("trusted_folders.toml"), false),
        ("append", grok.join("downloads/grok-linux-x86_64"), false),
        ("create", grok.join("bin/grok2"), false),
        ("create", grok.join("sessions/s.json"), true),
        ("create", grok.join("logs/grok.log"), true),
        // Gemini's home: a session that doesn't run Gemini never reaches it.
        ("read", home.join(".gemini/settings.json"), false),
        ("append", home.join(".gemini/settings.json"), false),
    ];
    let ops_json: Vec<(String, PathBuf)> = ops.iter().map(|(k, p, _)| (k.to_string(), p.clone())).collect();
    let results = root.join("results");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::cli_tests::a_fenced_process_only_reads_grok_settings_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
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
    assert_eq!(std::fs::read_to_string(grok.join("config.toml")).unwrap(), "model = \"m\"\n", "Grok's config.toml is unchanged");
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

/// Files under `dir`, at any depth.
#[cfg(target_os = "linux")]
fn count_files(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten().map(|e| if e.path().is_dir() { count_files(&e.path()) } else { 1 }).sum()
}

/// One unfenced turn of a real CLI (as a person's first run on the box,
/// making its home), which must exit 0 and answer.
#[cfg(target_os = "linux")]
fn warm_turn(bin: &str, args: &[&str], env: &[(&str, String)], home: &Path, ws: &Path) {
    // Each turn has two minutes (a CLI that keeps retrying fails, never hangs).
    let mut c = std::process::Command::new("timeout");
    c.args(["120", bin]);
    c.args(args).env("HOME", home).current_dir(ws).stdin(std::process::Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let w = c.output().expect("the CLI runs unfenced");
    let said = format!("{}{}", String::from_utf8_lossy(&w.stdout), String::from_utf8_lossy(&w.stderr));
    assert!(w.status.success() && said.contains("pong from the stub"), "unfenced turn: {said}");
}

/// Each of `turns` of a real CLI fenced as a session in the default home of
/// `home` (the test binary re-run as `test`, applying `view` and executing
/// the CLI); each must exit 0 and answer. Returns everything they printed.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn run_cli_turns(test: &str, view: &FenceView, bin: &str, turns: &[Vec<&str>], env: &[(&str, String)], home: &Path, tmp: &Path, ws: &Path) -> String {
    const VIEW: &str = "K2_TEST_CLI_RUN_VIEW";
    const ARGV: &str = "K2_TEST_CLI_RUN_ARGV";
    let mut all = String::new();
    for (n, turn) in turns.iter().enumerate() {
        let mut argv = vec!["timeout".to_string(), "120".to_string(), bin.to_string()];
        argv.extend(turn.iter().map(|x| x.to_string()));
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--ignored", "--nocapture", "--test-threads=1"])
            .env(VIEW, serde_json::to_string(view).unwrap())
            .env(ARGV, serde_json::to_string(&argv).unwrap())
            .env("HOME", home)
            .env("TMPDIR", tmp)
            .current_dir(ws)
            .stdin(std::process::Stdio::null());
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.output().expect("the child runs");
        let said = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        eprintln!("──── turn {} (exit {:?}) ────\n{said}", n + 1, out.status.code());
        assert!(out.status.success(), "turn {}: fenced run failed: {said}", n + 1);
        assert!(said.contains("pong from the stub"), "turn {}: no answer: {said}", n + 1);
        all.push_str(&said);
    }
    all
}

/// The fenced child of [`run_cli_turns`]: apply the view, exec the CLI.
#[cfg(target_os = "linux")]
fn cli_child() {
    use std::os::unix::process::CommandExt;
    if let (Ok(view), Ok(argv)) = (std::env::var("K2_TEST_CLI_RUN_VIEW"), std::env::var("K2_TEST_CLI_RUN_ARGV")) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let argv: Vec<String> = serde_json::from_str(&argv).expect("the argv");
        apply_fence(&view).expect("the fence applies");
        let e = std::process::Command::new(&argv[0]).args(&argv[1..]).env_remove("K2_TEST_CLI_RUN_VIEW").env_remove("K2_TEST_CLI_RUN_ARGV").exec();
        eprintln!("exec {}: {e}", argv[0]);
        std::process::exit(127);
    }
}

#[cfg(target_os = "linux")]
fn need(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} isn't set: run scripts/ci/fence-cli-run.sh"))
}

/// The view for a CLI run, plus the extra read-only folders (the CLI's
/// install, node) named in `ro_var`.
#[cfg(target_os = "linux")]
fn run_view(home: &Path, k2: &Path, ws: &Path, tmp: &Path, ro_var: &str, bin: &str) -> FenceView {
    let env = BTreeMap::new();
    let launchers = [PathBuf::from(bin)];
    let i = ViewInputs { launchers: &launchers, ..inputs(home, k2, ws, tmp, &env) };
    prepare_harness_homes(&i);
    let mut view = default_view_in(&i, &[]).expect("the view");
    view.ro.extend(need(ro_var).split(':').filter(|p| !p.is_empty()).map(str::to_string));
    view
}

/// On a real kernel, Grok itself, fenced: three turns (`-p`, then
/// `-c -p` twice) against a local stand-in for the Responses API
/// (`GROK_XAI_API_BASE_URL`). Each turn answers, sessions are written, and
/// `config.toml` is unchanged. Every refused file operation Grok reports is
/// printed. Run by `scripts/ci/fence-cli-run.sh grok`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "runs Grok under a real Landlock fence: scripts/ci/fence-cli-run.sh grok"]
fn fenced_grok_runs_turns_on_a_real_kernel() {
    cli_child();
    let (bin, stub) = (need("K2_TEST_GROK_BIN"), need("K2_TEST_CLI_STUB"));
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-grok-run-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "gk");
    let grok = home.join(".grok");
    std::fs::create_dir_all(&grok).unwrap();
    let env = [("GROK_XAI_API_BASE_URL", format!("{stub}/v1")), ("XAI_API_KEY", "stub-key".to_string())];
    let flags = ["--no-memory", "--disable-web-search"];
    let warm: Vec<&str> = ["-p", "turn zero"].into_iter().chain(flags).collect();
    // The unfenced turn makes Grok's home; the view is built after it.
    warm_turn(&bin, &warm, &env, &home, &ws);
    let config_before = std::fs::read_to_string(grok.join("config.toml")).expect("Grok wrote its config.toml");
    let view = run_view(&home, &k2, &ws, &tmp, "K2_TEST_CLI_RO", &bin);
    let sessions_before = count_files(&grok.join("sessions"));
    let turns: Vec<Vec<&str>> = vec![
        ["-p", "turn one"].into_iter().chain(flags).collect(),
        ["-c", "-p", "turn two"].into_iter().chain(flags).collect(),
        ["-c", "-p", "turn three"].into_iter().chain(flags).collect(),
    ];
    let said = run_cli_turns("agent_fence::cli_tests::fenced_grok_runs_turns_on_a_real_kernel", &view, &bin, &turns, &env, &home, &tmp, &ws);
    assert!(count_files(&grok.join("sessions")) > sessions_before, "the fenced turns wrote sessions");
    assert_eq!(std::fs::read_to_string(grok.join("config.toml")).unwrap(), config_before, "config.toml is unchanged");
    let mut logs = String::new();
    if let Ok(rd) = std::fs::read_dir(grok.join("logs")) {
        for e in rd.flatten() {
            logs.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    let refused = refusal_lines(&format!("{said}\n{logs}"));
    eprintln!("──── refused file operations Grok reported ({}) ────\n{}", refused.len(), refused.join("\n"));
    let _ = std::fs::remove_dir_all(&root);
}

/// On a real kernel, Gemini itself, fenced (its home one read-write rule,
/// see `carved_home`): three turns (`-p`, then `--resume latest -p` twice)
/// against a local stand-in for the Gemini API (`GOOGLE_GEMINI_BASE_URL`).
/// Each turn answers, per-project folders are written, and `settings.json`
/// is unchanged. Every refused file operation Gemini reports is printed.
/// Run by `scripts/ci/fence-cli-run.sh gemini`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "runs Gemini under a real Landlock fence: scripts/ci/fence-cli-run.sh gemini"]
fn fenced_gemini_runs_turns_on_a_real_kernel() {
    cli_child();
    let (bin, stub) = (need("K2_TEST_GEMINI_BIN"), need("K2_TEST_CLI_STUB"));
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-gemini-run-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "gm");
    let gemini = home.join(".gemini");
    std::fs::create_dir_all(&gemini).unwrap();
    let settings = "{\"security\":{\"auth\":{\"selectedType\":\"gemini-api-key\"},\"folderTrust\":{\"enabled\":false}},\"selectedAuthType\":\"gemini-api-key\"}";
    std::fs::write(gemini.join("settings.json"), settings).unwrap();
    let env = [("GOOGLE_GEMINI_BASE_URL", stub.clone()), ("GEMINI_API_KEY", "stub-key".to_string())];
    warm_turn(&bin, &["-p", "turn zero"], &env, &home, &ws);
    let view = run_view(&home, &k2, &ws, &tmp, "K2_TEST_CLI_RO", &bin);
    let before = count_files(&gemini.join("tmp"));
    let turns: Vec<Vec<&str>> = vec![vec!["-p", "turn one"], vec!["--resume", "latest", "-p", "turn two"], vec!["--resume", "latest", "-p", "turn three"]];
    let said = run_cli_turns("agent_fence::cli_tests::fenced_gemini_runs_turns_on_a_real_kernel", &view, &bin, &turns, &env, &home, &tmp, &ws);
    assert!(count_files(&gemini.join("tmp")) > before, "the fenced turns wrote under tmp/");
    assert_eq!(std::fs::read_to_string(gemini.join("settings.json")).unwrap(), settings, "settings.json is unchanged");
    let refused = refusal_lines(&said);
    eprintln!("──── refused file operations Gemini reported ({}) ────\n{}", refused.len(), refused.join("\n"));
    let _ = std::fs::remove_dir_all(&root);
}
