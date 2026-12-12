//! `exec run|stop` and the `login` verbs (protocol 25, sudo for agents)
//! over the temp root and fakes of `tests.rs`. Nothing here runs a command
//! as root, sets a password or writes the real /etc/sudoers.d. Each guard
//! has a test that fails when the guard is taken out (the bite list).

use std::os::unix::fs::{symlink, PermissionsExt};
use std::rc::Rc;

use k2_root_proto::login::{self as lg};
use k2_root_proto::paths::{SYSTEMCTL, VISUDO};
use k2_root_proto::rootexec::{self as rx, Approval, RunRequest};
use k2_root_proto::verbs::exit;

use super::apps_tests::{calls_of, json, rule};
use super::{box_root, ok, ExecOut, RootRunOut, T, NOW};

// ── fixtures ────────────────────────────────────────────────────────────

/// A folder (and every folder above it, up to the box's root) root's 0755,
/// whatever umask the test runs under.
fn root_dir(t: &T, abs: &str) {
    std::fs::create_dir_all(t.p(abs)).unwrap();
    let mut d = std::path::PathBuf::from(abs);
    while d.as_os_str() != "/" {
        std::fs::set_permissions(t.p(d.to_str().unwrap()), std::fs::Permissions::from_mode(0o755)).unwrap();
        d.pop();
    }
}

/// A root-owned (here: the runner's, which `root_uid` names) 0755 program
/// in 0755 folders.
fn prog(t: &T, abs: &str) {
    let p = t.p(abs);
    root_dir(t, abs.rsplit_once('/').unwrap().0);
    std::fs::write(&p, "#!fake\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn req(argv: &[&str], nonce_n: u8) -> RunRequest {
    RunRequest {
        v: rx::WIRE_V,
        id: format!("rr_00000000000000{nonce_n:02x}"),
        argv: argv.iter().map(|s| s.to_string()).collect(),
        cwd: "/".into(),
        cwd_dev: 0,
        cwd_ino: 0,
        env: vec![],
        stdin: String::new(),
        timeout_secs: 600,
        workspace: "ws-1".into(),
        nonce: format!("{:032x}", 0xabc0u32 + u32::from(nonce_n)),
        issued_at: NOW - 5,
        expires_at: NOW - 5 + 900,
        approval: Approval::Install,
        approval_ref: String::new(),
    }
}

fn card(argv: &[&str], n: u8) -> RunRequest {
    let mut r = req(argv, n);
    r.approval = Approval::Card;
    r.approval_ref = "pr_42".into();
    r
}

/// `cwd`'s device and inode in the fake box now (what the daemon checked),
/// `(0, 0)` when it isn't there.
fn ident(t: &T, cwd: &str) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(t.p(cwd)).map(|m| (m.dev(), m.ino())).unwrap_or((0, 0))
}

/// Run `r` as the daemon sends it: `cwd`'s identity as it is now.
fn run_req(t: &T, r: &RunRequest) -> crate::Outcome {
    let mut r = r.clone();
    (r.cwd_dev, r.cwd_ino) = ident(t, &r.cwd);
    t.call_in(&["exec", "run"], &serde_json::to_vec(&r).unwrap())
}

fn root_runs(t: &T) -> usize {
    t.exec.0.borrow().root_runs.len()
}

fn apt(t: &T) -> RunRequest {
    prog(t, "/usr/bin/apt-get");
    req(&["apt-get", "install", "-y", "build-essential"], 1)
}

// ── exec run ────────────────────────────────────────────────────────────

#[test]
fn an_install_runs_in_its_own_scope_with_exactly_the_fixed_environment() {
    let t = box_root();
    root_dir(&t, "/srv");
    let mut r = apt(&t);
    r.env = vec![("DEBIAN_FRONTEND".into(), "readline".into())];
    r.cwd = "/srv".into();
    r.timeout_secs = 90;
    let o = run_req(&t, &r);
    ok(&o);
    let v = json(&o);
    assert_eq!((v["ok"].as_bool(), v["exit"].as_i64(), v["timed_out"].as_bool()), (Some(true), Some(0), Some(false)), "{v}");
    assert_eq!(v["stdout"]["head"], "done");
    let runs = t.exec.0.borrow().root_runs.clone();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.unit, "k2-root-run-rr_0000000000000001.scope");
    assert_eq!(run.argv, vec!["/usr/bin/apt-get", "install", "-y", "build-essential"], "argv[0] resolved on root's PATH");
    assert_eq!(run.cwd, "/srv");
    assert_eq!(run.timeout, std::time::Duration::from_secs(90));
    let mut want: Vec<(String, String)> = rx::base_env().into_iter().filter(|(k, _)| *k != "DEBIAN_FRONTEND").map(|(k, v)| (k.into(), v.into())).collect();
    want.push(("DEBIAN_FRONTEND".into(), "readline".into()));
    assert_eq!(run.env, want, "the base plus the request's words, nothing from the caller's environment");
    assert!(run.stdin.is_empty());
    // The audit line: the run, the workspace, why, the argv. Never output.
    let line = t.audit.0.borrow().last().cloned().unwrap();
    let a: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(a["ns"], "exec");
    assert_eq!(a["runId"], "rr_0000000000000001");
    assert_eq!(a["workspace"], "ws-1");
    assert_eq!(a["approval"], "install");
    assert_eq!(a["argv"], "apt-get install -y build-essential");
    assert_eq!(a["argvSha256"], crate::root_exec::argv_sha256(&r.argv));
    assert_eq!(a["exit"], 0);
    assert!(!line.contains("done") && !line.contains("readline"), "no output, no env values: {line}");
}

#[test]
fn an_install_with_any_env_word_but_debian_frontend_is_a_card_and_runs_only_as_one() {
    let t = box_root();
    let mut r = apt(&t);
    r.env = vec![("http_proxy".into(), "http://proxy:3128".into())];
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::ARGV, rx::NOT_AN_INSTALL));
    r.env = vec![("DEBIAN_FRONTEND".into(), "noninteractive".into()), ("OPENSSL_CONF".into(), "/tmp/x.cnf".into())];
    assert_eq!(run_req(&t, &r).stderr, rx::NOT_AN_INSTALL);
    assert_eq!(root_runs(&t), 0);
    // On a person's card the same words pass, and never reach the audit.
    let mut c = card(&["apt-get", "install", "-y", "build-essential"], 2);
    c.env = vec![("http_proxy".into(), "http://proxy:3128".into())];
    ok(&run_req(&t, &c));
    assert!(t.exec.0.borrow().root_runs[0].env.contains(&("http_proxy".to_string(), "http://proxy:3128".to_string())));
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains("proxy:3128")));
}

#[test]
fn stdin_text_goes_to_the_command_and_never_to_the_audit() {
    let t = box_root();
    prog(&t, "/usr/bin/tee");
    let mut r = card(&["tee", "/etc/apt/sources.list.d/docker.list"], 2);
    r.stdin = "deb [signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu noble stable\n".into();
    ok(&run_req(&t, &r));
    assert_eq!(t.exec.0.borrow().root_runs[0].stdin, r.stdin.as_bytes());
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains("signed-by")));
}

#[test]
fn a_code_path_in_the_environment_is_refused_and_nothing_runs() {
    let t = box_root();
    let mut r = apt(&t);
    r.env = vec![("LD_PRELOAD".into(), "/tmp/x.so".into())];
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::ARGV, rx::BAD_REQUEST));
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn a_nonce_is_spent_once() {
    let t = box_root();
    let r = apt(&t);
    ok(&run_req(&t, &r));
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::NONCE_USED));
    assert_eq!(root_runs(&t), 1);
    // Another nonce runs; the file keeps both until they expire.
    let mut r2 = r.clone();
    r2.nonce = format!("{:032x}", 7);
    ok(&run_req(&t, &r2));
    let kept = std::fs::read_to_string(t.p(rx::NONCE_FILE)).unwrap();
    assert_eq!(kept.lines().count(), 2, "{kept}");
}

#[test]
fn expired_nonces_are_dropped_from_the_file() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/var/lib/k2-root-helper")).unwrap();
    std::fs::write(t.p(rx::NONCE_FILE), format!("{:032x} {}\n", 1, NOW - 3600)).unwrap();
    ok(&run_req(&t, &apt(&t)));
    let kept = std::fs::read_to_string(t.p(rx::NONCE_FILE)).unwrap();
    assert_eq!(kept.lines().count(), 1, "the hour-old nonce went: {kept}");
}

#[test]
fn a_full_nonce_file_is_busy() {
    let t = box_root();
    std::fs::create_dir_all(t.p("/var/lib/k2-root-helper")).unwrap();
    let full: String = (0..rx::MAX_NONCES).map(|i| format!("{i:032x} {}\n", NOW + 600)).collect();
    std::fs::write(t.p(rx::NONCE_FILE), full).unwrap();
    let o = run_req(&t, &apt(&t));
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, "busy"));
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn an_expired_or_future_request_is_refused() {
    let mut t = box_root();
    let r = apt(&t);
    t.ctx.now = || NOW + 2_000;
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::EXPIRED));
    t.ctx.now = || NOW - 1_000;
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::EXPIRED));
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn the_helper_classifies_an_install_again() {
    let t = box_root();
    prog(&t, "/usr/sbin/useradd");
    // A daemon that calls `useradd` an install: written by hand, past the
    // daemon's own check.
    let mut j = serde_json::to_value(req(&["useradd", "bob"], 3)).unwrap();
    j["approval"] = "install".into();
    let o = t.call_in(&["exec", "run"], &serde_json::to_vec(&j).unwrap());
    assert_eq!((o.code, o.stderr.as_str()), (exit::ARGV, rx::NOT_AN_INSTALL));
    let o = run_req(&t, &req(&["apt-get", "-o", "DPkg::Pre-Invoke::=id", "install", "curl"], 4));
    assert_eq!(o.stderr, rx::NOT_AN_INSTALL);
    // The narrowed class (12-08): only repository installs by name. Each of
    // these was an install before; a daemon calling it one is refused.
    for (n, argv) in [
        &["dpkg", "-i", "./x.deb"][..],
        &["apt-get", "install", "-y", "./x.deb"],
        &["dnf", "install", "x.rpm"],
        &["add-apt-repository", "-y", "ppa:a/b"],
        &["tee", "/etc/apt/sources.list.d/docker.list"],
        &["curl", "-fsSL", "https://example.com/k", "-o", "/etc/apt/keyrings/k.asc"],
        &["cp", "x.list", "/etc/apt/sources.list.d/"],
        &["npm", "i", "-g", "--unsafe-perm", "x"],
        &["pip", "install", "-r", "requirements.txt"],
        &["cargo", "install", "ripgrep"],
        &["snap", "install", "code", "--classic"],
        &["zypper", "--gpg-auto-import-keys", "refresh"],
    ]
    .iter()
    .enumerate()
    {
        let o = run_req(&t, &req(argv, 40 + n as u8));
        assert_eq!((o.code, o.stderr.as_str()), (exit::ARGV, rx::NOT_AN_INSTALL), "{argv:?}");
    }
    assert_eq!(root_runs(&t), 0);
    // The same command on a person's card runs.
    ok(&run_req(&t, &card(&["useradd", "bob"], 5)));
    assert_eq!(root_runs(&t), 1);
    let a: serde_json::Value = serde_json::from_str(&t.audit.0.borrow().last().cloned().unwrap()).unwrap();
    assert_eq!((a["approval"].as_str(), a["ref"].as_str()), (Some("card"), Some("pr_42")));
}

#[test]
fn a_program_root_does_not_own_is_refused() {
    let t = box_root();
    let r = apt(&t);
    // Group-writable program.
    std::fs::set_permissions(t.p("/usr/bin/apt-get"), std::fs::Permissions::from_mode(0o775)).unwrap();
    let o = run_req(&t, &r);
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::PROGRAM_NOT_ROOT_OWNED));
    // Root-only program in an other-writable folder.
    std::fs::set_permissions(t.p("/usr/bin/apt-get"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(t.p("/usr/bin"), std::fs::Permissions::from_mode(0o757)).unwrap();
    assert_eq!(run_req(&t, &r).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn a_program_owned_by_another_user_is_refused() {
    let mut t = box_root();
    let r = apt(&t);
    t.ctx.root_uid = t.ctx.root_uid.wrapping_add(1);
    assert_eq!(run_req(&t, &r).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn a_link_to_a_writable_program_is_judged_by_its_target() {
    let t = box_root();
    prog(&t, "/home/k2/bin/evil");
    std::fs::set_permissions(t.p("/home/k2/bin/evil"), std::fs::Permissions::from_mode(0o777)).unwrap();
    std::fs::create_dir_all(t.p("/usr/local/bin")).unwrap();
    symlink(t.p("/home/k2/bin/evil"), t.p("/usr/local/bin/helpful")).unwrap();
    assert_eq!(run_req(&t, &card(&["helpful"], 6)).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn a_bare_name_is_found_on_roots_path_only() {
    let t = box_root();
    prog(&t, "/home/k2/bin/mytool");
    assert_eq!(run_req(&t, &card(&["mytool"], 7)).stderr, rx::PROGRAM_NOT_FOUND);
    assert_eq!(run_req(&t, &card(&["./mytool"], 8)).stderr, rx::PROGRAM_NOT_FOUND);
    assert_eq!(run_req(&t, &card(&["/home/k2/bin/../bin/mytool"], 9)).stderr, rx::PROGRAM_NOT_FOUND);
    assert_eq!(root_runs(&t), 0);
    // An absolute path anywhere root owns runs on a card.
    ok(&run_req(&t, &card(&["/home/k2/bin/mytool"], 10)));
    assert_eq!(t.exec.0.borrow().root_runs[0].argv[0], "/home/k2/bin/mytool");
}

#[test]
fn a_link_in_a_folder_an_agent_can_write_is_never_followed() {
    let t = box_root();
    prog(&t, "/usr/bin/apt-get");
    // /usr/local/bin writable by others, holding a link to the real,
    // root-owned apt-get: the link is refused, though its target is fine.
    root_dir(&t, "/usr/local/bin");
    symlink("../../bin/apt-get", t.p("/usr/local/bin/apt-get")).unwrap();
    std::fs::set_permissions(t.p("/usr/local/bin"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(run_req(&t, &apt(&t)).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(run_req(&t, &card(&["/usr/local/bin/apt-get"], 11)).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(root_runs(&t), 0);
    // A writable folder on root's PATH that doesn't hold the name is passed
    // over (the next folder's real program runs, by its absolute path).
    std::fs::remove_file(t.p("/usr/local/bin/apt-get")).unwrap();
    ok(&run_req(&t, &apt(&t)));
    assert_eq!(t.exec.0.borrow().root_runs[0].argv[0], "/usr/bin/apt-get");
}

#[test]
fn every_folder_on_the_way_is_roots_not_only_the_last() {
    let t = box_root();
    // /opt/shared is writable by others; /opt/shared/sub and the tool
    // inside are root's 0755. Anyone who can write /opt/shared can swap
    // `sub`, so the tool is not root's.
    prog(&t, "/opt/shared/sub/tool");
    std::fs::set_permissions(t.p("/opt/shared"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(run_req(&t, &card(&["/opt/shared/sub/tool"], 12)).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    // A root-owned link on root's PATH into it: refused the same way.
    symlink(t.p("/opt/shared/sub/tool"), t.p("/usr/local/bin/tool")).unwrap();
    assert_eq!(run_req(&t, &card(&["tool"], 13)).stderr, rx::PROGRAM_NOT_ROOT_OWNED);
    assert_eq!(root_runs(&t), 0);
}

#[test]
fn links_through_root_only_folders_resolve_to_the_real_program() {
    let t = box_root();
    // Merged /usr: /bin -> usr/bin, and an alternatives-style chain.
    prog(&t, "/usr/bin/apt-get");
    prog(&t, "/usr/lib/node/bin/node");
    symlink("usr/bin", t.p("/bin")).unwrap();
    root_dir(&t, "/etc/alternatives");
    symlink("../../usr/lib/node/bin/node", t.p("/etc/alternatives/node")).unwrap();
    symlink(t.p("/etc/alternatives/node"), t.p("/usr/bin/node")).unwrap();
    ok(&run_req(&t, &card(&["/bin/apt-get", "install", "x"], 14)));
    ok(&run_req(&t, &card(&["node"], 15)));
    let runs = t.exec.0.borrow().root_runs.clone();
    assert_eq!((runs[0].argv[0].as_str(), runs[1].argv[0].as_str()), ("/usr/bin/apt-get", "/usr/lib/node/bin/node"));
    // A loop of links is not found, never a hang.
    symlink("loop-b", t.p("/usr/local/bin/loop-a")).unwrap();
    symlink("loop-a", t.p("/usr/local/bin/loop-b")).unwrap();
    assert_eq!(run_req(&t, &card(&["loop-a"], 16)).stderr, rx::PROGRAM_NOT_FOUND);
}

#[test]
fn the_working_folder_is_opened_without_following_a_link() {
    let t = box_root();
    root_dir(&t, "/srv/app");
    root_dir(&t, "/home/k2/fenced");
    symlink(t.p("/home/k2/fenced"), t.p("/srv/link")).unwrap();
    let mut r = card(&["/usr/bin/apt-get", "update"], 17);
    prog(&t, "/usr/bin/apt-get");
    for bad in ["/srv/link", "/srv/link/sub", "/srv/missing"] {
        r.cwd = bad.into();
        let o = run_req(&t, &r);
        assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::BAD_CWD), "{bad}");
    }
    assert_eq!(root_runs(&t), 0, "nothing ran, and no nonce was spent");
    r.cwd = "/srv/app".into();
    ok(&run_req(&t, &r));
    let run = t.exec.0.borrow().root_runs[0].clone();
    assert_eq!((run.cwd.as_str(), (run.cwd_dev, run.cwd_ino)), ("/srv/app", ident(&t, "/srv/app")), "the run compares the open folder again");
}

#[test]
fn a_folder_renamed_onto_the_checked_path_is_refused() {
    let t = box_root();
    prog(&t, "/usr/bin/apt-get");
    root_dir(&t, "/srv/app");
    root_dir(&t, "/srv/fenced");
    std::fs::write(t.p("/srv/fenced/secret"), "x").unwrap();
    // The daemon checked /srv/app; then a fenced-style folder is renamed
    // onto that path before the helper runs.
    let mut r = card(&["/usr/bin/apt-get", "update"], 18);
    r.cwd = "/srv/app".into();
    (r.cwd_dev, r.cwd_ino) = ident(&t, "/srv/app");
    std::fs::rename(t.p("/srv/app"), t.p("/srv/app-was")).unwrap();
    std::fs::rename(t.p("/srv/fenced"), t.p("/srv/app")).unwrap();
    let o = t.call_in(&["exec", "run"], &serde_json::to_vec(&r).unwrap());
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, rx::BAD_CWD));
    // Any other identity too (never one near: the next inode may be the
    // renamed folder's own).
    (r.cwd_dev, r.cwd_ino) = (u64::MAX, u64::MAX);
    assert_eq!(t.call_in(&["exec", "run"], &serde_json::to_vec(&r).unwrap()).stderr, rx::BAD_CWD);
    assert_eq!(root_runs(&t), 0, "nothing ran, and no nonce was spent");
    assert!(!t.p(rx::NONCE_FILE).exists());
}

#[test]
fn only_the_daemon_may_run_or_stop() {
    let t = box_root();
    let r = apt(&t);
    t.as_agent();
    let o = run_req(&t, &r);
    assert_eq!(o.code, exit::NOT_DAEMON);
    assert_eq!(t.call(&["exec", "stop", "rr_0000000000000001"]).code, exit::NOT_DAEMON);
    assert_eq!(root_runs(&t), 0);
    assert!(calls_of(&t, SYSTEMCTL).iter().all(|c| !c.starts_with("kill")));
}

#[test]
fn a_timeout_answers_timed_out_with_no_exit() {
    let t = box_root();
    t.exec.0.borrow_mut().root = Some(Rc::new(|_| Ok(RootRunOut { status: None, timed_out: true, ..Default::default() })));
    let v = json(&run_req(&t, &apt(&t)));
    assert_eq!((v["timed_out"].as_bool(), v["exit"].is_null()), (Some(true), true), "{v}");
    let a: serde_json::Value = serde_json::from_str(&t.audit.0.borrow().last().cloned().unwrap()).unwrap();
    assert_eq!(a["timed_out"], true);
}

#[test]
fn stop_kills_the_scope_and_the_run_reports_stopped() {
    let t = box_root();
    // A running scope: systemctl kill succeeds.
    let o = t.call(&["exec", "stop", "rr_0000000000000001"]);
    ok(&o);
    assert_eq!(json(&o)["running"], true);
    // SIGTERM to the whole scope first, a grace while it's active, then
    // SIGKILL for whatever is left, always.
    let unit = "k2-root-run-rr_0000000000000001.scope";
    let calls = calls_of(&t, SYSTEMCTL);
    let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("no {c:?} in {calls:?}"));
    let (term, kill) = (at(&format!("kill --signal=TERM -- {unit}")), at(&format!("kill --signal=KILL -- {unit}")));
    assert!(term < kill, "{calls:?}");
    assert!(calls[term..kill].iter().any(|c| c == &format!("is-active --quiet -- {unit}")), "the grace asks whether it's still active: {calls:?}");
    // A scope that ends at SIGTERM still gets the SIGKILL sweep (a child
    // it left behind), and the grace stops asking at once.
    let t2 = box_root();
    rule(&t2, SYSTEMCTL, "is-active", 3, "");
    ok(&t2.call(&["exec", "stop", "rr_0000000000000002"]));
    let c2 = calls_of(&t2, SYSTEMCTL);
    assert_eq!(c2.iter().filter(|c| c.starts_with("is-active")).count(), 1, "{c2:?}");
    assert_eq!(c2.last().map(String::as_str), Some("kill --signal=KILL -- k2-root-run-rr_0000000000000002.scope"), "{c2:?}");
    assert!(t.p("/run/k2-root-helper.exec-rr_0000000000000001.stopped").exists());
    // The run it killed ends: stopped, no exit, and the marker is gone.
    t.exec.0.borrow_mut().root = Some(Rc::new(|_| Ok(RootRunOut { status: Some(137), ..Default::default() })));
    let v = json(&run_req(&t, &apt(&t)));
    assert_eq!((v["stopped"].as_bool(), v["exit"].is_null()), (Some(true), true), "{v}");
    assert!(!t.p("/run/k2-root-helper.exec-rr_0000000000000001.stopped").exists());
}

#[test]
fn stopping_an_unknown_run_answers_not_running_and_leaves_no_marker() {
    let t = box_root();
    rule(&t, SYSTEMCTL, "k2-root-run-rr_00000000000000ff.scope", 1, "");
    let o = t.call(&["exec", "stop", "rr_00000000000000ff"]);
    ok(&o);
    assert_eq!(json(&o)["running"], false);
    assert!(!t.p("/run/k2-root-helper.exec-rr_00000000000000ff.stopped").exists());
}

#[test]
fn output_keeps_its_head_and_tail_in_bounded_memory() {
    let mut ht = crate::ctx::HeadTail::new(rx::OUTPUT_HEAD, rx::OUTPUT_TAIL);
    let chunk = vec![b'a'; 100_000];
    for _ in 0..10 {
        ht.push(&chunk);
    }
    ht.push(b"THE END");
    let c = ht.finish();
    assert_eq!(c.head.len(), rx::OUTPUT_HEAD);
    assert_eq!(c.tail.len(), rx::OUTPUT_TAIL);
    assert!(c.tail.ends_with("THE END"));
    assert_eq!(c.dropped as usize, 1_000_007 - rx::OUTPUT_HEAD - rx::OUTPUT_TAIL);
    let mut small = crate::ctx::HeadTail::new(rx::OUTPUT_HEAD, rx::OUTPUT_TAIL);
    small.push(b"hello");
    assert_eq!(small.finish(), rx::Captured::of(b"hello"));
}

#[test]
fn exec_never_takes_the_global_lock() {
    let t = box_root();
    // Another helper call holds the exec namespace's lock file (it never
    // should be taken): the run still goes, only the nonce lock is used.
    let r = apt(&t);
    ok(&run_req(&t, &r));
    assert!(!t.p("/run/k2-root-helper.exec.lock").exists());
    assert!(t.p("/run/k2-root-helper.exec-nonce.lock").exists());
}

// ── login ───────────────────────────────────────────────────────────────

const OUTSIDE: &str = "/etc/sudoers.d/50-k2-customer-sudo";
const OUTSIDE_RULE: &str = "k2 ALL=(ALL) NOPASSWD:ALL\n";

fn outside(t: &T) {
    std::fs::write(t.p(OUTSIDE), OUTSIDE_RULE).unwrap();
}

fn mode(t: &T, abs: &str) -> u32 {
    std::fs::metadata(t.p(abs)).unwrap().permissions().mode() & 0o7777
}

fn dot_files(t: &T) -> Vec<String> {
    std::fs::read_dir(t.p("/etc/sudoers.d"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect()
}

#[test]
fn nopasswd_on_writes_exactly_the_rule_root_only_0440_after_visudo() {
    let t = box_root();
    let o = t.call(&["login", "nopasswd", "on"]);
    ok(&o);
    assert_eq!(json(&o)["changed"], true);
    assert_eq!(std::fs::read_to_string(t.p(lg::NOPASSWD_PATH)).unwrap(), lg::nopasswd_rule("k2"));
    assert_eq!(mode(&t, lg::NOPASSWD_PATH), 0o440);
    let checks = calls_of(&t, VISUDO);
    assert_eq!(checks.len(), 2, "{checks:?}");
    assert!(checks[0].starts_with("-c -q -f ") && checks[0].contains("/etc/sudoers.d/.k2-agents-nopasswd.k2tmp."), "{checks:?}");
    assert_eq!(checks[1], "-c -q");
    assert!(dot_files(&t).is_empty());
    // Again: unchanged, nothing rewritten.
    assert_eq!(json(&t.call(&["login", "nopasswd", "on"]))["changed"], false);
}

#[test]
fn nopasswd_off_removes_only_k5s_file_and_names_what_still_grants_it() {
    let t = box_root();
    outside(&t);
    ok(&t.call(&["login", "nopasswd", "on"]));
    let o = t.call(&["login", "nopasswd", "off"]);
    ok(&o);
    let v = json(&o);
    assert_eq!(v["changed"], true);
    assert!(!t.p(lg::NOPASSWD_PATH).exists());
    assert_eq!(std::fs::read_to_string(t.p(OUTSIDE)).unwrap(), OUTSIDE_RULE, "a drop-in K5 didn't write is never touched");
    assert_eq!(v["still_granted_by"], serde_json::json!([OUTSIDE]));
    // Off when already off: nothing to do, still says who grants it.
    let v = json(&t.call(&["login", "nopasswd", "off"]));
    assert_eq!((v["changed"].as_bool(), v["still_granted_by"][0].as_str()), (Some(false), Some(OUTSIDE)));
}

#[test]
fn a_visudo_refusal_leaves_no_file_at_all() {
    let t = box_root();
    rule(&t, VISUDO, "-f", 1, "");
    let o = t.call(&["login", "nopasswd", "on"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(!t.p(lg::NOPASSWD_PATH).exists());
    assert!(dot_files(&t).is_empty(), "no temp left: {:?}", dot_files(&t));
    let o = t.call(&["login", "sudo-rule", "on"]);
    assert_eq!(o.code, exit::STATE);
    assert!(!t.p(lg::OWNER_RULE_PATH).exists());
    assert!(dot_files(&t).is_empty());
}

#[test]
fn a_whole_config_refusal_takes_the_rule_back_out() {
    let t = box_root();
    t.exec.0.borrow_mut().programs.insert(
        VISUDO.into(),
        Rc::new(|args: &[String]| ExecOut { status: if args.iter().any(|a| a == "-f") { 0 } else { 1 }, ..Default::default() }),
    );
    let o = t.call(&["login", "nopasswd", "on"]);
    assert_eq!(o.code, exit::STATE);
    assert!(!t.p(lg::NOPASSWD_PATH).exists());
    assert!(dot_files(&t).is_empty());
}

#[test]
fn a_link_at_k5s_path_is_refused_and_left_alone() {
    let t = box_root();
    std::fs::write(t.p("/etc/target"), "x").unwrap();
    symlink(t.p("/etc/target"), t.p(lg::NOPASSWD_PATH)).unwrap();
    assert_eq!(t.call(&["login", "nopasswd", "on"]).code, exit::STATE);
    assert_eq!(t.call(&["login", "nopasswd", "off"]).code, exit::STATE);
    assert!(std::fs::symlink_metadata(t.p(lg::NOPASSWD_PATH)).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(t.p("/etc/target")).unwrap(), "x");
}

#[test]
fn the_sudoers_writer_takes_only_a_file_sudo_reads_in_sudoers_d() {
    let t = box_root();
    std::fs::write(t.p("/etc/hosts"), "127.0.0.1 localhost\n").unwrap();
    for abs in ["/etc/hosts", "/etc/sudoers.d/x.conf", "/etc/sudoers.d/x~", "/etc/sudoers.d/", "/etc/sudoers.d/sub/x", "relative"] {
        let r = crate::login::set_file(&t.ctx, abs, lg::OnOff::On, "x\n");
        assert_eq!(r.map_err(|f| f.code), Err(exit::ARGV), "{abs}");
    }
    assert_eq!(std::fs::read_to_string(t.p("/etc/hosts")).unwrap(), "127.0.0.1 localhost\n");
    assert!(crate::root_exec::stop(&t.ctx, "../../etc/x").is_err());
}

#[test]
fn the_owner_rule_is_written_exactly_and_never_touches_an_outside_drop_in() {
    let t = box_root();
    outside(&t);
    ok(&t.call(&["login", "sudo-rule", "on"]));
    assert_eq!(std::fs::read_to_string(t.p(lg::OWNER_RULE_PATH)).unwrap(), lg::owner_rule("k2"));
    assert_eq!(mode(&t, lg::OWNER_RULE_PATH), 0o440);
    assert_eq!(std::fs::read_to_string(t.p(OUTSIDE)).unwrap(), OUTSIDE_RULE);
    ok(&t.call(&["login", "sudo-rule", "off"]));
    assert!(!t.p(lg::OWNER_RULE_PATH).exists());
    assert_eq!(std::fs::read_to_string(t.p(OUTSIDE)).unwrap(), OUTSIDE_RULE);
}

#[test]
fn set_password_goes_to_chpasswd_on_stdin_only_and_is_never_logged() {
    let t = box_root();
    let pw = "Abcdefgh12345678xyz";
    let o = t.call_in(&["login", "set-password"], format!("{pw}\n").as_bytes());
    ok(&o);
    let calls: Vec<_> = t.calls().into_iter().filter(|(p, _, _)| p == lg::CHPASSWD).collect();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.is_empty(), "no argv: {:?}", calls[0].1);
    assert_eq!(calls[0].2.as_deref(), Some(format!("k2:{pw}\n").as_bytes()));
    assert!(!String::from_utf8_lossy(&o.stdout).contains(pw));
    assert!(t.audit.0.borrow().iter().all(|l| !l.contains(pw)));
    // A failing chpasswd (one that even echoes its input) says only its exit.
    t.exec.0.borrow_mut().programs_in.insert(
        lg::CHPASSWD.into(),
        Rc::new(|_: &[String], stdin: Option<&[u8]>| ExecOut { status: 1, stdout: vec![], stderr: stdin.unwrap_or_default().to_vec() }),
    );
    let o = t.call_in(&["login", "set-password"], format!("{pw}\n").as_bytes());
    assert_eq!(o.code, exit::IO);
    assert!(!o.stderr.contains(pw), "{}", o.stderr);
}

#[test]
fn set_password_refuses_a_bad_password_before_chpasswd() {
    let t = box_root();
    for bad in [&b"short\n"[..], b"has a space in it 12345\n", b"colon:in:it:12345678\n", b"Abcdefgh12345678\nk2:x\n"] {
        assert_eq!(t.call_in(&["login", "set-password"], bad).code, exit::ARGV, "{:?}", String::from_utf8_lossy(bad));
    }
    assert!(calls_of(&t, lg::CHPASSWD).is_empty());
}

#[test]
fn the_login_verbs_are_the_daemons_only() {
    let t = box_root();
    t.as_agent();
    for args in [&["login", "set-password"][..], &["login", "nopasswd", "on"], &["login", "sudo-rule", "on"], &["login", "status"]] {
        assert_eq!(t.call_in(args, b"Abcdefgh12345678\n").code, exit::NOT_DAEMON, "{args:?}");
    }
    assert!(calls_of(&t, lg::CHPASSWD).is_empty());
    assert!(!t.p(lg::NOPASSWD_PATH).exists());
}

#[test]
fn a_root_daemon_user_gets_no_server_login() {
    let t = box_root();
    let toml = "[[daemon]]\nuser = \"root\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n";
    std::fs::write(t.p(k2_root_proto::paths::DAEMON_TOML), toml).unwrap();
    t.procs.0.borrow_mut().users.insert("root".into(), 0);
    let o = t.call_in(&["login", "set-password"], b"Abcdefgh12345678\n");
    assert_ne!(o.code, exit::OK);
    assert!(calls_of(&t, lg::CHPASSWD).is_empty());
    assert_ne!(t.call(&["login", "nopasswd", "on"]).code, exit::OK);
    assert!(!t.p(lg::NOPASSWD_PATH).exists());
}

#[test]
fn status_reports_k5s_files_and_drop_ins_set_outside_k5() {
    let t = box_root();
    rule(&t, lg::PASSWD, "-S", 0, "k2 P 12/03/2026 0 99999 7 -1\n");
    outside(&t);
    std::fs::write(t.p("/etc/sudoers.d/90-cloud-init-users"), "# cloud\nk2 ALL=(ALL:ALL)  NOPASSWD: ALL\n").unwrap();
    // sudo skips a name with a '.', so status does too.
    std::fs::write(t.p("/etc/sudoers.d/README.txt"), OUTSIDE_RULE).unwrap();
    std::fs::write(t.p("/etc/sudoers.d/60-bob"), "bob ALL=(ALL) NOPASSWD:ALL\n").unwrap();
    ok(&t.call(&["login", "nopasswd", "on"]));
    let v = json(&t.call(&["login", "status"]));
    assert_eq!(v["user"], "k2");
    assert_eq!(v["password_set"], true);
    assert_eq!(v["nopasswd"], true);
    assert_eq!(v["sudo_rule"], false);
    assert_eq!(v["nopasswd_outside"], serde_json::json!([OUTSIDE, "/etc/sudoers.d/90-cloud-init-users"]), "K5's own file is not 'outside'");
    // A locked password reads as not set.
    t.exec.0.borrow_mut().rules.clear();
    rule(&t, lg::PASSWD, "-S", 0, "k2 L 12/03/2026 0 99999 7 -1\n");
    assert_eq!(json(&t.call(&["login", "status"]))["password_set"], false);
}

const SUDO_L: &str = "Matching Defaults entries for k2 on box:\n    env_reset\n\nUser k2 may run the following commands on box:\n";

#[test]
fn status_also_reads_what_sudo_itself_says_as_root() {
    let t = box_root();
    // No file names k2, but a group rule (in /etc/sudoers) gives it
    // NOPASSWD: ALL. Only sudo -l sees that.
    rule(&t, k2_root_proto::paths::SUDO_PATH, "-U", 0, &format!("{SUDO_L}    (ALL : ALL) NOPASSWD: ALL\n"));
    let v = json(&t.call(&["login", "status"]));
    assert_eq!((v["nopasswd"].as_bool(), v["nopasswd_outside"].as_array().map(Vec::len)), (Some(false), Some(0)), "{v}");
    assert_eq!(v["sudo_l_nopasswd_all"], true, "{v}");
    let asked = calls_of(&t, k2_root_proto::paths::SUDO_PATH);
    assert_eq!(asked, vec!["-n -l -U k2".to_string()], "as root, never waiting for a password");
    // sudo's own order: a password rule after it takes it back.
    t.exec.0.borrow_mut().rules.clear();
    rule(&t, k2_root_proto::paths::SUDO_PATH, "-U", 0, &format!("{SUDO_L}    (ALL : ALL) NOPASSWD: ALL\n    (ALL : ALL) ALL\n"));
    assert_eq!(json(&t.call(&["login", "status"]))["sudo_l_nopasswd_all"], false);
    // Unreadable (no sudo, or an answer that isn't sudo's list): unknown.
    t.exec.0.borrow_mut().rules.clear();
    rule(&t, k2_root_proto::paths::SUDO_PATH, "-U", 1, "sudo: unknown user k2\n");
    assert!(json(&t.call(&["login", "status"]))["sudo_l_nopasswd_all"].is_null());
}

#[test]
fn version_announces_exec_and_login_from_protocol_25() {
    let t = box_root();
    let v = json(&t.call(&["helper", "version"]));
    // exec and login came in 25; the walls' record mode (26) is on top.
    assert_eq!(v["protocol"], 26);
    assert_eq!(k2_root_proto::version::EXEC_MIN_PROTOCOL, 25);
    assert_eq!(k2_root_proto::version::LOGIN_MIN_PROTOCOL, 25);
    assert_eq!(v["namespaces"]["exec"], true, "{v}");
    assert_eq!(v["namespaces"]["login"], true, "{v}");
    assert_eq!(v["namespaces"][rx::EXEC_CWD_FEATURE], true, "exec run compares the checked folder: {v}");
    assert!(crate::BUILD_MARKER.contains(" proto=26 "), "{}", crate::BUILD_MARKER);
}
