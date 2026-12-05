//! Pool microVM jobs, node side (prd-compute-pool-v1 S2, the runner step).
//!
//! A pool job's plan carries `Plan.vm` (k2-node-proto `vmjob`, protocol 12):
//! the pool home's signed grant. The node turns it into root's
//! [`JobOp::VmStart`] and later asks root for the VM's state, its stop and
//! its release. Root checks the grant (signature, host, expiry, image, one
//! use); the node checks only what it must to keep its own books.
//!
//! The Steward's gate: the node stops or releases a VM only for a key from
//! its own start record for that server's job, and refuses anything else
//! before it opens root's socket. So [`VmRunner`] keeps one record per
//! (server slot, job id), written before the start goes to root, and every
//! later op is built from that record alone: callers name the server and
//! the job, never a key, an account or a workspace.
//!
//! Records live in memory. A VM the node loses track of (a node restart)
//! is root's to clean up: root's own recovery releases leases with no
//! live job.
//!
//! A plan with `vm` reaches this runner only through the run path
//! (`node::vmexec`), and only when the node offered `microvm` to its
//! server ([`Node::microvm_offered`]); every other plan with `vm` is
//! refused at the assign.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use k2_node_proto::share::Slot;
use k2_node_proto::vmjob::VmBlock;

use super::tenant::Tenant;
use super::Node;
use crate::admin::jobs::{JobAnswer, JobOp};
use crate::admin::vm::{valid_fresh_key, VmStart};
use crate::admin::vmgrant::JobGrant;
use crate::admin::vmops::{VmRelease, VmStartOp, VmStarted};

/// Refusal codes (node side, before root's socket).
pub mod codes {
    /// No start record for this server's job: nothing to stop, release or
    /// ask about.
    pub const VM_NO_RECORD: &str = "vm_no_record";
    /// This server's job already has a VM on record (another generation
    /// not yet released, or a repeat).
    pub const VM_BUSY: &str = "vm_busy";
    /// The grant's key is on record for another job.
    pub const VM_KEY_TAKEN: &str = "vm_key_taken";
    /// The grant isn't one JSON grant with a fresh key.
    pub const VM_GRANT_BAD: &str = "vm_grant_bad";
}

/// A refusal: a code and a detail for the job's log.
pub type Refusal = (&'static str, String);

/// One VM the node asked root to start: what every later op for it is
/// built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmRecord {
    pub generation: u32,
    /// The grant's key: root's unit, jail and lease name.
    pub key: String,
    /// The grant's account and workspace cache key: root refuses a stop or
    /// release that names others (`vm_not_yours`).
    pub account: String,
    pub ws_key: String,
}

/// The node's start records, by (server slot, job id).
#[derive(Debug, Default)]
pub struct VmRunner {
    recs: Mutex<HashMap<(Slot, String), VmRecord>>,
}

/// Parse the grant text strictly (root's own type, unknown fields refused).
pub fn parse_grant(block: &VmBlock) -> Result<JobGrant, Refusal> {
    block.check().map_err(|c| (c, "the plan's vm block isn't one JSON object of 1 to 8 KiB".to_string()))?;
    let g: JobGrant = serde_json::from_str(&block.grant).map_err(|e| (codes::VM_GRANT_BAD, format!("the plan's grant doesn't parse: {e}")))?;
    if !valid_fresh_key(&g.key) {
        return Err((codes::VM_GRANT_BAD, "the grant's key isn't a fresh pool key (32 hex, -g, a generation)".into()));
    }
    Ok(g)
}

/// Root's ask, from the grant's own fields: root refuses any ask that
/// doesn't match the grant (`grant_mismatch`), so there is nothing to
/// choose here.
pub fn start_from(g: &JobGrant, secrets: bool) -> VmStart {
    VmStart {
        key: g.key.clone(),
        size: g.size,
        image: g.image.clone(),
        network: g.network,
        account: g.account.clone(),
        ws_key: g.ws_key.clone(),
        caches: g.caches.clone(),
        max_secs: g.max_secs,
        secrets,
    }
}

impl VmRunner {
    /// Record this server's job's VM and build root's start op. The record
    /// is written first, so a start whose answer is lost can still be
    /// stopped and released.
    pub fn prepare(&self, slot: Slot, job_id: &str, generation: u32, block: &VmBlock, secrets: bool) -> Result<VmStartOp, Refusal> {
        let grant = parse_grant(block)?;
        let mut recs = self.recs.lock().unwrap();
        if let Some(r) = recs.get(&(slot, job_id.to_string())) {
            return Err((codes::VM_BUSY, format!("job {job_id} already has VM {} (generation {}) on record", r.key, r.generation)));
        }
        if recs.values().any(|r| r.key == grant.key) {
            return Err((codes::VM_KEY_TAKEN, "the grant's key is on record for another job".into()));
        }
        let start = start_from(&grant, secrets);
        recs.insert(
            (slot, job_id.to_string()),
            VmRecord { generation, key: grant.key.clone(), account: grant.account.clone(), ws_key: grant.ws_key.clone() },
        );
        Ok(VmStartOp { start, grant })
    }

    /// This server's job's record.
    pub fn record(&self, slot: Slot, job_id: &str) -> Result<VmRecord, Refusal> {
        self.recs
            .lock()
            .unwrap()
            .get(&(slot, job_id.to_string()))
            .cloned()
            .ok_or_else(|| (codes::VM_NO_RECORD, format!("no VM on record for job {job_id} of this server")))
    }

    pub fn status_op(&self, slot: Slot, job_id: &str) -> Result<JobOp, Refusal> {
        let r = self.record(slot, job_id)?;
        Ok(JobOp::VmStatus { key: r.key })
    }

    pub fn stop_op(&self, slot: Slot, job_id: &str) -> Result<JobOp, Refusal> {
        let r = self.record(slot, job_id)?;
        Ok(JobOp::VmStop { key: r.key, account: r.account, ws_key: r.ws_key })
    }

    pub fn release_op(&self, slot: Slot, job_id: &str) -> Result<JobOp, Refusal> {
        let r = self.record(slot, job_id)?;
        Ok(JobOp::VmRelease { key: r.key, account: r.account, ws_key: r.ws_key })
    }

    /// Drop the record once root said the VM is released. Only the record
    /// with that key: a newer start for the job stays.
    pub fn forget(&self, slot: Slot, job_id: &str, key: &str) {
        let mut recs = self.recs.lock().unwrap();
        if recs.get(&(slot, job_id.to_string())).is_some_and(|r| r.key == key) {
            recs.remove(&(slot, job_id.to_string()));
        }
    }

    pub fn len(&self) -> usize {
        self.recs.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// How long root may take to answer a VM op (a start copies drives).
const START_TIMEOUT: Duration = Duration::from_secs(300);
const OP_TIMEOUT: Duration = Duration::from_secs(30);

fn root_err(e: String) -> Refusal {
    ("vm_root", e)
}

fn unexpected(a: JobAnswer) -> Refusal {
    match a {
        JobAnswer::Refused(r) => ("vm_root", format!("{}: {}", r.code, r.message)),
        other => ("vm_root", format!("root answered {other:?}")),
    }
}

impl Node {
    /// Does this node offer `microvm` to `t`? Only when all hold: Linux,
    /// the job-user wall, root's last `Ready` said the microVM wall is
    /// ready ([`Node::exec_microvm`], from root alone), and `t` speaks
    /// protocol 12. Otherwise every plan with `vm` is refused at the
    /// assign. The run path asks Ready again at the start, so an offer
    /// gone stale since the last probe still fails closed.
    pub(crate) fn microvm_offered(&self, t: &Tenant) -> bool {
        cfg!(target_os = "linux")
            && matches!(self.wall, crate::wall::Wall::JobUser { .. })
            && self.exec_microvm.load(std::sync::atomic::Ordering::SeqCst)
            && t.speaks_vm()
    }

    /// Start `t`'s job's VM. `fds`: the channel to the VM's frame worker.
    pub async fn vm_start(&self, t: &Tenant, job_id: &str, generation: u32, block: &VmBlock, secrets: bool, fds: Vec<std::os::fd::OwnedFd>) -> Result<VmStarted, Refusal> {
        let op = self.vm.prepare(t.slot, job_id, generation, block, secrets)?;
        match self.job_op(JobOp::VmStart(op), fds, START_TIMEOUT).await.map_err(root_err)? {
            JobAnswer::VmStarted(s) => Ok(s),
            other => Err(unexpected(other)),
        }
    }

    /// The VM's unit state, for `t`'s job only.
    pub async fn vm_status(&self, t: &Tenant, job_id: &str) -> Result<crate::admin::jobs::UnitStatus, Refusal> {
        let op = self.vm.status_op(t.slot, job_id)?;
        match self.job_op(op, vec![], OP_TIMEOUT).await.map_err(root_err)? {
            JobAnswer::Status(s) => Ok(s),
            other => Err(unexpected(other)),
        }
    }

    /// Stop `t`'s job's VM (root returns at once).
    pub async fn vm_stop(&self, t: &Tenant, job_id: &str) -> Result<(), Refusal> {
        let op = self.vm.stop_op(t.slot, job_id)?;
        match self.job_op(op, vec![], OP_TIMEOUT).await.map_err(root_err)? {
            JobAnswer::Done { .. } => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Release `t`'s job's VM; once root says released, the record goes.
    pub async fn vm_release(&self, t: &Tenant, job_id: &str) -> Result<VmRelease, Refusal> {
        let op = self.vm.release_op(t.slot, job_id)?;
        let JobOp::VmRelease { key, .. } = &op else { unreachable!("release_op builds VmRelease") };
        let key = key.clone();
        match self.job_op(op, vec![], OP_TIMEOUT).await.map_err(root_err)? {
            JobAnswer::VmRelease(r) => {
                if matches!(r, VmRelease::Released { .. }) {
                    self.vm.forget(t.slot, job_id, &key);
                }
                Ok(r)
            }
            other => Err(unexpected(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::exec::{LocalRequest, LocalResponse};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const K1: &str = "0123456789abcdef0123456789abcdef-g1";
    const K2: &str = "fedcba9876543210fedcba9876543210-g1";

    fn grant(key: &str, account: &str) -> String {
        serde_json::json!({
            "key": key, "host": "pool-host-1", "account": account, "ws_key": "ws1",
            "caches": ["cargo"], "size": "m", "image": "2026.12.05-1", "network": "none",
            "max_secs": 600, "issued_at": 1_000, "expires_at": 1_300, "kid": "k1", "sig": "c2ln",
        })
        .to_string()
    }

    fn block(key: &str, account: &str) -> VmBlock {
        VmBlock { grant: grant(key, account) }
    }

    #[test]
    fn the_start_is_the_grant_s_own_fields_and_is_recorded_first() {
        let r = VmRunner::default();
        let op = r.prepare(0, "job1", 1, &block(K1, "acct-a"), true).unwrap();
        assert_eq!(op.start.key, K1);
        assert_eq!(op.start.account, "acct-a");
        assert_eq!(op.start.ws_key, "ws1");
        assert_eq!(op.start.caches, vec!["cargo".to_string()]);
        assert_eq!(op.start.image, "2026.12.05-1");
        assert_eq!(op.start.max_secs, 600);
        assert!(op.start.secrets);
        assert_eq!(op.grant.sig, "c2ln", "the grant goes to root as signed");
        assert_eq!(r.record(0, "job1").unwrap(), VmRecord { generation: 1, key: K1.into(), account: "acct-a".into(), ws_key: "ws1".into() });
    }

    #[test]
    fn a_bad_grant_is_refused_and_records_nothing() {
        let r = VmRunner::default();
        for (b, code) in [
            (VmBlock { grant: "[]".into() }, k2_node_proto::vmjob::codes::VM_BAD),
            (VmBlock { grant: "{\"key\":\"x\"}".into() }, codes::VM_GRANT_BAD),
            (VmBlock { grant: grant("job1-g1", "a") }, codes::VM_GRANT_BAD),
            (VmBlock { grant: grant(K1, "a").replace("\"kid\"", "\"extra\":1,\"kid\"") }, codes::VM_GRANT_BAD),
        ] {
            assert_eq!(r.prepare(0, "job1", 1, &b, false).unwrap_err().0, code, "{}", b.grant);
        }
        assert!(r.is_empty());
    }

    #[test]
    fn one_vm_per_job_and_one_job_per_key() {
        let r = VmRunner::default();
        r.prepare(0, "job1", 1, &block(K1, "a"), false).unwrap();
        assert_eq!(r.prepare(0, "job1", 2, &block(K2, "a"), false).unwrap_err().0, codes::VM_BUSY, "generation 2 waits for 1's release");
        assert_eq!(r.prepare(0, "job2", 1, &block(K1, "a"), false).unwrap_err().0, codes::VM_KEY_TAKEN);
        assert_eq!(r.prepare(1, "job9", 1, &block(K1, "a"), false).unwrap_err().0, codes::VM_KEY_TAKEN, "not even another server");
        // The same job id from another server is another job.
        r.prepare(1, "job1", 1, &block(K2, "b"), false).unwrap();
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn ops_come_only_from_the_server_s_own_record() {
        let r = VmRunner::default();
        r.prepare(0, "job1", 1, &block(K1, "acct-a"), false).unwrap();
        assert_eq!(r.stop_op(0, "job1").unwrap(), JobOp::VmStop { key: K1.into(), account: "acct-a".into(), ws_key: "ws1".into() });
        assert_eq!(r.release_op(0, "job1").unwrap(), JobOp::VmRelease { key: K1.into(), account: "acct-a".into(), ws_key: "ws1".into() });
        assert_eq!(r.status_op(0, "job1").unwrap(), JobOp::VmStatus { key: K1.into() });
        for (slot, job) in [(1, "job1"), (0, "job2"), (0, K1)] {
            assert_eq!(r.stop_op(slot, job).unwrap_err().0, codes::VM_NO_RECORD, "{slot} {job}");
            assert_eq!(r.release_op(slot, job).unwrap_err().0, codes::VM_NO_RECORD);
            assert_eq!(r.status_op(slot, job).unwrap_err().0, codes::VM_NO_RECORD);
        }
    }

    #[test]
    fn forget_takes_only_the_released_key() {
        let r = VmRunner::default();
        r.prepare(0, "job1", 1, &block(K1, "a"), false).unwrap();
        r.forget(0, "job1", K2);
        r.forget(1, "job1", K1);
        assert_eq!(r.len(), 1, "another key or server forgets nothing");
        r.forget(0, "job1", K1);
        assert!(r.is_empty());
        r.prepare(0, "job1", 2, &block(K2, "a"), false).unwrap();
    }

    /// A root that counts every request and answers VM ops as root would.
    fn executor(sock: std::path::PathBuf, seen: Arc<Mutex<Vec<JobOp>>>, calls: Arc<AtomicUsize>) {
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || loop {
            let Ok((mut s, _)) = l.accept() else { break };
            let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
            let answer = match serde_json::from_slice::<LocalRequest>(&h) {
                Ok(LocalRequest::Job { job }) => {
                    let a = match &job {
                        JobOp::VmStatus { .. } => Some(JobAnswer::Status(Default::default())),
                        JobOp::VmStop { .. } => Some(JobAnswer::Done { detail: serde_json::json!({}) }),
                        JobOp::VmRelease { .. } => Some(JobAnswer::VmRelease(VmRelease::Released { notes: vec![] })),
                        _ => None,
                    };
                    if a.is_some() {
                        calls.fetch_add(1, Ordering::SeqCst);
                        seen.lock().unwrap().push(job);
                    }
                    a
                }
                _ => None,
            }
            .unwrap_or_else(|| JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "the test executor answers VM ops only")));
            let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
        });
    }

    async fn open(home: &std::path::Path, sock: &std::path::Path) -> Arc<Node> {
        let layout = crate::paths::Layout::new(home.join("home"), home.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(crate::wall::Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = Some(true);
        o.admin_socket = sock.to_path_buf();
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        Node::open(o).await.unwrap()
    }

    /// The Steward's gate: stop, release and status for a job this server
    /// has no record of are refused before root's socket is opened; for
    /// its own job they reach root with the record's key, account and
    /// workspace, and a release forgets the record.
    #[tokio::test]
    async fn stop_and_release_reach_root_only_for_the_server_s_own_record() {
        let d = crate::util::temp_dir("vmrun-gate");
        let sock = crate::admin::server::short_sock(&d);
        let (seen, calls) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)));
        executor(sock.clone(), seen.clone(), calls.clone());
        let n = open(&d, &sock).await;
        let t = n.owner();
        let before = calls.load(Ordering::SeqCst);

        // Nothing on record: refused here, root never asked.
        assert_eq!(n.vm_stop(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        assert_eq!(n.vm_release(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        assert_eq!(n.vm_status(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        // Another server's record: still refused for this one.
        n.vm.prepare(3, "job1", 1, &block(K2, "acct-b"), false).unwrap();
        assert_eq!(n.vm_stop(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        assert_eq!(n.vm_release(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        assert_eq!(calls.load(Ordering::SeqCst), before, "no refused op reached root");

        // This server's own job: root gets the record's key and binding.
        n.vm.prepare(t.slot, "job1", 1, &block(K1, "acct-a"), false).unwrap();
        n.vm_status(&t, "job1").await.unwrap();
        n.vm_stop(&t, "job1").await.unwrap();
        assert!(matches!(n.vm_release(&t, "job1").await.unwrap(), VmRelease::Released { .. }));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                JobOp::VmStatus { key: K1.into() },
                JobOp::VmStop { key: K1.into(), account: "acct-a".into(), ws_key: "ws1".into() },
                JobOp::VmRelease { key: K1.into(), account: "acct-a".into(), ws_key: "ws1".into() },
            ]
        );
        // Released: the record is gone, and so is the right to stop it.
        assert_eq!(n.vm_stop(&t, "job1").await.unwrap_err().0, codes::VM_NO_RECORD);
        assert_eq!(calls.load(Ordering::SeqCst), before + 3);
        assert!(n.vm.record(3, "job1").is_ok(), "the other server's record is untouched");
    }

    /// A plan with `vm` is refused at the assign, before any row or folder,
    /// even from a protocol-12 server, when the node didn't offer `microvm`
    /// (here root never said its wall is ready): it can't run as an
    /// ordinary job.
    #[tokio::test]
    async fn a_plan_with_vm_is_refused_at_the_assign_and_leaves_no_row() {
        let d = crate::util::temp_dir("vmrun-assign");
        let sock = crate::admin::server::short_sock(&d);
        let calls = Arc::new(AtomicUsize::new(0));
        executor(sock.clone(), Arc::default(), calls.clone());
        let n = open(&d, &sock).await;
        let t = n.owner();
        t.protocol.store(k2_node_proto::frames::PROTOCOL, Ordering::SeqCst);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        t.hub.attach(tx);
        let mut a = crate::ledger::tests::assign("pooljob", 1);
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
        a.plan.node_id = t.node_id();
        a.plan.vm = Some(block(K1, "acct-a"));
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert!(a.consistent(), "only the vm block is unwelcome");
        assert_eq!(n.on_assign(&t, a), None);
        assert!(t.ledger.lock().unwrap().get("pooljob", 1).unwrap().is_none(), "no row");
        // The job's state frame (the hub may carry other frames first).
        let f = loop {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("a state frame").unwrap();
            if matches!(&f, k2_node_proto::frames::Frame::State(_)) {
                break f;
            }
        };
        assert!(
            matches!(&f, k2_node_proto::frames::Frame::State(s) if s.state == k2_node_proto::frames::JobState::Failed && s.reason.as_deref() == Some(k2_node_proto::vmjob::codes::VM_NOT_OFFERED)),
            "{f:?}"
        );
        assert!(!t.paths.job_dir("pooljob", 1).exists(), "no job folder");
        assert!(n.vm.is_empty(), "no start record");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "root never asked");
    }

    /// A root that never said its microVM wall is ready: no server is
    /// offered `microvm` (the conditions: `vmexec`'s offer tests).
    #[tokio::test]
    async fn no_server_is_offered_microvm_without_root_s_ready() {
        let d = crate::util::temp_dir("vmrun-offer");
        let sock = crate::admin::server::short_sock(&d);
        executor(sock.clone(), Arc::default(), Arc::default());
        let n = open(&d, &sock).await;
        let t = n.owner();
        t.protocol.store(k2_node_proto::frames::PROTOCOL, Ordering::SeqCst);
        assert!(!n.microvm_offered(&t));
        assert!(!n.session_features(&t).iter().any(|f| f == k2_node_proto::vmjob::FEATURE_MICROVM));
    }
}
