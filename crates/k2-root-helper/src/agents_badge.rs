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
//! Every badge verb first reconciles: the state off with pins present means
//! clean up.

use std::collections::BTreeMap;
use std::ffi::OsStr;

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
}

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
    /// `SCOPE_AGENT[scope] = agent`, `NUM_TAGS[pty] = agent`, `k2b_dev`
    /// attached to the scope's cgroup.
    fn enrol(&self, ctx: &Ctx, cgroup: &Dir, scope: u64, agent: u32, pty: u32) -> Result<(), String>;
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
        ..Status::default()
    };
    if let (Some(l), true, Ok(h)) = (&s.loaded, loaded, ctx.badge.health(ctx)) {
        st.past_end = h.counters.0.saturating_sub(l.baseline.0);
        st.disagreements = h.counters.1.saturating_sub(l.baseline.1);
        st.inbound = h.counters.2.saturating_sub(l.baseline.2);
        st.recursion_misses = h.misses.values().sum::<u64>().saturating_sub(l.misses.values().sum::<u64>());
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
    }
}

/// A session ended: drop what `allow` listed for it. Never refused for the
/// checks' state; a removal the map refuses keeps the record (the next
/// `check` drops it once its hook socket is gone).
fn release(ctx: &Ctx, mut s: State, ws: &AgentWs, sid: &str) -> HResult<J> {
    let session = format!("{}:{sid}", ws.as_str());
    let Some(hex_keys) = s.sessions.get(&session).cloned() else {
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
        Ok(l) => {
            if !s.dev_tags.contains(&l.dev_tag) {
                s.dev_tags.push(l.dev_tag.clone());
            }
            s.loaded = Some(l);
            s.agents.clear();
            s.next_agent = badge::progs::FIRST_AGENT_ID;
            s.sessions.clear();
            s.scopes.clear();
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

/// The cgroup ids (inode numbers) of the scopes under the fenced slice
/// now; `None` when the listing isn't whole (anything but a missing slice,
/// an entry that is a file, or a scope that went away meanwhile).
fn live_scope_ids(ctx: &Ctx) -> Option<std::collections::BTreeSet<u64>> {
    let mut out = std::collections::BTreeSet::new();
    let slice = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced));
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENOTDIR);
    let d = match ctx.dir(&slice) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(out),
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
            n += 1;
        }
    }
    n
}

fn agent_of(s: &mut State, ws: &str) -> u32 {
    if let Some(a) = s.agents.get(ws) {
        return *a;
    }
    let a = s.next_agent.max(badge::progs::FIRST_AGENT_ID);
    s.next_agent = a + 1;
    s.agents.insert(ws.to_string(), a);
    a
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
        let agent = agent_of(&mut s, ws.as_str());
        let cells = format!("{}/.k2/run/cells", home.trim_end_matches('/'));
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

/// `agents scope … fenced devices badge`: enrol the scope, after the
/// device rule is attached. Never an error for the scope: the answer is
/// `"added"` or `"off: <reason>"`.
#[allow(clippy::too_many_arguments)]
pub fn enrol(ctx: &Ctx, ws: &AgentWs, id: &ScopeId, pid: u32, start: u64, held: &dyn ProcHandle, start_now: &dyn Fn() -> Option<u64>, cgroup: &Dir) -> String {
    let mut s = read_state(ctx);
    reconcile(ctx, &mut s);
    let off = |why: &str| format!("off: {why}");
    if !s.on {
        return off("the kernel checks are off");
    }
    if let Err(r) = marker(ctx) {
        return off(r.text());
    }
    let Some(l) = s.loaded.clone() else {
        return off(s.reason.as_deref().and_then(Reason::from_key).map_or("not loaded", |r| r.text()));
    };
    let fail = |s: &mut State, o: Off| -> String {
        let text = o.reason.text();
        unload_as_off(ctx, s, Some(&o));
        let _ = write_state(ctx, s);
        format!("off: {text}")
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
    if let Err(why) = ctx.badge.enrol(ctx, cgroup, scope, agent, minor) {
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
    if write_state(ctx, &s).is_err() {
        // The program is on the scope now; without a record of it nothing
        // would take it off. Unload everything (the device rule decides).
        return fail(&mut s, Off::new(Reason::Unloaded, "the helper's state can't be written"));
    }
    "added".into()
}

/// `agents stop` / `agents empty`: drop the scope's entry. Best effort.
pub fn forget_scope(ctx: &Ctx, ws: &AgentWs, id: &ScopeId) {
    let mut s = read_state(ctx);
    if let Some((scope, _)) = s.scopes.remove(&format!("{}:{}", ws.as_str(), id.as_str())) {
        if s.loaded.is_some() {
            ctx.badge.unenrol(ctx, scope, None);
        }
        let _ = write_state(ctx, &s);
    }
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
    fn enrol(&self, _: &Ctx, _: &Dir, _: u64, _: u32, _: u32) -> Result<(), String> {
        Err("Linux only".into())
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
