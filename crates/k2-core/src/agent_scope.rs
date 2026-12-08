//! Agent Isolation M2, B4 (protocol 19, `namespaces.agentscope`): each
//! agent session, job run and published service in its own root-owned
//! systemd scope, `k2-agent-<ws>:<id>.scope`, under `k2agents.slice/
//! k2agents-<open|fenced>.slice/`, made by the root helper with
//! `StartTransientUnit` (`k2_root_proto::agent_scope`). The scopes are
//! outside the daemon's unit, so no process of the K2 user can write a pid
//! into one (the common ancestor is the root cgroup), and the slice of a
//! fenced session is fixed at its birth.
//!
//! This module is the daemon side: whether the helper places scopes on this
//! box ([`scope_placement`]), the plan one session gets ([`ScopePlan`]),
//! the classifier for a peer's cgroup ([`classify_scope`]), and the calls
//! ([`place`], [`stop`], [`stop_for_pid`]). With no scope placer the M1b
//! layout (`<unit>/agents/a-<ws>`) applies as before.

use std::sync::{Arc, Mutex, MutexGuard};

// The names, the same as `k2_root_proto::agent_scope` (k2-core doesn't
// depend on it at run time; the tests below check every one against it).
pub const TOP_SLICE: &str = "k2agents.slice";
const SCOPE_PREFIX: &str = "k2-agent-";
const SCOPE_SUFFIX: &str = ".scope";
const MEM_MB: (u32, u32) = (16, 1_048_576);
const CPU_PCT: (u32, u32) = (1, 25_600);

/// Which agent slice a scope is born in (fixed for its life).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Open,
    Fenced,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Open => "open",
            Kind::Fenced => "fenced",
        }
    }
    pub fn slice(self) -> &'static str {
        match self {
            Kind::Open => "k2agents-open.slice",
            Kind::Fenced => "k2agents-fenced.slice",
        }
    }
}

fn ws_ok(s: &str) -> bool {
    crate::agent_cgroup::valid_ws(s)
}

fn id_ok(s: &str) -> bool {
    (16..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `k2-agent-<ws>:<id>.scope`, or `None` when either can't name one.
fn scope_name(ws: &str, id: &str) -> Option<String> {
    (ws_ok(ws) && id_ok(id)).then(|| format!("{SCOPE_PREFIX}{ws}:{id}{SCOPE_SUFFIX}"))
}

/// The classifier on a unit name: exactly `k2-agent-<ws>:<id>.scope`.
fn parse_scope_name(name: &str) -> Option<(&str, &str)> {
    let mid = name.strip_prefix(SCOPE_PREFIX)?.strip_suffix(SCOPE_SUFFIX)?;
    let (ws, id) = mid.split_once(':')?;
    (ws_ok(ws) && id_ok(id)).then_some((ws, id))
}

/// What one isolated process gets in scope mode: a fresh scope id, its
/// slice (fenced or open, fixed at birth), and a dev server's caps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopePlan {
    /// Lowercase hex, 16 characters, new for every spawn.
    pub id: String,
    pub fenced: bool,
    /// A dev server's caps, as bounded integers (the helper maps them to
    /// `MemoryMax` and `CPUQuotaPerSecUSec`; never a property string).
    pub mem_mb: Option<u32>,
    pub cpu_pct: Option<u32>,
    /// A fenced terminal session in the device mode: root puts the
    /// terminal device program on its scope (protocol 22, `devices`).
    /// Never for jobs, services or the shared mode.
    pub devices: bool,
    /// The kernel checks (the walls plan's 3-way badge): `Enforce`
    /// (protocol 23, `devices badge`, a fenced terminal session only) or
    /// `Record` (protocol 26, `record`, an open scope only: counted, never
    /// refused). Root enrols the scope where the checks are loaded; never
    /// refuses the scope ([`crate::agent_kernel_checks`]). A mode the
    /// scope's kind can't take is never sent.
    pub badge: BadgeMode,
    /// The session id (protocol 26, `sid=`): root checks the session's hook
    /// socket is listed when it enrols the scope. Sent only with a badge
    /// mode and only when it is a session id the helper takes.
    pub sid: Option<String>,
}

/// The walls plan's 3-way badge, the helper's own type.
pub use k2_root_proto::agent_scope::BadgeMode;

impl ScopePlan {
    pub fn new(fenced: bool) -> Result<Self, String> {
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).map_err(|e| format!("no random scope id: {e}"))?;
        Ok(ScopePlan { id: b.iter().map(|x| format!("{x:02x}")).collect(), fenced, mem_mb: None, cpu_pct: None, devices: false, badge: BadgeMode::Off, sid: None })
    }
    pub fn kind(&self) -> Kind {
        if self.fenced {
            Kind::Fenced
        } else {
            Kind::Open
        }
    }
    /// A dev server's caps (`publish_dev`: MB and CPUs), clamped into the
    /// helper's bounds. A CPU count that isn't a finite number is refused.
    pub fn with_caps(mut self, mem_mb: i64, cpus: f64) -> Result<Self, String> {
        let (mlo, mhi) = MEM_MB;
        let (clo, chi) = CPU_PCT;
        let pct = (cpus * 100.0).round();
        if !pct.is_finite() {
            return Err(format!("a dev server's CPU cap of {cpus} isn't a number of CPUs"));
        }
        self.mem_mb = Some(mem_mb.clamp(mlo as i64, mhi as i64) as u32);
        self.cpu_pct = Some((pct as i64).clamp(clo as i64, chi as i64) as u32);
        Ok(self)
    }
    /// `k2-agent-<ws>:<id>.scope`.
    pub fn unit(&self, ws: &str) -> Option<String> {
        scope_name(ws, &self.id)
    }
    /// `/k2agents.slice/k2agents-<kind>.slice/k2-agent-<ws>:<id>.scope`.
    pub fn cgroup(&self, ws: &str) -> Option<String> {
        Some(format!("/{TOP_SLICE}/{}/{}", self.kind().slice(), self.unit(ws)?))
    }
    /// The helper's argv for this plan.
    pub fn argv(&self, ws: &str, pid: u32, start: u64) -> Vec<String> {
        let mut v = vec!["agents".into(), "scope".into(), ws.into(), self.id.clone(), pid.to_string(), start.to_string(), self.kind().as_str().into()];
        if let Some(m) = self.mem_mb {
            v.push(format!("mem={m}"));
        }
        if let Some(c) = self.cpu_pct {
            v.push(format!("cpu={c}"));
        }
        if self.devices && self.fenced {
            v.push("devices".into());
            if self.badge == BadgeMode::Enforce {
                v.push("badge".into());
            }
        }
        let record = self.badge == BadgeMode::Record && !self.fenced;
        if record {
            v.push("record".into());
        }
        let enrolling = record || (self.badge == BadgeMode::Enforce && self.devices && self.fenced);
        if let Some(sid) = self.sid.as_deref().filter(|s| enrolling && k2_root_proto::agent_badge::session_ok(s)) {
            v.push(format!("{}{sid}", k2_root_proto::agent_scope::SID_PREFIX));
        }
        v
    }
}

/// A peer's cgroup path that is an agent scope (or below one): its
/// workspace, scope id, kind, and the scope's own cgroup. `None` for any
/// other path: the classifier never matches on a prefix.
pub fn classify_scope(path: &str) -> Option<(String, String, Kind, String)> {
    let mut parts = path.trim_end_matches('/').strip_prefix('/')?.split('/');
    if parts.next()? != TOP_SLICE {
        return None;
    }
    let slice = parts.next()?;
    let kind = [Kind::Open, Kind::Fenced].into_iter().find(|k| k.slice() == slice)?;
    let unit = parts.next()?;
    let (ws, id) = parse_scope_name(unit)?;
    Some((ws.to_string(), id.to_string(), kind, format!("/{TOP_SLICE}/{slice}/{unit}")))
}

/// Calls the root helper (`agents …`, daemon class) and returns its JSON.
pub type Caller = Box<dyn Fn(&[String]) -> Result<serde_json::Value, String> + Send + Sync>;

type Shared = Arc<dyn Fn(&[String]) -> Result<serde_json::Value, String> + Send + Sync>;

/// Who calls the helper: `placer` while scopes are placed for new sessions
/// (cleared by the owner's `k2 agent isolation layout off`), `kept` for
/// stopping the scopes still live after that (a service's `publish stop`).
struct Slot {
    placer: Mutex<Option<Shared>>,
    kept: Mutex<Option<Shared>>,
}

fn locked(m: &Mutex<Option<Shared>>) -> MutexGuard<'_, Option<Shared>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Slot {
    const fn new() -> Self {
        Slot { placer: Mutex::new(None), kept: Mutex::new(None) }
    }
    fn set(&self, c: Caller) {
        let c: Shared = Arc::from(c);
        *locked(&self.kept) = Some(c.clone());
        *locked(&self.placer) = Some(c);
    }
    fn clear(&self) -> bool {
        locked(&self.placer).take().is_some()
    }
    fn placing(&self) -> bool {
        locked(&self.placer).is_some()
    }
    fn placer(&self) -> Option<Shared> {
        locked(&self.placer).clone()
    }
    fn stopper(&self) -> Option<Shared> {
        locked(&self.kept).clone()
    }
}

static CALLER: Slot = Slot::new();

/// Boot, or the owner's `k2 agent isolation layout on`: the root helper
/// places agent scopes on this box (protocol 19, `namespaces.agentscope`,
/// and `agents layout` ready).
pub fn set_caller(c: Caller) {
    CALLER.set(c);
}

/// The owner's `k2 agent isolation layout off`: no new session gets a
/// scope from now on. Scopes still live keep running and can still be
/// stopped ([`stop`]). `true` when scopes were being placed.
pub fn clear_caller() -> bool {
    CALLER.clear()
}

/// The helper places every isolated process in its own scope here.
pub fn scope_placement() -> bool {
    CALLER.placing()
}

// ── the owner's choice (`k2 agent isolation layout on|off`) ─────────────

/// Whether the owner turned scopes on for this server. Kept in its own
/// file (`~/.k2/agent-isolation-layout.json`), written only by the daemon's
/// layout route after the owner's own check, never by the generic settings
/// route (`/cli/settings/update` can't reach it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerChoice {
    /// Never turned on: the default.
    NotSet,
    On,
    Off,
}

impl OwnerChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            OwnerChoice::NotSet => "not set",
            OwnerChoice::On => "on",
            OwnerChoice::Off => "off",
        }
    }
}

/// The file's name under `~/.k2`.
pub const CHOICE_FILE: &str = "agent-isolation-layout.json";

fn choice_path() -> std::path::PathBuf {
    crate::paths::k2_home().join(CHOICE_FILE)
}

/// Pure: the file's text → the choice. Anything but `{"layout":"scopes"}`
/// or `{"layout":"off"}` is [`OwnerChoice::NotSet`] (never "on" by doubt).
pub fn choice_from(text: &str) -> OwnerChoice {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    match v["layout"].as_str() {
        Some("scopes") => OwnerChoice::On,
        Some("off") => OwnerChoice::Off,
        _ => OwnerChoice::NotSet,
    }
}

/// The owner's choice on this server ([`OwnerChoice::NotSet`] with no file).
pub fn owner_choice() -> OwnerChoice {
    let path = choice_path();
    match std::fs::read_to_string(&path) {
        Ok(t) => {
            let c = choice_from(&t);
            if c == OwnerChoice::NotSet {
                crate::log_debug!("[agents] WARN {} says neither scopes nor off; read as not set", path.display());
            }
            c
        }
        Err(_) => OwnerChoice::NotSet,
    }
}

/// Record the owner's choice (`by`: who, kept in the file), through a
/// temporary file and a rename, mode 0600.
pub fn set_owner_choice(on: bool, by: &str) -> Result<(), String> {
    let path = choice_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let text = serde_json::json!({ "layout": if on { "scopes" } else { "off" }, "by": by, "at": at }).to_string();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))
}

/// What `/boot-status` and the doctor say about scopes on this box (R4):
/// why scope placement is off, the P1 answer, and the agents whose
/// sessions are still in the old layout (not adopted: they keep running
/// where they are and are placed in a scope at their next start).
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoxState {
    /// `None` while scope placement is on.
    pub why_off: Option<String>,
    /// `agents layout`'s P1 answer (`refused`, `ALLOWED`, `unknown`).
    pub p1: Option<String>,
    /// Workspace ids with sessions in the old layout, and why each wasn't
    /// adopted.
    pub old_layout: Vec<(String, String)>,
    /// `kernel.pid_max` (`agents layout`): the doctor warns at the old 32768.
    pub pid_max: Option<u64>,
}

static BOX_STATE: std::sync::Mutex<Option<BoxState>> = std::sync::Mutex::new(None);

/// Boot: record the box's scope state for `/boot-status` and the doctor.
pub fn set_box_state(st: BoxState) {
    *BOX_STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(st);
}

pub fn box_state() -> Option<BoxState> {
    BOX_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Agent Isolation M2, the agents table (stage 1, log-only): what the
/// daemon's last apply answered (`state`, `why`), for `/boot-status`.
static NFT_STATE: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

/// Boot (and the owner's `layout on`): record the agents table's state.
pub fn set_nft_state(v: serde_json::Value) {
    *NFT_STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

pub fn nft_state() -> Option<serde_json::Value> {
    NFT_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `/boot-status`'s `agentIsolation.nft` from the recorded state: before
/// any apply on this start, `off` with why.
pub fn nft_status_json(recorded: Option<serde_json::Value>) -> serde_json::Value {
    recorded.unwrap_or_else(|| {
        serde_json::json!({
            "state": "off",
            "mode": "log",
            "why": ["not applied on this start: the agents table is applied only while agent scopes are placed"],
        })
    })
}

/// The text the helper sets as an adopted scope's `Description`.
pub const ADOPTED_DESCRIPTION: &str = "agent scope (adopted)";
/// The same text as older helpers set it. A scope outlives a helper or
/// daemon update, so [`is_adopted`] takes both.
const ADOPTED_DESCRIPTION_K2: &str = "K2 agent scope (adopted)";

/// `true` for an adopted scope's `Description`, in either words.
fn is_adopted_description(s: &str) -> bool {
    s == ADOPTED_DESCRIPTION || s == ADOPTED_DESCRIPTION_K2
}

/// Whether the scope `k2-agent-<ws>:<id>.scope` was made by `agents adopt`
/// (its `Description`, read from systemd; `false` on any doubt).
pub fn is_adopted(ws: &str, id: &str) -> bool {
    let Some(unit) = scope_name(ws, id) else { return false };
    crate::bg_proc::command("systemctl")
        .args(["show", "-p", "Description", "--value", &unit])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| is_adopted_description(String::from_utf8_lossy(&o.stdout).trim()))
}

/// While scope placement is on, a bound session is recognised only from a
/// scope, except for an agent whose sessions are still listed in the old
/// layout (survivors of an update, until they end).
pub fn old_layout_allowed(ws: &str) -> bool {
    box_state().is_some_and(|b| b.old_layout.iter().any(|(w, _)| w == ws))
}

/// Place `pid` (an exec helper waiting, started at `start`) in its scope.
/// `Ok(the scope's cgroup)`.
pub fn place(ws: &str, plan: &ScopePlan, pid: u32, start: u64) -> Result<String, String> {
    place_with(CALLER.placer(), ws, plan, pid, start)
}

fn place_with(call: Option<Shared>, ws: &str, plan: &ScopePlan, pid: u32, start: u64) -> Result<String, String> {
    let call = call.ok_or("no root helper places agent scopes on this box")?;
    let v = (*call)(&plan.argv(ws, pid, start))?;
    let want = plan.cgroup(ws).ok_or_else(|| format!("workspace id {ws:?} or scope id {:?} can't name a scope", plan.id))?;
    // Protocol 22: the session's own pty, as root read it, kept with the
    // scope's record (`agent_pty_hold`): if its terminal is ever freed
    // before the scope is empty, that number is kept out of use.
    let own = |f: &str| v["ownPty"][f].as_u64().and_then(|n| u32::try_from(n).ok());
    if let (Some(major), Some(n)) = (own("major"), own("minor")) {
        crate::agent_pty_hold::note_own_pty(&crate::agent_pty_hold::HoldKey { ws: ws.to_string(), id: plan.id.clone() }, major, n);
    }
    // Protocol 23: what the kernel checks' enrolment answered (status counts).
    if plan.badge == BadgeMode::Enforce {
        crate::agent_kernel_checks::note_placement(ws, &plan.id, &v);
    }
    // Protocol 26: a record enrolment's answer (incl. "off: loaded by an
    // earlier helper") is noted for the owner's status line, never an error.
    if plan.badge == BadgeMode::Record && !plan.fenced {
        crate::agent_walls::note_record_answer(v["badge"].as_str());
    }
    match v["cgroup"].as_str() {
        Some(cg) if cg == want => Ok(want),
        other => Err(format!("agents scope: the helper answered {other:?}, not {want}")),
    }
}

/// End one scope (C4): idle stop, `publish stop`, a job's end. Already
/// gone is fine.
pub fn stop(ws: &str, id: &str) -> Result<(), String> {
    let call = CALLER.stopper().ok_or("no root helper places agent scopes on this box")?;
    if scope_name(ws, id).is_none() {
        return Err(format!("{ws:?}/{id:?} doesn't name an agent scope"));
    }
    crate::agent_kernel_checks::forget(ws, id);
    (*call)(&["agents".into(), "stop".into(), ws.into(), id.into()]).map(|_| ())
}

/// Whether the root helper here serves `agents empty` (protocol 22 and
/// `namespaces.agentttys`): set by the daemon from the helper's answer.
/// Off until said, so an older helper is never sent it.
static EMPTY_SERVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_empty_served(on: bool) {
    EMPTY_SERVED.store(on, std::sync::atomic::Ordering::SeqCst);
}

pub fn empty_served() -> bool {
    EMPTY_SERVED.load(std::sync::atomic::Ordering::SeqCst)
}

/// `agents empty <ws> <id>`: every process in the fenced scope killed, and
/// `Ok(true)` only once the root helper saw it empty (a scope already gone
/// is empty). The daemon frees a fenced session's terminal only on
/// `Ok(true)`.
pub fn empty(ws: &str, id: &str) -> Result<bool, String> {
    let r = empty_with(CALLER.stopper(), empty_served(), ws, id);
    if r == Ok(true) {
        crate::agent_kernel_checks::forget(ws, id);
    }
    r
}

fn empty_with(call: Option<Shared>, served: bool, ws: &str, id: &str) -> Result<bool, String> {
    if !served {
        return Err("the root helper here doesn't serve agents empty (protocol 22, namespaces.agentttys)".into());
    }
    let call = call.ok_or("no root helper places agent scopes on this box")?;
    if scope_name(ws, id).is_none() {
        return Err(format!("{ws:?}/{id:?} doesn't name an agent scope"));
    }
    let v = (*call)(&["agents".into(), "empty".into(), ws.into(), id.into()])?;
    v["empty"].as_bool().ok_or_else(|| format!("agents empty: no answer whether the scope is empty ({v})"))
}

/// The scope `pid` runs in, if it is an agent scope: read before its
/// process is ended, so [`stop`] can end what it left behind.
pub fn scope_of_pid(pid: u32) -> Option<(String, String)> {
    let path = crate::agent_cgroup::cgroup_of_pid(pid).ok()?;
    classify_scope(&path).map(|(ws, id, _, _)| (ws, id))
}

/// After a service or job process is ended: stop its scope too, so a child
/// that left its process group doesn't stay (a root-owned scope's
/// `cgroup.kill` is root's). Nothing where scopes were never placed; after
/// the owner's `layout off`, the scopes still live are still stopped.
pub fn stop_for(scope: Option<(String, String)>) {
    if let Some((ws, id)) = scope.filter(|_| CALLER.stopper().is_some()) {
        if let Err(e) = stop(&ws, &id) {
            crate::log_debug!("[agents] stop scope of agent {ws} ({id}): {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "3f1c2d4e-0000-4000-8000-00000000abcd";

    /// The copies above match the root helper's own names and rules.
    #[test]
    fn the_names_match_the_root_helpers() {
        use k2_root_proto::agent_scope as rp;
        assert_eq!(TOP_SLICE, rp::TOP_SLICE);
        assert_eq!((ADOPTED_DESCRIPTION, ADOPTED_DESCRIPTION_K2), (rp::ADOPTED_DESCRIPTION, rp::ADOPTED_DESCRIPTION_K2));
        assert_eq!((SCOPE_PREFIX, SCOPE_SUFFIX, MEM_MB, CPU_PCT), (rp::SCOPE_PREFIX, rp::SCOPE_SUFFIX, rp::MEM_MB, rp::CPU_PCT));
        for (k, r) in [(Kind::Open, rp::Kind::Open), (Kind::Fenced, rp::Kind::Fenced)] {
            assert_eq!((k.as_str(), k.slice()), (r.as_str(), r.slice()));
        }
        let ws = rp::AgentWs::parse(WS).unwrap();
        let id = rp::ScopeId::parse("0123456789abcdef").unwrap();
        assert_eq!(scope_name(WS, "0123456789abcdef"), Some(rp::scope_name(&ws, &id)));
        let p = ScopePlan { id: "0123456789abcdef".into(), fenced: true, mem_mb: Some(512), cpu_pct: Some(150), devices: false, badge: BadgeMode::Off, sid: None };
        assert_eq!(p.cgroup(WS), Some(rp::scope_cgroup(rp::Kind::Fenced, &ws, &id)));
        let argv = p.argv(WS, 4242, 99);
        let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        assert!(rp::ScopeVerb::parse(&tail).is_some(), "the helper parses the daemon's argv: {argv:?}");
        // The kernel checks' flag rides after `devices` only, and the helper
        // reads it as asked (protocol 23).
        let b = ScopePlan { devices: true, badge: BadgeMode::Enforce, mem_mb: None, cpu_pct: None, ..p.clone() };
        let argv = b.argv(WS, 4242, 99);
        assert!(argv.ends_with(&["devices".to_string(), "badge".to_string()]), "{argv:?}");
        let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        assert!(matches!(rp::ScopeVerb::parse(&tail), Some(rp::ScopeVerb::Scope { devices: true, badge: BadgeMode::Enforce, .. })), "{argv:?}");
        let no_devices = ScopePlan { devices: false, badge: BadgeMode::Enforce, ..b.clone() };
        assert!(!no_devices.argv(WS, 1, 1).iter().any(|a| a == "badge"), "no badge without devices");
        // Protocol 26: record on an open scope, the session id last; the
        // helper reads exactly what was asked.
        let r = ScopePlan { fenced: false, devices: false, badge: BadgeMode::Record, sid: Some("0f0e0d0c-0b0a-4900-8000-000000000001".into()), ..p.clone() };
        let argv = r.argv(WS, 4242, 99);
        assert!(argv.ends_with(&["record".to_string(), "sid=0f0e0d0c-0b0a-4900-8000-000000000001".to_string()]), "{argv:?}");
        let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        match rp::ScopeVerb::parse(&tail) {
            Some(rp::ScopeVerb::Scope { kind: rp::Kind::Open, badge: BadgeMode::Record, sid: Some(sid), .. }) => assert_eq!(sid, "0f0e0d0c-0b0a-4900-8000-000000000001"),
            other => panic!("{argv:?}: {other:?}"),
        }
        let e = ScopePlan { sid: Some("s1".into()), ..b.clone() };
        let argv = e.argv(WS, 4242, 99);
        assert!(argv.ends_with(&["devices".to_string(), "badge".to_string(), "sid=s1".to_string()]), "{argv:?}");
        let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        assert!(matches!(rp::ScopeVerb::parse(&tail), Some(rp::ScopeVerb::Scope { badge: BadgeMode::Enforce, sid: Some(_), .. })), "{argv:?}");
        // Never a mode the kind can't take, never a sid without an
        // enrolment or one the helper wouldn't take.
        let fenced_record = ScopePlan { fenced: true, devices: true, badge: BadgeMode::Record, sid: Some("s1".into()), ..p.clone() };
        let argv = fenced_record.argv(WS, 1, 1);
        assert!(!argv.iter().any(|a| a == "record" || a == "badge" || a.starts_with("sid=")), "a fenced scope is never record: {argv:?}");
        let off_sid = ScopePlan { fenced: false, badge: BadgeMode::Off, sid: Some("s1".into()), ..p.clone() };
        assert!(!off_sid.argv(WS, 1, 1).iter().any(|a| a.starts_with("sid=")), "no sid without an enrolment");
        let bad_sid = ScopePlan { sid: Some("../x".into()), ..r.clone() };
        assert!(!bad_sid.argv(WS, 1, 1).iter().any(|a| a.starts_with("sid=")), "no sid the helper refuses");
        for plan in [&r, &e, &fenced_record, &off_sid, &bad_sid] {
            let argv = plan.argv(WS, 4242, 99);
            let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
            assert!(rp::ScopeVerb::parse(&tail).is_some(), "the helper parses every argv the daemon sends: {argv:?}");
        }
        for name in [format!("k2-agent-{WS}:0123456789abcdef.scope"), "k2-agent-a:b.scope".into(), format!("k2-agent-{WS}-0123456789abcdef.scope")] {
            assert_eq!(parse_scope_name(&name).is_some(), rp::parse_scope_name(&name).is_some(), "{name}");
        }
    }

    /// A scope adopted by an older helper keeps its old `Description`
    /// across an update: both words read as adopted, the same as the
    /// helper's own reader, and a plain scope does not.
    #[test]
    fn both_adopted_descriptions_read_as_adopted() {
        use k2_root_proto::agent_scope as rp;
        for s in [rp::ADOPTED_DESCRIPTION, rp::ADOPTED_DESCRIPTION_K2, rp::SCOPE_DESCRIPTION, rp::SCOPE_DESCRIPTION_K2, "", "agent scope (adopted) "] {
            assert_eq!(is_adopted_description(s), rp::is_adopted_description(s), "{s:?}");
        }
        assert!(is_adopted_description("agent scope (adopted)") && is_adopted_description("K2 agent scope (adopted)"));
        assert!(!is_adopted_description("agent scope") && !is_adopted_description("K2 agent scope"));
    }

    /// The owner's `layout off` stops new placements but keeps the helper
    /// call for stopping the scopes still live. A slot of the test's own,
    /// so no other test sees this box's placement change.
    #[test]
    fn clearing_the_caller_stops_placing_but_not_stopping() {
        let slot = Slot::new();
        assert!(!slot.placing() && slot.placer().is_none() && slot.stopper().is_none());
        assert!(!slot.clear(), "nothing to clear");
        slot.set(Box::new(|argv: &[String]| Ok::<_, String>(serde_json::json!({ "argv": argv }))));
        assert!(slot.placing());
        let placer = slot.placer().expect("a placer once set");
        assert_eq!((*placer)(&["agents".to_string(), "layout".to_string()]).expect("the call")["argv"][1], "layout");
        assert!(slot.clear(), "it was placing");
        assert!(!slot.placing() && slot.placer().is_none(), "no new placement after clear");
        assert!(!slot.clear(), "already clear");
        let stopper = slot.stopper().expect("kept for stopping the scopes still live");
        assert_eq!((*stopper)(&["agents".to_string(), "stop".to_string()]).expect("the call")["argv"][1], "stop");
        slot.set(Box::new(|_: &[String]| Ok::<_, String>(serde_json::Value::Null)));
        assert!(slot.placing(), "on again");
    }

    /// The owner's choice reads back as written; a file that says anything
    /// else is "not set", never "on".
    #[test]
    fn the_owners_choice_reads_back_and_doubt_is_not_on() {
        let home = crate::test_env::TempHome::new();
        assert_eq!(owner_choice(), OwnerChoice::NotSet, "no file: never turned on");
        set_owner_choice(true, "owner").expect("write on");
        assert_eq!(owner_choice(), OwnerChoice::On);
        let text = std::fs::read_to_string(crate::paths::k2_home().join(CHOICE_FILE)).expect("the file");
        assert!(crate::paths::k2_home().starts_with(home.path()), "inside the test's own home");
        let v: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!((v["layout"].as_str(), v["by"].as_str()), (Some("scopes"), Some("owner")), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(crate::paths::k2_home().join(CHOICE_FILE)).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        set_owner_choice(false, "connect:rosa").expect("write off");
        assert_eq!(owner_choice(), OwnerChoice::Off);
        for bad in ["", "{}", "not json", r#"{"layout":"on"}"#, r#"{"layout":true}"#, r#"{"layout":"SCOPES"}"#, "[1]"] {
            assert_eq!(choice_from(bad), OwnerChoice::NotSet, "{bad}");
        }
        assert_eq!(choice_from(r#"{"layout":"scopes","by":"x","at":1}"#), OwnerChoice::On);
        assert_eq!(choice_from(r#"{"layout":"off"}"#), OwnerChoice::Off);
        assert_eq!((OwnerChoice::NotSet.as_str(), OwnerChoice::On.as_str(), OwnerChoice::Off.as_str()), ("not set", "on", "off"));
    }

    /// A protocol-21 helper (or one without `namespaces.agentttys`) is
    /// never sent `agents empty`; a 22 one is, with exactly the helper's
    /// argv, and only its `empty` answer counts.
    #[test]
    fn agents_empty_is_sent_only_where_the_helper_serves_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let n = Arc::clone(&calls);
        let answer = Arc::new(Mutex::new(serde_json::json!({ "ok": true, "empty": true })));
        let a = Arc::clone(&answer);
        let call: Shared = Arc::new(move |argv: &[String]| {
            n.fetch_add(1, Ordering::SeqCst);
            let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
            assert!(matches!(k2_root_proto::agent_scope::ScopeVerb::parse(&tail), Some(k2_root_proto::agent_scope::ScopeVerb::Empty { .. })), "{argv:?}");
            Ok(a.lock().unwrap().clone())
        });
        let id = "0123456789abcdef";
        let e = empty_with(Some(call.clone()), false, WS, id).unwrap_err();
        assert!(e.contains("protocol 22"), "{e}");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "never sent to a helper that doesn't serve it");
        assert_eq!(empty_with(Some(call.clone()), true, WS, id), Ok(true));
        *answer.lock().unwrap() = serde_json::json!({ "ok": true, "empty": false });
        assert_eq!(empty_with(Some(call.clone()), true, WS, id), Ok(false));
        *answer.lock().unwrap() = serde_json::json!({ "ok": true });
        assert!(empty_with(Some(call.clone()), true, WS, id).is_err(), "no answer is never empty");
        assert!(empty_with(Some(call.clone()), true, "a/b", id).is_err());
        assert!(empty_with(None, true, WS, id).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(!empty_served(), "off until the daemon says");
    }

    /// Protocol 22: `place` keeps root's `ownPty` with the scope's record
    /// (the number kept out of use if its terminal is ever freed early),
    /// only for a `/dev/pts` major; the placement itself is checked as before.
    #[test]
    fn place_records_the_sessions_own_pty_number() {
        let _home = crate::test_env::TempHome::new();
        let plan = ScopePlan { id: "0123456789abcdef".into(), fenced: true, mem_mb: None, cpu_pct: None, devices: true, badge: BadgeMode::Off, sid: None };
        let key = crate::agent_pty_hold::HoldKey { ws: WS.into(), id: plan.id.clone() };
        let want = plan.cgroup(WS).expect("a cgroup");
        let answer = |major: u32, minor: u32| -> Shared {
            let cg = want.clone();
            Arc::new(move |_: &[String]| Ok(serde_json::json!({ "ok": true, "cgroup": cg, "ownPty": { "major": major, "minor": minor } })))
        };
        crate::agent_pty_hold::record(&key);
        assert_eq!(place_with(Some(answer(137, 9)), WS, &plan, 4242, 99), Ok(want.clone()));
        assert_eq!(crate::agent_pty_hold::recorded_pty(&key), None, "not a /dev/pts major: nothing recorded");
        assert_eq!(place_with(Some(answer(136, 300)), WS, &plan, 4242, 99), Ok(want.clone()));
        assert_eq!(crate::agent_pty_hold::recorded_pty(&key), Some(300));
        assert!(place_with(None, WS, &plan, 4242, 99).is_err());
    }

    /// Protocol 26 (walls W-B1): a record enrolment the helper answers off
    /// (programs an earlier helper loaded) is no error: the scope is placed
    /// and the owner's status line says so.
    #[test]
    fn a_record_enrolment_answered_off_by_an_earlier_helper_still_places() {
        let plan = ScopePlan { id: "0123456789abcdef".into(), fenced: false, mem_mb: None, cpu_pct: None, devices: false, badge: BadgeMode::Record, sid: None };
        let want = plan.cgroup(WS).expect("a cgroup");
        let cg = want.clone();
        let call: Shared = Arc::new(move |_: &[String]| {
            Ok(serde_json::json!({ "ok": true, "cgroup": cg, "badge": "off: loaded by an earlier helper (record mode needs this helper's programs; they load at the next load)" }))
        });
        assert_eq!(place_with(Some(call), WS, &plan, 4242, 99), Ok(want));
        assert_eq!(crate::agent_walls::record_line().as_deref(), Some(crate::agent_walls::RECORD_OFF_UPDATED));
    }

    #[test]
    fn a_plan_names_its_scope_and_slice() {
        let p = ScopePlan { id: "0123456789abcdef".into(), fenced: true, mem_mb: None, cpu_pct: None, devices: false, badge: BadgeMode::Off, sid: None };
        assert_eq!(p.unit(WS).as_deref(), Some(format!("k2-agent-{WS}:0123456789abcdef.scope").as_str()));
        assert_eq!(p.cgroup(WS).as_deref(), Some(format!("/k2agents.slice/k2agents-fenced.slice/k2-agent-{WS}:0123456789abcdef.scope").as_str()));
        assert_eq!(p.argv(WS, 4242, 99), ["agents", "scope", WS, "0123456789abcdef", "4242", "99", "fenced"]);
        let fresh = ScopePlan::new(false).unwrap();
        assert_eq!(fresh.id.len(), 16, "{}", fresh.id);
        assert_ne!(fresh.id, ScopePlan::new(false).unwrap().id);
        assert!(p.unit("a/b").is_none());
    }

    #[test]
    fn dev_caps_are_bounded_integers() {
        let p = ScopePlan::new(false).unwrap().with_caps(512, 1.5).unwrap();
        assert_eq!((p.mem_mb, p.cpu_pct), (Some(512), Some(150)));
        assert!(p.argv(WS, 2, 3).ends_with(&["mem=512".to_string(), "cpu=150".to_string()]));
        let p = ScopePlan::new(false).unwrap().with_caps(1, 0.001).unwrap();
        assert_eq!((p.mem_mb, p.cpu_pct), (Some(16), Some(1)), "clamped up into the helper's bounds");
        let p = ScopePlan::new(false).unwrap().with_caps(i64::MAX, 1e9).unwrap();
        assert_eq!((p.mem_mb, p.cpu_pct), (Some(1_048_576), Some(25_600)));
        for bad in [f64::NAN, f64::INFINITY] {
            assert!(ScopePlan::new(false).unwrap().with_caps(512, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_classifier_reads_only_an_exact_scope() {
        let id = "0123456789abcdef";
        let base = format!("/k2agents.slice/k2agents-open.slice/k2-agent-{WS}:{id}.scope");
        assert_eq!(classify_scope(&base), Some((WS.into(), id.into(), Kind::Open, base.clone())));
        assert_eq!(classify_scope(&format!("{base}/sub")).map(|c| c.3), Some(base.clone()), "below a scope: that scope");
        for other in [
            "/k2agents.slice".to_string(),
            "/k2agents.slice/k2agents-open.slice".to_string(),
            "/k2agents.slice/k2agents-open.slice/k2agents-open-anchor.service".to_string(),
            format!("/k2agents.slice/k2agents-other.slice/k2-agent-{WS}:{id}.scope"),
            format!("/system.slice/k2-agent-{WS}:{id}.scope"),
            format!("/k2agents.slice/k2agents-open.slice/k2-agent-{WS}-{id}.scope"),
            format!("/k2agents.slice/k2agents-open.slice/k2-agent-{WS}:{id}.scope.x"),
            format!("/k2agents.slice/k2agents-open.slice/k2-agent-{WS}:XYZ.scope"),
            "/k2cores.slice/k2-daemon.service/agents/a-x".to_string(),
        ] {
            assert_eq!(classify_scope(&other), None, "{other}");
        }
        // One workspace id that starts another's: each reads as itself.
        let short = format!("/k2agents.slice/k2agents-fenced.slice/k2-agent-abc:{id}.scope");
        let long = format!("/k2agents.slice/k2agents-fenced.slice/k2-agent-abc-def:{id}.scope");
        assert_eq!(classify_scope(&short).map(|c| c.0), Some("abc".into()));
        assert_eq!(classify_scope(&long).map(|c| c.0), Some("abc-def".into()));
    }
}
