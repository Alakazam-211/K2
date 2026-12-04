//! K2 compute nodes: the controller's live side (`prd-k2-compute-nodes-v1`
//! §6.2, §7, §11.5).
//!
//! - `GET /cli/compute/enroll` (WebSocket): a node presents the binding of
//!   a one-time code and its public key; we pick the enroll nonce AFTER
//!   that, sign it, check the node's proof and store a PENDING row with
//!   the nonce SAS (CN1). A human confirms on this server.
//! - `GET /cli/compute/attach` (WebSocket): mutual signed handshake (CN2),
//!   then every frame both ways is a signed, sequenced envelope. No HTTP
//!   credential: both routes are `Public` rows whose handlers fail closed
//!   (CN11, CN19). The node is never a token principal.
//!
//! The engine keeps one live connection per node, places queued jobs
//! with the pure fair queue (`k2_core::compute::scheduler`), relays logs
//! into the controller's log store, reconciles after reconnects (node =
//! truth for execution, controller = truth for intent, no blind replay),
//! and messages the requesting session when a detached job ends (CN6).
//!
//! Locking: the engine mutex is only ever held for in-memory work, never
//! across a DB call; `KICK` serializes placements and is taken before
//! the DB lock.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use k2_core::compute::proto::crypto::{self, SigningKey};
use k2_core::compute::proto::frames::{
    self, ArtifactChunk, ArtifactFailed, ArtifactGet, Assign, Cancel, Challenge, Direction, EnrollChallenge, EnrollDone,
    Fence, Frame, HandshakeFrame, JobState, JobsSnapshot, LogChunk, Need, Offer, ReceiptFrame, Refused, ResumeHint,
    Revoked, StateUpdate, Transfer, TransferFailed, TransferKind, Welcome,
};
use k2_core::compute::proto::results::{self, ArtifactInfo, Outputs};
use k2_core::compute::proto::pairing;
use k2_core::compute::proto::cache::{self as pcache, CacheView};
use k2_core::compute::proto::share::{self as pshare, QueueView};
use k2_core::compute::proto::tiers::{self, Tier};
use k2_core::compute::share::{self, pending};
use k2_core::compute::{self as compute, logs, scheduler, store};
use k2_core::{cli_name, log_debug, product_name};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::compute_hold as hold;
use crate::routes::dispatcher::Ingress;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

pub const ATTACH_PATH: &str = "/cli/compute/attach";
pub const ENROLL_PATH: &str = "/cli/compute/enroll";

/// What a connection's writer sends.
enum Out {
    Frame(Box<Frame>),
    Close,
}

struct Conn {
    conn_id: u64,
    tx: mpsc::UnboundedSender<Out>,
    route: &'static str,
    offer: Option<Offer>,
    /// Protocol 9: the node's self-statement, checked against the key
    /// this server pinned for it (`node_statement`).
    statement: Option<k2_core::compute::proto::ci::Signed>,
    /// Protocol 10 (B2): this server's lineages on the node, as its last
    /// `lineage_status` said (placement's warm heads, `k2 compute cache
    /// --lineage`). Only while it's connected.
    lineages: Option<k2_core::compute::proto::gens::LineageStatus>,
    bytes_in: Arc<AtomicU64>,
    bytes_out: Arc<AtomicU64>,
    /// When the last frame (not a pong) came in on this session (unix
    /// secs; the attach time until one does). An ask the node never
    /// answered on a session that also sent nothing else since closes it.
    last_in: Arc<AtomicI64>,
}

#[derive(Default)]
struct Engine {
    next_conn: u64,
    conns: HashMap<String, Conn>,
    /// Who got the last placements per node (workspace, submitter, line).
    turns: HashMap<String, scheduler::Turns>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static KICK: Mutex<()> = Mutex::new(());
/// The ticker task. Restarted when its runtime is gone (a test's
/// runtime, or never started).
static TICKER: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);

fn with_engine<T>(f: impl FnOnce(&mut Engine) -> T) -> T {
    let mut g = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
    let e = g.get_or_insert_with(Engine::default);
    // A session whose task is gone (its writer queue closed) is offline,
    // even if its cleanup never ran (a dropped runtime): never "online"
    // with a dead queue, never a placement into it.
    e.conns.retain(|_, c| !c.tx.is_closed());
    f(e)
}

/// Wakes log/state long-pollers (`/cli/compute/jobs/logs?wait=`).
static CHANGE: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// When each job's log was last polled (an attached CLI follows every
/// ≤ 25 s); in memory only.
static FOLLOWERS: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// A follower just asked for `job_id`'s log.
pub fn touch_follower(job_id: &str) {
    let mut g = FOLLOWERS.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() > 4096 {
        m.retain(|_, t| t.elapsed() < Duration::from_secs(600));
    }
    m.insert(job_id.to_string(), Instant::now());
}

/// Someone followed this job's log in the last 45 s.
fn follower_recent(job_id: &str) -> bool {
    FOLLOWERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .and_then(|m| m.get(job_id))
        .is_some_and(|t| t.elapsed() < Duration::from_secs(45))
}

/// Something in compute changed and the caller can't say which job: wakes
/// every list-level watcher and every job's waiters.
pub fn notify_change() {
    bump_change();
    ring_job_waiters(|_| true);
}

/// Job `job_id` changed (its log, its state): wakes the list-level
/// watchers and that job's own waiters only, never every long-poll.
pub fn notify_job(job_id: &str) {
    bump_change();
    ring_job_waiters(|w| w.jobs.iter().any(|j| j == job_id));
}

/// Node `node_id`'s queue changed (an offer, a placement, a job end there):
/// wakes the list-level watchers and the waiters whose answer depends on
/// that node's queue (a job queued here for it: its position and reason).
pub fn notify_node(node_id: &str) {
    bump_change();
    ring_job_waiters(|w| w.nodes.iter().any(|n| n == node_id));
}

/// Only the list-level watchers (an artifact transfer moved): no job's
/// state, log or queue changed.
fn notify_transfer() {
    bump_change();
}

fn bump_change() {
    let (m, cv) = &CHANGE;
    let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
    *g = g.wrapping_add(1);
    cv.notify_all();
}

/// One long-poll's doorbell: rung (counter up) by the changes it watches.
#[derive(Default)]
struct Bell {
    rung: Mutex<u64>,
    cv: Condvar,
}

impl Bell {
    fn ring(&self) {
        let mut g = self.rung.lock().unwrap_or_else(|p| p.into_inner());
        *g = g.wrapping_add(1);
        self.cv.notify_all();
    }
}

/// What one job waiter watches: the jobs whose changes end its wait, and
/// the nodes whose queue changes do (a queued job's position).
struct JobWaiter {
    jobs: Vec<String>,
    nodes: Vec<String>,
    bell: Arc<Bell>,
}

/// The live job waiters (`jobs/get?wait=`, `jobs/logs?wait=`), by key.
static JOB_WAITERS: Mutex<Option<HashMap<u64, JobWaiter>>> = Mutex::new(None);
static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);

fn ring_job_waiters(pick: impl Fn(&JobWaiter) -> bool) {
    let g = JOB_WAITERS.lock().unwrap_or_else(|p| p.into_inner());
    for w in g.as_ref().into_iter().flat_map(|m| m.values()).filter(|w| pick(w)) {
        w.bell.ring();
    }
}

/// A long-poll on particular jobs: woken by [`notify_job`] for one of its
/// jobs, [`notify_node`] for one of its nodes, and every [`notify_change`]
/// (not by another job's log chunk or state). Unregisters on drop.
///
/// Use: [`JobWatch::watch`] what the answer depends on, then
/// [`JobWatch::seen`], read, and [`JobWatch::wait`] with that `seen`, so a
/// change after the read ends the wait at once.
pub struct JobWatch {
    key: u64,
    bell: Arc<Bell>,
}

impl JobWatch {
    pub fn new() -> Self {
        let key = NEXT_WAITER.fetch_add(1, Ordering::Relaxed);
        let bell = Arc::new(Bell::default());
        let mut g = JOB_WAITERS.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(HashMap::new).insert(key, JobWaiter { jobs: Vec::new(), nodes: Vec::new(), bell: bell.clone() });
        Self { key, bell }
    }

    /// Watch these jobs and nodes from now on. Returns whether that
    /// changed what it watched.
    pub fn watch(&self, jobs: Vec<String>, nodes: Vec<String>) -> bool {
        let mut g = JOB_WAITERS.lock().unwrap_or_else(|p| p.into_inner());
        match g.get_or_insert_with(HashMap::new).get_mut(&self.key) {
            Some(w) if w.jobs == jobs && w.nodes == nodes => false,
            Some(w) => {
                w.jobs = jobs;
                w.nodes = nodes;
                true
            }
            None => false,
        }
    }

    /// The bell's count now (pass it to [`JobWatch::wait`]).
    pub fn seen(&self) -> u64 {
        *self.bell.rung.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Block until the bell rings past `seen`, or `timeout` passes.
    pub fn wait(&self, seen: u64, timeout: Duration) {
        let g = self.bell.rung.lock().unwrap_or_else(|p| p.into_inner());
        let _ = self.bell.cv.wait_timeout_while(g, timeout, |c| *c == seen);
    }
}

impl Default for JobWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for JobWatch {
    fn drop(&mut self) {
        let mut g = JOB_WAITERS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = g.as_mut() {
            m.remove(&self.key);
        }
    }
}

/// Live job waiters (tests).
#[doc(hidden)]
pub fn job_waiters_now() -> usize {
    JOB_WAITERS.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map_or(0, HashMap::len)
}

/// Current change counter.
pub fn change_counter() -> u64 {
    *CHANGE.0.lock().unwrap_or_else(|p| p.into_inner())
}

/// Block until the change counter moves past `seen` or `timeout` passes.
pub fn wait_change(seen: u64, timeout: Duration) -> u64 {
    let (m, cv) = &CHANGE;
    let g = m.lock().unwrap_or_else(|p| p.into_inner());
    let (g, _) = cv
        .wait_timeout_while(g, timeout, |c| *c == seen)
        .unwrap_or_else(|p| p.into_inner());
    *g
}

/// Is `node_id` connected right now?
pub fn is_online(node_id: &str) -> bool {
    with_engine(|e| e.conns.contains_key(node_id))
}

/// When the node's live session last sent a frame (pongs don't count).
pub fn last_frame_at(node_id: &str) -> Option<i64> {
    with_engine(|e| e.conns.get(node_id).map(|c| c.last_in.load(Ordering::Relaxed)))
}

/// End the node's live session now: it is offline here at once (nothing
/// more is placed on it), its writer stops, and the node reconnects; the
/// welcome then lists only what this server still runs there (V47).
fn close_session(node_id: &str) {
    if let Some(c) = with_engine(|e| e.conns.remove(node_id)) {
        let _ = c.tx.send(Out::Close);
    }
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"compute": "node_offline"}));
}

/// `(online, route, live offer)` for display.
/// Protocol 9: the node's self-statement this session (checked against
/// its pinned key), while it's connected.
pub fn node_statement(node_id: &str) -> Option<k2_core::compute::proto::ci::Signed> {
    with_engine(|e| e.conns.get(node_id).and_then(|c| c.statement.clone()))
}

/// B2: a node's `lineage_status` (checked; a malformed one is dropped).
fn on_lineage_status(node_id: &str, l: k2_core::compute::proto::gens::LineageStatus) {
    if let Err(e) = l.check() {
        log_debug!("[compute] node {node_id} sent a bad lineage_status: {e}");
        return;
    }
    with_engine(|e| {
        if let Some(c) = e.conns.get_mut(node_id) {
            c.lineages = Some(l);
        }
    });
}

/// B2: the node's lineages for this server, while it's connected.
pub fn lineages_of(node_id: &str) -> Option<k2_core::compute::proto::gens::LineageStatus> {
    with_engine(|e| e.conns.get(node_id).and_then(|c| c.lineages.clone()))
}

/// B2: every connected node's lineages for this server.
pub fn all_lineages() -> Vec<(String, k2_core::compute::proto::gens::LineageStatus)> {
    with_engine(|e| e.conns.iter().filter_map(|(id, c)| c.lineages.clone().map(|l| (id.clone(), l))).collect())
}

/// B2: the node's `trusted` heads, `(project key, head commit)`.
pub fn trusted_heads(node_id: &str) -> Vec<(String, String)> {
    lineages_of(node_id)
        .map(|l| l.lineages.into_iter().filter(|x| x.lineage == k2_core::compute::proto::gens::LINEAGE_TRUSTED).map(|x| (x.key, x.head_commit)).collect())
        .unwrap_or_default()
}

pub fn live_view(node_id: &str) -> (bool, Option<&'static str>, Option<Offer>) {
    with_engine(|e| match e.conns.get(node_id) {
        Some(c) => (true, Some(c.route), c.offer.clone()),
        None => (false, None, None),
    })
}

fn route_label(ingress: Ingress) -> &'static str {
    match ingress {
        Ingress::Tunnel { .. } => "relay",
        Ingress::Lan => "lan",
        Ingress::Loopback => "loopback",
        // An App's gateway link never serves the node socket (its gate).
        Ingress::App => "app-link",
    }
}

fn day() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

pub use crate::compute_local::controller_label;

/// A hello's rotation names the key the hello comes with (its new key).
fn rot_names_new_key(rot: &frames::KeyRotation, node_fp: &str) -> bool {
    rot.rotation
        .peek::<k2_core::compute::proto::statement::RotationStatement>(k2_core::compute::proto::ci::DOMAIN_NODE_ROTATION)
        .is_ok_and(|r| r.new_fp == node_fp)
}

// ── shared socket helpers ────────────────────────────────────────────

type Ws<'a> = tokio_tungstenite::WebSocketStream<&'a mut TcpStream>;

async fn send_hs(ws: &mut Ws<'_>, f: &HandshakeFrame) -> bool {
    match serde_json::to_string(f) {
        Ok(t) => ws.send(Message::Text(t)).await.is_ok(),
        Err(_) => false,
    }
}

async fn refuse(ws: &mut Ws<'_>, code: &str, message: &str) {
    let _ = send_hs(ws, &HandshakeFrame::Refused(Refused { code: code.into(), message: message.into() })).await;
    let _ = ws.close(None).await;
}

/// Next text message before `deadline`, as a handshake frame.
async fn recv_hs(ws: &mut Ws<'_>, deadline: tokio::time::Instant) -> Option<HandshakeFrame> {
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next()).await.ok()??.ok()?;
        match msg {
            Message::Text(t) => {
                if t.len() > frames::MAX_FRAME_BYTES {
                    return None;
                }
                return serde_json::from_str(&t).ok();
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return None,
        }
    }
}

fn audit(actor: &str, kind: &str, node: Option<&str>, detail: serde_json::Value) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::record_event(&conn, actor, kind, node, None, None, detail);
}

// ── enroll ───────────────────────────────────────────────────────────

/// `GET /cli/compute/enroll`. Caller already checked `compute::enabled()`.
pub async fn serve_enroll(stream: &mut TcpStream, ingress: Ingress) {
    // The throttle's key (join links, one-time codes): the client the K2
    // edge reported, or the socket's own peer; read before the upgrade.
    let join_source = crate::compute_join_links::join_source(ingress.is_tunnel(), stream.peer_addr().ok());
    let mut ws = match tokio_tungstenite::accept_async(&mut *stream).await {
        Ok(ws) => ws,
        Err(e) => {
            log_debug!("[compute] enroll handshake failed: {e}");
            return;
        }
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(frames::HANDSHAKE_SECS);
    let Some(HandshakeFrame::EnrollRequest(req)) = recv_hs(&mut ws, deadline).await else {
        return refuse(&mut ws, "protocol_error", "expected enroll_request").await;
    };
    if req.protocol < frames::MIN_PROTOCOL {
        return refuse(&mut ws, "node_upgrade_required", "this node is too old for this server; update k2-node").await;
    }
    let node_fp = match crypto::fingerprint_of_spki_pem(&req.node_public_key_pem) {
        Ok(fp) => fp,
        Err(_) => return refuse(&mut ws, "bad_key", "the node key is not a P-256 public key").await,
    };
    let node_spki = match crypto::pem_decode("PUBLIC KEY", &req.node_public_key_pem) {
        Ok(d) => d,
        Err(_) => return refuse(&mut ws, "bad_key", "the node key is unreadable").await,
    };
    let mut binding = req.code_binding.trim().to_ascii_lowercase();
    let mut seat_enrol: Option<k2_core::compute::trust::SeatRow> = None;
    let mut share_enrol: Option<k2_core::compute::share_assign::InboxRow> = None;
    // A join link (prd-compute-join-links-v1 §4.3): the use it took, given
    // back by the guard on every way out before the pending row is in.
    let mut link_join: Option<(LinkUse, BTreeMap<String, String>)> = None;
    // A link join's place under the waiting cap, held to the end.
    let mut _link_slot: Option<crate::compute_join_links::InFlight> = None;
    let (entry, via) = if let Some(ticket) = req.ticket.as_deref() {
        // One-click (same Connect account): the control plane's signed
        // ticket stands in for the code. Still only `pending`.
        let own = k2_core::tunnel::config::load().map(|c| c.subdomain.trim().to_ascii_lowercase()).unwrap_or_default();
        match compute::ticket::verify(ticket, &own, &node_fp, &req.name, compute::now()) {
            Ok(t) => {
                let tb = t.binding();
                if !crypto::ct_eq(tb.as_bytes(), binding.as_bytes()) {
                    return refuse(&mut ws, "protocol_error", "code_binding must be the ticket's binding").await;
                }
                binding = tb;
                (
                    compute::enroll::CodeEntry {
                        binding: binding.clone(),
                        name: t.node_name.clone(),
                        minted_by: format!("ticket:{}", t.kid),
                        expires_at: t.exp,
                    },
                    "ticket",
                )
            }
            Err(r) => {
                audit("node", "enroll_refused", None, serde_json::json!({"reason": r.code(), "detail": r.message(), "route": route_label(ingress), "fp": node_fp}));
                return refuse(&mut ws, r.code(), &r.message()).await;
            }
        }
    } else if let Some((row, entry)) = crate::compute_share::share_enrol(&binding, &node_fp) {
        // Share by offer (§5.10): the offered node key with its offer's code; no SAS.
        share_enrol = Some(row);
        (entry, "code")
    } else if let Some((seat, name)) = k2_core::compute::ci_enabled().then(|| crate::compute_trust::seat_enrol(&binding, &node_fp)).flatten() {
        // (Seat codes only while CI on compute is on: 0.46.10 ships it
        // dark, and then a code is today's enroll code or nothing.)
        // C3a (V20): a seat node, with the seat's code from the owner's
        // `servers.add`: its key is active in the owner's node roster under
        // a name the owner's signed seat lists. Confirmed below, no SAS.
        seat_enrol = Some(seat.clone());
        (
            compute::enroll::CodeEntry {
                binding: binding.clone(),
                name: crate::compute_trust::seat_node_local_name(&name, &seat.id),
                minted_by: format!("seat:{}", seat.id),
                expires_at: compute::now() + 600,
            },
            "code",
        )
    } else {
        // Join links and one-time codes share one throttle on wrong codes.
        if crate::compute_join_links::throttled(&join_source) {
            audit("node", "join_refused", None, serde_json::json!({"reason": "join_throttled", "route": route_label(ingress), "fp": node_fp}));
            return refuse(&mut ws, "join_throttled", "too many wrong join codes recently; try again in a few minutes").await;
        }
        match crate::compute_join_links::take_for_enroll(&binding, &req.name, &node_fp, &req.labels) {
            crate::compute_join_links::LinkJoin::Taken { name, link, facts, slot } => {
                let entry = crate::compute_join_links::entry_for(&binding, &name, &link);
                link_join = Some((LinkUse(Some(link)), facts));
                _link_slot = Some(slot);
                (entry, "code")
            }
            crate::compute_join_links::LinkJoin::Refused(code, msg, link) => {
                audit("node", "join_refused", None, serde_json::json!({"reason": code, "link": link, "route": route_label(ingress), "fp": node_fp}));
                return refuse(&mut ws, code, &msg).await;
            }
            crate::compute_join_links::LinkJoin::NotALink => match compute::enroll::take(&binding) {
                Ok(e) => (e, "code"),
                Err(r) => {
                    crate::compute_join_links::note_miss(&join_source);
                    audit("node", "enroll_refused", None, serde_json::json!({"reason": r.code(), "route": route_label(ingress), "fp": node_fp}));
                    let msg = match r {
                        compute::enroll::CodeRefusal::LockedOut => "too many wrong codes: every waiting code was voided; ask the owner for a new one",
                        compute::enroll::CodeRefusal::Invalid => "the code is wrong, used or expired",
                    };
                    return refuse(&mut ws, r.code(), msg).await;
                }
            },
        }
    };
    let key = match compute::controller_key() {
        Ok(k) => k,
        Err(e) => return refuse(&mut ws, "controller_key", &format!("the server can't load its key: {e}")).await,
    };
    let controller_fp = key.fingerprint();
    let (nonce, node_id) = match (crypto::random_bytes(16), crypto::random_id()) {
        (Ok(n), Ok(id)) => (crypto::b64(&n), id),
        _ => return refuse(&mut ws, "internal", "random failed").await,
    };
    let sig = match key.sign_domain(
        frames::DOMAIN_ENROLL_CONTROLLER,
        &[node_fp.as_bytes(), nonce.as_bytes(), binding.as_bytes(), controller_fp.as_bytes()],
    ) {
        Ok(s) => s,
        Err(e) => return refuse(&mut ws, "internal", &e).await,
    };
    let challenge = HandshakeFrame::EnrollChallenge(EnrollChallenge {
        controller_public_key_pem: key.spki_pem(),
        enroll_nonce: nonce.clone(),
        node_id: node_id.clone(),
        sig,
    });
    if !send_hs(&mut ws, &challenge).await {
        return;
    }
    let Some(HandshakeFrame::EnrollProof(proof)) = recv_hs(&mut ws, deadline).await else {
        return refuse(&mut ws, "protocol_error", "expected enroll_proof").await;
    };
    if !crypto::verify_domain(
        &node_spki,
        frames::DOMAIN_ENROLL_NODE,
        &[controller_fp.as_bytes(), nonce.as_bytes(), binding.as_bytes(), node_fp.as_bytes()],
        &proof.sig,
    ) {
        audit("node", "enroll_refused", None, serde_json::json!({"reason": "bad_proof", "fp": node_fp}));
        return refuse(&mut ws, "bad_proof", "the node didn't prove it holds its key").await;
    }
    let sas = pairing::compute_sas(&controller_fp, &node_fp, &nonce, &binding);
    let mut labels: BTreeMap<String, String> = req
        .labels
        .iter()
        .filter(|(k, v)| k.len() <= 32 && v.len() <= 64)
        .take(32)
        // A join link's facts (`join.*`) are the machine's own words for the
        // approval card, never node labels (prd-compute-join-links-v1 §4.2).
        .filter(|(k, _)| !k2_core::compute::join_links::is_fact_label(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    labels.insert("name".into(), entry.name.clone());
    let inserted = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let r = store::insert_pending_node_via(
            &conn,
            &node_id,
            &entry.name,
            &node_fp,
            &req.node_public_key_pem,
            &labels,
            &entry.minted_by,
            &sas,
            compute::now(),
            via,
        );
        if r.is_ok() {
            // Another server's `servers.add` enrolled this node with us
            // (protocol 3): this server is a tenant there, "shared by …".
            let shared_by = req.shared_by.as_deref().map(str::trim).filter(|l| pshare::valid_label(l));
            if let Some(owner) = shared_by {
                let _ = store::set_tenant_of(&conn, &node_id, owner);
            }
            store::record_event(
                &conn,
                &entry.minted_by,
                "enroll",
                Some(&node_id),
                None,
                None,
                serde_json::json!({"name": entry.name, "fp": node_fp, "route": route_label(ingress), "version": req.node_version, "via": via,
                    "sharedBy": shared_by}),
            );
        }
        r
    };
    if let Err(e) = inserted {
        let code = if e.contains("fingerprint") { "already_enrolled" } else { "name_taken" };
        // The node proved the code and its key; only this server's old row
        // for it is in the way. The code stays good (until its own expiry)
        // so the node's retry works once the owner removes that row.
        // (A join link's use goes back with its guard, never into the
        // one-time code book.)
        if code == "already_enrolled" && via == "code" && seat_enrol.is_none() && share_enrol.is_none() && link_join.is_none() {
            compute::enroll::restore(entry.clone());
        }
        return refuse(&mut ws, code, "a live node already has this name or key; remove it first").await;
    }
    // C3a (V20): a seat node is confirmed by the owner's roster, not a SAS.
    let state = match (&seat_enrol, &share_enrol) {
        (Some(seat), _) => {
            let (id, seat) = (node_id.clone(), seat.clone());
            let _ = tokio::task::spawn_blocking(move || crate::compute_trust::seat_enrolled(&id, &seat)).await;
            "active"
        }
        (None, Some(row)) => {
            let (id, row) = (node_id.clone(), row.clone());
            let _ = tokio::task::spawn_blocking(move || crate::compute_share::share_enrolled(&id, &row)).await;
            "active"
        }
        (None, None) => match link_join.as_mut() {
            Some((guard, facts)) => {
                // The row is in: the use stays taken.
                let link = guard.0.take().expect("a link join holds its link until here");
                let (id, name, facts, route, version) = (node_id.clone(), entry.name.clone(), facts.clone(), route_label(ingress), req.node_version.clone());
                tokio::task::spawn_blocking(move || crate::compute_join_links::joined(&link, &id, &name, &facts, route, &version)).await.unwrap_or("pending")
            }
            None => "pending",
        },
    };
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncSettings,
        serde_json::json!({"compute": "node_pending", "name": entry.name}),
    );
    let _ = send_hs(
        &mut ws,
        &HandshakeFrame::EnrollDone(EnrollDone { node_id, name: entry.name, state: state.into() }),
    )
    .await;
    let _ = ws.close(None).await;
}

/// A join link's taken use, given back when dropped before the enroll's
/// pending row is in (a bad proof, a dropped socket, a name or key clash).
struct LinkUse(Option<k2_core::compute::join_links::LinkRow>);

impl Drop for LinkUse {
    fn drop(&mut self) {
        if let Some(link) = self.0.take() {
            crate::compute_join_links::give_back(&link);
        }
    }
}

// ── attach ───────────────────────────────────────────────────────────

/// `GET /cli/compute/attach`. Caller already checked `compute::enabled()`.
pub async fn serve_attach(stream: &mut TcpStream, ingress: Ingress) {
    ensure_ticker();
    let mut ws = match tokio_tungstenite::accept_async(&mut *stream).await {
        Ok(ws) => ws,
        Err(e) => {
            log_debug!("[compute] attach handshake failed: {e}");
            return;
        }
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(frames::HANDSHAKE_SECS);
    let Some(HandshakeFrame::Hello(hello)) = recv_hs(&mut ws, deadline).await else {
        return refuse(&mut ws, "protocol_error", "expected hello").await;
    };
    if hello.protocol < frames::MIN_PROTOCOL {
        return refuse(&mut ws, "node_upgrade_required", concat!("update ", product_name!(), " on this computer (k2-node is too old)")).await;
    }
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::latest_node_by_fp(&conn, &hello.node_fp)
    };
    // Protocol 9 (C1, V3): a re-keyed node proves its new key with the old
    // one this server pins; the row moves to the new key in place. Then the
    // handshake below proves the node holds the new key.
    // (Only while CI on compute is on: dark, a re-keyed node is an
    // unknown key, exactly 0.46.9's answer.)
    let row = match (row, hello.rotation.as_ref()) {
        (None, Some(rot)) if k2_core::compute::ci_enabled() && rot_names_new_key(rot, &hello.node_fp) => {
            let rot = rot.clone();
            match tokio::task::spawn_blocking(move || crate::compute_trust::on_rotation(&rot)).await {
                Ok(Ok(moved)) => Some(moved),
                Ok(Err((code, why))) => {
                    audit("node", "rotation_refused", None, serde_json::json!({"code": code, "why": why, "fp": hello.node_fp}));
                    return refuse(&mut ws, code, &why).await;
                }
                Err(_) => return refuse(&mut ws, "internal", "rotation check failed").await,
            }
        }
        (r, _) => r,
    };
    let Some(row) = row else {
        return refuse(&mut ws, "unknown_node", "this server doesn't know this node; enroll it again").await;
    };
    let Ok(node_spki) = crypto::pem_decode("PUBLIC KEY", &row.public_key_pem) else {
        return refuse(&mut ws, "unknown_node", "stored key unreadable").await;
    };
    let key = match compute::controller_key() {
        Ok(k) => k,
        Err(e) => return refuse(&mut ws, "controller_key", &e).await,
    };
    let controller_fp = key.fingerprint();
    let Ok(nonce_c) = crypto::nonce_b64() else { return };
    let Ok(sig) = key.sign_domain(
        frames::DOMAIN_ATTACH_CONTROLLER,
        &[hello.nonce_n.as_bytes(), hello.node_fp.as_bytes(), nonce_c.as_bytes()],
    ) else {
        return;
    };
    let ch = HandshakeFrame::Challenge(Challenge { controller_fp: controller_fp.clone(), nonce_c: nonce_c.clone(), sig, protocol: frames::PROTOCOL });
    if !send_hs(&mut ws, &ch).await {
        return;
    }
    let Some(HandshakeFrame::Proof(proof)) = recv_hs(&mut ws, deadline).await else {
        return refuse(&mut ws, "protocol_error", "expected proof").await;
    };
    if !crypto::verify_domain(
        &node_spki,
        frames::DOMAIN_ATTACH_NODE,
        &[nonce_c.as_bytes(), controller_fp.as_bytes(), hello.nonce_n.as_bytes()],
        &proof.sig,
    ) {
        audit("node", "attach_refused", Some(&row.id), serde_json::json!({"reason": "bad_proof", "route": route_label(ingress)}));
        return refuse(&mut ws, "bad_proof", "handshake signature didn't verify").await;
    }
    match row.state.as_str() {
        "revoked" => return refuse(&mut ws, "revoked", &format!("removed by {}", controller_label())).await,
        "pending" => {
            return refuse(
                &mut ws,
                "pending_confirmation",
                &format!("waiting for the owner to confirm the code on {}", controller_label()),
            )
            .await
        }
        _ => {}
    }
    let session = frames::session_id(&hello.nonce_n, &nonce_c);
    run_session(ws, key, node_spki, session, row, hello, ingress).await;
}

#[allow(clippy::too_many_arguments)]
async fn run_session(
    ws: Ws<'_>,
    key: SigningKey,
    node_spki: Vec<u8>,
    session: String,
    row: store::NodeRow,
    hello: frames::Hello,
    ingress: Ingress,
) {
    let node_id = row.id.clone();
    let route = route_label(ingress);
    let (tx, mut rx) = mpsc::unbounded_channel::<Out>();
    let bytes_in = Arc::new(AtomicU64::new(0));
    let bytes_out = Arc::new(AtomicU64::new(0));
    let last_in = Arc::new(AtomicI64::new(compute::now()));
    let conn_id = with_engine(|e| {
        e.next_conn += 1;
        let id = e.next_conn;
        if let Some(old) = e.conns.insert(
            node_id.clone(),
            Conn {
                conn_id: id,
                tx: tx.clone(),
                route,
                offer: None,
                statement: None,
                lineages: None,
                bytes_in: bytes_in.clone(),
                bytes_out: bytes_out.clone(),
                last_in: last_in.clone(),
            },
        ) {
            let _ = old.tx.send(Out::Close);
        }
        id
    });
    // Welcome: what we still track on this node, plus learned routes.
    let (welcome, pending_cancels) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::touch_seen(&conn, &node_id, route, hello.protocol, &hello.node_version, compute::now());
        store::record_event(&conn, "node", "attach", Some(&node_id), None, None, serde_json::json!({"route": route, "version": hello.node_version}));
        let active = store::jobs_in_states(&conn, &node_id, store::ACTIVE_STATES);
        let resume = active
            .iter()
            .map(|j| ResumeHint { job_id: j.id.clone(), generation: j.generation as u32, since_seq: logs::last_seq(&j.id, j.generation) })
            .collect();
        // Cancels still owed: a forced cancel, and (shared nodes) the "only
        // if not started" ones (V57) the node never answered.
        let now = compute::now();
        let cancels: Vec<Frame> = active
            .iter()
            .filter_map(|j| {
                let reason = match j.reason.as_deref() {
                    Some("cancel_requested") => "cancelled",
                    Some(crate::compute_displace::DISPLACE_REQUESTED) => crate::compute_displace::FRAME_REASON,
                    Some(marker) if j.node_queued && pending::any(Some(marker)) => {
                        // Asked again on this session: the node gets the
                        // whole wait to answer before K2 settles it.
                        store::stamp_node_ask(&conn, &j.id, j.generation, marker, now, false);
                        pending::frame_reason(marker)
                    }
                    _ => return None,
                };
                Some(Frame::Cancel(Cancel { job_id: j.id.clone(), generation: j.generation as u32, reason: reason.into() }))
            })
            .collect();
        (
            Frame::Welcome(Welcome {
                node_id: node_id.clone(),
                name: row.name.clone(),
                controller: controller_label(),
                resume,
                routes: row.routes.clone(),
                narrow: None,
                server_time: compute::now(),
            }),
            cancels,
        )
    };
    let _ = tx.send(Out::Frame(Box::new(welcome)));
    for c in pending_cancels {
        let _ = tx.send(Out::Frame(Box::new(c)));
    }
    // iPhone sessions (protocol 11, IR-7): the ones this server still holds
    // on the node, so it closes any other at once instead of keeping the
    // Mac busy for the grace after a server restart.
    if let Some(sync) = crate::compute_sim::sync_frame(&node_id, hello.protocol) {
        let _ = tx.send(Out::Frame(Box::new(sync)));
    }
    // Node admin: a back-online alert if an offline one went out.
    {
        let (n, b) = (node_id.clone(), hello.boot_id.clone());
        let _ = tokio::task::spawn_blocking(move || crate::compute_admin::on_attach(&n, &b)).await;
    }
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"compute": "node_online"}));
    notify_change();

    let (mut sink, mut source) = ws.split();
    // Frames are handled in order on one blocking worker per connection.
    let (work_tx, work_rx) = std::sync::mpsc::channel::<Frame>();
    let worker_node = node_id.clone();
    let worker_route = route;
    let worker = tokio::task::spawn_blocking(move || frame_worker(worker_node, worker_route, conn_id, work_rx));

    let keys = SessionKeys { key, session, node_spki, node_id: node_id.clone() };
    let why = pump(&mut sink, &mut source, &mut rx, &work_tx, &keys, &bytes_in, &bytes_out, &last_in, Duration::from_secs(frames::PING_SECS)).await;
    // A peer that reads nothing must not hold this session open forever.
    let _ = tokio::time::timeout(Duration::from_secs(2), sink.send(Message::Close(None))).await;
    drop(work_tx);
    let _ = worker.await;
    let removed = with_engine(|e| {
        if e.conns.get(&node_id).is_some_and(|c| c.conn_id == conn_id) {
            e.conns.remove(&node_id);
            true
        } else {
            false
        }
    });
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::add_usage(&conn, &node_id, &day(), route, bytes_in.swap(0, Ordering::Relaxed), bytes_out.swap(0, Ordering::Relaxed));
        store::touch_seen(&conn, &node_id, route, hello.protocol, &hello.node_version, compute::now());
        store::record_event(&conn, "node", "detach", Some(&node_id), None, None, serde_json::json!({"why": why}));
    }
    if removed {
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"compute": "node_offline"}));
    }
    notify_change();
}

/// A session that brings nothing in (no frame, no pong) for this many of
/// its pings ends `idle` (60 s at [`frames::PING_SECS`]).
const IDLE_PINGS: u32 = 3;

/// What a session seals and opens with.
struct SessionKeys {
    key: SigningKey,
    session: String,
    node_spki: Vec<u8>,
    node_id: String,
}

/// One node session's socket: frames out of `rx` (sealed, sequenced),
/// a ping every `ping_every`, and every frame in (opened, in order) to
/// the frame worker through `work_tx`. Returns why it ended.
///
/// Writing and reading are two loops polled side by side (GH#80): a
/// write that waits (a node, or a relay hop, slow to read what we send)
/// never stops the reading. One `select!` doing both did: the node's
/// frames then backed up behind our write, and an artifact it was
/// sending sat at 0 bytes here.
#[allow(clippy::too_many_arguments)]
async fn pump<Si, St>(
    sink: &mut Si,
    source: &mut St,
    rx: &mut mpsc::UnboundedReceiver<Out>,
    work_tx: &std::sync::mpsc::Sender<Frame>,
    keys: &SessionKeys,
    bytes_in: &AtomicU64,
    bytes_out: &AtomicU64,
    last_in: &AtomicI64,
    ping_every: Duration,
) -> &'static str
where
    Si: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    St: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let SessionKeys { key, session, node_spki, node_id } = keys;
    let writer = async {
        let mut ping = tokio::time::interval(ping_every);
        ping.tick().await;
        let mut seq_out: u64 = 0;
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    // Carries our clock: the node re-measures its skew
                    // from it (an old node echoes it and reads nothing in).
                    if sink.send(Message::Ping(frames::clock_ping(compute::now()))).await.is_err() { return "ping_failed"; }
                }
                out = rx.recv() => {
                    match out {
                        Some(Out::Frame(f)) => {
                            let text = match frames::seal(key, Direction::ControllerToNode, session, seq_out, &f) {
                                Ok(t) => t,
                                Err(e) => { log_debug!("[compute] seal {}: {e}", f.kind()); continue; }
                            };
                            seq_out += 1;
                            bytes_out.fetch_add(text.len() as u64, Ordering::Relaxed);
                            let revoked = matches!(*f, Frame::Revoked(_));
                            if sink.send(Message::Text(text)).await.is_err() { return "send_failed"; }
                            if revoked {
                                tokio::time::sleep(Duration::from_millis(200)).await;
                                return "revoked";
                            }
                        }
                        Some(Out::Close) | None => return "replaced",
                    }
                }
            }
        }
    };
    let reader = async {
        let mut seq_in: u64 = 0;
        // A live node answers every ping with a pong (any node: its
        // websocket library does) and sends an offer every 30 s, so a
        // session that brings nothing in for three pings is dead, even if
        // our writes still succeed (a half-open link through a relay). It
        // ends here, so the node is offline, the node-lost rule can start
        // and the node's reattach gets the welcome's re-asks.
        let idle = ping_every.saturating_mul(IDLE_PINGS);
        loop {
            let msg = match tokio::time::timeout(idle, source.next()).await {
                Err(_) => return "idle",
                Ok(Some(Ok(msg))) => msg,
                Ok(_) => return "node_closed",
            };
            match msg {
                Message::Text(t) => {
                    last_in.store(compute::now(), Ordering::Relaxed);
                    bytes_in.fetch_add(t.len() as u64, Ordering::Relaxed);
                    match frames::open(node_spki, Direction::NodeToController, session, seq_in, &t) {
                        Ok(f) => {
                            seq_in += 1;
                            if work_tx.send(f).is_err() {
                                return "worker_gone";
                            }
                        }
                        Err(e) => {
                            log_debug!("[compute] node {node_id}: {e}");
                            return "protocol_error";
                        }
                    }
                }
                Message::Close(_) => return "node_closed",
                _ => {}
            }
        }
    };
    tokio::select! {
        why = writer => why,
        why = reader => why,
    }
}

// ── frames from a node ───────────────────────────────────────────────

struct LogTally {
    seq: u64,
    bytes: u64,
    flushed: Instant,
}

fn frame_worker(node_id: String, route: &'static str, conn_id: u64, rx: std::sync::mpsc::Receiver<Frame>) {
    let mut tallies: HashMap<(String, u32), LogTally> = HashMap::new();
    let mut snapshot_seen: HashSet<String> = HashSet::new();
    while let Ok(f) = rx.recv() {
        handle_frame(&node_id, route, conn_id, f, &mut tallies, &mut snapshot_seen);
    }
    for ((job, _), t) in tallies {
        flush_tally(&job, &t);
    }
}

fn handle_frame(node_id: &str, route: &'static str, conn_id: u64, f: Frame, tallies: &mut HashMap<(String, u32), LogTally>, snapshot_seen: &mut HashSet<String>) {
    let node_id = node_id.to_string();
    match f {
        Frame::Offer(o) => on_offer(&node_id, o),
        Frame::JobsSnapshot(s) => on_snapshot(&node_id, s, snapshot_seen),
        Frame::Need(n) => on_need(&node_id, route, n),
        Frame::SecretNeed(n) => on_secret_need(&node_id, conn_id, n),
        // Git access (protocol 8, GH#78): a token for one granted repo.
        Frame::GitCredNeed(n) => on_git_need(&node_id, conn_id, n),
        Frame::State(s) => {
            if let Some(t) = tallies.remove(&(s.job_id.clone(), s.generation)) {
                flush_tally(&s.job_id, &t);
            }
            on_state(&node_id, s);
        }
        Frame::Log(l) => on_log(tallies, l),
        Frame::Receipt(r) => on_receipt(&node_id, r),
        // Protocol 9: the node's signed self-statement.
        Frame::NodeStatement(st) => on_statement(&node_id, st),
        // Protocol 9 (C1, V11): the node relays its owner's node roster.
        // Dropped while CI on compute is off (0.46.10 ships it dark).
        Frame::NodeRoster(doc) => {
            if k2_core::compute::ci_enabled() {
                crate::compute_trust::on_node_roster(&node_id, doc)
            }
        }
        Frame::Goodbye(g) => audit("node", "goodbye", Some(&node_id), serde_json::json!({"reason": g.reason})),
        // Node admin (prd-k2-node-admin-v1). A node another server owns
        // gets no node admin from here (V52): an admin frame from it is
        // only recorded, never stored as this server's health or update.
        Frame::AdminResult(_) | Frame::UpdateState(_) | Frame::Health(_) if node_is_tenant(&node_id) => {
            audit("node", "tenant_admin_frame_dropped", Some(&node_id), serde_json::json!({"kind": f.kind()}))
        }
        Frame::AdminResult(r) => crate::compute_admin::on_admin_result(&node_id, r),
        Frame::UpdateState(u) => crate::compute_admin::on_update_state(&node_id, u),
        Frame::Health(h) => crate::compute_admin::on_health(&node_id, h),
        Frame::ArtifactChunk(c) => on_artifact_chunk(&node_id, c),
        Frame::ArtifactFailed(f) => on_artifact_failed(&node_id, f),
        Frame::QueueView(v) => on_queue_view(&node_id, v),
        Frame::CacheView(v) => on_cache_view(&node_id, v),
        // Protocol 7: package requests through the node.
        Frame::PkgRequestFwd(f) => crate::compute_pkg::on_fwd(&node_id, f),
        Frame::PkgRequestDone(r) => crate::compute_pkg::on_done(&node_id, r),
        // Protocol 10 (B2): the node's lineages for this server.
        Frame::LineageStatus(l) => on_lineage_status(&node_id, l),
        // Protocol 11: an iPhone session on a Mac node changed state.
        Frame::SimState(s) => crate::compute_sim::on_sim_state(&node_id, &s),
        other => log_debug!("[compute] node {node_id} sent {}", other.kind()),
    }
}

fn node_is_tenant(node_id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::node_by_id(&conn, node_id).is_some_and(|n| n.is_tenant())
}

// ── test seams (headless contract tests: a fake node session) ────────

/// The frames this server sends a fake node session ([`test_attach`]).
#[doc(hidden)]
pub struct TestConn {
    rx: mpsc::UnboundedReceiver<Out>,
}

impl TestConn {
    /// Every frame sent so far (drained).
    pub fn frames(&mut self) -> Vec<Frame> {
        let mut out = Vec::new();
        while let Ok(o) = self.rx.try_recv() {
            if let Out::Frame(f) = o {
                out.push(*f);
            }
        }
        out
    }
}

/// Test seam: a live session for `node_id` with `offer`, without a
/// socket. What this server sends it comes out of [`TestConn::frames`];
/// what the node "sends" goes in through [`test_frame`].
#[doc(hidden)]
pub fn test_attach(node_id: &str, offer: Offer) -> TestConn {
    let (tx, rx) = mpsc::unbounded_channel::<Out>();
    with_engine(|e| {
        e.next_conn += 1;
        let id = e.next_conn;
        e.conns.insert(
            node_id.to_string(),
            Conn {
                conn_id: id,
                tx,
                route: "loopback",
                offer: None,
                statement: None,
                lineages: None,
                bytes_in: Arc::new(AtomicU64::new(0)),
                bytes_out: Arc::new(AtomicU64::new(0)),
                last_in: Arc::new(AtomicI64::new(compute::now())),
            },
        );
    });
    let conn_id = with_engine(|e| e.conns.get(node_id).map(|c| c.conn_id)).unwrap_or(0);
    handle_frame(node_id, "loopback", conn_id, Frame::Offer(offer), &mut HashMap::new(), &mut HashSet::new());
    TestConn { rx }
}

/// Test seam: the fake node session is gone (offline).
#[doc(hidden)]
pub fn test_detach(node_id: &str) {
    with_engine(|e| e.conns.remove(node_id));
}

/// Test seam: one frame from the fake node, through the same handlers as
/// a live session (blocking).
#[doc(hidden)]
pub fn test_frame(node_id: &str, f: Frame) {
    let conn_id = with_engine(|e| {
        e.conns.get(node_id).map(|c| {
            c.last_in.store(compute::now(), Ordering::Relaxed);
            c.conn_id
        })
    })
    .unwrap_or(0);
    handle_frame(node_id, "loopback", conn_id, f, &mut HashMap::new(), &mut HashSet::new());
}

/// Test seam: wait (≤ `timeout`) until no secret release is in flight
/// (they run on their own threads, SE9).
#[doc(hidden)]
pub fn test_wait_releases(timeout: Duration) -> bool {
    let t0 = Instant::now();
    while RELEASES.load(Ordering::SeqCst) > 0 {
        if t0.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Secret releases running now (test seam).
static RELEASES: AtomicU64 = AtomicU64::new(0);

/// `secret_need` (SE9–SE12): on its own thread, so this connection's frame
/// loop never waits on the vault (SV6). The answer goes only to the
/// connection that asked (SV5); a node that reconnected meanwhile times
/// out and fails the attempt `secret_unavailable`.
/// Counts a release thread while it lives (test seam), panic or not.
struct ReleaseCount;

impl Drop for ReleaseCount {
    fn drop(&mut self) {
        RELEASES.fetch_sub(1, Ordering::SeqCst);
    }
}

fn on_secret_need(node_id: &str, conn_id: u64, n: frames::SecretNeed) {
    let node = node_id.to_string();
    RELEASES.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let _counted = ReleaseCount;
        // Only a job of the asking node takes a place (round 2, item 3: a
        // node can't burn another node's attempt). Then the caps (A-L1/L2):
        // one release in flight per (job, generation), one answer per
        // attempt; past that, dropped unanswered. The guard frees the
        // in-flight place even if the release panics.
        if !crate::compute_secrets::job_on_node(&node, &n.job_id) {
            return;
        }
        let Some(_place) = crate::compute_secrets::need_begin(&n) else { return };
        let r = crate::compute_secrets::release(&node, &n);
        let answer = match r {
            Ok((env, names, redactor)) => {
                crate::compute_secrets::belt_arm(&n.job_id, n.generation, redactor);
                Some((Frame::SecretEnv(env), Ok(names)))
            }
            Err(Some((code, message))) => Some((
                Frame::SecretRefused(frames::SecretRefused { job_id: n.job_id.clone(), generation: n.generation, code: code.to_string(), message: message.clone() }),
                Err((code, message)),
            )),
            // Not a job of this node: dropped, no answer and no k2.db row.
            Err(None) => None,
        };
        if let Some((frame, recorded)) = answer {
            crate::compute_secrets::record(&node, &n, &recorded);
            if !send_to_conn(&node, conn_id, frame) {
                log_debug!("[compute] secret answer for {} dropped: node {node} reconnected or left", n.job_id);
                if recorded.is_ok() {
                    crate::compute_secrets::belt_disarm(&n.job_id, n.generation);
                }
            }
            notify_change();
        }
    });
}

/// `git_cred_need` (protocol 8, GH#78): on its own thread like a secret
/// release (minting may call GitHub). Only a job of the asking node takes
/// a place; one release per (job, generation, repo) at a time; the answer
/// goes only to the connection that asked.
fn on_git_need(node_id: &str, conn_id: u64, n: frames::GitCredNeed) {
    let node = node_id.to_string();
    RELEASES.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let _counted = ReleaseCount;
        if !crate::compute_secrets::job_on_node(&node, &n.job_id) {
            return;
        }
        let Some(_place) = crate::compute_git::begin(&n) else { return };
        let answer = match crate::compute_git::release(&node, &n) {
            Ok((cred, kind, exp)) => Some((Frame::GitCred(cred), Ok((kind, exp)))),
            Err(Some((code, message))) => Some((
                Frame::GitCredRefused(frames::GitCredRefused { job_id: n.job_id.clone(), generation: n.generation, req: n.req, code: code.to_string(), message: message.clone() }),
                Err((code, message)),
            )),
            Err(None) => None,
        };
        if let Some((frame, recorded)) = answer {
            crate::compute_git::record(&node, &n, &recorded);
            if !send_to_conn(&node, conn_id, frame) {
                log_debug!("[compute] git token answer for {} dropped: node {node} reconnected or left", n.job_id);
            }
            notify_change();
        }
    });
}

/// Queue a frame on one connection only (same `conn_id`), never on a newer
/// one of the same node.
fn send_to_conn(node_id: &str, conn_id: u64, f: Frame) -> bool {
    let tx = with_engine(|e| e.conns.get(node_id).filter(|c| c.conn_id == conn_id).map(|c| c.tx.clone()));
    tx.is_some_and(|tx| tx.send(Out::Frame(Box::new(f))).is_ok())
}

fn flush_tally(job: &str, t: &LogTally) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::set_job_log(&conn, job, t.seq, t.bytes);
}

fn on_offer(node_id: &str, o: Offer) {
    let (before, tenant, after) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let before = store::node_by_id(&conn, node_id);
        // V52 first, from what this server already knew (review A-H1): a
        // node another server owns stays one whatever its offer says.
        let tenant = share::is_tenant(&o) || before.as_ref().is_some_and(store::NodeRow::is_tenant);
        store::store_offer(&conn, node_id, &o, compute::now());
        // The node is the truth for its share, but never for its role
        // upward: `store_share` keeps a tenant a tenant.
        store::store_share(&conn, node_id, o.share.as_ref(), compute::now());
        (before, tenant, store::node_by_id(&conn, node_id))
    };
    if let (Some(b), Some(a)) = (&before, &after) {
        // MT35: owned → tenant (an owner change on the node gave it to
        // another server). The only flip an offer can make.
        if b.role != a.role {
            crate::compute_admin::on_role_change(node_id, &b.role, a);
        }
        // MT36: the node says this server owns it now. Never taken at its
        // word: the person here is asked to take it over (in person).
        if a.owner_claim() && !b.owner_claim() {
            crate::compute_admin::on_owner_claim(a);
        }
    }
    // V52: a node another server owns never gets node admin from here
    // (no approval-key pin, no queued admin commands).
    let admin = !tenant && o.features.iter().any(|f| f == k2_core::compute::proto::admin::FEATURE_ADMIN);
    let offer_copy = admin.then(|| o.clone());
    let share_now = o.share.clone();
    let sim_now = o.sim.clone();
    with_engine(|e| {
        if let Some(c) = e.conns.get_mut(node_id) {
            c.offer = Some(o);
        }
    });
    // iPhone sessions the node no longer lists are gone (IR-7); the lane
    // re-probes from the offer just stored.
    crate::compute_sim::on_offer(node_id, sim_now.as_ref());
    // Node admin: pin the approval key, send approved commands.
    if let Some(o) = offer_copy {
        crate::compute_admin::on_offer(node_id, &o);
    }
    if let Some(b) = before {
        crate::compute_place::share_changed(&b, share_now.as_ref());
    }
    kick(node_id);
    notify_node(node_id);
}

// ── the node's queue view (`k2 compute queue`) ───────────────────────

/// `queue_get` answers being waited for, by request id.
static QUEUE_WAITERS: (Mutex<Option<HashMap<String, Option<QueueView>>>>, Condvar) = (Mutex::new(None), Condvar::new());

fn on_queue_view(node_id: &str, v: QueueView) {
    let (m, cv) = &QUEUE_WAITERS;
    let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
    match g.as_mut().and_then(|w| w.get_mut(&v.request_id)) {
        Some(slot) => {
            *slot = Some(v);
            cv.notify_all();
        }
        None => log_debug!("[compute] node {node_id}: queue_view nobody asked for"),
    }
}

/// Ask a node that offers `queue` for its queue as this server may see
/// it, and wait up to `timeout` for the answer.
pub fn queue_get(node_id: &str, timeout: Duration) -> Result<QueueView, (&'static str, String)> {
    let request_id = crypto::random_id().map_err(|e| ("internal", e))?;
    let (m, cv) = &QUEUE_WAITERS;
    m.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(request_id.clone(), None);
    let sent = send_to(node_id, Frame::QueueGet(pshare::QueueGet { request_id: request_id.clone() }));
    let deadline = Instant::now() + timeout;
    let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        if let Some(Some(v)) = g.as_ref().and_then(|w| w.get(&request_id)) {
            let v = v.clone();
            g.as_mut().map(|w| w.remove(&request_id));
            return Ok(v);
        }
        let now = Instant::now();
        if !sent || now >= deadline {
            g.as_mut().map(|w| w.remove(&request_id));
            return Err(if sent {
                ("queue_timeout", "the node didn't answer with its queue in time; try again".to_string())
            } else {
                (compute::codes::NODE_OFFLINE, "the node is offline".to_string())
            });
        }
        g = cv.wait_timeout(g, deadline - now).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
    }
}

fn on_log(tallies: &mut HashMap<(String, u32), LogTally>, l: LogChunk) {
    let Ok(data) = crypto::unb64(&l.data) else { return };
    if data.len() > frames::MAX_LOG_CHUNK {
        return;
    }
    // The belt (secret-env SE24): a released attempt's chunks are
    // redacted here too, per chunk, before anything is stored.
    let data = crate::compute_secrets::belt(&l.job_id, l.generation, &data).unwrap_or(data);
    // The generation is checked against the job row lazily (a stale
    // attempt's chunks land in that attempt's own file).
    match logs::append(&l.job_id, l.generation as i64, l.seq, l.stream, &data) {
        Ok(true) => {
            let t = tallies.entry((l.job_id.clone(), l.generation)).or_insert(LogTally { seq: 0, bytes: 0, flushed: Instant::now() });
            t.seq = l.seq;
            t.bytes += data.len() as u64;
            if t.flushed.elapsed() > Duration::from_secs(1) {
                t.flushed = Instant::now();
                flush_tally(&l.job_id, t);
            }
            // That job's followers only: a chunk is never every long-poll's
            // business (0.46.17: each chunk woke them all).
            notify_job(&l.job_id);
        }
        Ok(false) => {}
        Err(e) => log_debug!("[compute] log append {}: {e}", l.job_id),
    }
}

/// The node's own times for one observation (CE-5, CE-A6): `at` = when the
/// node says the state changed (a live `state` frame's `at`; a snapshot
/// row's `ended_at` or `started_at`), `started_at` = the node's start time
/// when the observation carries it (a snapshot row).
#[derive(Debug, Clone, Copy, Default)]
struct NodeTimes {
    at: Option<i64>,
    started_at: Option<i64>,
}

/// CE-5: the node's clock minus this server's, when known: a shared node's
/// share view, else its last health frame (sent as soon as it is taken, so
/// the node's `at` minus the time it arrived), no older than an hour.
fn node_skew(conn: &rusqlite::Connection, node_id: &str) -> Option<i64> {
    let n = store::node_by_id(conn, node_id)?;
    if let Some(s) = n.share.as_ref().and_then(|v| v.skew_secs) {
        return Some(s);
    }
    let (at, h) = compute::admin::health(conn, node_id)?;
    (h.at > 0 && compute::now() - at <= 3600).then_some(h.at - at)
}

/// Apply one node observation of a job (live `state` or a snapshot row).
/// `queue`: the node's position for a job in its queue (protocol 3).
#[allow(clippy::too_many_arguments)]
fn apply_observation(
    node_id: &str,
    job_id: &str,
    generation: u32,
    state: JobState,
    reason: Option<&str>,
    detail: Option<&str>,
    exit: Option<&frames::ExitInfo>,
    src: Option<&frames::SrcRan>,
    queue: Option<&pshare::QueuePos>,
    times: NodeTimes,
) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(job) = store::job_by_id(&conn, job_id) else { return };
    if job.node_id != node_id || job.generation != generation as i64 {
        return; // another node, or a stale attempt
    }
    if job.is_terminal() {
        return;
    }
    let now = compute::now();
    let asked = job.reason.as_deref();
    // 0.46.18: a run ended for a CI job is queued again as the same job.
    if crate::compute_displace::owes_requeue(asked, state) {
        drop(conn);
        crate::compute_displace::requeue(job_id);
        return;
    }
    // ── a shared node's queue (protocol 3) ──
    if state == JobState::Queued && reason == Some(pshare::codes::NODE_QUEUED) {
        // The node took the job into its queue: it stays `assigned` here
        // and every view shows it as queued, at the node's position. A
        // cancel or withdraw still owed keeps its marker until the node
        // answers it.
        let keep = asked == Some("cancel_requested") || pending::any(asked);
        let _ = store::mark_node_queued(&conn, job_id, job.generation, queue, (!keep).then_some(pshare::codes::NODE_QUEUED), now);
        return;
    }
    if state == JobState::Cancelled {
        // V46: the node gave a queued job back (`withdrawn`, or
        // `superseded` by the resume rule). That is never the job's end
        // here unless someone asked to cancel it: it goes to the move path.
        let user_cancel = asked == Some("cancel_requested") || asked == Some(pending::CANCEL);
        let given_back = matches!(reason, Some(pshare::codes::WITHDRAWN) | Some(pshare::codes::SUPERSEDED))
            || matches!(asked, Some(pending::WITHDRAW) | Some(pending::TIMEOUT) | Some(pending::RESEND) | Some(pending::PULL));
        if given_back && !user_cancel {
            drop(conn);
            return given_back_job(node_id, &job);
        }
    }
    if state == JobState::Queued {
        // The node refused the assign. A cancel already asked for ends it
        // here (the node never started it, so it would answer that Cancel
        // with `unknown`, and re-queueing would run it later).
        if asked == Some("cancel_requested") || asked == Some(pending::CANCEL) {
            // `--supersede`: a newer job replaced it (prd-compute-job-tiers-v1).
            let (end, end_detail) = replaced_end(&job, asked).unwrap_or(("cancelled", None));
            let _ = store::set_job_state(&conn, job_id, JobState::Cancelled, Some(end), end_detail.as_deref(), now);
            store::record_event(
                &conn,
                "node",
                "job_end",
                Some(node_id),
                Some(&job.workspace_id),
                Some(job_id),
                serde_json::json!({"state": "cancelled", "reason": end, "refused": reason}),
            );
            drop(conn);
            finalize(job_id);
            return;
        }
        // Otherwise it waits for a fresh offer (a refusal is never in the
        // node's ledger, so the same attempt may be sent again).
        let _ = store::set_job_state(&conn, job_id, JobState::Queued, reason, detail, now);
        store::clear_node_queued(&conn, job_id);
        return;
    }
    if job.node_queued {
        // Started (or ended): it left the node's queue.
        store::clear_node_queued(&conn, job_id);
    }
    // Keep a pending cancel visible until the node reports the end.
    let keep_cancel = asked == Some("cancel_requested") && !state.is_terminal();
    let keep_displace = asked == Some(crate::compute_displace::DISPLACE_REQUESTED) && !state.is_terminal();
    // V57: a cancel without --force (or a withdraw) lost the race with the
    // start: the node left the job running and said so.
    let lost_race = asked == Some(pending::CANCEL) && !state.is_terminal();
    if lost_race {
        store::record_event(&conn, "node", "job_cancel_lost", Some(node_id), Some(&job.workspace_id), Some(job_id), serde_json::json!({"state": state.as_str()}));
    }
    let reason = if keep_cancel {
        Some("cancel_requested")
    } else if keep_displace {
        Some(crate::compute_displace::DISPLACE_REQUESTED)
    } else if lost_race {
        Some(pshare::codes::JOB_STARTED)
    } else {
        reason
    };
    // A shared node ends a queued job by itself when this server's share
    // ends or is revoked: a result (never retried), said plainly.
    let ended_by_node = match (state, reason) {
        (JobState::Cancelled, Some(pshare::codes::SHARE_EXPIRED)) => Some("this server's share on the node has ended (the node's owner can extend it)"),
        (JobState::Cancelled, Some(pshare::codes::SHARE_REVOKED)) => Some("the node's owner removed this server from the node"),
        _ => None,
    };
    let detail = detail.or(ended_by_node);
    // `--supersede`: the node confirmed our "only if not started" cancel of
    // a job a newer one replaced: it ends `replaced`, not `cancelled`.
    let replaced = if state == JobState::Cancelled { replaced_end(&job, asked) } else { None };
    let replaced_detail = replaced.as_ref().and_then(|(_, d)| d.clone());
    let (reason, detail) = match &replaced {
        Some((r, _)) => (Some(*r), replaced_detail.as_deref()),
        None => (reason, detail),
    };
    // A job someone asked to cancel that comes back interrupted (the node
    // restarted, rebooted or lost it) or unknown ends `cancelled`: that is
    // what was asked, and it is never sent again (rig4, 2026-10-21: two
    // cancelled jobs whose ends a full disk lost came back
    // `interrupted/node_restart` and were re-dispatched).
    let cancel_owed = asked == Some("cancel_requested");
    let interrupted_detail;
    let (state, reason, detail) = if cancel_owed && matches!(state, JobState::Interrupted | JobState::Unknown) {
        interrupted_detail = format!("cancelled as asked; the node then reported {}{}", state.as_str(), reason.map(|r| format!("/{r}")).unwrap_or_default());
        (JobState::Cancelled, Some("cancelled"), Some(interrupted_detail.as_str()))
    } else {
        (state, reason, detail)
    };
    // CE-5: a start or an end is stamped with the node's own time when its
    // clock can be trusted (one clock per job), so a job that ended while
    // this server slept doesn't gain the sleep. Clamped: ended >= started
    // >= assigned.
    let mut stamp = now;
    let mut ctl = job.ctl.clone();
    if let Some(at) = times.at.filter(|_| state == JobState::Running || state.is_terminal()) {
        let (t, clock, late) = compute::result::node_time(at, now, node_skew(&conn, node_id));
        let clock = match ctl.clock.as_deref() {
            Some("server") => "server",
            _ => clock,
        };
        if clock == "node" {
            let floor = if state == JobState::Running { job.assigned_at } else { job.started_at.or(job.assigned_at) };
            stamp = t.max(floor.unwrap_or(i64::MIN));
            if state.is_terminal() {
                // A snapshot that only now says it started: the node's start.
                if job.started_at.is_none() {
                    if let Some(s) = times.started_at {
                        let s = compute::result::node_time(s, now, Some(0)).0.max(job.assigned_at.unwrap_or(i64::MIN)).min(stamp);
                        store::set_job_times(&conn, job_id, Some(s), None);
                    }
                }
                if let Some(l) = late {
                    ctl.reported_late_secs = Some(l);
                    ctl.heard_at = Some(now);
                }
            }
        }
        ctl.clock = Some(clock.to_string());
    }
    let _ = store::set_job_state(&conn, job_id, state, reason, detail, stamp);
    if ctl != job.ctl {
        let _ = store::set_job_ctl(&conn, job_id, &ctl);
    }
    // The job's own event stream (`k2 compute events`): its first start.
    if state == JobState::Running && job.started_at.is_none() {
        store::record_event(&conn, "node", "job_start", Some(node_id), Some(&job.workspace_id), Some(job_id), serde_json::json!({"attempt": job.attempt, "at": stamp}));
    }
    if let Some(s) = src {
        store::set_job_src(&conn, job_id, &s.commit, &s.tree);
    }
    if let Some(x) = exit {
        store::set_job_exit(&conn, job_id, x.code, x.signal);
    }
    if !state.is_terminal() {
        return;
    }
    store::set_job_log(&conn, job_id, logs::last_seq(job_id, job.generation), 0);
    store::record_event(
        &conn,
        "node",
        "job_end",
        Some(node_id),
        Some(&job.workspace_id),
        Some(job_id),
        serde_json::json!({"state": state.as_str(), "reason": reason, "exit": exit.and_then(|x| x.code)}),
    );
    drop(conn);
    // Infrastructure failures retry (with backoff, on another node for
    // `--any`); results never do. A retried job gets no message yet. A job
    // whose cancel was asked for (slice A) is never retried.
    if !cancel_owed && crate::compute_place::after_attempt(job_id) {
        return;
    }
    finalize(job_id);
}

/// A shared node gave a queued job back (`cancelled/withdrawn`, or
/// `superseded`): it never started there. V46: requeue it under a NEW
/// generation, with no retry used, no failed attempt and no health
/// strike, then move it (`--any`) or send it again. A withdraw for
/// `--queue-timeout` fails it instead.
fn given_back_job(node_id: &str, job: &store::JobRow) {
    let now = compute::now();
    if job.reason.as_deref() == Some(pending::TIMEOUT) {
        let limit = job.ctl.queue_timeout_secs.unwrap_or(0);
        let detail = format!(
            "not started within {} (it waited in the node's queue{})",
            compute::message::duration(limit),
            job.node_blocked_by.as_deref().map(|b| format!(": {}", share::blocked_words(b))).unwrap_or_default()
        );
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = store::set_job_state(&conn, &job.id, JobState::Failed, Some("queue_timeout"), Some(&detail), now);
            store::clear_node_queued(&conn, &job.id);
            store::record_event(&conn, "controller", "job_queue_timeout", Some(node_id), Some(&job.workspace_id), Some(&job.id), serde_json::json!({"nodeQueued": true}));
        }
        finalize(&job.id);
        notify_change();
        return;
    }
    // L5 / retier (prd-compute-job-tiers-v2 T24): a re-send to the same
    // node with a fresh plan. Requeued under a new generation (the queue
    // clock, `ctl.queued_at`, is kept: `--queue-timeout` still counts from
    // submit), never moved, never a V71 withdraw, no health strike; the
    // next pass sends it again, oldest first.
    if job.reason.as_deref() == Some(pending::RESEND) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if store::requeue_new_generation(&conn, &job.id, job.generation, RESENT) != Ok(true) {
            return;
        }
        store::record_event(
            &conn,
            "controller",
            "resend",
            Some(node_id),
            Some(&job.workspace_id),
            Some(&job.id),
            serde_json::json!({"generation": job.generation, "newGeneration": job.generation + 1}),
        );
        drop(conn);
        kick(node_id);
        notify_change();
        return;
    }
    // `k2 compute move` pulled it back (0.46.17): placed again, or to the
    // node it names.
    if job.reason.as_deref() == Some(pending::PULL) {
        crate::compute_move::pulled_back(node_id, job);
        notify_change();
        return;
    }
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if store::requeue_new_generation(&conn, &job.id, job.generation, "withdrawn") != Ok(true) {
            return;
        }
        store::record_event(
            &conn,
            "controller",
            "withdraw",
            Some(node_id),
            Some(&job.workspace_id),
            Some(&job.id),
            serde_json::json!({"generation": job.generation, "newGeneration": job.generation + 1, "asked": job.reason}),
        );
        store::job_by_id(&conn, &job.id)
    };
    // The hold on the node it was meant for ends: it moves there (or to
    // another node that can start it now) or it bounces.
    crate::compute_place::drop_hold(&job.id);
    if let Some(r) = row.filter(|r| r.ctl.any.is_some()) {
        // Given back by a node its owner paused or drains: any node where
        // it can wait its turn will do (as the sweeper's hard moves).
        let held = crate::compute_place::node_held(node_id);
        if crate::compute_place::try_move(&r, &[], held.is_some(), held.unwrap_or("withdrawn")).is_some() {
            return;
        }
        // A bounce: back into its node's queue; the mover tries again
        // after its back-off (share::withdraw_wait), with no lifetime cap.
        let wait = share::withdraw_wait(r.withdraws, r.withdrawn_at, compute::now());
        let detail = format!("tried to move it to a node that could start it now; that node filled first; next try in {wait}s");
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::set_job_reason(&conn, &r.id, Some("withdrawn"), Some(&detail));
        store::record_event(
            &conn,
            "controller",
            "withdraw_bounced",
            Some(node_id),
            Some(&r.workspace_id),
            Some(&r.id),
            serde_json::json!({"bounces": r.withdraws, "retryInSecs": wait}),
        );
    }
    kick(node_id);
    notify_change();
}

/// A "give it back" ask the node hasn't answered in
/// [`share::ASK_RESEND_SECS`]: send it once more (the node answers from
/// its ledger, so a second ask is safe). True when it went out.
pub fn ask_again(node_id: &str, j: &store::JobRow, ask: &store::NodeAsk, now: i64) -> bool {
    let sent = send_cancel_if_not_started(node_id, &j.id, j.generation, pending::frame_reason(&ask.marker));
    if sent {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::stamp_node_ask(&conn, &j.id, j.generation, &ask.marker, ask.at, true);
        store::record_event(
            &conn,
            "controller",
            "withdraw_asked_again",
            Some(node_id),
            Some(&j.workspace_id),
            Some(&j.id),
            serde_json::json!({"generation": j.generation, "asked": ask.marker, "waitedSecs": now - ask.at}),
        );
    }
    sent
}

/// A "give it back" ask the node never answered within
/// [`share::ASK_SETTLE_SECS`] while it stayed connected (the answer was
/// lost on a busy node, or the session stopped delivering): the
/// controller settles it itself, so a job is never stuck `assigned`.
///
/// - **The fence:** the job moves to a new generation (a CAS on
///   `(job, generation)`), so every later frame of the old attempt is
///   ignored, and a late start of it gets a stop ([`stop_stale`]).
/// - The node gets a forced `superseded` cancel for the old attempt (a
///   queued one ends; a started one stops).
/// - A session that sent nothing at all since the ask is closed: the node
///   reconnects, and the welcome lists only what this server still runs
///   there (V47), so the old attempt can't start.
/// - Then the job goes where the ask meant it to: a move (`--any`) to a
///   node that can take it, a pull to the node asked, a re-send to the same
///   node with the fresh plan, a queue timeout fails it. No retry is used
///   and there is no health strike.
///
/// A person's no-force cancel (`cancel_if_queued`) is never settled for
/// them: the job says how to end it (`--force`).
pub fn settle_unanswered(node_id: &str, j: &store::JobRow, ask: &store::NodeAsk, now: i64) {
    let short = compute::message::short(&j.id).to_string();
    let quiet = last_frame_at(node_id).is_none_or(|t| t < ask.at);
    let name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, node_id).map(|n| n.name).unwrap_or_else(|| node_id.to_string())
    };
    if ask.marker == pending::CANCEL {
        let detail = format!(
            "{name} hasn't answered the cancel in {}; {CLI_NAME} compute cancel {short} --force stops it",
            k2_core::compute::attempts::ask_settle_words()
        );
        if j.detail.as_deref() != Some(detail.as_str()) {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::set_job_reason(&conn, &j.id, Some(pending::CANCEL), Some(&detail));
            store::record_event(&conn, "controller", "cancel_unanswered", Some(node_id), Some(&j.workspace_id), Some(&j.id), serde_json::json!({"generation": j.generation}));
        }
        if quiet {
            close_session(node_id);
        }
        notify_change();
        return;
    }
    let generation = j.generation;
    let waited = now - ask.at;
    let timeout = ask.marker == pending::TIMEOUT;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Still this ask, unanswered (an answer that landed since wins).
        let Some(cur) = store::job_by_id(&conn, &j.id) else { return };
        if cur.generation != generation || cur.state != "assigned" || !cur.node_queued || cur.reason.as_deref() != Some(ask.marker.as_str()) {
            return;
        }
        if timeout {
            let limit = cur.ctl.queue_timeout_secs.unwrap_or(0);
            let detail = format!(
                "not started within {} (it waited in {name}'s queue, and {name} didn't answer the request to give it back; it is told not to run it)",
                compute::message::duration(limit)
            );
            if store::set_job_state_if(&conn, &j.id, "assigned", JobState::Failed, Some("queue_timeout"), Some(&detail), now) != Ok(true) {
                return;
            }
            store::clear_node_queued(&conn, &j.id);
            store::record_event(
                &conn,
                "controller",
                "job_queue_timeout",
                Some(node_id),
                Some(&j.workspace_id),
                Some(&j.id),
                serde_json::json!({"nodeQueued": true, "unanswered": true, "waitedSecs": waited}),
            );
        } else {
            if store::requeue_new_generation(&conn, &j.id, generation, k2_core::compute::attempts::next::WITHDRAW_UNANSWERED) != Ok(true) {
                return;
            }
            store::record_event(
                &conn,
                "controller",
                "withdraw_unanswered",
                Some(node_id),
                Some(&j.workspace_id),
                Some(&j.id),
                serde_json::json!({"generation": generation, "newGeneration": generation + 1, "asked": ask.marker, "waitedSecs": waited, "sessionClosed": quiet}),
            );
        }
        // For the node's health view: it owed an answer it never gave.
        store::record_event(&conn, "controller", "node_ask_unanswered", Some(node_id), None, None, serde_json::json!({"job": j.id, "asked": ask.marker}));
        store::job_by_id(&conn, &j.id)
    };
    // In this order on the node's one channel: the stop of the old attempt
    // goes before anything this job sends it next (a re-send's assign).
    send_superseded(node_id, &j.id, generation as u32);
    if quiet {
        close_session(node_id);
    }
    crate::compute_place::drop_hold(&j.id);
    let Some(row) = row else { return };
    if timeout {
        finalize(&j.id);
        notify_change();
        return;
    }
    match ask.marker.as_str() {
        // `k2 compute move` asked for it: to the node asked, or placed again.
        pending::PULL => crate::compute_move::place_pulled(node_id, j),
        // A re-send goes back to the same node with the fresh plan.
        pending::RESEND => kick(node_id),
        // A move: to a node that can take it now (any node where it can
        // wait, when its node is paused or draining); else it waits on
        // this server, and the sweeper moves it when one can.
        _ => {
            let held = crate::compute_place::node_held(node_id);
            let moved = row.ctl.any.is_some()
                && crate::compute_place::try_move(&row, &[], held.is_some(), k2_core::compute::attempts::next::WITHDRAW_UNANSWERED).is_some();
            if !moved {
                kick(node_id);
            }
        }
    }
    notify_change();
}

/// The reason a re-sent job carries while it is back on this server.
pub const RESENT: &str = "resent";

/// Re-send (prd-compute-job-tiers-v2 L5, T24): ask the node to give back
/// every job of `workspace_id` that waits in `node_id`'s queue (only if not
/// started), so the next pass sends each again with a fresh plan (the
/// grant's current cap, a new tier). `only`: just these job ids (retier).
/// Oldest first, so the workspace keeps its own order. A job the node
/// already started answers its real state and stays (V57). Returns how many
/// were asked. Works with 0.46.4/0.46.5 nodes as they are (the existing
/// withdraw cancel).
pub fn resend_queued(node_id: &str, workspace_id: &str, only: Option<&[String]>) -> usize {
    let jobs: Vec<store::JobRow> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_queued_jobs(&conn)
            .into_iter()
            .filter(|j| j.node_id == node_id && j.workspace_id == workspace_id)
            .filter(|j| only.is_none_or(|ids| ids.contains(&j.id)))
            // Already waiting for the node's answer (a cancel, a move, a
            // timeout, an earlier re-send): leave it.
            .filter(|j| !pending::any(j.reason.as_deref()) && j.reason.as_deref() != Some("cancel_requested"))
            .collect()
    };
    let mut asked = 0;
    for j in jobs {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::set_pending_ask(&conn, &j.id, j.generation, pending::RESEND, j.detail.as_deref(), compute::now());
            store::record_event(&conn, "controller", "resend_asked", Some(node_id), Some(&j.workspace_id), Some(&j.id), serde_json::json!({"generation": j.generation}));
        }
        if send_cancel_if_not_started(node_id, &j.id, j.generation, frames::CANCEL_WITHDRAW) {
            asked += 1;
        } else {
            // Not sent (the node just dropped): the reattach's welcome
            // repeats the withdraw (pending markers survive a reconnect).
            log_debug!("[compute] resend {}: node {node_id} not attached; the withdraw goes out on reattach", j.id);
        }
    }
    if asked > 0 {
        notify_change();
    }
    asked
}

/// A job reached its end: message the requesting session once (detached).
pub fn finalize(job_id: &str) {
    // A shard reports to its split run, never to the session: the run
    // sends one message when its last shard ends.
    let parent = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::job_by_id(&conn, job_id).and_then(|j| j.ctl.shard.clone().filter(|_| j.is_terminal()).map(|s| s.parent))
    };
    if let Some(p) = parent {
        crate::compute_shards::child_ended(&p);
        return;
    }
    let (job, node_name, ws_path) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(job) = store::job_by_id(&conn, job_id) else { return };
        if job.ctl.shard.is_some() {
            return;
        }
        // Detached jobs always get a message. An attached job gets one too
        // when nobody is following its logs any more (the agent's shell
        // tool timed out and killed `k2 compute run`): otherwise its result
        // would only ever be found by polling. A queue timeout always
        // reaches someone (CE-12, CE-A9): its session, else the workspace's
        // inbox (owner-token and script submits have no session).
        let queue_timeout = job.state == "failed" && job.reason.as_deref() == Some("queue_timeout");
        let wants = job.detach || queue_timeout || (job.session_id.is_some() && !follower_recent(&job.id));
        // A job its requester cancelled: they know how it ended.
        let wants = wants && !(job.state == "cancelled" && job.ctl.cancelled_by_requester);
        if !job.is_terminal() || !wants || job.notified_at.is_some() {
            return;
        }
        store::mark_notified(&conn, job_id, compute::now());
        // prd-compute-blacksmith-class-v1 BK-10: a CI check job (the engine's
        // `<ws>/ci-<run>/ci`) sends no `[compute]` note, a superseded one no
        // "cancelled" note: its run's one `[ci]` message covers it. Only
        // while the CI engine runs (CI on compute on); off, the note goes as
        // before.
        if compute::ci_enabled() && job.submitter.as_deref().is_some_and(k2_core::ci::is_check_submitter) {
            return;
        }
        let node_name = store::node_by_id(&conn, &job.node_id).map(|n| n.name).unwrap_or_else(|| job.node_id.clone());
        let ws_path = k2_core::db::schema::Project::get(&conn, &job.workspace_id).ok().map(|p| p.path);
        (job, node_name, ws_path)
    };
    let secs = match (job.started_at.or(job.assigned_at), job.ended_at) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let tests = compute::result::outputs(&job).and_then(|o| o.tests);
    // CE-4: the Rust version the job ran, when Rust was a need.
    let rust_need = job.plan().is_some_and(|p| p.needs.iter().any(|n| n.starts_with("rust@") || n == "rust"));
    let rustc = rust_need
        .then(|| compute::result::tools(&job))
        .and_then(|t| t.get("versions").and_then(|v| v.get("rustc")).and_then(|r| r.as_str()).map(|r| if r.starts_with("rustc") { r.to_string() } else { format!("rustc {r}") }));
    // A finished run: what to pass as `--expect` next time (its own run
    // time, from its real start, as the history counts it).
    let next_expect = (job.state == "done")
        .then(|| job.started_at.zip(job.ended_at).map(|(s, e)| compute::estimate::expect_flag(e - s)))
        .flatten();
    let extra = compute::message::Extra {
        next_expect: next_expect.as_deref(),
        // Only the controller's own words for a queue timeout's wait.
        detail: job.detail.as_deref().filter(|_| job.reason.as_deref() == Some("queue_timeout")),
        late_secs: job.ctl.reported_late_secs,
        rustc: rustc.as_deref(),
        // A stall: which rule fired, in this server's words.
        stall: (job.reason.as_deref() == Some("stalled")).then(|| compute::proto::stall::words_for(job.detail.as_deref())),
    };
    let text = if job.ctl.shards.is_empty() {
        compute::message::completion_text(&job.id, &node_name, &job.state, job.exit_code, job.signal, job.reason.as_deref(), secs, tests.as_ref(), &extra)
    } else {
        compute::message::shards_completion_text(
            &job.id,
            job.ctl.shards.len(),
            &job.state,
            job.exit_code,
            job.signal,
            job.reason.as_deref(),
            secs,
            tests.as_ref(),
        )
    };
    let session = job.session_id.clone();
    let id = job.id.clone();
    // In the daemon's runtime: a wake spawns the agent's session (`crate::rt`).
    let spawned = crate::rt::spawn("compute-done", move || deliver_completion(&id, session.as_deref(), ws_path.as_deref(), &text));
    if let Err(e) = spawned {
        k2_core::log_debug!("[compute] job {} completion not delivered: {e}", job.id);
    }
}

/// Live message to the requesting session, else the workspace inbox.
fn deliver_completion(job_id: &str, session: Option<&str>, ws_path: Option<&str>, text: &str) {
    deliver(&format!("compute job {} ended", compute::message::short(job_id)), job_id, session, ws_path, text)
}

/// Live message to a job's session, else the workspace inbox (`title`).
pub(crate) fn deliver(title: &str, job_id: &str, session: Option<&str>, ws_path: Option<&str>, text: &str) {
    if let Some(sid) = session.filter(|s| !s.is_empty()) {
        if test_sink(sid, text) {
            return;
        }
        let r = crate::workspace_msg::deliver_live(sid, text, "compute", "", true, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
        if r.success {
            return;
        }
    }
    if let Some(p) = ws_path {
        if let Err(e) = k2_core::inbox::compose(std::path::Path::new(p), title, text, None, Some("compute"), Some("compute")) {
            log_debug!("[compute] inbox fallback for {job_id}: {e}");
        }
    }
}

// ── the stall warning (CE-10, CE-A21) ────────────────────────────────

/// When this server last saw a job attempt print (its log file's last
/// write; the start when it printed nothing), unix seconds.
pub fn last_output_at(j: &store::JobRow) -> Option<i64> {
    let written = std::fs::metadata(logs::path(&j.id, j.generation))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    match (written, j.started_at) {
        (Some(w), Some(s)) => Some(w.max(s)),
        (w, s) => w.or(s),
    }
}

/// When the warning goes out: 5 minutes before the stall limit, or at
/// half of it when that is shorter.
pub fn stall_warn_after(stall_secs: i64) -> i64 {
    stall_secs - 300.min(stall_secs / 2)
}

/// The warning's words (controller-made; no log text).
pub fn stall_warning_text(job_id: &str, quiet_secs: i64, stall_secs: i64, cpu_rule: bool) -> String {
    let id = compute::message::short(job_id);
    let ends = if cpu_rule {
        format!("it ends at {} of silence unless it is using CPU", compute::message::duration(stall_secs))
    } else {
        format!("it ends at {} of silence", compute::message::duration(stall_secs))
    };
    format!(
        "[compute] job {id} has printed nothing for about {}; {ends}. A quiet job that is still working: pass --stall-timeout off (or a longer one) next time. {CLI_NAME} compute get {id}",
        compute::message::duration(quiet_secs)
    )
}

/// This server's own awake clock for the stall watch: a gap of over a
/// minute between sweeps means it slept, and no output could arrive.
static STALL_AWAKE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static STALL_LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// One `[compute]` warning per attempt before a quiet job's stall limit
/// ends it (to its session, else the workspace inbox). Works with every
/// node: the node enforces the limit (`plan.stall_secs`), this server only
/// watches the log it relays. Silence is counted from the later of the
/// last output, the start and this server waking, and only while the node
/// is attached, so a sleep or a cut-off never warns.
pub fn sweep_stalls(now: i64) {
    // Every 15 s is plenty for a warning minutes ahead.
    let last = STALL_LAST.load(Ordering::Relaxed);
    if last != 0 && (0..15).contains(&(now - last)) {
        return;
    }
    STALL_LAST.store(now, Ordering::Relaxed);
    if last == 0 || now - last > 60 {
        STALL_AWAKE.store(now, Ordering::Relaxed);
    }
    let awake = STALL_AWAKE.load(Ordering::Relaxed);
    let running = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_jobs(&conn, &store::JobFilter { state: Some("running"), limit: 500, ..Default::default() })
    };
    for j in running {
        let Some(stall) = j.plan().and_then(|p| p.stall_secs).map(|s| s as i64).filter(|s| *s > 0) else { continue };
        if j.ctl.stall_warned_gen == Some(j.generation) || !is_online(&j.node_id) {
            continue;
        }
        let Some(since) = last_output_at(&j) else { continue };
        let quiet = now - since.max(awake);
        if quiet < stall_warn_after(stall) || quiet >= stall {
            continue;
        }
        let cpu_rule = live_view(&j.node_id).2.is_some_and(|o| o.features.iter().any(|f| f == "stall-cpu"));
        let (session, ws_path) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            // Once per attempt, decided under the lock on a fresh row.
            let Some(row) = store::job_by_id(&conn, &j.id) else { continue };
            if row.generation != j.generation || row.state != "running" || row.ctl.stall_warned_gen == Some(row.generation) {
                continue;
            }
            let mut ctl = row.ctl.clone();
            ctl.stall_warned_gen = Some(row.generation);
            if store::set_job_ctl(&conn, &row.id, &ctl).is_err() {
                continue;
            }
            store::record_event(&conn, "controller", "job_stall_warning", Some(&row.node_id), Some(&row.workspace_id), Some(&row.id), serde_json::json!({"quietSecs": quiet, "stallSecs": stall}));
            (row.session_id.clone(), k2_core::db::schema::Project::get(&conn, &row.workspace_id).ok().map(|p| p.path))
        };
        let text = stall_warning_text(&j.id, quiet, stall, cpu_rule);
        let id = j.id.clone();
        let title = format!("compute job {} is quiet", compute::message::short(&j.id));
        if let Err(e) = crate::rt::spawn("compute-stall", move || deliver(&title, &id, session.as_deref(), ws_path.as_deref(), &text)) {
            log_debug!("[compute] stall warning for {} not delivered: {e}", j.id);
        }
    }
}

/// Test seam: a session id registered here receives completion texts
/// instead of a real PTY (headless contract tests).
static TEST_SINK: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

// Used by the lib's integration tests, not the binary.
#[allow(dead_code)]
pub fn test_sink_register(session: &str) {
    TEST_SINK.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(session.to_string(), Vec::new());
}

#[allow(dead_code)]
pub fn test_sink_take(session: &str) -> Vec<String> {
    TEST_SINK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_mut()
        .and_then(|m| m.get_mut(session).map(std::mem::take))
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn test_sink_peek(session: &str) -> Vec<String> {
    TEST_SINK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .and_then(|m| m.get(session).cloned())
        .unwrap_or_default()
}

fn test_sink(session: &str, text: &str) -> bool {
    let mut g = TEST_SINK.lock().unwrap_or_else(|p| p.into_inner());
    match g.as_mut().and_then(|m| m.get_mut(session)) {
        Some(v) => {
            v.push(text.to_string());
            true
        }
        None => false,
    }
}

/// Keep a terminal attempt's outputs (artifacts + tests). Only for this
/// node and the attempt's own generation; capped so a node can't flood
/// the row.
fn store_outputs(node_id: &str, job_id: &str, generation: u32, mut o: Outputs) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(job) = store::job_by_id(&conn, job_id) else { return };
    if job.node_id != node_id || job.generation != generation as i64 {
        // An earlier attempt's files, reported after this server ended it
        // (its node was offline then): kept on that attempt's record.
        if store::set_attempt_outputs(&conn, job_id, node_id, generation as i64, o.capped()) {
            log_debug!("[compute] job {job_id}: {node_id} reported generation {generation}'s files late; kept on that attempt");
        }
        return;
    }
    // O2 (prd-compute-blacksmith-class-v1 §4.5.1, `job-stats`): the series
    // goes to its own table (`k2 compute stats`); the summary stays small.
    if let Some(s) = o.stats.take() {
        if let Err(e) = k2_core::compute::job_stats::put(&conn, job_id, generation as i64, &job.workspace_id, node_id, &s, compute::now()) {
            log_debug!("[compute] job {job_id}: stats not kept: {e}");
        }
    }
    if let Ok(text) = serde_json::to_string(&o.capped()) {
        store::set_job_outputs(&conn, job_id, generation as i64, &text);
    }
}

/// V27 (C3b): is this attempt a secret job's on a node this server doesn't
/// own, ended with kept artifacts, on a node that takes `artifact_delete`?
/// Then the controller fetches every artifact now and has the node delete
/// its copy ([`secret_artifacts_fetch_then_delete`]): a secret a build
/// baked in never sits on another owner's disk longer than the fetch.
pub fn secret_artifacts_due(job: &store::JobRow, node: &store::NodeRow, offer: Option<&Offer>) -> Option<Vec<ArtifactInfo>> {
    // CI on compute's (0.46.10 ships it dark): off, artifacts stay on the
    // node until its own expiry, exactly as in 0.46.9.
    if !compute::ci_enabled() {
        return None;
    }
    let secret = !job.ctl.secrets.is_empty() || job.plan().is_some_and(|p| !p.secret_env.is_empty());
    if !secret || node.owned_for_secrets() || job.node_id != node.id {
        return None;
    }
    if !offer.is_some_and(|o| o.features.iter().any(|f| f == k2_core::compute::proto::ci::FEATURE_ARTIFACT_DELETE)) {
        return None;
    }
    let arts = compute::result::outputs(job).map(|o| o.artifacts).unwrap_or_default();
    (!arts.is_empty()).then_some(arts)
}


/// V27: fetch each of `arts` (hash-checked into this server's artifact
/// cache, through the relay too: the job's own files), then send the node
/// `artifact_delete` for the attempt. Blocking. `Ok(n)`: n files held
/// here, the delete sent. `Err`: the first fetch that failed; the node
/// keeps its copy until its expiry (7 days), and a later fetch may still
/// succeed.
pub fn secret_artifacts_fetch_then_delete(job: &store::JobRow, arts: &[ArtifactInfo]) -> Result<usize, (String, String)> {
    for info in arts {
        fetch_artifact(job, info, true, PULL_IDLE).map_err(|(c, h)| (c, format!("{}: {h}", info.name)))?;
    }
    if !send_to(&job.node_id, Frame::ArtifactDelete(frames::ArtifactDelete { job_id: job.id.clone(), generation: job.generation as u32 })) {
        return Err(("node_offline".into(), "the node went offline before the delete".into()));
    }
    Ok(arts.len())
}

/// After a terminal state: V27 on its own thread (a fetch waits on the
/// node's chunks, which this connection's loop delivers).
fn secret_artifacts_after(node_id: &str, job_id: &str) {
    let (job, node) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (store::job_by_id(&conn, job_id), store::node_by_id(&conn, node_id))
    };
    let (Some(job), Some(node)) = (job, node) else { return };
    let Some(arts) = secret_artifacts_due(&job, &node, live_view(node_id).2.as_ref()) else { return };
    let db = k2_core::db::shared();
    let spawned = std::thread::Builder::new().name("k2-secret-artifacts".into()).spawn(move || {
        let r = secret_artifacts_fetch_then_delete(&job, &arts);
        let conn = db.lock();
        let detail = match &r {
            Ok(n) => serde_json::json!({"files": n, "deleted": true}),
            Err((code, why)) => serde_json::json!({"deleted": false, "code": code, "why": why}),
        };
        store::record_event(&conn, "controller", "secret_artifacts", Some(&job.node_id), Some(&job.workspace_id), Some(&job.id), detail);
    });
    if let Err(e) = spawned {
        log_debug!("[compute] secret artifacts thread: {e}");
    }
}

fn on_state(node_id: &str, s: StateUpdate) {
    // The live end (sent after its log) supersedes a held snapshot end.
    if s.state.is_terminal() {
        held_ends(|m| m.remove(&(s.job_id.clone(), s.generation)));
    }
    let terminal_outputs = s.state.is_terminal() && s.outputs.as_ref().is_some_and(|o| !o.artifacts.is_empty());
    if let Some(o) = s.outputs.clone().filter(|_| s.state.is_terminal()) {
        store_outputs(node_id, &s.job_id, s.generation, o);
    }
    if terminal_outputs {
        secret_artifacts_after(node_id, &s.job_id);
    }
    // A live frame of an attempt this server already ended or moved on
    // from (a node that starts a generation K2 settled after its ask went
    // unanswered): stop it now, not only on the next reattach's snapshot,
    // so the job never runs twice.
    stop_stale(node_id, &s.job_id, s.generation, s.state);
    apply_observation(
        node_id,
        &s.job_id,
        s.generation,
        s.state,
        s.reason.as_deref(),
        s.detail.as_deref(),
        s.exit.as_ref(),
        s.src.as_ref(),
        s.queue.as_ref(),
        NodeTimes { at: Some(s.at), started_at: None },
    );
    if s.state.is_terminal() {
        crate::compute_secrets::belt_disarm(&s.job_id, s.generation);
        kick(node_id);
        // A slot freed there: its queued jobs' positions may move.
        notify_node(node_id);
    }
    notify_job(&s.job_id);
}

/// An end a node's snapshot reported before this server stored that
/// attempt's whole log (2026-11-16: jobs 265ae46f, eae4bb57 read `done`
/// with an empty or cut-off log, the rest arriving a moment later). The
/// snapshot comes first on a (re)attach; the node's shipper sends the log
/// and then the same end as a live `state`, which applies it. If that
/// never comes, the held end applies after [`HELD_END_MAX`].
struct HeldEnd {
    node_id: String,
    job: frames::LedgerJob,
    since: Instant,
}

/// How long a held snapshot end waits for its log.
pub const HELD_END_MAX: Duration = Duration::from_secs(120);

static HELD_ENDS: Mutex<Option<HashMap<(String, u32), HeldEnd>>> = Mutex::new(None);

fn held_ends<T>(f: impl FnOnce(&mut HashMap<(String, u32), HeldEnd>) -> T) -> T {
    let mut g = HELD_ENDS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn apply_ledger_row(node_id: &str, j: &frames::LedgerJob, detail: Option<&str>) {
    // The node's ledger times (CE-5): a job that ended while this server
    // slept is heard here, with its real end.
    let at = if j.state.is_terminal() { j.ended_at } else { j.started_at };
    apply_observation(node_id, &j.job_id, j.generation, j.state, j.reason.as_deref(), detail, j.exit.as_ref(), None, None, NodeTimes { at, started_at: j.started_at });
}

/// Does this snapshot end wait for its log? Only an attempt this server
/// still runs on that node (it was in the resume hints, so the node ships
/// its log and then the live end) whose log here is behind the node's.
fn end_waits_for_log(node_id: &str, j: &frames::LedgerJob) -> bool {
    if !j.state.is_terminal() || j.log_seq == 0 || logs::last_seq(&j.job_id, j.generation as i64) >= j.log_seq {
        return false;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::job_by_id(&conn, &j.job_id).is_some_and(|row| row.node_id == node_id && row.generation == j.generation as i64 && !row.is_terminal())
}

/// Apply the held snapshot ends whose log never came within
/// [`HELD_END_MAX`] (the ticker; `now` is a parameter for tests). A `done`
/// among them ends `failed/log_incomplete`, never a clean pass (GH#91).
pub fn release_held_ends(now: Instant) {
    let due: Vec<HeldEnd> = held_ends(|m| {
        let keys: Vec<(String, u32)> = m.iter().filter(|(_, h)| now.duration_since(h.since) >= HELD_END_MAX).map(|(k, _)| k.clone()).collect();
        keys.into_iter().filter_map(|k| m.remove(&k)).collect()
    });
    for h in due {
        log_debug!("[compute] job {} gen {}: its log didn't arrive within {} s of its end; ending it with what's stored", h.job.job_id, h.job.generation, HELD_END_MAX.as_secs());
        let (end, detail) = crate::compute_ws_ends::without_its_log(&h.job, HELD_END_MAX.as_secs());
        apply_ledger_row(&h.node_id, &end, detail.as_deref());
    }
}

fn on_snapshot(node_id: &str, s: JobsSnapshot, seen: &mut HashSet<String>) {
    for j in &s.jobs {
        seen.insert(format!("{}#{}", j.job_id, j.generation));
        stop_stale(node_id, &j.job_id, j.generation, j.state);
        // `done` is published only once its log is here (the live end
        // after the log applies it).
        if end_waits_for_log(node_id, j) {
            held_ends(|m| m.insert((j.job_id.clone(), j.generation), HeldEnd { node_id: node_id.to_string(), job: j.clone(), since: Instant::now() }));
            continue;
        }
        apply_ledger_row(node_id, j, None);
    }
    if !s.last {
        return;
    }
    // Jobs we think are on the node that its ledger never saw: the assign
    // was lost. Never re-sent blindly (§11.5): they become `unknown`.
    let mut lost = Vec::new();
    let mut displaced = Vec::new();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for j in store::jobs_in_states(&conn, node_id, store::ACTIVE_STATES) {
            if !seen.contains(&format!("{}#{}", j.id, j.generation)) && j.node_queued {
                // A queued row the node no longer has never started: a new
                // generation, no retry (V46, V56).
                if store::requeue_new_generation(&conn, &j.id, j.generation, "not_on_node") == Ok(true) {
                    store::record_event(&conn, "controller", "job_requeue", Some(node_id), Some(&j.workspace_id), Some(&j.id), serde_json::json!({"why": "not_on_node", "nodeQueued": true}));
                }
                continue;
            }
            if !seen.contains(&format!("{}#{}", j.id, j.generation)) && j.reason.as_deref() == Some(crate::compute_displace::DISPLACE_REQUESTED) {
                displaced.push(j.id); // 0.46.18: queued again as the same job
                continue;
            }
            if !seen.contains(&format!("{}#{}", j.id, j.generation)) {
                let _ = store::set_job_state(&conn, &j.id, JobState::Unknown, Some("not_on_node"), None, compute::now());
                store::record_event(&conn, "controller", "job_unknown", Some(node_id), Some(&j.workspace_id), Some(&j.id), serde_json::json!({}));
                lost.push(j.id);
            }
        }
    }
    seen.clear();
    displaced.iter().for_each(|id| {
        crate::compute_displace::requeue(id);
    });
    for id in lost {
        if !crate::compute_place::after_attempt(&id) {
            finalize(&id);
        }
    }
    kick(node_id);
    notify_change();
}

/// Ask a shared node to give a queued job back, or (no `--force`) to
/// cancel it only if it hasn't started (V57). The answer comes as a state.
pub fn send_cancel_if_not_started(node_id: &str, job_id: &str, generation: i64, reason: &'static str) -> bool {
    debug_assert!(frames::cancel_only_if_not_started(reason));
    send_to(node_id, Frame::Cancel(Cancel { job_id: job_id.into(), generation: generation as u32, reason: reason.into() }))
}

/// A node still has an attempt this controller already ended or moved on
/// from (it was `node_lost`, a newer attempt replaced it, or its ask went
/// unanswered and K2 settled it), or one it has no record of (GH#91,
/// [`crate::compute_ws_ends::attempt_is_stale`]): tell it to stop, so a
/// lost node never keeps a slot busy for nothing and a job never runs
/// twice. On a reattach's snapshot and on every live state.
fn stop_stale(node_id: &str, job_id: &str, generation: u32, state: JobState) {
    if state.is_terminal() {
        return;
    }
    let stale = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        crate::compute_ws_ends::attempt_is_stale(store::job_by_id(&conn, job_id).as_ref(), node_id, generation)
    };
    if stale {
        send_superseded(node_id, job_id, generation);
    }
}

/// The forced stop of one attempt (`superseded`): a queued one ends, a
/// started one is stopped.
fn send_superseded(node_id: &str, job_id: &str, generation: u32) -> bool {
    send_to(node_id, Frame::Cancel(Cancel { job_id: job_id.into(), generation, reason: pshare::codes::SUPERSEDED.into() }))
}

/// Protocol 9: a node's self-statement. Kept only when it opens with the
/// key this server pinned for the node (a node never vouches for another
/// key here; rotation is C1's).
fn on_statement(node_id: &str, st: k2_core::compute::proto::ci::Signed) {
    let pinned = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, node_id).map(|n| n.public_key_pem)
    };
    let fp = pinned.as_deref().and_then(|p| crypto::fingerprint_of_spki_pem(p).ok());
    match k2_core::compute::proto::statement::NodeStatement::open(&st) {
        Ok(doc) if Some(&doc.node_fp) == fp.as_ref() => {
            // C1: the latest statement, kept for the owner's roster entry.
            // Not stored while CI on compute is off (0.46.10, dark).
            if k2_core::compute::ci_enabled() {
                crate::compute_trust::on_statement(node_id, &st);
            }
            with_engine(|e| {
                if let Some(c) = e.conns.get_mut(node_id) {
                    c.statement = Some(st);
                }
            });
        }
        Ok(_) => audit("node", "statement_refused", Some(node_id), serde_json::json!({"why": "signed by another key than this server pinned"})),
        Err(e) => audit("node", "statement_refused", Some(node_id), serde_json::json!({"why": e})),
    }
}

fn on_receipt(node_id: &str, r: ReceiptFrame) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(job) = store::job_by_id(&conn, &r.job_id) else { return };
    if job.node_id != node_id || job.generation != r.generation as i64 {
        return;
    }
    let Some(node) = store::node_by_id(&conn, node_id) else { return };
    // The version the plan asked for (receipt v2 only with `receipt_v: 2`;
    // V7): a v2 receipt also needs the statement it names, signed by the
    // same pinned key.
    let want_v = job.plan().and_then(|p| p.receipt_v).unwrap_or(frames::RECEIPT_V1);
    let spki = crypto::pem_decode("PUBLIC KEY", &node.public_key_pem).ok();
    let pinned_fp = spki.as_deref().map(crypto::fingerprint_of_spki_der);
    let ok = spki.as_deref().and_then(|spki| r.receipt.verify(spki)).is_some_and(|rc| {
        rc.job_id == job.id
            && rc.generation == r.generation
            && rc.plan_digest == job.plan_digest
            && rc.v == want_v
            && rc.check_version().is_ok()
            && (rc.v == frames::RECEIPT_V1
                || (pinned_fp.as_deref() == Some(rc.node_fp.as_str()) && r.statement.as_ref().is_some_and(|st| rc.check_statement(st).is_ok())))
    });
    // The build statement (prd-compute-build-attestations-v1 S3): checked
    // beside the receipt; kept, or the job marked "no statement" with why.
    let kept = crate::compute_provenance::received(&job, spki.as_deref(), &r, ok);
    if let crate::compute_provenance::Kept::Refused(why) = &kept {
        store::record_event(&conn, "node", "provenance_refused", Some(node_id), Some(&job.workspace_id), Some(&job.id), serde_json::json!({"why": why}));
    }
    // The self-statement and the build statement ride in the stored receipt
    // (`statement`, `provenance`): readers of the plain signed receipt
    // ignore the keys.
    let body = match serde_json::to_value(&r.receipt) {
        Ok(mut v) => {
            if let Some(st) = &r.statement {
                v["statement"] = serde_json::to_value(st).unwrap_or_default();
            }
            crate::compute_provenance::keep(&mut v, &kept);
            v.to_string()
        }
        Err(_) => String::new(),
    };
    store::set_job_receipt(&conn, &job.id, &body, ok);
    // The receipt lists the kept files too: if the terminal state with
    // the outputs was missed (a reconnect snapshot ended the job first),
    // the signed list fills in.
    if ok && job.summary_json.is_none() {
        let arts = crypto::pem_decode("PUBLIC KEY", &node.public_key_pem)
            .ok()
            .and_then(|spki| r.receipt.verify(&spki))
            .map(|rc| rc.artifacts)
            .unwrap_or_default();
        if !arts.is_empty() {
            if let Ok(text) = serde_json::to_string(&Outputs { artifacts: arts, ..Default::default() }.capped()) {
                store::set_job_outputs(&conn, &job.id, job.generation, &text);
            }
        }
    }
    drop(conn);
    notify_change();
}

// ── artifacts out (§11.4) ────────────────────────────────────────────

/// GH#80: a pull fails once the node has sent nothing for this long. Not
/// a deadline for the whole file: over a slow relay a file may take far
/// longer than any size-based guess, and is fine while bytes keep coming.
pub const PULL_IDLE: Duration = Duration::from_secs(60);

/// The clock a pull's idle limit is measured on: the wall clock, or in
/// tests one that only moves when the test moves it, so "the node went
/// quiet for the whole limit" and "bytes kept coming" don't depend on how
/// busy the machine running the test is.
#[derive(Clone, Default)]
struct PullClock {
    manual: Option<Arc<Mutex<Instant>>>,
}

impl PullClock {
    fn now(&self) -> Instant {
        match &self.manual {
            Some(t) => *t.lock().unwrap_or_else(|p| p.into_inner()),
            None => Instant::now(),
        }
    }

    /// A clock that stands still until [`PullClock::advance`].
    #[cfg(test)]
    fn manual() -> Self {
        Self { manual: Some(Arc::new(Mutex::new(Instant::now()))) }
    }

    /// Move a manual clock on and wake the pulls waiting on it.
    #[cfg(test)]
    fn advance(&self, by: Duration) {
        let t = self.manual.as_ref().expect("only a manual clock is moved by hand");
        *t.lock().unwrap_or_else(|p| p.into_inner()) += by;
        notify_change();
    }
}

/// One artifact being pulled from a node into the controller's cache.
struct Pull {
    node_id: String,
    tmp: std::path::PathBuf,
    dst: std::path::PathBuf,
    file: Option<std::fs::File>,
    hasher: Option<crypto::Sha256Stream>,
    expect_sha: String,
    expect_bytes: u64,
    /// Bytes of the file held (a resumed pull starts past 0).
    got: u64,
    next_seq: u32,
    /// The node paces this pull by our acks (`artifact-flow`).
    flow: bool,
    /// When the last chunk came (or the request went), on `clock`.
    moved: Instant,
    clock: PullClock,
    done: Option<Result<(), (String, String)>>,
}

static PULLS: Mutex<Option<HashMap<String, Pull>>> = Mutex::new(None);

fn with_pulls<T>(f: impl FnOnce(&mut HashMap<String, Pull>) -> T) -> T {
    let mut g = PULLS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// `~/.k2/compute/artifacts/<job>-g<gen>/<sha256>`: fetched files, by hash.
pub fn artifact_cache_path(job_id: &str, generation: i64, sha256: &str) -> std::path::PathBuf {
    compute::compute_dir().join("artifacts").join(format!("{job_id}-g{generation}")).join(sha256)
}

/// The largest artifact this server pulls from a node on `route`.
/// Over the relay the default stays [`results::RELAY_MAX_FILE_BYTES`]
/// (it stops an accidental big pull through the Connect edge, PRD §12.4);
/// `over_relay` is the caller saying "yes, through the relay": then the
/// node's own collection cap ([`results::MAX_FILE_BYTES`]) is the limit,
/// as on the LAN. Release builds need it: the Linux AppImage is over
/// 100 MB and the release nodes reach mac-q only through the relay.
pub fn artifact_pull_cap(route: Option<&str>, over_relay: bool) -> u64 {
    if route == Some("relay") && !over_relay {
        results::RELAY_MAX_FILE_BYTES
    } else {
        results::MAX_FILE_BYTES
    }
}

/// Why a file of `bytes` can't be pulled on `route`, if it can't.
pub fn pull_cap_refusal(route: Option<&str>, over_relay: bool, bytes: u64) -> Option<(String, String)> {
    let cap = artifact_pull_cap(route, over_relay);
    if bytes <= cap {
        return None;
    }
    let mb = bytes >> 20;
    Some(if route == Some("relay") && !over_relay {
        (
            "relay_cap".into(),
            format!(
                "{mb} MB is over the relay cap of {} MB; fetch it again with --over-relay (up to {} MB through the relay), or over the LAN or a tailnet route",
                cap >> 20,
                results::MAX_FILE_BYTES >> 20
            ),
        )
    } else {
        ("relay_cap".into(), format!("{mb} MB is over the artifact cap of {} MB", cap >> 20))
    })
}

/// Cache files already hashed once: `(bytes, mtime)` as seen then. A
/// fetch reads a file in 4 MB slices, and re-hashing a 500 MB file for
/// every slice would cost minutes; the file only changes through
/// [`fetch_artifact`]'s rename, which records it again.
static VERIFIED: Mutex<Option<HashMap<std::path::PathBuf, (u64, std::time::SystemTime)>>> = Mutex::new(None);

fn cache_stamp(p: &std::path::Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.len(), m.modified().ok()?))
}

fn note_verified(p: &std::path::Path) {
    if let Some(st) = cache_stamp(p) {
        let mut g = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(p.to_path_buf(), st);
    }
}

/// The cache already holds exactly `info` (hashed now, or hashed before
/// and unchanged since).
fn cache_holds(dst: &std::path::Path, info: &ArtifactInfo) -> bool {
    let st = cache_stamp(dst);
    if st.is_some_and(|s| s.0 == info.bytes)
        && VERIFIED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(dst)).copied() == st
    {
        return true;
    }
    let ok = compute::sync::file_sha256(dst).is_ok_and(|(sha, n)| sha == info.sha256 && n == info.bytes);
    if ok {
        note_verified(dst);
    }
    ok
}

/// End a pull. Its partial file stays or goes with how the pull ended
/// ([`fetch_artifact`]'s cleanup), never here.
fn finish_pull(p: &mut Pull, r: Result<(), (String, String)>) {
    p.file = None;
    p.done = Some(r);
}

fn on_artifact_chunk(node_id: &str, c: ArtifactChunk) {
    // The ack goes out after the pulls lock is let go.
    let ack = with_pulls(|m| {
        let p = m.get_mut(&c.request_id).filter(|p| p.node_id == node_id && p.done.is_none())?;
        let bad = |why: &str| Err(("artifact_transfer".to_string(), why.to_string()));
        if c.seq != p.next_seq || c.sha256 != p.expect_sha || c.total_bytes != p.expect_bytes {
            finish_pull(p, bad("chunk out of order or for another file"));
            return None;
        }
        let Ok(data) = crypto::unb64(&c.data) else {
            finish_pull(p, bad("chunk isn't base64"));
            return None;
        };
        if data.len() > frames::TRANSFER_CHUNK || p.got + data.len() as u64 > p.expect_bytes {
            finish_pull(p, bad("more bytes than the node reported"));
            return None;
        }
        let wrote = p.file.as_mut().map(|f| std::io::Write::write_all(f, &data));
        if !matches!(wrote, Some(Ok(()))) {
            finish_pull(p, Err(("local_write".into(), "can't write the controller's artifact cache".into())));
            return None;
        }
        if let Some(h) = p.hasher.as_mut() {
            h.update(&data);
        }
        p.got += data.len() as u64;
        p.next_seq += 1;
        p.moved = p.clock.now();
        if c.last {
            let sha = p.hasher.take().map(|h| h.finish_hex()).unwrap_or_default();
            if p.got != p.expect_bytes || !crypto::ct_eq(sha.as_bytes(), p.expect_sha.as_bytes()) {
                finish_pull(p, Err(("artifact_changed".into(), "the bytes don't match the hash the node reported".into())));
                return None;
            }
            p.file = None;
            let r = std::fs::rename(&p.tmp, &p.dst).map_err(|e| ("local_write".to_string(), format!("cache: {e}")));
            if r.is_ok() {
                note_verified(&p.dst);
            }
            finish_pull(p, r);
            return None;
        }
        // GH#80: written, so the node may send the next window.
        p.flow.then(|| Frame::ArtifactAck(frames::ArtifactAck { request_id: c.request_id.clone(), next: p.got }))
    });
    if let Some(a) = ack {
        send_to(node_id, a);
    }
    notify_transfer();
}

fn on_artifact_failed(node_id: &str, f: ArtifactFailed) {
    with_pulls(|m| {
        if let Some(p) = m.get_mut(&f.request_id).filter(|p| p.node_id == node_id && p.done.is_none()) {
            let code: String = f.code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(48).collect();
            let msg: String = f.message.chars().take(300).collect();
            finish_pull(p, Err((code, msg)));
        }
    });
    notify_transfer();
}

/// The node's live session, by id (a reconnect is a new one).
fn conn_of(node_id: &str) -> Option<u64> {
    with_engine(|e| e.conns.get(node_id).map(|c| c.conn_id))
}

/// `<cache dir>/.<sha256>.part`: one partial file per artifact, so a pull
/// that stopped can continue from it (GH#80).
fn part_path(dst: &std::path::Path) -> std::path::PathBuf {
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dst.with_file_name(format!(".{name}.part"))
}

/// Open `part` to continue it: its bytes hashed, the file positioned at
/// its end. `None` when there's nothing usable (missing, empty, as long
/// as the file or longer, unreadable).
fn resume_part(part: &std::path::Path, total: u64) -> Option<(std::fs::File, crypto::Sha256Stream, u64)> {
    use std::io::Read;
    let len = std::fs::metadata(part).ok()?.len();
    if len == 0 || len >= total {
        return None;
    }
    let mut h = crypto::Sha256Stream::default();
    let mut f = std::fs::File::open(part).ok()?;
    let mut buf = vec![0u8; 1 << 20];
    let mut n_total = 0u64;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        n_total += n as u64;
    }
    if n_total != len {
        return None;
    }
    let w = std::fs::OpenOptions::new().append(true).open(part).ok()?;
    Some((w, h, len))
}

/// Make sure the controller has `info` for this attempt, pulling it from
/// the node when needed (blocking while bytes come; it fails after `idle`
/// with none, GH#80). `over_relay`: see [`artifact_pull_cap`].
/// `Err((code, hint))`.
///
/// A pull of this file already running is joined, not doubled. On a node
/// with `artifact-flow` the node sends a window at a time against our
/// acks, a pull that stops is cancelled there, and the next fetch
/// continues from the bytes already here.
pub fn fetch_artifact(job: &store::JobRow, info: &ArtifactInfo, over_relay: bool, idle: Duration) -> Result<std::path::PathBuf, (String, String)> {
    fetch_artifact_on(job, info, over_relay, idle, PullClock::default())
}

/// [`fetch_artifact`] with its idle limit on `clock`.
fn fetch_artifact_on(
    job: &store::JobRow,
    info: &ArtifactInfo,
    over_relay: bool,
    idle: Duration,
    clock: PullClock,
) -> Result<std::path::PathBuf, (String, String)> {
    let dst = artifact_cache_path(&job.id, job.generation, &info.sha256);
    // In use while this pull runs: retention leaves the folder alone.
    let _in_use = crate::compute_retention::use_path(dst.parent().unwrap_or(&dst));
    if cache_holds(&dst, info) {
        return Ok(dst);
    }
    let (online, route, offer) = live_view(&job.node_id);
    if !online {
        return Err(("node_offline".into(), "the job's node is offline; artifacts stay on it for 7 days, fetch again when it's back".into()));
    }
    // A node that just reconnected (an update or restart in a rollout)
    // says what it can do a moment after it attaches: wait for that, never
    // read "no offer yet" as "too old".
    let Some(offer) = offer.or_else(|| await_offer(&job.node_id, OFFER_WAIT)) else {
        return Err((
            "node_reconnecting".into(),
            "the node just reconnected (an update or a restart) and hasn't said what it can do yet; fetch again in a minute".into(),
        ));
    };
    let has = |feat: &str| offer.features.iter().any(|f| f == feat);
    if !has(results::FEATURE_ARTIFACTS) {
        return Err(("node_upgrade_required".into(), artifacts_upgrade_hint(&job.node_id, &offer)));
    }
    if let Some(e) = pull_cap_refusal(route, over_relay, info.bytes) {
        return Err(e);
    }
    let flow = has(results::FEATURE_ARTIFACT_FLOW);
    // One pull per file: two would write the same partial file.
    let running = with_pulls(|m| m.iter().find(|(_, p)| p.dst == dst && p.done.is_none()).map(|(id, _)| id.clone()));
    if let Some(request_id) = running {
        return join_pull(&request_id, job, info, &dst, idle);
    }
    let dir = dst.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    std::fs::create_dir_all(&dir).map_err(|e| ("local_write".to_string(), format!("cache dir: {e}")))?;
    let request_id = crypto::random_id().map_err(|e| ("internal".to_string(), e))?;
    let tmp = part_path(&dst);
    // Only a node that takes `offset` can continue a partial file.
    let resumed = if flow { resume_part(&tmp, info.bytes) } else { None };
    let (file, hasher, from) = match resumed {
        Some(r) => r,
        None => {
            let f = std::fs::File::create(&tmp).map_err(|e| ("local_write".to_string(), format!("cache file: {e}")))?;
            (f, crypto::Sha256Stream::default(), 0)
        }
    };
    let conn_at = conn_of(&job.node_id);
    with_pulls(|m| {
        m.insert(
            request_id.clone(),
            Pull {
                node_id: job.node_id.clone(),
                tmp: tmp.clone(),
                dst: dst.clone(),
                file: Some(file),
                hasher: Some(hasher),
                expect_sha: info.sha256.clone(),
                expect_bytes: info.bytes,
                got: from,
                next_seq: 0,
                flow,
                moved: clock.now(),
                clock,
                done: None,
            },
        )
    });
    let get = ArtifactGet {
        request_id: request_id.clone(),
        job_id: job.id.clone(),
        generation: job.generation as u32,
        name: info.name.clone(),
        offset: (flow && from > 0).then_some(from),
        window: flow.then_some(frames::ARTIFACT_WINDOW),
    };
    let sent = send_to(&job.node_id, Frame::ArtifactGet(get));
    let outcome = if sent {
        wait_pull(&request_id, &job.node_id, conn_at, flow, idle)
    } else {
        Err(("node_offline".into(), "the node went offline before the request went out; fetch again when it's back".into()))
    };
    let pull = with_pulls(|m| m.remove(&request_id));
    let kept = pull.as_ref().map(|p| p.got).unwrap_or(0);
    drop(pull);
    // A pull that only stopped (the node quiet, or its session gone)
    // keeps its bytes for the next fetch when the node can continue it.
    let resumable = flow && matches!(&outcome, Err((c, _)) if c == "artifact_timeout" || c == "node_offline");
    if outcome.is_err() && flow && conn_of(&job.node_id) == conn_at && conn_at.is_some() {
        // Stop the node sending what nobody will read.
        send_to(&job.node_id, Frame::ArtifactCancel(frames::ArtifactCancel { request_id: request_id.clone() }));
    }
    if !resumable {
        let _ = std::fs::remove_file(&tmp);
    }
    outcome.map(|_| dst).map_err(|(c, h)| {
        if resumable && kept > 0 {
            (c, format!("{h} ({} of {} MB are here; the next fetch continues from there)", kept >> 20, info.bytes >> 20))
        } else {
            (c, h)
        }
    })
}

/// How long a fetch waits for the offer of a node that just attached.
pub const OFFER_WAIT: Duration = Duration::from_secs(10);

/// The node's offer once it comes (`None`: it went offline, or `max`
/// passed first).
fn await_offer(node_id: &str, max: Duration) -> Option<Offer> {
    let deadline = Instant::now() + max;
    loop {
        let seen = change_counter();
        let (online, _, offer) = live_view(node_id);
        if offer.is_some() || !online {
            return offer;
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        wait_change(seen, (deadline - now).min(Duration::from_millis(250)));
    }
}

/// A node whose k2-node can't send artifacts: which side needs the
/// update (the node, never this server) and who does it.
pub fn artifacts_upgrade_hint(node_id: &str, offer: &Offer) -> String {
    let node = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, node_id)
    };
    let name = node.as_ref().map(|n| n.name.clone()).unwrap_or_else(|| node_id.to_string());
    let runs = if offer.node_version.is_empty() { "an old k2-node".to_string() } else { format!("k2-node {}", offer.node_version) };
    let who = match node.as_ref().filter(|n| n.is_tenant()) {
        Some(n) => format!("it belongs to {}, so that server's owner updates it", n.owner_label.as_deref().unwrap_or("the server that shares it with you")),
        None => format!(
            "its owner updates it on that machine (sudo k2-node setup) or from here ({CLI_NAME} compute node update {name})"
        ),
    };
    format!(
        "node '{name}' runs {runs}, which can't send artifacts (this server runs {PRODUCT_NAME} {}): the node needs the update, not this server; {who}",
        env!("CARGO_PKG_VERSION")
    )
}

/// Wait on pull `request_id` until it's done, the node goes quiet for
/// `idle`, or its session (`conn_at`) ends.
fn wait_pull(request_id: &str, node_id: &str, conn_at: Option<u64>, flow: bool, idle: Duration) -> Result<(), (String, String)> {
    loop {
        let seen = change_counter();
        let Some((done, quiet)) = with_pulls(|m| m.get(request_id).map(|p| (p.done.clone(), p.clock.now().saturating_duration_since(p.moved)))) else {
            return Err(("artifact_unavailable".into(), "the transfer ended; try again".into()));
        };
        if let Some(d) = done {
            return d;
        }
        if quiet >= idle {
            return Err(("artifact_timeout".into(), format!("the node sent nothing for {} s; try again", idle.as_secs())));
        }
        match conn_of(node_id) {
            None => return Err(("node_offline".into(), "the node went offline during the transfer; fetch again when it's back".into())),
            // A reconnect: the old session's pull won't come on the new one.
            Some(c) if Some(c) != conn_at => {
                let again = if flow { "fetch again" } else { "fetch again (it starts over: that node's k2-node can't continue a pull)" };
                return Err(("node_offline".into(), format!("the node's connection dropped during the transfer; {again}")));
            }
            Some(_) => {}
        }
        wait_change(seen, (idle - quiet).min(Duration::from_secs(1)));
    }
}

/// A second fetch of a file whose pull is running waits on that pull.
fn join_pull(request_id: &str, job: &store::JobRow, info: &ArtifactInfo, dst: &std::path::Path, idle: Duration) -> Result<std::path::PathBuf, (String, String)> {
    let (flow, conn_at) = (with_pulls(|m| m.get(request_id).is_some_and(|p| p.flow)), conn_of(&job.node_id));
    match wait_pull(request_id, &job.node_id, conn_at, flow, idle) {
        Ok(()) => Ok(dst.to_path_buf()),
        // The pull ended under the fetch that started it: the file is here or not.
        Err((c, _)) if c == "artifact_unavailable" && cache_holds(dst, info) => Ok(dst.to_path_buf()),
        Err(e) => Err(e),
    }
}

/// A background pull one fetch started and later fetches poll
/// ([`fetch_artifact_wait`]). Keyed by the cache path, so two fetches of
/// one file share one transfer.
struct BgPull {
    done: Option<Result<std::path::PathBuf, (String, String)>>,
    at: Instant,
}

static BG_PULLS: Mutex<Option<HashMap<std::path::PathBuf, BgPull>>> = Mutex::new(None);

fn with_bg<T>(f: impl FnOnce(&mut HashMap<std::path::PathBuf, BgPull>) -> T) -> T {
    let mut g = BG_PULLS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// What [`fetch_artifact_wait`] has to say.
#[derive(Debug)]
pub enum Fetched {
    /// The file is in the cache, checked.
    Ready(std::path::PathBuf),
    /// Still coming from the node: `got` of the file's bytes so far.
    Pending { got: u64 },
}

/// Bytes received so far for the pull filling `dst`.
fn pull_progress(dst: &std::path::Path) -> u64 {
    with_pulls(|m| m.values().filter(|p| p.dst == dst).map(|p| p.got).max().unwrap_or(0))
}

/// Like [`fetch_artifact`], but the transfer runs on its own thread and
/// this waits at most `wait` for it: a big file over a slow relay takes
/// longer than one HTTP request should stay open (the CLI's GETs give up
/// after 60 s), so the caller asks again until it's `Ready`, or gets the
/// pull's error (once; the next ask starts a new pull).
pub fn fetch_artifact_wait(
    job: &store::JobRow,
    info: &ArtifactInfo,
    over_relay: bool,
    idle: Duration,
    wait: Duration,
) -> Result<Fetched, (String, String)> {
    let dst = artifact_cache_path(&job.id, job.generation, &info.sha256);
    // Every 4 MB slice asks again: once the file is in (and hashed), answer
    // from the cache without a thread.
    let in_flight = with_bg(|m| m.contains_key(&dst));
    if !in_flight && cache_holds(&dst, info) {
        return Ok(Fetched::Ready(dst));
    }
    let start = with_bg(|m| {
        // A finished pull nobody came back for doesn't stay forever.
        m.retain(|_, b| b.done.is_none() || b.at.elapsed() < Duration::from_secs(3600));
        if m.contains_key(&dst) {
            return false;
        }
        m.insert(dst.clone(), BgPull { done: None, at: Instant::now() });
        true
    });
    if start {
        // Even the cache check runs there: hashing 500 MB is slow too.
        let (job, info, key) = (job.clone(), info.clone(), dst.clone());
        std::thread::spawn(move || {
            let r = fetch_artifact(&job, &info, over_relay, idle);
            with_bg(|m| {
                if let Some(b) = m.get_mut(&key) {
                    b.done = Some(r);
                    b.at = Instant::now();
                }
            });
            notify_transfer();
        });
    }
    let deadline = Instant::now() + wait;
    loop {
        let seen = change_counter();
        let done = with_bg(|m| match m.get(&dst).map(|b| b.done.is_some()) {
            Some(true) => m.remove(&dst).and_then(|b| b.done),
            _ => None,
        });
        if let Some(r) = done {
            return r.map(Fetched::Ready);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(Fetched::Pending { got: pull_progress(&dst) });
        }
        wait_change(seen, (deadline - now).min(Duration::from_millis(500)));
    }
}

// ── code in ──────────────────────────────────────────────────────────

/// Where a job's dirty blob is kept between submit and transfer.
pub fn dirty_blob_path(job_id: &str) -> std::path::PathBuf {
    compute::compute_dir().join("blobs").join(format!("{job_id}.dirty.tar"))
}

/// Why a job's source (its git bundle or `--dirty` blob) of `bytes` can't
/// go to a node on `route`, or `None`: only the relay is capped, at
/// [`compute::RELAY_MAX_BUNDLE_BYTES`] (exactly the cap passes); the LAN
/// and a tailnet route never are. The node then fails the job `relay_cap`.
pub fn source_relay_cap_refusal(route: &str, bytes: u64) -> Option<String> {
    (route == "relay" && bytes > compute::RELAY_MAX_BUNDLE_BYTES)
        .then(|| format!("{} MB is over the relay cap of {} MB", bytes >> 20, compute::RELAY_MAX_BUNDLE_BYTES >> 20))
}

fn on_need(node_id: &str, route: &'static str, n: Need) {
    let node = node_id.to_string();
    std::thread::spawn(move || {
        let fail = |code: &str, msg: String| {
            // The reason goes to the node (its job log says it) and here.
            log_debug!("[compute] {:?} transfer for job {} (node {node}) failed: {code}: {msg}", n.kind, n.job_id);
            send_to(&node, Frame::TransferFailed(TransferFailed { job_id: n.job_id.clone(), generation: n.generation, kind: n.kind, code: code.into(), message: msg }));
        };
        let (job, ws_path) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let job = store::job_by_id(&conn, &n.job_id);
            let path = job
                .as_ref()
                .and_then(|j| k2_core::db::schema::Project::get(&conn, &j.workspace_id).ok().map(|p| p.path));
            (job, path)
        };
        let Some(job) = job.filter(|j| j.node_id == node && j.generation == n.generation as i64) else {
            return fail("job_not_found", "no such job attempt on this node".into());
        };
        let Some(plan) = job.plan() else {
            return fail("no_source", "this job has no source".into());
        };
        let Some(src) = plan.src.clone() else {
            return fail("no_source", "this job has no source".into());
        };
        // M2 review D1: an agent's job from a workspace fenced since it was
        // submitted ships no source either (neither the bundle nor the
        // --dirty blob). The owner's or a login's own job ships as before.
        if crate::compute_fenced::requested_by_passport(&job.requested_by) && crate::agent_isolation::workspace_and_fence(&job.workspace_id).1 {
            return fail("fenced_no_source", format!("the workspace's folder fence is on, and {} doesn't ship a fenced agent's code yet", k2_core::brand::PRODUCT_NAME));
        }
        let blob = match n.kind {
            TransferKind::Bundle => {
                // The main repo's commit, or (`--with`) one of its siblings'.
                let sibling = plan.with.iter().find(|w| w.commit == n.want && n.want != src.commit);
                if n.want != src.commit && sibling.is_none() {
                    return fail("bad_need", "the node asked for another commit".into());
                }
                let Some(ws) = ws_path else { return fail("workspace_gone", "the workspace is gone".into()) };
                // `--repo` / `--with`: the nested repo's main checkout, checked
                // against the workspace jail again now (the folder may have
                // changed since submit); else the workspace's own repo.
                let root = match (sibling, job.ctl.repo.as_deref()) {
                    (Some(w), _) => compute::sync::nested_repo(std::path::Path::new(&ws), &w.path).map(|n| n.home),
                    (None, Some(rel)) => compute::sync::nested_repo(std::path::Path::new(&ws), rel).map(|n| n.home),
                    (None, None) => compute::sync::workspace_repo_root(std::path::Path::new(&ws), crate::agent_isolation::workspace_and_fence(&job.workspace_id).1),
                };
                let root = match root {
                    Ok(r) => r,
                    Err(e) => return fail("sync_failed", e),
                };
                let dir = compute::compute_dir().join("blobs");
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    return fail("sync_failed", format!("blob dir: {e}"));
                }
                let out = dir.join(format!("{}-g{}.bundle", job.id, job.generation));
                // The bundle names the commit of the repo it's built from: a
                // sibling's own commit (`root` is the sibling), never the main
                // repo's (not in the sibling's objects: `update-ref` fails).
                let commit = sibling.map_or(&src.commit, |w| &w.commit);
                match compute::sync::create_bundle(&root, commit, &n.have, &job.id, &out) {
                    Ok(_) => (out, true),
                    Err(e) => return fail("sync_failed", e),
                }
            }
            TransferKind::Dirty => (dirty_blob_path(&job.id), false),
        };
        let (path, delete_after) = blob;
        let (sha, bytes) = match compute::sync::file_sha256(&path) {
            Ok(v) => v,
            Err(e) => return fail("sync_failed", e),
        };
        if let Some(over) = source_relay_cap_refusal(route, bytes) {
            if delete_after {
                let _ = std::fs::remove_file(&path);
            }
            return fail(
                "relay_cap",
                format!(
                    "{over}; use the LAN, a tailnet route, or give the node fetch access to the remote{}",
                    if n.kind == TransferKind::Bundle {
                        let sibling = plan.with.iter().find(|w| w.commit == n.want && n.want != src.commit);
                        crate::compute_git::relay_hint(sibling.map_or(src.remote_url.as_deref(), |w| w.remote_url.as_deref()))
                    } else {
                        String::new()
                    }
                ),
            );
        }
        if let Some(d) = src.dirty.as_ref().filter(|_| n.kind == TransferKind::Dirty) {
            if d.sha256 != sha {
                return fail("sync_failed", "the dirty blob changed since submit".into());
            }
        }
        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) => return fail("sync_failed", format!("read blob: {e}")),
        };
        if delete_after {
            let _ = std::fs::remove_file(&path);
        }
        let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(frames::TRANSFER_CHUNK).collect() };
        let last = chunks.len().saturating_sub(1);
        for (i, c) in chunks.into_iter().enumerate() {
            send_to(
                &node,
                Frame::Transfer(Transfer {
                    job_id: job.id.clone(),
                    generation: n.generation,
                    kind: n.kind,
                    seq: i as u32,
                    data: crypto::b64(c),
                    last: i == last,
                    total_bytes: bytes,
                    sha256: sha.clone(),
                }),
            );
        }
    });
}

/// Queue a frame on a node's live session (node admin). False when the
/// node isn't connected.
pub fn send_frame(node_id: &str, f: Frame) -> bool {
    send_to(node_id, f)
}

pub(crate) fn send_to(node_id: &str, f: Frame) -> bool {
    let tx = with_engine(|e| e.conns.get(node_id).map(|c| c.tx.clone()));
    tx.is_some_and(|tx| tx.send(Out::Frame(Box::new(f))).is_ok())
}

// ── placement ────────────────────────────────────────────────────────

/// Queued jobs on a node as the scheduler sees them.
///
/// `offer` is the node's live offer ([`live_view`]), read by the caller
/// before it takes the database (the engine lock is never taken under the
/// database's). GPU jobs S6: a GPU job's memory there counts its GPU
/// memory on a unified GPU (what the node itself counts).
pub fn queued_view_for(conn: &rusqlite::Connection, node_id: &str, offer: Option<&Offer>) -> (Vec<scheduler::QueuedJob>, scheduler::Load) {
    let queued = store::jobs_in_states(conn, node_id, &["queued"]);
    let active = store::jobs_in_states(conn, node_id, store::ACTIVE_STATES);
    queued_view_of(&queued, &active, offer)
}

/// [`queued_view_for`] from rows already read: `queued` = the node's
/// queued jobs, `active` = its jobs in [`store::ACTIVE_STATES`], each oldest
/// first. Pure, so placement reads every node's rows in one query
/// ([`store::queued_jobs`], [`store::active_jobs`]) and splits them.
pub fn queued_view_of(queued: &[store::JobRow], active: &[store::JobRow], offer: Option<&Offer>) -> (Vec<scheduler::QueuedJob>, scheduler::Load) {
    let now = compute::now();
    let queue = queued
        .iter()
        // A retry waiting out its backoff isn't placeable yet.
        .filter(|j| j.ctl.not_before.is_none_or(|nb| nb <= now))
        .map(|j| qjob_of(j, offer))
        .collect();
    let mut load = scheduler::Load::default();
    for j in active {
        *load.running_by_workspace.entry(j.workspace_id.clone()).or_insert(0) += 1;
        load.exclusive_running |= j.exclusive;
        // Its expected time left (the backfill shadow): from its start, or
        // all of it while it is still being sent or prepared.
        let ran = j.started_at.map_or(0, |s| (now - s).max(0) as u64);
        load.running_left.push(j.est_secs.filter(|e| *e > 0).map(|e| (e as u64).saturating_sub(ran)));
        // L3: CI never counts toward a per-submitter cap.
        if j.tier() != Tier::Ci {
            *load.running_by_submitter.entry((j.workspace_id.clone(), j.submitter.clone().unwrap_or_default())).or_insert(0) += 1;
        }
    }
    (queue, load)
}

/// A job row as the scheduler sees it, on the node behind `offer` (its
/// memory with its GPU memory on a unified GPU there, GPU jobs S6).
fn qjob_of(j: &store::JobRow, offer: Option<&Offer>) -> scheduler::QueuedJob {
    let plan = j.plan();
    scheduler::QueuedJob {
        id: j.id.clone(),
        workspace_id: j.workspace_id.clone(),
        // 0.46.18: a displaced pinned job is next on its node (oldest there).
        created_at: if crate::compute_displace::next_on_node(j) { 0 } else { j.created_at },
        exclusive: j.exclusive,
        cpu_millis: plan.as_ref().and_then(|p| p.limits.cpu_millis),
        mem_bytes: plan.as_ref().and_then(|p| crate::compute_place::plan_mem_on(p, offer)),
        disk_bytes: 0,
        needs_git: plan.as_ref().is_some_and(|p| p.src.is_some()),
        tier: j.tier(),
        submitter: j.submitter.clone(),
        gpus: plan.as_ref().and_then(|p| p.gpu).map_or(0, |g| g.count),
        est_secs: j.est_secs.filter(|e| *e > 0).map(|e| e as u64),
        auto: j.ctl.any.is_some(),
    }
}

/// The node's turns (who got the last placements or sends).
fn turns_of(node_id: &str) -> scheduler::Turns {
    with_engine(|e| e.turns.get(node_id).cloned().unwrap_or_default())
}

/// A job of this server was placed on (or sent into) `node_id`.
fn note_turn(node_id: &str, job: &store::JobRow) {
    with_engine(|e| e.turns.entry(node_id.to_string()).or_default().note(&job.workspace_id, job.submitter.as_deref(), job.tier()));
}

/// One placement pass on a SHARED node (protocol 3, §6): every job this
/// server has queued for it goes into the node's queue at once, in this
/// server's own order (CI, then Priority, then workspace rotation, FIFO),
/// as long as its share has room. Nothing here waits for free capacity:
/// the node decides who runs.
struct SharedPass {
    /// Send now, in this order.
    send: Vec<String>,
    /// Never startable under this share or node: fail (a request error).
    fail: Vec<(String, frames::Refusal)>,
    /// Waiting on this server, with a position and why.
    waiting: BTreeMap<String, (usize, frames::Refusal)>,
}

/// The send order into a shared node (the third orderer, vs-live T2): the
/// solo scheduler's order ([`scheduler::order_with`]): CI by `created_at`,
/// then Priority and Standard alternating, then Batch, each line with its
/// workspace and submitter turns. Without CI first a CI job would wait on
/// this server behind a full share (`tenant_queue_full`) and never reach
/// the node's queue to jump it.
fn rotation_order(jobs: Vec<store::JobRow>, turns: &scheduler::Turns) -> Vec<store::JobRow> {
    let probes: Vec<scheduler::QueuedJob> = jobs.iter().map(|j| qjob_of(j, None)).collect();
    let ids: Vec<String> = scheduler::order_with(compute::now(), &probes, turns).into_iter().map(|q| q.id.clone()).collect();
    let mut by_id: HashMap<String, store::JobRow> = jobs.into_iter().map(|j| (j.id.clone(), j)).collect();
    ids.into_iter().filter_map(|id| by_id.remove(&id)).collect()
}

fn shared_pass(conn: &rusqlite::Connection, node_id: &str, offer: &Offer, view: &pshare::ShareView, turns: &scheduler::Turns, pause: Option<&str>) -> SharedPass {
    let now = compute::now();
    let queued: Vec<store::JobRow> = store::jobs_in_states(conn, node_id, &["queued"])
        .into_iter()
        .filter(|j| j.ctl.not_before.is_none_or(|nb| nb <= now))
        .collect();
    let mut pass = SharedPass { send: Vec::new(), fail: Vec::new(), waiting: BTreeMap::new() };
    // What was sent (or a mover holds) since the node's last offer, and
    // what this pass sends: an auto job counts both before it goes.
    let pend = crate::compute_place::pending_for(node_id, Some(offer.revision), now);
    let mut sent = hold::Sent::default();
    let ordered = rotation_order(queued, turns);
    // T28: a Batch job for a node without `tiers2` waits here until the
    // node is idle, then goes as Standard; one per pass.
    let tiers2 = crate::compute_place::offers_tiers2(&offer.features);
    let mut batch_sent = store::jobs_in_states(conn, node_id, store::ACTIVE_STATES).iter().any(|j| j.tier() == Tier::Batch);
    let blocked = if let Some(p) = pause {
        Some(frames::Refusal::new(scheduler::CONTROLLER_PAUSED, format!("the server's owner {p} this node")))
    } else if let Some(r) = crate::compute_place::control_wait(offer) {
        // The node's owner paused or drains it (an update's drain, 11-19):
        // nothing goes into its queue. A pinned job waits here, saying
        // so; an `--any` job is moved by the sweeper.
        Some(r)
    } else {
        match view.state {
            pshare::ServerStatus::Active => None,
            pshare::ServerStatus::Paused => Some(frames::Refusal::new(pshare::codes::SHARE_PAUSED, "the node's owner paused this server's share")),
            pshare::ServerStatus::Expired => Some(frames::Refusal::new(pshare::codes::SHARE_EXPIRED, "this server's share on the node has ended")),
            pshare::ServerStatus::Revoked => Some(frames::Refusal::new(pshare::codes::SHARE_REVOKED, "the node's owner revoked this server")),
            s => Some(frames::Refusal::new(pshare::codes::SERVER_NOT_APPROVED, format!("this server is {} on the node", s.as_str()))),
        }
    };
    let active = store::jobs_in_states(conn, node_id, store::ACTIVE_STATES);
    let on_node = active.len() as u32;
    let mut room = share::room(view, on_node);
    // Each workspace's jobs there (running or in its queue), against its
    // grant's `max_parallel`: an auto job never goes in behind its own.
    let mut ws_on: HashMap<String, u32> = HashMap::new();
    for a in &active {
        *ws_on.entry(a.workspace_id.clone()).or_insert(0) += 1;
    }
    for (i, j) in ordered.iter().enumerate() {
        let pos = i + 1;
        let wait = |why: frames::Refusal, pass: &mut SharedPass| {
            pass.waiting.insert(j.id.clone(), (pos, why));
        };
        let Some(plan) = j.plan() else { continue };
        let probe = scheduler::QueuedJob {
            id: j.id.clone(),
            workspace_id: j.workspace_id.clone(),
            created_at: j.created_at,
            exclusive: j.exclusive,
            cpu_millis: plan.limits.cpu_millis,
            mem_bytes: crate::compute_place::plan_mem_on(&plan, Some(offer)),
            disk_bytes: 0,
            needs_git: plan.src.is_some(),
            tier: j.tier(), submitter: j.submitter.clone(),
            gpus: plan.gpu.map_or(0, |g| g.count),
            est_secs: j.est_secs.filter(|e| *e > 0).map(|e| e as u64),
            auto: j.ctl.any.is_some(),
        };
        if let Some(r) = scheduler::never_fits(offer, &probe) {
            pass.fail.push((j.id.clone(), r));
            continue;
        }
        // Secret-env (SE6): a secret plan goes only to a node offering
        // `secret-env` right now; it waits on this server otherwise.
        if !plan.secret_env.is_empty() && !offer.features.iter().any(|f| f == k2_core::compute::proto::secret::FEATURE_SECRET_ENV) {
            wait(secret_feature_wait(), &mut pass);
            continue;
        }
        // `--cache` (protocol 6): only to a node offering `job-cache` (an
        // older one, e.g. rolled back since submit, would refuse the digest).
        if (plan.cache.is_some() && !offer.features.iter().any(|f| f == pcache::FEATURE_JOB_CACHE))
            || (!plan.with.is_empty() && !offer.features.iter().any(|f| f == frames::FEATURE_MULTI_REPO))
        {
            wait(cache_feature_wait(), &mut pass);
            continue;
        }
        // Receipt v2 (protocol 9): only from a node offering `receipt-v2`.
        if plan.receipt_v.is_some() && !offer.features.iter().any(|f| f == k2_core::compute::proto::ci::FEATURE_RECEIPT_V2) {
            wait(receipt_v2_feature_wait(), &mut pass);
            continue;
        }
        // 0.46.14: `--network none` / `--netns-dummy` only to a node that
        // offers them right now.
        if k2_core::compute::proto::jobnet::missing_feature(plan.network.as_ref(), &offer.features)
            .is_some()
        {
            wait(job_network_feature_wait(), &mut pass);
            continue;
        }
        // 0.46.18: `--userns` only to a node this server owns, offering
        // `job-userns` now, where the grant still says `--userns`.
        if let Some(w) = crate::compute_userns_ask::assign_wait(conn, &plan, node_id, &j.workspace_id, &offer.features) {
            wait(w, &mut pass);
            continue;
        }
        // Protocol 12: `--cold-slot` only to a node at protocol 12 now.
        if let Some(w) = crate::compute_cold_slot::assign_wait(conn, &plan, Some(offer), node_id) {
            wait(w, &mut pass);
            continue;
        }
        let class = pshare::JobClass::parse(&j.class).unwrap_or_default();
        let ask = share::ShareAsk { cpu_millis: plan.limits.cpu_millis, mem_bytes: plan.limits.mem_bytes, max_secs: plan.limits.max_secs, exclusive: j.exclusive, class };
        if let Some((code, msg)) = share::share_refusal(&view.limits, &ask) {
            pass.fail.push((j.id.clone(), frames::Refusal::new(code, msg)));
            continue;
        }
        if let Some(b) = &blocked {
            wait(b.clone(), &mut pass);
            continue;
        }
        // Central hold (0.46.17): an auto job waits on this server until
        // the node can start it now (a slot free node-wide, counting what
        // this pass and earlier sends took), never in the node's queue.
        if j.ctl.any.is_some() {
            let cap = store::grant(conn, node_id, &j.workspace_id).map_or(1, |g| crate::compute_place::GrantCaps::of(&g).ws);
            let starts = ws_on.get(&j.workspace_id).copied().unwrap_or(0) < cap
                && hold::starts_now(offer, view, &pend, &sent, j.tier(), plan.limits.cpu_millis, plan.limits.mem_bytes, probe.mem_bytes);
            if let Some(r) = hold::any_hold(true, starts) {
                wait(r, &mut pass);
                continue;
            }
        }
        // T28: Batch to a node without `tiers2` (k2-node 0.46.5 or older)
        // only when the node is idle, one at a time; it goes as Standard.
        if j.tier() == Tier::Batch && !tiers2 {
            if batch_sent || offer.running > 0 || !pass.send.is_empty() || !share::starts_now(view, plan.limits.cpu_millis, plan.limits.mem_bytes) {
                wait(
                    frames::Refusal::new(
                        tiers::codes::BATCH_IDLE_ONLY,
                        "Batch: this node runs a k2-node older than 0.46.6, so the job waits on this server until the node is idle, then runs as Standard",
                    ),
                    &mut pass,
                );
                continue;
            }
            batch_sent = true;
        }
        if room == 0 {
            wait(
                frames::Refusal::new(pshare::codes::TENANT_QUEUE_FULL, "this server's queue on the node is full; it goes in when a place opens"),
                &mut pass,
            );
            continue;
        }
        room -= 1;
        sent.add(plan.limits.cpu_millis, probe.mem_bytes);
        *ws_on.entry(j.workspace_id.clone()).or_insert(0) += 1;
        pass.send.push(j.id.clone());
    }
    pass
}

/// The scheduler's current view of a node (for display): position and
/// reason per queued job.
///
/// Reads on a pooled reader ([`k2_core::db::read`]), never the main lock,
/// and decides outside any lock: a `get` of a queued job runs this on
/// every check, and under the main lock it held up every UI route
/// (0.46.17). `kick` acts on it with compare-and-set writes, as before.
pub fn decision_for(node_id: &str) -> scheduler::Decision {
    let offer = live_view(node_id).2;
    let turns = turns_of(node_id);
    let now = compute::now();
    let backoff = |queued: &[store::JobRow], waiting: &mut BTreeMap<String, (usize, frames::Refusal)>| {
        for j in queued {
            if let Some(nb) = j.ctl.not_before.filter(|nb| *nb > now) {
                let pos = waiting.len() + 1;
                waiting.insert(j.id.clone(), (pos, frames::Refusal::new("retry_backoff", format!("retrying after an infrastructure failure in {}s", nb - now))));
            }
        }
    };
    if let Some((o, v)) = offer.as_ref().filter(|o| share::is_shared(o)).and_then(|o| o.share.as_ref().map(|v| (o, v))) {
        // The shared pass reads as it goes (grants per job): one snapshot.
        let (pass, queued) = k2_core::db::read(|conn| {
            let pause = store::node_by_id(conn, node_id).and_then(|n| n.controller_pause);
            (shared_pass(conn, node_id, o, v, &turns, pause.as_deref()), store::jobs_in_states(conn, node_id, &["queued"]))
        });
        let mut waiting = pass.waiting;
        for (id, r) in pass.fail {
            waiting.insert(id, (0, r));
        }
        backoff(&queued, &mut waiting);
        return scheduler::Decision { place: None, waiting, backfill: None };
    }
    let (pause, queued, active, grants) = k2_core::db::read(|conn| {
        (
            store::node_by_id(conn, node_id).and_then(|n| n.controller_pause),
            store::jobs_in_states(conn, node_id, &["queued"]),
            store::jobs_in_states(conn, node_id, store::ACTIVE_STATES),
            store::grants(conn, Some(node_id), None),
        )
    });
    let (queue, load) = queued_view_of(&queued, &active, offer.as_ref());
    let grants: HashMap<String, crate::compute_place::GrantCaps> =
        grants.into_iter().map(|g| (g.workspace_id.clone(), crate::compute_place::GrantCaps::of(&g))).collect();
    let par = |ws: &str| grants.get(ws).map(|c| c.ws).unwrap_or(1);
    let sub = |ws: &str| grants.get(ws).map(|c| c.submitter).unwrap_or(0);
    let caps = scheduler::Limits { grant_max_parallel: &par, submitter_max_running: &sub };
    let mut d = scheduler::decide_with(now, &queue, &turns, &load, &caps, offer.as_ref(), pause.as_deref());
    backoff(&queued, &mut d.waiting);
    d
}

/// Run `f` holding the placement lock `kick` holds, so no placement can
/// interleave (the cancel route re-reads and decides under it).
pub fn with_kick_lock<T>(f: impl FnOnce() -> T) -> T {
    let _k = KICK.lock().unwrap_or_else(|p| p.into_inner());
    f()
}

/// Send this server's queued jobs into a shared node's queue (§6).
fn kick_shared(node_id: &str, tx: &mpsc::UnboundedSender<Out>, offer: &Offer) {
    let Some(view) = offer.share.as_ref() else { return };
    let turns = turns_of(node_id);
    let now = compute::now();
    // The pass reads and decides on a pooled reader, never under the main
    // lock; only the reasons that changed are written under it, each
    // re-checked there (every send below is compare-and-set too).
    let pass = k2_core::db::read(|conn| {
        let pause = store::node_by_id(conn, node_id).and_then(|n| n.controller_pause);
        shared_pass(conn, node_id, offer, view, &turns, pause.as_deref())
    });
    let stale: Vec<(&String, &frames::Refusal)> = {
        let ids: Vec<&String> = pass.waiting.keys().collect();
        let rows: HashMap<String, store::JobRow> =
            k2_core::db::read(|conn| ids.iter().filter_map(|id| store::job_by_id(conn, id)).map(|j| (j.id.clone(), j)).collect());
        pass.waiting
            .iter()
            .filter(|(id, (_, why))| rows.get(*id).is_some_and(|j| j.state == "queued" && j.reason.as_deref() != Some(why.code.as_str())))
            .map(|(id, (_, why))| (id, why))
            .collect()
    };
    if !stale.is_empty() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (id, why) in stale {
            if let Some(j) = store::job_by_id(&conn, id).filter(|j| j.state == "queued" && j.reason.as_deref() != Some(why.code.as_str())) {
                store::set_job_reason(&conn, &j.id, Some(&why.code), Some(&why.message));
            }
        }
    }
    let mut failed = Vec::new();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (id, why) in &pass.fail {
            // Compare-and-set: a cancel that won keeps its `cancelled`.
            if store::set_job_state_if(&conn, id, "queued", JobState::Failed, Some(&why.code), Some(&why.message), now) == Ok(true) {
                let ws = store::job_by_id(&conn, id).map(|j| j.workspace_id);
                store::record_event(&conn, "controller", "fail", Some(node_id), ws.as_deref(), Some(id), serde_json::json!({"reason": why.code, "detail": why.message}));
                failed.push(id.clone());
            }
        }
    }
    for id in &failed {
        finalize(id);
    }
    let mut sent_any = false;
    for id in pass.send {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(job) = store::job_by_id(&conn, &id) else { continue };
        // Its workspace's node list changed since the sweep above: the next
        // kick fails it; never send it.
        if !k2_core::compute::allow::allows(&conn, &job.workspace_id, node_id) {
            continue;
        }
        let Some(plan) = job.plan() else { continue };
        // The tier only to a node offering `tiers` right now (T11).
        let Some((job, plan)) = fit_plan_to(&conn, job, plan, &offer.features) else { continue };
        let fence = Fence { job_id: job.id.clone(), attempt: job.attempt as u32, generation: job.generation as u32, plan_digest: job.plan_digest.clone() };
        if store::assign_if_queued(&conn, &job.id, now) != Ok(true) {
            continue;
        }
        let (ask_mem, ask_cpu) = (crate::compute_place::plan_mem_on(&plan, Some(offer)), plan.limits.cpu_millis);
        if tx.send(Out::Frame(Box::new(Frame::Assign(Assign { fence, plan })))).is_err() {
            let _ = store::set_job_state(&conn, &job.id, JobState::Queued, Some("node_offline"), None, now);
            return;
        }
        store::record_event(
            &conn,
            "controller",
            "assign",
            Some(node_id),
            Some(&job.workspace_id),
            Some(&job.id),
            serde_json::json!({"generation": job.generation, "shared": true, "class": job.class}),
        );
        drop(conn);
        // Until the node's next offer shows it (CP-A7).
        crate::compute_place::note_pending(node_id, &job.id, ask_mem, ask_cpu, offer.revision, now);
        note_turn(node_id, &job);
        sent_any = true;
    }
    if !failed.is_empty() {
        notify_change();
    } else if sent_any {
        notify_node(node_id);
    }
}

/// Try to place one queued job on `node_id` (a shared node: every job its
/// share has room for goes into the node's queue).
pub fn kick(node_id: &str) {
    let _k = KICK.lock().unwrap_or_else(|p| p.into_inner());
    let Some((tx, offer)) = with_engine(|e| e.conns.get(node_id).map(|c| (c.tx.clone(), c.offer.clone()))) else { return };
    // A queued job on a node its workspace's list no longer names never
    // starts here (0.46.8): failed/node_not_allowed, before any pick.
    crate::compute_allow::sweep_off_list(Some(node_id), None);
    if let Some(o) = offer.clone().filter(share::is_shared) {
        return kick_shared(node_id, &tx, &o);
    }
    let decision = decision_for(node_id);
    // Only the waiting jobs whose row must change (a fail, a new reason)
    // are written, under the main lock; which ones is a pooled read, so a
    // long queue is never walked under the lock on every kick (0.46.17).
    let touch: Vec<&String> = {
        let ids: Vec<&String> = decision.waiting.keys().collect();
        let rows: HashMap<String, store::JobRow> =
            k2_core::db::read(|conn| ids.iter().filter_map(|id| store::job_by_id(conn, id)).map(|j| (j.id.clone(), j)).collect());
        decision
            .waiting
            .iter()
            .filter(|(id, (_, why))| {
                rows.get(*id).is_some_and(|j| j.state == "queued" && (why.code == scheduler::EXCEEDS_NODE_CAPS || j.reason.as_deref() != Some(why.code.as_str())))
            })
            .map(|(id, _)| id)
            .collect()
    };
    let failed = if touch.is_empty() {
        Vec::new()
    } else {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut failed = Vec::new();
        for (id, (_, why)) in touch.into_iter().filter_map(|id| decision.waiting.get_key_value(id)) {
            if let Some(j) = store::job_by_id(&conn, id) {
                // Over the node's caps (queued before this check — e.g. the
                // first kick after 0.46.1 installs — or the node's policy
                // shrank): fail it with the caps in the detail rather than
                // queue forever. Compare-and-set: a cancel that won keeps
                // its `cancelled`.
                if j.state == "queued" && why.code == scheduler::EXCEEDS_NODE_CAPS {
                    if store::set_job_state_if(&conn, id, "queued", JobState::Failed, Some(&why.code), Some(&why.message), compute::now()) == Ok(true) {
                        store::record_event(
                            &conn,
                            "controller",
                            "fail",
                            Some(node_id),
                            Some(&j.workspace_id),
                            Some(id),
                            serde_json::json!({"reason": why.code, "detail": why.message}),
                        );
                        failed.push(id.clone());
                    }
                    continue;
                }
                if j.state == "queued" && j.reason.as_deref() != Some(why.code.as_str()) {
                    store::set_job_reason(&conn, id, Some(&why.code), Some(&why.message));
                }
            }
        }
        failed
    };
    // A job failed here never ran, but its requester still gets its one
    // `[compute]` message (detached, or attached and no longer followed).
    for id in &failed {
        finalize(id);
    }
    if !failed.is_empty() {
        notify_change();
    }
    let Some(id) = decision.place else { return };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(job) = store::job_by_id(&conn, &id) else { return };
    // Its workspace's node list changed since the sweep above: the next
    // kick fails it; never assign it here.
    if !k2_core::compute::allow::allows(&conn, &job.workspace_id, node_id) {
        return;
    }
    let Some(plan) = job.plan() else { return };
    // Secret-env (SE6): never assign a secret plan to a node whose live
    // offer lacks `secret-env` (it would refuse it at assign anyway).
    if !plan.secret_env.is_empty() && !offer.as_ref().is_some_and(|o| o.features.iter().any(|f| f == k2_core::compute::proto::secret::FEATURE_SECRET_ENV)) {
        let w = secret_feature_wait();
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    // `--cache`: the same wait for a node without `job-cache` (protocol 6).
    let has = |feat: &str| offer.as_ref().is_some_and(|o| o.features.iter().any(|f| f == feat));
    if (plan.cache.is_some() && !has(pcache::FEATURE_JOB_CACHE)) || (!plan.with.is_empty() && !has(frames::FEATURE_MULTI_REPO)) {
        let w = cache_feature_wait();
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    // Receipt v2 (protocol 9): never to a node without `receipt-v2` (an
    // older one would compute another plan digest and refuse it).
    if plan.receipt_v.is_some() && !has(k2_core::compute::proto::ci::FEATURE_RECEIPT_V2) {
        let w = receipt_v2_feature_wait();
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    // 0.46.14: never a `--network none` plan to a node that doesn't run it
    // at that network now (an older one would refuse its digest anyway).
    let offered = offer
        .as_ref()
        .map(|o| o.features.clone())
        .unwrap_or_default();
    if k2_core::compute::proto::jobnet::missing_feature(plan.network.as_ref(), &offered).is_some() {
        let w = job_network_feature_wait();
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    // 0.46.18: never a `--userns` plan to a node this server doesn't own,
    // that doesn't offer `job-userns` now, or where the workspace's grant
    // no longer says `--userns`.
    if let Some(w) = crate::compute_userns_ask::assign_wait(&conn, &plan, node_id, &job.workspace_id, &offered) {
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    // Protocol 12: never a `--cold-slot` plan to a node below 12 (it would
    // refuse the digest).
    if let Some(w) = crate::compute_cold_slot::assign_wait(&conn, &plan, offer.as_ref(), node_id) {
        if job.reason.as_deref() != Some(w.code.as_str()) {
            store::set_job_reason(&conn, &job.id, Some(&w.code), Some(&w.message));
        }
        return;
    }
    let features = offer.as_ref().map(|o| o.features.clone()).unwrap_or_default();
    let Some((job, plan)) = fit_plan_to(&conn, job, plan, &features) else { return };
    let fence = Fence { job_id: job.id.clone(), attempt: job.attempt as u32, generation: job.generation as u32, plan_digest: job.plan_digest.clone() };
    // Compare-and-set: the decision was read under a different DB lock,
    // and a cancel may have ended the job since. Never assign over it.
    if store::assign_if_queued(&conn, &job.id, compute::now()) != Ok(true) {
        return;
    }
    // Until the node's next offer shows it (CP-A7).
    let (ask_mem, ask_cpu) = (crate::compute_place::plan_mem_on(&plan, offer.as_ref()), plan.limits.cpu_millis);
    if tx.send(Out::Frame(Box::new(Frame::Assign(Assign { fence, plan })))).is_err() {
        let _ = store::set_job_state(&conn, &job.id, JobState::Queued, Some("node_offline"), None, compute::now());
        return;
    }
    // A backfilled start (it went ahead of an older job waiting for room)
    // says so on its assign event.
    let mut ev = serde_json::json!({"generation": job.generation});
    if let Some(b) = decision.backfill.as_ref() {
        ev["backfill"] = b.message.clone().into();
    }
    store::record_event(&conn, "controller", "assign", Some(node_id), Some(&job.workspace_id), Some(&job.id), ev);
    drop(conn);
    crate::compute_place::note_pending(node_id, &job.id, ask_mem, ask_cpu, offer.as_ref().map(|o| o.revision).unwrap_or(0), compute::now());
    note_turn(node_id, &job);
    notify_node(node_id);
}

/// The stored plan fitted to the node's features before it is sent (T11,
/// [`crate::compute_place::fit_plan`]): no field the node doesn't know (a
/// node rolled back to an older k2-node would refuse the digest), the tier
/// for one that takes it.
/// A changed plan is written back (JSON and digest) while the row is still
/// queued; `None` when it no longer is (a cancel won): don't send.
fn fit_plan_to(conn: &rusqlite::Connection, job: store::JobRow, plan: frames::Plan, features: &[String]) -> Option<(store::JobRow, frames::Plan)> {
    // L5 (T23): the workspace's cap as its grant says right now.
    let caps = store::grant(conn, &job.node_id, &job.workspace_id).map(|g| crate::compute_place::GrantCaps::of(&g));
    let mut fitted = crate::compute_place::fit_plan(&plan, &job, features, caps).unwrap_or_else(|| plan.clone());
    // Git access (protocol 8, GH#78): the workspace's grants covering this
    // node right now, only for a node offering `git-access`.
    fitted.git_access = crate::compute_git::plan_repos_for(conn, &job, features);
    if fitted == plan {
        return Some((job, plan));
    }
    if store::rewrite_queued_plan(conn, &job.id, &fitted, &job.ctl) != Ok(true) {
        return None;
    }
    let job = store::job_by_id(conn, &job.id)?;
    Some((job, fitted))
}

/// A node-queued job a newer `--supersede` replaced, whose cancel the
/// node just answered: its end reason and detail. Only for our own "only
/// if not started" cancel (`pending::CANCEL`), never another end.
fn replaced_end(job: &store::JobRow, asked: Option<&str>) -> Option<(&'static str, Option<String>)> {
    let by = job.ctl.replaced_by.as_deref().filter(|_| asked == Some(pending::CANCEL))?;
    Some((tiers::codes::REPLACED, Some(format!("replaced by job {}", compute::message::short(by)))))
}

/// Why a secret job waits for its node (SE6).
fn secret_feature_wait() -> frames::Refusal {
    frames::Refusal::new(
        k2_core::compute::proto::secret::codes::FEATURE_MISSING,
        "the node doesn't take --secret jobs right now (k2-node 0.46.4 on Linux with the job wall, and trust 'own' for this server)",
    )
}

/// Why a `--cache` job waits for its node (protocol 6): the node's
/// k2-node is older than 0.46.6 (or rolled back since the job was sent).
/// Why a receipt-v2 job waits for its node: it doesn't offer `receipt-v2`
/// (a k2-node before protocol 9, or a node that can't sign its statement).
pub(crate) fn receipt_v2_feature_wait() -> frames::Refusal {
    frames::Refusal::new(
        RECEIPT_V2_WAIT,
        concat!("the node's k2-node doesn't sign receipt v2 yet (protocol 9; ", cli_name!(), " compute node update <node>)"),
    )
}

/// [`receipt_v2_feature_wait`]'s code.
pub const RECEIPT_V2_WAIT: &str = "node_too_old_for_receipt_v2";

/// 0.46.15: a `--network none` / `--netns-dummy` plan waits for a node
/// that runs it at that network (its k2-node, or its executor, was rolled
/// back since submit). Never sent there: it would run with more network.
pub(crate) fn job_network_feature_wait() -> frames::Refusal {
    frames::Refusal::new(
        k2_core::compute::proto::jobnet::codes::JOB_NETWORK_NEEDS_UPDATE,
        format!(
            "the node can't run this job at its --network none (or make its --netns-dummy interfaces) now: it needs k2-node {} and its job wall ({CLI_NAME} compute node update <node>)",
            crate::compute_job_network::NODE_VERSION
        ),
    )
}

fn cache_feature_wait() -> frames::Refusal {
    frames::Refusal::new(
        pcache::codes::NODE_TOO_OLD_FOR_CACHE,
        concat!("the node's k2-node is older than 0.46.6 (--cache and --with need it; ", cli_name!(), " compute node update <node>)"),
    )
}

// ── job caches (`k2 compute cache`, protocol 6) ──────────────────────

/// `cache_get` answers being waited for, by request id.
static CACHE_WAITERS: (Mutex<Option<HashMap<String, Option<CacheView>>>>, Condvar) = (Mutex::new(None), Condvar::new());

fn on_cache_view(node_id: &str, v: CacheView) {
    let (m, cv) = &CACHE_WAITERS;
    let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
    match g.as_mut().and_then(|w| w.get_mut(&v.request_id)) {
        Some(slot) => {
            *slot = Some(v);
            cv.notify_all();
        }
        None => log_debug!("[compute] node {node_id}: cache_view nobody asked for"),
    }
}

/// Ask a node that offers `job-cache` for this server's caches on it (and
/// clear some first), and wait up to `timeout` for the answer. The caller
/// checks the feature: an older node can't parse `cache_get` and would
/// drop the session.
pub fn cache_get(node_id: &str, ask: pcache::CacheGet, timeout: Duration) -> Result<CacheView, (&'static str, String)> {
    let request_id = ask.request_id.clone();
    let (m, cv) = &CACHE_WAITERS;
    m.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(request_id.clone(), None);
    let sent = send_to(node_id, Frame::CacheGet(ask));
    let deadline = Instant::now() + timeout;
    let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        if let Some(Some(v)) = g.as_ref().and_then(|w| w.get(&request_id)) {
            let v = v.clone();
            g.as_mut().map(|w| w.remove(&request_id));
            return Ok(v);
        }
        let now = Instant::now();
        if !sent || now >= deadline {
            g.as_mut().map(|w| w.remove(&request_id));
            return Err(if sent {
                ("cache_timeout", "the node didn't answer about its caches in time; try again".to_string())
            } else {
                (compute::codes::NODE_OFFLINE, "the node is offline".to_string())
            });
        }
        g = cv.wait_timeout(g, deadline - now).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
    }
}

/// Ask the node to stop a job (cancel route).
pub fn send_cancel(node_id: &str, job_id: &str, generation: i64) -> bool {
    send_to(node_id, Frame::Cancel(Cancel { job_id: job_id.into(), generation: generation as u32, reason: "cancelled".into() }))
}

/// Close a node's live connection without revoking it (the node redials).
/// Used by the reconnect contract test to stand in for a network drop.
#[allow(dead_code)]
pub fn drop_connection(node_id: &str) -> bool {
    let tx = with_engine(|e| e.conns.get(node_id).map(|c| c.tx.clone()));
    tx.is_some_and(|tx| tx.send(Out::Close).is_ok())
}

/// Revoke a live node: signed `revoked`, then the socket closes (CN5).
pub fn revoke(node_id: &str) {
    send_to(node_id, Frame::Revoked(Revoked { reason: format!("removed by {}", controller_label()) }));
    let tx = with_engine(|e| e.conns.get(node_id).map(|c| c.tx.clone()));
    if let Some(tx) = tx {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(800));
            let _ = tx.send(Out::Close);
        });
    }
}

/// Start the compute ticker if it isn't running (any compute route or
/// node attach). Needs a tokio runtime; a no-op without one.
pub fn ensure_ticker_started() {
    if tokio::runtime::Handle::try_current().is_ok() {
        ensure_ticker();
    }
}

/// V77: the ticker runs from daemon boot (the node-admin watch calls this
/// every minute, the first time at boot) when compute is on and any node
/// row exists, so queue timeouts, lost nodes, share expiry and the
/// servers mirror never wait for a route call or an attach.
pub fn ensure_ticker_at_boot() {
    if !compute::enabled() || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    // Before boot opened the database there is nothing to check yet (the
    // watch calls again); never panic here.
    let Some(db) = k2_core::db::try_shared() else { return };
    let any = {
        let conn = db.lock();
        !store::list_nodes(&conn, true).is_empty()
    };
    if any {
        ensure_ticker();
    }
}

/// Is the compute ticker running (tests, `status`)?
pub fn ticker_running() -> bool {
    TICKER.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|h| !h.is_finished())
}

/// Periodic upkeep: placements, the never-stuck sweep (queue timeouts,
/// moves, lost nodes), metering, log retention, the compute store's
/// retention (hourly, `compute_retention`).
fn ensure_ticker() {
    let mut g = TICKER.lock().unwrap_or_else(|p| p.into_inner());
    if g.as_ref().is_some_and(|h| !h.is_finished()) {
        return;
    }
    *g = Some(tokio::spawn(async {
            let every = Duration::from_millis(compute::retry::tuning().tick_millis.max(50));
            let mut tick = tokio::time::interval(every);
            let mut last_daily: Option<Instant> = None;
            let mut last_hourly: Option<Instant> = None;
            loop {
                tick.tick().await;
                let daily = last_daily.is_none_or(|t| t.elapsed() > Duration::from_secs(86_400));
                if daily {
                    last_daily = Some(Instant::now());
                }
                let hourly = last_hourly.is_none_or(|t| t.elapsed() > Duration::from_secs(3600));
                if hourly {
                    last_hourly = Some(Instant::now());
                }
                let _ = tokio::task::spawn_blocking(move || {
                    let ids: Vec<(String, &'static str, u64, u64)> = with_engine(|e| {
                        e.conns
                            .iter()
                            .map(|(id, c)| (id.clone(), c.route, c.bytes_in.swap(0, Ordering::Relaxed), c.bytes_out.swap(0, Ordering::Relaxed)))
                            .collect()
                    });
                    for (id, route, bin, bout) in &ids {
                        kick(id);
                        if *bin > 0 || *bout > 0 {
                            let db = k2_core::db::shared();
                            let conn = db.lock();
                            store::add_usage(&conn, id, &day(), route, *bin, *bout);
                        }
                    }
                    if daily {
                        logs::sweep(14);
                    }
                    // The compute store's retention (0.46.17): fetched
                    // artifacts and blobs past the max age or over the cap.
                    if hourly {
                        crate::compute_retention::sweep_tick();
                    }
                    // Machines switched off in Settings: remove once idle.
                    crate::compute_routes::sweep_retiring();
                    let now = compute::now();
                    crate::compute_place::note_tick(now);
                    crate::compute_place::sweep(now);
                    // Shared nodes: expiry notes, the owner's server lists.
                    crate::compute_place::sweep_shares(now);
                    // CE-10: warn a quiet job's session before its stall limit.
                    sweep_stalls(now);
                    // A pinned job that waited long: one note (0.46.17).
                    crate::compute_pinned_wait::sweep(now);
                    // Snapshot ends whose log never came.
                    release_held_ends(Instant::now());
                })
                .await;
            }
    }));
}

#[cfg(test)]
#[path = "compute_ws_ping_tests.rs"]
mod ping_tests;

#[cfg(test)]
#[path = "compute_ws_held_end_tests.rs"]
mod held_end_tests;

#[cfg(test)]
#[path = "compute_ws_tests.rs"]
pub(crate) mod tests;
