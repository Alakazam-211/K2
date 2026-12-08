//! Agent sudo (0.47.1, `prd-agent-toolchains-v1`, the owner's final shape
//! 12-03): what an agent's `sudo …` does on this server.
//!
//! The shim (`scripts/k2-sudo`, staged as `~/.k2/bin/sudo`) hands an agent
//! session's `sudo` to `k2 sudo`, which posts the raw words to
//! `POST /cli/sudo/run`. The daemon parses them (`k2_root_proto::sudo`, the
//! one parser) and decides, from the workspace's fence **at this request**
//! (never the session's start):
//!
//! - **Fenced** (any mode but `off`, an unreadable one included): no root,
//!   ever: `no_root_fenced`, with no way to ask. Even with "Agents can use
//!   sudo without a password" on, even for a package install. The owner's
//!   way to give root is to turn the fence off. ([`FENCED_ONE_OFF_CARD`]
//!   keeps a one-off card for a fenced agent in code, off.)
//! - **A cwd inside a fenced workspace's folder**: refused for every caller
//!   (`cwd_in_fenced_workspace`), so an unfenced agent can't reach into a
//!   fenced one's files as root.
//! - **The switch on** (K5's drop-in, or a NOPASSWD:ALL drop-in set outside
//!   K5): `passthrough`; the shim then runs the real sudo. Audited first.
//! - **A package install** ([`k2_root_proto::sudo::classify`]): the root
//!   helper runs it (`exec run`, approval `install`), no card. The answer
//!   comes when it's done, or after [`Timing::first_wait`] as
//!   `{"status":"running","id":"rr_…"}`; the CLI then long-polls
//!   `GET /cli/sudo/status?id=&wait=25` and, on Ctrl-C, posts
//!   `/cli/sudo/cancel`. A run whose client stops asking about it is
//!   stopped (the lease, [`Timing`]): a client gone before the id reached it
//!   never asks.
//! - **Anything else**: refused at once with the standard permission wall
//!   (`sudo_needs_person`), whose last line is the `sudo.run` Ask-with
//!   line carrying the exact argv ([`k2_root_proto::rootexec::argv_line`]).
//!   The owner's Allow (a fresh confirm, once) runs exactly that argv
//!   (`permission::actions::sudo_run`, approval `card`, ref = the request).
//!
//! Every request and outcome is one `auth_audit` row (`agent-sudo`): the
//! exact argv line, the agent, the kind and the result. Never stdin, never
//! the output. The owner reads them at `GET /cli/sudo/log`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use k2_core::{log_debug, product_name};
use k2_root_proto::login::{LoginVerb, Status as LoginStatus};
use k2_root_proto::rootexec::{self, Approval, RunRequest, RunResult};
use k2_root_proto::sudo::{self, Invocation, Parsed, Use};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;

pub const RUN: &str = "/cli/sudo/run";
pub const CANCEL: &str = "/cli/sudo/cancel";
/// `GET ?id=rr_…&wait=<secs>`: a running install's answer (long-poll).
pub const STATUS: &str = "/cli/sudo/status";
pub const WHOAMI: &str = "/cli/sudo/whoami";
pub const LOG: &str = "/cli/sudo/log";
pub const ROUTES: &[&str] = &[RUN, CANCEL, STATUS, WHOAMI, LOG];
pub const POST_ROUTES: &[&str] = &[RUN, CANCEL];
/// Raw words (32 KiB of argv at most) and up to 64 KiB of stdin, JSON-escaped.
pub const MAX_BODY: usize = 512 * 1024;

/// The `auth_audit` event of every row here.
pub const AUDIT_EVENT: &str = "agent-sudo";
/// The `sudo.run` card's confirm action (`ConfirmAction::SudoRun`).
pub const CONFIRM_ACTION: &str = "sudo-run";

/// A fenced agent's request goes to the `sudo.run` card instead of a
/// refusal. Off: fenced means no root. Not documented anywhere a person
/// reads; the owner's way to give root is to turn the fence off.
pub const FENCED_ONE_OFF_CARD: bool = false;

/// Refusal codes.
pub const NO_ROOT_FENCED: &str = "no_root_fenced";
pub const CWD_IN_FENCED: &str = "cwd_in_fenced_workspace";
/// Any root command but an install, switch off: the `sudo.run` wall.
pub const NEEDS_PERSON: &str = "sudo_needs_person";
/// A command a card can't carry (too long, a control character, or a
/// secret-looking word).
pub const NOT_CARDABLE: &str = "sudo_not_cardable";
pub const NO_ROOT_HELPER: &str = "no_root_helper";

/// The `sudo.run` card's longest argv line.
pub const CARD_ARGV_MAX: usize = 1024;

pub const FENCED_MESSAGE: &str = "This agent is fenced; root is off. To give it root, the owner turns its fence off.";
pub const FENCED_FOLDER_MESSAGE: &str =
    "That folder, or a path in the command, belongs to a fenced agent; root never runs there or touches it. Run it from another folder, on paths outside it.";
pub const TEACH_MESSAGE: &str = concat!(
    "Root commands other than package installs need your person's OK. Ask with the line below; when they approve, ",
    product_name!(),
    " runs exactly that command once and gives you its output and exit code."
);
const CARDS_OFF_MESSAGE: &str = "Root commands other than package installs need your person's OK, and permission cards are off for this agent, so it can't be asked for from here.";

/// The one rule for root installs: an agent may install packages as root
/// exactly when its workspace isn't fenced, read now. Used everywhere.
pub fn may_install(ws: &str) -> bool {
    !crate::agent_isolation::is_fenced(ws)
}

// ── the root helper, behind a seam ──────────────────────────────────

/// What the routes need from the root helper (tests swap it).
pub(crate) trait Host: Send + Sync {
    /// `Ok` when the root helper offers this feature: its own flag,
    /// `namespaces.exec` or `namespaces.login`, never a protocol number
    /// (protocol 25 carries other lanes' features too).
    fn gate(&self, ns: &'static str) -> Result<(), String>;
    fn exec_run(&self, req: &RunRequest) -> Result<RunResult, String>;
    fn exec_stop(&self, id: &str) -> Result<(), String>;
    /// A `login` verb; stdout as text.
    fn login(&self, verb: LoginVerb, stdin: Option<&[u8]>) -> Result<String, String>;
}

/// Does the root helper's `version` answer offer `ns`? `exec` needs its
/// flag AND [`rootexec::EXEC_CWD_FEATURE`] (`exec run` compares the checked
/// folder's device and inode): a helper with `exec` alone would refuse the
/// request's `cwd_dev`/`cwd_ino`, so it isn't asked at all.
pub(crate) fn offers(version: Option<&Value>, ns: &str) -> bool {
    let flag = |n: &str| version.and_then(|v| v.pointer(&format!("/namespaces/{n}"))).and_then(Value::as_bool) == Some(true);
    flag(ns) && (ns != "exec" || flag(rootexec::EXEC_CWD_FEATURE))
}

/// A folder's device and inode now (links followed: callers pass a path
/// whose links are already resolved). `None` when it isn't a folder.
#[cfg(unix)]
pub(crate) fn folder_ident(p: &str) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).ok()?;
    m.is_dir().then(|| (m.dev(), m.ino()))
}

/// No root for agents off Unix: nothing to identify.
#[cfg(not(unix))]
pub(crate) fn folder_ident(_p: &str) -> Option<(u64, u64)> {
    None
}

/// The folder a `sudo.run` card was asked in, by device and inode, per
/// request (its display id), taken at the ask from the folder the ask's
/// fence check read. The click compares the folder as it is then, and the
/// helper compares again. Held by this daemon only: after a restart a
/// waiting card can't be confirmed and its Allow runs nothing (ask again).
/// The request's values are the agent's own words, so the identity never
/// rides in them.
struct AskedFolders {
    by_request: HashMap<String, (u64, u64)>,
    order: std::collections::VecDeque<String>,
}

/// The most asks kept (oldest dropped).
const ASKED_MAX: usize = 4096;
/// The click's refusal when this daemon never saw the card's ask.
pub(crate) const ASKED_FOLDER_UNKNOWN: &str = "the folder this was asked in can't be confirmed (the server restarted since the ask): ask again";

fn asked() -> MutexGuard<'static, AskedFolders> {
    static A: OnceLock<Mutex<AskedFolders>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(AskedFolders { by_request: HashMap::new(), order: std::collections::VecDeque::new() }))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Keep `id` for `request` (the first ask's only: never replaced).
pub(crate) fn remember_asked_folder(request: &str, id: (u64, u64)) {
    let mut a = asked();
    if a.by_request.contains_key(request) {
        return;
    }
    if a.order.len() >= ASKED_MAX {
        if let Some(old) = a.order.pop_front() {
            a.by_request.remove(&old);
        }
    }
    a.by_request.insert(request.to_string(), id);
    a.order.push_back(request.to_string());
}

/// The folder `request` was asked in, if this daemon saw the ask.
pub(crate) fn asked_folder(request: &str) -> Option<(u64, u64)> {
    asked().by_request.get(request).copied()
}

struct RealHost;

impl Host for RealHost {
    fn gate(&self, ns: &'static str) -> Result<(), String> {
        if !cfg!(target_os = "linux") {
            return Err(format!("root isn't available to agents on {}", std::env::consts::OS));
        }
        if let Some(e) = crate::root_helper::system_helpers_off() {
            return Err(e);
        }
        let st = crate::root_helper::state();
        if !st.usable(0) {
            return Err("this server has no root helper".into());
        }
        if offers(st.version_json.as_ref(), ns) {
            Ok(())
        } else {
            Err(format!("this server's root helper doesn't offer {ns} (update it)"))
        }
    }

    fn exec_run(&self, req: &RunRequest) -> Result<RunResult, String> {
        let body = serde_json::to_vec(req).map_err(|e| format!("request: {e}"))?;
        let out = crate::root_helper::call(&["exec".into(), "run".into()], Some(&body))?;
        serde_json::from_slice(&out).map_err(|e| format!("root helper answer: {e}"))
    }

    fn exec_stop(&self, id: &str) -> Result<(), String> {
        crate::root_helper::call(&["exec".into(), "stop".into(), id.into()], None).map(|_| ())
    }

    fn login(&self, verb: LoginVerb, stdin: Option<&[u8]>) -> Result<String, String> {
        let mut argv = vec!["login".to_string()];
        argv.extend(verb.tail());
        crate::root_helper::call_text(&argv, stdin)
    }
}

thread_local! {
    static TEST_HOST: RefCell<Option<Arc<dyn Host>>> = const { RefCell::new(None) };
}

/// The helper in use: the real one, or this thread's test seam.
pub(crate) fn host() -> Arc<dyn Host> {
    if let Some(h) = TEST_HOST.with(|t| t.borrow().clone()) {
        return h;
    }
    Arc::new(RealHost)
}

/// Swap this thread's helper (tests); `None` puts the real one back.
#[cfg(test)]
pub(crate) fn set_host_for_test(h: Option<Arc<dyn Host>>) {
    TEST_HOST.with(|t| *t.borrow_mut() = h);
}

/// `login status`, or `None` without the login verbs.
pub(crate) fn login_status(h: &dyn Host) -> Option<LoginStatus> {
    h.gate("login").ok()?;
    let text = h.login(LoginVerb::Status, None).map_err(|e| log_debug!("[sudo] login status: {e}")).ok()?;
    serde_json::from_str(&text).map_err(|e| log_debug!("[sudo] login status answer: {e}")).ok()
}

/// "Agents can use sudo without a password": `off`, `on` (K5's drop-in) or
/// `on-outside` (only a drop-in K5 didn't write, or a rule only sudo itself
/// shows: `sudo -l -U <user>` as root, a group's rule say).
pub(crate) fn nopasswd_word(st: Option<&LoginStatus>) -> &'static str {
    match st {
        Some(s) if s.nopasswd => "on",
        Some(s) if !s.nopasswd_outside.is_empty() => "on-outside",
        Some(s) if s.sudo_l_nopasswd_all == Some(true) => "on-outside",
        _ => "off",
    }
}

// ── the cwd rule ────────────────────────────────────────────────────

/// `p` with `.` and `..` resolved by name (for a folder that isn't there).
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `p` with links resolved: the whole path when it exists, else its
/// longest existing ancestor resolved and the rest added by name.
fn canonical(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    let mut base = p.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        let (Some(name), Some(parent)) = (base.file_name().map(|n| n.to_os_string()), base.parent().map(Path::to_path_buf)) else {
            return lexical(p);
        };
        rest.push(name);
        base = parent;
        if let Ok(mut c) = std::fs::canonicalize(&base) {
            for r in rest.iter().rev() {
                c.push(r);
            }
            return lexical(&c);
        }
    }
}

/// `p` (absolute) with links resolved, as text: what root would really
/// touch. `None` when it isn't text or isn't a clean absolute path after.
pub(crate) fn real_path(p: &str) -> Option<String> {
    let c = canonical(Path::new(p));
    let s = c.to_str()?.to_string();
    sudo::abs_path_ok(&s).then_some(s)
}

/// The fenced workspaces' folders (links resolved), or "unknown". A
/// database error, or a fenced workspace whose folder is empty or not
/// absolute (a row K5 never writes: `projects.path` is NOT NULL and unique),
/// answers unknown, and every path is then refused: a fence is never read
/// as no fence.
pub(crate) enum Fenced {
    Folders(Vec<(String, PathBuf)>),
    /// The workspace that can't be placed (`?`: the table can't be read).
    Unknown(String),
}

pub(crate) fn fenced_folders() -> Fenced {
    let rows: Result<Vec<(String, String)>, rusqlite::Error> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // A NULL mode is unreadable, so fenced (never "off").
        conn.prepare("SELECT id, path FROM projects WHERE COALESCE(TRIM(isolation_mode), '') != 'off'").and_then(|mut s| {
            let it = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            it.collect()
        })
    };
    let rows = match rows {
        Ok(r) => r,
        Err(e) => {
            log_debug!("[sudo] WARN fenced workspaces can't be read ({e}); every path is refused");
            return Fenced::Unknown("?".into());
        }
    };
    let mut out = Vec::new();
    for (id, path) in rows {
        let p = path.trim();
        if !p.starts_with('/') {
            log_debug!("[sudo] WARN fenced workspace {id} has no absolute folder ({path:?}); every path is refused");
            return Fenced::Unknown(id);
        }
        out.push((id, canonical(Path::new(p))));
    }
    Fenced::Folders(out)
}

impl Fenced {
    /// The id of the fenced workspace whose folder holds `p` (absolute,
    /// links resolved); unknown answers its id for every path.
    pub(crate) fn holding(&self, p: &str) -> Option<String> {
        match self {
            Fenced::Unknown(id) => Some(id.clone()),
            Fenced::Folders(f) => {
                let at = canonical(Path::new(p));
                f.iter().find(|(_, folder)| at.starts_with(folder)).map(|(id, _)| id.clone())
            }
        }
    }
}

/// The id of a fenced workspace whose folder holds `cwd` (links resolved),
/// if any. A database error, or a fenced workspace with no absolute folder,
/// answers "yes": never read as no fence.
pub fn fenced_workspace_holding(cwd: &str) -> Option<String> {
    fenced_folders().holding(cwd)
}

/// The paths an argv names that root would touch: each word that is an
/// absolute path; the value after a word's first `=` when that is one
/// (`--file=/x`, `of=/x`, an `env VAR=/x` word); and each other word with a
/// `/` (not an option, not a URL), taken from `cwd` (`../other/x`).
pub(crate) fn argv_paths(argv: &[String], cwd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in argv {
        if w.starts_with('/') {
            out.push(w.clone());
        } else if w.contains('/') && !w.contains("://") && !w.starts_with('-') && !w.contains('=') {
            out.push(format!("{}/{w}", cwd.trim_end_matches('/')));
        }
        if let Some((_, v)) = w.split_once('=') {
            if v.starts_with('/') {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// The fenced workspace whose folder the command's cwd, or any path its
/// argv names ([`argv_paths`]), falls in, if any: the cwd rule, applied to
/// the argv too (links resolved, `..` resolved).
pub(crate) fn fenced_in_command(argv: &[String], cwd: &str) -> Option<String> {
    let f = fenced_folders();
    std::iter::once(cwd.to_string()).chain(argv_paths(argv, cwd)).find_map(|p| f.holding(&p))
}

// ── runs in flight (`status`, `cancel`) ─────────────────────────────

/// The install's clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// How long `run` waits before it answers `running` with the id.
    pub first_wait: Duration,
    /// A run nobody asked about since the `running` answer (its client went
    /// away before the id reached it) is stopped after this.
    pub lease_unpolled: Duration,
    /// A run whose `status` polls stopped is stopped after this (longer
    /// than a poll's longest wait).
    pub lease_polled: Duration,
}

pub(crate) const TIMING: Timing =
    Timing { first_wait: Duration::from_secs(3), lease_unpolled: Duration::from_secs(10), lease_polled: Duration::from_secs(40) };
/// `status`'s longest wait.
pub const STATUS_WAIT_MAX_SECS: u64 = 25;
/// A finished run's answer stays readable this long.
const KEEP_DONE: Duration = Duration::from_secs(600);

thread_local! {
    static TEST_TIMING: Cell<Option<Timing>> = const { Cell::new(None) };
}

fn timing() -> Timing {
    TEST_TIMING.with(Cell::get).unwrap_or(TIMING)
}

/// This thread's clock (tests); `None` puts the real one back.
#[cfg(test)]
pub(crate) fn set_timing_for_test(t: Option<Timing>) {
    TEST_TIMING.with(|c| c.set(t));
}

struct Run {
    ws: String,
    /// An install run for a client: when it last had word of the run.
    /// `None`: the card's run (no lease).
    seen: Option<Instant>,
    /// It has polled `status`.
    polled: bool,
    /// The final answer: HTTP status and body.
    done: Option<(u16, Value)>,
    done_at: Option<Instant>,
    /// The lease ran out and the run was stopped.
    client_gone: bool,
}

impl Run {
    fn new(ws: &str, leased: bool) -> Run {
        Run { ws: ws.to_string(), seen: leased.then(Instant::now), polled: false, done: None, done_at: None, client_gone: false }
    }
}

struct Runs {
    map: Mutex<HashMap<String, Run>>,
    cv: Condvar,
}

fn runs() -> &'static Runs {
    static R: OnceLock<Runs> = OnceLock::new();
    R.get_or_init(|| Runs { map: Mutex::new(HashMap::new()), cv: Condvar::new() })
}

fn lock_runs() -> MutexGuard<'static, HashMap<String, Run>> {
    runs().map.lock().unwrap_or_else(|p| p.into_inner())
}

fn prune(m: &mut HashMap<String, Run>) {
    m.retain(|_, r| r.done_at.is_none_or(|t| t.elapsed() < KEEP_DONE));
}

/// The run's answer within `max`: `None` when there is no such run,
/// `Some(None)` while it still runs. Each look renews the lease.
fn wait_done(id: &str, max: Duration, poll: bool) -> Option<Option<(u16, Value)>> {
    let deadline = Instant::now() + max;
    let mut m = lock_runs();
    loop {
        let r = m.get_mut(id)?;
        if r.seen.is_some() {
            r.seen = Some(Instant::now());
        }
        r.polled |= poll;
        if let Some(d) = &r.done {
            return Some(Some(d.clone()));
        }
        let now = Instant::now();
        if now >= deadline {
            return Some(None);
        }
        m = runs().cv.wait_timeout(m, deadline - now).unwrap_or_else(|p| p.into_inner()).0;
    }
}

fn hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("the OS random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What one run needs.
pub(crate) struct RunSpec<'a> {
    pub workspace: &'a str,
    pub argv: Vec<String>,
    pub cwd: String,
    /// The checked folder's device and inode ([`folder_ident`]): the helper runs
    /// only in a folder that is still it.
    pub cwd_id: (u64, u64),
    pub env: Vec<(String, String)>,
    pub stdin: String,
    pub timeout_secs: u32,
    pub approval: Approval,
    pub approval_ref: String,
}

fn request_of(s: RunSpec<'_>) -> Result<RunRequest, String> {
    let issued = now_secs();
    let req = RunRequest {
        v: rootexec::WIRE_V,
        id: format!("rr_{}", hex(8)),
        argv: s.argv,
        cwd: s.cwd,
        cwd_dev: s.cwd_id.0,
        cwd_ino: s.cwd_id.1,
        env: s.env,
        stdin: s.stdin,
        timeout_secs: s.timeout_secs.clamp(1, sudo::MAX_TIMEOUT_SECS),
        workspace: s.workspace.to_string(),
        nonce: hex(16),
        issued_at: issued,
        expires_at: issued + 300,
        approval: s.approval,
        approval_ref: s.approval_ref,
    };
    req.check()?;
    Ok(req)
}

/// Run one root command through the helper (`exec run`) and wait for it
/// (the card's run), tracked for `cancel` while it runs.
pub(crate) fn exec(h: &dyn Host, s: RunSpec<'_>) -> Result<RunResult, String> {
    let req = request_of(s)?;
    lock_runs().insert(req.id.clone(), Run::new(&req.workspace, false));
    let r = h.exec_run(&req);
    lock_runs().remove(&req.id);
    runs().cv.notify_all();
    r
}

/// Start one root command on its own thread, with a watcher that stops it
/// when its client's lease runs out. `finish` turns the outcome (and
/// whether the lease ran out) into the final answer and writes its audit
/// row. The run's id.
fn start<F>(h: Arc<dyn Host>, req: RunRequest, t: Timing, finish: F) -> Result<String, String>
where
    F: FnOnce(Result<RunResult, String>, bool) -> (u16, Value) + Send + 'static,
{
    let id = req.id.clone();
    {
        let mut m = lock_runs();
        prune(&mut m);
        m.insert(id.clone(), Run::new(&req.workspace, true));
    }
    let (hr, idr) = (h.clone(), id.clone());
    let spawned = std::thread::Builder::new().name("k2-sudo-run".into()).spawn(move || {
        let r = hr.exec_run(&req);
        let gone = lock_runs().get(&idr).is_some_and(|r| r.client_gone);
        let out = finish(r, gone);
        if let Some(run) = lock_runs().get_mut(&idr) {
            run.done = Some(out);
            run.done_at = Some(Instant::now());
        }
        runs().cv.notify_all();
    });
    if let Err(e) = spawned {
        lock_runs().remove(&id);
        return Err(format!("no thread for the run: {e}"));
    }
    let idw = id.clone();
    let watcher = std::thread::Builder::new().name("k2-sudo-lease".into()).spawn(move || loop {
        let m = lock_runs();
        let mut m = runs().cv.wait_timeout(m, Duration::from_millis(200)).unwrap_or_else(|p| p.into_inner()).0;
        let Some(r) = m.get_mut(&idw) else { return };
        if r.done.is_some() {
            return;
        }
        let lease = if r.polled { t.lease_polled } else { t.lease_unpolled };
        if r.seen.is_some_and(|s| s.elapsed() > lease) {
            r.client_gone = true;
            drop(m);
            log_debug!("[sudo] run {idw}: its client stopped asking; stopping it");
            if let Err(e) = h.exec_stop(&idw) {
                log_debug!("[sudo] exec stop {idw}: {e}");
            }
            return;
        }
    });
    if let Err(e) = watcher {
        // The run still answers `status` and `cancel`; it has no lease.
        log_debug!("[sudo] WARN run {id}: no lease watcher ({e})");
    }
    Ok(id)
}

fn running_json(id: &str, kind: &str, notices: &[String]) -> Value {
    json!({ "status": "running", "id": id, "kind": kind, "approval": Approval::Install.as_str(), "notices": notices })
}

// ── audit ───────────────────────────────────────────────────────────

/// One `agent-sudo` row: who, the exact argv line, the kind, the outcome.
/// Never stdin or output.
pub(crate) fn audit(who: &str, outcome: &str, ingress: &str, detail: Value) {
    let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, who, outcome, ingress, "-", "k2-sudo");
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        log_debug!("[sudo] WARN audit row not written: {e}");
    }
}

fn result_json(r: &RunResult, kind: &str, approval: Approval, notices: &[String]) -> Value {
    json!({
        "status": "done",
        "id": r.id,
        "kind": kind,
        "approval": approval.as_str(),
        "exit": r.exit,
        "timedOut": r.timed_out,
        "stopped": r.stopped,
        "stdout": r.stdout,
        "stderr": r.stderr,
        "millis": r.millis,
        "notices": notices,
    })
}

// ── responses ───────────────────────────────────────────────────────

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        502 => "502 Bad Gateway",
        _ => "500 Internal Server Error",
    }
}

fn answer(status: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(status), content_type: "application/json", body: v.to_string() }
}

fn refused(code: &str, message: impl Into<String>) -> CliResponse {
    answer(403, json!({ "status": "refused", "code": code, "message": message.into() }))
}

fn no_helper(why: &str) -> CliResponse {
    answer(409, json!({ "status": "refused", "code": NO_ROOT_HELPER, "message": format!("Root isn't available on this server ({why}).") }))
}

pub fn too_large() -> CliResponse {
    answer(413, json!({ "status": "refused", "code": "too_large", "message": format!("a request here is at most {} KiB", MAX_BODY / 1024) }))
}

fn bad(message: impl Into<String>) -> CliResponse {
    answer(400, json!({ "status": "refused", "code": "usage", "message": message.into() }))
}

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
}

/// Who asks, for these routes.
enum Asker<'a> {
    /// A harness session (an agent).
    Agent { ws: &'a str },
    /// A K2 shell tab: a person typing inside K2 (its workspace's fence
    /// still decides).
    Shell { ws: &'a str },
    /// The owner token (a terminal outside K2).
    Owner,
}

fn asker(who: &Who) -> Option<Asker<'_>> {
    match who {
        Who::Agent { project_id, .. } => Some(Asker::Agent { ws: project_id }),
        Who::Shell { project_id, .. } => Some(Asker::Shell { ws: project_id }),
        Who::Owner => Some(Asker::Owner),
        _ => None,
    }
}

fn handle_of(ws: &str) -> String {
    crate::permission::present::workspace_handle(ws)
}

/// Every `/cli/sudo/*` route. `ingress`: `tcp` or `cell`.
pub fn handle(path: &str, who: &Who, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    if is_post_route(path) && !is_post {
        return answer(405, json!({ "error": "POST required" }));
    }
    let h = host();
    match path {
        RUN => run(&h, who, body, ingress),
        CANCEL => cancel(h.as_ref(), who, body),
        STATUS => status(who, params),
        WHOAMI => whoami(h.as_ref(), who, params),
        LOG => log(who, params),
        _ => CliResponse::not_found(),
    }
}

fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

// ── POST /cli/sudo/run ──────────────────────────────────────────────

fn run(ha: &Arc<dyn Host>, who: &Who, body: &[u8], ingress: &str) -> CliResponse {
    let h = ha.as_ref();
    let Some(asker) = asker(who) else {
        return refused("forbidden", format!("an agent session, a {} shell tab or the owner token", k2_core::brand::PRODUCT_NAME));
    };
    let v: Value = match serde_json::from_slice(body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return bad("the body is a JSON object: {\"args\": [...], \"cwd\": \"/abs\"}"),
    };
    let Some(args) = v.get("args").and_then(Value::as_array) else {
        return bad("args: the words after sudo, as a list");
    };
    let args: Vec<String> = match args.iter().map(|a| a.as_str().map(str::to_string)).collect::<Option<Vec<_>>>() {
        Some(a) => a,
        None => return bad("args: every word is a string"),
    };
    let stdin = str_field(&v, "stdin").unwrap_or("").to_string();
    if stdin.len() > sudo::MAX_STDIN || stdin.contains('\0') {
        return bad(format!("stdin is at most {} KiB of text", sudo::MAX_STDIN / 1024));
    }
    let inv = match sudo::parse_sudo(&args) {
        Ok(Parsed::Run(inv)) => inv,
        Ok(local) => return local_answer(h, who, &local),
        Err(r) => return refused(r.code, r.message),
    };
    let cwd = match inv.chdir.as_deref().or_else(|| str_field(&v, "cwd")).unwrap_or("/") {
        c if sudo::abs_path_ok(c) => c.to_string(),
        c => return bad(format!("cwd {c:?} is not an absolute folder")),
    };
    // The folder root would really start in (links resolved): what the
    // fence rule checks, what the card shows and what the helper opens
    // (without following a link, so one swapped in since is refused).
    let Some(cwd) = real_path(&cwd) else {
        return bad(format!("cwd {cwd:?} is not a folder path {} can use", k2_core::brand::PRODUCT_NAME));
    };
    let line = rootexec::argv_line(&inv.argv);
    let (who_user, ws) = match &asker {
        Asker::Agent { ws } => (format!("agent:{}", handle_of(ws)), Some(*ws)),
        Asker::Shell { ws } => (format!("shell:{}", handle_of(ws)), Some(*ws)),
        Asker::Owner => ("owner".to_string(), None),
    };
    let base = json!({ "workspace": ws, "argv": line, "cwd": cwd, "stdinBytes": stdin.len() });
    let row = |outcome: &str, extra: Value| {
        let mut d = base.clone();
        if let (Some(o), Some(e)) = (d.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        audit(&who_user, outcome, ingress, d);
    };

    // The checked folder's identity, read with the fence check below (the
    // same resolved path).
    let checked_id = folder_ident(&cwd);
    // The fence, now.
    if let Some(ws) = ws {
        let (folder, fenced) = crate::agent_isolation::workspace_and_fence(ws);
        if folder.is_none() && !fenced {
            row("refused", json!({ "code": "no_workspace" }));
            return refused("no_workspace", "this session's workspace is gone");
        }
        if fenced && !(FENCED_ONE_OFF_CARD && matches!(asker, Asker::Agent { .. })) {
            row("refused", json!({ "code": NO_ROOT_FENCED }));
            return refused(NO_ROOT_FENCED, FENCED_MESSAGE);
        }
        // The cwd, and every path the command names (its argv and its
        // `VAR=value` words), against the fenced agents' folders.
        if let Some(held_by) = fenced_in_command(&card_argv(&inv), &cwd) {
            row("refused", json!({ "code": CWD_IN_FENCED, "fencedWorkspace": held_by }));
            return refused(CWD_IN_FENCED, FENCED_FOLDER_MESSAGE);
        }
    }

    // A person (a K2 shell tab, the owner token): the real sudo.
    if !matches!(asker, Asker::Agent { .. }) {
        row("passthrough", json!({ "kind": "person" }));
        return answer(200, json!({ "status": "passthrough", "notices": inv.notices }));
    }
    let ws = ws.unwrap_or_default();
    let fenced_card = crate::agent_isolation::is_fenced(ws);

    // "Agents can use sudo without a password".
    if !fenced_card && nopasswd_word(login_status(h).as_ref()) != "off" {
        row("passthrough", json!({ "kind": "switch" }));
        return answer(200, json!({ "status": "passthrough", "notices": inv.notices }));
    }

    if let Err(why) = h.gate("exec") {
        row("refused", json!({ "code": NO_ROOT_HELPER }));
        return no_helper(&why);
    }

    // A package install from the configured repositories, by name, with no
    // `VAR=value` word but DEBIAN_FRONTEND: no card.
    if let (Use::Install(kind), false) = (sudo::classify_with_env(&inv.argv, &inv.env), fenced_card) {
        if !may_install(ws) {
            row("refused", json!({ "code": NO_ROOT_FENCED }));
            return refused(NO_ROOT_FENCED, FENCED_MESSAGE);
        }
        // The folder the fence rule checked, by device and inode: the helper
        // runs only in a folder that is still it.
        let Some(cwd_id) = checked_id else {
            row("refused", json!({ "code": rootexec::BAD_CWD }));
            return bad(format!("cwd {cwd:?} is not a folder on this server"));
        };
        let spec = RunSpec {
            workspace: ws,
            argv: inv.argv.clone(),
            cwd: cwd.clone(),
            cwd_id,
            env: inv.env.clone(),
            stdin,
            timeout_secs: inv.timeout_secs.unwrap_or(sudo::DEFAULT_TIMEOUT_SECS),
            approval: Approval::Install,
            approval_ref: String::new(),
        };
        let req = match request_of(spec) {
            Ok(r) => r,
            Err(e) => {
                let (code, why) = helper_failure(&e);
                row("failed", json!({ "kind": kind.as_str(), "approval": "install", "code": code }));
                return answer(502, json!({ "status": "refused", "code": "root_run_failed", "helperCode": code, "message": format!("Nothing ran: {why}.") }));
            }
        };
        // The outcome's row and answer, on the run's own thread.
        let (kind_s, notices) = (kind.as_str().to_string(), inv.notices.clone());
        let (who_r, ingress_r, base_r) = (who_user.clone(), ingress.to_string(), base.clone());
        let finish = move |r: Result<RunResult, String>, gone: bool| {
            let row = |outcome: &str, extra: Value| {
                let mut d = base_r.clone();
                if let (Some(o), Some(e)) = (d.as_object_mut(), extra.as_object()) {
                    o.extend(e.clone());
                }
                audit(&who_r, outcome, &ingress_r, d);
            };
            match r {
                Ok(r) => {
                    let outcome = if gone { "stopped" } else { "done" };
                    row(outcome, json!({ "kind": kind_s, "approval": "install", "id": r.id, "exit": r.exit, "timedOut": r.timed_out, "stopped": r.stopped, "clientGone": gone }));
                    let mut v = result_json(&r, &kind_s, Approval::Install, &notices);
                    v["clientGone"] = json!(gone);
                    (200, v)
                }
                Err(e) => {
                    let (code, why) = helper_failure(&e);
                    row("failed", json!({ "kind": kind_s, "approval": "install", "code": code, "clientGone": gone }));
                    (502, json!({ "status": "refused", "code": "root_run_failed", "helperCode": code, "message": format!("Nothing ran: {why}.") }))
                }
            }
        };
        let t = timing();
        let id = match start(ha.clone(), req, t, finish) {
            Ok(id) => id,
            Err(e) => {
                log_debug!("[sudo] {e}");
                row("failed", json!({ "kind": kind.as_str(), "approval": "install", "code": "root_run_failed" }));
                return answer(502, json!({ "status": "refused", "code": "root_run_failed", "message": "Nothing ran: the server couldn't start it." }));
            }
        };
        return match wait_done(&id, t.first_wait, false) {
            Some(Some((code, v))) => answer(code, v),
            _ => answer(200, running_json(&id, kind.as_str(), &inv.notices)),
        };
    }

    // Anything else: the person's OK, on the `sudo.run` card.
    card_refusal(&inv, &cwd, &stdin, ws, row)
}

/// The argv a card carries: `VAR=value` words become `env VAR=value …`.
pub(crate) fn card_argv(inv: &Invocation) -> Vec<String> {
    if inv.env.is_empty() {
        return inv.argv.clone();
    }
    let mut out = vec!["env".to_string()];
    out.extend(inv.env.iter().map(|(n, v)| format!("{n}={v}")));
    out.extend(inv.argv.iter().cloned());
    out
}

/// Why `line` (and the `cwd` it runs in) can't go on a card, if it can't.
/// A card shows plain printable ASCII only (the Steward's ruling, 12-08): a
/// control character, an accent, an emoji, or an invisible or
/// direction-changing character could make the card read as another
/// command than the one that runs.
pub(crate) fn not_cardable_why(line: &str, cwd: &str) -> Option<&'static str> {
    if line.chars().count() > CARD_ARGV_MAX {
        Some("This command is too long to go on a card. Put it in a script inside your workspace and ask for that.")
    } else if line.chars().any(char::is_control) || cwd.chars().any(char::is_control) {
        Some("This command holds a control character (a newline or a tab), so it can't go on a card.")
    } else if !sudo::card_text_ok(line) || !sudo::card_text_ok(cwd) {
        Some("This command or its folder holds a character outside plain ASCII (an accent, an emoji, or an invisible or direction-changing character), so it can't go on a card. Put it in a script inside your workspace and ask for that.")
    } else if crate::permission::routes::secret_shaped(line) {
        Some("This command holds what looks like a secret, and a secret never goes on a card. Read it from the vault inside a script instead.")
    } else {
        None
    }
}

fn card_refusal(inv: &Invocation, cwd: &str, stdin: &str, ws: &str, row: impl Fn(&str, Value)) -> CliResponse {
    let argv = card_argv(inv);
    let line = rootexec::argv_line(&argv);
    if let Some(why) = not_cardable_why(&line, cwd) {
        row("refused", json!({ "code": NOT_CARDABLE }));
        return refused(NOT_CARDABLE, why);
    }
    let mut message = if k2_core::permission::gate::enabled_for(ws) { TEACH_MESSAGE.to_string() } else { CARDS_OFF_MESSAGE.to_string() };
    if !stdin.is_empty() {
        message.push_str(" Text piped in isn't carried: the approved command runs with no input.");
    }
    row("refused", json!({ "code": NEEDS_PERSON, "card": crate::permission::actions::sudo_run::ACTION, "cardArgv": line }));
    answer(
        403,
        json!({
            "status": "refused",
            "code": NEEDS_PERSON,
            "message": message,
            "argv": line,
            "cwd": cwd,
            "notices": inv.notices,
        }),
    )
}

/// A helper refusal as a code and plain words for the agent (lane A: the
/// bare code on stderr, exit 2 or 3). The helper's own text goes only to
/// the daemon log: it can name install steps for the owner.
pub(crate) fn helper_failure(e: &str) -> (&'static str, &'static str) {
    log_debug!("[sudo] root helper: {e}");
    const KNOWN: &[(&str, &str)] = &[
        (rootexec::NOT_AN_INSTALL, "the root helper didn't take it as a package install"),
        (rootexec::NONCE_USED, "the request went stale; ask again"),
        (rootexec::EXPIRED, "the request went stale; ask again"),
        (rootexec::PROGRAM_NOT_FOUND, "that program isn't on this server's root PATH"),
        (rootexec::PROGRAM_NOT_ROOT_OWNED, "that program, or a folder or link on its way, isn't root's alone, so root won't run it"),
        (rootexec::BAD_CWD, "its folder is missing or became a link"),
        ("busy", "the root helper is busy; try again in a minute"),
        (rootexec::BAD_REQUEST, "the root helper refused the request"),
    ];
    KNOWN.iter().find(|(c, _)| e.contains(c)).copied().unwrap_or(("root_run_failed", "the root helper didn't run it (the server's log says why)"))
}

fn local_answer(h: &dyn Host, who: &Who, local: &Parsed) -> CliResponse {
    let (word, text) = match local {
        Parsed::Help => (
            "help",
            concat!(
                "sudo here runs one command as root for this agent through ",
                product_name!(),
                ". Package installs run at once; any other command needs a person's OK on a card. A fenced agent has no root. Options: -n, -D <dir>, -T <secs>, -u root."
            )
            .to_string(),
        ),
        Parsed::Version => ("version", format!("{} sudo", product_name!())),
        Parsed::List => ("list", whoami_text(&whoami_value(h, who))),
        Parsed::Validate => ("validate", "There is no sudo ticket to refresh here: each command is decided on its own.".into()),
        Parsed::Reset => ("reset", String::new()),
        Parsed::Run(_) => unreachable!("a run is not a local answer"),
    };
    answer(200, json!({ "status": "local", "answer": word, "text": text }))
}

// ── POST /cli/sudo/cancel ───────────────────────────────────────────

fn cancel(h: &dyn Host, who: &Who, body: &[u8]) -> CliResponse {
    let Some(asker) = asker(who) else {
        return refused("forbidden", format!("an agent session, a {} shell tab or the owner token", k2_core::brand::PRODUCT_NAME));
    };
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(id) = str_field(&v, "id").filter(|i| rootexec::run_id_ok(i)) else {
        return bad("id: the run's rr_ id");
    };
    let owner_ws = lock_runs().get(id).filter(|r| r.done.is_none()).map(|r| r.ws.clone());
    let Some(owner_ws) = owner_ws else {
        return answer(404, json!({ "status": "refused", "code": "not_running", "message": "no such run is running" }));
    };
    if !mine(&asker, &owner_ws) {
        return answer(404, json!({ "status": "refused", "code": "not_running", "message": "no such run is running" }));
    }
    match h.exec_stop(id) {
        Ok(()) => answer(200, json!({ "status": "stopping", "id": id })),
        Err(e) => {
            log_debug!("[sudo] exec stop {id}: {e}");
            answer(502, json!({ "status": "refused", "code": "root_stop_failed", "message": "the root helper didn't stop it" }))
        }
    }
}

fn mine(asker: &Asker<'_>, run_ws: &str) -> bool {
    match asker {
        Asker::Agent { ws } | Asker::Shell { ws } => *ws == run_ws,
        Asker::Owner => true,
    }
}

// ── GET /cli/sudo/status ────────────────────────────────────────────

/// A run's answer: the final one when it's done (the same status and body
/// `run` would have given), else `running`, after waiting up to `wait`
/// seconds (at most [`STATUS_WAIT_MAX_SECS`]). Its own workspace's runs
/// only (the owner token: any). Each call renews the run's lease.
fn status(who: &Who, params: &HashMap<String, String>) -> CliResponse {
    let Some(asker) = asker(who) else {
        return refused("forbidden", format!("an agent session, a {} shell tab or the owner token", k2_core::brand::PRODUCT_NAME));
    };
    let Some(id) = params.get("id").map(String::as_str).filter(|i| rootexec::run_id_ok(i)) else {
        return bad("id: the run's rr_ id");
    };
    let wait = match params.get("wait").map(|w| w.parse::<u64>()) {
        None => 0,
        Some(Ok(w)) => w.min(STATUS_WAIT_MAX_SECS),
        Some(Err(_)) => return bad(format!("wait: whole seconds, 0 to {STATUS_WAIT_MAX_SECS}")),
    };
    let none = || answer(404, json!({ "status": "refused", "code": "no_such_run", "message": "no such run (a finished run's answer is kept for 10 minutes)" }));
    let run_ws = lock_runs().get(id).map(|r| r.ws.clone());
    match run_ws {
        Some(ws) if mine(&asker, &ws) => {}
        _ => return none(),
    }
    match wait_done(id, Duration::from_secs(wait), true) {
        None => none(),
        Some(Some((code, v))) => answer(code, v),
        Some(None) => answer(200, json!({ "status": "running", "id": id })),
    }
}

// ── GET /cli/sudo/whoami ────────────────────────────────────────────

fn whoami_value(h: &dyn Host, who: &Who) -> Value {
    let (fenced, person) = match asker(who) {
        Some(Asker::Agent { ws }) => (crate::agent_isolation::is_fenced(ws), false),
        Some(Asker::Shell { ws }) => (crate::agent_isolation::is_fenced(ws), true),
        _ => (false, true),
    };
    root_value(h, fenced, person)
}

/// What root an agent (`person` false) or a person has, given the fence.
fn root_value(h: &dyn Host, fenced: bool, person: bool) -> Value {
    let helper = h.gate("exec").is_ok();
    let nopasswd = nopasswd_word(login_status(h).as_ref());
    let root = if fenced {
        "none"
    } else if person || nopasswd != "off" {
        "passthrough"
    } else if helper {
        "installs+cards"
    } else {
        "none"
    };
    json!({ "fenced": fenced, "root": root, "nopasswd": nopasswd, "helper": helper })
}

fn whoami_text(v: &Value) -> String {
    match v["root"].as_str().unwrap_or("none") {
        "none" if v["fenced"] == json!(true) => FENCED_MESSAGE.to_string(),
        "none" => "Root isn't available on this server.".to_string(),
        "passthrough" => "Root commands run with the server's own sudo (agents may use sudo without a password).".to_string(),
        _ => "Package installs run as root at once. Any other root command needs your person's OK on a card, once per command.".to_string(),
    }
}

/// `?workspace=<id>` from a person (the owner token or a login): that
/// workspace's agent, for Settings' "No root: fenced" (`fenced`, the
/// fence's `isolationMode`, and the agent's `root`). An agent or a shell
/// tab always reads its own.
fn whoami(h: &dyn Host, who: &Who, params: &HashMap<String, String>) -> CliResponse {
    if asker(who).is_none() && !matches!(who, Who::Login { .. }) {
        return refused("forbidden", format!("an agent session, a {} shell tab or a person", k2_core::brand::PRODUCT_NAME));
    }
    let person = matches!(who, Who::Owner | Who::Login { .. });
    match params.get("workspace").map(|w| w.trim()).filter(|w| !w.is_empty()) {
        Some(ws) if person => {
            let mode = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                conn.query_row("SELECT isolation_mode FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0))
            };
            let mode = match mode {
                Ok(m) => m.trim().to_string(),
                Err(rusqlite::Error::QueryReturnedNoRows) => {
                    return answer(404, json!({ "status": "refused", "code": "no_workspace", "message": "no such workspace" }));
                }
                // Unreadable: fenced below (never read as no fence).
                Err(e) => {
                    log_debug!("[sudo] WARN workspace {ws}: its fence can't be read ({e})");
                    "?".to_string()
                }
            };
            let fenced = crate::agent_isolation::is_fenced(ws);
            let mut v = root_value(h, fenced, false);
            v["workspace"] = json!(ws);
            v["isolationMode"] = json!(mode);
            answer(200, v)
        }
        _ => answer(200, whoami_value(h, who)),
    }
}

// ── GET /cli/sudo/log ───────────────────────────────────────────────

fn log(who: &Who, params: &HashMap<String, String>) -> CliResponse {
    if !(who.is_admin() || matches!(who, Who::Shell { .. })) {
        return refused("owner_only", "the owner (or an admin) reads the root log");
    }
    let limit = params.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(k2_core::auth_audit::DEFAULT_TAIL);
    // Read wide, then keep these events.
    match k2_core::auth_audit::tail(k2_core::auth_audit::MAX_TAIL) {
        Ok(rows) => {
            let mut rows: Vec<Value> = rows
                .into_iter()
                .filter(|r| matches!(r.get("event").and_then(Value::as_str), Some(AUDIT_EVENT) | Some(crate::server_login_routes::AUDIT_EVENT)))
                .collect();
            let keep = limit.clamp(1, k2_core::auth_audit::MAX_TAIL);
            if rows.len() > keep {
                rows.drain(..rows.len() - keep);
            }
            answer(200, json!({ "rows": rows }))
        }
        Err(e) => answer(500, json!({ "status": "refused", "code": "audit_unreadable", "message": e })),
    }
}

// ── the card's run (`permission::actions::sudo_run`) ────────────────

/// Why the approved run can't go ahead now (the fence, and the cwd rule
/// for the cwd and every path in the argv, read at the click), or `None`.
pub(crate) fn card_blocked(ws: &str, argv: &[String], cwd: &str) -> Option<String> {
    let (folder, fenced) = crate::agent_isolation::workspace_and_fence(ws);
    if folder.is_none() && !fenced {
        return Some("the agent's workspace is gone".into());
    }
    if fenced && !FENCED_ONE_OFF_CARD {
        return Some("the agent is fenced now: root is off for it".into());
    }
    if !sudo::abs_path_ok(cwd) {
        return Some(format!("cwd {cwd:?} is not an absolute folder"));
    }
    if fenced_in_command(argv, cwd).is_some() {
        return Some("a folder this command uses belongs to a fenced agent; root never runs there".into());
    }
    None
}

/// The confirm prompt's words for a `sudo.run` request (its display id):
/// the agent and the exact command.
pub(crate) fn confirm_text(request: Option<&str>) -> Option<String> {
    let req = crate::permission::store::get_by_display_id(request?).ok()??;
    if req.action != crate::permission::actions::sudo_run::ACTION {
        return None;
    }
    let argv = req.params.get("argv").and_then(Value::as_str)?;
    let cwd = req.params.get("cwd").and_then(Value::as_str).unwrap_or("/");
    Some(format!("run as root for {}: {argv} (in {cwd})", handle_of(&req.workspace_id)))
}

/// Run the card's exact argv once, as the person allowed it (approval
/// `card`, ref = the request). Audited.
pub(crate) fn run_approved(ws: &str, argv: Vec<String>, cwd: &str, request: &str, by: &str) -> Result<RunResult, String> {
    let h = host();
    let line = rootexec::argv_line(&argv);
    let row = |outcome: &str, extra: Value| {
        let mut d = json!({ "workspace": ws, "argv": line, "cwd": cwd, "approval": "card", "ref": request, "allowedBy": by });
        if let (Some(o), Some(e)) = (d.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        audit(&format!("agent:{}", handle_of(ws)), outcome, "card", d);
    };
    if let Some(why) = card_blocked(ws, &argv, cwd) {
        row("refused", json!({ "why": why }));
        return Err(why);
    }
    // The folder as it really is now (links resolved); the helper opens
    // exactly this path without following a link.
    let Some(real_cwd) = real_path(cwd) else {
        row("refused", json!({ "why": "cwd" }));
        return Err(format!("cwd {cwd:?} is not a folder path root can use"));
    };
    // The folder it was asked in (device and inode at the ask) is still the
    // folder at that path: a folder renamed onto it since runs nothing.
    let Some(asked_id) = asked_folder(request) else {
        row("refused", json!({ "why": "asked folder unknown" }));
        return Err(ASKED_FOLDER_UNKNOWN.to_string());
    };
    if folder_ident(&real_cwd) != Some(asked_id) {
        row("refused", json!({ "why": "folder changed", "code": rootexec::BAD_CWD }));
        return Err(format!("the folder {real_cwd} is not the one this was asked in (it was moved or replaced): ask again"));
    }
    if let Err(why) = h.gate("exec") {
        row("refused", json!({ "code": NO_ROOT_HELPER }));
        return Err(format!("root isn't available on this server ({why})"));
    }
    let spec = RunSpec {
        workspace: ws,
        argv,
        cwd: real_cwd,
        cwd_id: asked_id,
        env: Vec::new(),
        stdin: String::new(),
        timeout_secs: sudo::DEFAULT_TIMEOUT_SECS,
        approval: Approval::Card,
        approval_ref: request.to_string(),
    };
    match exec(h.as_ref(), spec) {
        Ok(r) => {
            row("done", json!({ "kind": "card", "id": r.id, "exit": r.exit, "timedOut": r.timed_out, "stopped": r.stopped }));
            Ok(r)
        }
        Err(e) => {
            let (code, why) = helper_failure(&e);
            row("failed", json!({ "kind": "card", "code": code }));
            Err(why.to_string())
        }
    }
}

#[cfg(test)]
#[path = "agent_sudo_tests.rs"]
pub(crate) mod tests;
