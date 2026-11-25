//! Agent Isolation M2, the nftables table's stage 1 (log-only), the
//! daemon's half (`design-agent-isolation-m2-b4-nftables` rev 3.1; the
//! root helper's `agents nft apply|remove|status`, protocol 20,
//! `namespaces.agentnft`, `k2_root_proto::agent_nft`).
//!
//! - **When:** only while agent scopes are placed (the boot layout check,
//!   `register_scope_placement` / `layout_ready`, passed). Applied at every
//!   daemon start, once the daemon's port is known ([`apply_at_boot`], after
//!   `hook_config::set_port`): the daemon's unit gets a new cgroup, and so a
//!   new inode, whenever its unit is stopped and started. Applied again when
//!   the owner turns scopes on (`agents setup` may re-make the slices).
//! - **What it says:** `/boot-status` `agentIsolation.nft` and `k2 agent
//!   isolation layout status` (`nft`): the helper's `state` (`logging`,
//!   `stale`, `missing`) and why, or `off` with the reason (scopes off, the
//!   helper too old or without the namespace, nft not installed).
//! - **Never more than that:** a table that can't be applied changes
//!   nothing else; the daemon starts and places scopes as before. The table
//!   drops nothing in this stage, so nothing waits on it. The fallback rule
//!   (a fenced spawn refused without scope placement, R4) is the enforce
//!   stage's, not this one's.

use serde_json::{json, Value};

/// What the daemon needs for the table, so the tests run on stubs (never a
/// root call, never this box's placement).
pub(crate) trait NftHost {
    /// Agent scopes are placed on this daemon now.
    fn placing(&self) -> bool;
    /// `Err(why)` unless the root helper serves `agents nft` here.
    fn helper(&self) -> Result<(), String>;
    /// The daemon's own ports (its main port, its heartbeat port).
    fn daemon_ports(&self) -> Vec<u16>;
    /// One `agents nft <tail…>` call: its JSON answer.
    fn agents_nft(&self, tail: &[String]) -> Result<Value, String>;
}

/// Pure: protocol >= 20 and `namespaces.agentnft == true`; else why not.
pub fn agentnft_why(st: &crate::root_helper::RootHelperState) -> Option<String> {
    let min = k2_root_proto::version::AGENTNFT_MIN_PROTOCOL;
    if !st.usable(min) {
        return Some(crate::root_helper::helper_needed("the agents table (log-only port rules for agent sessions)", min, st));
    }
    let ns = st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/agentnft")).and_then(Value::as_bool) == Some(true);
    (!ns).then(|| format!("the root helper here (protocol {}) doesn't serve the agents table (namespaces.agentnft is off)", st.protocol))
}

/// Why the table isn't applied while scopes are off.
pub fn why_not_placing() -> String {
    format!("the agents table is applied only while agent scopes are placed ({} agent isolation layout status says why they aren't)", k2_core::brand::CLI_NAME)
}

fn off(why: impl Into<String>) -> Value {
    json!({ "state": "off", "mode": "log", "why": [why.into()] })
}

/// Pure: the helper's `agents nft apply|status` answer → what
/// `/boot-status` and the layout status show.
pub fn summary(v: &Value, applied: bool) -> Value {
    let state = v["state"].as_str().unwrap_or("unknown").to_string();
    let mut out = json!({
        "state": state,
        "mode": v["mode"].as_str().unwrap_or("log"),
        "why": v["why"].clone(),
        "table": v["table"].clone(),
        "ports": v["ports"].clone(),
        "dropsNothing": true,
        "what": "stage 1: every connection the enforce stage would refuse is counted, logged as k2agents: … and accepted",
    });
    if applied {
        out["applied"] = json!(true);
        out["settled"] = v["settled"].clone();
        out["tries"] = v["tries"].clone();
    }
    out
}

/// The daemon's ports for `apply`: distinct, 1024 or above, at most two.
pub fn ports_for_apply(ports: &[u16]) -> Vec<String> {
    let mut v: Vec<u16> = Vec::new();
    for p in ports {
        if *p >= 1024 && !v.contains(p) && v.len() < k2_root_proto::agent_nft::MAX_DAEMON_PORTS {
            v.push(*p);
        }
    }
    v.iter().map(u16::to_string).collect()
}

/// Apply the table when scopes are placed. Never an error: the answer is
/// the state to show (`off` with the reason when it can't).
pub(crate) fn apply_with(host: &dyn NftHost) -> Value {
    if !host.placing() {
        return off(why_not_placing());
    }
    if let Err(why) = host.helper() {
        return off(why);
    }
    let ports = ports_for_apply(&host.daemon_ports());
    if ports.is_empty() {
        return off("the daemon's own port isn't known yet");
    }
    let mut tail = vec!["apply".to_string()];
    tail.extend(ports);
    match host.agents_nft(&tail) {
        Ok(v) => summary(&v, true),
        Err(e) => off(format!("agents nft apply: {e}")),
    }
}

/// The table's state now (the helper's own status: `stale` when a slice or
/// the daemon's unit was re-made since the load). Read-only.
pub(crate) fn status_with(host: &dyn NftHost) -> Value {
    if let Err(why) = host.helper() {
        return off(why);
    }
    match host.agents_nft(&["status".to_string()]) {
        Ok(v) => {
            let mut s = summary(&v, false);
            if !host.placing() {
                s["placing"] = json!(false);
                s["note"] = json!(why_not_placing());
            }
            s
        }
        Err(e) => off(format!("agents nft status: {e}")),
    }
}

/// Boot: apply while scopes are placed; while they aren't, a table an
/// earlier start loaded (naming that start's cgroups) is removed. The
/// answer is what `/boot-status` shows.
pub(crate) fn boot_with(host: &dyn NftHost) -> Value {
    let mut v = apply_with(host);
    if !host.placing() && host.helper().is_ok() {
        let left = host.agents_nft(&["status".to_string()]).is_ok_and(|s| s["table"].as_bool() == Some(true));
        if left {
            v["removed"] = json!(host.agents_nft(&["remove".to_string()]).is_ok());
        }
    }
    v
}

/// The table removed (scopes turned off). `off` with why, and whether a
/// table was removed.
pub(crate) fn remove_with(host: &dyn NftHost, why: &str) -> Value {
    if let Err(e) = host.helper() {
        return off(e);
    }
    match host.agents_nft(&["remove".to_string()]) {
        Ok(r) => {
            let mut v = off(format!("{why}: the agents table was removed (it applies only while agent scopes are placed)"));
            v["removed"] = r["removedTable"].clone();
            v
        }
        Err(e) => off(format!("agents nft remove: {e}")),
    }
}

/// This daemon: the root helper and `k2_core::agent_scope`.
pub(crate) struct Live;

impl NftHost for Live {
    fn placing(&self) -> bool {
        k2_core::agent_scope::scope_placement()
    }
    fn helper(&self) -> Result<(), String> {
        match agentnft_why(&crate::root_helper::state()) {
            None => Ok(()),
            Some(why) => Err(why),
        }
    }
    fn daemon_ports(&self) -> Vec<u16> {
        let mut v = vec![k2_core::hook_config::get_port()];
        if let Some(hb) = std::fs::read_to_string(k2_core::paths::k2_home().join("heartbeat.port")).ok().and_then(|t| t.trim().parse::<u16>().ok()) {
            v.push(hb);
        }
        v.retain(|p| *p != 0);
        v
    }
    fn agents_nft(&self, tail: &[String]) -> Result<Value, String> {
        let mut argv = vec!["agents".to_string(), "nft".to_string()];
        argv.extend(tail.iter().cloned());
        let out = crate::root_helper::call(&argv, None)?;
        serde_json::from_slice(&out).map_err(|e| format!("agents nft {}: not JSON: {e}", tail.first().map(String::as_str).unwrap_or("")))
    }
}

/// Apply now (boot, or the owner's `layout on`) and record what
/// `/boot-status` shows. Logged; never stops anything.
pub fn apply_now(why: &str) -> Value {
    let v = apply_with(&Live);
    k2_core::log_debug!("[agents] agents table ({why}): {}", v);
    k2_core::agent_scope::set_nft_state(v.clone());
    v
}

/// What `/boot-status` says while the boot apply runs.
pub fn applying() -> Value {
    json!({ "state": "applying", "mode": "log", "why": [] })
}

/// Boot: `applying` at once (so `/boot-status` never reads an earlier
/// state as this start's), then [`apply_at_boot`] on its own thread.
pub fn spawn_at_boot() {
    k2_core::agent_scope::set_nft_state(applying());
    if let Err(e) = std::thread::Builder::new().name("agents-nft".into()).spawn(apply_at_boot) {
        k2_core::agent_scope::set_nft_state(off(format!("the agents table's thread didn't start: {e}")));
    }
}

/// Boot: after the scope layout check and once the daemon's port is known.
pub fn apply_at_boot() {
    let v = boot_with(&Live);
    k2_core::log_debug!("[agents] agents table (daemon start): {}", v);
    k2_core::agent_scope::set_nft_state(v);
}

/// The owner turned scopes off: the table goes too.
pub fn remove_now(why: &str) -> Value {
    let v = remove_with(&Live, why);
    k2_core::log_debug!("[agents] agents table ({why}): {}", v);
    k2_core::agent_scope::set_nft_state(v.clone());
    v
}

/// `k2 agent isolation layout status`'s `nft`.
pub fn status_now() -> Value {
    status_with(&Live)
}

#[cfg(test)]
#[path = "agent_isolation_nft_tests.rs"]
mod tests;
