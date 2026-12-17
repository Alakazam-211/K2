//! Agent sudo (0.47.1): a fenced process has no root. The fence sets
//! `no_new_privs` before Landlock (`ll::restrict`), so a set-uid `sudo`
//! can't raise it, even where this user has a NOPASSWD rule. Where the
//! kernel has no Landlock, a fenced session never starts (Steward MUST 2):
//! the daemon refuses to wrap it, and the exec helper refuses to run it,
//! never running it without `no_new_privs`.

use super::*;

/// A view for the no-Landlock tests (it is never applied).
fn some_view() -> FenceView {
    FenceView { rw: vec![std::env::temp_dir().to_string_lossy().into_owned()], ro: Vec::new(), required: Vec::new() }
}

/// Steward MUST 2, the exec helper: with no Landlock a fenced session's
/// program never runs (exit [`EXIT_REFUSED`], the refusal on stderr, the
/// program's marker file never made).
#[test]
fn a_fenced_session_never_starts_without_landlock() {
    const ARGV: &str = "K2_TEST_NOLL_ARGV";
    if let Ok(argv) = std::env::var(ARGV) {
        let mut args: Vec<std::ffi::OsString> = vec!["k2-test-helper".into(), ARG.into(), "--".into()];
        args.extend(argv.split('\u{1f}').map(std::ffi::OsString::from));
        std::process::exit(run_from_args(&args));
    }
    let marker = std::env::temp_dir().join(format!("k2-noll-{}", uuid::Uuid::new_v4().simple()));
    let spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: Some(some_view()), unset: Vec::new(), set: BTreeMap::new(), sockblock: None, terminals: None };
    let argv = ["/bin/sh".to_string(), "-c".to_string(), format!("echo ran > '{}'", marker.display())].join("\u{1f}");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::sudo_tests::a_fenced_session_never_starts_without_landlock", "--nocapture", "--test-threads=1"])
        .env(ARGV, argv)
        .env(ENV_SPEC, serde_json::to_string(&spec).unwrap())
        .env(TEST_NO_LANDLOCK_ENV, "1")
        .output()
        .expect("the helper runs");
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(EXIT_REFUSED), "refused, not run: {said}");
    assert!(said.contains("refused to start this terminal") && (said.contains("Landlock") || said.contains("Linux only")), "{said}");
    assert!(!marker.exists(), "the program never ran");
    // The same spec with no fence runs the program (the refusal is the fence's).
    let mut open = spec.clone();
    open.fence = None;
    let argv = ["/bin/sh".to_string(), "-c".to_string(), format!("echo ran > '{}'", marker.display())].join("\u{1f}");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::sudo_tests::a_fenced_session_never_starts_without_landlock", "--nocapture", "--test-threads=1"])
        .env(ARGV, argv)
        .env(ENV_SPEC, serde_json::to_string(&open).unwrap())
        .env(TEST_NO_LANDLOCK_ENV, "1")
        .output()
        .expect("the helper runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(marker.exists(), "unfenced, the program ran");
    let _ = std::fs::remove_file(&marker);
}

/// Steward MUST 2, the fence itself: with no Landlock `apply_fence` fails
/// before it changes anything (this thread's `no_new_privs` as it was).
#[test]
fn apply_fence_without_landlock_changes_nothing() {
    #[cfg(target_os = "linux")]
    // SAFETY: a plain prctl query on this thread.
    let before = unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) };
    TEST_NO_LANDLOCK.with(|c| c.set(true));
    let r = apply_fence(&some_view());
    TEST_NO_LANDLOCK.with(|c| c.set(false));
    let e = r.expect_err("no Landlock, no fence");
    assert!(e.contains("Landlock") || e.contains("Linux only"), "{e}");
    #[cfg(target_os = "linux")]
    {
        // SAFETY: as above.
        let after = unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) };
        assert_eq!(after, before, "no_new_privs untouched by a fence that failed");
    }
}

/// Steward MUST 2, the daemon's side: a fenced session is never wrapped
/// without Landlock (the spawn fails: `daemon_pty` maps the error to a
/// refused spawn); the same session unfenced is.
#[test]
fn the_daemon_never_wraps_a_fenced_session_without_landlock() {
    crate::agent_cgroup::set_exec_helper(std::env::current_exe().unwrap());
    let iso = |fence: bool| crate::agent_cgroup::SessionIsolation {
        ws: "w-noll".into(),
        identity: false,
        root_placed: false,
        fence,
        workspace: Some(std::env::temp_dir()),
        scope: None,
        secrets_dir: None,
        given: Default::default(),
        record: false,
    };
    let env = std::collections::HashMap::new();
    TEST_NO_LANDLOCK.with(|c| c.set(true));
    let fenced = crate::agent_cgroup::wrap(&iso(true), "/bin/sh".into(), Vec::new(), &env);
    let open = crate::agent_cgroup::wrap(&iso(false), "/bin/sh".into(), Vec::new(), &env);
    TEST_NO_LANDLOCK.with(|c| c.set(false));
    let e = fenced.expect_err("a fenced session without Landlock is refused");
    assert!(e.contains("needs Landlock"), "{e}");
    let spec = open.expect("unfenced, it is wrapped").spec;
    assert!(!spec.contains("\"fence\""), "{spec}");
}

/// On a real kernel, as a user whose `sudo -n true` works unfenced (a
/// NOPASSWD rule): fenced with an agent's view, the child has
/// `NoNewPrivs: 1`, still runs `/bin/true`, and `sudo -n true` fails.
///
/// Run on a Linux box with Landlock where this user has passwordless sudo:
/// `cargo test -p k2-core --lib agent_fence::sudo_tests -- --ignored --test-threads=1`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs Landlock and a user whose `sudo -n true` succeeds unfenced (a NOPASSWD rule): run with --ignored on such a Linux box"]
fn a_fenced_process_cannot_sudo_even_with_a_nopasswd_rule() {
    const VIEW: &str = "K2_TEST_SUDO_FENCE_VIEW";
    const OUT: &str = "K2_TEST_SUDO_FENCE_OUT";
    let run = |prog: &str, args: &[&str]| std::process::Command::new(prog).args(args).output().expect("spawn");
    if let (Ok(view), Ok(out)) = (std::env::var(VIEW), std::env::var(OUT)) {
        use std::io::Write;
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let mut f = std::fs::File::create(&out).expect("the results file");
        apply_fence(&view).expect("the fence applies");
        let status = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status");
        let nnp = status.lines().find(|l| l.starts_with("NoNewPrivs:")).unwrap_or("NoNewPrivs: missing").split_whitespace().last().unwrap_or("?").to_string();
        let t = run("/bin/true", &[]);
        let s = run("sudo", &["-n", "true"]);
        writeln!(f, "nnp {nnp}").unwrap();
        writeln!(f, "true {}", t.status.code().unwrap_or(-1)).unwrap();
        writeln!(f, "sudo {}", s.status.code().unwrap_or(-1)).unwrap();
        writeln!(f, "said {}", String::from_utf8_lossy(&s.stderr).replace('\n', " ")).unwrap();
        std::process::exit(0);
    }
    landlock_abi().expect("this kernel has Landlock");
    let unfenced = run("sudo", &["-n", "true"]);
    assert!(unfenced.status.success(), "this user's `sudo -n true` must work unfenced for the test to bite: {}", String::from_utf8_lossy(&unfenced.stderr));
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-sudo-fence-tests");
    std::fs::create_dir_all(&base).unwrap();
    let root = canon(&base).join(format!("k2-sudo-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let env = BTreeMap::new();
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    let view = default_view_in(&i, &[]).expect("the fenced view");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::sudo_tests::a_fenced_process_cannot_sudo_even_with_a_nopasswd_rule", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(OUT, root.join("results"))
        .output()
        .expect("the child runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the child failed: {said}");
    let results = std::fs::read_to_string(root.join("results")).unwrap_or_else(|e| panic!("the child wrote no results ({e}): {said}"));
    eprintln!("fenced child:\n{results}");
    let get = |k: &str| results.lines().find_map(|l| l.strip_prefix(&format!("{k} "))).unwrap_or_else(|| panic!("no {k} line: {results}")).to_string();
    assert_eq!(get("nnp"), "1", "the fence sets no_new_privs: {results}");
    assert_eq!(get("true"), "0", "the fenced child still runs programs: {results}");
    assert_ne!(get("sudo"), "0", "sudo must fail fenced: {results}");
    let _ = std::fs::remove_dir_all(&root);
}
