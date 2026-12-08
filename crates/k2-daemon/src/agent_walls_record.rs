//! 0.47.1 agent walls, record mode: the daemon's half
//! (`plan-0471-agent-walls` W-B1; the store is `k2_core::agent_walls`).
//!
//! **When it's on.** At boot, where all of these hold:
//! - Linux, and the emergency off-switch isn't set;
//! - the owner never decided about agent scopes (`OwnerChoice::NotSet`):
//!   the owner's `layout on` is the enforcing form, `layout off` is off;
//! - the root helper serves record scopes (protocol >= [`MIN_PROTOCOL`],
//!   `namespaces.agentscope-record`): `agents setup record` makes only the
//!   slices and anchors (no bus policy, no `Delegate=no` drop-in, no unit
//!   restart);
//! - our provisioning's marker is on the server (`agents badge status`
//!   answers `available: true`): self-hosted servers stay off unless the
//!   owner turns scopes on (the Kessel Steward's condition);
//! - nobody turned it off from a root shell (`ownerRecordOff: false`).
//!
//! **What it does.** Every agent session, job run and published service is
//! placed in its own root-owned scope, as with the owner's layout. Every
//! place a wall would refuse calls [`would_refuse`]: in record mode that
//! writes one entry (`k2_core::agent_walls::record`) and lets the call
//! through. A placement the root helper refuses degrades: the session runs
//! unplaced, recorded (`agent_cgroup::place_spawned`). The agents nft
//! table, the kernel checks' default and the terminal device mode follow
//! only the owner's scopes (`agent_walls::enforcing_scopes`), so none of
//! them comes on with record mode.
//!
//! **What it doesn't give.** It refuses nothing, so it protects nothing by
//! itself: it shows what the walls would refuse. The same limits as the
//! scopes hold (an agent is the same user; macOS has no cgroups).

use k2_core::agent_scope::OwnerChoice;
use k2_core::agent_walls::{self, Kind, Seen};
use k2_core::log_debug;
use serde_json::Value;

/// The first root-helper protocol with record scopes.
pub const MIN_PROTOCOL: u32 = k2_root_proto::version::AGENT_RECORD_MIN_PROTOCOL;
/// Record mode is held back in this release (K2 12-08: nothing is sent to
/// the root helper for record mode until its root rows run again at W-B2's
/// cleared tip). This daemon-environment switch turns it on for a test box
/// only (`=1`); unset, the walls are off or enforce as the owner set them.
pub const ENV_RECORD: &str = "K2_AGENT_WALLS_RECORD";

/// Pure: the switch's value turns record mode on (`1`, `on`, `true`, `yes`).
pub fn record_switch_on(v: Option<&str>) -> bool {
    matches!(v.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("1" | "on" | "true" | "yes"))
}
/// The helper's `namespaces` flag for them.
pub const NAMESPACE: &str = "agentscope-record";

/// The layout status's note in record mode.
pub const RECORD_NOTE: &str = "record mode: each agent session has its own scope and what the walls would refuse is counted (walls), but nothing is refused, and without the bus policy (it comes with agent isolation layout on) systemd can still move an agent's processes for this user. Record mode labels; it doesn't hold";

/// Record mode: record `kind` for agent `ws` (`what`: a route or a short
/// reason; never a token) and let the call through (`None`). Otherwise the
/// refusal as it was (`Some`). Every wall that can refuse an agent goes
/// through here, so record mode is one place to prove refuses nothing.
pub fn would_refuse<T>(ws: &str, kind: Kind, what: &str, refusal: T) -> Option<T> {
    gate(agent_walls::mode(), refusal, || {
        let _ = agent_walls::record(Seen { ws, kind, what });
    })
}

/// Pure: [`would_refuse`]'s rule. Record mode calls `record` and refuses
/// nothing; off and enforce keep the refusal as it was and record nothing.
pub fn gate<T>(mode: agent_walls::Mode, refusal: T, record: impl FnOnce()) -> Option<T> {
    match mode {
        agent_walls::Mode::Record => {
            record();
            None
        }
        agent_walls::Mode::Off | agent_walls::Mode::Enforce => Some(refusal),
    }
}

/// Pure: whether the helper serves record scopes; why not, otherwise.
/// Never the number alone.
pub fn helper_why(protocol_ok: bool, flag: Option<bool>) -> Result<(), String> {
    if protocol_ok && flag == Some(true) {
        return Ok(());
    }
    Err(format!("the root helper here is below protocol {MIN_PROTOCOL} (record scopes need namespaces.{NAMESPACE})"))
}

/// What the boot decision reads.
#[derive(Debug, Clone)]
pub struct Facts {
    pub linux: bool,
    /// [`ENV_RECORD`] is on (held back in this release otherwise).
    pub switch: bool,
    pub owner: OwnerChoice,
    /// [`helper_why`]'s answer.
    pub helper: Result<(), String>,
    /// `agents badge status`, or why it couldn't be read.
    pub badge_status: Result<Value, String>,
}

/// Pure: record mode by default, or why not (shown in status).
pub fn default_verdict(f: &Facts) -> Result<(), String> {
    if !f.linux {
        return Err("Linux only (macOS has no cgroups)".into());
    }
    if !f.switch {
        return Err(format!("not in this release ({ENV_RECORD}=1 turns it on for a test box)"));
    }
    match f.owner {
        OwnerChoice::NotSet => {}
        OwnerChoice::On => return Err("the owner turned agent scopes on (they enforce)".into()),
        OwnerChoice::Off => return Err("the owner turned agent scopes off".into()),
    }
    f.helper.clone()?;
    let st = f.badge_status.as_ref().map_err(|e| format!("the root helper's status couldn't be read ({e})"))?;
    if st["available"].as_bool() != Some(true) {
        return Err("this server doesn't have our provisioning's marker (self-hosted servers stay off unless the owner turns scopes on)".into());
    }
    // Only an explicit false: a helper that doesn't say leaves it off.
    if st["ownerRecordOff"].as_bool() != Some(false) {
        return Err("turned off from a root shell (or the root helper doesn't say)".into());
    }
    Ok(())
}

/// Pure: `agents layout`'s answer lets record placement start (the slices
/// and anchors are root's and running). The bus policy and the delegation
/// aren't asked for: they're the enforcing layout's.
pub fn record_ready(layout: &Value) -> Result<(), String> {
    if layout["recordReady"].as_bool() == Some(true) {
        return Ok(());
    }
    Err(format!("the agents slices for record mode aren't ready (agents layout: slices {}, anchors {})", layout["slices"], layout["anchors"]))
}

/// What the boot needs from the root helper (stubs in tests).
pub(crate) trait Host {
    fn facts(&self) -> Facts;
    /// `agents <verb…>`: its JSON answer.
    fn agents(&self, argv: &[&str]) -> Result<Value, String>;
}

/// Boot, with the owner's choice not set: record mode where
/// [`default_verdict`] allows it. `Ok(layout)`: the slices are ready and
/// the caller installs the scope placer. `Err(why)`: off, and why.
pub(crate) fn start_with(host: &dyn Host) -> Result<Value, String> {
    default_verdict(&host.facts())?;
    host.agents(&["setup", "record"]).map_err(|e| format!("agents setup record: {e}"))?;
    let layout = host.agents(&["layout"]).map_err(|e| format!("agents layout: {e}"))?;
    record_ready(&layout)?;
    Ok(layout)
}

pub(crate) struct Live;

impl Host for Live {
    fn facts(&self) -> Facts {
        let st = crate::root_helper::state();
        let flag = st.version_json.as_ref().and_then(|v| v.pointer(&format!("/namespaces/{NAMESPACE}"))).and_then(Value::as_bool);
        let helper = helper_why(st.usable(MIN_PROTOCOL), flag);
        let switch = record_switch_on(std::env::var(ENV_RECORD).ok().as_deref());
        // No root call at all while record mode is held back.
        let badge_status = if switch && helper.is_ok() {
            crate::root_helper::call(&["agents".into(), "badge".into(), "status".into()], None)
                .and_then(|out| serde_json::from_slice(&out).map_err(|e| format!("agents badge status: not JSON: {e}")))
        } else {
            Err("not asked".into())
        };
        Facts { linux: cfg!(target_os = "linux"), switch, owner: k2_core::agent_scope::owner_choice(), helper, badge_status }
    }

    fn agents(&self, argv: &[&str]) -> Result<Value, String> {
        let mut a = vec!["agents".to_string()];
        a.extend(argv.iter().map(|s| s.to_string()));
        let out = crate::root_helper::call(&a, None)?;
        serde_json::from_slice(&out).map_err(|e| format!("not JSON: {e}"))
    }
}

// ── the owner notice (once, the first time record mode is on) ──────────

/// The notice's title.
pub const NOTICE_TITLE: &str = "Agent walls are recording";
/// Who the notice is from.
const NOTICE_FROM: &str = "agent-walls";
/// The record that the notice was filed (`~/.k2/agents/<file>`): once per
/// server, never again after a restart.
pub const NOTICE_FILE: &str = "walls-record-notice.json";

/// The notice's words.
pub fn notice_text() -> String {
    format!(
        "{p} now records what agent walls would block, without blocking anything; see {c} agent isolation layout status. \
         Turn it off with {c} agent isolation layout off, or make it block with {c} agent isolation layout on.",
        p = k2_core::brand::PRODUCT_NAME,
        c = k2_core::brand::CLI_NAME
    )
}

/// Pure: where the notice goes. Kessel's workspace when there is one, else
/// the oldest registered workspace; never a sentinel project (`_orphan`,
/// `_broadcast`: their tickets aren't counted where the owner looks).
/// `None`: nowhere yet (no workspace): the notice waits for a later start.
pub fn notice_target(kessel: Option<String>, oldest: Option<String>) -> Option<String> {
    [kessel, oldest].into_iter().flatten().map(|s| s.trim().to_string()).find(|s| !s.is_empty() && !s.starts_with('_'))
}

fn notice_path() -> std::path::PathBuf {
    k2_core::paths::k2_home().join("agents").join(NOTICE_FILE)
}

/// Boot, right after the main database opens: in record mode, file the
/// owner notice once (on its own thread; the boot never waits). The record
/// is written only once the notice is filed.
pub fn notice_after_db() {
    if !agent_walls::recording() || notice_path().exists() {
        return;
    }
    let target = {
        let Some(db) = k2_core::db::try_shared() else { return };
        let conn = db.lock();
        let kessel = k2_core::orchestrator::live_kessel(&conn).ok().flatten().map(|k| k.workspace_id);
        let oldest = conn
            .query_row("SELECT id FROM projects WHERE substr(id, 1, 1) != '_' ORDER BY created_at ASC, id ASC LIMIT 1", [], |r| r.get::<_, String>(0))
            .ok();
        notice_target(kessel, oldest)
    };
    let Some(project) = target else {
        log_debug!("[agents] walls record: no workspace to file the owner notice on yet; it waits for a later start");
        return;
    };
    let _ = std::thread::Builder::new().name("walls-record-notice".into()).spawn(move || {
        match crate::feedback_routes::file_owner_notice(&project, NOTICE_FROM, NOTICE_TITLE, &notice_text()) {
            Ok(item) => {
                let text = serde_json::json!({ "filedAt": now_secs(), "ticket": item.id, "project": project }).to_string();
                let path = notice_path();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Err(e) = std::fs::write(&path, text) {
                    log_debug!("[agents] WARN walls record: the notice's record: {e}");
                }
            }
            Err(e) => log_debug!("[agents] WARN walls record: the owner notice was not filed ({e})"),
        }
    });
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The record's tick (headless: the daemon's own thread): the pending
/// counts written every minute.
pub fn spawn_tick() {
    let _ = std::thread::Builder::new().name("walls-record-tick".into()).spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
        if let Err(e) = agent_walls::flush() {
            log_debug!("[agents] WARN walls record: {e}");
        }
    });
}

/// The status block (`k2 agent isolation layout status`, `/boot-status`):
/// the mode, why it's off, what record mode means, and the totals (the
/// pending counts written first).
pub fn status_json() -> Value {
    if let Err(e) = agent_walls::flush() {
        log_debug!("[agents] WARN walls record: {e}");
    }
    let mut v = agent_walls::status_json();
    v["means"] = match agent_walls::mode() {
        agent_walls::Mode::Record => Value::from(
            "record: every agent session gets its own scope, and what the walls would refuse is counted here; nothing is refused",
        ),
        agent_walls::Mode::Enforce => Value::from("enforce: the owner turned agent scopes on; a session's passport works only from its own scope"),
        agent_walls::Mode::Off => Value::from("off: agent sessions don't get scopes of their own here"),
    };
    // W-B2's record enrolment answer, said plainly ("Recording is off: the
    // root helper was updated" for programs an earlier helper loaded).
    if let Some(line) = agent_walls::record_line() {
        v["means"] = Value::from(format!("{}. {line}", v["means"].as_str().unwrap_or_default().trim_end_matches('.')));
    }
    v["kinds"] = Kind::ALL.iter().map(|k| (k.as_str().to_string(), Value::from(k.words()))).collect::<serde_json::Map<_, _>>().into();
    v
}

#[cfg(test)]
#[path = "agent_walls_record_tests.rs"]
mod tests;
