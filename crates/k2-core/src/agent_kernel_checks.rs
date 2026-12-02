//! Agent Isolation kernel checks (on by default where the server supports
//! them and the folder fence is on): the owner's setting, the daemon's
//! record of the default ([`DefaultRecord`]), whether the daemon asks root
//! to enrol a new scope (the `badge` flag on `agents scope … fenced
//! devices`), and what each placement got.
//!
//! The setting lives in its own file (`~/.k2/agent-kernel-checks.json`),
//! written only by the daemon's kernel-checks route after the owner's own
//! check; the generic settings route can't reach it. It records the owner's
//! choice; the daemon follows the root helper's own record. The checks are added
//! beside the terminal device rule and the Unix-socket block: a session is
//! enrolled only where both of those apply to it, and nothing here changes
//! either of them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The file's name under `~/.k2`.
pub const CHOICE_FILE: &str = "agent-kernel-checks.json";

fn choice_path() -> std::path::PathBuf {
    crate::paths::k2_home().join(CHOICE_FILE)
}

/// Pure: the file's text → on. Anything but `{"kernelChecks":"on"}` is off
/// (never on by doubt).
pub fn choice_from(text: &str) -> bool {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    v["kernelChecks"].as_str() == Some("on")
}

/// The owner's setting (off with no file).
pub fn owner_on() -> bool {
    std::fs::read_to_string(choice_path()).map(|t| choice_from(&t)).unwrap_or(false)
}

/// Record the owner's setting (`by`: who, kept in the file), through a
/// temporary file and a rename, mode 0600.
pub fn set_owner_on(on: bool, by: &str) -> Result<(), String> {
    let path = choice_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let text = serde_json::json!({ "kernelChecks": if on { "on" } else { "off" }, "by": by, "at": at }).to_string();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))
}

/// The daemon's record of the default, under `~/.k2`.
pub const DEFAULT_FILE: &str = "agent-kernel-checks-default.json";

/// The daemon's record of the default: whether the default turned the
/// checks on (the status row then says "on by default") and when the one
/// owner notice went. It decides nothing: whether the checks are on
/// follows the root helper's record, and the owner's off is the helper's
/// `ownerOff`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultRecord {
    /// The default turned the checks on, and the owner hasn't turned them
    /// on or off since.
    #[serde(default)]
    pub on_by_default: bool,
    /// Unix seconds the owner notice was filed (once per server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_sent_at: Option<u64>,
}

fn default_path() -> std::path::PathBuf {
    crate::paths::k2_home().join(DEFAULT_FILE)
}

/// The record (empty with no file or an unreadable one).
pub fn default_record() -> DefaultRecord {
    std::fs::read_to_string(default_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Write the record (a temporary file and a rename, mode 0600).
pub fn set_default_record(r: &DefaultRecord) -> Result<(), String> {
    let path = default_path();
    let text = serde_json::to_vec(r).map_err(|e| format!("encode {}: {e}", path.display()))?;
    crate::fs_atomic::atomic_write_mode(&path, &text, 0o600).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Mark (or clear) "on by default", keeping when the notice went.
pub fn set_on_by_default(on: bool) -> Result<(), String> {
    let mut r = default_record();
    if r.on_by_default == on {
        return Ok(());
    }
    r.on_by_default = on;
    set_default_record(&r)
}

/// Set by the daemon: the root helper serves the checks (protocol 23 and
/// its flag) and its last answer said on and loaded (the helper's record,
/// not the setting file). Off until said.
static ASKING: AtomicBool = AtomicBool::new(false);

pub fn set_asking(on: bool) {
    ASKING.store(on, Ordering::SeqCst);
}

pub fn asking() -> bool {
    ASKING.load(Ordering::SeqCst)
}

/// Pure: does a session with this exec-helper plan get the `badge` flag?
/// Only when the daemon is asking, the plan puts the session in the device
/// mode, and the Unix-socket block enforces for it (`block_runs`: the
/// kernel supports the block here).
pub fn wants_badge(asking: bool, spec_json: &str, block_runs: bool) -> bool {
    if !asking || !block_runs {
        return false;
    }
    let Ok(spec) = serde_json::from_str::<serde_json::Value>(spec_json) else { return false };
    let (Ok(device), Ok(enforce)) = (serde_json::to_value(crate::agent_terminals::Mode::Device), serde_json::to_value(crate::agent_sockblock::Mode::Enforce)) else {
        return false;
    };
    spec["terminals"]["mode"] == device && spec["sockblock"]["mode"] == enforce
}

/// [`wants_badge`] for a spawn now.
pub fn wants_badge_now(spec_json: &str) -> bool {
    asking() && wants_badge(true, spec_json, crate::agent_sockblock::support().is_ok())
}

/// What each placement with the flag got, by `<ws>:<scope id>`: `Ok(())`
/// for "added", else the helper's reason.
static PLACED: Mutex<BTreeMap<String, Result<(), String>>> = Mutex::new(BTreeMap::new());

fn placed() -> std::sync::MutexGuard<'static, BTreeMap<String, Result<(), String>>> {
    PLACED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pure: the scope answer's `badge` → `Some(Ok)` added, `Some(Err(reason))`
/// off, `None` when the answer has none (not asked, or an older helper).
pub fn answer_of(v: &serde_json::Value) -> Option<Result<(), String>> {
    match v["badge"].as_str()? {
        "added" => Some(Ok(())),
        other => Some(Err(other.strip_prefix("off: ").unwrap_or(other).to_string())),
    }
}

/// Keep a placement's answer (`agent_scope::place`).
pub fn note_placement(ws: &str, id: &str, v: &serde_json::Value) {
    if let Some(a) = answer_of(v) {
        placed().insert(format!("{ws}:{id}"), a);
    }
}

/// A scope ended (or was emptied).
pub fn forget(ws: &str, id: &str) {
    placed().remove(&format!("{ws}:{id}"));
}

/// The checks were unloaded: no session has them now.
pub fn forget_all() {
    placed().clear();
}

/// (sessions enrolled, reasons of placements that asked and got none),
/// counting only the scopes in `live` (`<ws>:<id>`).
pub fn placement_counts(live: &[String]) -> (usize, BTreeMap<String, usize>) {
    let p = placed();
    let mut with = 0;
    let mut why: BTreeMap<String, usize> = BTreeMap::new();
    for k in live {
        match p.get(k) {
            Some(Ok(())) => with += 1,
            Some(Err(r)) => *why.entry(r.clone()).or_default() += 1,
            None => {}
        }
    }
    (with, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_on_is_on() {
        assert!(choice_from(r#"{"kernelChecks":"on","by":"owner"}"#));
        for t in [r#"{"kernelChecks":"off"}"#, r#"{"kernelChecks":true}"#, "{}", "", "on", r#"{"layout":"scopes"}"#] {
            assert!(!choice_from(t), "{t}");
        }
    }

    fn spec(terminals: &str, block: Option<&str>) -> String {
        let mut v = serde_json::json!({ "v": 1, "terminals": { "mode": terminals } });
        if let Some(m) = block {
            v["sockblock"] = serde_json::json!({ "mode": m });
        }
        v.to_string()
    }

    /// The flag needs the device mode AND the block enforcing (M6), and the
    /// daemon asking.
    #[test]
    fn the_flag_needs_the_device_mode_and_the_enforcing_block() {
        let device = serde_json::to_value(crate::agent_terminals::Mode::Device).unwrap();
        let shared = serde_json::to_value(crate::agent_terminals::Mode::Shared).unwrap();
        let (d, s) = (device.as_str().unwrap(), shared.as_str().unwrap());
        assert!(wants_badge(true, &spec(d, Some("enforce")), true));
        assert!(!wants_badge(false, &spec(d, Some("enforce")), true), "not asking");
        assert!(!wants_badge(true, &spec(d, Some("enforce")), false), "the block can't run here");
        assert!(!wants_badge(true, &spec(d, Some("record")), true), "the block in record");
        assert!(!wants_badge(true, &spec(d, None), true), "the block off");
        assert!(!wants_badge(true, &spec(s, Some("enforce")), true), "the shared mode");
        assert!(!wants_badge(true, "not json", true));
    }

    #[test]
    fn placements_are_counted_by_live_scope() {
        forget_all();
        note_placement("ws-a", "01", &serde_json::json!({ "badge": "added" }));
        note_placement("ws-a", "02", &serde_json::json!({ "badge": "off: no terminal" }));
        note_placement("ws-b", "03", &serde_json::json!({ "badge": "added" }));
        note_placement("ws-b", "04", &serde_json::json!({ "devices": "attached" }));
        let live = vec!["ws-a:01".to_string(), "ws-a:02".to_string(), "ws-b:04".to_string()];
        let (with, why) = placement_counts(&live);
        assert_eq!(with, 1, "ws-b:03 ended; ws-b:04 never asked");
        assert_eq!(why.get("no terminal"), Some(&1));
        forget("ws-a", "01");
        assert_eq!(placement_counts(&live).0, 0);
        forget_all();
    }
}
