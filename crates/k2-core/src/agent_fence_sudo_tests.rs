//! Agent sudo (0.47.1): a fenced process has no root. The fence sets
//! `no_new_privs` before Landlock (`ll::restrict`), so a set-uid `sudo`
//! can't raise it, even where this user has a NOPASSWD rule.

#[cfg(target_os = "linux")]
use super::*;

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
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, env: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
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
