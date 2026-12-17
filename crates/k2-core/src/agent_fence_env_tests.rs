//! The exec helper's environment: fixed names, with the program's carried as
//! data ([`helper_env`]). A variable of the session has no effect on the
//! helper and reaches the program, after the fence.

use super::*;

/// The helper is this test binary, re-run as `test`; its argv rides here.
const HELPER_ARGV: &str = "K2_TEST_ENV_HELPER_ARGV";
const SEP: char = '\u{1f}';

fn run_as_helper_when_asked() {
    let Ok(argv) = std::env::var(HELPER_ARGV) else { return };
    let mut args: Vec<std::ffi::OsString> = vec!["k2-test-helper".into(), ARG.into(), "--".into()];
    args.extend(argv.split(SEP).map(std::ffi::OsString::from));
    std::process::exit(run_from_args(&args));
}

/// Run `argv` through the helper started with `env` alone.
fn helper_run(test: &str, env: &BTreeMap<String, String>, argv: &[&str]) -> std::process::Output {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--include-ignored", "--nocapture", "--test-threads=1"])
        .env_clear()
        .envs(env)
        .env(HELPER_ARGV, argv.join(&SEP.to_string()))
        .output()
        .expect("the helper runs")
}

fn plan(n: usize, fence: Option<FenceView>) -> ExecSpec {
    ExecSpec { v: 1, env: Some(n), degrade: None, cgroup: None, wait_cgroup: None, fence, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None }
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Sample session environment variables carried through the exec helper.
fn session_env() -> BTreeMap<String, String> {
    map(&[
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/session/home"),
        ("LD_LIBRARY_PATH", "/opt/person/lib"),
        ("LC_ALL", "C"),
        ("K2_HOOK_TOKEN", "t"),
        ("A_VALUE", "a=b=c \u{e9}"),
        ("EMPTY", ""),
    ])
}

/// The wrapped start's environment holds only these names: the daemon's own
/// home names (with the daemon's values), the plan, and numbered entries.
#[test]
fn the_helpers_environment_holds_only_these_names() {
    crate::agent_cgroup::set_exec_helper(std::env::current_exe().unwrap());
    let iso = crate::agent_cgroup::SessionIsolation {
        ws: "w-env".into(),
        identity: false,
        root_placed: false,
        fence: false,
        workspace: Some(std::env::temp_dir()),
        scope: None,
        secrets_dir: None,
        given: Default::default(),
        record: false,
    };
    let session = session_env();
    // A session's variable under one of the plan's own names isn't carried.
    let mut handed: std::collections::HashMap<String, String> = session.clone().into_iter().collect();
    handed.insert(ENV_SPEC.into(), "{}".into());
    handed.insert(format!("{ENV_ENTRY}0"), "A_MARK=planted".into());
    let w = crate::agent_cgroup::wrap(&iso, "/bin/sh".into(), Vec::new(), &handed).expect("wrapped");
    let own = helper_own_names();
    for (k, v) in &w.env {
        let entry = k.strip_prefix(ENV_ENTRY).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        assert!(entry || k == ENV_SPEC || own.contains(&k.as_str()), "{k} is in the helper's environment");
        if own.contains(&k.as_str()) {
            assert_eq!(std::env::var(k).ok().as_ref(), Some(v), "{k} has the daemon's own value");
        }
    }
    // All of the session's environment is there, as data.
    let carried = program_env(session.len(), |k| w.env.get(k).map(std::ffi::OsString::from)).expect("the entries");
    let carried: BTreeMap<String, String> = carried.into_iter().map(|(k, v)| (k.into_string().unwrap(), v.into_string().unwrap())).collect();
    assert_eq!(carried, session);
    assert_eq!(w.env[ENV_SPEC], w.spec);
}

/// Each carried variable uses the `ENV_ENTRY` prefix and is unwrapped once.
#[test]
fn an_entry_is_a_plain_name_and_is_unwrapped_once() {
    assert!(ENV_ENTRY.starts_with("K2_") && ENV_ENTRY.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'));
    let inner = format!("{ENV_ENTRY}0=A=1");
    let env = program_env(1, |k| (k == format!("{ENV_ENTRY}0")).then(|| inner.clone().into())).expect("one entry");
    assert_eq!(env, vec![(format!("{ENV_ENTRY}0").into(), "A=1".into())]);
    assert_eq!(plain_env_entry(format!("{ENV_ENTRY}7={inner}").as_bytes()), inner.as_bytes());
}

/// On the terminal path, the request's environment is the wrapped one as it
/// is: nothing is added to it between the wrap and the start.
#[test]
fn the_terminal_path_adds_nothing_to_the_wrapped_environment() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal/daemon_pty.rs")).unwrap();
    let from = src.find("child_env = wrapped.env.into_iter().collect();").expect("the wrapped environment");
    let to = from + src[from..].find("let req = SpawnRequest {").expect("the request");
    for adds in ["child_env.insert", "child_env.entry", "child_env.extend", "&mut child_env"] {
        assert!(!src[from..to].contains(adds), "{adds} after the wrap");
    }
    let req = &src[to..to + src[to..].find("};").unwrap()];
    assert!(req.contains("env: child_env,") && req.contains("env_is_whole: helper_spec.is_some(),"));
}

/// The program gets exactly the carried environment, then the plan's drops,
/// then the plan's own settings, which win: nothing of the helper's own. An
/// empty value stays an empty value.
#[test]
fn the_program_gets_the_carried_environment_and_nothing_else() {
    run_as_helper_when_asked();
    let mut session = session_env();
    session.extend(map(&[("TMPDIR", "/session/tmp"), ("SSH_AUTH_SOCK", "/session/agent"), ("CARGO_HOME", "/session/cargo")]));
    let mut spec = plan(session.len(), None);
    fence_env(&mut spec, Path::new("/plan/tmp"));
    // Dropped and set: the setting is last.
    spec.unset.push("K2_HOOK_TOKEN".into());
    spec.unset.push("SET_BY_THE_PLAN".into());
    spec.set.insert("SET_BY_THE_PLAN".into(), "yes".into());
    let env = helper_env(&spec_json(&spec).unwrap(), &session, |k| (k == "HOME").then(|| "/daemon/home".to_string()));
    let out = helper_run("agent_fence::env_tests::the_program_gets_the_carried_environment_and_nothing_else", &env, &["sh", "-c", "echo BEGIN; exec env"]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let at = text.find("BEGIN\n").unwrap_or_else(|| panic!("the program ran: {text} {}", String::from_utf8_lossy(&out.stderr)));
    let mut got: BTreeMap<String, String> = text[at..].lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    // What the shell adds by itself.
    for shells in ["PWD", "OLDPWD", "SHLVL", "_", "__CF_USER_TEXT_ENCODING"] {
        got.remove(shells);
    }
    let mut want = session;
    want.remove("K2_HOOK_TOKEN");
    want.remove("SSH_AUTH_SOCK");
    want.insert("SET_BY_THE_PLAN".into(), "yes".into());
    want.insert("TMPDIR".into(), "/plan/tmp".into());
    for (var, sub) in FENCE_CACHE_ENV {
        want.insert(var.to_string(), format!("/plan/cache/{sub}"));
    }
    assert_eq!(got, want);
    assert_eq!(got.get("EMPTY").map(String::as_str), Some(""));
}

/// A plan whose entries aren't all there, or aren't `NAME=value`, starts
/// nothing.
#[test]
fn a_plan_with_a_missing_or_malformed_entry_is_refused() {
    let get = |m: BTreeMap<String, String>| move |k: &str| m.get(k).map(std::ffi::OsString::from);
    let one = |v: &str| BTreeMap::from([(format!("{ENV_ENTRY}0"), v.to_string())]);
    assert_eq!(program_env(1, get(one("A="))).expect("an empty value").len(), 1);
    assert!(program_env(2, get(one("A=1"))).unwrap_err().contains("is missing"));
    for bad in ["A", "=1", ""] {
        assert!(program_env(1, get(one(bad))).is_err(), "{bad:?}");
    }
}

#[test]
fn an_environ_reader_sees_the_same_entries_before_and_after_the_program_starts() {
    assert_eq!(plain_env_entry(b"K2_JOB_RUN=r1"), b"K2_JOB_RUN=r1");
    assert_eq!(plain_env_entry(format!("{ENV_ENTRY}12=K2_JOB_RUN=r1").as_bytes()), b"K2_JOB_RUN=r1");
    for kept in [format!("{ENV_ENTRY}=A=1"), format!("{ENV_ENTRY}x1=A=1")] {
        assert_eq!(plain_env_entry(kept.as_bytes()), kept.as_bytes());
    }
}

/// Every start of the helper goes through `agent_cgroup::wrap`, whose
/// environment is whole: no other file builds the plan's variables, and
/// each one that starts what it wrapped passes that environment alone.
#[test]
fn every_start_of_the_helper_uses_its_whole_environment() {
    use crate::git_safe::tests::{is_test_file, non_test_lines, rs_files};
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in ["k2-core/src", "k2-daemon/src"] {
        rs_files(&crates.join(c), &mut files);
    }
    assert!(files.len() > 300, "the scan found the sources ({} files)", files.len());
    let mut callers = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&crates).unwrap().to_string_lossy().replace('\\', "/");
        if is_test_file(f) || ["k2-core/src/agent_fence.rs", "k2-core/src/agent_cgroup.rs"].contains(&rel.as_str()) {
            continue;
        }
        let src = std::fs::read_to_string(f).unwrap();
        let code: Vec<String> = non_test_lines(f, &src).into_iter().map(|(_, l)| l.trim().to_string()).filter(|l| !l.starts_with("//")).collect();
        let code = code.join("\n");
        for name in ["helper_env(", "ENV_ENTRY", "env(k2_core::agent_fence::ENV_SPEC", "insert(k2_core::agent_fence::ENV_SPEC", "insert(crate::agent_fence::ENV_SPEC", "exec_helper()"] {
            assert!(!code.contains(name), "{rel} builds the helper's start itself ({name}): use agent_cgroup::wrap");
        }
        if code.contains("agent_cgroup::wrap(") || code.contains("agent_cgroup::wrap_with(") {
            callers.push(rel.clone());
            assert!(code.contains(".env_clear()") || code.contains("env_is_whole: helper_spec.is_some()"), "{rel} starts the helper with more than its own environment");
        }
    }
    callers.sort();
    assert_eq!(
        callers,
        ["k2-core/src/terminal/daemon_pty.rs", "k2-daemon/src/jobs/runner.rs", "k2-daemon/src/publish_runtime.rs"],
        "a new start through the helper: name it here once it passes the wrapped environment whole"
    );
}

/// The session's variables reach the program only.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_session_variable_acts_only_after_the_fence_on_a_real_kernel() {
    run_as_helper_when_asked();
    const TEST: &str = "agent_fence::env_tests::a_session_variable_acts_only_after_the_fence_on_a_real_kernel";
    const LINE: &str = "total startup time in dynamic loader";
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-env-fence-tests");
    std::fs::create_dir_all(&base).unwrap();
    let root = canon(&base).join(format!("t-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(home.join("outside"), "x\n").unwrap();
    let none = BTreeMap::new();
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &none, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    let view = default_view_in(&i, &[]).expect("the view");
    let session = map(&[("PATH", "/usr/bin:/bin"), ("LD_DEBUG", "statistics"), ("A_MARK", "reached")]);
    let env = helper_env(&spec_json(&plan(session.len(), Some(view))).unwrap(), &session, |_| None);
    let script = format!("echo \"mark=$A_MARK loader=$LD_DEBUG\"; if read x < '{}'; then echo was read; else echo was refused; fi", home.join("outside").display());
    let out = helper_run(TEST, &env, &["/bin/sh", "-c", &script]);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("mark=reached loader=statistics"), "the exec helper runs with its own fixed environment; session variables apply to the program only: {said}");
    assert!(said.contains("was refused"), "the program is fenced: {said}");
    assert_eq!(said.matches(LINE).count(), 1, "session variables apply to the program only: {said}");
    let _ = std::fs::remove_dir_all(&root);
}
