//! A fenced session reads only the resolver folders of `/run`
//! ([`RUN_RO`]): never the services' credentials (`/run/credentials/<unit>`),
//! container secrets, users' runtime folders or anything else there.

use super::*;

fn scratch_in(base: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-run-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, ws, tmp)
}

fn view_in(home: &Path, k2: &Path, ws: &Path, tmp: &Path) -> FenceView {
    let env = BTreeMap::new();
    let i = ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    default_view_in(&i, &[]).expect("the fenced view")
}

/// Lexically (the paths needn't exist): does a rule open `p`?
fn opens(v: &FenceView, p: &str) -> bool {
    v.rw.iter().chain(&v.ro).any(|r| Path::new(p).starts_with(r))
}

#[test]
fn a_fenced_view_reads_only_the_resolver_folders_of_run() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "view");
    let v = view_in(&home, &k2, &ws, &tmp);
    for never in [
        "/run",
        "/run/credentials/k2-daemon.service/k2-vault-kek",
        "/run/secrets/db-password",
        "/run/user/1000/bus",
        "/run/docker.sock",
        "/run/a-service-added-later/state",
    ] {
        assert!(!opens(&v, never), "{never} is opened: {:?}", v.ro);
    }
    assert!(opens(&v, "/run/systemd/resolve/stub-resolv.conf"), "the resolver's folder: {:?}", v.ro);
    let _ = std::fs::remove_dir_all(&root);
}

/// On a real kernel: a fenced process is refused a file under `/run` that
/// it reads unfenced, and listing `/run`, and still reads `/etc/resolv.conf`
/// through its link into the resolver's folder.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_reads_only_the_resolver_folders_of_run_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_RUN_FENCE_VIEW";
    const OPS: &str = "K2_TEST_RUN_FENCE_OPS";
    const OUT: &str = "K2_TEST_RUN_FENCE_OUT";
    let read = |p: &Path| std::fs::read(p).map(|_| ()).map_err(|e| format!("{:?}", e.kind()));
    let list = |p: &Path| std::fs::read_dir(p).map(|_| ()).map_err(|e| format!("{:?}", e.kind()));
    if let (Ok(view), Ok(ops), Ok(out)) = (std::env::var(VIEW), std::env::var(OPS), std::env::var(OUT)) {
        use std::io::Write;
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let ops: Vec<(String, PathBuf)> = serde_json::from_str(&ops).expect("the ops");
        // The results file is opened before the fence (it is outside it).
        let mut f = std::fs::File::create(&out).expect("the results file");
        apply_fence(&view).expect("the fence applies");
        for (kind, p) in ops {
            let r = if kind == "list" { list(&p) } else { read(&p) };
            writeln!(f, "{kind} {} {}", p.display(), r.err().unwrap_or_else(|| "ok".into())).expect("a result line");
        }
        std::process::exit(0);
    }
    landlock_abi().expect("this kernel has Landlock");
    // Unfenced first: what the fenced process is then refused.
    let resolv = Path::new("/etc/resolv.conf");
    assert_eq!(read(resolv), Ok(()), "this box's /etc/resolv.conf is readable unfenced");
    let real = canon(resolv);
    let mut files: Vec<PathBuf> = std::fs::read_dir("/run").expect("/run lists unfenced").flatten().map(|e| e.path()).collect();
    files.sort();
    let in_run_ro = |p: &Path| RUN_RO.iter().any(|r| p.starts_with(r));
    let file = files
        .into_iter()
        .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) && !in_run_ro(p) && read(p).is_ok())
        .expect("a file under /run this test reads unfenced (utmp, a pid file)");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-run-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "ll");
    let view = view_in(&home, &k2, &ws, &tmp);
    let ops: Vec<(String, PathBuf)> = vec![
        ("read".into(), resolv.to_path_buf()),
        ("read".into(), real.clone()),
        ("read".into(), file.clone()),
        ("list".into(), PathBuf::from("/run")),
    ];
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::run_tests::a_fenced_process_reads_only_the_resolver_folders_of_run_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(OPS, serde_json::to_string(&ops).unwrap())
        .env(OUT, root.join("results"))
        .output()
        .expect("the child runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the child failed: {said}");
    let stdout = std::fs::read_to_string(root.join("results")).unwrap_or_else(|e| panic!("the child wrote no results ({e}): {said}"));
    let got: Vec<&str> = stdout.lines().map(|l| l.rsplit(' ').next().unwrap()).collect();
    assert_eq!(got.len(), ops.len(), "one line per op: {stdout}");
    eprintln!("fenced child:\n{stdout}");
    assert_eq!(got[0], "ok", "/etc/resolv.conf (-> {}) reads fenced: {stdout}", real.display());
    assert_eq!(got[1], "ok", "{} reads fenced: {stdout}", real.display());
    assert_ne!(got[2], "ok", "{} under /run is refused fenced: {stdout}", file.display());
    assert_ne!(got[3], "ok", "/run doesn't list fenced: {stdout}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Stops a transient unit when the test ends, however it ends.
#[cfg(target_os = "linux")]
struct StopUnit(String);

#[cfg(target_os = "linux")]
impl Drop for StopUnit {
    fn drop(&mut self) {
        let _ = std::process::Command::new("systemctl").args(["stop", &self.0]).status();
    }
}

/// As root on a box with systemd (a root row for the box runner): a
/// transient unit loads a real credential (`LoadCredential=`), which this
/// process reads unfenced under `/run/credentials/<unit>/`, and a process
/// fenced with an agent's view is refused.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "root with systemd: starts a transient unit with a credential (a root row for the box runner)"]
fn a_fenced_process_is_refused_a_real_systemd_credential() {
    use std::os::unix::fs::OpenOptionsExt;
    const VIEW: &str = "K2_TEST_CRED_FENCE_VIEW";
    const CRED: &str = "K2_TEST_CRED_PATH";
    if let (Ok(view), Ok(cred)) = (std::env::var(VIEW), std::env::var(CRED)) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        apply_fence(&view).expect("the fence applies");
        let code = match std::fs::read(&cred) {
            Ok(_) => 3,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => 42,
            Err(e) => {
                eprintln!("{cred}: {e}");
                4
            }
        };
        std::process::exit(code);
    }
    // SAFETY: geteuid has no failure mode.
    assert_eq!(unsafe { libc::geteuid() }, 0, "run as root: it starts a transient systemd unit");
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-cred-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "cred");
    let id = uuid::Uuid::new_v4().simple().to_string();
    let source = root.join("kek");
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&source).expect("the credential's source");
        f.write_all(id.as_bytes()).expect("the credential's value");
    }
    let unit = format!("k2-fence-cred-{}.service", &id[..12]);
    let started = std::process::Command::new("systemd-run")
        .args(["--unit", &unit, "--property", &format!("LoadCredential=k2-vault-kek:{}", source.display()), "--", "/bin/sleep", "300"])
        .status()
        .expect("systemd-run runs");
    assert!(started.success(), "systemd-run started {unit}");
    let _stop = StopUnit(unit.clone());
    let cred = Path::new("/run/credentials").join(&unit).join("k2-vault-kek");
    let t = std::time::Instant::now();
    while !cred.exists() && t.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(std::fs::read_to_string(&cred).expect("the credential reads unfenced"), id, "{}", cred.display());
    let view = view_in(&home, &k2, &ws, &tmp);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::run_tests::a_fenced_process_is_refused_a_real_systemd_credential", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(CRED, &cred)
        .output()
        .expect("the child runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(42), "the fenced process is refused {}: {said}", cred.display());
    let _ = std::fs::remove_dir_all(&root);
}
