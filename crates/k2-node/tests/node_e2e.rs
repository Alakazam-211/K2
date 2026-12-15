//! k2-node against a loopback fake controller (§17 Handshake, Enroll,
//! Runner, Ledger, Sync). Temp dirs only; no real network or users.
// pending k2-node Windows port: k2-node (the compute node runtime) is Unix-only
// until its Windows port (Phase 3: Job Objects instead of uids and cgroups).
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::*;
use k2_node::ledger::Ledger;
use k2_node::node::Node;
use k2_node::paths::Layout;
use k2_node_proto::crypto::{self, SigningKey};
use k2_node_proto::frames::{
    self, Blob, Cancel, Direction, Frame, JobState, LogStream, ResumeHint, Revoked, Src, Transfer, TransferKind,
};
use k2_node_proto::pairing::{self, EnrollString};

/// The warm folder name of the test plan's workspace (`ws-1`) on this
/// node's server for `pk` (0.46.20, `k2_node::node::warm::folder_key`).
fn fk(n: &TestNode, pk: &str) -> String {
    let fp = k2_node::identity::read_pin(&n.layout.pin()).unwrap().expect("the test node's pin").controller_fp;
    k2_node::node::warm::folder_key(&fp, "ws-1", pk)
}

fn job_done_exit(frames: &[Frame], job: &str) -> (JobState, Option<i32>, Option<String>) {
    let s = states_of(frames, job).into_iter().last().expect("a state for the job");
    (s.state, s.exit.and_then(|e| e.code), s.reason)
}

#[tokio::test(flavor = "multi_thread")]
async fn handshake_good_path_sends_snapshot_then_offer() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-hs", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    let first = c.next().await;
    match first {
        Frame::JobsSnapshot(s) => assert!(s.last && s.jobs.is_empty(), "{s:?}"),
        other => panic!("first frame must be a jobs snapshot, got {}", other.kind()),
    }
    match c.next().await {
        Frame::Offer(o) => {
            assert_eq!(o.protocol, frames::PROTOCOL);
            assert_eq!(o.labels.get("name").map(|s| s.as_str()), Some("mini-1"));
            assert!(o.tools.contains_key("git"), "{:?}", o.tools);
            assert_eq!(o.refusal, None);
            assert_eq!(o.control, frames::Control::Active);
        }
        other => panic!("then an offer, got {}", other.kind()),
    }
    let st = k2_node::status::read(&n.layout.status()).unwrap();
    assert_eq!(st.state, "online");
}

/// Found on mini-1: after the owner confirmed the code, `k2-node status`
/// still said "waiting for confirmation" while the node was online.
#[tokio::test(flavor = "multi_thread")]
async fn status_drops_the_enroll_code_once_the_controller_accepts() {
    let mut fake = Fake::start().await;
    let dir = k2_node::util::temp_dir("e2e-confirmed");
    let layout = Layout::new(dir.join("home"), dir.join("config"));
    layout.ensure().unwrap();
    write_policy(&layout, "");
    let key = k2_node::identity::load_or_create_key(&layout.key()).unwrap();
    fake.register_active(&key, "node-1", "mini-1");
    let mut pin = fake.pin_for("node-1", "mini-1");
    pin.confirmed = false;
    pin.sas = "123 456".into();
    k2_node::identity::write_pin(&layout.pin(), &pin).unwrap();
    let node = Node::open(options(layout.clone())).await.unwrap();
    node.spawn_background();
    let runner = tokio::spawn(k2_node::session::run_forever(node.clone()));
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let st = k2_node::status::read(&layout.status()).unwrap();
    assert_eq!(st.state, "online");
    assert_eq!(st.sas, None, "the code is gone once the controller accepted the node");
    assert!(k2_node::identity::read_pin(&layout.pin()).unwrap().unwrap().confirmed);
    runner.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_controller_pin_is_refused() {
    let fake = Fake::start().await;
    let node_key = SigningKey::generate().unwrap();
    fake.register_active(&node_key, "node-1", "mini-1");
    let impostor = SigningKey::generate().unwrap();
    let mut pin = fake.pin_for("node-1", "mini-1");
    pin.controller_fp = impostor.fingerprint();
    pin.controller_public_key_pem = impostor.spki_pem();
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ATTACH_PATH).await.unwrap();
    let err = match k2_node::session::attach(&mut ws, &node_key, &pin, "b", "l").await {
        Err(e) => e,
        Ok(_) => panic!("a controller that isn't the pinned one must be refused"),
    };
    assert!(err.contains("fingerprint"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn enroll_happy_path_and_sas_matches_the_controller() {
    let fake = Fake::start().await;
    let code = pairing::new_code().unwrap();
    let norm = pairing::normalize_code(&code).unwrap();
    fake.codes.lock().unwrap().push(norm.clone());
    let es = EnrollString::new(&code, &fake.key.fingerprint()).unwrap();
    let key = SigningKey::generate().unwrap();
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ENROLL_PATH).await.unwrap();
    let done = k2_node::enroll::enroll_on(&mut ws, &key, &fake.base, &k2_node::enroll::Credential::Code(es.clone()), "mini-1", &BTreeMap::new(), 5).await.unwrap();
    assert_eq!(Some(done.sas.clone()), fake.last_sas.lock().unwrap().clone(), "both ends show the same code");
    assert_eq!(done.pin.controller_fp, fake.key.fingerprint());
    assert_eq!(done.pin.routes, vec![fake.base.clone()]);
    assert!(!done.pin.confirmed);
    assert_eq!(fake.nodes.lock().unwrap().get(&key.fingerprint()).unwrap().state, NodeState::Pending);
    // The code is single-use.
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ENROLL_PATH).await.unwrap();
    let err = k2_node::enroll::enroll_on(&mut ws, &key, &fake.base, &k2_node::enroll::Credential::Code(es.clone()), "mini-1", &BTreeMap::new(), 5).await.err().unwrap();
    assert!(err.contains("code_invalid"), "{err}");
}

/// Share by assign (prd-compute-share-by-assign-v1 §5.9, U4): the enrol
/// pins the partner's **full** key. A server whose key shares the 16-hex
/// prefix but isn't that key is refused before the node proves anything;
/// the exact key enrols.
#[tokio::test(flavor = "multi_thread")]
async fn an_assign_enrol_pins_the_full_key() {
    let fake = Fake::start().await;
    let code = pairing::new_code().unwrap();
    fake.codes.lock().unwrap().push(pairing::normalize_code(&code).unwrap());
    let es = EnrollString::new(&code, &fake.key.fingerprint()).unwrap();
    let binding = pairing::code_binding(&es.code);
    let fp = fake.key.fingerprint();
    let same_prefix = format!("{}{}", &fp[..16], if fp.ends_with('0') { "1" } else { "0" }.repeat(48));
    assert_ne!(same_prefix, fp);
    let key = SigningKey::generate().unwrap();
    let cred = k2_node::enroll::Credential::Binding { binding: binding.clone(), fp_prefix: fp[..16].to_string(), fp: Some(same_prefix) };
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ENROLL_PATH).await.unwrap();
    let err = k2_node::enroll::enroll_on(&mut ws, &key, &fake.base, &cred, "mini-1", &BTreeMap::new(), 5).await.err().unwrap();
    assert!(err.contains("impersonating"), "{err}");
    assert!(fake.nodes.lock().unwrap().is_empty(), "no proof was sent, so nothing was registered");
    let cred = k2_node::enroll::Credential::Binding { binding, fp_prefix: fp[..16].to_string(), fp: Some(fp.clone()) };
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ENROLL_PATH).await.unwrap();
    let done = k2_node::enroll::enroll_on(&mut ws, &key, &fake.base, &cred, "mini-1", &BTreeMap::new(), 5).await.unwrap();
    assert_eq!(done.pin.controller_fp, fp);
}

#[tokio::test(flavor = "multi_thread")]
async fn enroll_with_the_wrong_fingerprint_prefix_is_refused() {
    let fake = Fake::start().await;
    let code = pairing::new_code().unwrap();
    fake.codes.lock().unwrap().push(pairing::normalize_code(&code).unwrap());
    let other = SigningKey::generate().unwrap();
    let es = EnrollString::new(&code, &other.fingerprint()).unwrap();
    let key = SigningKey::generate().unwrap();
    let mut ws = k2_node::session::connect(&fake.base, k2_node::session::ENROLL_PATH).await.unwrap();
    let err = k2_node::enroll::enroll_on(&mut ws, &key, &fake.base, &k2_node::enroll::Credential::Code(es.clone()), "mini-1", &BTreeMap::new(), 5).await.err().unwrap();
    assert!(err.contains("impersonating"), "{err}");
    assert!(fake.nodes.lock().unwrap().is_empty(), "no proof was sent, so nothing was registered");
}

#[tokio::test(flavor = "multi_thread")]
async fn pending_node_waits_then_goes_online_when_confirmed() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-pending", "", |_| {}).await;
    let fp = n.node.key.fingerprint();
    // Flip to pending before the first attach completes is racy; instead
    // re-enter pending and force a reconnect.
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    fake.nodes.lock().unwrap().get_mut(&fp).unwrap().state = NodeState::Pending;
    c.tx.send(Out::Close).unwrap();
    for _ in 0..100 {
        if k2_node::status::read(&n.layout.status()).unwrap().state == "pending" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(k2_node::status::read(&n.layout.status()).unwrap().state, "pending");
    fake.nodes.lock().unwrap().get_mut(&fp).unwrap().state = NodeState::Active;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_and_replayed_frames_close_the_session() {
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-forge", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    // Forged: signed by someone else.
    let other = SigningKey::generate().unwrap();
    let f = Frame::Cancel(Cancel { job_id: "x".into(), generation: 1, reason: "cancelled".into() });
    let forged = frames::seal(&other, Direction::ControllerToNode, "whatever", 1, &f).unwrap();
    c.tx.send(Out::Raw(forged)).unwrap();
    assert!(c.wait_closed(Duration::from_secs(5)).await, "a forged frame closes the socket");
    // Replay: a valid frame sent twice (second has a stale seq).
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(f.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let replay = c.sent_raw.lock().unwrap().last().cloned().unwrap();
    c.tx.send(Out::Raw(replay)).unwrap();
    assert!(c.wait_closed(Duration::from_secs(5)).await, "a replayed frame closes the socket");
}

#[tokio::test(flavor = "multi_thread")]
async fn assign_runs_and_reports_logs_exit_and_a_verified_receipt() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-run", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(plan("j1", &["/bin/sh", "-c", "echo hi; echo err >&2; exit 3"]), 1)));
    let fr = run_to_receipt(&mut c, "j1").await;
    let logs = logs_of(&fr, "j1");
    assert_eq!(text(&logs, LogStream::Out), "hi\n");
    assert_eq!(text(&logs, LogStream::Err), "err\n");
    let seqs: Vec<u64> = logs.iter().map(|l| l.0).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>(), "continuous from 1");
    assert_eq!(job_done_exit(&fr, "j1"), (JobState::Done, Some(3), None), "an exit code is a result, not a failure");
    let Frame::Receipt(r) = fr.last().unwrap() else { unreachable!() };
    let receipt = r.receipt.verify(n.node.key.spki_der()).expect("receipt verifies against the node key");
    assert_eq!(receipt.state, JobState::Done);
    assert_eq!(receipt.exit.unwrap().code, Some(3));
    assert_eq!(receipt.controller_fp, fake.key.fingerprint());
    assert_eq!(receipt.argv_sha256, frames::argv_sha256(&["/bin/sh".into(), "-c".into(), "echo hi; echo err >&2; exit 3".into()]));
    assert!(!receipt.log.truncated);
    // Every kept byte, the node's own lines (cpus, tools, host, used) too.
    let kept: u64 = logs.iter().map(|l| l.2.len() as u64).sum();
    assert_eq!(receipt.log.bytes, kept);
    assert!(kept > 7, "the job's 7 bytes plus the node's lines");
}

/// Found by the daemon's results test on a busy Linux node: a job over
/// before the shipper looked reached the server as `done` with no
/// `running` first, so the server had no start (`startedAt`/`durationSecs`
/// null). Every job this session assigned now reports `running` (at its
/// start) before any later state, however quick it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_quick_job_still_reports_running_before_it_ends() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-quick", "max_parallel = 4\n", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    for i in 0..6 {
        let job = format!("q{i}");
        c.send(Frame::Assign(assign(plan(&job, &["/bin/sh", "-c", "exit 0"]), 1)));
        let fr = run_to_receipt(&mut c, &job).await;
        let states = states_of(&fr, &job);
        let ran = states.iter().position(|s| s.state == JobState::Running).unwrap_or_else(|| panic!("{job}: no running: {states:?}"));
        let end = states.iter().position(|s| s.state == JobState::Done).unwrap_or_else(|| panic!("{job}: no done: {states:?}"));
        assert!(ran < end, "{job}: running comes first: {states:?}");
        assert_eq!(states.iter().filter(|s| s.state == JobState::Running).count(), 1, "{job}: once: {states:?}");
        let Frame::Receipt(r) = fr.last().unwrap() else { unreachable!() };
        let receipt = r.receipt.verify(n.node.key.spki_der()).unwrap();
        assert_eq!(Some(states[ran].at), receipt.started_at, "{job}: running is at the job's start");
    }
}

/// A grant's disk ceiling is not a reservation: a job whose ceiling is far
/// bigger than the free disk still starts (only the node's floor gates a
/// start). Found on a 28 GB-free Linux box with the 60 GB default grant.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_ceiling_larger_than_free_disk_still_runs() {
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-disk-ceiling", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("jd", &["/bin/sh", "-c", "echo fits"]);
    p.limits.disk_bytes = 1 << 60;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "jd").await;
    assert!(states_of(&fr, "jd").iter().all(|s| s.state != JobState::Queued), "never sent back to the queue: {:?}", states_of(&fr, "jd"));
    assert_eq!(job_done_exit(&fr, "jd"), (JobState::Done, Some(0), None));
    assert_eq!(text(&logs_of(&fr, "jd"), LogStream::Out), "fits\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn job_env_is_scrubbed_and_home_is_the_job_home() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-env", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("env1", &["/usr/bin/env"]);
    p.env.insert("RUST_LOG".into(), "debug".into());
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "env1").await;
    let out = text(&logs_of(&fr, "env1"), LogStream::Out);
    let env: BTreeMap<String, String> = out.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    for v in k2_node_proto::env::PROD_REACH_VARS {
        assert!(!env.contains_key(*v), "{v} leaked into the job");
    }
    let k2: Vec<&String> = env.keys().filter(|k| k.starts_with("K2") && !k.starts_with("K2_NODE_") && !k.starts_with("K2_QUIET_HOST")).collect();
    // 0.46.7: the job's CPUs and its own port range (node-set, never --env);
    // R2 (protocol 10, this fake server's): the most CPUs it may use, the
    // same as its guarantee without a burst.
    assert_eq!(k2, vec!["K2_COMPUTE_JOB", "K2_JOB_CPUS", "K2_JOB_CPUS_MAX", "K2_JOB_PORT_BASE", "K2_JOB_PORT_COUNT"]);
    // 0.46.13: the quiet-host verdict at the start; the why only when not
    // quiet (this test machine's load decides which).
    match env["K2_QUIET_HOST"].as_str() {
        "yes" => assert!(!env.contains_key("K2_QUIET_HOST_WHY"), "{env:?}"),
        "no" => assert!(!env["K2_QUIET_HOST_WHY"].is_empty(), "{env:?}"),
        other => panic!("K2_QUIET_HOST={other:?}"),
    }
    assert_eq!(env["K2_JOB_CPUS_MAX"], env["K2_JOB_CPUS"], "no --cpus N+M: the ceiling is the guarantee");
    // Protocol 7 (§4.5): what the node is.
    assert_eq!(env["K2_NODE_OS"], k2_node::sysinfo::os_label());
    assert!(!env["K2_NODE_DISTRO"].is_empty() && !env["K2_NODE_DISTRO_VERSION"].is_empty(), "{env:?}");
    let host_vars: Vec<&String> = env.keys().filter(|k| k.starts_with("K2_NODE_")).collect();
    assert!(host_vars.iter().all(|k| k2_node_proto::env::NODE_SET_VARS.contains(&k.as_str())), "every K2_NODE_ var is node-set: {host_vars:?}");
    assert_eq!(env["K2_COMPUTE_JOB"], "env1");
    assert_eq!(env["RUST_LOG"], "debug");
    assert_eq!(env["HOME"], n.layout.job_dir("env1", 1).join("home").display().to_string());
    assert_eq!(env["CI"], "1");
    // A daemon-reaching --env is refused at the node too.
    let mut bad = plan("env2", &["/usr/bin/true"]);
    bad.env.insert("K2_HOOK_TOKEN".into(), "x".into());
    c.send(Frame::Assign(assign(bad, 1)));
    let fr = run_to_receipt(&mut c, "env2").await;
    assert_eq!(job_done_exit(&fr, "env2"), (JobState::Failed, None, Some("env_refused".into())));
}

#[tokio::test(flavor = "multi_thread")]
async fn timeout_kills_the_whole_group_including_a_grandchild() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-timeout", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let pidfile = n.dir.join("gc.pid");
    let script = format!("sleep 1000 & echo $! > {}; wait", pidfile.display());
    let mut p = plan("t1", &["/bin/sh", "-c", &script]);
    p.limits.max_secs = 1;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "t1").await;
    let (state, _, reason) = job_done_exit(&fr, "t1");
    assert_eq!((state, reason.as_deref()), (JobState::Timeout, Some("timeout")));
    let gc: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_ne!(unsafe { libc::kill(gc, 0) }, 0, "grandchild {gc} outlived the job");
}

/// Line-atomic logs (0.46.7): stdout and stderr lines written in tight
/// alternation, each in two writes, never interleave mid-line; each stream
/// stays its own (`LogChunk.stream`).
#[tokio::test(flavor = "multi_thread")]
async fn stdout_and_stderr_lines_never_split_each_other() {
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-lines", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let script = "i=0; while [ $i -lt 200 ]; do printf 'out-%d-' $i; printf 'err-%d-' $i >&2; printf 'end\\n'; printf 'end\\n' >&2; i=$((i+1)); done";
    c.send(Frame::Assign(assign(plan("lines1", &["/bin/sh", "-c", script]), 1)));
    let fr = run_to_receipt(&mut c, "lines1").await;
    let logs = logs_of(&fr, "lines1");
    let mut n = 0;
    for (_, stream, data) in &logs {
        let t = String::from_utf8_lossy(data);
        let want = match stream {
            LogStream::Out => "out-",
            LogStream::Err => "err-",
            LogStream::Sys => continue,
        };
        assert!(t.ends_with('\n'), "a chunk ends at a line end: {t:?}");
        for l in t.lines() {
            assert!(l.starts_with(want) && l.ends_with("-end"), "{stream:?} line split or mixed: {l:?}");
            n += 1;
        }
    }
    assert_eq!(n, 400, "every line kept, once");
    assert_eq!(text(&logs, LogStream::Out).lines().count(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_waits_the_grace_then_kills() {
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-cancel", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(plan("c1", &["/bin/sh", "-c", "trap '' TERM; echo up; sleep 1000"]), 1)));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "c1" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let t0 = Instant::now();
    c.send(Frame::Cancel(Cancel { job_id: "c1".into(), generation: 1, reason: "cancelled".into() }));
    let fr = run_to_receipt(&mut c, "c1").await;
    let took = t0.elapsed();
    assert_eq!(job_done_exit(&fr, "c1").0, JobState::Cancelled);
    assert!(took >= Duration::from_millis(450), "SIGTERM was ignored, so the 500 ms grace ran first ({took:?})");
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn log_sequence_is_continuous_across_a_forced_reconnect() {
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-reconnect", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(plan("r1", &["/bin/sh", "-c", "for i in 1 2 3 4 5 6; do echo line$i; sleep 0.25; done"]), 1)));
    let fr = c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "r1" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let mut got = logs_of(&fr, "r1");
    let last = got.last().unwrap().0;
    fake.resume.lock().unwrap().push(ResumeHint { job_id: "r1".into(), generation: 1, since_seq: last });
    c.tx.send(Out::Close).unwrap();
    let mut c = fake.next_conn().await;
    let fr = run_to_receipt(&mut c, "r1").await;
    got.extend(logs_of(&fr, "r1"));
    let seqs: Vec<u64> = got.iter().map(|l| l.0).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>(), "no gap, no duplicate across the reconnect");
    assert_eq!(text(&got, LogStream::Out), "line1\nline2\nline3\nline4\nline5\nline6\n");
    assert_eq!(job_done_exit(&fr, "r1").0, JobState::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn log_cap_truncates_with_a_marker_and_the_receipt_says_so() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-cap", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("cap1", &["/bin/sh", "-c", "echo 0123456789abcdefghij"]);
    p.limits.log_cap_bytes = 10;
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "cap1").await;
    let logs = logs_of(&fr, "cap1");
    assert_eq!(text(&logs, LogStream::Out), "0123456789");
    let marker = text(&logs, LogStream::Sys);
    assert!(marker.contains("log truncated at 10 bytes; 11 bytes dropped"), "{marker}");
    let Frame::Receipt(r) = fr.last().unwrap() else { unreachable!() };
    assert!(r.receipt.verify(n.node.key.spki_der()).unwrap().log.truncated);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_or_stale_generation_never_runs_again() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-gen", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let marker = n.dir.join("runs");
    let script = format!("echo x >> {}", marker.display());
    c.send(Frame::Assign(assign(plan("g1", &["/bin/sh", "-c", &script]), 2)));
    run_to_receipt(&mut c, "g1").await;
    // The same fence again, and an older generation: both only report.
    c.send(Frame::Assign(assign(plan("g1", &["/bin/sh", "-c", &script]), 2)));
    let s = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "g1")).await;
    let Frame::State(s) = s.last().unwrap() else { unreachable!() };
    assert_eq!((s.generation, s.state), (2, JobState::Done));
    c.send(Frame::Assign(assign(plan("g1", &["/bin/sh", "-c", &script]), 1)));
    let s = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "g1")).await;
    let Frame::State(s) = s.last().unwrap() else { unreachable!() };
    assert_eq!((s.generation, s.state), (2, JobState::Done), "the newer attempt's state, nothing rerun");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "x\n", "ran exactly once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reboot_marks_open_jobs_interrupted_and_the_snapshot_says_so() {
    let mut fake = Fake::start().await;
    let dir = k2_node::util::temp_dir("e2e-reboot");
    let layout = Layout::new(dir.join("home"), dir.join("config"));
    layout.ensure().unwrap();
    write_policy(&layout, "");
    struct Boot(String);
    impl k2_node::ledger::Clock for Boot {
        fn now(&self) -> i64 {
            k2_node::util::now()
        }
        fn boot_id(&self) -> String {
            self.0.clone()
        }
    }
    {
        let l = Ledger::open(&layout.ledger()).unwrap();
        l.insert(&assign(plan("old", &["/bin/true"]), 1), &Boot("boot-1".into())).unwrap();
        l.set_running("old", 1, 999_999, None, 1).unwrap();
    }
    let key = k2_node::identity::load_or_create_key(&layout.key()).unwrap();
    fake.register_active(&key, "node-1", "mini-1");
    k2_node::identity::write_pin(&layout.pin(), &fake.pin_for("node-1", "mini-1")).unwrap();
    let mut o = options(layout.clone());
    o.clock = std::sync::Arc::new(Boot("boot-2".into()));
    let node = Node::open(o).await.unwrap();
    let r = node.owner().ledger.lock().unwrap().get("old", 1).unwrap().unwrap();
    assert_eq!((r.state, r.reason.as_deref()), (JobState::Interrupted, Some("node_reboot")));
    let runner = tokio::spawn(k2_node::session::run_forever(node.clone()));
    let mut c = fake.next_conn().await;
    let Frame::JobsSnapshot(s) = c.next().await else { panic!("snapshot first") };
    assert_eq!(s.jobs.len(), 1);
    assert_eq!((s.jobs[0].state, s.jobs[0].reason.as_deref()), (JobState::Interrupted, Some("node_reboot")));
    runner.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_node_returns_assigns_to_the_queue() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-paused", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    k2_node::config::write_control(&n.layout.control(), frames::Control::Paused, "rosita", 5).unwrap();
    // The offer flips to paused within a poll.
    c.until(|f| matches!(f, Frame::Offer(o) if o.control == frames::Control::Paused)).await;
    c.send(Frame::Assign(assign(plan("p1", &["/bin/true"]), 1)));
    let fr = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "p1")).await;
    let s = states_of(&fr, "p1").pop().unwrap();
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Queued, Some("local_paused")));
    assert!(n.node.owner().ledger.lock().unwrap().get("p1", 1).unwrap().is_none(), "a refused assign is never recorded");
    // Stopped interrupts running work.
    k2_node::config::write_control(&n.layout.control(), frames::Control::Active, "rosita", 6).unwrap();
    c.until(|f| matches!(f, Frame::Offer(o) if o.control == frames::Control::Active)).await;
    c.send(Frame::Assign(assign(plan("p2", &["/bin/sh", "-c", "echo up; sleep 1000"]), 1)));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "p2" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    k2_node::config::write_control(&n.layout.control(), frames::Control::Stopped, "rosita", 7).unwrap();
    let fr = run_to_receipt(&mut c, "p2").await;
    let s = states_of(&fr, "p2").pop().unwrap();
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Interrupted, Some("local_stopped")));
}

#[tokio::test(flavor = "multi_thread")]
async fn young_foreign_lock_holds_old_one_does_not_and_smoke_lock_comes_and_goes() {
    let mut fake = Fake::start().await;
    let dir = k2_node::util::temp_dir("e2e-locks-files");
    let foreign = dir.join("sew.lock");
    let smoke = dir.join("k2-smoke.lock");
    std::fs::write(&foreign, "sew build\n").unwrap();
    let extra = format!(
        "foreign_locks = [\"{}\"]\nwrite_smoke_lock = \"{}\"\n",
        foreign.display(),
        smoke.display()
    );
    // write_policy puts foreign_locks/write_smoke_lock first; ours must win,
    // so write the whole file here.
    let n = start_node(&fake, "e2e-locks", "", |_| {}).await;
    std::fs::write(n.layout.policy(), format!("availability = \"always\"\ndisk_floor_gb = 0\n{extra}")).unwrap();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.until(|f| matches!(f, Frame::Offer(o) if o.refusal.as_ref().is_some_and(|r| r.code == "foreign_lock"))).await;
    c.send(Frame::Assign(assign(plan("l1", &["/bin/true"]), 1)));
    let fr = c.until(|f| matches!(f, Frame::State(s) if s.job_id == "l1")).await;
    assert_eq!(states_of(&fr, "l1").pop().unwrap().reason.as_deref(), Some("foreign_lock"));
    // Age the lock past 12 h: reported, not deleted, no longer holding.
    let old = k2_node::util::now() - 13 * 3600;
    let cpath = std::ffi::CString::new(foreign.to_str().unwrap()).unwrap();
    let tv = [libc::timeval { tv_sec: old as _, tv_usec: 0 }, libc::timeval { tv_sec: old as _, tv_usec: 0 }];
    assert_eq!(unsafe { libc::utimes(cpath.as_ptr(), tv.as_ptr()) }, 0);
    c.until(|f| matches!(f, Frame::Offer(o) if o.refusal.is_none())).await;
    assert!(foreign.exists());
    let mut stale = vec![];
    for _ in 0..40 {
        stale = k2_node::status::read(&n.layout.status()).unwrap().stale_locks;
        if !stale.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(stale, vec![foreign.display().to_string()], "status reports the old lock");
    c.send(Frame::Assign(assign(plan("l2", &["/bin/sh", "-c", "echo up; sleep 0.5"]), 1)));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "l2" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let body = std::fs::read_to_string(&smoke).expect("smoke lock written while the job runs");
    assert!(body.contains("job=l2"), "{body}");
    run_to_receipt(&mut c, "l2").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!smoke.exists(), "our smoke lock is removed after the last job");
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_cancels_jobs_and_the_node_stops_dialing() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-revoke", "", |_| {}).await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(plan("v1", &["/bin/sh", "-c", "echo up; sleep 1000"]), 1)));
    c.until(|f| matches!(f, Frame::Log(l) if l.job_id == "v1" && l.stream != k2_node_proto::frames::LogStream::Sys)).await;
    let before = fake.attaches.load(std::sync::atomic::Ordering::SeqCst);
    c.send(Frame::Revoked(Revoked { reason: "removed by rosita".into() }));
    assert!(c.wait_closed(Duration::from_secs(5)).await);
    for _ in 0..100 {
        if n.node.owner().ledger.lock().unwrap().get("v1", 1).unwrap().unwrap().state.is_terminal() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let r = n.node.owner().ledger.lock().unwrap().get("v1", 1).unwrap().unwrap();
    assert_eq!((r.state, r.reason.as_deref()), (JobState::Cancelled, Some("node_removed")));
    let pin = k2_node::identity::read_pin(&n.layout.pin()).unwrap().unwrap();
    assert!(pin.revoked);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fake.attaches.load(std::sync::atomic::Ordering::SeqCst), before, "no redial after revoke");
    assert_eq!(k2_node::status::read(&n.layout.status()).unwrap().state, "revoked");
}

/// The controller's side of a bundle: temp ref + `git bundle create`.
fn bundle_for(repo: &std::path::Path, job: &str, sha: &str, out: &std::path::Path) -> Vec<u8> {
    let g = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).current_dir(repo).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    let r = format!("refs/k2-compute/{job}");
    g(&["update-ref", &r, sha]);
    g(&["bundle", "create", out.to_str().unwrap(), &r]);
    g(&["update-ref", "-d", &r]);
    std::fs::read(out).unwrap()
}

fn send_blob(c: &Conn, job: &str, kind: TransferKind, data: &[u8], chunk: usize) {
    let sha = crypto::sha256_hex(data);
    let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[]] } else { data.chunks(chunk).collect() };
    let n = chunks.len();
    for (i, ch) in chunks.into_iter().enumerate() {
        c.send(Frame::Transfer(Transfer {
            job_id: job.into(),
            generation: 1,
            kind,
            seq: i as u32,
            data: crypto::b64(ch),
            last: i + 1 == n,
            total_bytes: data.len() as u64,
            sha256: sha.clone(),
        }));
    }
}

fn git_out(repo: &std::path::Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(repo).env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@e").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@e")
        .output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn temp_repo() -> (std::path::PathBuf, String, String) {
    let d = k2_node::util::temp_dir("e2e-repo").join("repo");
    std::fs::create_dir_all(&d).unwrap();
    git_out(&d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("a.txt"), "one\n").unwrap();
    git_out(&d, &["add", "."]);
    git_out(&d, &["commit", "-q", "-m", "one"]);
    let first = git_out(&d, &["rev-parse", "HEAD"]);
    std::fs::write(d.join("a.txt"), "two\n").unwrap();
    std::fs::write(d.join("bin.dat"), [0u8, 200, 1]).unwrap();
    git_out(&d, &["add", "."]);
    git_out(&d, &["commit", "-q", "-m", "two"]);
    let second = git_out(&d, &["rev-parse", "HEAD"]);
    (d, first, second)
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_by_bundle_runs_in_a_worktree_at_the_commit_in_a_warm_slot_next_time() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-sync", "", |_| {}).await;
    let (repo, first, second) = temp_repo();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("s1", &["/bin/sh", "-c", "cat a.txt; pwd; echo $CARGO_TARGET_DIR; echo $BUN_INSTALL_CACHE_DIR; echo $SCCACHE_SERVER_UDS"]);
    p.src = Some(Src { project_key: "pk1".into(), remote_url: None, commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!((need.kind, need.want.as_str()), (TransferKind::Bundle, second.as_str()));
    assert!(need.have.is_empty(), "a fresh mirror has nothing");
    let bundle = bundle_for(&repo, "s1", &second, &n.dir.join("b1.bundle"));
    send_blob(&c, "s1", TransferKind::Bundle, &bundle, 1000);
    let fr = run_to_receipt(&mut c, "s1").await;
    let out = text(&logs_of(&fr, "s1"), LogStream::Out);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "two");
    assert_eq!(lines[1], n.layout.job_dir("s1", 1).join("src").display().to_string());
    assert_eq!(lines[2], n.layout.project_cache(&fk(&n, "pk1")).join("target-1").display().to_string());
    // 0.47.6: bun's cache is the project's, and the sccache server the
    // job's own (in its folder: never one another project's job started).
    assert_eq!(lines[3], n.layout.project_cache(&fk(&n, "pk1")).join("bun-cache").display().to_string());
    assert!(std::path::Path::new(lines[3]).is_dir(), "made for the job");
    assert!(lines[4].starts_with(&n.layout.job_dir("s1", 1).display().to_string()), "its own sccache socket: {out}");
    assert!(n.layout.project_cache(&fk(&n, "pk1")).join(k2_node::node::project_cache::USED_STAMP).exists(), "the project's caches were used now");
    let running = states_of(&fr, "s1").into_iter().find(|s| s.src.is_some()).expect("a state with src");
    let src = running.src.unwrap();
    assert_eq!(src.commit, second);
    assert_eq!(src.tree, git_out(&repo, &["rev-parse", &format!("{second}^{{tree}}")]));
    assert_eq!((src.slot, src.warmth.as_deref()), (Some(1), Some("cold")));
    // Second job at the older commit: already in the mirror (no Need), warm slot.
    let mut p = plan("s2", &["/bin/sh", "-c", "cat a.txt"]);
    p.src = Some(Src { project_key: "pk1".into(), remote_url: None, commit: first.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "s2").await;
    assert!(!fr.iter().any(|f| matches!(f, Frame::Need(_))), "history is already on the node");
    assert_eq!(text(&logs_of(&fr, "s2"), LogStream::Out), "one\n");
    let src = states_of(&fr, "s2").into_iter().rev().find_map(|s| s.src).unwrap();
    assert_eq!(src.warmth.as_deref(), Some("warm"));
    // A release build (receipt v2, no secrets) never takes the warm slot:
    // its own target and CARGO_HOME, and its receipt says private.
    let mut p = plan("s3", &["/bin/sh", "-c", "echo $CARGO_TARGET_DIR; echo $CARGO_HOME; echo $BUN_INSTALL_CACHE_DIR; echo $SCCACHE_SERVER_UDS"]);
    p.src = Some(Src { project_key: "pk1".into(), remote_url: None, commit: first.clone(), dirty: None, slots: 1, cold_slot: false });
    p.receipt_v = Some(k2_node_proto::frames::RECEIPT_V2);
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "s3").await;
    let out = text(&logs_of(&fr, "s3"), LogStream::Out);
    let lines: Vec<&str> = out.lines().collect();
    assert!(!lines[0].starts_with(&n.layout.project_cache(&fk(&n, "pk1")).display().to_string()), "not the warm slot: {out}");
    assert!(lines[0].starts_with(&n.layout.job_dir("s3", 1).display().to_string()) && lines[1].starts_with(&n.layout.job_dir("s3", 1).display().to_string()), "job-private: {out}");
    // 0.47.6: its bun cache and sccache server too.
    assert_eq!(lines[2], n.layout.job_dir("s3", 1).join("cache/bun-cache").display().to_string(), "{out}");
    assert!(lines[3].starts_with(&n.layout.job_dir("s3", 1).display().to_string()), "{out}");
    let src = states_of(&fr, "s3").into_iter().rev().find_map(|s| s.src).unwrap();
    assert_eq!((src.slot, src.warmth.as_deref()), (None, Some("private")));
}

/// 0.46.18 (jobs 9f22e22f on rig16, e1f2a581 on rig21): a job that takes
/// the warm slot the last job of its project just gave back starts while
/// that job's folder is still being stripped (its worktree removed and the
/// shared mirror pruned). Many times over, back to back: each one starts
/// in its own checkout and runs, never "run bash: No such file or
/// directory".
#[tokio::test(flavor = "multi_thread")]
async fn back_to_back_jobs_in_one_warm_slot_each_start_in_their_checkout() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-slot-reuse", "", |_| {}).await;
    let (repo, _first, second) = temp_repo();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let src = Src { project_key: "pk-reuse".into(), remote_url: None, commit: second.clone(), dirty: None, slots: 1, cold_slot: false };
    let argv = ["/bin/sh", "-c", "test -f a.txt && pwd"];
    // The first job brings the history (one bundle); every later one finds
    // it in the mirror.
    let mut p = plan("r0", &argv);
    p.src = Some(src.clone());
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    assert!(matches!(fr.last(), Some(Frame::Need(_))));
    let bundle = bundle_for(&repo, "r0", &second, &n.dir.join("r0.bundle"));
    send_blob(&c, "r0", TransferKind::Bundle, &bundle, 1 << 16);
    let mut seen = Vec::new();
    const JOBS: usize = 25;
    let mut warm = 0;
    for i in 0..JOBS {
        let job = format!("r{i}");
        // Its end, then at once the next job: before this one's folder is
        // stripped.
        let fr = c.until(|f| matches!(f, Frame::State(s) if s.job_id == job && s.state.is_terminal())).await;
        if i + 1 < JOBS {
            let mut p = plan(&format!("r{}", i + 1), &argv);
            p.src = Some(src.clone());
            c.send(Frame::Assign(assign(p, 1)));
        }
        seen.extend(fr);
        let s = states_of(&seen, &job);
        let end = s.last().unwrap();
        let logs = logs_of(&seen, &job);
        assert_eq!(
            (end.state, end.exit.as_ref().and_then(|e| e.code)),
            (JobState::Done, Some(0)),
            "{job}: {:?} {:?}\nstdout: {}\nstderr: {}\nsys: {}",
            end.reason,
            end.detail,
            text(&logs, LogStream::Out),
            text(&logs, LogStream::Err),
            text(&logs, LogStream::Sys)
        );
        assert_eq!(text(&logs, LogStream::Out).trim(), n.layout.job_dir(&job, 1).join("src").display().to_string());
        if s.iter().rev().find_map(|s| s.src.clone()).is_some_and(|r| r.slot == Some(1) && r.warmth.as_deref() == Some("warm")) {
            warm += 1;
        }
    }
    assert!(warm >= JOBS / 2, "most of them took the warm slot the last one gave back ({warm} of {JOBS})");
}

/// 0.46.18: a job whose working folder isn't in its checkout (k2 compute
/// run starts it in the folder it ran from, relative to the repo) fails
/// before anything starts, and says which folder and which commit, never
/// "run bash: No such file or directory".
#[tokio::test(flavor = "multi_thread")]
async fn a_working_folder_missing_from_the_checkout_fails_with_its_own_reason() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-cwd-missing", "", |_| {}).await;
    let (repo, _first, second) = temp_repo();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("cw1", &["/bin/bash", "-c", "echo ran"]);
    p.src = Some(Src { project_key: "pk-cwd".into(), remote_url: None, commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
    p.cwd = Some("web/node_modules".into());
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    assert!(matches!(fr.last(), Some(Frame::Need(_))));
    let bundle = bundle_for(&repo, "cw1", &second, &n.dir.join("cw1.bundle"));
    send_blob(&c, "cw1", TransferKind::Bundle, &bundle, 1 << 16);
    let fr = run_to_receipt(&mut c, "cw1").await;
    let end = states_of(&fr, "cw1").into_iter().last().unwrap();
    assert_eq!((end.state, end.reason.as_deref()), (JobState::Failed, Some("cwd_missing")), "{end:?}");
    let detail = end.detail.clone().unwrap_or_default();
    assert!(detail.contains("web/node_modules") && detail.contains(&second[..8]) && detail.contains("isn't in its checkout"), "{detail}");
    let logs = logs_of(&fr, "cw1");
    assert_eq!(text(&logs, LogStream::Out), "", "nothing ran");
    assert!(text(&logs, LogStream::Sys).contains("web/node_modules"), "the log says it too");
    assert!(!detail.contains("No such file or directory"), "{detail}");
}

/// 0.47.6: a job's target is its own before its checkout is made, so
/// nothing in the target is newer than the job's sources (cargo trusts
/// exactly that). Job B's main checkout is made, then B waits for its
/// `--with` repo; job A of the same project runs and writes into a target
/// meanwhile. When B starts, nothing in B's target is newer than its
/// checkout. (Before: B took the warm slot after its checkout, after A had
/// built into it, and cargo kept A's build for B's sources.)
#[tokio::test(flavor = "multi_thread")]
async fn a_jobs_target_holds_nothing_newer_than_its_checkout() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-lease-order", "max_parallel = 2\n", |_| {}).await;
    let (main, _, head) = temp_repo();
    let dep = k2_node::util::temp_dir("e2e-lease-dep").join("dep");
    std::fs::create_dir_all(&dep).unwrap();
    git_out(&dep, &["init", "-q", "-b", "main"]);
    std::fs::write(dep.join("d.txt"), "dep\n").unwrap();
    git_out(&dep, &["add", "."]);
    git_out(&dep, &["commit", "-q", "-m", "dep"]);
    let dep_head = git_out(&dep, &["rev-parse", "HEAD"]);
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let src = Src { project_key: "pk-order".into(), remote_url: None, commit: head.clone(), dirty: None, slots: 1, cold_slot: false };
    // B: its main checkout, then it waits for its sibling's bundle.
    let mut b = plan("lb", &["/bin/sh", "-c", "find \"$CARGO_TARGET_DIR\" -newer a.txt -type f; echo END"]);
    b.src = Some(src.clone());
    b.src_path = Some("main".into());
    b.with = vec![frames::SrcWith { path: "dep".into(), project_key: "pk-order-dep".into(), remote_url: None, commit: dep_head.clone() }];
    c.send(Frame::Assign(assign(b, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!(need.want, head);
    send_blob(&c, "lb", TransferKind::Bundle, &bundle_for(&main, "lb", &head, &n.dir.join("lb.bundle")), 1 << 16);
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!(need.want, dep_head, "B's main checkout is made; it waits for its sibling");
    assert!(n.layout.job_dir("lb", 1).join("src/main/a.txt").exists());
    // A, the same project, builds into a target meanwhile, later than B's
    // checkout.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let mut a = plan("la", &["/bin/sh", "-c", "mkdir -p \"$CARGO_TARGET_DIR\" && echo built > \"$CARGO_TARGET_DIR/out\""]);
    a.src = Some(src.clone());
    c.send(Frame::Assign(assign(a, 1)));
    let fr = run_to_receipt(&mut c, "la").await;
    assert_eq!(states_of(&fr, "la").last().unwrap().state, JobState::Done);
    // B goes on.
    send_blob(&c, "lb", TransferKind::Bundle, &bundle_for(&dep, "lb", &dep_head, &n.dir.join("lb-dep.bundle")), 1 << 16);
    let fr = run_to_receipt(&mut c, "lb").await;
    let out = text(&logs_of(&fr, "lb"), LogStream::Out);
    assert_eq!(states_of(&fr, "lb").last().unwrap().state, JobState::Done, "{out}\n{}", text(&logs_of(&fr, "lb"), LogStream::Sys));
    assert_eq!(out, "END\n", "B's target holds output newer than B's checkout (another job built into it after the checkout): {out}");
    let ran = states_of(&fr, "lb").into_iter().rev().find_map(|s| s.src).unwrap();
    assert_eq!(ran.slot, Some(1), "B has the warm slot");
}

/// `--with` (protocol 6): sibling repos laid out as in the workspace, each
/// at its own commit from its own mirror; the job starts in the main repo,
/// so `../base` reaches the sibling. A layout that escapes never syncs.
#[tokio::test(flavor = "multi_thread")]
async fn with_repos_are_laid_out_beside_the_main_one() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-with", "", |_| {}).await;
    let (md, _, md_head) = temp_repo();
    let base = k2_node::util::temp_dir("e2e-with-base").join("base");
    std::fs::create_dir_all(&base).unwrap();
    git_out(&base, &["init", "-q", "-b", "main"]);
    std::fs::write(base.join("b.txt"), "base\n").unwrap();
    git_out(&base, &["add", "."]);
    git_out(&base, &["commit", "-q", "-m", "base"]);
    let base_head = git_out(&base, &["rev-parse", "HEAD"]);
    let mut c = fake.next_conn().await;
    let fr = c.until(|f| matches!(f, Frame::Offer(_))).await;
    let Some(Frame::Offer(o)) = fr.last() else { unreachable!() };
    assert!(o.features.iter().any(|f| f == frames::FEATURE_MULTI_REPO), "{:?}", o.features);
    // The sibling is the node's checkout too: git reads it as the job user
    // (the knob: another owner) like the main one.
    let mut p = plan("w1", &["/bin/sh", "-c", "export GIT_TEST_ASSUME_DIFFERENT_OWNER=1; cat a.txt ../k2-multiplayer-base/b.txt; pwd; git -C ../k2-multiplayer-base rev-parse HEAD; git log -1 --format=%s"]);
    p.src = Some(Src { project_key: "pk-md".into(), remote_url: None, commit: md_head.clone(), dirty: None, slots: 1, cold_slot: false });
    p.src_path = Some("k2-multiplayer-markdown".into());
    p.with = vec![frames::SrcWith { path: "k2-multiplayer-base".into(), project_key: "pk-base".into(), remote_url: None, commit: base_head.clone() }];
    c.send(Frame::Assign(assign(p, 1)));
    for (repo, sha, name) in [(&md, &md_head, "m.bundle"), (&base, &base_head, "b.bundle")] {
        let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
        let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
        assert_eq!((need.kind, need.want.as_str()), (TransferKind::Bundle, sha.as_str()), "one bundle per repo, main first");
        let b = bundle_for(repo, "w1", sha, &n.dir.join(name));
        send_blob(&c, "w1", TransferKind::Bundle, &b, 1000);
    }
    let fr = run_to_receipt(&mut c, "w1").await;
    let out = text(&logs_of(&fr, "w1"), LogStream::Out);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(states_of(&fr, "w1").last().unwrap().state, JobState::Done, "{out}\n{}", text(&logs_of(&fr, "w1"), LogStream::Sys));
    assert_eq!(&lines[..2], &["two", "base"]);
    assert_eq!(lines[2], n.layout.job_dir("w1", 1).join("src/k2-multiplayer-markdown").display().to_string());
    assert_eq!(lines[3], base_head);
    assert_eq!(lines[4], "two", "and the main checkout, laid out under src/: {out}");
    assert!(n.layout.mirror(&fk(&n, "pk-base")).exists() && n.layout.mirror(&fk(&n, "pk-md")).exists(), "each repo has its own mirror");
    // Overlapping or escaping layouts fail before anything syncs.
    let mut bad = plan("w2", &["/bin/true"]);
    bad.src = Some(Src { project_key: "pk-md".into(), remote_url: None, commit: md_head.clone(), dirty: None, slots: 1, cold_slot: false });
    bad.src_path = Some("k2-multiplayer-markdown".into());
    bad.with = vec![frames::SrcWith { path: "../escape".into(), project_key: "pk-base".into(), remote_url: None, commit: base_head.clone() }];
    c.send(Frame::Assign(assign(bad, 1)));
    let fr = run_to_receipt(&mut c, "w2").await;
    let last = states_of(&fr, "w2").into_iter().last().unwrap();
    assert_eq!((last.state, last.reason.as_deref()), (JobState::Failed, Some("sync_failed")));
    assert!(!fr.iter().any(|f| matches!(f, Frame::Need(_))), "nothing asked for");
}

/// S3b review H1: with the main repo as the layout root (`src_path` ""),
/// a `--with` repo at a path the main checkout has would replace those
/// files under a receipt naming the main tree. The node refuses it after
/// the main checkout and before the sibling syncs.
#[tokio::test(flavor = "multi_thread")]
async fn a_with_repo_on_a_path_of_the_main_checkout_is_refused() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-with-nest", "", |_| {}).await;
    let (md, _, md_head) = temp_repo();
    let (_other, _, other_head) = temp_repo();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("wn1", &["/bin/sh", "-c", "cat a.txt"]);
    p.src = Some(Src { project_key: "pk-nest".into(), remote_url: None, commit: md_head.clone(), dirty: None, slots: 1, cold_slot: false });
    p.src_path = Some(String::new());
    p.with = vec![frames::SrcWith { path: "a.txt".into(), project_key: "pk-other".into(), remote_url: None, commit: other_head.clone() }];
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!(need.want, md_head, "the main repo first");
    let b = bundle_for(&md, "wn1", &md_head, &n.dir.join("nest.bundle"));
    send_blob(&c, "wn1", TransferKind::Bundle, &b, 1000);
    let fr = run_to_receipt(&mut c, "wn1").await;
    let last = states_of(&fr, "wn1").into_iter().last().unwrap();
    assert_eq!((last.state, last.reason.as_deref()), (JobState::Failed, Some("sync_failed")));
    let sys = text(&logs_of(&fr, "wn1"), LogStream::Sys);
    assert!(sys.contains("\"a.txt\" is inside the main checkout"), "{sys}");
    assert!(!fr.iter().any(|f| matches!(f, Frame::Need(nd) if nd.want == other_head)), "the --with repo was never asked for");
    assert!(text(&logs_of(&fr, "wn1"), LogStream::Out).is_empty(), "the command never ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn dirty_blob_is_applied_and_a_bad_digest_fails_the_job() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-dirty", "", |_| {}).await;
    let (repo, _first, second) = temp_repo();
    // Dirty working tree: a modified text file, a modified binary, an untracked file.
    std::fs::write(repo.join("a.txt"), "dirty\n").unwrap();
    std::fs::write(repo.join("bin.dat"), [7u8, 0, 255]).unwrap();
    let stage = n.dir.join("stage");
    std::fs::create_dir_all(stage.join("k2-dirty/untracked/sub")).unwrap();
    let diff = std::process::Command::new("git").args(["diff", "--binary", "HEAD"]).current_dir(&repo).output().unwrap();
    std::fs::write(stage.join("k2-dirty/patch.diff"), diff.stdout).unwrap();
    std::fs::write(stage.join("k2-dirty/untracked/sub/new.txt"), "new\n").unwrap();
    let tar = n.dir.join("dirty.tar");
    assert!(std::process::Command::new("tar").args(["-cf", tar.to_str().unwrap(), "-C", stage.to_str().unwrap(), "k2-dirty"]).status().unwrap().success());
    let blob = std::fs::read(&tar).unwrap();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("d1", &["/bin/sh", "-c", "cat a.txt sub/new.txt; od -An -tu1 bin.dat"]);
    p.src = Some(Src {
        project_key: "pk2".into(),
        remote_url: Some(repo.display().to_string()),
        commit: second.clone(),
        dirty: Some(Blob { sha256: crypto::sha256_hex(&blob), bytes: blob.len() as u64 }),
        slots: 1,
        cold_slot: false,
    });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!(need.kind, TransferKind::Dirty, "history came from the reachable remote, so only the dirty blob is asked for");
    send_blob(&c, "d1", TransferKind::Dirty, &blob, 4096);
    let fr = run_to_receipt(&mut c, "d1").await;
    let out = text(&logs_of(&fr, "d1"), LogStream::Out);
    assert!(out.starts_with("dirty\nnew\n"), "{out}");
    assert_eq!(out.lines().nth(2).unwrap().split_whitespace().collect::<Vec<_>>(), vec!["7", "0", "255"]);
    let src = states_of(&fr, "d1").into_iter().rev().find_map(|s| s.src).unwrap();
    assert_eq!(src.dirty_sha256.as_deref(), Some(crypto::sha256_hex(&blob).as_str()));
    // A blob that doesn't match the plan's digest fails the job.
    let mut p = plan("d2", &["/bin/true"]);
    p.src = Some(Src {
        project_key: "pk2".into(),
        remote_url: None,
        commit: second.clone(),
        dirty: Some(Blob { sha256: "0".repeat(64), bytes: blob.len() as u64 }),
        slots: 1,
        cold_slot: false,
    });
    c.send(Frame::Assign(assign(p, 1)));
    c.until(|f| matches!(f, Frame::Need(_))).await;
    send_blob(&c, "d2", TransferKind::Dirty, &blob, 4096);
    let fr = run_to_receipt(&mut c, "d2").await;
    let s = states_of(&fr, "d2").pop().unwrap();
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Failed, Some("sync_failed")));
}

#[tokio::test(flavor = "multi_thread")]
async fn rss_over_the_cap_kills_the_job() {
    struct Huge;
    impl k2_node::runner::RssSampler for Huge {
        fn group_rss(&self, _pgid: i32) -> Option<u64> {
            Some(1 << 50)
        }
    }
    let mut fake = Fake::start().await;
    let _n = start_node(&fake, "e2e-rss", "", |o| {
        o.rss = std::sync::Arc::new(Huge);
        o.rss_every = Duration::from_millis(100);
    })
    .await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    c.send(Frame::Assign(assign(plan("m1", &["/bin/sleep", "30"]), 1)));
    let fr = run_to_receipt(&mut c, "m1").await;
    let s = states_of(&fr, "m1").pop().unwrap();
    assert_eq!((s.state, s.reason.as_deref()), (JobState::Failed, Some("mem_cap")));
}

/// 0.47.6: one reading over the cap (a build's short spike, here 120%)
/// doesn't end the job: it runs to its end (the kills on a 12 GB Mac mini
/// at 12.4G of 12.0G were each one 1 s reading). One reading at or above
/// 150% is a runaway: `rss_over_the_cap_kills_the_job` above.
#[tokio::test(flavor = "multi_thread")]
async fn one_rss_reading_over_the_cap_does_not_kill_the_job() {
    struct Spike(std::sync::atomic::AtomicU32);
    impl k2_node::runner::RssSampler for Spike {
        fn group_rss(&self, _pgid: i32) -> Option<u64> {
            let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(if n == 1 { (1 << 30) + (1 << 30) / 5 } else { 1 << 20 })
        }
    }
    let spike = std::sync::Arc::new(Spike(std::sync::atomic::AtomicU32::new(0)));
    let mut fake = Fake::start().await;
    let s2 = spike.clone();
    let _n = start_node(&fake, "e2e-rss-spike", "", move |o| {
        o.rss = s2;
        o.rss_every = Duration::from_millis(100);
    })
    .await;
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let mut p = plan("m2", &["/bin/sleep", "2"]);
    p.limits.mem_bytes = Some(1 << 30);
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "m2").await;
    let s = states_of(&fr, "m2").pop().unwrap();
    assert_eq!((s.state, s.exit.as_ref().and_then(|e| e.code)), (JobState::Done, Some(0)), "{s:?}");
    assert!(spike.0.load(std::sync::atomic::Ordering::SeqCst) >= 5, "the sampler was read through the job");
}

/// git works in the job's own checkout even though the job user doesn't
/// own it (it's the node's mirror worktree; rig4, 2026-10-27): the node
/// lists it as a safe directory in the job's env only. Git's own test knob
/// makes it treat every folder as someone else's, as on a walled node; the
/// same command without the node's entries is refused "dubious ownership".
#[tokio::test(flavor = "multi_thread")]
async fn git_works_in_the_jobs_own_checkout_it_does_not_own() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-gitsafe", "", |_| {}).await;
    let (repo, _first, second) = temp_repo();
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    // The read commands a job runs on its own code (rig9 on 0.46.4, before
    // the fix: `git diff` said "Not a git repository", its wording for a
    // repo refused as dubious ownership) all work; the knob stands in for
    // the job user not owning the node's checkout.
    let script = "export GIT_TEST_ASSUME_DIFFERENT_OWNER=1; \
                  git -C \"$PWD\" rev-parse HEAD; \
                  echo changed > a.txt; \
                  git status --short; \
                  git diff --stat | tail -1; \
                  git log -1 --format=%s; \
                  env -u GIT_CONFIG_COUNT git -C \"$PWD\" rev-parse HEAD 2>&1 || echo REFUSED";
    let mut p = plan("g1", &["/bin/sh", "-c", script]);
    p.src = Some(Src { project_key: "pk-git".into(), remote_url: None, commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    c.until(|f| matches!(f, Frame::Need(_))).await;
    let bundle = bundle_for(&repo, "g1", &second, &n.dir.join("g1.bundle"));
    send_blob(&c, "g1", TransferKind::Bundle, &bundle, 1000);
    let fr = run_to_receipt(&mut c, "g1").await;
    let out = text(&logs_of(&fr, "g1"), LogStream::Out);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.first().copied(), Some(second.as_str()), "git reads the job's checkout: {out}");
    assert_eq!(&lines[1..4], &[" M a.txt", " 1 file changed, 1 insertion(+), 1 deletion(-)", "two"], "status, diff and log work there: {out}");
    assert!(out.contains("dubious ownership") && out.trim_end().ends_with("REFUSED"), "without the node's entries git refuses it (the test knob works): {out}");
    let (state, exit, _) = job_done_exit(&fr, "g1");
    assert_eq!((state, exit), (JobState::Done, Some(0)));
}

/// [`bundle_for`] as the controller builds it since 0.46.12: the job's ref
/// plus the repo's tags that point into its history.
fn bundle_with_tags(repo: &std::path::Path, job: &str, sha: &str, out: &std::path::Path) -> Vec<u8> {
    let r = format!("refs/k2-compute/{job}");
    git_out(repo, &["update-ref", &r, sha]);
    let tags = git_out(repo, &["for-each-ref", "--merged", sha, "--format=%(refname)", "refs/tags"]);
    let mut args = vec!["bundle", "create", out.to_str().unwrap(), r.as_str()];
    args.extend(tags.lines());
    git_out(repo, &args);
    git_out(repo, &["update-ref", "-d", &r]);
    std::fs::read(out).unwrap()
}

/// Tags in a job's checkout (0.46.12): `git describe --tags` works there.
/// From the remote, the tags that point into the history fetched come
/// along (a tag the node has keeps its place, never fails the fetch); from the
/// controller's bundle, the tags it carries (an unpushed local one too).
#[tokio::test(flavor = "multi_thread")]
async fn git_describe_tags_works_in_a_job_checkout() {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, "e2e-tags", "", |_| {}).await;
    let (repo, first, second) = temp_repo();
    git_out(&repo, &["tag", "-a", "v0.9.2", "-m", "release 0.9.2", &first]);
    let mut c = fake.next_conn().await;
    ready(&mut c).await;
    let script = "export GIT_TEST_ASSUME_DIFFERENT_OWNER=1; git describe --tags; git rev-parse 'v0.9.2^{commit}'";

    // From the remote: no Need, the annotated tag came with the history.
    let mut p = plan("t1", &["/bin/sh", "-c", script]);
    p.src = Some(Src { project_key: "pk-tags".into(), remote_url: Some(repo.display().to_string()), commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "t1").await;
    assert!(!fr.iter().any(|f| matches!(f, Frame::Need(_))), "history and tags came from the remote");
    let out = text(&logs_of(&fr, "t1"), LogStream::Out);
    let short = git_out(&repo, &["rev-parse", "--short", &second]);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec![format!("v0.9.2-1-g{short}").as_str(), first.as_str()], "{out}\n{}", text(&logs_of(&fr, "t1"), LogStream::Sys));
    let (state, exit, _) = job_done_exit(&fr, "t1");
    assert_eq!((state, exit), (JobState::Done, Some(0)));

    // The remote gains a commit with a new tag, and moves v0.9.2: the next
    // fetch brings the new tag, and keeps v0.9.2 where the node had it (as
    // any clone does) instead of failing ("would clobber existing tag").
    std::fs::write(repo.join("a.txt"), "three\n").unwrap();
    git_out(&repo, &["commit", "-q", "-am", "three"]);
    let third = git_out(&repo, &["rev-parse", "HEAD"]);
    git_out(&repo, &["tag", "v0.9.3", &third]);
    git_out(&repo, &["tag", "-f", "-a", "v0.9.2", "-m", "release 0.9.2, again", &second]);
    let mut p = plan("t2", &["/bin/sh", "-c", script]);
    p.src = Some(Src { project_key: "pk-tags".into(), remote_url: Some(repo.display().to_string()), commit: third.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = run_to_receipt(&mut c, "t2").await;
    assert!(!fr.iter().any(|f| matches!(f, Frame::Need(_))), "the fetch didn't fail over a moved tag: {}", text(&logs_of(&fr, "t2"), LogStream::Sys));
    let out = text(&logs_of(&fr, "t2"), LogStream::Out);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec!["v0.9.3", first.as_str()], "{out}");

    // An unpushed local tag rides in the controller's bundle (no remote).
    std::fs::write(repo.join("a.txt"), "four\n").unwrap();
    git_out(&repo, &["commit", "-q", "-am", "four"]);
    let fourth = git_out(&repo, &["rev-parse", "HEAD"]);
    git_out(&repo, &["tag", "v1.0.0-local", &fourth]);
    let mut p = plan("t3", &["/bin/sh", "-c", "export GIT_TEST_ASSUME_DIFFERENT_OWNER=1; git describe --tags; git tag --list | sort"]);
    p.src = Some(Src { project_key: "pk-tags-b".into(), remote_url: None, commit: fourth.clone(), dirty: None, slots: 1, cold_slot: false });
    c.send(Frame::Assign(assign(p, 1)));
    let fr = c.until(|f| matches!(f, Frame::Need(_))).await;
    let Frame::Need(need) = fr.last().unwrap() else { unreachable!() };
    assert_eq!(need.kind, TransferKind::Bundle);
    let bundle = bundle_with_tags(&repo, "t3", &fourth, &n.dir.join("t3.bundle"));
    send_blob(&c, "t3", TransferKind::Bundle, &bundle, 1000);
    let fr = run_to_receipt(&mut c, "t3").await;
    let out = text(&logs_of(&fr, "t3"), LogStream::Out);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec!["v1.0.0-local", "v0.9.2", "v0.9.3", "v1.0.0-local"], "{out}\n{}", text(&logs_of(&fr, "t3"), LogStream::Sys));
    let (state, exit, _) = job_done_exit(&fr, "t3");
    assert_eq!((state, exit), (JobState::Done, Some(0)));
}
