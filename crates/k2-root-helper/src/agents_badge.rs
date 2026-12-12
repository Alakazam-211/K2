//! `agents badge …`, protocol 23 (`namespaces.agentbadge`,
//! `k2_root_proto::agent_badge`): the kernel checks for enrolled fenced
//! scopes. Available only where our provisioning placed the marker; there
//! the daemon turns them on by default once the folder fence is on for an
//! agent in the agent scopes, unless the owner turned them off.
//!
//! - `enable` (needs the marker): the state file says on, and clears the
//!   owner's off. Loads nothing.
//! - `disable` (the owner's off): unloads everything (every `k2b_dev` copy
//!   under the agent slices, the links, the pins), then writes off and
//!   records the owner's off (`ownerOff`: the daemon's default never turns
//!   the checks back on). Never refused.
//! - `status`: what is on, loaded and counted, and the owner's off. Always
//!   answers.
//! - `load` (needs the marker and the state on): checks the kernel, makes
//!   the maps, loads the five programs from their pinned objects, attaches
//!   the taggers and the socket hooks, pins them, runs the load-time test.
//!   Any failure unloads everything and records why.
//! - `check` (needs the state on): the health checks the daemon runs every
//!   60 s; a fault (or the marker gone) unloads. Disagreements are counted,
//!   never a fault. Also drops entries for scopes that have ended.
//! - `allow <ws> <sid> [path…]`: lists the session's hook socket (and any
//!   extra socket paths) for the workspace's agent by (device, inode),
//!   replacing what an earlier `allow` for that session wrote. A failure
//!   unloads (the session itself is never refused).
//! - `agents scope … fenced devices badge` ([`enrol`]): after the terminal
//!   device rule is on, the scope is enrolled: its id → the agent, the
//!   session's own pty tagged for the agent, `k2b_dev` attached beside the
//!   device rule. Never refuses the scope: anything off answers
//!   `badge: off: <reason>` and the scope runs with the device rule only.
//! - `k2-root-helper badge-unload` ([`root_unload`]): real uid 0 only (a
//!   root shell, not the daemon's sudo rule); only unloads, and records the
//!   owner's off as `disable` does.
//!
//! Record mode (protocol 26, `namespaces.agentbadge-record`):
//!
//! - `agents scope … open record [sid=<sid>]` ([`enrol_record`]): the open
//!   scope is enrolled with the record flag: its id → the agent (flag
//!   set), its own pty tagged when it has one (a job or service has none),
//!   `k2b_dev` attached. The programs count, never refuse, for it. A
//!   failure answers `off: <reason>` for that scope only and never unloads
//!   the checks; `k2b_dev` is never left on a scope without its entry (it
//!   is attached after the entry and detached before the entry goes).
//! - `sid=` on either mode: once enrolled, the session's hook socket
//!   (`<cells>/<sid>.sock`) must be listed for the agent at its current
//!   inode; counted in status (`hookChecksPassed`, `hookChecksMissing`)
//!   and said in the answer (`hook`). Never refuses or unloads.
//! - `agents badge record-on` (daemon, on the owner's action only): clears
//!   the owner's record off.
//! - `k2-root-helper agents-record-off` ([`root_record_off`]): real uid 0
//!   only. Records the owner's off for the record default, detaches
//!   `k2b_dev` from every scope in the open slice and drops every record
//!   entry; record enrolments answer off until `record-on`. Enforcing
//!   scopes and the checks are untouched.
//!
//! The K2 Web fleet procedure for a box where record mode must stop (no
//! daemon needed, sessions keep running): from a root shell on the box,
//! `sudo /usr/local/libexec/k2-root-helper agents-record-off`. Its answer
//! must say `"ok": true`, `"ownerRecordOff": true` and `"recordEnrolled":
//! 0` (the audit log has the `agents_record_off` line); exit 3 with
//! `errors` names a scope whose program couldn't be detached (it keeps its
//! entry; run it again, or `badge-unload` to take the kernel checks off as
//! a whole). It stays off across restarts and updates until the owner's
//! own on (`agents badge record-on`, sent by the daemon only on the
//! owner's action).
//!
//! Every badge verb first reconciles: the state off with pins present means
//! clean up.

use std::collections::BTreeMap;
use std::ffi::OsStr;

use k2_root_proto::agent_badge::objects;
use k2_root_proto::agent_badge::{self as badge, kernel_dev, sock_key, BadgeVerb, Reason, Status, ALLOW_FS, MARKER, STATE_FILE};
use k2_root_proto::agent_cgroup::AgentWs;
use k2_root_proto::agent_scope::{scope_cgroup, Kind, ScopeId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::caller::Caller;
use crate::ctx::{Ctx, Fail, HResult, ProcHandle};
use crate::fsx::Dir;

type J = serde_json::Value;

/// Why the checks are off: a reason and a detail (no secrets, no paths of
/// sessions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Off {
    pub reason: Reason,
    pub detail: String,
}

impl Off {
    pub fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Off { reason, detail: detail.into() }
    }
}

/// What a load recorded: the link and program ids of the four tracing
/// programs, `k2b_dev`'s tag, the recursion misses at load, the counters'
/// baseline after the load-time test.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    /// Object name → (link id, program id).
    pub links: BTreeMap<String, (u32, u32)>,
    /// `k2b_dev`'s program tag (hex).
    pub dev_tag: String,
    /// Object name → recursion misses when recorded.
    pub misses: BTreeMap<String, u64>,
    /// The tag array's size.
    pub num_tags: u32,
    /// Counters after the load-time test: (past end, disagreements, inbound).
    pub baseline: (u64, u64, u64),
    pub test_passed_at: u64,
    /// Protocol 26: object name -> the SHA-256 pin of the program this load
    /// loaded (this build's [`objects::SHA256`]). A record written by a
    /// 23-26 helper has none: its programs and maps predate record mode
    /// (4-byte `SCOPE_AGENT` values, no record branch), so a record
    /// enrolment answers off over them ([`enrol_record`]).
    #[serde(default)]
    pub objects: BTreeMap<String, String>,
}

/// This build's object pins, as a load records them.
pub fn this_build_objects() -> BTreeMap<String, String> {
    objects::SHA256.iter().map(|(n, h)| (n.to_string(), h.to_string())).collect()
}

/// The words when a record enrolment finds programs an earlier helper loaded.
/// Status has no field for it: after a helper update over a load, record
/// mode stays off (each record enrolment answers these words) until the
/// next load; the checks are not reloaded at the update, so running fenced
/// sessions keep theirs.
pub const LOADED_BY_EARLIER_HELPER: &str = "loaded by an earlier helper (record mode needs this helper's programs; they load at the next load)";

/// What the health read found now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Object name → (link id, program id), for the links found pinned.
    pub links: BTreeMap<String, (u32, u32)>,
    pub misses: BTreeMap<String, u64>,
    /// (past end, disagreements, inbound).
    pub counters: (u64, u64, u64),
    /// Scope ids in `SCOPE_AGENT`.
    pub scopes: Vec<u64>,
    /// Protocol 26: the record counters (unix connect, unix send, pty open,
    /// device), since the load.
    pub recorded: [u64; 4],
}

/// One program named `k2b_dev` an unload found attached to a cgroup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCopy {
    pub prog_id: u32,
    pub tag: String,
    /// The cgroup's path under the cgroup root.
    pub cgroup: String,
    /// The tag is one this box recorded at a load.
    pub known: bool,
    /// Under the agent slices (detached) or outside them (never touched).
    pub inside: bool,
    pub detached: bool,
}

/// What an unload did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unloaded {
    /// `k2b_dev` copies detached from cgroups under the agent slices,
    /// whatever their tag.
    pub detached: u64,
    /// Of those, copies with a tag this box never recorded.
    pub unknown: u64,
    /// Programs named `k2b_dev` on cgroups outside the agent slices: left
    /// alone and reported.
    pub outside: u64,
    /// Each copy found, inside or outside.
    pub copies: Vec<DevCopy>,
    /// Load-time test scopes removed.
    pub test_scopes: u64,
    /// `k2b_*` programs still loaded after the unload (the kernel frees
    /// them a moment later; a number that stays is shown in status).
    pub left: u64,
    pub errors: Vec<String>,
}

/// `/proc/<pid>/fd/0` as `stat` (following the link) sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fd0 {
    pub is_char: bool,
    pub rdev: u64,
    pub dev: u64,
    pub ino: u64,
}

/// The session's terminal held open by root while it is tagged; closed on drop.
pub trait HeldTty {
    /// `fstat` of the open descriptor.
    fn fstat(&self) -> Fd0;
}

/// Everything that touches the kernel, behind a trait so the fake-box
/// tests never call `bpf()`.
pub trait Badge {
    /// Read and check what a load needs from this kernel.
    fn preflight(&self, ctx: &Ctx) -> Result<Plan, Off>;
    /// Make the maps, load and attach, pin, run the load-time test. On an
    /// error nothing is left loaded or pinned.
    fn load(&self, ctx: &Ctx, plan: &Plan) -> Result<Loaded, Off>;
    /// Detach every `k2b_dev` copy whose tag is in `tags` under the agent
    /// slices, remove load-time test scopes, unpin, remove the pin folder.
    fn unload(&self, ctx: &Ctx, tags: &[String]) -> Unloaded;
    /// The pin folder exists.
    fn pinned(&self, ctx: &Ctx) -> bool;
    /// Read the links, recursion misses, counters and enrolled scopes.
    fn health(&self, ctx: &Ctx) -> Result<Health, Off>;
    /// `stat` of `/proc/<pid>/fd/0`.
    fn fd0(&self, ctx: &Ctx, pid: u32) -> Option<Fd0>;
    /// `st_dev` of the host's devpts (`/dev/pts`).
    fn host_pts_dev(&self, ctx: &Ctx) -> Option<u64>;
    /// Open `/proc/<pid>/fd/0` (`O_RDWR|O_NOCTTY|O_NONBLOCK`).
    fn open_fd0(&self, ctx: &Ctx, pid: u32) -> Result<Box<dyn HeldTty>, String>;
    /// `SCOPE_AGENT[scope] = (agent, flags)`, then `NUM_TAGS[pty] = agent`
    /// when a pty is given, then `k2b_dev` attached to the scope's cgroup
    /// (in that order: the program is never on a scope without its entry).
    fn enrol(&self, ctx: &Ctx, cgroup: &Dir, scope: u64, agent: u32, flags: u32, pty: Option<u32>) -> Result<(), String>;
    /// Detach every program named `k2b_dev` from this one cgroup (protocol
    /// 26: before a record scope's entry goes). The number detached.
    fn detach_dev(&self, ctx: &Ctx, cgroup: &Dir) -> Result<u64, String>;
    /// Remove a scope's entry (and its pty's tag if given). Best effort.
    fn unenrol(&self, ctx: &Ctx, scope: u64, pty: Option<u32>);
    /// Remove then add `ALLOW_SOCK` keys.
    fn set_allow(&self, ctx: &Ctx, remove: &[[u8; 16]], add: &[[u8; 16]]) -> Result<(), String>;
    /// The daemon user's home folder.
    fn home_of(&self, user: &str) -> Option<String>;
    /// `statfs` magic of the filesystem a directory is on.
    fn fs_magic(&self, dir: &Dir) -> Option<i64>;
    /// The session-start rows (round 4's caller-keyed rows) in throwaway
    /// scopes; `Err` names the rows not as wanted.
    fn session_check(&self, ctx: &Ctx) -> Result<(), Off>;
    /// From inside the scope (a forked probe root moves into it), open pty
    /// `pty` by name: the session's own terminal must open once it is tagged.
    fn own_terminal_check(&self, ctx: &Ctx, cgroup: &Dir, pty: u32) -> Result<(), Off>;
}

/// What preflight found on this kernel (passed to the load).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub values: k2_root_proto::agent_badge::objects::Values,
    /// Object name → the function's BTF id.
    pub attach_ids: BTreeMap<String, u32>,
    pub num_tags: u32,
    pub scope_level: u32,
}

/// The helper's record ([`STATE_FILE`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub on: bool,
    #[serde(default)]
    pub loaded: Option<Loaded>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub at: Option<u64>,
    /// Workspace → agent id, for this load.
    #[serde(default)]
    pub agents: BTreeMap<String, u32>,
    #[serde(default)]
    pub next_agent: u32,
    /// `<ws>:<sid>` → the `ALLOW_SOCK` keys its last `allow` wrote (hex).
    #[serde(default)]
    pub sessions: BTreeMap<String, Vec<String>>,
    /// `<ws>:<scope id>` → (cgroup id, pty number).
    #[serde(default)]
    pub scopes: BTreeMap<String, (u64, u32)>,
    /// Every `k2b_dev` tag this box ever loaded (hex): off detaches copies
    /// with these tags.
    #[serde(default)]
    pub dev_tags: Vec<String>,
    #[serde(default)]
    pub unknown_copies: u64,
    #[serde(default)]
    pub outside_copies: u64,
    /// Enrolments since the load whose checks passed.
    #[serde(default)]
    pub session_checks_passed: u64,
    /// `<ws>:<sid>` → its hook socket's absolute path, as listed: `check`
    /// drops the session's entries once that path is gone or names
    /// another socket (the session ended).
    #[serde(default)]
    pub session_hooks: BTreeMap<String, String>,
    /// The owner turned the checks off (`disable`, or `badge-unload` from a
    /// root shell); `enable` clears it. The daemon's default (on where the
    /// marker is and the folder fence is on) never enables while it is set.
    #[serde(default)]
    pub owner_off: bool,
    /// Protocol 26: `<ws>:<scope id>` → cgroup id, for record scopes (their
    /// entries carry the record flag; `scopes` keeps the enforcing ones).
    #[serde(default)]
    pub record_scopes: BTreeMap<String, u64>,
    /// Protocol 26: the owner's off for the record default
    /// (`agents-record-off` from a root shell); `record-on` clears it.
    #[serde(default)]
    pub owner_record_off: bool,
    /// Protocol 26: enrolments with a session id whose hook socket was
    /// listed for the agent at its current inode, and those where it wasn't.
    #[serde(default)]
    pub hook_checks_passed: u64,
    #[serde(default)]
    pub hook_checks_missing: u64,
    /// Protocol 26: `<ws>:<sid>` of sessions enrolled in record mode with
    /// their session id: `allow` lists their sockets under the workspace's
    /// record id, never its enforcing one.
    #[serde(default)]
    pub record_sessions: std::collections::BTreeSet<String>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex16(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let mut k = [0u8; 16];
    for (i, c) in k.iter_mut().enumerate() {
        *c = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(k)
}

// ── the marker and the state file ───────────────────────────────────────

/// The marker is in place: `/etc/k2-root-helper` root's alone (not group
/// or other writable), the marker a regular file, root's, not group or
/// other writable, read without following a link. Only read here, never
/// written.
pub fn marker(ctx: &Ctx) -> Result<(), Reason> {
    let (dir, name) = MARKER.rsplit_once('/').expect("a fixed path");
    let d = ctx.dir(dir).map_err(|_| Reason::NoMarker)?;
    if crate::creds::root_only(ctx, &d, "x").is_err() {
        return Err(Reason::MarkerDirNotRootOnly);
    }
    match d.open_regular(OsStr::new(name)) {
        Ok(Some((_, st))) if crate::fsx::mode(&st) & 0o022 == 0 && (!ctx.real_owners || st.st_uid == 0) => Ok(()),
        _ => Err(Reason::NoMarker),
    }
}

fn state_dir(ctx: &Ctx) -> HResult<Dir> {
    let (dir, _) = STATE_FILE.rsplit_once('/').expect("a fixed path");
    let (parent, name) = dir.rsplit_once('/').expect("a fixed path");
    let base = ctx.dir(parent).map_err(|e| Fail::io_err("open /var/lib", e))?;
    if base.kind(OsStr::new(name)).map_err(|e| Fail::io_err("stat", e))? == crate::fsx::Kind::Missing {
        base.mkdir(OsStr::new(name), 0o755).map_err(|e| Fail::io_err("mkdir the helper's state folder", e))?;
    }
    let d = ctx.dir(dir).map_err(|e| Fail::io_err("open the helper's state folder", e))?;
    crate::creds::root_only(ctx, &d, "refused: /var/lib/k2-root-helper is not root's alone")?;
    Ok(d)
}

/// The most `read_state` reads; `write_state` never writes more.
pub const STATE_READ_MAX: u64 = 1 << 20;

/// The most sessions with listed sockets at once (with 16 extra paths each
/// the record stays under [`STATE_READ_MAX`]). Past it, `allow` unloads
/// with `map_full` (said in status, the audit and the daemon's log).
pub const ALLOW_SESSIONS_MAX: usize = 1024;

/// The state; missing, unreadable or not root's alone means off. A record
/// longer than [`STATE_READ_MAX`] reads as on with nothing loaded and the
/// `map_full` reason (never as off).
pub fn read_state(ctx: &Ctx) -> State {
    let (dir, name) = STATE_FILE.rsplit_once('/').expect("a fixed path");
    let Ok(d) = ctx.dir(dir) else { return State::default() };
    if crate::creds::root_only(ctx, &d, "x").is_err() {
        return State::default();
    }
    match d.open_regular(OsStr::new(name)) {
        Ok(Some((f, st))) if crate::fsx::mode(&st) & 0o022 == 0 && (!ctx.real_owners || st.st_uid == 0) => {
            use std::io::Read;
            let mut b = Vec::new();
            if f.take(STATE_READ_MAX + 1).read_to_end(&mut b).is_err() {
                return State::default();
            }
            if b.len() as u64 > STATE_READ_MAX {
                return State { on: true, reason: Some(Reason::MapFull.key().to_string()), at: Some(now()), ..State::default() };
            }
            serde_json::from_slice(&b).unwrap_or_default()
        }
        _ => State::default(),
    }
}

pub fn write_state(ctx: &Ctx, s: &State) -> HResult<()> {
    let (_, name) = STATE_FILE.rsplit_once('/').expect("a fixed path");
    let d = state_dir(ctx)?;
    let bytes = serde_json::to_vec_pretty(s).map_err(|_| Fail::io("encode the kernel checks' state"))?;
    if bytes.len() as u64 > STATE_READ_MAX {
        return Err(Fail::io("the kernel checks' state would be longer than it can be read"));
    }
    d.write_atomic(OsStr::new(name), &bytes, 0o600, ctx.root_owner()).map_err(|e| Fail::io_err("write the kernel checks' state", e))
}

/// The answer's status part, from the state (and the marker).
pub fn status_of(ctx: &Ctx, s: &State) -> Status {
    // Loaded: the record and the pins both say so (a state write that
    // failed after an unload leaves the record behind).
    let loaded = s.loaded.is_some() && ctx.badge.pinned(ctx);
    let mut st = Status {
        available: marker(ctx).is_ok(),
        on: s.on,
        loaded,
        reason: if loaded {
            None
        } else if s.loaded.is_some() {
            Some(Reason::Unloaded.key().to_string())
        } else {
            s.reason.clone()
        },
        at: s.at,
        test_passed_at: s.loaded.as_ref().map(|l| l.test_passed_at),
        enrolled: s.scopes.len() as u64,
        unknown_copies: s.unknown_copies,
        outside_copies: s.outside_copies,
        session_checks_passed: s.session_checks_passed,
        owner_off: s.owner_off,
        record_enrolled: s.record_scopes.len() as u64,
        owner_record_off: s.owner_record_off,
        hook_checks_passed: s.hook_checks_passed,
        hook_checks_missing: s.hook_checks_missing,
        ..Status::default()
    };
    if let (Some(l), true, Ok(h)) = (&s.loaded, loaded, ctx.badge.health(ctx)) {
        st.past_end = h.counters.0.saturating_sub(l.baseline.0);
        st.disagreements = h.counters.1.saturating_sub(l.baseline.1);
        st.inbound = h.counters.2.saturating_sub(l.baseline.2);
        st.recursion_misses = h.misses.values().sum::<u64>().saturating_sub(l.misses.values().sum::<u64>());
        let [unix_conn, unix_send, pty_open, dev] = h.recorded;
        st.recorded = k2_root_proto::agent_badge::Recorded { unix_conn, unix_send, pty_open, dev };
    }
    st
}

fn answer(ctx: &Ctx, s: &State, extra: J) -> J {
    let mut j = serde_json::to_value(status_of(ctx, s)).expect("a status");
    j["ok"] = true.into();
    if let (Some(m), J::Object(x)) = (j.as_object_mut(), extra) {
        m.extend(x);
    }
    j
}

/// Unload everything and record why; the state's `on` is left as it is.
fn unload_as_off(ctx: &Ctx, s: &mut State, why: Option<&Off>) -> Unloaded {
    let mut tags = s.dev_tags.clone();
    if let Some(l) = &s.loaded {
        if !tags.contains(&l.dev_tag) {
            tags.push(l.dev_tag.clone());
        }
    }
    let u = ctx.badge.unload(ctx, &tags);
    s.loaded = None;
    s.agents.clear();
    s.next_agent = badge::progs::FIRST_AGENT_ID;
    s.sessions.clear();
    s.session_hooks.clear();
    s.scopes.clear();
    s.record_scopes.clear();
    s.record_sessions.clear();
    s.hook_checks_passed = 0;
    s.hook_checks_missing = 0;
    s.unknown_copies = u.unknown;
    s.outside_copies = u.outside;
    s.session_checks_passed = 0;
    s.reason = why.map(|o| o.reason.key().to_string()).or(Some(Reason::Unloaded.key().to_string()));
    s.at = Some(now());
    let line = json!({
        "ns": "agents",
        "verb": "agents badge",
        "event": "kernel_checks_unloaded",
        "reason": s.reason,
        "detail": why.map(|o| o.detail.clone()),
        "detached": u.detached,
        "unknownCopies": u.unknown,
        "outsideCopies": u.outside,
        "copies": u.copies,
        "left": u.left,
        "errors": u.errors.len(),
    });
    ctx.audit.line(&line.to_string());
    u
}

/// The state off with pins present: clean up (S7). On with a record of a
/// load but nothing pinned (the server restarted): not loaded, so the
/// next `load` loads again.
fn reconcile(ctx: &Ctx, s: &mut State) {
    let pinned = ctx.badge.pinned(ctx);
    if (!s.on && (s.loaded.is_some() || pinned)) || (s.on && s.loaded.is_none() && pinned) {
        unload_as_off(ctx, s, None);
        let _ = write_state(ctx, s);
    } else if s.on && s.loaded.is_some() && !pinned {
        unload_as_off(ctx, s, Some(&Off::new(Reason::Unloaded, "nothing pinned (the server restarted)")));
        let _ = write_state(ctx, s);
    }
}

pub fn run(ctx: &Ctx, v: &BadgeVerb, stdin: &[u8], who: &Caller) -> HResult<J> {
    let mut s = read_state(ctx);
    if !matches!(v, BadgeVerb::Status) {
        reconcile(ctx, &mut s);
    }
    match v {
        BadgeVerb::Enable => enable(ctx, s),
        BadgeVerb::Disable => disable(ctx, s),
        BadgeVerb::Status => Ok(answer(ctx, &s, json!({}))),
        BadgeVerb::Load => load(ctx, s),
        BadgeVerb::Check => check(ctx, s),
        BadgeVerb::Allow { ws, sid } => {
            let paths = badge::allow_paths(stdin).map_err(Fail::argv)?;
            allow(ctx, who, s, ws, sid, &paths)
        }
        BadgeVerb::Release { ws, sid } => release(ctx, s, ws, sid),
        BadgeVerb::RecordOn => record_on(ctx, s),
    }
}

/// `agents badge record-on` (protocol 26): the owner's own action clears
/// the owner's record off. Loads and enrols nothing.
fn record_on(ctx: &Ctx, mut s: State) -> HResult<J> {
    let was = s.owner_record_off;
    s.owner_record_off = false;
    write_state(ctx, &s)?;
    if was {
        ctx.audit.line(&json!({ "ns": "agents", "verb": "agents badge record-on", "event": "agents_record_on" }).to_string());
    }
    Ok(answer(ctx, &s, json!({ "recordOn": true, "was": if was { "off" } else { "on" } })))
}

/// A session ended: drop what `allow` listed for it. Never refused for the
/// checks' state; a removal the map refuses keeps the record (the next
/// `check` drops it once its hook socket is gone).
fn release(ctx: &Ctx, mut s: State, ws: &AgentWs, sid: &str) -> HResult<J> {
    let session = format!("{}:{sid}", ws.as_str());
    let Some(hex_keys) = s.sessions.get(&session).cloned() else {
        // A record session enrolled with its id but never listed: its mark
        // goes too (nothing else would drop it).
        if s.record_sessions.remove(&session) {
            write_state(ctx, &s)?;
        }
        return Ok(answer(ctx, &s, json!({ "release": "none" })));
    };
    let keys: Vec<[u8; 16]> = hex_keys.iter().filter_map(|h| unhex16(h)).collect();
    if s.loaded.is_some() && ctx.badge.pinned(ctx) {
        if let Err(why) = ctx.badge.set_allow(ctx, &keys, &[]) {
            return Ok(answer(ctx, &s, json!({ "release": format!("kept: {why}") })));
        }
    }
    s.sessions.remove(&session);
    s.session_hooks.remove(&session);
    s.record_sessions.remove(&session);
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({ "release": "dropped", "removed": keys.len() })))
}

fn not_available(r: Reason) -> Fail {
    Fail::state(format!("agents badge refused: {}", r.text()))
}

fn badge_off() -> Fail {
    Fail::state("agents badge refused: badge_off (the kernel checks are off)")
}

fn enable(ctx: &Ctx, mut s: State) -> HResult<J> {
    marker(ctx).map_err(not_available)?;
    s.on = true;
    s.owner_off = false;
    s.at = Some(now());
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({})))
}

/// Unload first, then write off and the owner's off (a crash between leaves
/// the state on with nothing pinned, which the next verb reconciles).
fn disable(ctx: &Ctx, mut s: State) -> HResult<J> {
    let u = unload_as_off(ctx, &mut s, None);
    s.on = false;
    s.owner_off = true;
    s.reason = None;
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({ "detached": u.detached, "left": u.left })))
}

fn scopes_on(ctx: &Ctx) -> bool {
    use k2_root_proto::agent_scope::Level;
    [Level::Top, Level::Agents(Kind::Fenced)].iter().all(|l| {
        let d = ctx.p(&format!("{}{}", crate::agents::CGROUP_FS, l.cgroup()));
        std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir())
    })
}

fn load(ctx: &Ctx, mut s: State) -> HResult<J> {
    if !s.on {
        return Err(badge_off());
    }
    marker(ctx).map_err(not_available)?;
    if s.loaded.is_some() {
        return Ok(answer(ctx, &s, json!({ "already": true })));
    }
    let res = if scopes_on(ctx) { ctx.badge.preflight(ctx).and_then(|plan| ctx.badge.load(ctx, &plan)) } else { Err(Off::new(Reason::ScopesOff, "")) };
    match res {
        Ok(mut l) => {
            // What was loaded: this build's objects (the loader takes only
            // the embedded, hash-checked ones).
            l.objects = this_build_objects();
            if !s.dev_tags.contains(&l.dev_tag) {
                s.dev_tags.push(l.dev_tag.clone());
            }
            s.loaded = Some(l);
            s.agents.clear();
            s.next_agent = badge::progs::FIRST_AGENT_ID;
            s.sessions.clear();
            s.scopes.clear();
            s.record_scopes.clear();
            s.record_sessions.clear();
            s.reason = None;
            s.at = Some(now());
            ctx.audit.line(&json!({ "ns": "agents", "verb": "agents badge load", "event": "kernel_checks_loaded" }).to_string());
        }
        Err(off) => {
            // The load cleans up after itself; this also catches a partial one.
            unload_as_off(ctx, &mut s, Some(&off));
        }
    }
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({})))
}

/// The health checks against the load's record. `None`: healthy.
pub fn fault(l: &Loaded, h: &Health) -> Option<Off> {
    for (name, ids) in &l.links {
        match h.links.get(name) {
            None => return Some(Off::new(Reason::TaggerFault, format!("{name} is not attached"))),
            Some(now) if now != ids => return Some(Off::new(Reason::TaggerFault, format!("{name} is not the program loaded"))),
            _ => {}
        }
    }
    for (name, at_load) in &l.misses {
        match h.misses.get(name) {
            Some(n) if n == at_load => {}
            Some(_) => return Some(Off::new(Reason::RecursionMiss, name.clone())),
            None => return Some(Off::new(Reason::TaggerFault, format!("{name}'s counters can't be read"))),
        }
    }
    if h.counters.0 > l.baseline.0 {
        return Some(Off::new(Reason::TaggerFault, "a pty number past the end of the tags"));
    }
    if h.scopes.len() as u32 >= badge::SCOPE_AGENT_MAX {
        return Some(Off::new(Reason::MapFull, "scope_agent"));
    }
    None
}

fn check(ctx: &Ctx, mut s: State) -> HResult<J> {
    if !s.on {
        return Err(badge_off());
    }
    if let Err(r) = marker(ctx) {
        if s.loaded.is_some() || ctx.badge.pinned(ctx) {
            unload_as_off(ctx, &mut s, Some(&Off::new(if r == Reason::NoMarker { Reason::MarkerRemoved } else { r }, "")));
            write_state(ctx, &s)?;
        }
        return Ok(answer(ctx, &s, json!({})));
    }
    let Some(l) = s.loaded.clone() else { return Ok(answer(ctx, &s, json!({}))) };
    let h = match ctx.badge.health(ctx) {
        Ok(h) => h,
        Err(off) => {
            unload_as_off(ctx, &mut s, Some(&off));
            write_state(ctx, &s)?;
            return Ok(answer(ctx, &s, json!({})));
        }
    };
    if let Some(off) = fault(&l, &h) {
        unload_as_off(ctx, &mut s, Some(&off));
        write_state(ctx, &s)?;
        return Ok(answer(ctx, &s, json!({})));
    }
    // Scopes that have ended: drop their entries. Only when the listing
    // is whole: a scope not confirmed gone keeps its entry (its session
    // still opens its own terminal and the ones it makes).
    let mut dropped = 0u64;
    let listed = match live_scope_ids(ctx) {
        Some(live) => {
            for id in &h.scopes {
                if !live.contains(id) {
                    ctx.badge.unenrol(ctx, *id, None);
                    dropped += 1;
                }
            }
            s.scopes.retain(|_, (id, _)| live.contains(id));
            s.record_scopes.retain(|_, id| live.contains(id));
            true
        }
        None => false,
    };
    // Sessions that have ended (their hook socket gone): drop their
    // listed sockets.
    let ended = drop_ended_sessions(ctx, &mut s);
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({ "dropped": dropped, "scopesListed": listed, "sessionsDropped": ended })))
}

/// The cgroup ids (inode numbers) of the scopes under the fenced and open
/// slices now (record scopes live in the open one); `None` when the listing
/// isn't whole (anything but a missing slice, an entry that is a file, or a
/// scope that went away meanwhile).
fn live_scope_ids(ctx: &Ctx) -> Option<std::collections::BTreeSet<u64>> {
    let mut out = std::collections::BTreeSet::new();
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENOTDIR);
    for kind in [Kind::Fenced, Kind::Open] {
        let slice = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(kind));
        let d = match ctx.dir(&slice) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for name in d.entries().ok()? {
            match d.sub(&name) {
                Ok(sub) => match sub.stat_self() {
                    Ok(st) => {
                        out.insert(st.st_ino as u64);
                    }
                    Err(e) if gone(&e) => {}
                    Err(_) => return None,
                },
                Err(e) if gone(&e) => {}
                Err(_) => return None,
            }
        }
    }
    Some(out)
}

/// Drop the listed sockets of sessions whose hook socket is gone or is
/// another socket now. A path that can't be read keeps its entries.
fn drop_ended_sessions(ctx: &Ctx, s: &mut State) -> u64 {
    let mut ended = Vec::new();
    for (session, path) in &s.session_hooks {
        let Some((dir, name)) = path.rsplit_once('/') else { continue };
        let Ok(d) = ctx.dir(if dir.is_empty() { "/" } else { dir }) else { continue };
        let hook = s.sessions.get(session).and_then(|v| v.first()).and_then(|h| unhex16(h));
        match d.lstat(OsStr::new(name)) {
            Ok(None) => ended.push(session.clone()),
            Ok(Some(st)) => {
                if hook.is_some_and(|k| k[8..16] != (st.st_ino as u64).to_le_bytes()) {
                    ended.push(session.clone());
                }
            }
            Err(_) => {}
        }
    }
    let mut n = 0;
    for session in ended {
        let keys: Vec<[u8; 16]> = s.sessions.get(&session).map(|v| v.iter().filter_map(|h| unhex16(h)).collect()).unwrap_or_default();
        if ctx.badge.set_allow(ctx, &keys, &[]).is_ok() {
            s.sessions.remove(&session);
            s.session_hooks.remove(&session);
            s.record_sessions.remove(&session);
            n += 1;
        }
    }
    n
}

/// The workspace's enforcing id (its fenced scopes).
fn agent_of(s: &mut State, ws: &str) -> u32 {
    id_for(s, ws.to_string())
}

/// Protocol 26: the workspace's record id, its own and never the enforcing
/// one, so a fenced session never matches the sockets made in, or the ptys
/// tagged for, an open session of the same agent (the programs allow only
/// on an equal id). Kept under `<ws>:record` (a workspace id has no `:`).
fn record_agent_of(s: &mut State, ws: &str) -> u32 {
    id_for(s, format!("{ws}:record"))
}

fn id_for(s: &mut State, key: String) -> u32 {
    if let Some(a) = s.agents.get(&key) {
        return *a;
    }
    let a = s.next_agent.max(badge::progs::FIRST_AGENT_ID);
    s.next_agent = a + 1;
    s.agents.insert(key, a);
    a
}

/// A listed socket's key for another agent id (the first four bytes).
fn rekey(mut k: [u8; 16], agent: u32) -> [u8; 16] {
    k[..4].copy_from_slice(&agent.to_le_bytes());
    k
}

/// Move a session's listed sockets to `agent`'s id (the map, then the
/// state). `false` when the map refused: the state keeps the old list, and
/// the next `allow` for the session lists under the id its mark says and
/// removes the old keys (a key already gone counts as removed).
fn move_session_keys(ctx: &Ctx, s: &mut State, session: &str, agent: u32) -> bool {
    let old: Vec<[u8; 16]> = s.sessions.get(session).map(|v| v.iter().filter_map(|h| unhex16(h)).collect()).unwrap_or_default();
    if old.is_empty() {
        return true;
    }
    let new: Vec<[u8; 16]> = old.iter().map(|k| rekey(*k, agent)).collect();
    let remove: Vec<[u8; 16]> = old.iter().filter(|k| !new.contains(k)).copied().collect();
    if ctx.badge.set_allow(ctx, &remove, &new).is_err() {
        return false;
    }
    s.sessions.insert(session.to_string(), new.iter().map(|k| hex(k)).collect());
    true
}

/// A socket at `dir/name`: opened without following a link, a socket,
/// owned by `uid` when given, one link only when not, on ext4, xfs or
/// tmpfs. Its key for `agent`.
fn socket_key(ctx: &Ctx, dir: &str, name: &str, agent: u32, owner: Option<u32>) -> Result<[u8; 16], String> {
    let d = ctx.dir(dir).map_err(|e| format!("its folder can't be opened ({})", e.kind()))?;
    let st = d.lstat(OsStr::new(name)).map_err(|e| format!("it can't be read ({})", e.kind()))?.ok_or("it doesn't exist")?;
    if crate::fsx::mode(&st) & (libc::S_IFMT as u32) != libc::S_IFSOCK as u32 {
        return Err("it is not a socket".into());
    }
    match owner {
        Some(uid) if st.st_uid != uid => return Err("it is not the server's service user's".into()),
        None if st.st_nlink != 1 => return Err("it has more than one link".into()),
        _ => {}
    }
    let magic = ctx.badge.fs_magic(&d).ok_or("its filesystem can't be read")?;
    if !ALLOW_FS.iter().any(|(m, _)| *m == magic) {
        return Err("it is on a filesystem the checks don't list sockets on (ext4, xfs and tmpfs only)".into());
    }
    let dev = kernel_dev(st.st_dev as u64).ok_or("its device number doesn't fit the kernel's encoding")?;
    if st.st_ino == 0 {
        return Err("inode 0".into());
    }
    Ok(sock_key(agent, dev, st.st_ino as u64))
}

fn allow(ctx: &Ctx, who: &Caller, mut s: State, ws: &AgentWs, sid: &str, paths: &[String]) -> HResult<J> {
    if !s.on {
        return Err(badge_off());
    }
    marker(ctx).map_err(not_available)?;
    if s.loaded.is_none() {
        return Ok(answer(ctx, &s, json!({ "allow": "off: not loaded" })));
    }
    let (entry, _unit, uid) = crate::agents::daemon_unit(ctx, who)?;
    let mut hook_path = String::new();
    let res = (|| -> Result<Vec<[u8; 16]>, String> {
        let home = ctx.badge.home_of(&entry.user).ok_or("the server's service user's home is unknown")?;
        // A record session's sockets go under the record id only.
        let agent = if s.record_sessions.contains(&format!("{}:{sid}", ws.as_str())) { record_agent_of(&mut s, ws.as_str()) } else { agent_of(&mut s, ws.as_str()) };
        let cells = format!("{}/{}/run/cells", home.trim_end_matches('/'), crate::server_home::name_in(ctx, &home, uid));
        hook_path = format!("{cells}/{sid}.sock");
        let mut keys = vec![socket_key(ctx, &cells, &format!("{sid}.sock"), agent, Some(uid)).map_err(|e| format!("the hook socket: {e}"))?];
        for p in paths {
            let (dir, name) = p.rsplit_once('/').ok_or("a socket path")?;
            keys.push(socket_key(ctx, if dir.is_empty() { "/" } else { dir }, name, agent, None).map_err(|e| format!("a listed socket: {e}"))?);
        }
        Ok(keys)
    })();
    let session = format!("{}:{sid}", ws.as_str());
    if !s.sessions.contains_key(&session) && s.sessions.len() >= ALLOW_SESSIONS_MAX {
        let off = Off::new(Reason::MapFull, format!("{ALLOW_SESSIONS_MAX} sessions have listed sockets"));
        unload_as_off(ctx, &mut s, Some(&off));
        write_state(ctx, &s)?;
        return Ok(answer(ctx, &s, json!({ "allow": format!("off: {}", Reason::MapFull.text()) })));
    }
    let keys = match res {
        Ok(k) => k,
        Err(why) => {
            unload_as_off(ctx, &mut s, Some(&Off::new(Reason::AllowFailed, why)));
            write_state(ctx, &s)?;
            return Ok(answer(ctx, &s, json!({ "allow": format!("off: {}", Reason::AllowFailed.text()) })));
        }
    };
    let old: Vec<[u8; 16]> = s.sessions.get(&session).map(|v| v.iter().filter_map(|h| unhex16(h)).collect()).unwrap_or_default();
    let remove: Vec<[u8; 16]> = old.iter().filter(|k| !keys.contains(k)).copied().collect();
    if let Err(why) = ctx.badge.set_allow(ctx, &remove, &keys) {
        let off = Off::new(if why.contains("full") { Reason::MapFull } else { Reason::AllowFailed }, why);
        unload_as_off(ctx, &mut s, Some(&off));
        write_state(ctx, &s)?;
        return Ok(answer(ctx, &s, json!({ "allow": format!("off: {}", off.reason.text()) })));
    }
    s.sessions.insert(session.clone(), keys.iter().map(|k| hex(k)).collect());
    s.session_hooks.insert(session, hook_path);
    write_state(ctx, &s)?;
    Ok(answer(ctx, &s, json!({ "allow": "listed", "replaced": remove.len() })))
}

/// What an enrolment answered: `"added"` or `"off: <reason>"`, and with a
/// session id, whether its hook socket was listed for the agent (`None`
/// when not asked or not enrolled).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Enrolled {
    pub badge: String,
    pub hook: Option<bool>,
}

impl Enrolled {
    fn off(why: impl Into<String>) -> Self {
        Enrolled { badge: why.into(), hook: None }
    }
    /// Into the scope verb's answer: `badge`, and `hook` (`listed` or
    /// `missing`) when checked.
    pub fn put(&self, out: &mut J) {
        out["badge"] = self.badge.clone().into();
        if let Some(h) = self.hook {
            out["hook"] = (if h { "listed" } else { "missing" }).into();
        }
    }
}

/// Whose hook socket a session id names: the daemon's user and uid.
pub struct HookOwner<'a> {
    pub user: &'a str,
    pub uid: u32,
}

/// Protocol 26: the session's hook socket (`<cells>/<sid>.sock`) is listed
/// for `agent` at its current inode (the session's own connect would go
/// ahead). Counted in the state either way; never refuses.
fn hook_check(ctx: &Ctx, s: &mut State, ws: &AgentWs, sid: &str, owner: &HookOwner, agent: u32) -> bool {
    let listed = (|| {
        let home = ctx.badge.home_of(owner.user)?;
        let cells = format!("{}/{}/run/cells", home.trim_end_matches('/'), crate::server_home::name_in(ctx, &home, owner.uid));
        let key = socket_key(ctx, &cells, &format!("{sid}.sock"), agent, Some(owner.uid)).ok()?;
        let keys = s.sessions.get(&format!("{}:{sid}", ws.as_str()))?;
        Some(keys.iter().any(|h| unhex16(h) == Some(key)))
    })()
    .unwrap_or(false);
    if listed {
        s.hook_checks_passed += 1;
    } else {
        s.hook_checks_missing += 1;
    }
    listed
}

/// `agents scope … fenced devices badge [sid=]`: enrol the scope, after
/// the device rule is attached. Never an error for the scope: the answer
/// is `"added"` or `"off: <reason>"`.
#[allow(clippy::too_many_arguments)]
pub fn enrol(
    ctx: &Ctx,
    ws: &AgentWs,
    id: &ScopeId,
    pid: u32,
    start: u64,
    held: &dyn ProcHandle,
    start_now: &dyn Fn() -> Option<u64>,
    cgroup: &Dir,
    sid: Option<&str>,
    owner: &HookOwner,
) -> Enrolled {
    let mut s = read_state(ctx);
    reconcile(ctx, &mut s);
    let off = |why: &str| Enrolled::off(format!("off: {why}"));
    if !s.on {
        return off("the kernel checks are off");
    }
    if let Err(r) = marker(ctx) {
        return off(r.text());
    }
    let Some(l) = s.loaded.clone() else {
        return off(s.reason.as_deref().and_then(Reason::from_key).map_or("not loaded", |r| r.text()));
    };
    let fail = |s: &mut State, o: Off| -> Enrolled {
        let text = o.reason.text();
        unload_as_off(ctx, s, Some(&o));
        let _ = write_state(ctx, s);
        Enrolled::off(format!("off: {text}"))
    };
    match ctx.badge.health(ctx) {
        Ok(h) => {
            if let Some(o) = fault(&l, &h) {
                return fail(&mut s, o);
            }
        }
        Err(o) => return fail(&mut s, o),
    }
    // The session-start rows: the socket hooks still judge the calling
    // task on this kernel, as loaded. Any row not as wanted: off.
    if let Err(o) = ctx.badge.session_check(ctx) {
        return fail(&mut s, o);
    }
    // Stat first, then open, then compare (no open of anything but a host pty).
    let Some(st) = ctx.badge.fd0(ctx, pid) else { return off("no terminal") };
    let (major, minor) = crate::agents_scope::dev_numbers(st.rdev);
    let host = ctx.badge.host_pts_dev(ctx);
    if !st.is_char || major != 136 || host != Some(st.dev) {
        return off("no terminal");
    }
    let tty = match ctx.badge.open_fd0(ctx, pid) {
        Ok(t) => t,
        Err(_) => return off("no terminal"),
    };
    let now_st = tty.fstat();
    if now_st.rdev != st.rdev || now_st.ino != st.ino || now_st.dev != st.dev || !now_st.is_char {
        return off("terminal changed");
    }
    if !held.alive() || start_now() != Some(start) {
        return off("the process changed");
    }
    let Ok(scope_st) = cgroup.stat_self() else { return off("the scope's cgroup can't be read") };
    let scope = scope_st.st_ino as u64;
    let agent = agent_of(&mut s, ws.as_str());
    if let Err(why) = ctx.badge.enrol(ctx, cgroup, scope, agent, 0, Some(minor)) {
        ctx.badge.unenrol(ctx, scope, Some(minor));
        let r = if why.contains("full") { Reason::MapFull } else { Reason::AttachFailed };
        return fail(&mut s, Off::new(r, why));
    }
    drop(tty);
    // The session's own terminal, opened by name from inside its scope:
    // the tag landed and the device rules allow it. Failing: off.
    if let Err(o) = ctx.badge.own_terminal_check(ctx, cgroup, minor) {
        ctx.badge.unenrol(ctx, scope, Some(minor));
        return fail(&mut s, o);
    }
    s.session_checks_passed += 1;
    s.scopes.insert(format!("{}:{}", ws.as_str(), id.as_str()), (scope, minor));
    // The same session id come back fenced (a missed release): its mark
    // goes and its listed sockets move back to the enforcing id, or its
    // own hook calls would be refused. The mark goes even if the move
    // fails: the next `allow` then lists it under the enforcing id.
    if let Some(sid) = sid {
        let session = format!("{}:{sid}", ws.as_str());
        if s.record_sessions.remove(&session) {
            move_session_keys(ctx, &mut s, &session, agent);
        }
    }
    let hook = sid.map(|sid| hook_check(ctx, &mut s, ws, sid, owner, agent));
    if write_state(ctx, &s).is_err() {
        // The program is on the scope now; without a record of it nothing
        // would take it off. Unload everything (the device rule decides).
        return fail(&mut s, Off::new(Reason::Unloaded, "the helper's state can't be written"));
    }
    Enrolled { badge: "added".into(), hook }
}

/// `agents scope … open record [sid=]` (protocol 26): enrol the open scope
/// in record mode. Never an error for the scope, and never an unload for a
/// failure of this scope's own (a health fault found here unloads, as the
/// next `check` would). Answers `"added"` or `"off: <reason>"`.
#[allow(clippy::too_many_arguments)]
pub fn enrol_record(
    ctx: &Ctx,
    ws: &AgentWs,
    id: &ScopeId,
    pid: u32,
    start: u64,
    held: &dyn ProcHandle,
    start_now: &dyn Fn() -> Option<u64>,
    cgroup: &Dir,
    sid: Option<&str>,
    owner: &HookOwner,
) -> Enrolled {
    let mut s = read_state(ctx);
    reconcile(ctx, &mut s);
    let off = |why: &str| Enrolled::off(format!("off: {why}"));
    if s.owner_record_off {
        return off("the owner turned record mode off");
    }
    if !s.on {
        return off("the kernel checks are off");
    }
    if let Err(r) = marker(ctx) {
        return off(r.text());
    }
    let Some(l) = s.loaded.clone() else {
        return off(s.reason.as_deref().and_then(Reason::from_key).map_or("not loaded", |r| r.text()));
    };
    // Programs and maps an earlier helper loaded (a self-update swaps the
    // file, not the load): their `SCOPE_AGENT` values are 4 bytes, so the
    // record flag would be dropped without an error and the open scope
    // enforced. Off for this scope only; no unload (fenced sessions keep
    // their checks), and the next load brings this build's programs.
    if l.objects != this_build_objects() {
        return off(LOADED_BY_EARLIER_HELPER);
    }
    let fault_found = match ctx.badge.health(ctx) {
        Ok(h) => fault(&l, &h),
        Err(o) => Some(o),
    };
    if let Some(o) = fault_found {
        let text = o.reason.text();
        unload_as_off(ctx, &mut s, Some(&o));
        let _ = write_state(ctx, &s);
        return off(text);
    }
    // The session's own terminal when it has one on the host's devpts
    // (stat first, then open, then compare; never an open of anything
    // else). A job or a service has none: enrolled without a tag.
    let mut pty = None;
    if let Some(st) = ctx.badge.fd0(ctx, pid) {
        let (major, minor) = crate::agents_scope::dev_numbers(st.rdev);
        if st.is_char && major == 136 && ctx.badge.host_pts_dev(ctx) == Some(st.dev) {
            if let Ok(tty) = ctx.badge.open_fd0(ctx, pid) {
                let now_st = tty.fstat();
                if now_st.rdev == st.rdev && now_st.ino == st.ino && now_st.dev == st.dev && now_st.is_char {
                    pty = Some(minor);
                }
            }
        }
    }
    if !held.alive() || start_now() != Some(start) {
        return off("the process changed");
    }
    let Ok(scope_st) = cgroup.stat_self() else { return off("the scope's cgroup can't be read") };
    let scope = scope_st.st_ino as u64;
    let agent = record_agent_of(&mut s, ws.as_str());
    let flags = badge::progs::FLAG_RECORD as u32;
    if let Err(why) = ctx.badge.enrol(ctx, cgroup, scope, agent, flags, pty) {
        // Detach before the entry goes (an entry-less k2b_dev refuses).
        let detached = ctx.badge.detach_dev(ctx, cgroup);
        if detached.is_ok() {
            ctx.badge.unenrol(ctx, scope, pty);
        }
        ctx.audit.line(&json!({ "ns": "agents", "verb": "agents scope", "event": "record_enrol_failed", "detail": why, "detached": detached.is_ok() }).to_string());
        return off(if why.contains("full") { Reason::MapFull.text() } else { Reason::AttachFailed.text() });
    }
    s.record_scopes.insert(format!("{}:{}", ws.as_str(), id.as_str()), scope);
    // The session's listed sockets move to the record id (listed under the
    // enforcing one before the mode was known); later `allow`s for it list
    // under the record id. The mark is set whatever the move did: after a
    // failed move the hook check says missing (the session's own calls only
    // count) and the next `allow` lists it under the record id, never the
    // enforcing one.
    if let Some(sid) = sid {
        let session = format!("{}:{sid}", ws.as_str());
        s.record_sessions.insert(session.clone());
        move_session_keys(ctx, &mut s, &session, agent);
    }
    let hook = sid.map(|sid| hook_check(ctx, &mut s, ws, sid, owner, agent));
    if write_state(ctx, &s).is_err() {
        // No record of it, so nothing would take it off later: take it off
        // now, the program before the entry.
        if ctx.badge.detach_dev(ctx, cgroup).is_ok() {
            ctx.badge.unenrol(ctx, scope, pty);
        }
        return off("the helper's state can't be written");
    }
    Enrolled { badge: "added".into(), hook }
}

/// `agents stop` / `agents empty`: drop the scope's entry. Best effort.
///
/// A record entry (an open scope) goes only once its `k2b_dev` is off the
/// scope (an entry-less `k2b_dev` refuses): the scope's cgroup gone, or the
/// program detached from it. A detach that fails keeps the entry (the next
/// `check` drops it once the scope is gone). So `agents empty` naming an open
/// scope (it looks under the fenced slice only and answers gone) never
/// leaves a live open scope with a refusing program.
pub fn forget_scope(ctx: &Ctx, ws: &AgentWs, id: &ScopeId) {
    let mut s = read_state(ctx);
    let key = format!("{}:{}", ws.as_str(), id.as_str());
    if let Some((scope, _)) = s.scopes.remove(&key) {
        if s.loaded.is_some() {
            ctx.badge.unenrol(ctx, scope, None);
        }
        let _ = write_state(ctx, &s);
        return;
    }
    let Some(scope) = s.record_scopes.get(&key).copied() else { return };
    if s.loaded.is_some() {
        let abs = format!("{}{}", crate::agents::CGROUP_FS, scope_cgroup(Kind::Open, ws, id));
        let off_scope = match ctx.dir(&abs) {
            Ok(d) => ctx.badge.detach_dev(ctx, &d).is_ok(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        if !off_scope {
            return;
        }
        ctx.badge.unenrol(ctx, scope, None);
    }
    s.record_scopes.remove(&key);
    let _ = write_state(ctx, &s);
}

/// The scope's cgroup path (for callers that have only the names).
pub fn scope_path(ws: &AgentWs, id: &ScopeId) -> String {
    scope_cgroup(Kind::Fenced, ws, id)
}

/// `k2-root-helper badge-unload`: from real uid 0 only (the process below
/// any `sudo` must itself be root's, so the daemon's sudo rule can't run
/// it). It unloads and writes off; it has no load path.
pub fn root_unload(ctx: &Ctx) -> crate::Outcome {
    let who = crate::caller::identify(ctx, false);
    if ctx.euid != 0 || who.uid != Some(ctx.root_uid) {
        return crate::Outcome { code: k2_root_proto::verbs::exit::STATE, stdout: Vec::new(), stderr: "badge-unload: run it from a root shell".into() };
    }
    // The same lock as the agents verbs, so a load can't run alongside;
    // busy past its wait, the unload goes ahead anyway (and says so).
    let lock = crate::take_lock(ctx, "agents");
    let mut s = read_state(ctx);
    let u = unload_as_off(ctx, &mut s, None);
    s.on = false;
    // A root shell's off is the owner's off: the daemon's default never
    // turns the checks back on (only the owner's on does).
    s.owner_off = true;
    s.reason = None;
    let written = write_state(ctx, &s);
    let j = json!({ "ok": written.is_ok(), "lock": if lock.is_ok() { "held" } else { "busy" }, "detached": u.detached, "unknownCopies": u.unknown, "outsideCopies": u.outside, "copies": u.copies, "left": u.left, "errors": u.errors });
    crate::Outcome { code: if written.is_ok() { 0 } else { k2_root_proto::verbs::exit::IO }, stdout: format!("{j}\n").into_bytes(), stderr: String::new() }
}

/// `k2-root-helper agents-record-off` (protocol 26): from real uid 0 only
/// (as [`root_unload`]). Records the owner's off for the record default,
/// then takes every scope in the open slice out of the checks: `k2b_dev`
/// detached from each (whatever the record says), then every record entry
/// dropped. Enforcing scopes, the programs and the owner's on for the
/// checks are left as they are. It has no load or enrol path.
pub fn root_record_off(ctx: &Ctx) -> crate::Outcome {
    let who = crate::caller::identify(ctx, false);
    if ctx.euid != 0 || who.uid != Some(ctx.root_uid) {
        return crate::Outcome { code: k2_root_proto::verbs::exit::STATE, stdout: Vec::new(), stderr: "agents-record-off: run it from a root shell".into() };
    }
    let lock = crate::take_lock(ctx, "agents");
    let (written, mut j) = record_off_now(ctx);
    j["lock"] = (if lock.is_ok() { "held" } else { "busy" }).into();
    let clean = j["errors"].as_array().is_some_and(Vec::is_empty);
    let code = if !written { k2_root_proto::verbs::exit::IO } else if clean { 0 } else { k2_root_proto::verbs::exit::STATE };
    crate::Outcome { code, stdout: format!("{j}\n").into_bytes(), stderr: String::new() }
}

/// [`root_record_off`]'s work, after its root check and under its lock (the
/// root rows call it directly): `(state written, the answer)`.
pub fn record_off_now(ctx: &Ctx) -> (bool, J) {
    let mut s = read_state(ctx);
    s.owner_record_off = true;
    let mut detached = 0u64;
    let mut errors: Vec<String> = Vec::new();
    let pinned = ctx.badge.pinned(ctx);
    let slice = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Open));
    let mut all_detached = true;
    if pinned {
        match ctx.dir(&slice) {
            Ok(d) => {
                for name in d.entries().unwrap_or_default() {
                    // Folders only (opened without following a link); the
                    // slice's own files fail to open as one and are skipped.
                    let Ok(sub) = d.sub(&name) else { continue };
                    match ctx.badge.detach_dev(ctx, &sub) {
                        Ok(n) => detached += n,
                        Err(e) => {
                            all_detached = false;
                            errors.push(format!("{}: {e}", name.to_string_lossy()));
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                all_detached = false;
                errors.push(format!("the open slice: {e}"));
            }
        }
    }
    // The entries go only once their programs are off (an entry-less
    // k2b_dev refuses); one that couldn't be detached keeps its entry.
    let mut dropped = 0u64;
    if all_detached {
        for (_, scope) in std::mem::take(&mut s.record_scopes) {
            if pinned {
                ctx.badge.unenrol(ctx, scope, None);
            }
            dropped += 1;
        }
    }
    let written = write_state(ctx, &s);
    let line = json!({ "ns": "agents", "verb": "agents-record-off", "event": "agents_record_off", "detached": detached, "dropped": dropped, "errors": errors.len() });
    ctx.audit.line(&line.to_string());
    let st = status_of(ctx, &s);
    let j = json!({
        "ok": written.is_ok() && errors.is_empty(),
        "ownerRecordOff": st.owner_record_off,
        "recordEnrolled": st.record_enrolled,
        "detached": detached,
        "dropped": dropped,
        "errors": errors,
    });
    (written.is_ok(), j)
}

/// `helper self-rollback`: unload before the previous helper takes over
/// (it may be one without the checks). Never stops the rollback: the
/// answer says what happened, and the audit line has the details.
pub fn unload_for_rollback(ctx: &Ctx) -> &'static str {
    let mut s = read_state(ctx);
    if s.loaded.is_none() && !ctx.badge.pinned(ctx) {
        return "none";
    }
    let u = unload_as_off(ctx, &mut s, Some(&Off::new(Reason::Unloaded, "helper rollback")));
    let written = write_state(ctx, &s).is_ok();
    if u.errors.is_empty() && u.left == 0 && written {
        "unloaded"
    } else {
        "unloaded_with_errors"
    }
}

/// For `helper version`: nothing about the state, only that the verbs exist.
pub fn announces() -> bool {
    true
}

/// A fake for tests and non-Linux builds: nothing is ever available.
pub struct NoBadge;

impl Badge for NoBadge {
    fn preflight(&self, _: &Ctx) -> Result<Plan, Off> {
        Err(Off::new(Reason::NoTrampolines, "Linux only"))
    }
    fn load(&self, _: &Ctx, _: &Plan) -> Result<Loaded, Off> {
        Err(Off::new(Reason::NoTrampolines, "Linux only"))
    }
    fn unload(&self, _: &Ctx, _: &[String]) -> Unloaded {
        Unloaded::default()
    }
    fn pinned(&self, _: &Ctx) -> bool {
        false
    }
    fn health(&self, _: &Ctx) -> Result<Health, Off> {
        Err(Off::new(Reason::TaggerFault, "Linux only"))
    }
    fn fd0(&self, _: &Ctx, _: u32) -> Option<Fd0> {
        None
    }
    fn host_pts_dev(&self, _: &Ctx) -> Option<u64> {
        None
    }
    fn open_fd0(&self, _: &Ctx, _: u32) -> Result<Box<dyn HeldTty>, String> {
        Err("Linux only".into())
    }
    fn enrol(&self, _: &Ctx, _: &Dir, _: u64, _: u32, _: u32, _: Option<u32>) -> Result<(), String> {
        Err("Linux only".into())
    }
    fn detach_dev(&self, _: &Ctx, _: &Dir) -> Result<u64, String> {
        Ok(0)
    }
    fn unenrol(&self, _: &Ctx, _: u64, _: Option<u32>) {}
    fn set_allow(&self, _: &Ctx, _: &[[u8; 16]], _: &[[u8; 16]]) -> Result<(), String> {
        Err("Linux only".into())
    }
    fn home_of(&self, _: &str) -> Option<String> {
        None
    }
    fn fs_magic(&self, _: &Dir) -> Option<i64> {
        None
    }
    fn session_check(&self, _: &Ctx) -> Result<(), Off> {
        Err(Off::new(Reason::SessionCheckFailed, "Linux only"))
    }
    fn own_terminal_check(&self, _: &Ctx, _: &Dir, _: u32) -> Result<(), Off> {
        Err(Off::new(Reason::SessionCheckFailed, "Linux only"))
    }
}
