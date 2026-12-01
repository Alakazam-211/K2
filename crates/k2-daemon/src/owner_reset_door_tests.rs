//! The root owner reset's daemon side (`owner_reset_door`): a bite per
//! rule. The `#[ignore]` row at the end is root-only (the box runner).

use k2_core::connect_users::{self as cu, Role};
use k2_root_proto::owner_reset::{Attestation, Request, HELPER_TOO_OLD, TTL_SECS, WIRE_V};

use super::*;
use crate::test_support::TempHome;

const NOW: u64 = 1_800_000_000;
const PERSON_CG: &str = "/user.slice/user-0.slice/session-4.scope";

fn judge() -> Judge {
    Judge {
        k2_pids: vec![100],
        daemon_cgroup: Some("/system.slice/k2-daemon.service/daemon".into()),
        daemon_no_new_privs: false,
        agents_rel: Some("/k2agents.slice".into()),
        old_agents_rel: Some("/system.slice/k2-daemon.service/agents".into()),
    }
}

fn req(login: &str, nonce: char, password: &str) -> Request {
    Request {
        v: WIRE_V,
        attestation: Attestation {
            login: login.into(),
            nonce: nonce.to_string().repeat(64),
            issued_at: NOW,
            expires_at: NOW + TTL_SECS,
            caller_pid: 900,
            caller_uid: 0,
            caller_cgroup: PERSON_CG.into(),
        },
        password: password.into(),
    }
}

fn root_peer(cg: &str) -> Peer {
    Peer { uid: 0, pid: 901, cgroup: Some(cg.into()) }
}

fn code(r: Result<(), Reply>) -> String {
    r.expect_err("refused").code.expect("a code")
}

/// The peer: root only, its cgroup read, outside the agents' slice, every
/// agent's cgroup, the old agents' leaf and this daemon's unit.
#[test]
fn the_peer_must_be_root_outside_the_agents() {
    let (j, n) = (judge(), Nonces::default());
    assert_eq!(admit(&root_peer(PERSON_CG), &j, &req("rosa", 'a', "x"), NOW, true, &n), Ok(()));
    assert_eq!(code(admit(&Peer { uid: 1001, ..root_peer(PERSON_CG) }, &j, &req("rosa", 'b', "x"), NOW, true, &n)), "not_root");
    assert_eq!(code(admit(&Peer { cgroup: None, ..root_peer(PERSON_CG) }, &j, &req("rosa", 'b', "x"), NOW, true, &n)), "unidentified");
    for cg in [
        "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope",
        "/k2agents.slice/k2agents-fenced.slice/k2-agent-ws1:0123456789abcdef.scope/sub",
        "/k2agents.slice",
        "/system.slice/k2-daemon.service/agents/a-ws1",
        "/system.slice/k2-daemon.service/agents",
        "/system.slice/k2-daemon.service/daemon",
        "/system.slice/k2-daemon.service",
    ] {
        assert_eq!(code(admit(&root_peer(cg), &j, &req("rosa", 'b', "x"), NOW, true, &n)), "agent", "{cg}");
    }
    // The attestation's caller too.
    let mut r = req("rosa", 'b', "x");
    r.attestation.caller_cgroup = "/system.slice/k2-daemon.service/agents/a-ws1".into();
    assert_eq!(code(admit(&root_peer(PERSON_CG), &j, &r, NOW, true, &n)), "agent");
}

/// The helper must announce the namespace: without it, the exact words.
#[test]
fn a_helper_without_the_flag_is_too_old() {
    let r = admit(&root_peer(PERSON_CG), &judge(), &req("rosa", 'a', "x"), NOW, false, &Nonces::default()).expect_err("old");
    assert_eq!(r.code.as_deref(), Some("helper_old"));
    assert_eq!(r.hint.as_deref(), Some(HELPER_TOO_OLD));
    assert_eq!(HELPER_TOO_OLD, "this server's root helper is too old for an owner reset; update it");
}

fn helper_state(protocol: u32, flag: Option<bool>) -> crate::root_helper::RootHelperState {
    let mut st = crate::root_helper::RootHelperState::missing();
    st.kind = crate::root_helper::Kind::Root;
    st.protocol = protocol;
    let mut v = serde_json::json!({ "protocol": protocol, "namespaces": { "compliance": true } });
    if let Some(f) = flag {
        v["namespaces"]["ownerreset"] = serde_json::json!(f);
    }
    st.version_json = Some(v);
    st
}

/// The flag AND the number, never the number alone.
#[test]
fn the_flag_is_checked_never_the_number_alone() {
    assert!(helper_announces(&helper_state(24, Some(true))));
    assert!(helper_announces(&helper_state(25, Some(true))));
    assert!(!helper_announces(&helper_state(24, None)), "the number alone");
    assert!(!helper_announces(&helper_state(24, Some(false))));
    assert!(!helper_announces(&helper_state(23, Some(true))), "a flag on an older number");
    let mut missing = helper_state(24, Some(true));
    missing.kind = crate::root_helper::Kind::Missing;
    assert!(!helper_announces(&missing));
}

/// The attestation: expired, too long, for another uid; a nonce once.
#[test]
fn an_attestation_is_short_lived_and_works_once() {
    let (j, n) = (judge(), Nonces::default());
    assert_eq!(code(admit(&root_peer(PERSON_CG), &j, &req("rosa", 'a', "x"), NOW + TTL_SECS, true, &n)), "attestation", "expired");
    let mut long = req("rosa", 'a', "x");
    long.attestation.expires_at = NOW + 3600;
    assert_eq!(code(admit(&root_peer(PERSON_CG), &j, &long, NOW, true, &n)), "attestation", "longer than 60 s");
    let mut v2 = req("rosa", 'a', "x");
    v2.v = 2;
    assert_eq!(code(admit(&root_peer(PERSON_CG), &j, &v2, NOW, true, &n)), "bad_request");
    // A refused request never used the nonce up.
    assert_eq!(admit(&root_peer(PERSON_CG), &j, &req("rosa", 'a', "x"), NOW, true, &n), Ok(()));
    assert_eq!(code(admit(&root_peer(PERSON_CG), &j, &req("rosa", 'a', "x"), NOW + 1, true, &n)), "replayed");
    // Another nonce is another attestation.
    assert_eq!(admit(&root_peer(PERSON_CG), &j, &req("rosa", 'c', "x"), NOW + 1, true, &n), Ok(()));
}

fn add(user: &str, role: Role) {
    cu::add_user(user, "old-password-1").expect("add");
    cu::set_role(user, role).expect("role");
}

/// An Owner login: new temporary password, every session ended, one audit
/// row without the password, the notice to that login, pushed to the phone
/// that was paired until the reset (its push row is gone after it).
#[test]
fn an_owner_login_is_reset_signed_out_audited_and_noticed_on_its_phone() {
    let _home = TempHome::new();
    add("rosa", Role::Owner);
    let token = crate::reset_notice::pair_phone("rosa", "pwreset-root-phone");
    assert!(cu::validate_session(&token).is_some());
    let notices = crate::reset_notice::Recorder::default();
    let r = apply(&req("rosa", 'a', "new-password-22"), &root_peer(PERSON_CG), &notices);
    assert!(r.ok, "{r:?}");
    assert_eq!(r.must_change_password, Some(true));
    assert!(r.sessions_ended.expect("count") >= 1);
    assert!(cu::validate_session(&token).is_none(), "signed out");
    assert!(cu::verify("rosa", "new-password-22"));
    assert!(!cu::verify("rosa", "old-password-1"));
    assert!(cu::must_change_password("rosa"), "chosen again at the next sign-in");
    let filed = notices.filed.borrow();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].0, "Your password was reset by an administrator of this server");
    assert_eq!(filed[0].1, "rosa");
    assert_eq!(filed[0].2, vec!["pwreset-root-phone".to_string()], "the phone paired before the reset gets the push");
    let after = k2_core::push_devices::list_devices_for_usernames(&["rosa".to_string()]).expect("rows");
    assert!(after.is_empty(), "the reset ended the phone's session and its push row: {after:?}");
    let audit = serde_json::to_string(&k2_core::auth_audit::tail(10).expect("audit")).expect("json");
    assert!(audit.contains(AUDIT_EVENT) && audit.contains("root:pid=901") && audit.contains(PERSON_CG), "{audit}");
    assert!(!audit.contains("new-password-22"), "{audit}");
}

/// Owner logins only (checked in the store write); the server's password
/// rules hold; an unknown login is refused. Nothing changes on a refusal.
#[test]
fn only_owner_logins_and_the_password_rules() {
    let _home = TempHome::new();
    add("ada", Role::Admin);
    add("mia", Role::Member);
    add("rosa", Role::Owner);
    let none = crate::reset_notice::Recorder::default();
    for login in ["ada", "mia"] {
        let r = apply(&req(login, 'a', "new-password-22"), &root_peer(PERSON_CG), &none);
        assert_eq!(r.code.as_deref(), Some("not_an_owner"), "{login}: {r:?}");
        assert!(cu::verify(login, "old-password-1"), "{login} unchanged");
    }
    let r = apply(&req("rosa", 'a', "short"), &root_peer(PERSON_CG), &none);
    assert_eq!(r.code.as_deref(), Some("password_rules"), "{r:?}");
    assert!(cu::verify("rosa", "old-password-1"));
    let r = apply(&req("ghost", 'a', "new-password-22"), &root_peer(PERSON_CG), &none);
    assert_eq!(r.code.as_deref(), Some("no_such_login"), "{r:?}");
    assert!(none.filed.borrow().is_empty(), "no notice on a refusal");
}

/// Over a real socket, as this (non-root) test process: refused as not
/// root, before the request is looked at; a request over the cap is
/// refused too.
#[cfg(unix)]
#[tokio::test]
async fn the_socket_refuses_a_peer_that_isnt_root() {
    assert_ne!(unsafe { libc::geteuid() }, 0, "this row runs as a normal user; the root row is root_rows_the_socket_admits_root_and_refuses_the_daemon_unit");
    let home = TempHome::short();
    let dir = home.path().join(".k2");
    std::fs::create_dir_all(&dir).expect("k2 dir");
    let path = socket_path(&dir);
    let bodies = [serde_json::to_vec(&req("rosa", 'a', "new-password-22")).expect("json"), vec![b'x'; REQUEST_CAP + 10]];
    let wants = ["not_root", "bad_request"];
    let out = talk(&path, &bodies, judge()).await;
    for (r, want) in out.iter().zip(wants) {
        assert!(!r.ok);
        assert_eq!(r.code.as_deref(), Some(want), "{r:?}");
    }
}

/// Serve `path` for `bodies.len()` connections and send each body on its
/// own connection; the answers, in order.
#[cfg(unix)]
async fn talk(path: &std::path::Path, bodies: &[Vec<u8>], j: Judge) -> Vec<Reply> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::UnixListener::bind(path).expect("bind");
    let nonces = std::sync::Arc::new(Nonces::default());
    let count = bodies.len();
    let server = tokio::spawn(async move {
        for _ in 0..count {
            let (s, _) = l.accept().await.expect("accept");
            handle_conn(s, nonces.clone(), Some(j.clone())).await;
        }
    });
    let mut out = Vec::new();
    for body in bodies {
        let mut c = tokio::net::UnixStream::connect(path).await.expect("connect");
        c.write_all(body).await.expect("send");
        c.shutdown().await.expect("shutdown");
        let mut buf = Vec::new();
        c.read_to_end(&mut buf).await.expect("answer");
        let rest = buf.strip_prefix(GREETING).expect("the greeting comes first");
        out.push(serde_json::from_slice(rest).expect("reply"));
    }
    server.await.expect("server");
    out
}

/// ROOT ROW (box runner, `--ignored`, as root on a Linux box with cgroup
/// v2): over a real socket, a root peer outside the agents gets past the
/// peer checks (to `helper_old`: unit tests see no installed helper), and
/// a root process inside the daemon's unit (here a throwaway unit's
/// `agents` leaf) is refused as an agent. Cleans up its cgroups.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "root row: the box runner runs it as root on a test server"]
async fn root_rows_the_socket_admits_root_and_refuses_the_daemon_unit() {
    assert_eq!(unsafe { libc::geteuid() }, 0, "a root row: run it as root on the box runner");
    let own = std::fs::read_to_string("/proc/self/cgroup").expect("own cgroup");
    let own = own.lines().find_map(|l| l.strip_prefix("0::")).expect("cgroup v2").trim().to_string();
    const UNIT: &str = "/pwreset-rowtest.service";
    assert_eq!(k2_root_proto::owner_reset::cgroup_outside_agents(&own, Some(UNIT)), Ok(()), "the runner itself must run outside the agents ({own})");
    let base = format!("/sys/fs/cgroup{UNIT}");
    let leaf = format!("{base}/agents");
    std::fs::create_dir_all(&leaf).expect("make the throwaway unit's agents leaf");
    let j = Judge { daemon_cgroup: Some(format!("{UNIT}/daemon")), old_agents_rel: Some(format!("{UNIT}/agents")), ..judge() };
    let home = TempHome::short();
    let dir = home.path().join(".k2");
    std::fs::create_dir_all(&dir).expect("k2 dir");
    let path = socket_path(&dir);
    let body = serde_json::to_vec(&req("rosa", 'a', "new-password-22")).expect("json");
    // 1. This root process, outside the agents.
    let out = talk(&path, std::slice::from_ref(&body), j.clone()).await;
    assert_eq!(out[0].code.as_deref(), Some("helper_old"), "{:?}", out[0]);
    // 2. A root child that moved itself into the unit's agents leaf.
    let _ = std::fs::remove_file(&path);
    let l = tokio::net::UnixListener::bind(&path).expect("bind");
    let nonces = std::sync::Arc::new(Nonces::default());
    let jj = j.clone();
    let server = tokio::spawn(async move {
        let (s, _) = l.accept().await.expect("accept");
        handle_conn(s, nonces, Some(jj)).await;
    });
    let script = format!(
        "import os,socket,sys\nopen('{leaf}/cgroup.procs','w').write(str(os.getpid()))\ns=socket.socket(socket.AF_UNIX)\ns.connect(sys.argv[1])\ns.sendall(sys.stdin.buffer.read())\ns.shutdown(socket.SHUT_WR)\nb=b''\nwhile True:\n    c=s.recv(4096)\n    if not c: break\n    b+=c\nsys.stdout.write(b.decode())\n"
    );
    let path2 = path.clone();
    let child = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut c = std::process::Command::new("python3")
            .args(["-I", "-c", &script, &path2.display().to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python3");
        c.stdin.take().expect("stdin").write_all(&body).expect("send");
        c.wait_with_output().expect("child")
    })
    .await
    .expect("join");
    server.await.expect("server");
    let _ = std::fs::remove_dir(&leaf);
    let _ = std::fs::remove_dir(&base);
    assert!(child.status.success(), "the child failed: {child:?}");
    let r: Reply = serde_json::from_slice(child.stdout.strip_prefix(GREETING).expect("the greeting comes first")).expect("reply");
    assert_eq!(r.code.as_deref(), Some("agent"), "{r:?}");
}
