//! The Linux job wall for real (0.46.3, N3): the root executor starts each
//! job as another user in a sandboxed transient systemd unit.
//!
//! Needs root and systemd ≥ 245, so every test is `#[ignore]` and runs on
//! purpose, on a Linux box, as root:
//!
//!   cargo test -p k2-node --test job_wall_linux -- --ignored --test-threads=1
//!
//! Real users: the job user is `nobody`; the node runs in the test process
//! (root) with the group of a real node user, `k2nodet` (made once in the
//! box), so the job runs as `nobody` with `k2nodet`'s group, as a real job
//! runs as `k2job` with `k2node`'s group (never group 0: the executor
//! refuses it). Nothing on the machine is
//! changed: each test makes its own dir under /var/lib (the unit hides
//! /tmp, /home and /root, so a temp dir there would vanish inside it) and
//! removes it; the units are transient. Every wall check runs a control
//! first (the same probe without the wall reaches the thing).
// pending k2-node Windows port: k2-node (the compute node runtime) is Unix-only
// until its Windows port (Phase 3: Job Objects instead of uids and cgroups).
#![cfg(unix)]

#![cfg(target_os = "linux")]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use k2_node::admin::exec::{ExecPaths, Executor, SystemPlatform};
use k2_node::admin::server::{self, PeerRule};
use k2_node::wall::Wall;
use k2_node_proto::frames::{Cancel, Frame, JobState, LogStream};

/// One test's world: a node home + config + executor state + binary under
/// /var/lib/k2-nodesec-test-<id>, and the root executor serving a socket.
struct Rig {
    base: PathBuf,
    socket: PathBuf,
    bin: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The test node user and its gid; the test process takes that group as
/// its effective gid (see the module doc).
fn node_test_user() -> (String, u32) {
    let name = "k2nodet";
    if server::user_ids(name).is_none() {
        let st = std::process::Command::new("useradd")
            .args(["--system", "--user-group", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", name])
            .status()
            .unwrap();
        assert!(st.success(), "useradd {name}");
    }
    let (_, gid) = server::user_ids(name).unwrap();
    // SAFETY: glibc applies setegid to every thread of the process.
    assert_eq!(unsafe { libc::setegid(gid) }, 0, "setegid {gid}");
    (name.to_string(), gid)
}

fn rig(tag: &str) -> Rig {
    assert_eq!(unsafe { libc::geteuid() }, 0, "the Linux wall tests run as root (cargo test … -- --ignored)");
    let id = k2_node_proto::crypto::random_id().unwrap();
    let base = PathBuf::from(format!("/var/lib/k2-nodesec-test-{tag}-{}", &id[..8]));
    std::fs::create_dir_all(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = base.join("config");
    let state = base.join("admin-state");
    for d in [&config, &state, &base.join("home")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The node home like the installer makes it: 0750, group = the node's.
    let (node_user, node_gid) = node_test_user();
    std::os::unix::fs::chown(base.join("home"), Some(0), Some(node_gid)).unwrap();
    std::fs::set_permissions(base.join("home"), std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::write(config.join("admin.toml"), format!("remote_admin = \"off\"\nnode_user = \"{node_user}\"\n")).unwrap();
    k2_node::admin::jobs::write_jobs_file(&config, "nobody", &node_user).expect("nobody is a job user");
    std::fs::create_dir_all(base.join("bin")).unwrap();
    let bin = base.join("bin/k2-node");
    std::fs::copy(node_bin(), &bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let socket = PathBuf::from(format!("/run/k2na-test-{}.sock", &id[..10]));
    let exec = Executor::new(
        ExecPaths { config_dir: config, state_dir: state, home: base.join("home"), binary: bin.clone() },
        Arc::new(SystemPlatform),
    );
    let l = server::bind(&socket, None).unwrap();
    std::thread::spawn(move || {
        let _ = server::serve(&exec, &PeerRule { allowed_uids: vec![0] }, l, &|| false);
    });
    Rig { base, socket, bin }
}

async fn walled_node(fake: &Fake, r: &Rig, policy_extra: &str) -> TestNode {
    let sock = r.socket.clone();
    start_node_in(fake, r.base.clone(), policy_extra, move |o| {
        o.wall = Some(Wall::JobUser { user: "nobody".into() });
        o.admin_socket = sock;
        o.unit_poll = std::time::Duration::from_millis(100);
    })
    .await
}

fn probe_argv(bin: &Path, reads: &[PathBuf], lists: &[PathBuf], connects: &[String]) -> Vec<String> {
    let mut v = vec![bin.display().to_string(), "wall-probe".to_string()];
    for (flag, items) in [("--read", reads.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()), ("--list", lists.iter().map(|p| p.display().to_string()).collect())] {
        for i in items {
            v.push(flag.into());
            v.push(i);
        }
    }
    for c in connects {
        v.push("--connect".into());
        v.push(c.clone());
    }
    v
}

fn probe_direct(argv: &[String]) -> serde_json::Value {
    let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn probe_json(fr: &[Frame], job: &str) -> serde_json::Value {
    let out = text(&logs_of(fr, job), LogStream::Out);
    let err = text(&logs_of(fr, job), LogStream::Err);
    serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("probe output isn't JSON ({e}): out={out:?} err={err:?}"))
}

fn ok(v: &serde_json::Value, kind: &str, key: &str) -> bool {
    let s = v[kind][key].as_str().unwrap_or_else(|| panic!("{kind} {key} missing in {v}"));
    s == "ok" || s.starts_with("ok:")
}

fn last(fr: &[Frame], job: &str) -> k2_node_proto::frames::StateUpdate {
    states_of(fr, job).into_iter().last().expect("a state")
}

fn unit_loaded(unit: &str) -> bool {
    let out = std::process::Command::new("systemctl").args(["show", "-p", "LoadState", "--value", unit]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim() == "loaded"
}

fn nobody_uid() -> u32 {
    server::user_ids("nobody").expect("nobody exists").0
}

/// V15/V16: as the job user, in the unit, a job reads neither the node's
/// key (made world-readable here on purpose: the namespace wall holds even
/// when permissions wouldn't), its ledger, the owner's config nor the
/// executor's state, and /home and /root are closed. The control (same
/// probe, no wall) reaches every one.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_job_runs_as_the_job_user_and_cant_read_the_node_or_homes() {
    let r = rig("read");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let offer = n.node.offer(&n.node.owner());
    assert!(offer.features.iter().any(|f| f == "job-wall") && offer.caps.hard, "{:?}", offer.features);
    std::fs::set_permissions(n.layout.state(), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(n.layout.key(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let secret_state = r.base.join("admin-state/nonces.json");
    std::fs::write(&secret_state, "{}").unwrap();
    let reads = vec![n.layout.key(), n.layout.ledger(), n.layout.policy(), secret_state.clone()];
    let lists = vec![n.layout.state(), PathBuf::from("/home"), PathBuf::from("/root")];
    let argv = probe_argv(&r.bin, &reads, &lists, &[]);
    let control = probe_direct(&argv);
    for p in &reads {
        assert!(ok(&control, "read", &p.display().to_string()), "control: {control}");
    }
    for p in &lists {
        assert!(ok(&control, "list", &p.display().to_string()), "control: {control}");
    }
    let argv_s: Vec<&str> = argv.iter().map(String::as_str).collect();
    c.send(Frame::Assign(assign(plan("rd1", &argv_s), 1)));
    let fr = run_to_receipt(&mut c, "rd1").await;
    assert_eq!(last(&fr, "rd1").state, JobState::Done, "{fr:?}");
    let v = probe_json(&fr, "rd1");
    assert_eq!(v["uid"].as_u64(), Some(nobody_uid() as u64), "the job runs as the job user: {v}");
    for p in &reads {
        assert!(!ok(&v, "read", &p.display().to_string()), "the wall let the job read {}: {v}", p.display());
    }
    for p in &lists {
        assert!(!ok(&v, "list", &p.display().to_string()), "the wall let the job list {}: {v}", p.display());
    }
    assert!(!unit_loaded("k2job-rd1-g1.service"), "released after the job");
}

/// V21: `network = "none"` puts the job in its own network namespace: a
/// socket to this machine's public address fails (the control connects).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn network_none_blocks_sockets() {
    let r = rig("net");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "network = \"none\"\n").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    assert_eq!(n.node.offer(&n.node.owner()).refusal, None, "a walled node takes network = none jobs");
    let s = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    s.connect("192.0.2.1:9").expect("a default route");
    let ip = s.local_addr().unwrap().ip();
    let lan = std::net::TcpListener::bind((ip, 0)).unwrap();
    let addr = lan.local_addr().unwrap().to_string();
    let argv = probe_argv(&r.bin, &[], &[], &[addr.clone()]);
    assert!(ok(&probe_direct(&argv), "connect", &addr), "control connects to {addr}");
    let argv_s: Vec<&str> = argv.iter().map(String::as_str).collect();
    c.send(Frame::Assign(assign(plan("net1", &argv_s), 1)));
    let fr = run_to_receipt(&mut c, "net1").await;
    let v = probe_json(&fr, "net1");
    assert!(v["connect"][&addr].as_str().unwrap().starts_with("error:"), "network none let a socket out: {v}");
    // The same node with network = full reaches it (the wall alone isn't
    // what blocks it).
    drop(n);
    let r2 = rig("net-full");
    let n2 = walled_node(&fake, &r2, "").await;
    let mut c2 = fake.next_conn().await;
    ready(&mut c2).await;
    let argv2 = probe_argv(&r2.bin, &[], &[], &[addr.clone()]);
    let argv2_s: Vec<&str> = argv2.iter().map(String::as_str).collect();
    c2.send(Frame::Assign(assign(plan("net2", &argv2_s), 1)));
    let fr = run_to_receipt(&mut c2, "net2").await;
    assert!(ok(&probe_json(&fr, "net2"), "connect", &addr), "network = full connects");
    drop(n2);
}

/// 0.46.14: root makes a job namespace with its dummy interfaces (up, with
/// their addresses), and deletes it; bad names and addresses never reach
/// `ip`.
#[test]
#[ignore = "root + iproute2: run on a Linux box with --ignored"]
fn root_makes_and_removes_a_job_namespace_with_dummies() {
    use k2_node::admin::netns;
    use k2_node_proto::jobnet::Dummy;
    assert_eq!(unsafe { libc::geteuid() }, 0, "root only");
    let name = format!(
        "k2job-nstest-{}-g1",
        &k2_node_proto::crypto::random_id().unwrap()[..8]
    );
    let d = vec![
        Dummy {
            name: "sewlane0".into(),
            addr: "10.254.254.1/32".into(),
        },
        Dummy {
            name: "sewv6".into(),
            addr: "fd00:6b32::7/128".into(),
        },
    ];
    let path = netns::make(&name, &d).expect("the namespace");
    assert_eq!(path, netns::netns_path(&name));
    assert!(path.exists());
    let out = std::process::Command::new("ip")
        .args(["-n", &name, "-o", "addr", "show"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.lines()
            .any(|l| l.contains("sewlane0") && l.contains("10.254.254.1/32")),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l.contains("sewv6")
            && l.contains("fd00:6b32::7/128")
            && !l.contains("tentative")),
        "nodad: usable at once: {text}"
    );
    assert!(
        text.lines()
            .any(|l| l.contains(" lo ") && l.contains("127.0.0.1/8")),
        "lo up: {text}"
    );
    let links = std::process::Command::new("ip")
        .args(["-n", &name, "-o", "link", "show"])
        .output()
        .unwrap();
    let links = String::from_utf8_lossy(&links.stdout);
    assert_eq!(
        links.lines().count(),
        3,
        "lo and the two dummies only: {links}"
    );
    assert!(
        links
            .lines()
            .filter(|l| l.contains("sewlane0") || l.contains("sewv6"))
            .all(|l| l.contains("UP")),
        "{links}"
    );
    // 0.46.17: the IPv4 default route through the first dummy, and no
    // IPv6 default.
    let ip_out = |args: &[&str]| {
        let o = std::process::Command::new("ip").args(args).output().unwrap();
        assert!(o.status.success(), "ip {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let r4 = ip_out(&["-n", &name, "-4", "route", "show"]);
    assert!(r4.lines().any(|l| l.trim() == "default dev sewlane0 scope link"), "{r4}");
    let r6 = ip_out(&["-n", &name, "-6", "route", "show"]);
    assert!(!r6.lines().any(|l| l.starts_with("default")), "no IPv6 default: {r6}");
    // The local-address lookup a browser does finds the dummy's address.
    let get = ip_out(&["-n", &name, "-4", "route", "get", "192.0.2.1"]);
    assert!(get.contains("dev sewlane0") && get.contains("src 10.254.254.1"), "{get}");
    // Its unit isn't loaded: the sweep takes it.
    assert!(
        netns::sweep().contains(&name),
        "a namespace whose unit is gone is swept"
    );
    assert!(!path.exists());
    assert_eq!(
        netns::remove(&name),
        Ok(()),
        "removing what isn't there is fine"
    );
    let public = vec![Dummy {
        name: "x".into(),
        addr: "8.8.8.8/32".into(),
    }];
    assert!(netns::make(&name, &public).is_err());
    assert!(!path.exists(), "nothing made for a refused ask");
}

/// 0.46.14 (`--network none`, `--netns-dummy`): on a node whose own
/// setting is full network, a job that asks for none gets a namespace of
/// its own: its loopback works, this machine's address doesn't answer,
/// and only `lo` is there. With dummies, each is there with its address
/// (a connect to it is refused by the job's own stack, not blocked), the
/// outside still isn't reachable, and the namespace goes with the unit.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_job_asking_network_none_gets_loopback_only_and_its_dummies() {
    use k2_node_proto::jobnet::{Dummy, JobNet, JobNetMode};
    let r = rig("jobnet");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let feats = n.node.offer(&n.node.owner()).features;
    assert!(
        feats.iter().any(|f| f == "job-network") && feats.iter().any(|f| f == "netns-dummy"),
        "the executor's self-test passed: {feats:?}"
    );
    // This machine's own address on its default route: the control reaches it.
    let s = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    s.connect("192.0.2.1:9").expect("a default route");
    let ip = s.local_addr().unwrap().ip();
    let lan = std::net::TcpListener::bind((ip, 0)).unwrap();
    let addr = lan.local_addr().unwrap().to_string();
    let argv = probe_argv(&r.bin, &[], &[], &[addr.clone()]);
    let control = probe_direct(&argv);
    assert!(
        ok(&control, "connect", &addr),
        "control connects to {addr}: {control}"
    );
    assert_eq!(control["loopback"], "ok");

    // --network none.
    let argv_s: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut p = plan("jn1", &argv_s);
    p.network = Some(JobNet::none());
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "jn1").await;
    assert_eq!(last(&fr, "jn1").state, JobState::Done, "{fr:?}");
    let v = probe_json(&fr, "jn1");
    assert!(
        v["connect"][&addr].as_str().unwrap().starts_with("error:"),
        "--network none let a socket out: {v}"
    );
    assert_eq!(v["loopback"], "ok", "its own loopback works: {v}");
    let ifs: Vec<String> = v["ifaddrs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(
        !ifs.is_empty() && ifs.iter().all(|x| x.starts_with("lo ")),
        "only lo: {ifs:?}"
    );
    let log = text(&logs_of(&fr, "jn1"), LogStream::Sys);
    assert!(
        log.contains("network: none (this job asked, --network none)"),
        "{log}"
    );

    // --netns-dummy sewlane0=10.254.254.1/32 (and a v6 one).
    let target = "10.254.254.1:9".to_string();
    let argv = probe_argv(&r.bin, &[], &[], &[addr.clone(), target.clone()]);
    let argv_s: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut p = plan("jn2", &argv_s);
    p.network = Some(JobNet {
        mode: JobNetMode::None,
        dummies: vec![
            Dummy {
                name: "sewlane0".into(),
                addr: "10.254.254.1/32".into(),
            },
            Dummy {
                name: "sewv6".into(),
                addr: "fd00:6b32::7/128".into(),
            },
        ],
    });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "jn2").await;
    assert_eq!(last(&fr, "jn2").state, JobState::Done, "{fr:?}");
    let v = probe_json(&fr, "jn2");
    assert!(
        v["connect"][&addr].as_str().unwrap().starts_with("error:"),
        "dummies never open the outside: {v}"
    );
    let to_dummy = v["connect"][&target].as_str().unwrap();
    assert!(
        to_dummy.contains("refused"),
        "its own dummy address answers (nothing listens on 9), the filter lets it: {v}"
    );
    assert_eq!(v["loopback"], "ok", "{v}");
    let ifs: Vec<String> = v["ifaddrs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(
        ifs.iter().any(|x| x == "sewlane0 10.254.254.1/32"),
        "{ifs:?}"
    );
    assert!(ifs.iter().any(|x| x == "sewv6 fd00:6b32::7/128"), "{ifs:?}");
    assert!(
        ifs.iter()
            .all(|x| x.starts_with("lo ") || x.starts_with("sewlane0 ") || x.starts_with("sewv6 ")),
        "nothing of the host: {ifs:?}"
    );
    let log = text(&logs_of(&fr, "jn2"), LogStream::Sys);
    assert!(
        log.contains("Dummy interfaces, up: sewlane0 10.254.254.1/32, sewv6 fd00:6b32::7/128 (IPv4 default route via sewlane0"),
        "{log}"
    );

    // 0.46.17: inside the job, `ip route` shows the IPv4 default through
    // the first dummy (no IPv6 default), and a local-address lookup (what
    // Chrome's ICE host-candidate gathering does) finds the dummy's
    // address; nothing has to leave for that.
    let ip = ["/usr/sbin/ip", "/sbin/ip", "/usr/bin/ip", "/bin/ip"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
        .expect("iproute2");
    let script = format!("{ip} -4 route show; echo ---; {ip} -6 route show; echo ---; {ip} -4 route get 192.0.2.1");
    let mut p = plan("jn3", &["/bin/sh", "-c", script.as_str()]);
    p.network = Some(JobNet {
        mode: JobNetMode::None,
        dummies: vec![
            Dummy {
                name: "sewlane0".into(),
                addr: "10.254.254.1/32".into(),
            },
            Dummy {
                name: "sewv6".into(),
                addr: "fd00:6b32::7/128".into(),
            },
        ],
    });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "jn3").await;
    assert_eq!(last(&fr, "jn3").state, JobState::Done, "{fr:?}");
    let out = text(&logs_of(&fr, "jn3"), LogStream::Out);
    let parts: Vec<&str> = out.split("---\n").collect();
    assert_eq!(parts.len(), 3, "{out}");
    assert!(
        parts[0].lines().any(|l| l.trim() == "default dev sewlane0 scope link"),
        "ip route in the job: {out}"
    );
    assert!(!parts[1].lines().any(|l| l.starts_with("default")), "no IPv6 default: {out}");
    assert!(
        parts[2].contains("dev sewlane0") && parts[2].contains("src 10.254.254.1"),
        "the local-address lookup finds the dummy: {out}"
    );
    assert!(
        !unit_loaded("k2job-jn2-g1.service"),
        "released after the job"
    );
    assert!(
        !std::path::Path::new("/run/netns/k2job-jn2-g1").exists(),
        "its namespace went with the unit"
    );
    drop(n);
}

/// V24: a job over its memory cap is OOM-killed by the kernel and the
/// node reports `failed / mem_cap` with the cap and the `--mem` hint.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn an_oom_kill_is_reported_as_mem_cap() {
    let r = rig("oom");
    let mut fake = Fake::start().await;
    let _n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    // `tail` keeps the last 10 lines; /dev/zero has none, so it holds it all.
    let mut p = plan("oom1", &["/bin/sh", "-c", "head -c 1500000000 /dev/zero | tail; echo survived"]);
    p.limits.mem_bytes = Some(64 << 20);
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "oom1").await;
    let s = last(&fr, "oom1");
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Failed, Some("mem_cap")), "{s:?}");
    assert!(s.detail.as_deref().unwrap_or("").contains("--mem"), "{s:?}");
    assert!(s.detail.as_deref().unwrap_or("").contains("64 MiB"), "{s:?}");
    // The node's words since job tiers v2 (10-28): "… more than its memory
    // limit of … (64 MiB, its --mem or the node's share) …".
    let sys = text(&logs_of(&fr, "oom1"), LogStream::Sys);
    assert!(sys.contains("memory limit") && sys.contains("64 MiB"), "the log says why: {sys}");
}

/// Security review B, F1: a job's /tmp and /var/tmp are its own folders in
/// its job root (no PrivateTmp outside the slot): what it writes there is
/// in the slot's measured bytes, another job doesn't see it, and it goes
/// with the job.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_jobs_tmp_is_in_its_slot_and_its_own() {
    let r = rig("tmp");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "max_parallel = 2\n").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(
        plan("t1", &["/bin/sh", "-c", "head -c 1048576 /dev/zero > /tmp/big && head -c 1048576 /dev/zero > /var/tmp/big2 && echo written && exec sleep 1000"]),
        1,
    )));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "t1" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let dir = n.layout.job_dir("t1", 1);
    let size = |p: std::path::PathBuf| std::fs::metadata(&p).map(|m| m.len()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    assert_eq!(size(dir.join("tmp/big")), 1 << 20, "/tmp is the job's tmp folder");
    assert_eq!(size(dir.join("var-tmp/big2")), 1 << 20, "/var/tmp is the job's var-tmp folder");
    // Another job: its own, empty /tmp and /var/tmp.
    c.send(Frame::Assign(assign(plan("t2", &["/bin/sh", "-c", "ls -A /tmp /var/tmp; echo listed"]), 1)));
    let fr = run_to_receipt(&mut c, "t2").await;
    let out = text(&logs_of(&fr, "t2"), LogStream::Out);
    assert!(!out.contains("big"), "another job never sees it: {out}");
    c.send(Frame::Cancel(Cancel { job_id: "t1".into(), generation: 1, reason: "test".into() }));
    let fr = run_to_receipt(&mut c, "t1").await;
    assert_eq!(last(&fr, "t1").state, JobState::Cancelled);
    let t0 = std::time::Instant::now();
    while dir.join("tmp").exists() || dir.join("var-tmp").exists() {
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "its tmp goes with the job");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Exit codes, both streams and a cancel go through the unit; the unit is
/// gone afterwards, and the job's own dirs were writable.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn exit_logs_cancel_and_the_jobs_own_dirs() {
    let r = rig("exit");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(
        plan("ex1", &["/bin/sh", "-c", "echo out; echo err >&2; id -un; echo x > \"$HOME/f\" && echo x > \"$TMPDIR/f\" && echo x > ./cwdfile && echo wrote; exit 3"]),
        1,
    )));
    let fr = run_to_receipt(&mut c, "ex1").await;
    let s = last(&fr, "ex1");
    assert_eq!((s.state, s.exit.as_ref().and_then(|e| e.code)), (JobState::Done, Some(3)), "{s:?}");
    let out = text(&logs_of(&fr, "ex1"), LogStream::Out);
    assert_eq!(out, "out\nnobody\nwrote\n", "{out}");
    assert_eq!(text(&logs_of(&fr, "ex1"), LogStream::Err), "err\n");
    // The node's journal can't be swapped by the job (sticky job root).
    c.send(Frame::Assign(assign(plan("ex2", &["/bin/sh", "-c", "mv log log.x 2>&1 || echo refused; rm -f log 2>&1 || true; ls log"]), 1)));
    let fr = run_to_receipt(&mut c, "ex2").await;
    let out = text(&logs_of(&fr, "ex2"), LogStream::Out);
    assert!(out.contains("refused") && out.trim_end().ends_with("log"), "the journal stays the node's: {out}");
    // Cancel: SIGTERM through the unit, then gone.
    c.send(Frame::Assign(assign(plan("ex3", &["/bin/sh", "-c", "echo up; exec sleep 1000"]), 1)));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "ex3" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    assert!(unit_loaded("k2job-ex3-g1.service"));
    c.send(Frame::Cancel(Cancel { job_id: "ex3".into(), generation: 1, reason: "test".into() }));
    let fr = run_to_receipt(&mut c, "ex3").await;
    assert_eq!(last(&fr, "ex3").state, JobState::Cancelled);
    assert!(!unit_loaded("k2job-ex3-g1.service"), "released");
    // The executor takes a job tree back for the node (here: root anyway,
    // so this checks the verb works end to end on a real tree).
    n.node.reclaim_blocking(0, &n.layout.job_dir("ex1", 1));
    assert!(std::fs::read_to_string(n.layout.job_dir("ex1", 1).join("home/f")).is_ok());
}

// ── compute secret-env (prd-compute-secret-env-v1 §10 "Node, Linux") ──

const SECRET: &str = "k2test-secret-WALL-u7Yb2Kq9Xm4N";

fn b64(v: &[u8]) -> String {
    k2_node_proto::crypto::b64(v).trim_end_matches('=').to_string()
}

/// Answer the node's `secret_need` for `job` like a controller: seal
/// `{K2T_SECRET: SECRET}` to its one-time key.
async fn answer_need(c: &mut Conn, fake: &Fake, n: &TestNode, job: &str) -> Vec<Frame> {
    let fr = c.until(|f| matches!(f, Frame::SecretNeed(s) if s.job_id == job)).await;
    let Some(Frame::SecretNeed(need)) = fr.last().cloned() else { unreachable!() };
    let b = k2_node_proto::secret::Binding {
        controller_fp: fake.key.fingerprint(),
        node_fp: n.node.key.fingerprint(),
        job_id: need.job_id.clone(),
        generation: need.generation,
        attempt: need.attempt,
        plan_digest: need.plan_digest.clone(),
    };
    let (epk, ct) = k2_node_proto::secret::seal(&[("K2T_SECRET".to_string(), SECRET.as_bytes().to_vec())], &need.epk, &b).expect("seal");
    c.send(Frame::SecretEnv(k2_node_proto::frames::SecretEnv { job_id: need.job_id, generation: need.generation, epk, ct }));
    fr
}

/// Fail if `SECRET` (raw, base64 or hex) is in any file under `root`.
fn assert_secret_not_on_disk(root: &Path) {
    let pats = [SECRET.as_bytes().to_vec(), b64(SECRET.as_bytes()).into_bytes(), k2_node_proto::crypto::hex(SECRET.as_bytes()).into_bytes()];
    let mut stack = vec![root.to_path_buf()];
    let mut scanned = 0;
    while let Some(p) = stack.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.is_dir() {
            for e in std::fs::read_dir(&p).unwrap().flatten() {
                stack.push(e.path());
            }
        } else if m.is_file() {
            let bytes = std::fs::read(&p).unwrap_or_default();
            scanned += 1;
            for pat in &pats {
                assert!(!bytes.windows(pat.len()).any(|w| w == &pat[..]), "the secret is on disk in {}", p.display());
            }
        }
    }
    assert!(scanned > 3, "scanned only {scanned} files");
}

/// SE16–SE23, SE29: the walled node offers `secret-env`, asks for the
/// value right before spawn, hands it to the job on stdin (the job sees it,
/// its stdin is then /dev/null, no core dumps), redacts raw, base64 and hex
/// prints before the journal, and keeps it in no file (ledger, journal,
/// exec.json, status) nor in the unit's properties; the receipt names it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_secret_job_gets_its_env_on_stdin_and_nothing_keeps_the_value() {
    let r = rig("secret");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "max_parallel = 4\n").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let offer = n.node.offer(&n.node.owner());
    assert!(offer.features.iter().any(|f| f == k2_node_proto::secret::FEATURE_SECRET_ENV), "a walled node with this executor offers secret-env: {:?}", offer.features);
    let script = "printf 'raw=%s\\n' \"$K2T_SECRET\"; printf '%s' \"$K2T_SECRET\" | base64 -w0; echo; printf '%s' \"$K2T_SECRET\" | od -An -tx1 | tr -d ' \\n'; echo; echo core=$(ulimit -c); if [ -z \"$(cat)\" ]; then echo stdin-empty; fi";
    let mut p = plan("sec1", &["/bin/sh", "-c", script]);
    p.secret_env = vec!["K2T_SECRET".into()];
    c.send(Frame::Assign(assign(p, 1)));
    let mut fr = answer_need(&mut c, &fake, &n, "sec1").await;
    fr.extend(run_to_receipt(&mut c, "sec1").await);
    let s = last(&fr, "sec1");
    assert_eq!((s.state, s.exit.as_ref().and_then(|e| e.code)), (JobState::Done, Some(0)), "{s:?}: {}", text(&logs_of(&fr, "sec1"), LogStream::Sys));
    let out = text(&logs_of(&fr, "sec1"), LogStream::Out);
    assert_eq!(out, "raw=[k2v:K2T_SECRET]\n[k2v:K2T_SECRET]\n[k2v:K2T_SECRET]\ncore=0\nstdin-empty\n", "{out}");
    let wire: String = fr.iter().map(|f| serde_json::to_string(f).unwrap()).collect();
    assert!(!wire.contains(SECRET) && !wire.contains(&b64(SECRET.as_bytes())), "a frame carried the value");
    let receipt = fr.iter().find_map(|f| match f {
        Frame::Receipt(r) if r.job_id == "sec1" => Some(r.receipt.clone()),
        _ => None,
    });
    let body: serde_json::Value = serde_json::from_str(&receipt.expect("receipt").body).unwrap();
    assert_eq!(body["secret_env"], serde_json::json!(["K2T_SECRET"]));
    // Review B-H1: the attempt's tree is gone, only its node-only log stays.
    let dir = n.layout.job_dir("sec1", 1);
    let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, vec!["log".to_string()], "only the journal stays: {left:?}");
    assert_eq!(std::fs::metadata(dir.join("log")).unwrap().permissions().mode() & 0o777, 0o600, "the journal is the node's alone");

    // While one runs: the unit's properties hold no value, LimitCORE=0;
    // another workspace's job of the same slot waits (SE26), and with no
    // per-job uid pool here the same workspace's waits too (C2).
    let mut p = plan("sec2", &["/bin/sh", "-c", "echo up; exec sleep 1000"]);
    p.secret_env = vec!["K2T_SECRET".into()];
    c.send(Frame::Assign(assign(p, 1)));
    answer_need(&mut c, &fake, &n, "sec2").await;
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "sec2" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let show = std::process::Command::new("systemctl").args(["show", "k2job-sec2-g1.service"]).output().unwrap();
    let show = String::from_utf8_lossy(&show.stdout);
    assert!(!show.contains(SECRET), "the unit's properties carry the value");
    assert!(show.lines().any(|l| l == "LimitCORE=0"), "no core dumps for a secret unit");
    let mut other = plan("oth1", &["/bin/sh", "-c", "echo other"]);
    other.workspace_id = "ws-other".into();
    c.send(Frame::Assign(assign(other, 1)));
    let fr2 = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "oth1")).await;
    let st = states_of(&fr2, "oth1").into_iter().last().unwrap();
    assert_eq!((st.state, st.reason.as_deref()), (JobState::Queued, Some(k2_node_proto::secret::codes::ISOLATION_WAIT)), "{st:?}");
    // C2 (protocol 9, 11-07): this node has no per-job uid pool, so a
    // protocol-9 server's secret job has its slot's uid alone
    // (`UidShare::SlotAlone`): the same workspace's job waits too (before
    // C2 it ran beside it, which this test used to expect).
    c.send(Frame::Assign(assign(plan("same1", &["/bin/sh", "-c", "echo same"]), 1)));
    let fr3 = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "same1")).await;
    let st = states_of(&fr3, "same1").into_iter().last().unwrap();
    assert_eq!((st.state, st.reason.as_deref()), (JobState::Queued, Some(k2_node_proto::secret::codes::ISOLATION_WAIT)), "{st:?}");
    c.send(Frame::Cancel(Cancel { job_id: "sec2".into(), generation: 1, reason: "test".into() }));
    run_to_receipt(&mut c, "sec2").await;
    // Now both start.
    c.send(Frame::Assign(assign({
        let mut o = plan("oth1", &["/bin/sh", "-c", "echo other"]);
        o.workspace_id = "ws-other".into();
        o
    }, 1)));
    let fr4 = run_to_receipt(&mut c, "oth1").await;
    assert_eq!(last(&fr4, "oth1").state, JobState::Done);
    c.send(Frame::Assign(assign(plan("same1", &["/bin/sh", "-c", "echo same"]), 1)));
    let fr5 = run_to_receipt(&mut c, "same1").await;
    assert_eq!(last(&fr5, "same1").state, JobState::Done);
    assert_secret_not_on_disk(&r.base);
}

/// SE18: no answer in time (or a refusal) fails the attempt before
/// anything runs: `secret_unavailable` (infra, retried) / the code.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_secret_job_without_an_answer_never_runs() {
    let r = rig("secret-wait");
    let mut fake = Fake::start().await;
    let sock = r.socket.clone();
    let _n = start_node_in(&fake, r.base.clone(), "", move |o| {
        o.wall = Some(Wall::JobUser { user: "nobody".into() });
        o.admin_socket = sock;
        o.unit_poll = std::time::Duration::from_millis(100);
        o.secret_wait = std::time::Duration::from_secs(2);
    })
    .await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("w1", &["/bin/sh", "-c", "echo ran"]);
    p.secret_env = vec!["K2T_SECRET".into()];
    c.send(Frame::Assign(assign(p.clone(), 1)));
    let fr = run_to_receipt(&mut c, "w1").await;
    let s = last(&fr, "w1");
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Failed, Some(k2_node_proto::secret::codes::UNAVAILABLE)), "{s:?}");
    assert!(!text(&logs_of(&fr, "w1"), LogStream::Out).contains("ran"));
    let mut p2 = p.clone();
    p2.job_id = "w2".into();
    c.send(Frame::Assign(assign(p2, 1)));
    c.until(|f| matches!(f, Frame::SecretNeed(s) if s.job_id == "w2")).await;
    c.send(Frame::SecretRefused(k2_node_proto::frames::SecretRefused {
        job_id: "w2".into(),
        generation: 1,
        code: k2_node_proto::secret::codes::NOT_GRANTED.into(),
        message: "revoked".into(),
    }));
    let fr = run_to_receipt(&mut c, "w2").await;
    let s = last(&fr, "w2");
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Failed, Some(k2_node_proto::secret::codes::NOT_GRANTED)), "{s:?}");
}

/// T9 (U2–U4, the live drill's core, as root with real systemd): a walled
/// job keeps running in its unit when the k2-node process detaches for an
/// update (here: the process's runtime ends, as the process would), and
/// the next process adopts it from its run facts. Its output is complete
/// (spool files, no gap, no repeat), its exit code is its own, and its unit
/// is released after. Each node process has its own runtime; the root
/// executor (thread) stays, as `KillMode=process` keeps its helpers.
#[test]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
fn a_walled_job_keeps_running_through_a_node_restart_and_is_adopted() {
    let rt = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let r = rig("adopt");
    let main = rt();
    let mut fake = main.block_on(Fake::start());
    let rt_a = rt();
    let a = rt_a.block_on(walled_node(&fake, &r, ""));
    let mut c1 = main.block_on(fake.next_conn());
    main.block_on(ready(&mut c1));
    let script = "i=0; while [ $i -lt 20 ]; do i=$((i+1)); echo out-$i; echo err-$i >&2; sleep 0.25; done; exit 7";
    c1.send(Frame::Assign(assign(plan("wa1", &["/bin/sh", "-c", script]), 1)));
    let mut seen = String::new();
    main.block_on(c1.until(|f| {
        if let Frame::Log(l) = f {
            if l.stream == LogStream::Out {
                seen.push_str(&String::from_utf8_lossy(&k2_node_proto::crypto::unb64(&l.data).unwrap()));
            }
        }
        seen.contains("out-3\n")
    }));
    let node = a.node.clone();
    assert_eq!(rt_a.block_on(async move { node.detach_for_update().await }), (1, 0));
    drop(a);
    rt_a.shutdown_timeout(std::time::Duration::from_secs(5));
    assert!(unit_loaded("k2job-wa1-g1.service"), "the unit outlived its k2-node process");
    let rt_b = rt();
    let b = rt_b.block_on(walled_node(&fake, &r, ""));
    let mut c2 = main.block_on(fake.next_conn());
    let fr = main.block_on(run_to_receipt(&mut c2, "wa1"));
    let logs = logs_of(&fr, "wa1");
    let want = |s: &str| (1..=20).map(|i| format!("{s}-{i}\n")).collect::<String>();
    assert_eq!(text(&logs, LogStream::Out), want("out"));
    assert_eq!(text(&logs, LogStream::Err), want("err"));
    assert!(text(&logs, LogStream::Sys).contains("adopted by k2-node"));
    let end = last(&fr, "wa1");
    assert_eq!((end.state, end.exit.as_ref().and_then(|e| e.code)), (JobState::Done, Some(7)), "{end:?}");
    assert!(!unit_loaded("k2job-wa1-g1.service"), "released after the job");
    drop(b);
    rt_b.shutdown_timeout(std::time::Duration::from_secs(5));
}

/// 0.46.18: a job unit makes no user namespace (`unshare -U` fails), runs
/// in one of its own whose `max_user_namespaces` root set to 0, and the
/// machine's own limit never changes. The owner's `--userns` job may make
/// one and sees the machine's limit. The node offers `job-userns`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_job_makes_no_user_namespace_unless_userns_and_its_limit_is_its_own() {
    let machine = std::fs::read_to_string("/proc/sys/user/max_user_namespaces").unwrap().trim().to_string();
    assert_ne!(machine, "0", "this box allows user namespaces (the control)");
    assert!(std::process::Command::new("unshare").args(["-U", "true"]).status().unwrap().success(), "control: root makes one");
    let r = rig("userns");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let offer = n.node.offer(&n.node.owner());
    assert!(offer.features.iter().any(|f| f == k2_node_proto::userns::FEATURE_JOB_USERNS), "{:?}", offer.features);
    let script = "unshare -U true; echo unshare=$?; echo max=$(cat /proc/sys/user/max_user_namespaces)";
    c.send(Frame::Assign(assign(plan("ns1", &["/bin/sh", "-c", script]), 1)));
    let fr = run_to_receipt(&mut c, "ns1").await;
    assert_eq!(last(&fr, "ns1").state, JobState::Done, "{fr:?}");
    let out = text(&logs_of(&fr, "ns1"), LogStream::Out);
    assert!(out.contains("unshare=1"), "a job made a user namespace: {out}");
    assert!(out.contains("max=0\n"), "the job's own namespace allows none: {out}");
    let after = std::fs::read_to_string("/proc/sys/user/max_user_namespaces").unwrap().trim().to_string();
    assert_eq!(after, machine, "the machine's limit never changes");
    // On demand only (Steward rev 3, 2): a node that has run no --userns
    // unit has no profile file and nothing loaded, on any kernel.
    assert!(!Path::new(k2_node::admin::apparmor::PROFILE_PATH).exists(), "no profile file before any --userns unit");
    let loaded = std::fs::read_to_string(k2_node::admin::apparmor::LOADED).unwrap_or_default();
    assert!(!k2_node::admin::apparmor::loaded_in(&loaded), "nothing loaded before any --userns unit");
    // 0.46.19 (k2n7, Ubuntu 24.04): where the kernel also restricts
    // unprivileged profile changes, K2's profile is stacked on unconfined
    // and can't help: a --userns job is refused there, with both switches
    // named, and nothing is written or loaded.
    if k2_node::admin::apparmor::userns_blocked(true, k2_node::admin::apparmor::kernel_restricts(), k2_node::admin::apparmor::kernel_restricts_unconfined()) {
        let mut p = plan("ns2", &["/bin/sh", "-c", script]);
        p.userns = true;
        c.send(Frame::Assign(assign(p, 1)));
        let fr = run_to_receipt(&mut c, "ns2").await;
        assert_eq!(last(&fr, "ns2").state, JobState::Failed, "{fr:?}");
        let logs = logs_of(&fr, "ns2");
        let all = format!("{fr:?}\n{}\n{}", text(&logs, LogStream::Sys), text(&logs, LogStream::Err));
        assert!(all.contains(k2_node_proto::userns::codes::USERNS_BLOCKED_BY_APPARMOR) && all.contains("apparmor_restrict_unprivileged_unconfined=1"), "refused with why: {all}");
        assert!(!text(&logs_of(&fr, "ns2"), LogStream::Out).contains("unshare="), "nothing ran");
        assert!(!Path::new(k2_node::admin::apparmor::PROFILE_PATH).exists(), "no profile file for a refused unit");
        drop(n);
        return;
    }
    let mut p = plan("ns2", &["/bin/sh", "-c", script]);
    p.userns = true;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "ns2").await;
    assert_eq!(last(&fr, "ns2").state, JobState::Done, "{fr:?}");
    let out = text(&logs_of(&fr, "ns2"), LogStream::Out);
    assert!(out.contains("unshare=0"), "--userns: the owner's job may: {out}");
    assert!(out.contains(&format!("max={machine}\n")), "--userns: no namespace of its own: {out}");
    // And it may map itself and mount in that namespace: on a kernel that
    // restricts user namespaces for unconfined processes (Ubuntu 23.10+)
    // only because root loaded and named K2's AppArmor profile.
    let restricted = k2_node::admin::apparmor::kernel_restricts();
    let probe = format!("{} wall-probe --syscall userns_mount_tmpfs --syscall keyctl", r.bin.display());
    let mut p = plan("ns3", &["/bin/sh", "-c", &probe]);
    p.userns = true;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "ns3").await;
    assert_eq!(last(&fr, "ns3").state, JobState::Done, "{fr:?}");
    let out = text(&logs_of(&fr, "ns3"), LogStream::Out);
    assert!(out.contains(r#""userns_mount_tmpfs":"ok""#), "--userns mounts in its own namespace (kernel restricts: {restricted}): {out}");
    assert!(out.contains(r#""keyctl":"EPERM""#), "keyctl stays refused: {out}");
    if restricted {
        let loaded = std::fs::read_to_string(k2_node::admin::apparmor::LOADED).unwrap();
        assert!(k2_node::admin::apparmor::loaded_in(&loaded) || !Path::new(k2_node::admin::apparmor::PROFILE_PATH).exists(), "loaded while a --userns unit runs, or gone with it");
        // A tampered file (an attachment path, then an extra rule) is never
        // loaded as ours: the next --userns start writes this build's over
        // it first (the job reads the file's hash while it runs).
        use k2_node::admin::apparmor::{profile_sha256, PROFILE_PATH, PROFILE_TEXT};
        for (job, tampered) in [
            ("ns4", PROFILE_TEXT.replace("profile k2-job-userns flags", "profile k2-job-userns /usr/bin/** flags")),
            ("ns5", PROFILE_TEXT.replace("  userns,\n", "  userns,\n  capability,\n")),
        ] {
            std::fs::write(PROFILE_PATH, &tampered).unwrap();
            std::fs::set_permissions(PROFILE_PATH, std::fs::Permissions::from_mode(0o644)).unwrap();
            let probe = format!("sha256sum {PROFILE_PATH}; {} wall-probe --syscall userns_mount_tmpfs", r.bin.display());
            let mut p = plan(job, &["/bin/sh", "-c", &probe]);
            p.userns = true;
            c.send(Frame::Assign(assign(p, 1)));
            let fr = run_to_receipt(&mut c, job).await;
            let out = text(&logs_of(&fr, job), LogStream::Out);
            assert!(out.starts_with(&profile_sha256()), "{job}: the job ran under this build's profile file, not the tampered one: {out}");
            assert!(out.contains(r#""userns_mount_tmpfs":"ok""#), "{job}: {out}");
        }
        // Removal (Steward rev 3, 3): the last --userns unit's release
        // unloads the profile and deletes its file; the doctor's line goes.
        let t0 = std::time::Instant::now();
        loop {
            let loaded = std::fs::read_to_string(k2_node::admin::apparmor::LOADED).unwrap_or_default();
            if !k2_node::admin::apparmor::loaded_in(&loaded) && !Path::new(PROFILE_PATH).exists() {
                break;
            }
            assert!(t0.elapsed() < std::time::Duration::from_secs(30), "the profile is still there after the last --userns unit was released");
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert_eq!(k2_node::admin::apparmor::doctor_line(), None);
    } else {
        assert!(!Path::new(k2_node::admin::apparmor::PROFILE_PATH).exists(), "no profile where the kernel doesn't restrict");
    }
    drop(n);
}

/// 0.46.18: what `--userns` is for, end to end in a real unit. Rootless
/// Podman runs a container: crun and runc call keyctl for a session
/// keyring, which every job is refused, so the run is tried as it comes
/// and with `keyring = false` in the job's containers.conf; the second
/// must work, the first is reported (crun's own fallback). Chromium's
/// namespace sandbox starts (no `--no-sandbox`: Chrome won't run without a
/// sandbox). Needs podman on the box and `K2_E2E_CHROME` = a Chrome
/// headless shell outside /tmp and /home (scripts/ci/node-userns-root-e2e.sh
/// sets both up and takes them away).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd + podman + K2_E2E_CHROME: run on a Linux box with --ignored (scripts/ci/node-userns-root-e2e.sh)"]
async fn a_userns_job_runs_rootless_podman_and_chromiums_sandbox() {
    let chrome = std::env::var("K2_E2E_CHROME").expect("K2_E2E_CHROME names a Chrome headless shell");
    assert!(Path::new(&chrome).is_file(), "{chrome}");
    assert!(std::process::Command::new("podman").arg("--version").status().unwrap().success(), "podman is on this box");
    // Where both AppArmor switches are on, --userns is refused (the test
    // above proves it); nothing here can run.
    assert!(
        !k2_node::admin::apparmor::userns_blocked(true, k2_node::admin::apparmor::kernel_restricts(), k2_node::admin::apparmor::kernel_restricts_unconfined()),
        "this box sets kernel.apparmor_restrict_unprivileged_userns=1 and kernel.apparmor_restrict_unprivileged_unconfined=1: --userns jobs are refused here (a_job_makes_no_user_namespace_unless_userns_and_its_limit_is_its_own proves it); run this test where they aren't both set"
    );
    let r = rig("podman");
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    // The job's own /tmp keeps podman's runroot short (podman refuses one
    // over 50 characters; the job root is longer).
    let script = format!(
        r#"export HOME="$PWD/h" XDG_RUNTIME_DIR=/tmp/xr XDG_CONFIG_HOME="$PWD/c" XDG_DATA_HOME="$PWD/d"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME"; chmod 700 "$XDG_RUNTIME_DIR"
P="podman --root $PWD/store --runroot /tmp/pr --cgroup-manager=cgroupfs --events-backend=none"
IMG=docker.io/library/alpine:3.20
$P pull -q $IMG >/dev/null 2>pull.err; echo "pull=$?"; tail -2 pull.err
$P run --rm --network=none --cgroups=disabled $IMG true 2>default.err; echo "default=$?"; tail -3 default.err
printf '[containers]\nkeyring = false\n' > "$PWD/keyring-off.conf"
CONTAINERS_CONF="$PWD/keyring-off.conf" $P run --rm --network=none --cgroups=disabled $IMG true 2>nokeyring.err; echo "nokeyring=$?"; tail -3 nokeyring.err
"{chrome}" --headless --disable-gpu --dump-dom about:blank >/dev/null 2>chrome.err; echo "chrome=$?"; grep -i -m3 "sandbox" chrome.err
"#
    );
    let mut p = plan("pod1", &["/bin/sh", "-c", &script]);
    p.userns = true;
    p.limits.max_secs = 600;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "pod1").await;
    let out = text(&logs_of(&fr, "pod1"), LogStream::Out);
    let err = text(&logs_of(&fr, "pod1"), LogStream::Err);
    eprintln!("--- the --userns job's report ---\n{out}\n--- stderr ---\n{err}");
    assert_eq!(last(&fr, "pod1").state, JobState::Done, "{out} {err}");
    assert!(out.contains("pull=0\n"), "podman pulls the image: {out}");
    assert!(out.contains("nokeyring=0\n"), "rootless podman runs a container with keyring = false: {out}");
    assert!(out.contains("chrome=0\n"), "Chromium starts with its namespace sandbox: {out}");
    assert!(!out.to_lowercase().contains("no usable sandbox"), "{out}");
    drop(n);
}

/// 0.46.19 (job 8e7a4e88: a 0.46.18 node refused its own jobs). In real
/// units with `PrivateUsers=yes` and the job template's mount sandbox, run
/// by the real `job-exec` shim told `deny-limit`:
/// - the gate: the payload (it writes the limit it sees to a marker) hasn't
///   started 2 s in, while nobody has set the limit; root's set lets it
///   start, and it sees 0;
/// - root's wait: systemd publishes MainPID at the fork, before the
///   namespace exists, so root, asked at once after each start, must wait
///   for the job's own namespace (0.46.18 refused here);
/// - fail closed: a unit without a namespace of its own never gets a limit
///   (an error, nothing written), and its payload never runs;
/// - the limit holds against the job: once it runs (as a job user, not
///   root), the payload tries to raise its own namespace's
///   `max_user_namespaces` back up and to unshare(CLONE_NEWUSER). Both
///   fail (the errnos are printed), with and without
///   `ProtectKernelTunables=yes`, and the limit still reads 0 after.
#[test]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
fn a_jobs_payload_waits_for_its_limit_and_root_waits_for_its_namespace() {
    use k2_node::admin::jobs::set_job_userns_limit;
    use k2_node::jobsec::{ENV_USERNS, MAX_USER_NAMESPACES, USERNS_DENY_LIMIT};
    use std::time::{Duration, Instant};

    struct Gate {
        base: PathBuf,
        bin: PathBuf,
        id: String,
        units: Vec<String>,
        /// The job user (`nobody`) and its group.
        uid: u32,
        gid: u32,
    }
    impl Drop for Gate {
        fn drop(&mut self) {
            for u in &self.units {
                let _ = std::process::Command::new("systemctl").args(["stop", u]).status();
            }
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }
    impl Gate {
        /// A unit like a job's, as the job user, started without waiting:
        /// (unit, marker). The payload runs the probes (`probes.json`),
        /// then writes the limit it sees to the marker.
        fn start(&mut self, n: &str, private_users: bool, protect_tunables: bool) -> (String, PathBuf) {
            let dir = self.base.join(n);
            std::fs::create_dir_all(&dir).unwrap();
            let marker = dir.join("ran");
            let script = format!(
                "{bin} wall-probe --syscall raise_max_user_namespaces --syscall unshare_newuser > {dir}/probes.json; cat {MAX_USER_NAMESPACES} > {m}.tmp && mv {m}.tmp {m}",
                bin = self.bin.display(),
                dir = dir.display(),
                m = marker.display()
            );
            let spec = k2_node::wall::ExecSpec {
                argv: vec!["/bin/sh".into(), "-c".into(), script],
                env: vec![("PATH".into(), "/usr/bin:/bin".into())],
                cwd: dir.clone(),
                stdin_env: false,
                rc_file: None,
            };
            let spec_path = k2_node::wall::write_exec_spec(&dir, &spec).unwrap();
            for p in [dir.clone(), spec_path.parent().unwrap().to_path_buf(), spec_path.clone()] {
                std::os::unix::fs::chown(&p, Some(self.uid), Some(self.gid)).unwrap();
            }
            let unit = format!("k2job-e2e-gate-{}-{n}.service", self.id);
            let mut a: Vec<String> = vec![
                format!("--unit={unit}"),
                "--quiet".into(),
                "--no-block".into(),
                "--collect".into(),
                format!("--uid={}", self.uid),
                format!("--gid={}", self.gid),
                format!("--setenv={ENV_USERNS}={USERNS_DENY_LIMIT}"),
            ];
            let mut props: Vec<String> = [
                "NoNewPrivileges=yes",
                "ProtectSystem=strict",
                "ProtectHome=yes",
                "PrivateDevices=yes",
                "ProtectControlGroups=yes",
                "TemporaryFileSystem=/dev/shm:mode=1777",
                "PrivateNetwork=yes",
                "RuntimeMaxSec=60",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            props.push(format!("ReadWritePaths={}", self.base.display()));
            if protect_tunables {
                props.push("ProtectKernelTunables=yes".into());
            }
            if private_users {
                props.push("PrivateUsers=yes".into());
            }
            for p in props {
                a.push("-p".into());
                a.push(p);
            }
            a.extend(["--".into(), self.bin.display().to_string(), "job-exec".into(), spec_path.display().to_string()]);
            let st = std::process::Command::new("systemd-run").args(&a).status().unwrap();
            assert!(st.success(), "systemd-run {a:?}");
            self.units.push(unit.clone());
            (unit, marker)
        }
    }
    fn seen(marker: &Path, within: Duration) -> String {
        let t0 = Instant::now();
        loop {
            if let Ok(v) = std::fs::read_to_string(marker) {
                return v.trim().to_string();
            }
            assert!(t0.elapsed() < within, "the payload didn't run within {within:?} ({})", marker.display());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// The payload's two tries against its own limit, after it ran: the
    /// errnos (printed), never a success.
    fn held(marker: &Path, what: &str) -> (String, String) {
        let probes = marker.with_file_name("probes.json");
        let text = std::fs::read_to_string(&probes).unwrap_or_else(|e| panic!("{what}: read {}: {e}", probes.display()));
        let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{what}: {e}: {text}"));
        let raise = v["syscall"]["raise_max_user_namespaces"].as_str().unwrap_or_else(|| panic!("{what}: no raise probe: {text}")).to_string();
        let unshare = v["syscall"]["unshare_newuser"].as_str().unwrap_or_else(|| panic!("{what}: no unshare probe: {text}")).to_string();
        eprintln!("{what}: raise max_user_namespaces = {raise}; unshare(CLONE_NEWUSER) = {unshare}");
        if raise == "ok" {
            panic!("{what}: THE JOB RAISED ITS OWN NAMESPACE'S max_user_namespaces after root set it to 0: the limit doesn't hold against the job");
        }
        assert!(raise.starts_with("open:") || raise.starts_with("write:"), "{what}: the raise didn't fail at the open or the write: {raise}");
        assert_ne!(unshare, "ok", "{what}: the job made a user namespace");
        assert!(!unshare.starts_with("unknown"), "{what}: {unshare}");
        (raise, unshare)
    }
    fn active(unit: &str) -> String {
        let o = std::process::Command::new("systemctl").args(["is-active", unit]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    assert_eq!(unsafe { libc::geteuid() }, 0, "the Linux wall tests run as root (cargo test … -- --ignored)");
    let machine = std::fs::read_to_string(MAX_USER_NAMESPACES).unwrap();
    assert_ne!(machine.trim(), "0", "this box allows user namespaces (the control)");
    let id = k2_node_proto::crypto::random_id().unwrap()[..8].to_string();
    let base = PathBuf::from(format!("/var/lib/k2-nodesec-test-gate-{id}"));
    std::fs::create_dir_all(base.join("bin")).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The binary where the unit sees it (ProtectHome hides a target dir in a home).
    let bin = base.join("bin/k2-node");
    std::fs::copy(node_bin(), &bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (uid, gid) = server::user_ids("nobody").expect("the job user nobody");
    let mut g = Gate { base, bin, id, units: vec![], uid, gid };

    // The gate: no limit, no payload.
    let (u, marker) = g.start("gate", true, true);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!marker.exists(), "the payload ran before root set its limit");
    assert!(!marker.with_file_name("probes.json").exists(), "the payload ran before root set its limit");
    assert_eq!(active(&u), "active", "the shim is still waiting for the limit");
    set_job_userns_limit(&u, Duration::from_secs(15)).expect("root sets the waiting unit's limit");
    assert_eq!(seen(&marker, Duration::from_secs(10)), "0", "the payload runs once its own limit is 0, and it's still 0 after its tries");
    held(&marker, "gate");

    // The limit holds without ProtectKernelTunables too: the job user has
    // no CAP_SYS_RESOURCE in its namespace.
    let (u, marker) = g.start("no-tunables", true, false);
    set_job_userns_limit(&u, Duration::from_secs(15)).expect("root sets the limit");
    assert_eq!(seen(&marker, Duration::from_secs(10)), "0", "still 0 after the job's tries");
    held(&marker, "without ProtectKernelTunables");

    // Root's wait: asked right after each start, as the executor asks.
    for n in 0..20 {
        let (u, marker) = g.start(&format!("r{n}"), true, true);
        set_job_userns_limit(&u, Duration::from_secs(15)).unwrap_or_else(|e| panic!("start {n}: {e}"));
        assert_eq!(seen(&marker, Duration::from_secs(10)), "0", "start {n}");
        held(&marker, &format!("start {n}"));
    }

    // Fail closed: no namespace of its own, no limit, no payload.
    let (u, marker) = g.start("closed", false, true);
    let e = set_job_userns_limit(&u, Duration::from_secs(3)).expect_err("never a limit in the machine's namespace");
    assert!(e.contains("machine's own user namespace"), "{e}");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!marker.exists(), "nothing ran");
    let _ = std::process::Command::new("systemctl").args(["stop", &u]).status();
    assert!(!marker.exists(), "nothing ran");
    assert_eq!(std::fs::read_to_string(MAX_USER_NAMESPACES).unwrap(), machine, "the machine's limit never changes");
    drop(g);
}


// ── 0.47.6: the fixed checkout mount (`/work/src`) ──────────────────

fn git_in(repo: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A repo with one commit, its tree holding `a.txt` and `sub/b.txt`, and
/// that commit's bundle for `job` (the controller's side).
fn work_repo(base: &Path, job: &str) -> (String, Vec<u8>) {
    let d = base.join("repo");
    std::fs::create_dir_all(d.join("sub")).unwrap();
    git_in(&d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("a.txt"), "two\n").unwrap();
    std::fs::write(d.join("sub/b.txt"), "b\n").unwrap();
    git_in(&d, &["add", "."]);
    git_in(&d, &["commit", "-q", "-m", "one"]);
    let sha = git_in(&d, &["rev-parse", "HEAD"]);
    let r = format!("refs/k2-compute/{job}");
    let out = base.join("b.bundle");
    git_in(&d, &["update-ref", &r, &sha]);
    git_in(&d, &["bundle", "create", out.to_str().unwrap(), &r]);
    (sha, std::fs::read(&out).unwrap())
}

/// 0.47.6: a walled job with code runs in `/work/src` (its checkout bound
/// there on a tmpfs of its own), every job of the project the same path,
/// so cargo's fingerprints match the warm slot. git works there (the
/// checkout is the node's: `safe.directory` names `/work/src`), `--cwd`
/// stays under it, and the host keeps its own path: an artifact the job
/// writes in `/work/src` is collected from the job's real folder. The
/// host has no `/work/src` (the bind is in the unit's namespace alone).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
async fn a_job_with_code_runs_in_work_src_every_time() {
    use k2_node_proto::frames::{Src, Transfer, TransferKind};
    let r = rig("worksrc");
    let host_had_work = Path::new("/work/src").exists();
    let mut fake = Fake::start().await;
    let n = walled_node(&fake, &r, "").await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let (sha, bundle) = work_repo(&r.base, "wsrc1");
    let src = Src { project_key: "pkwork".into(), remote_url: None, commit: sha.clone(), dirty: None, slots: 1, cold_slot: false };
    let script = "pwd; cat a.txt; git rev-parse HEAD; echo made > out.txt; echo UDS=$SCCACHE_SERVER_UDS; echo BUN=$BUN_INSTALL_CACHE_DIR";
    for (i, job) in ["wsrc1", "wsrc2"].into_iter().enumerate() {
        let mut p = plan(job, &["/bin/sh", "-c", script]);
        p.src = Some(src.clone());
        p.artifacts = vec!["out.txt".into()];
        c.send(Frame::Assign(assign(p, 1)));
        if i == 0 {
            c.until(|f| matches!(f, Frame::Need(_))).await;
            let digest = k2_node_proto::crypto::sha256_hex(&bundle);
            c.send(Frame::Transfer(Transfer { job_id: job.into(), generation: 1, kind: TransferKind::Bundle, seq: 0, data: k2_node_proto::crypto::b64(&bundle), last: true, total_bytes: bundle.len() as u64, sha256: digest }));
        }
        let fr = run_to_receipt(&mut c, job).await;
        let s = last(&fr, job);
        let out = text(&logs_of(&fr, job), LogStream::Out);
        assert_eq!((s.state, s.exit.as_ref().and_then(|e| e.code)), (JobState::Done, Some(0)), "{job}: {out}\n{}", text(&logs_of(&fr, job), LogStream::Err));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(&lines[..3], &["/work/src", "two", sha.as_str()], "{job} runs in /work/src and git works there: {out}");
        assert_eq!(lines[3], "UDS=/tmp/sccache.sock", "{job}: its own sccache socket, in its own /tmp");
        let pc = n.layout.project_cache(&n.node.owner().folder_key(&p_ws(), "pkwork"));
        assert_eq!(lines[4], format!("BUN={}", pc.join("bun-cache").display()), "{job}: the project's bun cache");
        let receipt = fr.iter().find_map(|f| if let Frame::Receipt(r) = f { (r.job_id == job).then(|| r.clone()) } else { None }).expect("a receipt");
        let names: Vec<String> = receipt.receipt.verify(n.node.key.spki_der()).unwrap().artifacts.iter().map(|a| a.name.clone()).collect();
        assert_eq!(names, vec!["out.txt".to_string()], "{job}: the artifact is collected from the host's checkout");
    }
    assert_eq!(Path::new("/work/src").exists(), host_had_work, "the bind is in the units' namespaces alone");
    // `--cwd sub`: under /work/src too.
    let mut p = plan("wsrc3", &["/bin/sh", "-c", "pwd; cat b.txt"]);
    p.src = Some(src.clone());
    p.cwd = Some("sub".into());
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "wsrc3").await;
    assert_eq!(text(&logs_of(&fr, "wsrc3"), LogStream::Out), "/work/src/sub\nb\n");
}

/// The workspace id `plan` gives every job (common::plan).
fn p_ws() -> String {
    plan("x", &["/bin/true"]).workspace_id
}

/// 0.47.6: root binds `<job>/src` at `/work/src` only when it is a plain
/// folder of the node's: a link planted there (it would bind any host
/// path) refuses the start before any unit exists; without the mount the
/// same root starts.
#[test]
#[ignore = "root + systemd: run on a Linux box with --ignored"]
fn a_link_as_src_is_refused_before_a_unit_exists() {
    use k2_node::admin::jobs::{JobAnswer, JobOp, JobStart};
    let r = rig("srclink");
    let root = r.base.join("home/jobs/lnk-g1");
    for d in ["tmp", "var-tmp", "home"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::os::unix::fs::symlink("/etc", root.join("src")).unwrap();
    let start = |fixed: bool| JobStart {
        key: "lnk-g1".into(),
        root: root.clone(),
        rw: vec![],
        network_none: true,
        mem_bytes: None,
        cpu_millis: None,
        stop_grace_secs: 1,
        tenant: 0,
        no_lan: false,
        stdin: false,
        max_secs: Some(10),
        job_uid: false,
        gpu: None,
        cpu_weight: None,
        netns_dummies: vec![],
        userns: false,
        no_addr_filter: false,
        fixed_src_mount: fixed,
    };
    use std::os::fd::AsRawFd;
    let (_out_r, out_w) = std::io::pipe().unwrap();
    let (_err_r, err_w) = std::io::pipe().unwrap();
    let raw = [out_w.as_raw_fd(), err_w.as_raw_fd()];
    let a = server::job_request(&r.socket, &JobOp::Start(start(true)), &raw, std::time::Duration::from_secs(30)).unwrap();
    match a {
        JobAnswer::Refused(e) => assert!(e.message.contains("must be a plain folder"), "{}", e.message),
        other => panic!("a link at src was bound: {other:?}"),
    }
    assert!(!unit_loaded("k2job-lnk-g1.service"), "no unit for a refused start");
    // Control: the same root without the mount gets past the bind check
    // (its src isn't bound); it fails on the missing exec spec instead.
    let a = server::job_request(&r.socket, &JobOp::Start(start(false)), &raw, std::time::Duration::from_secs(30)).unwrap();
    if let JobAnswer::Refused(e) = &a {
        assert!(!e.message.contains("must be a plain folder"), "without the mount src isn't checked: {}", e.message);
    }
    if let JobAnswer::Started { unit, .. } = a {
        let _ = server::job_request(&r.socket, &JobOp::Release { unit }, &[], std::time::Duration::from_secs(30));
    }
}
