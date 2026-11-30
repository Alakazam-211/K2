//! The unprivileged node as courier (prd-k2-node-admin-v1 §5): it passes
//! command bytes to the root executor and results back. It can't approve,
//! widen or forge anything. Read verbs and job housekeeping it answers
//! itself, after checking the same controller signature against its own
//! pin.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k2_node_proto::admin::{self, code, AdminKeys, AdminRefusal, AdminResult, Level, Runs, SignedCommand, UpdatePhase};
use k2_node_proto::frames::{Frame, UpdateChunk, UpdateDrain, UpdateOffer, UpdateState};
use tokio::sync::mpsc;
use serde_json::Value;

use super::exec::{LocalRequest, LocalResponse};
use crate::node::Node;

/// Single-use nonces for node-answered verbs (in memory: these verbs
/// change nothing root-owned; a restart forgetting them is harmless).
#[derive(Default)]
pub struct NodeNonces(Mutex<HashMap<String, i64>>);

impl NodeNonces {
    fn take(&self, nonce: &str, exp: i64, now: i64) -> bool {
        let mut m = self.0.lock().unwrap();
        m.retain(|_, e| *e + admin::CLOCK_SKEW_SECS >= now);
        if m.contains_key(nonce) {
            return false;
        }
        m.insert(nonce.to_string(), exp);
        true
    }
}

/// The level the machine owner set (admin.toml is world-readable).
pub fn local_level(node: &Node) -> Level {
    super::config::read(&node.layout().config.join(super::config::ADMIN_FILE))
        .ok()
        .flatten()
        .map(|c| c.level)
        .unwrap_or(Level::Off)
}

/// Ask the executor (blocking work off the async runtime).
pub async fn ask(node: &Node, req: LocalRequest, payload: Option<Vec<u8>>, timeout: Duration) -> Result<LocalResponse, AdminRefusal> {
    let socket = node.opts.admin_socket.clone();
    tokio::task::spawn_blocking(move || super::server::request(&socket, &req, payload.as_deref(), timeout))
        .await
        .map_err(|e| AdminRefusal::new(code::EXECUTOR_UNREACHABLE, e.to_string()))?
}

fn as_result(r: Result<LocalResponse, AdminRefusal>, cmd_id: &str, digest: &str) -> AdminResult {
    match r {
        Ok(LocalResponse::Result(r)) => r,
        Ok(LocalResponse::Status(_)) => AdminResult::refused(cmd_id, digest, &AdminRefusal::new(code::FAILED, "executor answered status")),
        Ok(LocalResponse::Job(_)) => AdminResult::refused(cmd_id, digest, &AdminRefusal::new(code::FAILED, "executor answered a job op")),
        Err(e) => AdminResult::refused(cmd_id, digest, &e),
    }
}

/// One `admin` frame → one `admin_result`.
pub async fn handle(node: Arc<Node>, cmd: SignedCommand) -> AdminResult {
    let raw = match cmd.to_json() {
        Ok(r) => r,
        Err(e) => return AdminResult::refused("", "", &AdminRefusal::new(code::MALFORMED, e)),
    };
    // Admin is the owner server's alone: its pin signs every command.
    let pin = node.owner().pin.lock().unwrap().clone();
    let spki = match pin.as_ref().map(|p| p.controller_spki()) {
        Some(Ok(s)) => s,
        _ => return AdminResult::refused("", "", &AdminRefusal::new(code::NOT_CONFIGURED, "node has no controller pin")),
    };
    let o = match admin::open(raw.as_bytes(), &spki) {
        Ok(o) => o,
        Err(r) => return AdminResult::refused("", "", &r),
    };
    let (cmd_id, digest) = (o.cmd.cmd_id.clone(), o.digest());
    let Some(spec) = admin::verb(&o.cmd.verb) else {
        return AdminResult::refused(&cmd_id, &digest, &AdminRefusal::new(code::VERB_NOT_ALLOWED, "verb is not on this node's list"));
    };
    if spec.runs == Runs::Executor {
        // Root checks everything again, itself.
        let timeout = Duration::from_secs(if o.cmd.verb == "unit.restart" { 120 } else { 60 });
        return as_result(ask(&node, LocalRequest::Command { cmd }, None, timeout).await, &cmd_id, &digest);
    }
    let pin_fp = pin.map(|p| p.controller_fp).unwrap_or_default();
    let now = node.now();
    if let Err(r) = admin::check_target_and_time(&o.cmd, &node.key.fingerprint(), &pin_fp, now) {
        return AdminResult::refused(&cmd_id, &digest, &r);
    }
    if local_level(&node) < spec.min_level {
        return AdminResult::refused(&cmd_id, &digest, &AdminRefusal::new(code::REMOTE_ADMIN_OFF, format!("{} needs remote admin {}", spec.name, spec.min_level.as_str())));
    }
    if !node.admin_nonces.take(&o.cmd.nonce, o.cmd.exp, now) {
        return AdminResult::refused(&cmd_id, &digest, &AdminRefusal::new(code::REPLAYED, "this command already ran"));
    }
    match node_verb(&node, &o.cmd.verb, &o.cmd.args).await {
        Ok(v) => AdminResult::done(&cmd_id, &digest, v),
        Err(r) => AdminResult::refused(&cmd_id, &digest, &r),
    }
}

/// Verbs the node answers itself (read + job housekeeping).
async fn node_verb(node: &Arc<Node>, verb: &str, args: &Value) -> Result<Value, AdminRefusal> {
    match verb {
        "health" => {
            super::exec::only_keys(args, &["refresh_updates"])?;
            let refresh = args.get("refresh_updates").and_then(|v| v.as_bool()).unwrap_or(false);
            serde_json::to_value(super::health::collect(node, refresh).await).map_err(|e| AdminRefusal::new(code::FAILED, e.to_string()))
        }
        "ps" => {
            super::exec::no_args(args)?;
            let n = node.clone();
            tokio::task::spawn_blocking(move || super::housekeeping::ps(&n)).await.map_err(|e| AdminRefusal::new(code::FAILED, e.to_string()))
        }
        "jobs.kill" => super::housekeeping::kill(node, args),
        "gc" => super::housekeeping::gc(node, args).await,
        "servers.list" => {
            super::exec::no_args(args)?;
            let l = super::servers::node_list(node).map_err(|e| AdminRefusal::new(code::NOT_CONFIGURED, e))?;
            serde_json::to_value(l).map_err(|e| AdminRefusal::new(code::FAILED, e.to_string()))
        }
        "policy.show" => {
            super::exec::no_args(args)?;
            Ok(super::policy::show(node.layout(), &node.facts, &node.session_narrow()))
        }
        // Protocol 9 (C1, V11): hold the owner's node roster and relay it.
        k2_node_proto::lanes::VERB_NODE_ROSTER_SET => node.set_roster(args),
        _ => Err(AdminRefusal::new(code::VERB_NOT_ALLOWED, "verb is not built on this node yet")),
    }
}

/// Offered builds being received, by transfer id. In memory only: the
/// bytes go to the root executor over the local socket, never via a
/// node-writable spool path (§12.2).
#[derive(Default)]
pub struct IncomingUpdates(Mutex<HashMap<String, Incoming>>);

impl IncomingUpdates {
    /// The transfers being received (only ever the owner server's, V52).
    pub fn transfer_ids(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

pub struct Incoming {
    offer: UpdateOffer,
    buf: Vec<u8>,
    next_seq: u32,
}

fn update_state(node: &Node, o: &UpdateOffer, phase: UpdatePhase, code_s: Option<&str>, message: Option<String>) -> Frame {
    update_state_at(node.now(), o, phase, code_s, message)
}

fn update_state_at(at: i64, o: &UpdateOffer, phase: UpdatePhase, code_s: Option<&str>, message: Option<String>) -> Frame {
    Frame::UpdateState(UpdateState {
        transfer_id: Some(o.transfer_id.clone()),
        cmd_id: None,
        phase,
        version: o.version.clone(),
        from: Some(crate::PRODUCT_VERSION.into()),
        code: code_s.map(str::to_string),
        message,
        at,
        steps: Vec::new(),
        drain: None,
    })
}

/// The executor's `draining` answer as the `staged` report's drain and
/// message. An executor older than 0.46.13 says no `until`: it waits at
/// most 30 min.
pub fn drain_report(result: &Value, now: i64) -> (Option<UpdateDrain>, String) {
    let running = result.get("running").and_then(Value::as_u64).unwrap_or(0);
    let Some(until) = result.get("until").and_then(Value::as_i64) else {
        return (None, format!("draining: waiting for {running} running job(s) to finish (up to 30 min)"));
    };
    let jobs_end_by = result.get("jobs_end_by").and_then(Value::as_i64);
    let end = match jobs_end_by {
        Some(e) => format!("the longest ends within {}", about(e - now)),
        None => format!("their end time is unknown; it waits up to {}", about(until - now)),
    };
    let msg = format!("draining for update: waiting for {running} running job(s) to finish ({end}); the update goes ahead after, never cutting them short");
    (Some(UpdateDrain { running: running.min(u32::MAX as u64) as u32, jobs_end_by, until }), msg)
}

/// A rough duration: `45m`, `3h 20m`, `2d 4h`.
fn about(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60;
    match m {
        m if m < 60 => format!("{m}m"),
        m if m < 48 * 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{}d {}h", m / (24 * 60), m % (24 * 60) / 60),
    }
}

/// Send an update report to the server, waiting for room in the outbound
/// queue (0.46.20). These used to go with `try_send`, so a refusal,
/// failure or `staged` report was dropped silently whenever the queue was
/// full, and the server's update stayed `offered` for good. Only a closed
/// session (the server gone) loses one.
async fn report(tx: &mpsc::Sender<Frame>, f: Frame) {
    let _ = tx.send(f).await;
}

/// `update_offer`: start receiving a build for this machine.
pub async fn update_offer(node: &Arc<Node>, tx: &mpsc::Sender<Frame>, o: UpdateOffer) {
    offer_step(&node.admin_updates, node.now(), tx, o).await
}

/// [`update_offer`] on the transfers table and the time.
async fn offer_step(updates: &IncomingUpdates, now: i64, tx: &mpsc::Sender<Frame>, o: UpdateOffer) {
    let refusal = if o.size == 0 || o.size > super::server::MAX_UPDATE_BYTES {
        Some((code::TOO_LARGE, "build size out of range"))
    } else if o.os != crate::sysinfo::os_label() || o.arch != std::env::consts::ARCH {
        Some((code::BAD_BUILD, "build is for another os/arch"))
    } else {
        None
    };
    if let Some((c, m)) = refusal {
        return report(tx, update_state_at(now, &o, UpdatePhase::Refused, Some(c), Some(m.into()))).await;
    }
    let mut m = updates.0.lock().unwrap();
    m.clear(); // one transfer at a time; a new offer replaces a stalled one
    m.insert(o.transfer_id.clone(), Incoming { buf: Vec::with_capacity(o.size as usize), next_seq: 0, offer: o });
}

/// What one chunk did.
enum ChunkStep {
    /// Not the last chunk (or not a transfer we know): nothing to say.
    Wait,
    /// The transfer ended badly: this report, and the transfer is gone.
    Report(Box<Frame>),
    /// The whole build arrived and matches the offer.
    Received(Box<Incoming>),
}

/// One chunk against the transfers table (no I/O; the lock is never held
/// across a send).
fn chunk_step(updates: &IncomingUpdates, now: i64, c: UpdateChunk) -> ChunkStep {
    let mut m = updates.0.lock().unwrap();
    let Some(inc) = m.get_mut(&c.transfer_id) else { return ChunkStep::Wait };
    let fail = |inc: &Incoming, code_s: &str, msg: &str| update_state_at(now, &inc.offer, UpdatePhase::Failed, Some(code_s), Some(msg.into()));
    let data = match k2_node_proto::crypto::unb64(&c.data) {
        Ok(d) if c.seq == inc.next_seq && d.len() <= k2_node_proto::frames::TRANSFER_CHUNK => d,
        _ => {
            let f = fail(inc, code::MALFORMED, "chunk out of order or unreadable");
            m.remove(&c.transfer_id);
            return ChunkStep::Report(Box::new(f));
        }
    };
    inc.buf.extend_from_slice(&data);
    inc.next_seq += 1;
    if inc.buf.len() as u64 > inc.offer.size {
        let f = fail(inc, code::TOO_LARGE, "more bytes than offered");
        m.remove(&c.transfer_id);
        return ChunkStep::Report(Box::new(f));
    }
    if !c.last {
        return ChunkStep::Wait;
    }
    let Some(inc) = m.remove(&c.transfer_id) else { return ChunkStep::Wait };
    drop(m);
    let sha = k2_node_proto::crypto::sha256_hex(&inc.buf);
    if inc.buf.len() as u64 != inc.offer.size || !k2_node_proto::crypto::ct_eq(sha.as_bytes(), inc.offer.sha256.as_bytes()) {
        return ChunkStep::Report(Box::new(fail(&inc, code::BAD_BUILD, "received bytes don't match the offer")));
    }
    ChunkStep::Received(Box::new(inc))
}

/// `update_chunk`: append; on the last one hand the build to the executor.
pub async fn update_chunk(node: &Arc<Node>, tx: &mpsc::Sender<Frame>, c: UpdateChunk) {
    let inc = match chunk_step(&node.admin_updates, node.now(), c) {
        ChunkStep::Wait => return,
        ChunkStep::Report(f) => return report(tx, *f).await,
        ChunkStep::Received(inc) => *inc,
    };
    report(tx, update_state(node, &inc.offer, UpdatePhase::Staged, None, None)).await;
    let (n, t) = (node.clone(), tx.clone());
    tokio::spawn(async move {
        let req = LocalRequest::Update { cmd: inc.offer.cmd.clone(), sig: inc.offer.sig.clone(), size: inc.buf.len() as u64 };
        let r = as_result(ask(&n, req, Some(inc.buf), Duration::from_secs(180)).await, "", "");
        let f = if r.state == "done" && r.result.get("phase").and_then(|p| p.as_str()) == Some("draining") {
            // Running jobs can't outlive this node: the build waits staged
            // until they end (V55); the restart and the health report come after.
            let (drain, msg) = drain_report(&r.result, n.now());
            let mut f = update_state(&n, &inc.offer, UpdatePhase::Staged, None, Some(msg));
            if let Frame::UpdateState(u) = &mut f {
                u.drain = drain;
            }
            f
        } else if r.state == "done" {
            // The executor restarts this node next; this may not get out.
            update_state(&n, &inc.offer, UpdatePhase::Swapped, None, None)
        } else {
            let phase = if r.state == "failed" { UpdatePhase::Failed } else { UpdatePhase::Refused };
            update_state(&n, &inc.offer, phase, r.code.as_deref(), r.message.clone())
        };
        let _ = t.send(f).await;
    });
}

/// While the executor's gate still says `swapped`, ask again this often…
pub const GATE_POLL_SECS: u64 = 2;
/// …for at most this long (the gate is 120 s; C12).
pub const GATE_POLL_MAX_SECS: u64 = 150;

/// After an attach: report how the last self-update ended (healthy or
/// rolled back), from the executor's record, with its steps. The owner
/// attach writes the healthy mark just before this, and the gate checks it
/// once a second, so the record usually still says `swapped`: poll until
/// the gate ends (C12), so `healthy` reaches the controller now and not
/// on a later attach. The controller dedups.
pub async fn report_last_update(node: Arc<Node>, tx: mpsc::Sender<Frame>) {
    let t0 = std::time::Instant::now();
    let v = loop {
        let Ok(LocalResponse::Status(s)) = ask(&node, LocalRequest::Status, None, Duration::from_secs(5)).await else { return };
        let Some(v) = s.last_update else { return };
        if v.get("phase").and_then(|p| p.as_str()) != Some("swapped") || t0.elapsed() >= Duration::from_secs(GATE_POLL_MAX_SECS) {
            break v;
        }
        tokio::time::sleep(Duration::from_secs(GATE_POLL_SECS)).await;
    };
    let Some(f) = last_update_frame(&v) else { return };
    let _ = tx.send(f).await;
}

/// The `update_state` frame for an executor record that ended (`healthy`
/// or `rolled_back`), steps included; `None` for any other phase.
pub fn last_update_frame(v: &serde_json::Value) -> Option<Frame> {
    let phase = match v.get("phase").and_then(|p| p.as_str()) {
        Some("healthy") => UpdatePhase::Healthy,
        Some("rolled_back") => UpdatePhase::RolledBack,
        _ => return None,
    };
    let s_of = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let steps = v.get("steps").cloned().and_then(|s| serde_json::from_value(s).ok()).unwrap_or_default();
    Some(Frame::UpdateState(UpdateState {
        transfer_id: None,
        cmd_id: s_of("cmd_id"),
        phase,
        version: s_of("to").unwrap_or_default(),
        from: s_of("from"),
        code: None,
        message: s_of("reason"),
        at: v.get("at").and_then(|x| x.as_i64()).unwrap_or(0),
        steps,
        drain: None,
    }))
}

#[cfg(test)]
mod report_tests {
    use super::*;
    use k2_node_proto::admin::SignedCommand;

    fn offer(size: u64, os: &str) -> UpdateOffer {
        UpdateOffer {
            transfer_id: "t1".into(),
            version: "9.9.9".into(),
            protocol: 1,
            os: os.into(),
            arch: std::env::consts::ARCH.into(),
            sha256: "0".repeat(64),
            size,
            sig: String::new(),
            cmd: SignedCommand { body_b64: String::new(), sig_c: String::new(), sig_o: None, plan_b64: None },
        }
    }

    /// A frame already in the one-slot queue, so the next send must wait.
    fn full_queue() -> (mpsc::Sender<Frame>, mpsc::Receiver<Frame>, Frame) {
        let (tx, rx) = mpsc::channel(1);
        let filler = update_state_at(1, &offer(1, "x"), UpdatePhase::Staged, None, Some("filler".into()));
        tx.try_send(filler.clone()).expect("the queue has one slot");
        (tx, rx, filler)
    }

    fn phase_and_code(f: &Frame) -> (UpdatePhase, Option<String>) {
        match f {
            Frame::UpdateState(u) => (u.phase, u.code.clone()),
            other => panic!("not an update_state: {other:?}"),
        }
    }

    /// 0.46.20: an early refusal waits for room in a full outbound queue
    /// instead of being dropped (try_send), so the server learns the
    /// update was refused and never shows it `offered` for good.
    #[tokio::test]
    async fn an_early_refusal_waits_for_a_full_queue_and_arrives() {
        for (o, want) in [(offer(0, crate::sysinfo::os_label()), code::TOO_LARGE), (offer(10, "plan9"), code::BAD_BUILD)] {
            let (tx, mut rx, filler) = full_queue();
            let updates = IncomingUpdates::default();
            let mut send = tokio::spawn(async move { offer_step(&updates, 7, &tx, o).await });
            still_waiting(&mut send).await;
            assert_eq!(rx.recv().await, Some(filler));
            let got = rx.recv().await.expect("the refusal arrives after the queue drains");
            assert_eq!(phase_and_code(&got), (UpdatePhase::Refused, Some(want.to_string())));
            send.await.expect("the offer step ends");
        }
    }

    /// The send runs while the queue is still full and is still waiting for
    /// room (a try_send would have dropped the report and ended at once).
    async fn still_waiting(send: &mut tokio::task::JoinHandle<()>) {
        let r = tokio::time::timeout(Duration::from_millis(200), &mut *send).await;
        assert!(r.is_err(), "the report must wait for room in the full queue, not end (dropped): {r:?}");
    }

    /// A chunk that ends the transfer badly reports Failed the same way.
    #[tokio::test]
    async fn a_failed_chunk_waits_for_a_full_queue_and_arrives() {
        let updates = std::sync::Arc::new(IncomingUpdates::default());
        let (tx, mut rx, filler) = full_queue();
        offer_step(&updates, 7, &tx, offer(10, crate::sysinfo::os_label())).await;
        assert_eq!(updates.transfer_ids(), vec!["t1".to_string()], "a good offer is held, nothing sent");
        // seq 5 when 0 is next: out of order.
        let chunk = UpdateChunk { transfer_id: "t1".into(), seq: 5, data: k2_node_proto::crypto::b64(b"abc"), last: false };
        let ChunkStep::Report(f) = chunk_step(&updates, 7, chunk) else { panic!("an out-of-order chunk ends the transfer") };
        assert!(updates.transfer_ids().is_empty(), "the transfer is gone");
        let mut send = tokio::spawn(async move { report(&tx, *f).await });
        still_waiting(&mut send).await;
        assert_eq!(rx.recv().await, Some(filler));
        let got = rx.recv().await.expect("the failure arrives after the queue drains");
        assert_eq!(phase_and_code(&got), (UpdatePhase::Failed, Some(code::MALFORMED.to_string())));
        send.await.expect("the report ends");
    }
}

#[cfg(test)]
mod last_update_tests {
    use super::*;
    use serde_json::json;

    /// The `staged` report of a drain says how many jobs run and when the
    /// longest ends; an older executor's answer (no `until`) keeps the old
    /// words and sends no drain.
    #[test]
    fn a_drain_report_says_when_the_longest_job_ends() {
        let now = 1_000_000;
        let (d, msg) = drain_report(&json!({"phase": "draining", "running": 2, "jobs_end_by": now + 4 * 3600, "until": now + 4 * 3600 + 900}), now);
        assert_eq!(d, Some(UpdateDrain { running: 2, jobs_end_by: Some(now + 4 * 3600), until: now + 4 * 3600 + 900 }));
        assert!(msg.contains("2 running job(s)") && msg.contains("the longest ends within 4h 0m") && !msg.contains("30 min"), "{msg}");
        let (d, msg) = drain_report(&json!({"phase": "draining", "running": 1, "until": now + 3 * 86400}), now);
        assert_eq!(d.map(|d| (d.jobs_end_by, d.until)), Some((None, now + 3 * 86400)));
        assert!(msg.contains("their end time is unknown; it waits up to 3d 0h"), "{msg}");
        let (d, msg) = drain_report(&json!({"phase": "draining", "running": 3, "max_secs": 1800}), now);
        assert_eq!(d, None);
        assert_eq!(msg, "draining: waiting for 3 running job(s) to finish (up to 30 min)");
    }

    #[test]
    fn an_ended_gate_reports_its_steps_and_a_running_one_nothing() {
        let rec = json!({"phase": "healthy", "from": "0.46.4", "to": "0.46.5", "at": 7, "cmd_id": "c1",
            "steps": [{"step": "received", "ok": true, "at": 1}, {"step": "healthy", "ok": true, "at": 7}]});
        let Some(Frame::UpdateState(u)) = last_update_frame(&rec) else { panic!("no frame for a healthy record") };
        assert_eq!((u.phase, u.version.as_str(), u.cmd_id.as_deref()), (UpdatePhase::Healthy, "0.46.5", Some("c1")));
        assert_eq!(u.steps.iter().map(|s| s.step.as_str()).collect::<Vec<_>>(), vec!["received", "healthy"]);
        let old = json!({"phase": "rolled_back", "from": "0.46.3", "to": "0.46.2", "at": 9, "reason": "health_gate"});
        let Some(Frame::UpdateState(u)) = last_update_frame(&old) else { panic!("no frame for a rolled-back record") };
        assert!(u.steps.is_empty(), "a 0.46.3 executor's record has no steps");
        assert!(serde_json::to_value(&u).unwrap().get("steps").is_none(), "empty steps stay off the wire");
        assert!(last_update_frame(&json!({"phase": "swapped"})).is_none());
    }
}

/// `admin_keys` → the executor.
pub async fn keys(node: Arc<Node>, k: AdminKeys) -> AdminResult {
    as_result(ask(&node, LocalRequest::Keys { keys: k }, None, Duration::from_secs(30)).await, "admin_keys", "")
}
