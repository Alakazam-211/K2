use super::*;

/// P74 (V2): an agent under k2-ptyd, after a daemon restart, has NO
/// daemon ancestor and (macOS) no cgroup — with its K2 env stripped it
/// must still be refused, by ptyd's pid or by a `k2-ptyd` ancestor.
#[test]
fn judge_refuses_agents_hosted_by_ptyd() {
    let (daemon, ptyd) = (100, 200);
    // agent 500 → ptyd 200 → (launchd)
    let v = judge_with(&[daemon, ptyd], false, &[500, 200], &["HOME=/h".into()], None, None);
    assert!(!v.person, "ptyd pid in the ancestry is inside K2");
    let v = judge_with(&[daemon], true, &[500, 300], &[], None, None);
    assert!(!v.person, "an ancestor running a k2-ptyd copy is inside K2");
    assert!(judge_with(&[daemon, ptyd], false, &[500, 300], &[], None, None).person, "an outside terminal still passes");
    // Before the fix the daemon-only check let it through:
    assert!(judge(daemon, &[500, 200], &[], None, None).person);
}

#[test]
fn the_asker_is_named_from_the_peer_check() {
    assert_eq!(asker_words(false, true, vec!["K2_AGENT_NAME=scout".into()]), format!("agent scout in a {} terminal", k2_core::brand::PRODUCT_NAME));
    assert_eq!(asker_words(false, false, vec![]), format!("a {} terminal or agent", k2_core::brand::PRODUCT_NAME));
    assert_eq!(asker_words(true, true, vec!["K2_AGENT_NAME=scout".into()]), "a terminal on this computer");
    assert_eq!(asker_words(true, false, vec![]), "a program on this computer with no terminal");
}

#[test]
fn judge_refuses_k2_processes() {
    let ok = judge(100, &[500, 400, 300], &["HOME=/h".into()], Some("/user.slice/user-1000.slice/session-3.scope"), Some("/system.slice/k2.service"));
    assert!(ok.person, "{ok:?}");
    assert!(!judge(100, &[500, 100, 1], &[], None, None).person, "daemon ancestor");
    assert!(!judge(100, &[500], &["K2_HOOK_SOCK=/x".into()], None, None).person, "K2 session env");
    assert!(!judge(100, &[500], &[], Some("/system.slice/k2.service"), Some("/system.slice/k2.service")).person, "same unit");
    assert!(!judge(100, &[500], &[], Some("/system.slice/k2.service/sub"), Some("/system.slice/k2.service")).person, "below unit");
    assert!(judge(100, &[500], &[], Some("/system.slice/k2.serviceX"), Some("/system.slice/k2.service")).person, "prefix only");
}

/// A person's facts: this user, the process that connected, no
/// `NoNewPrivs`, an ordinary login session.
pub(super) fn person_facts() -> PeerFacts {
    PeerFacts {
        pid: 500,
        same_user: true,
        same_process: true,
        no_new_privs: Some(false),
        ancestry: vec![500, 400, 300],
        ptyd_ancestor: false,
        env: vec!["HOME=/h".into()],
        cgroup: Some("/user.slice/user-1000.slice/session-3.scope".into()),
        ctty: true,
    }
}

pub(super) fn daemon_judge() -> Judge {
    Judge {
        k2_pids: vec![100, 200],
        daemon_cgroup: Some("/system.slice/k2-daemon.service/daemon".into()),
        daemon_no_new_privs: false,
        agents_rel: Some("/k2agents.slice".into()),
        old_agents_rel: Some("/system.slice/k2-daemon.service/agents".into()),
    }
}

/// Every reason a peer is refused, by the kernel's facts alone; a person
/// passes. `NoNewPrivs` refuses unless the daemon itself runs with it.
#[test]
fn the_socket_refuses_by_kernel_facts_and_passes_a_person() {
    let j = daemon_judge();
    assert_eq!(judge_peer(&person_facts(), &j), Ok(()), "a person");
    // macOS: no such flag.
    let mac = Judge { daemon_cgroup: None, agents_rel: None, old_agents_rel: None, ..daemon_judge() };
    assert_eq!(judge_peer(&PeerFacts { no_new_privs: None, cgroup: None, ..person_facts() }, &mac), Ok(()));
    let refused = |f: PeerFacts| judge_peer(&f, &j).unwrap_err();
    assert_eq!(refused(PeerFacts { same_user: false, ..person_facts() }), Refusal::OtherUser);
    assert_eq!(refused(PeerFacts { same_process: false, ..person_facts() }), Refusal::Changed);
    // The fence sets NoNewPrivs; outside K2's tree (a double fork reparented
    // to init) and with every K2 variable stripped, it is still refused.
    assert_eq!(refused(PeerFacts { no_new_privs: Some(true), ancestry: vec![500], ..person_facts() }), Refusal::NoNewPrivs);
    // A daemon that runs with it itself (a sandboxed unit): NoNewPrivs tells
    // nothing apart, and the other checks still hold.
    let nnp_daemon = Judge { daemon_no_new_privs: true, ..daemon_judge() };
    assert_eq!(judge_peer(&PeerFacts { no_new_privs: Some(true), ..person_facts() }, &nnp_daemon), Ok(()));
    assert_eq!(judge_peer(&PeerFacts { no_new_privs: Some(true), ancestry: vec![500, 100], ..person_facts() }, &nnp_daemon), Err(Refusal::InsideK2));
    // An agent's scope, an agent's cgroup (and below), its survivors', the
    // shared leaf, even with no K2 ancestor and no NoNewPrivs.
    for cg in [
        "/k2agents.slice/k2agents-fenced.slice/k2-agent-ws1:0123456789abcdef.scope",
        "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope/sub",
        "/system.slice/k2-daemon.service/agents/a-ws1",
        "/system.slice/k2-daemon.service/agents/a-ws1/sub",
        "/system.slice/k2-daemon.service/agents",
    ] {
        let r = judge_peer(&PeerFacts { cgroup: Some(cg.into()), ..person_facts() }, &j);
        assert_eq!(r, Err(Refusal::AgentCgroup), "{cg}");
    }
    let leaf_only = Judge { agents_rel: Some("/system.slice/k2-daemon.service/agents".into()), old_agents_rel: None, ..daemon_judge() };
    assert_eq!(judge_peer(&PeerFacts { cgroup: Some("/system.slice/k2-daemon.service/agents/a-ws2".into()), ..person_facts() }, &leaf_only), Err(Refusal::AgentCgroup));
    assert_eq!(refused(PeerFacts { ancestry: vec![500, 200], ..person_facts() }), Refusal::InsideK2, "k2-ptyd's child");
    assert_eq!(refused(PeerFacts { ptyd_ancestor: true, ..person_facts() }), Refusal::InsideK2);
    assert_eq!(refused(PeerFacts { cgroup: Some("/system.slice/k2-daemon.service/daemon".into()), ..person_facts() }), Refusal::DaemonCgroup);
    assert_eq!(refused(PeerFacts { env: vec!["K2_HOOK_TOKEN=x".into()], ..person_facts() }), Refusal::SessionEnv);
    // What a caller can set never makes it a person: no fact here comes
    // from the request, and a stripped environment changes none of the above.
    assert_eq!(refused(PeerFacts { no_new_privs: Some(true), env: vec![], ..person_facts() }), Refusal::NoNewPrivs);
    // A cgroup v2 box (the daemon's own cgroup read): a peer's unreadable
    // cgroup refuses.
    assert_eq!(refused(PeerFacts { cgroup: None, ..person_facts() }), Refusal::Unidentified);
    // Anywhere in the daemon's unit, not only its own leaf.
    assert_eq!(refused(PeerFacts { cgroup: Some("/system.slice/k2-daemon.service/mine".into()), ..person_facts() }), Refusal::DaemonCgroup);
    assert_eq!(daemon_unit("/system.slice/k2-daemon.service/daemon"), "/system.slice/k2-daemon.service");
    assert_eq!(daemon_unit("/user.slice/user-1000.slice/session-3.scope"), "/user.slice/user-1000.slice/session-3.scope");
}

/// The same process through every read: alive (its pidfd), the same start
/// time after the reads, started no later than the connection. Each term
/// on its own refuses.
#[test]
fn the_peer_must_be_the_same_process_through_every_read() {
    assert!(same_process(true, 100, Some(100), Some(100)));
    assert!(same_process(true, 100, Some(100), Some(200)));
    assert!(!same_process(false, 100, Some(100), Some(200)), "its pidfd says it ended");
    assert!(!same_process(true, 100, Some(101), Some(200)), "another start time after the reads");
    assert!(!same_process(true, 100, None, Some(200)), "gone after the reads");
    assert!(!same_process(true, 300, Some(300), Some(200)), "started after the connection");
    assert!(!same_process(true, 100, Some(100), None), "no connection time");
}

/// The terminal channel needs the kernel's controlling terminal: the
/// CLI's `X-K2-Tty: 1` alone never makes it.
#[test]
fn the_terminal_channel_needs_a_controlling_terminal() {
    assert!(terminal_channel(true, true));
    assert!(!terminal_channel(false, true), "the header alone");
    assert!(!terminal_channel(true, false), "output piped away");
    assert!(!terminal_channel(false, false));
}

/// The exception: a daemon with no-new-privileges takes person steps only
/// with agent identity on; its status line is red without it.
#[test]
fn a_daemon_with_no_new_privs_takes_person_steps_only_with_identity() {
    let with = Judge { daemon_no_new_privs: true, agents_rel: Some("/k2agents.slice".into()), ..Judge::default() };
    let without = Judge { daemon_no_new_privs: true, agents_rel: None, ..Judge::default() };
    assert!(person_steps(&with));
    assert!(!person_steps(&without), "no identity: no person step");
    assert!(person_steps(&Judge::default()), "an ordinary daemon");
    assert!(person_steps(&Judge { daemon_no_new_privs: false, agents_rel: None, ..Judge::default() }), "no NoNewPrivs, no identity: the NoNewPrivs check holds");
    assert!(nnp_warning(false).0 && !nnp_warning(true).0, "red only without identity");
    assert!(NO_PERSON_STEPS.contains("agent identity is off"));
}

/// The refusal says where to go, and never why (that is the audit row's).
#[test]
fn the_refusal_has_a_hint_and_no_reason() {
    let v: serde_json::Value = serde_json::from_str(REFUSED_BODY).expect("json");
    assert_eq!(v["error"]["code"], "forbidden");
    assert!(v["error"]["hint"].as_str().is_some_and(|h| h.contains("runs sandboxed") && h.contains("open a terminal outside")), "{v}");
    for r in [Refusal::NoNewPrivs, Refusal::AgentCgroup, Refusal::InsideK2, Refusal::SessionEnv, Refusal::DaemonCgroup] {
        assert!(!REFUSED_BODY.contains(r.category()), "{r:?}");
    }
}

/// Refusal audit rows: one per category per window, the rest counted in.
#[test]
fn refusal_audit_rows_are_rate_limited() {
    let mut seen = std::collections::HashMap::new();
    assert_eq!(refusal_audit_due(&mut seen, "no_new_privs", 1000), Some(0));
    assert_eq!(refusal_audit_due(&mut seen, "no_new_privs", 1001), None);
    assert_eq!(refusal_audit_due(&mut seen, "no_new_privs", 1005), None);
    assert_eq!(refusal_audit_due(&mut seen, "inside_k2", 1005), Some(0), "per category");
    assert_eq!(refusal_audit_due(&mut seen, "no_new_privs", 1000 + REFUSAL_AUDIT_EVERY_SECS), Some(2), "the folded ones counted in");
    assert_eq!(refusal_audit_due(&mut seen, "no_new_privs", 1000 + REFUSAL_AUDIT_EVERY_SECS + 1), None);
}

/// A peer that has ended before it is pinned is refused, never read.
#[cfg(target_os = "linux")]
#[test]
fn a_pidfd_says_when_the_process_ended() {
    let mut child = std::process::Command::new("sleep").arg("30").spawn().expect("sleep");
    // SAFETY: plain syscall with integer arguments.
    let r = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as libc::c_int, 0u32) };
    assert!(r >= 0, "pidfd_open: {}", std::io::Error::last_os_error());
    // SAFETY: the kernel handed us this fd.
    let fd = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(r as i32) };
    assert!(super::os::alive(&fd), "alive while it runs");
    child.kill().expect("kill");
    child.wait().expect("reap");
    assert!(!super::os::alive(&fd), "ended once reaped");
}

// ── the socket, live ─────────────────────────────────────────────────

/// A short scratch folder with a vault socket served against `judge`.
#[cfg(unix)]
fn live(tag: &str, judge: Judge) -> PathBuf {
    let dir = k2_core::test_env::short_tmp(format!("k2vs{tag}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join(SOCKET_NAME);
    serve_at(&sock, Some(std::sync::Arc::new(judge)));
    assert!(sock.exists(), "the socket is bound at {}", sock.display());
    sock
}

/// One request (the CLI's `X-K2-Tty: 1`), the raw answer.
#[cfg(unix)]
fn request(method: &str, path: &str, body: &str) -> Vec<u8> {
    format!(
        "{method} {path} HTTP/1.1\r\nHost: k2\r\nX-K2-Tty: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// From this process (std, on a blocking thread).
#[cfg(unix)]
async fn ask(sock: &Path, req: Vec<u8>) -> String {
    use std::io::{Read, Write};
    let sock = sock.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut s = std::os::unix::net::UnixStream::connect(&sock).expect("connect");
        s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        s.write_all(&req).expect("write");
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).expect("read");
        String::from_utf8_lossy(&raw).into_owned()
    })
    .await
    .unwrap()
}

/// From a forked child of this process that first sets `NoNewPrivs` when
/// `no_new_privs` (raw calls only after the fork); its raw answer.
#[cfg(unix)]
async fn ask_from_child(sock: &Path, req: Vec<u8>, no_new_privs: bool) -> String {
    let sock = sock.to_path_buf();
    tokio::task::spawn_blocking(move || {
        // SAFETY: a zeroed plain C struct, filled below.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let p = sock.to_str().unwrap().as_bytes();
        assert!(p.len() < addr.sun_path.len(), "socket path too long");
        for (i, b) in p.iter().enumerate() {
            addr.sun_path[i] = *b as libc::c_char;
        }
        let alen = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
        #[cfg(target_os = "macos")]
        {
            addr.sun_len = alen as u8;
        }
        // NoNewPrivs is Linux's (macOS has no such flag).
        #[cfg(not(target_os = "linux"))]
        let _ = no_new_privs;
        let mut fds = [0i32; 2];
        // SAFETY: valid out-param.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let mut buf = [0u8; 8192];
        // SAFETY: the child makes raw calls only, then _exits.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            // SAFETY: raw calls on buffers made before the fork.
            unsafe {
                libc::close(fds[0]);
                #[cfg(target_os = "linux")]
                {
                    if no_new_privs && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                        libc::_exit(3);
                    }
                }
                let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                if s < 0 || libc::connect(s, &addr as *const _ as *const libc::sockaddr, alen) != 0 {
                    libc::_exit(4);
                }
                // An answer within 5 s, or none (a request never sent waits
                // on no one).
                let tv = libc::timeval { tv_sec: 5, tv_usec: 0 };
                libc::setsockopt(s, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as libc::socklen_t);
                let mut off = 0;
                while off < req.len() {
                    let n = libc::write(s, req.as_ptr().add(off).cast(), req.len() - off);
                    if n <= 0 {
                        libc::_exit(5);
                    }
                    off += n as usize;
                }
                let mut got = 0;
                loop {
                    let n = libc::read(s, buf.as_mut_ptr().add(got).cast(), buf.len() - got);
                    if n <= 0 || got + n as usize >= buf.len() {
                        break;
                    }
                    got += n as usize;
                }
                libc::write(fds[1], buf.as_ptr().cast(), got);
                libc::_exit(0);
            }
        }
        assert!(pid > 0, "fork");
        // SAFETY: our end of the pipe.
        unsafe { libc::close(fds[1]) };
        let mut out = Vec::new();
        loop {
            // SAFETY: a buffer we own.
            let n = unsafe { libc::read(fds[0], buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
        let mut st = 0;
        // SAFETY: our child.
        unsafe {
            libc::close(fds[0]);
            libc::waitpid(pid, &mut st, 0);
        }
        assert_eq!(libc::WEXITSTATUS(st), 0, "the child connected and asked");
        String::from_utf8_lossy(&out).into_owned()
    })
    .await
    .unwrap()
}

#[cfg(unix)]
fn status_of(raw: &str) -> &str {
    raw.split("\r\n").next().unwrap_or("")
}

#[cfg(unix)]
fn body_of(raw: &str) -> &str {
    raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
}

/// The fixed refusal, and nothing else.
#[cfg(unix)]
fn assert_refused(raw: &str, what: &str) {
    assert_eq!(status_of(raw), "HTTP/1.1 403 Forbidden", "{what}: {raw}");
    assert_eq!(body_of(raw), REFUSED_BODY, "{what}: the refusal says nothing more: {raw}");
}

/// What a fenced agent would try, by route.
#[cfg(unix)]
fn fenced_probes() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "carry export",
            request(
                "POST",
                crate::vault_use_routes::CARRY_EXPORT,
                r#"{"targetRecipient":"age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq","targetVaultId":"v","workspaces":["w"]}"#,
            ),
        ),
        ("a grant", request("POST", crate::vault_routes::GRANT, r#"{"name":"K","to":"ws:*","as":"env"}"#)),
        ("a policy widening", request("POST", crate::vault_routes::POLICY, r#"{"name":"K","deliveryCeiling":"api","hosts":["*"]}"#)),
        ("a value read", request("POST", crate::vault_routes::GET, r#"{"name":"K"}"#)),
        ("a reveal", request("POST", crate::vault_routes::REVEAL, r#"{"name":"K"}"#)),
        ("status", request("GET", crate::vault_routes::STATUS, "")),
        ("an unknown route", request("GET", "/cli/other", "")),
    ]
}

/// A person (this test process, outside the processes the judge names as
/// K2) is served; a child of a process the judge names as K2 is refused on
/// every route with the one fixed answer, and the refusal is audited by
/// category. The test process's own `NoNewPrivs` is the daemon's here (a
/// CI job sets it on both).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_socket_serves_a_person_and_refuses_inside_k2_on_every_route() {
    // The audit log is under $HOME: hold one home from the first refusal
    // to the read, so another test moving HOME can't split them.
    let _home = crate::test_support::TempHome::new();
    // Under the home's lock: another test's inside-K2 refusal earlier in
    // this process must not fold this one's audit line (the rate limit).
    super::reset_refusal_audit_for_test();
    let me = std::process::id();
    let person = live("p", Judge { daemon_no_new_privs: daemon_no_new_privs(), ..Judge::default() });
    let raw = ask(&person, request("GET", crate::vault_routes::STATUS, "")).await;
    assert_eq!(status_of(&raw), "HTTP/1.1 200 OK", "a person is served: {raw}");
    let inside = live("i", Judge { k2_pids: vec![me], daemon_no_new_privs: daemon_no_new_privs(), ..Judge::default() });
    for (what, req) in fenced_probes() {
        let raw = ask_from_child(&inside, req, false).await;
        assert_refused(&raw, what);
    }
    let audit = std::fs::read_to_string(k2_core::auth_audit::path()).expect("audit log");
    assert!(audit.lines().any(|l| l.contains("\"vault-sock\"") && l.contains("refused inside_k2")), "the refusal is audited by category: {audit}");
    let _ = std::fs::remove_dir_all(person.parent().unwrap());
    let _ = std::fs::remove_dir_all(inside.parent().unwrap());
}

/// The fence's mark: a process with `NoNewPrivs` set, outside every
/// process the judge names as K2 and with no K2 variables, still gets the
/// fixed 403 on every route (carry export, a grant, a policy widening, a
/// value read), its own `X-K2-Tty: 1` changing nothing.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_with_no_new_privs_is_refused_on_every_route() {
    // The audit log is under $HOME: hold one home from the first refusal
    // to the read, so another test moving HOME can't split them.
    let _home = crate::test_support::TempHome::new();
    let sock = live("n", Judge::default());
    for (what, req) in fenced_probes() {
        let raw = ask_from_child(&sock, req, true).await;
        assert_refused(&raw, what);
    }
    let audit = std::fs::read_to_string(k2_core::auth_audit::path()).expect("audit log");
    assert!(audit.lines().any(|l| l.contains("\"vault-sock\"") && l.contains("refused no_new_privs")), "{audit}");
    let _ = std::fs::remove_dir_all(sock.parent().unwrap());
}

/// A peer in the agents' cgroup is refused, read from the kernel live:
/// here the test process's own cgroup stands for the agents' leaf.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_in_an_agent_cgroup_is_refused() {
    let own = super::os::cgroup("self").expect("this process's cgroup v2 path");
    assert!(own.starts_with('/'), "{own}");
    // NoNewPrivs neutral here (the daemon "has it"): the cgroup decides.
    let sock = live("c", Judge { daemon_no_new_privs: true, agents_rel: Some(own.clone()), ..Judge::default() });
    let raw = ask(&sock, request("GET", crate::vault_routes::STATUS, "")).await;
    assert_refused(&raw, &format!("a peer in {own}"));
    let _ = std::fs::remove_dir_all(sock.parent().unwrap());
}

/// The daemon's own judge: the test process plays the daemon, and a
/// socket pair's peer is this very process, its own ancestor.
#[cfg(unix)]
#[tokio::test]
async fn a_process_inside_the_daemon_tree_is_not_a_person() {
    let (a, _b) = UnixStream::pair().expect("pair");
    assert_eq!(check_peer(&a), Err(Refusal::InsideK2));
}

/// The routes refused outright while person steps are off: the person
/// steps (reveal, the key operations, rollback, restore, the recovery
/// words). Not the confirm itself, nor the first vault password (0.47.0):
/// a confirm takes the person's own sign-in password, a proof whatever the
/// socket can tell, and the vault setup form carries the Owner's own
/// password whatever the socket can tell.
/// Bite: put CONFIRM_START, CONFIRM_FINISH or CONFIRM_PASSWORD_SET back in
/// `person_step_route` → this fails.
#[test]
fn the_person_steps_are_listed_without_the_confirm() {
    use crate::vault_routes as v;
    for r in [v::REVEAL, v::KEK_ROTATE, v::REKEY, v::ROLLBACK, v::RESTORE, v::RECOVERY_SHOW_ONCE] {
        assert!(person_step_route(r), "{r}");
    }
    for r in [v::CONFIRM_START, v::CONFIRM_FINISH, v::CONFIRM_PASSWORD_SET] {
        assert!(!person_step_route(r), "{r}: never refused outright since 0.47.0");
    }
    for r in [crate::vault_use_routes::CARRY_EXPORT, crate::vault_use_routes::BACKUP, crate::vault_systemd_routes::SYSTEMD_CRED] {
        assert!(person_step_route(r), "{r}");
    }
    use crate::migrate_secrets_routes as m;
    for r in [m::BEGIN, m::EXPORT, m::APPROVE, m::IMPORT, m::UNDO, m::UNFREEZE] {
        assert!(person_step_route(r), "the box move's {r}");
    }
    assert!(!person_step_route(m::STATUS), "the box move's status reads only");
    for r in [v::STATUS, v::LIST, v::SHOW, v::SET, v::GRANT] {
        assert!(!person_step_route(r), "{r}");
    }
    let b: serde_json::Value = serde_json::from_str(&no_person_steps_body()).expect("json");
    assert_eq!(b["error"]["code"], "person_required");
}

/// The terminal channel at the call site: a person step allowed, the
/// kernel's controlling terminal and the CLI's word, all three; the header
/// alone never makes it.
#[test]
fn the_terminal_channel_at_the_call_site() {
    let head = "POST /cli/vault/status HTTP/1.1\r\nHost: k2\r\nX-K2-Tty: 1";
    let p = |ctty: bool, person_steps: bool| Person { pid: 1, ctty, person_steps };
    assert!(channel_for(&p(true, true), head));
    assert!(!channel_for(&p(false, true), head), "the header alone");
    assert!(!channel_for(&p(true, false), head), "no person step");
    assert!(!channel_for(&p(true, true), "POST / HTTP/1.1\r\nX-K2-Tty: 0"), "output piped away");
    assert!(!channel_for(&p(true, true), "POST / HTTP/1.1"), "no word from the CLI");
}

/// While person steps are off, the prompt and the phone card say only
/// what K2 knows.
#[cfg(unix)]
#[test]
fn a_peer_without_person_steps_is_a_request_from_this_computer() {
    let me = std::process::id();
    let off = request_peer(&Person { pid: me, ctty: true, person_steps: false }, false);
    assert_eq!(off.asker.as_deref(), Some(FROM_THIS_COMPUTER));
    let on = request_peer(&Person { pid: me, ctty: true, person_steps: true }, true);
    assert_eq!(on.asker.as_deref(), Some("a terminal on this computer"));
}

/// The red state (the daemon with no-new-privileges, agent identity off):
/// the socket serves the status, and refuses every person step outright,
/// before the vault is asked. The confirm and the first vault password are
/// no longer refused outright (0.47.0): they reach the vault's own rules.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_person_steps_the_person_steps_are_refused_and_the_confirm_is_not() {
    let sock = live("r", Judge { daemon_no_new_privs: true, agents_rel: None, ..Judge::default() });
    let raw = ask(&sock, request("GET", crate::vault_routes::STATUS, "")).await;
    assert_eq!(status_of(&raw), "HTTP/1.1 200 OK", "{raw}");
    for (path, body) in [
        (crate::vault_routes::CONFIRM_START, r#"{"action":"reveal","secretId":"x"}"#),
        (crate::vault_routes::CONFIRM_FINISH, r#"{"action":"reveal","secretId":"x","method":"connect-password","password":"p"}"#),
    ] {
        let raw = ask(&sock, request("POST", path, body)).await;
        let v: serde_json::Value = serde_json::from_str(body_of(&raw)).expect("json");
        assert_ne!(v["error"]["code"], "person_required", "{path} reaches the vault's own rules: {raw}");
    }
    for (path, body) in [
        (crate::vault_routes::REVEAL, r#"{"name":"K","confirmToken":"t"}"#),
        (crate::vault_routes::KEK_ROTATE, r#"{"confirmToken":"t"}"#),
        (crate::vault_routes::REKEY, r#"{"confirmToken":"t"}"#),
        // The box move: an export moves every secret.
        (crate::migrate_secrets_routes::BEGIN, r#"{"new":true}"#),
        (crate::migrate_secrets_routes::EXPORT, r#"{"to":"age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq","out":"/nonexistent/m.k2mv"}"#),
        (crate::migrate_secrets_routes::APPROVE, r#"{"request":"mv_x","confirmToken":"t"}"#),
        (crate::migrate_secrets_routes::IMPORT, r#"{"file":"/nonexistent/m.k2mv","apply":true}"#),
    ] {
        let raw = ask(&sock, request("POST", path, body)).await;
        assert_eq!(status_of(&raw), "HTTP/1.1 403 Forbidden", "{path}: {raw}");
        let v: serde_json::Value = serde_json::from_str(body_of(&raw)).expect("json");
        assert_eq!(v["error"]["code"], "person_required", "{path}: {raw}");
    }
    let _ = std::fs::remove_dir_all(sock.parent().unwrap());
}

/// A refused peer gets its answer before it sends anything: the socket
/// never waits on its request.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_peer_is_answered_before_it_sends() {
    // Its refusal is audited too: hold a home (and its lock) so it never
    // lands between another test's refusal and that test's audit read.
    let _home = crate::test_support::TempHome::new();
    let me = std::process::id();
    let sock = live("e", Judge { k2_pids: vec![me], daemon_no_new_privs: daemon_no_new_privs(), ..Judge::default() });
    let t = std::time::Instant::now();
    let raw = ask_from_child(&sock, Vec::new(), false).await;
    assert_refused(&raw, "nothing sent");
    assert!(t.elapsed() < std::time::Duration::from_secs(4), "answered at once: {:?}", t.elapsed());
    let _ = std::fs::remove_dir_all(sock.parent().unwrap());
}

/// A peer that has ended by the time it is judged is never taken for a
/// person: its process can't be pinned, or isn't the one that connected.
#[cfg(target_os = "linux")]
#[test]
fn a_peer_that_has_ended_is_refused() {
    use std::os::fd::AsRawFd;
    let dir = k2_core::test_env::short_tmp(format!("k2vsx{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.sock");
    let l = std::os::unix::net::UnixListener::bind(&path).expect("bind");
    let mut child = std::process::Command::new("python3")
        .arg("-c")
        .arg("import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])")
        .arg(&path)
        .spawn()
        .expect("python3");
    assert!(child.wait().expect("reap").success(), "the peer connected and ended");
    let (s, _) = l.accept().expect("accept");
    let at = accepted_now();
    match peer_facts(s.as_raw_fd(), at) {
        None => {}
        Some(f) => assert!(!f.same_process, "an ended peer is not the same process: {f:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
