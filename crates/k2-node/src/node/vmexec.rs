//! A pool microVM job's run, node side (prd-compute-pool-v1 S2, runner
//! step 3b): from an assigned plan carrying `Plan.vm` to its end.
//!
//! 1. The first cut's refusals ([`vm_plan_refusal`]): what a VM job can't
//!    ask for yet fails at once, each with its own code.
//! 2. Root's Ready again, now ([`Node::vm_ready`]): the microvm wall ready
//!    and the grant's network offered. Fail closed: anything else is
//!    `vm_not_ready`.
//! 3. The source: synced as for any job, then packed as a tar of the
//!    checkout (no link followed, capped at the job's disk limit).
//! 4. The VM: a socketpair, root's `VmStart` with the near end (the start
//!    record is written first, module `vmrun`), the guest session on the
//!    far end (module `vmguest`), bounded by the job's deadline and
//!    interrupted by a stop.
//! 5. The end: a stop or timeout sends `Cancel` and root's `VmStop`; every
//!    end asks root's `VmRelease` until it says released (or leaves it to
//!    root's sweep); `finish_job` reports it like any job.
//!
//! The guest's output reaches the job's journal through [`StoredSink`],
//! which counts what it stores, record headers included, against the
//! job's log cap (the Steward, 3a review). Guest text shown in the node's
//! own lines or the job's failure detail is stripped of control
//! characters ([`clean`]).
//!
//! Reached only through an offer (step 3c, [`Node::microvm_offered`]):
//! `may_run` refuses every plan with `vm` at the assign from a server the
//! node didn't offer `microvm` to.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k5_guest_proto::{Stats, Untrusted, STDERR, STDOUT};
use k2_node_proto::frames::{Assign, ExitInfo, JobState, LogStream, Plan, MAX_LOG_CHUNK};
use tokio::sync::watch;

use super::vmguest::{self, End, Sink};
use super::vmrun::{self, Refusal};
use super::{Node, StopReason, Tenant};
use crate::admin::jobs::{JobAnswer, JobOp};
use crate::admin::vm::VmNetwork;
use crate::admin::vmops::VmRelease;
use crate::journal::{JournalWriter, RECORD_HEADER};
use crate::runner::JobDirs;
use crate::wall::Wall;

/// Refusal and end codes.
pub mod codes {
    pub const VM_NOT_READY: &str = crate::admin::vmops::VM_NOT_READY;
    pub const VM_SECRETS_UNSUPPORTED: &str = super::vmguest::codes::VM_SECRETS_UNSUPPORTED;
    pub const VM_ARTIFACTS_UNSUPPORTED: &str = "vm_artifacts_unsupported";
    pub const VM_WITH_UNSUPPORTED: &str = "vm_with_unsupported";
    pub const VM_GENS_UNSUPPORTED: &str = "vm_gens_unsupported";
    /// Anything else the first cut doesn't run in a VM (the detail names
    /// it): git access, packages, GPUs, toolchain needs, receipts,
    /// provenance, user namespaces, a job cache, a layout path.
    pub const VM_PLAN_UNSUPPORTED: &str = "vm_plan_unsupported";
    pub const VM_SOURCE: &str = "vm_source";
    pub const VM_GUEST_FAIL: &str = "vm_guest_fail";
    pub const VM_GUEST_PROTOCOL: &str = "vm_guest_protocol";
    pub const VM_GUEST_IO: &str = "vm_guest_io";
}

// ── 1. What the first cut refuses ─────────────────────────────────────

/// What a VM job may not ask for yet (K2 m_TxiKb9cwQp): each refuses with
/// its own code, so nothing quietly runs with less than it asked.
pub fn vm_plan_refusal(p: &Plan) -> Option<Refusal> {
    if !p.secret_env.is_empty() {
        return Some((codes::VM_SECRETS_UNSUPPORTED, "secret env isn't offered for pool microVM jobs yet".into()));
    }
    if !p.artifacts.is_empty() {
        return Some((codes::VM_ARTIFACTS_UNSUPPORTED, "output files aren't offered for pool microVM jobs yet".into()));
    }
    if !p.with.is_empty() {
        return Some((codes::VM_WITH_UNSUPPORTED, "--with sibling repos aren't offered for pool microVM jobs yet".into()));
    }
    if p.cache_commit.is_some() || p.cache_ref.is_some() || !p.setup.is_empty() {
        return Some((codes::VM_GENS_UNSUPPORTED, "cache generations aren't offered for pool microVM jobs yet".into()));
    }
    let other = [
        (!p.git_access.is_empty(), "git access"),
        (!p.packages.is_empty(), "system packages"),
        (p.gpu.is_some() || p.gpu_mem.is_some(), "a GPU"),
        (!p.needs.is_empty(), "toolchain needs (the image brings its own)"),
        (p.receipt_v.is_some(), "a signed receipt"),
        (p.provenance.is_some(), "a build statement"),
        (p.userns, "user namespaces"),
        (p.cache.is_some(), "a job cache (a VM's caches come from its grant)"),
        (p.src_path.is_some(), "a workspace layout path"),
    ];
    other
        .into_iter()
        .find(|(asked, _)| *asked)
        .map(|(_, what)| (codes::VM_PLAN_UNSUPPORTED, format!("{what} isn't offered for pool microVM jobs yet")))
}

// ── 2. Guest text and the job's journal ───────────────────────────────

/// Guest text for the node's own lines and a job's failure detail: no
/// control characters (no terminal escapes, no forged lines), at most
/// `max` characters.
pub fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Output bytes buffered before a write (a line end writes sooner).
const FLUSH_BYTES: usize = 64 * 1024;

/// What `n` bytes of output store in the journal, record headers
/// included.
fn stored_cost(n: usize) -> u64 {
    (n + RECORD_HEADER * n.div_ceil(MAX_LOG_CHUNK)) as u64
}

/// The guest's output into the job's journal. It counts what it STORES,
/// each record's header included, against the job's log cap, and merges
/// same-stream output into larger records, so neither a flood of tiny
/// frames nor alternating streams can grow the stored log past the cap.
pub struct StoredSink {
    pub journal: JournalWriter,
    cap: u64,
    stored: u64,
    dropped: u64,
    pend: Vec<u8>,
    pend_stream: u8,
    notify: Box<dyn Fn() + Send>,
    /// The guest's last stats: its own report, shown once at the end.
    pub last_stats: Option<Untrusted<Stats>>,
}

impl StoredSink {
    pub fn new(journal: JournalWriter, cap: u64, notify: Box<dyn Fn() + Send>) -> Self {
        StoredSink { journal, cap, stored: 0, dropped: 0, pend: Vec::new(), pend_stream: STDOUT, notify, last_stats: None }
    }

    fn sys(&mut self, msg: &str) {
        let _ = self.journal.append(LogStream::Sys, format!("[k2-node] {msg}\n").as_bytes());
    }

    fn flush(&mut self) {
        if self.pend.is_empty() {
            return;
        }
        let room = self.cap.saturating_sub(self.stored);
        let n = self.pend.len();
        let mut keep = n.min(room as usize);
        while keep > 0 && stored_cost(keep) > room {
            keep -= 1;
        }
        if keep > 0 {
            let stream = if self.pend_stream == STDERR { LogStream::Err } else { LogStream::Out };
            let _ = self.journal.append(stream, &self.pend[..keep]);
            self.stored += stored_cost(keep);
        }
        self.dropped += (n - keep) as u64;
        self.pend.clear();
        (self.notify)();
    }

    /// Write what's buffered, and the truncation line if anything was
    /// dropped. The journal, for `finish_job`.
    pub fn finish(mut self) -> JournalWriter {
        self.flush();
        if self.dropped > 0 {
            let (cap, dropped) = (self.cap, self.dropped);
            self.sys(&format!("the guest's output stopped at the job's log cap ({cap} bytes stored, record headers included); {dropped} bytes dropped"));
        }
        if let Some(s) = self.last_stats.take() {
            let c = s.guest_claims();
            let f = |v: Option<u64>| v.map(|x| x.to_string()).unwrap_or_else(|| "-".into());
            self.sys(&format!("the guest's own report (not used for billing or limits): cpu_ms {}, peak_rss_bytes {}, disk_used_bytes {}", f(c.cpu_ms), f(c.peak_rss_bytes), f(c.disk_used_bytes)));
        }
        (self.notify)();
        self.journal
    }
}

impl Sink for StoredSink {
    fn ready(&mut self, guest_version: &str) {
        let v = clean(guest_version, 64);
        self.sys(&format!("the guest is ready (k5-guest {v})"));
        (self.notify)();
    }

    fn out(&mut self, stream: u8, bytes: &[u8]) {
        if stream != self.pend_stream {
            self.flush();
            self.pend_stream = stream;
        }
        self.pend.extend_from_slice(bytes);
        if self.pend.len() >= FLUSH_BYTES || matches!(bytes.last(), Some(b'\n' | b'\r')) {
            self.flush();
        }
    }

    fn stats(&mut self, stats: &Untrusted<Stats>) {
        self.last_stats = Some(stats.clone());
    }
}

// ── 3. The source ─────────────────────────────────────────────────────

/// Pack `src` (the job's checkout) into a tar at `out`: no link followed
/// (a link goes in as a link; the guest unpacks with its own path checks),
/// at most `max` bytes. `None` packs an empty tree.
pub fn tar_tree(src: Option<&Path>, out: &Path, max: u64) -> Result<u64, String> {
    struct Capped {
        f: std::fs::File,
        n: u64,
        max: u64,
    }
    impl Write for Capped {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.n + b.len() as u64 > self.max {
                return Err(std::io::Error::other(format!("the source is over the job's disk limit ({} bytes)", self.max)));
            }
            let n = self.f.write(b)?;
            self.n += n as u64;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.f.flush()
        }
    }
    let f = std::fs::File::create(out).map_err(|e| format!("create {}: {e}", out.display()))?;
    let mut b = tar::Builder::new(Capped { f, n: 0, max });
    b.follow_symlinks(false);
    b.mode(tar::HeaderMode::Deterministic);
    if let Some(src) = src {
        b.append_dir_all(".", src).map_err(|e| format!("pack the source: {e}"))?;
    }
    let mut c = b.into_inner().map_err(|e| format!("pack the source: {e}"))?;
    c.flush().map_err(|e| format!("pack the source: {e}"))?;
    Ok(c.n)
}

// ── 4. The run ────────────────────────────────────────────────────────

/// How long a cancel frame may take to go out.
const CANCEL_SEND: Duration = Duration::from_secs(5);
/// How many times the end asks root's `VmRelease` (every `unit_poll`)
/// before it leaves the VM to root's sweep.
const RELEASE_TRIES: u32 = 200;

/// How a session ended, as a job's end: state, reason, detail, exit.
pub fn end_outcome(end: Result<End, Refusal>, stop: Option<&StopReason>) -> (JobState, Option<String>, Option<String>, Option<ExitInfo>) {
    let stopped = || match stop {
        Some(s) => (s.state, Some(s.reason.clone()), None, None),
        None => (JobState::Cancelled, Some("cancelled".into()), None, None),
    };
    match end {
        Err((c, _)) if c == vmguest::codes::VM_GUEST_TIMEOUT => (JobState::Timeout, Some("timeout".into()), None, None),
        Err((c, _)) if c == vmguest::codes::VM_CANCELLED => stopped(),
        Err((c, why)) => (JobState::Failed, Some(c.to_string()), Some(why), None),
        Ok(End::Exit(x)) => {
            // The guest's claim: it decides what the job's log and state
            // say, never billing or limits.
            let c = x.guest_claims();
            let exit = Some(ExitInfo { code: c.code, signal: c.signal });
            if c.timed_out {
                (JobState::Timeout, Some("timeout".into()), None, exit)
            } else if c.oom_in_guest {
                (JobState::Done, Some("oom".into()), Some("the guest's kernel ran out of memory".into()), exit)
            } else {
                (JobState::Done, None, None, exit)
            }
        }
        Ok(End::Fail(f)) => (JobState::Failed, Some(codes::VM_GUEST_FAIL.into()), Some(format!("the guest couldn't run the job: {}: {}", clean(&f.code, 64), clean(&f.message, 1024))), None),
        Ok(End::Broken(e)) => (JobState::Failed, Some(codes::VM_GUEST_PROTOCOL.into()), Some(format!("the guest's stream broke the protocol: {e}")), None),
        Ok(End::Io(e)) => (JobState::Failed, Some(codes::VM_GUEST_IO.into()), Some(e), None),
        Ok(End::TimedOut) => (JobState::Timeout, Some("timeout".into()), None, None),
        Ok(End::Cancelled) => stopped(),
    }
}

impl Node {
    /// Root's Ready, asked again at the start: the microvm wall ready and
    /// `network` offered. Anything else (no `[microvm]`, an error, an
    /// answer that isn't Ready) is `vm_not_ready`.
    pub async fn vm_ready(&self, network: VmNetwork) -> Result<(), Refusal> {
        let not = |why: String| (codes::VM_NOT_READY, why);
        match self.job_op(JobOp::Ready, vec![], Duration::from_secs(10)).await {
            Ok(JobAnswer::Ready { microvm: Some(m), .. }) => {
                if !m.ready {
                    return Err(not(format!("the microVM wall isn't ready: {}", m.why.unwrap_or_default())));
                }
                if !m.networks.contains(&network) {
                    return Err(not(format!("this host doesn't offer the grant's network now: {}", m.net_why.unwrap_or_default())));
                }
                Ok(())
            }
            Ok(JobAnswer::Ready { microvm: None, .. }) => Err(not("root has no [microvm] section".into())),
            Ok(other) => Err(not(format!("root answered {other:?}"))),
            Err(e) => Err(not(format!("root's Ready: {e}"))),
        }
    }

    /// Ask root's `VmRelease` until it says released; past
    /// [`RELEASE_TRIES`], root's sweep frees it. A job with no record has
    /// nothing to release.
    async fn vm_release_until_done(&self, t: &Tenant, job: &str, journal: &mut JournalWriter) {
        let mut last = String::new();
        for _ in 0..RELEASE_TRIES {
            match self.vm_release(t, job).await {
                Ok(VmRelease::Released { .. }) => return,
                Err((c, _)) if c == vmrun::codes::VM_NO_RECORD => return,
                Ok(VmRelease::Stopping { why }) => last = why,
                Err((_, e)) => last = e,
            }
            tokio::time::sleep(self.opts.unit_poll).await;
        }
        let _ = journal.append(LogStream::Sys, format!("[k2-node] the VM isn't released yet ({last}); root's sweep frees it once its units end\n").as_bytes());
    }

    /// The run of an assigned plan carrying `vm` (module doc).
    pub(super) async fn run_vm_job(self: Arc<Self>, t: Arc<Tenant>, a: Assign, mut stop: watch::Receiver<Option<StopReason>>) {
        let job = a.fence.job_id.clone();
        let gen = a.fence.generation;
        let fail = |code: &str, detail: &str| (JobState::Failed, Some(code.to_string()), Some(detail.to_string()));
        let Some(block) = a.plan.vm.clone() else { return };
        let early = vm_plan_refusal(&a.plan).or_else(|| vmrun::parse_grant(&block).err());
        if let Some((code, detail)) = early {
            self.finish_job(&t, &a, None, JobState::Failed, Some(code), Some(&detail), None, None, None, None, None).await;
            return;
        }
        let grant = vmrun::parse_grant(&block).expect("parsed above");
        if let Err((code, detail)) = self.vm_ready(grant.network).await {
            self.finish_job(&t, &a, None, JobState::Failed, Some(code), Some(&detail), None, None, None, None, None).await;
            return;
        }
        let dirs = JobDirs::new(t.paths.job_dir(&job, gen));
        let cap = a.plan.limits.log_cap_bytes;
        let mut journal = match dirs.create_for(matches!(self.wall, Wall::JobUser { .. })).and_then(|_| JournalWriter::create(&t.paths.journal(&job, gen), cap)) {
            Ok(j) => j,
            Err(e) => {
                self.finish_job(&t, &a, None, JobState::Failed, Some("job_dir_failed"), Some(&e), None, None, None, None, None).await;
                return;
            }
        };
        let sys = |j: &mut JournalWriter, msg: &str| {
            let _ = j.append(LogStream::Sys, format!("[k2-node] {msg}\n").as_bytes());
        };
        sys(&mut journal, &format!("pool microVM job: size {:?}, image {}, network {:?}", grant.size, clean(&grant.image, 64), grant.network));

        // The source.
        let mut src_ran = None;
        let mut checkout = None;
        if a.plan.src.is_some() {
            match self.sync_src(&t, &a, &dirs, &mut journal, &mut stop).await {
                Ok((ran, main)) => {
                    src_ran = Some(ran);
                    checkout = Some(main);
                }
                Err((code, detail)) => {
                    sys(&mut journal, &format!("sync failed: {detail}"));
                    self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(&code), Some(&detail), None, None, Some(journal), None, None).await;
                    return;
                }
            }
        }
        let tar_path = dirs.root.join("vm-src.tar");
        let packed = {
            let (c, p, max) = (checkout.clone(), tar_path.clone(), a.plan.limits.disk_bytes.max(1));
            tokio::task::spawn_blocking(move || tar_tree(c.as_deref(), &p, max)).await.unwrap_or_else(|e| Err(e.to_string()))
        };
        match packed {
            Ok(n) => sys(&mut journal, &format!("source: {n} bytes packed for the guest")),
            Err(e) => {
                let (s, r, d) = fail(codes::VM_SOURCE, &e);
                self.finish_job(&t, &a, Some(&dirs), s, r.as_deref(), d.as_deref(), src_ran, None, Some(journal), None, None).await;
                return;
            }
        }

        // The VM.
        let (near, far) = match UnixStream::pair() {
            Ok(p) => p,
            Err(e) => {
                let (s, r, d) = fail(codes::VM_GUEST_IO, &format!("socketpair: {e}"));
                self.finish_job(&t, &a, Some(&dirs), s, r.as_deref(), d.as_deref(), src_ran, None, Some(journal), None, None).await;
                return;
            }
        };
        match self.vm_start(&t, &job, gen, &block, false, vec![near.into()]).await {
            Ok(s) => sys(&mut journal, &format!("VM started ({})", s.unit)),
            Err((code, detail)) => {
                sys(&mut journal, &format!("the VM didn't start: {code}: {detail}"));
                self.vm_release_until_done(&t, &job, &mut journal).await;
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(code), Some(&detail), src_ran, None, Some(journal), None, None).await;
                return;
            }
        }
        {
            let l = t.ledger.lock().unwrap();
            let _ = l.set_running(&job, gen, 0, src_ran.as_ref(), self.now());
        }
        t.ship.notify_one();

        // The session, on a thread: a stop sets `cancel`.
        let cancel = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (c, mut st) = (cancel.clone(), stop.clone());
            tokio::spawn(async move {
                loop {
                    if st.borrow().is_some() {
                        c.store(true, Ordering::SeqCst);
                        return;
                    }
                    if st.changed().await.is_err() {
                        return;
                    }
                }
            })
        };
        let secs = a.plan.limits.max_secs.min(grant.max_secs);
        // The guest's own timeout reports first; the node's deadline is a
        // grace after it.
        let deadline = Instant::now() + Duration::from_secs(secs) + self.opts.cancel_grace;
        let start = k5_guest_proto::Start {
            argv: a.plan.argv.clone(),
            env: a.plan.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            cwd: a.plan.cwd.clone().unwrap_or_default(),
            timeout_secs: secs,
            secrets: false,
        };
        let notify: Box<dyn Fn() + Send> = {
            let t = t.clone();
            Box::new(move || t.ship.notify_one())
        };
        let session = {
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                let mut far = far;
                let mut sink = StoredSink::new(journal, cap, notify);
                let end = match std::fs::File::open(&tar_path) {
                    Err(e) => Err((codes::VM_SOURCE, format!("open the packed source: {e}"))),
                    Ok(mut src) => match vmguest::send_job_until(&far, deadline, &cancel, &start, &mut src) {
                        Err(e) => Err(e),
                        Ok(()) => Ok(vmguest::read_guest(&mut far, vmguest::node_caps(cap), deadline, &cancel, &mut sink)),
                    },
                };
                let _ = std::fs::remove_file(&tar_path);
                // A stop or a timeout: ask the guest to stop the command.
                let stopped = matches!(&end, Ok(End::TimedOut | End::Cancelled)) || matches!(&end, Err((c, _)) if *c == vmguest::codes::VM_GUEST_TIMEOUT || *c == vmguest::codes::VM_CANCELLED);
                if stopped {
                    let _ = vmguest::send_cancel_until(&far, Instant::now() + CANCEL_SEND);
                }
                (end, sink.finish())
            })
        };
        let (end, mut journal) = match session.await {
            Ok(r) => r,
            Err(e) => {
                // The thread panicked: the journal went with it.
                watcher.abort();
                let _ = self.vm_stop(&t, &job).await;
                let mut j = match JournalWriter::reopen(&t.paths.journal(&job, gen), cap) {
                    Ok(j) => j,
                    Err(_) => {
                        self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(codes::VM_GUEST_IO), Some(&e.to_string()), src_ran, None, None, None, None).await;
                        return;
                    }
                };
                self.vm_release_until_done(&t, &job, &mut j).await;
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(codes::VM_GUEST_IO), Some(&e.to_string()), src_ran, None, Some(j), None, None).await;
                return;
            }
        };
        watcher.abort();
        // Every end stops the VM's units, then releases it.
        if let Err((code, detail)) = self.vm_stop(&t, &job).await {
            sys(&mut journal, &format!("VM stop: {code}: {detail}"));
        }
        self.vm_release_until_done(&t, &job, &mut journal).await;
        let reason = stop.borrow().clone();
        let (state, reason, detail, exit) = end_outcome(end, reason.as_ref());
        self.finish_job(&t, &a, Some(&dirs), state, reason.as_deref(), detail.as_deref(), src_ran, exit, Some(journal), None, None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::exec::{LocalRequest, LocalResponse};
    use crate::admin::vm::ReadyMicroVm;
    use k5_guest_proto::{Decoder, Exit, Fail, GuestFrame, HostFrame, Ready, PROTO};
    use k2_node_proto::vmjob::VmBlock;
    use std::io::Read;
    use std::sync::Mutex;

    const KEY: &str = "0123456789abcdef0123456789abcdef-g1";

    fn grant(network: &str) -> String {
        serde_json::json!({
            "key": KEY, "host": "pool-host-1", "account": "acct-a", "ws_key": "ws1",
            "caches": [], "size": "s", "image": "2026.12.05-1", "network": network,
            "max_secs": 600, "issued_at": 1_000, "expires_at": 1_300, "kid": "k1", "sig": "c2ln",
        })
        .to_string()
    }

    /// What the fake guest does once the job has arrived.
    #[derive(Clone)]
    enum Guest {
        /// Send these frames, then close.
        Says(Vec<GuestFrame>),
        /// Say Ready, then nothing: wait for Cancel.
        Hangs,
    }

    #[derive(Clone)]
    struct Root {
        /// What root's Ready says now (a test may change it).
        microvm: Arc<Mutex<Option<ReadyMicroVm>>>,
        start_refused: Option<&'static str>,
        stopping_before_release: u32,
        guest: Guest,
        ops: Arc<Mutex<Vec<String>>>,
        start: Arc<Mutex<Option<k5_guest_proto::Start>>>,
        cancel_seen: Arc<AtomicBool>,
    }

    fn ready_vm() -> ReadyMicroVm {
        ReadyMicroVm {
            ready: true,
            kvm: true,
            clock_synced: true,
            sizes: vec![crate::admin::vm::VmSize::S],
            networks: vec![VmNetwork::None],
            net_why: None,
            grant_kids: vec!["k1".into()],
            why: None,
        }
    }

    fn root(guest: Guest) -> Root {
        Root { microvm: Arc::new(Mutex::new(Some(ready_vm()))), start_refused: None, stopping_before_release: 0, guest, ops: Arc::default(), start: Arc::default(), cancel_seen: Arc::default() }
    }

    /// The worker's end of the node channel: read the job up to Run, then
    /// play the guest.
    fn play(mut ch: UnixStream, r: Root) {
        let mut d = Decoder::<HostFrame>::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut ran = false;
        while !ran {
            let Ok(n) = ch.read(&mut buf) else { return };
            if n == 0 || d.push(&buf[..n]).is_err() {
                return;
            }
            while let Ok(Some(f)) = d.next() {
                match f {
                    HostFrame::Start(s) => *r.start.lock().unwrap() = Some(s),
                    HostFrame::Run => ran = true,
                    _ => {}
                }
            }
        }
        match r.guest {
            Guest::Says(frames) => {
                for f in frames {
                    if ch.write_all(&f.encode().unwrap()).is_err() {
                        return;
                    }
                }
            }
            Guest::Hangs => {
                let _ = ch.write_all(&ready().encode().unwrap());
                loop {
                    let Ok(n) = ch.read(&mut buf) else { return };
                    if n == 0 || d.push(&buf[..n]).is_err() {
                        return;
                    }
                    while let Ok(Some(f)) = d.next() {
                        if f == HostFrame::Cancel {
                            r.cancel_seen.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
        }
    }

    fn serve(sock: std::path::PathBuf, r: Root) {
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let releases = Arc::new(Mutex::new(0u32));
        std::thread::spawn(move || loop {
            let Ok((mut s, _)) = l.accept() else { return };
            let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
            let req = serde_json::from_slice::<LocalRequest>(&h);
            let answer = match req {
                Ok(LocalRequest::Job { job }) => {
                    let name = format!("{job:?}").split([' ', '(', '{']).next().unwrap_or("").to_string();
                    r.ops.lock().unwrap().push(name);
                    match job {
                        JobOp::Ready => JobAnswer::Ready { job_user: "k2job".into(), stdin: true, job_uid: false, gpus: vec![], gpu_usage: false, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: false, microvm: r.microvm.lock().unwrap().clone() },
                        JobOp::VmStart(_) => {
                            let fds = crate::admin::fdpass::recv_fds(&s).expect("the node's channel");
                            match r.start_refused {
                                Some(code) => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new(code, "planted")),
                                None => {
                                    let ch = UnixStream::from(fds.into_iter().next().expect("one fd"));
                                    let r = r.clone();
                                    std::thread::spawn(move || play(ch, r));
                                    JobAnswer::VmStarted(Default::default())
                                }
                            }
                        }
                        JobOp::VmStop { .. } => JobAnswer::Done { detail: serde_json::json!({}) },
                        JobOp::VmRelease { .. } => {
                            let mut n = releases.lock().unwrap();
                            *n += 1;
                            if *n <= r.stopping_before_release {
                                JobAnswer::VmRelease(VmRelease::Stopping { why: "planted".into() })
                            } else {
                                JobAnswer::VmRelease(VmRelease::Released { notes: vec![] })
                            }
                        }
                        JobOp::KeyTaint { .. } => JobAnswer::KeyTaint { tainted: false },
                        _ => JobAnswer::Done { detail: serde_json::json!({}) },
                    }
                }
                _ => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "test root")),
            };
            let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
        });
    }

    async fn node(tag: &str, r: &Root) -> (Arc<Node>, std::path::PathBuf) {
        node_with(tag, r, false).await
    }

    /// `probe`: the node asks root's Ready for its caps (as a real node
    /// does), so `exec_microvm` and the offer come from root's answer.
    async fn node_with(tag: &str, r: &Root, probe: bool) -> (Arc<Node>, std::path::PathBuf) {
        let d = crate::util::temp_dir(tag);
        let sock = crate::admin::server::short_sock(&d);
        serve(sock.clone(), r.clone());
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        // The assign tests: a node that takes jobs now.
        std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\ndisk_floor_gb = 0\nmax_parallel = 4\n").unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = if probe { None } else { Some(true) };
        o.admin_socket = sock;
        o.cancel_grace = Duration::from_millis(200);
        o.unit_poll = Duration::from_millis(20);
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        let n = Node::open(o).await.unwrap();
        // Node::open asks Ready itself; the tests count from here.
        r.ops.lock().unwrap().clear();
        (n, d)
    }

    fn plan_for(n: &Node, job: &str, network: &str, max_secs: u64, cap: u64) -> Assign {
        let t = n.owner();
        let mut a = crate::ledger::tests::assign(job, 1);
        a.plan.node_id = t.node_id();
        a.plan.argv = vec!["make".into(), "test".into()];
        a.plan.limits.max_secs = max_secs;
        a.plan.limits.log_cap_bytes = cap;
        a.plan.limits.disk_bytes = 1 << 30;
        a.plan.vm = Some(VmBlock { grant: grant(network) });
        a.fence.plan_digest = a.plan.digest().unwrap();
        t.ledger.lock().unwrap().insert(&a, n.opts.clock.as_ref()).unwrap();
        a
    }

    struct Ran {
        row: crate::ledger::Row,
        log: Vec<crate::journal::Record>,
    }

    async fn run(n: &Arc<Node>, a: Assign, stop_after: Option<Duration>) -> Ran {
        let t = n.owner();
        let (tx, rx) = watch::channel(None);
        if let Some(after) = stop_after {
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                let _ = tx.send(Some(StopReason { state: JobState::Cancelled, reason: "cancelled".into() }));
                std::future::pending::<()>().await;
            });
        } else {
            std::mem::forget(tx);
        }
        let (job, gen) = (a.fence.job_id.clone(), a.fence.generation);
        tokio::time::timeout(Duration::from_secs(30), n.clone().run_vm_job(t.clone(), a, rx)).await.expect("the run ends");
        let row = t.ledger.lock().unwrap().get(&job, gen).unwrap().unwrap();
        let log = crate::journal::JournalReader::new(t.paths.journal(&job, gen)).read_more(1 << 24).unwrap_or_default();
        Ran { row, log }
    }

    fn sys_text(r: &Ran) -> String {
        r.log.iter().filter(|x| x.stream == LogStream::Sys).map(|x| String::from_utf8_lossy(&x.data).into_owned()).collect()
    }

    fn ready() -> GuestFrame {
        GuestFrame::Ready(Ready { proto: PROTO, guest_version: "0.47.2".into() })
    }

    fn exit(code: i32) -> GuestFrame {
        GuestFrame::Exit(Exit { code: Some(code), signal: None, oom_in_guest: false, timed_out: false })
    }

    fn ops(r: &Root) -> Vec<String> {
        r.ops.lock().unwrap().iter().filter(|o| o.starts_with("Vm") || *o == "Ready").cloned().collect()
    }

    #[tokio::test]
    async fn a_vm_job_runs_in_its_vm_and_reports_its_exit() {
        let r = root(Guest::Says(vec![ready(), GuestFrame::Out(STDOUT, b"hello\n".to_vec()), GuestFrame::Stats(Stats { cpu_ms: Some(7), ..Default::default() }), GuestFrame::Out(STDERR, b"warn\n".to_vec()), exit(3)]));
        let (n, _d) = node("vmexec-clean", &r).await;
        let a = plan_for(&n, "vmclean", "none", 120, 1 << 20);
        let ran = run(&n, a, None).await;
        assert_eq!(ran.row.state, JobState::Done, "{:?}", ran.row);
        assert_eq!(ran.row.exit.as_ref().and_then(|e| e.code), Some(3), "the guest's exit code, as its claim");
        let out: Vec<(LogStream, Vec<u8>)> = ran.log.iter().filter(|x| x.stream != LogStream::Sys).map(|x| (x.stream, x.data.clone())).collect();
        assert_eq!(out, vec![(LogStream::Out, b"hello\n".to_vec()), (LogStream::Err, b"warn\n".to_vec())]);
        let sys = sys_text(&ran);
        assert!(sys.contains("the guest is ready (k5-guest 0.47.2)"), "{sys}");
        assert!(sys.contains("not used for billing or limits): cpu_ms 7"), "{sys}");
        // The job as the guest got it; the time is the shorter of the plan's and the grant's.
        let s = r.start.lock().unwrap().clone().unwrap();
        assert_eq!((s.argv, s.timeout_secs, s.secrets), (vec!["make".to_string(), "test".to_string()], 120, false));
        // Root: Ready again at the start, then the start, a stop and the release.
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmStop", "VmRelease"]);
        assert!(n.vm.is_empty(), "the start record went with the release");
    }

    /// The Steward (3a review): a flood of 1-byte and empty frames, on
    /// alternating streams so nothing merges, keeps the STORED log within
    /// the job's cap, record headers included.
    #[tokio::test]
    async fn a_flood_of_tiny_frames_keeps_the_stored_log_within_the_cap() {
        // 900 payload bytes: within the session's cap (payload only), but
        // 900 records of 1 byte would store 13 600 bytes.
        let mut f = vec![ready()];
        for i in 0..900 {
            f.push(GuestFrame::Out(if i % 2 == 0 { STDOUT } else { STDERR }, vec![b'x']));
            f.push(GuestFrame::Out(STDOUT, vec![]));
        }
        f.push(exit(0));
        let r = root(Guest::Says(f));
        let (n, _d) = node("vmexec-flood", &r).await;
        let cap = 1000u64;
        let ran = run(&n, plan_for(&n, "vmflood", "none", 120, cap), None).await;
        assert_eq!(ran.row.state, JobState::Done);
        let stored: u64 = ran.log.iter().filter(|x| x.stream != LogStream::Sys).map(|x| (RECORD_HEADER + x.data.len()) as u64).sum();
        assert!(stored <= cap, "{stored} stored bytes past a {cap} cap");
        assert!(stored > cap / 2, "it stored up to the cap: {stored}");
        assert!(sys_text(&ran).contains("stopped at the job's log cap"), "{}", sys_text(&ran));
    }

    #[tokio::test]
    async fn a_timeout_cancels_the_guest_stops_and_releases_the_vm() {
        let r = root(Guest::Hangs);
        let (n, _d) = node("vmexec-timeout", &r).await;
        let ran = run(&n, plan_for(&n, "vmslow", "none", 1, 1 << 20), None).await;
        assert_eq!(ran.row.state, JobState::Timeout, "{:?}", ran.row);
        assert!(r.cancel_seen.load(Ordering::SeqCst), "the guest got Cancel");
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmStop", "VmRelease"]);
        assert!(n.vm.is_empty());
    }

    #[tokio::test]
    async fn a_stop_cancels_the_guest_stops_and_releases_the_vm() {
        let r = root(Guest::Hangs);
        let (n, _d) = node("vmexec-cancel", &r).await;
        let ran = run(&n, plan_for(&n, "vmstop", "none", 600, 1 << 20), Some(Duration::from_millis(300))).await;
        assert_eq!((ran.row.state, ran.row.reason.as_deref()), (JobState::Cancelled, Some("cancelled")), "{:?}", ran.row);
        assert!(r.cancel_seen.load(Ordering::SeqCst));
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmStop", "VmRelease"]);
    }

    #[tokio::test]
    async fn a_refused_start_fails_the_job_and_releases_the_record() {
        let mut r = root(Guest::Says(vec![]));
        r.start_refused = Some("grant_expired");
        let (n, _d) = node("vmexec-refused", &r).await;
        let ran = run(&n, plan_for(&n, "vmrefused", "none", 60, 1 << 20), None).await;
        assert_eq!(ran.row.state, JobState::Failed);
        assert!(ran.row.detail.as_deref().unwrap_or("").contains("grant_expired"), "{:?}", ran.row);
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmRelease"]);
        assert!(n.vm.is_empty());
    }

    #[tokio::test]
    async fn the_release_is_asked_again_until_root_says_released() {
        let mut r = root(Guest::Says(vec![ready(), exit(0)]));
        r.stopping_before_release = 2;
        let (n, _d) = node("vmexec-release", &r).await;
        let ran = run(&n, plan_for(&n, "vmrel", "none", 60, 1 << 20), None).await;
        assert_eq!(ran.row.state, JobState::Done);
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmStop", "VmRelease", "VmRelease", "VmRelease"]);
        assert!(n.vm.is_empty());
    }

    /// Ready again at the start, fail closed: no [microvm], not ready, or
    /// not offering the grant's network means no VmStart.
    #[tokio::test]
    async fn ready_is_asked_again_at_the_start_and_fails_closed() {
        let not_ready = ReadyMicroVm { ready: false, why: Some("clock not synced".into()), ..ready_vm() };
        for (tag, microvm, network) in [("none", None, "none"), ("notready", Some(not_ready), "none"), ("nonet", Some(ready_vm()), "public")] {
            let r = root(Guest::Says(vec![ready(), exit(0)]));
            *r.microvm.lock().unwrap() = microvm;
            let (n, _d) = node(&format!("vmexec-ready-{tag}"), &r).await;
            let ran = run(&n, plan_for(&n, "vmready", network, 60, 1 << 20), None).await;
            assert_eq!((ran.row.state, ran.row.reason.as_deref()), (JobState::Failed, Some(codes::VM_NOT_READY)), "{tag}: {:?}", ran.row);
            assert_eq!(ops(&r), ["Ready"], "{tag}: no VmStart");
            assert!(n.vm.is_empty(), "{tag}");
        }
    }

    #[tokio::test]
    async fn the_first_cut_refuses_before_root_is_asked() {
        let r = root(Guest::Says(vec![ready(), exit(0)]));
        let (n, _d) = node("vmexec-cut", &r).await;
        let mut a = plan_for(&n, "vmcut", "none", 60, 1 << 20);
        a.plan.secret_env = vec!["TOKEN".into()];
        let ran = run(&n, a, None).await;
        assert_eq!((ran.row.state, ran.row.reason.as_deref()), (JobState::Failed, Some(codes::VM_SECRETS_UNSUPPORTED)));
        assert!(ops(&r).is_empty(), "root never asked");
    }

    #[test]
    fn each_cut_has_its_own_code() {
        let base = crate::ledger::tests::assign("x", 1).plan;
        assert_eq!(vm_plan_refusal(&base), None);
        let mut cases: Vec<(Plan, &str)> = Vec::new();
        let mut p = base.clone();
        p.secret_env = vec!["A".into()];
        cases.push((p, codes::VM_SECRETS_UNSUPPORTED));
        let mut p = base.clone();
        p.artifacts = vec!["out/*".into()];
        cases.push((p, codes::VM_ARTIFACTS_UNSUPPORTED));
        let mut p = base.clone();
        p.cache_ref = Some("r".into());
        cases.push((p, codes::VM_GENS_UNSUPPORTED));
        let mut p = base.clone();
        p.packages = vec!["cmake".into()];
        cases.push((p, codes::VM_PLAN_UNSUPPORTED));
        let mut p = base.clone();
        p.userns = true;
        cases.push((p, codes::VM_PLAN_UNSUPPORTED));
        let mut p = base.clone();
        p.needs = vec!["rust@1.99".into()];
        cases.push((p, codes::VM_PLAN_UNSUPPORTED));
        for (p, code) in cases {
            assert_eq!(vm_plan_refusal(&p).map(|r| r.0), Some(code));
        }
    }

    /// The Steward (3a review): guest text in the node's lines and a job's
    /// failure detail carries no control characters.
    #[tokio::test]
    async fn guest_text_is_cleaned_where_the_node_shows_it() {
        let r = root(Guest::Says(vec![
            GuestFrame::Ready(Ready { proto: PROTO, guest_version: "1.0\u{1b}[31m".into() }),
            // The protocol bounds a Fail code's characters itself; the
            // message is free text.
            GuestFrame::Fail(Fail { code: "setup".into(), message: "no disk\n[k2-node] forged line\u{1b}[0m".into() }),
        ]));
        let (n, _d) = node("vmexec-clean-text", &r).await;
        let ran = run(&n, plan_for(&n, "vmtext", "none", 60, 1 << 20), None).await;
        assert_eq!((ran.row.state, ran.row.reason.as_deref()), (JobState::Failed, Some(codes::VM_GUEST_FAIL)));
        let detail = ran.row.detail.clone().unwrap_or_default();
        assert!(!detail.chars().any(|c| c.is_control()), "{detail:?}");
        assert!(detail.contains("setup: no disk[k2-node] forged line[0m"), "{detail:?}");
        let sys = sys_text(&ran);
        let line = sys.lines().find(|l| l.contains("the guest is ready")).unwrap();
        assert!(!line.chars().any(|c| c.is_control()), "{line:?}");
    }

    #[tokio::test]
    async fn a_guest_stream_that_breaks_the_protocol_fails_the_job() {
        let r = root(Guest::Says(vec![exit(0)]));
        let (n, _d) = node("vmexec-broken", &r).await;
        let ran = run(&n, plan_for(&n, "vmbroken", "none", 60, 1 << 20), None).await;
        assert_eq!((ran.row.state, ran.row.reason.as_deref()), (JobState::Failed, Some(codes::VM_GUEST_PROTOCOL)), "{:?}", ran.row);
        assert_eq!(ops(&r), ["Ready", "VmStart", "VmStop", "VmRelease"]);
    }

    #[test]
    fn the_sink_counts_stored_bytes_and_merges_same_stream_output() {
        let d = crate::util::temp_dir("vmexec-sink");
        let p = d.join("j");
        let mut s = StoredSink::new(JournalWriter::create(&p, 1 << 20).unwrap(), 200, Box::new(|| {}));
        for _ in 0..30 {
            s.out(STDOUT, b"ab");
        }
        s.out(STDOUT, b"\n");
        for _ in 0..500 {
            s.out(STDERR, b"z\n");
        }
        drop(s.finish());
        let recs = crate::journal::JournalReader::new(p).read_more(1 << 20).unwrap();
        let out: Vec<_> = recs.iter().filter(|r| r.stream != LogStream::Sys).collect();
        assert_eq!(out[0].data, [b"ab".repeat(30), b"\n".to_vec()].concat(), "merged into one record");
        let stored: u64 = out.iter().map(|r| (RECORD_HEADER + r.data.len()) as u64).sum();
        assert!(stored <= 200, "{stored}");
    }

    #[test]
    fn tar_tree_keeps_links_as_links_and_stops_at_the_cap() {
        let d = crate::util::temp_dir("vmexec-tar");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("a")).unwrap();
        std::fs::write(src.join("a/f.txt"), b"hi").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", src.join("link")).unwrap();
        let out = d.join("s.tar");
        tar_tree(Some(&src), &out, 1 << 20).unwrap();
        let mut ar = tar::Archive::new(std::fs::File::open(&out).unwrap());
        let mut seen = Vec::new();
        for e in ar.entries().unwrap() {
            let e = e.unwrap();
            seen.push((e.path().unwrap().to_string_lossy().into_owned(), e.header().entry_type().is_symlink(), e.size()));
        }
        assert!(seen.iter().any(|(p, l, _)| p.ends_with("link") && *l), "{seen:?}");
        assert!(!seen.iter().any(|(_, _, n)| *n > 100), "nothing of /etc/passwd went in: {seen:?}");
        assert!(tar_tree(Some(&src), &out, 1000).unwrap_err().contains("disk limit"));
        assert!(tar_tree(None, &out, 1 << 20).unwrap() > 0, "an empty tree is a valid tar");
    }

    // ---- 3c: the offer ----------------------------------------------

    fn offered(n: &Node, t: &Tenant) -> bool {
        let listed = n.session_features(t).iter().any(|f| f == k2_node_proto::vmjob::FEATURE_MICROVM);
        assert_eq!(listed, n.microvm_offered(t), "the feature and the gate agree");
        listed
    }

    const LINUX: bool = cfg!(target_os = "linux");

    /// The cap comes from root's Ready alone: no `[microvm]`, a wall that
    /// isn't ready, or no executor at all is no offer. Only a ready wall
    /// is, on Linux, to a protocol-12 server.
    #[tokio::test]
    async fn the_offer_comes_from_root_s_ready_alone() {
        let not_ready = ReadyMicroVm { ready: false, why: Some("no /dev/kvm".into()), ..ready_vm() };
        for (tag, microvm, want) in [("none", None, false), ("notready", Some(not_ready), false), ("ready", Some(ready_vm()), true)] {
            let r = root(Guest::Hangs);
            *r.microvm.lock().unwrap() = microvm;
            let (n, d) = node_with(&format!("vmoffer-{tag}"), &r, true).await;
            assert_eq!(n.exec_microvm.load(Ordering::SeqCst), want, "{tag}");
            assert_eq!(super::super::probe_exec_caps(&n.opts.admin_socket).await.microvm, want, "{tag}");
            let t = n.owner();
            t.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
            assert_eq!(offered(&n, &t), want && LINUX, "{tag}");
            assert!(!super::super::probe_exec_caps(&d.join("no-root.sock")).await.microvm, "no executor: no microvm");
        }
    }

    /// Ready isn't enough: the job-user wall and protocol 12 too. A
    /// tenant gets it (the pool's server is one); a protocol-11 server or a
    /// node without the job wall never does.
    #[tokio::test]
    async fn the_offer_needs_the_job_wall_and_protocol_12() {
        let r = root(Guest::Hangs);
        let (n, _d) = node_with("vmoffer-conds", &r, true).await;
        assert!(n.exec_microvm.load(Ordering::SeqCst));
        let owner = n.owner();
        owner.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM - 1, Ordering::SeqCst);
        assert!(!offered(&n, &owner), "protocol 11");
        owner.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
        assert_eq!(offered(&n, &owner), LINUX);
        let tenant = n.add_tenant(2).await.unwrap();
        tenant.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
        assert_eq!(offered(&n, &tenant), LINUX, "a tenant too");
        tenant.protocol.store(0, Ordering::SeqCst);
        assert!(!offered(&n, &tenant), "no session");

        // --dev: no job wall. Even with the cap forced on, no offer.
        let d = crate::util::temp_dir("vmoffer-dev");
        let mut o = super::super::NodeOptions::new(crate::paths::Layout::new(d.join("home"), d.join("cfg")));
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.dev = true;
        o.admin_socket = d.join("no-root.sock");
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        let dev = Node::open(o).await.unwrap();
        assert!(!dev.exec_microvm.load(Ordering::SeqCst), "never probed without the job wall");
        dev.exec_microvm.store(true, Ordering::SeqCst);
        let t = dev.owner();
        t.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
        assert!(!offered(&dev, &t), "no job wall: no offer");
    }

    /// Root's wall goes unready (clock, KVM, config): the next probe takes
    /// the offer back and says it changed (so every offer is sent again);
    /// ready again, it comes back.
    #[tokio::test]
    async fn a_wall_that_goes_unready_withdraws_the_offer_at_the_next_probe() {
        let r = root(Guest::Hangs);
        let (n, _d) = node_with("vmoffer-refresh", &r, true).await;
        let t = n.owner();
        t.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
        assert_eq!(offered(&n, &t), LINUX);
        assert!(!n.refresh_exec_stdin().await, "nothing changed");
        *r.microvm.lock().unwrap() = Some(ReadyMicroVm { ready: false, why: Some("clock not synced".into()), ..ready_vm() });
        assert!(n.refresh_exec_stdin().await, "a change: the offers go again");
        assert!(!offered(&n, &t));
        *r.microvm.lock().unwrap() = None;
        assert!(!n.refresh_exec_stdin().await, "still none");
        assert!(!offered(&n, &t), "no [microvm] at all");
        *r.microvm.lock().unwrap() = Some(ready_vm());
        assert!(n.refresh_exec_stdin().await);
        assert_eq!(offered(&n, &t), LINUX);
    }

    /// How an assigned job ended: (state, reason, exit code).
    type Ended = (JobState, Option<String>, Option<i32>);

    /// Assign a vm plan through `on_assign` and wait for its end: the
    /// ledger row's end state when the node took it, else the refusal's
    /// state frame (a refused plan never gets a row).
    async fn assign_and_wait(n: &Arc<Node>, job: &str) -> Ended {
        let t = n.owner();
        t.protocol.store(k2_node_proto::vmjob::PROTOCOL_VM, Ordering::SeqCst);
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        t.hub.attach(tx);
        let mut a = crate::ledger::tests::assign(job, 1);
        a.plan.node_id = t.node_id();
        a.plan.argv = vec!["make".into(), "test".into()];
        a.plan.limits.max_secs = 60;
        a.plan.limits.log_cap_bytes = 1 << 20;
        a.plan.limits.disk_bytes = 1 << 30;
        a.plan.vm = Some(VmBlock { grant: grant("none") });
        a.fence.plan_digest = a.plan.digest().unwrap();
        // Hermetic: a Linux test host that is itself a node has its own
        // `k2job-*` units, which open() holds as this slot's lingering
        // jobs; they'd make the assign wait.
        let held: Vec<(k2_node_proto::share::Slot, String)> = n.jobs.lock().unwrap().keys().filter(|(_, id)| id.starts_with(super::super::LINGER_PREFIX)).cloned().collect();
        for (slot, id) in held {
            n.release_lingering(slot, &id[super::super::LINGER_PREFIX.len()..]);
        }
        if n.on_assign(&t, a).is_some() {
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                let row = t.ledger.lock().unwrap().get(job, 1).unwrap().expect("a taken job has a row");
                if row.state.is_terminal() {
                    return (row.state, row.reason, row.exit.and_then(|e| e.code));
                }
                assert!(Instant::now() < until, "no end: {row:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        loop {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("the refusal's state frame").unwrap();
            if let k2_node_proto::frames::Frame::State(s) = f {
                if s.job_id == job {
                    assert!(t.ledger.lock().unwrap().get(job, 1).unwrap().is_none(), "a refusal leaves no row");
                    return (s.state, s.reason, s.exit.and_then(|e| e.code));
                }
            }
        }
    }

    /// End to end: a node that offered `microvm` takes the plan at the
    /// assign and runs it in its VM (VmStart, the guest's exit, VmStop,
    /// VmRelease). Without the offer (macOS) it's refused at the assign
    /// and root is never asked.
    #[tokio::test]
    async fn an_offered_vm_plan_runs_in_its_vm_through_the_assign() {
        let r = root(Guest::Says(vec![ready(), exit(3)]));
        let (n, _d) = node_with("vmoffer-e2e", &r, true).await;
        r.ops.lock().unwrap().clear();
        let s = assign_and_wait(&n, "vme2e").await;
        if LINUX {
            assert_eq!(s, (JobState::Done, None, Some(3)));
            let ops = ops(&r);
            for op in ["Ready", "VmStart", "VmStop", "VmRelease"] {
                assert!(ops.iter().any(|o| o == op), "{op} in {ops:?}");
            }
        } else {
            assert_eq!((s.0, s.1.as_deref()), (JobState::Failed, Some(k2_node_proto::vmjob::codes::VM_NOT_OFFERED)));
            assert!(ops(&r).is_empty());
        }
        assert!(n.vm.is_empty(), "no record left");
    }

    /// An offer gone stale since the last probe (root's wall went unready
    /// in between) still fails closed: Ready is asked again at the start,
    /// and no VM is started.
    #[tokio::test]
    async fn a_stale_offer_fails_closed_at_the_start() {
        let r = root(Guest::Says(vec![ready(), exit(0)]));
        let (n, _d) = node_with("vmoffer-stale", &r, true).await;
        *r.microvm.lock().unwrap() = Some(ReadyMicroVm { ready: false, why: Some("clock not synced".into()), ..ready_vm() });
        r.ops.lock().unwrap().clear();
        let s = assign_and_wait(&n, "vmstale").await;
        let want = if LINUX { codes::VM_NOT_READY } else { k2_node_proto::vmjob::codes::VM_NOT_OFFERED };
        assert_eq!((s.0, s.1.as_deref()), (JobState::Failed, Some(want)), "{s:?}");
        assert!(!ops(&r).iter().any(|o| o == "VmStart"), "no VM started: {:?}", ops(&r));
        assert!(n.vm.is_empty());
    }
}
