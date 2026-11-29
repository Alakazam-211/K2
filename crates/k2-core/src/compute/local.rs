//! "This computer" (§16.1): the node machine's own K2 daemon reads the
//! node's status and writes the machine owner's word: pause / drain /
//! stop / resume and policy. It is never in the job path.
//!
//! The owner's word lives in the node's config dir (`/etc/k2-node`), which
//! `k2node` can't write (its jobs run as the same uid, so anything
//! `k2-node` could write a job could rewrite). The installer makes the
//! dir `root:k2nodectl 0775` and adds the enabling human to `k2nodectl`,
//! so this daemon (running as that human) writes the two files directly;
//! `k2-node` polls them. Status comes from `<home>/run/status.json`,
//! which `k2-node` writes.

use std::path::{Path, PathBuf};

use super::proto::frames::Control;
use crate::brand::CLI_NAME;

/// The node service's own file, as the installer writes it: the launchd
/// plist or the systemd unit (`K2_NODE_SERVICE_FILE` overrides, tests).
/// World-readable on both: nothing is run to find it.
pub fn service_file() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("K2_NODE_SERVICE_FILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    // A dev or test layout (the folder overrides) is never the machine's.
    if ["K2_NODE_HOME", "K2_NODE_CONFIG_DIR"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
        return None;
    }
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["/Library/LaunchDaemons/dev.k2.node.plist"]
    } else {
        &["/etc/systemd/system/k2-node.service", "/lib/systemd/system/k2-node.service", "/usr/lib/systemd/system/k2-node.service"]
    };
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// `--home` and `--config-dir` as the service runs the node (F6,
/// prd-compute-share-by-assign-v1 §11.2): from a plist's `<string>`
/// arguments or a unit's `ExecStart=` line (`--x value` or `--x=value`).
pub fn service_dirs(text: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let words: Vec<String> = if text.contains("<string>") {
        text.split("<string>").skip(1).filter_map(|w| w.split("</string>").next()).map(|w| w.trim().replace("&amp;", "&")).collect()
    } else {
        text.lines()
            .map(str::trim)
            .filter_map(|l| l.strip_prefix("ExecStart="))
            .flat_map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .collect()
    };
    let pick = |flag: &str| -> Option<PathBuf> {
        let eq = format!("{flag}=");
        words.iter().enumerate().find_map(|(i, w)| {
            if w == flag {
                words.get(i + 1).filter(|v| v.starts_with('/')).map(PathBuf::from)
            } else {
                w.strip_prefix(&eq).filter(|v| v.starts_with('/')).map(PathBuf::from)
            }
        })
    };
    (pick("--home"), pick("--config-dir"))
}

fn from_service() -> (Option<PathBuf>, Option<PathBuf>) {
    service_file().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| service_dirs(&t)).unwrap_or((None, None))
}

/// Node home: `K2_NODE_HOME` (tests and dev), else what the node service
/// runs with, else the default.
pub fn node_home() -> PathBuf {
    if let Some(p) = std::env::var_os("K2_NODE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if let (Some(h), _) = from_service() {
        return h;
    }
    if cfg!(target_os = "macos") {
        PathBuf::from("/var/k2node")
    } else {
        PathBuf::from("/var/lib/k2node")
    }
}

/// Node config dir: `K2_NODE_CONFIG_DIR`, else what the node service runs
/// with, else `/etc/k2-node`.
pub fn config_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("K2_NODE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    from_service().1.unwrap_or_else(|| PathBuf::from("/etc/k2-node"))
}

/// The page's one state for this computer (F6): never "not a compute
/// node" when the service or a config folder exists.
pub fn local_state(status: Option<&serde_json::Value>, unreadable: bool, installed: bool) -> &'static str {
    match status {
        Some(n) if n.get("state").and_then(|s| s.as_str()) == Some("unenrolled") => "installed_not_enrolled",
        Some(_) => "enrolled",
        None if unreadable => "unreadable",
        None if installed => "installed_not_enrolled",
        None => "not_installed",
    }
}

fn read_toml(p: &Path) -> Option<toml::Table> {
    std::fs::read_to_string(p).ok()?.parse::<toml::Table>().ok()
}

fn write_atomic(p: &Path, body: &str) -> Result<(), String> {
    let dir = p.parent().ok_or("no parent dir")?;
    if !dir.is_dir() {
        return Err(format!(
            "{} doesn't exist: this computer isn't a compute node (see {CLI_NAME} compute local enable)",
            dir.display()
        ));
    }
    let tmp = dir.join(format!(".{}.tmp-{}", p.file_name().and_then(|s| s.to_str()).unwrap_or("f"), std::process::id()));
    std::fs::write(&tmp, body).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!(
            "no permission to write {}: add yourself to the k2nodectl group (the installer does), or use sudo k2-node",
            dir.display()
        ),
        _ => format!("write {}: {e}", tmp.display()),
    })?;
    std::fs::rename(&tmp, p).map_err(|e| format!("replace {}: {e}", p.display()))
}

/// Everything the local status route shows.
pub fn status() -> serde_json::Value {
    let home = node_home();
    let cfg = config_dir();
    let service = service_file();
    let status_path = home.join("run/status.json");
    let (status, unreadable): (Option<serde_json::Value>, bool) = match std::fs::read_to_string(&status_path) {
        Ok(s) => (serde_json::from_str(&s).ok(), false),
        Err(e) => (None, e.kind() == std::io::ErrorKind::PermissionDenied),
    };
    let installed = cfg.is_dir() || service.is_some();
    let state = local_state(status.as_ref(), unreadable, installed);
    let control = read_toml(&cfg.join("control.toml"));
    let policy = read_toml(&cfg.join("policy.toml"));
    // The machine owner's remote-admin consent (admin.toml, root's, 0644):
    // `off` | `policy` | `full`; null when the executor was never set up.
    let remote_admin = read_toml(&cfg.join("admin.toml")).and_then(|t| t.get("remote_admin").and_then(|v| v.as_str()).map(str::to_string));
    serde_json::json!({
        "remoteAdmin": remote_admin,
        "installed": installed,
        "localState": state,
        "service": service.map(|p| p.display().to_string()),
        "unreadable": unreadable.then(|| serde_json::json!({
            "why": format!("this user can't read {}", status_path.display()),
            "fix": "Add yourself to the k2nodectl group, then sign out and in",
            "command": if cfg!(target_os = "macos") { "sudo dseditgroup -o edit -a \"$USER\" -t user k2nodectl" } else { "sudo usermod -aG k2nodectl \"$USER\"" },
        })),
        "home": home.display().to_string(),
        "configDir": cfg.display().to_string(),
        "node": status,
        "control": control.map(|t| serde_json::to_value(t).unwrap_or_default()),
        "policy": policy.map(|t| serde_json::to_value(t).unwrap_or_default()),
        "platform": platform(),
        "enrollResult": enroll_result(),
        "enrollRequestPending": cfg.join("enroll-request.toml").exists(),
    })
}

/// Write `control.toml`.
pub fn set_control(state: Control, by: &str) -> Result<(), String> {
    let by: String = by.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').take(64).collect();
    let body = format!("state = \"{}\"\nby = \"{}\"\nat = {}\n", state.as_str(), by, super::now());
    write_atomic(&config_dir().join("control.toml"), &body)
}

/// Policy keys this route may set, with their type.
const POLICY_KEYS: &[(&str, &str)] = &[
    ("cpu_cap_percent", "int"),
    ("mem_cap_gb", "int"),
    ("disk_budget_gb", "int"),
    ("disk_floor_gb", "int"),
    ("availability", "enum"),
    ("on_owner_return", "enum"),
    ("max_parallel", "int"),
    ("network", "enum"),
    ("repo_toolchains", "bool"),
    ("toolchain_budget_gb", "int"),
    ("tenant_git_access", "bool"),
    // prd-compute-blacksmith-class-v1 R2: idle cores for `--cpus N+M`.
    ("cpu_burst", "bool"),
];

fn enum_ok(key: &str, v: &str) -> bool {
    match key {
        "availability" => matches!(v, "always" | "idle" | "plugged_in" | "idle_and_plugged_in" | "window"),
        "on_owner_return" => matches!(v, "finish" | "pause_now"),
        "network" => matches!(v, "full" | "none"),
        _ => false,
    }
}

/// Merge `updates` into `policy.toml`. Unknown keys and bad values are
/// refused before anything is written.
pub fn set_policy(updates: &[(String, String)]) -> Result<toml::Table, String> {
    let p = config_dir().join("policy.toml");
    let mut t = read_toml(&p).unwrap_or_default();
    for (k, v) in updates {
        // 0.46.4's reserved gate slots are ignored since 0.46.5
        // (prd-compute-job-tiers-v1 §3.7).
        if k == "gate_reserved_slots" {
            return Err(format!("{}: {}", super::admin::codes::DEPRECATED_KEY, super::admin::GATE_RESERVED_DEPRECATED));
        }
        let Some((_, kind)) = POLICY_KEYS.iter().find(|(name, _)| name == k) else {
            return Err(format!("unknown policy key '{k}'"));
        };
        let val = match *kind {
            "bool" => match v.trim() {
                "true" | "on" | "yes" | "1" => toml::Value::Boolean(true),
                "false" | "off" | "no" | "0" => toml::Value::Boolean(false),
                _ => return Err(format!("{k} is true or false")),
            },
            "int" => {
                let n: i64 = v.trim().trim_end_matches(['%', 'G', 'g']).parse().map_err(|_| format!("{k} needs a number"))?;
                let max = if k == "cpu_cap_percent" { 100 } else { 1 << 20 };
                if n < 0 || n > max || (k == "cpu_cap_percent" && n == 0) {
                    return Err(format!("{k} is out of range"));
                }
                toml::Value::Integer(n)
            }
            _ => {
                let s = v.trim().replace('-', "_");
                if !enum_ok(k, &s) {
                    return Err(format!("{k} can't be '{v}'"));
                }
                if k == "network" && s == "none" && !local_node_enforces_network_none() {
                    return Err(network_none_refusal());
                }
                toml::Value::String(s)
            }
        };
        t.insert(k.clone(), val);
    }
    let body = toml::to_string(&t).map_err(|e| e.to_string())?;
    write_atomic(&p, &body)?;
    Ok(t)
}

/// Does this machine's node say it walls jobs off the network? Read from
/// its `run/status.json` (`network_none`, k2-node 0.46.3+). An older node
/// never writes it, so `none` stays refused there.
pub fn local_node_enforces_network_none() -> bool {
    std::fs::read_to_string(node_home().join("run/status.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("network_none").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// The refusal for `network = none`: `<code>: <sentence>`, so a caller can
/// read the stable code off the front.
pub fn network_none_refusal() -> String {
    use super::proto::refusal::{NETWORK_NONE_MESSAGE, NETWORK_NONE_NOT_ENFORCED};
    format!("{NETWORK_NONE_NOT_ENFORCED}: {NETWORK_NONE_MESSAGE}")
}

/// `linux` | `macos`.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// Spots in a home that jobs could read when the home is open to others.
pub const HOME_SPOTS: &[&str] = &[".ssh", crate::paths::HOME_DIR_NAME, ".env", ".config", ".aws", ".gnupg", "DevProjects", "Projects", "projects", "src", "code", "Documents", "Desktop"];

/// The home-folder check the enable sheet shows (§5.1 step 3): is the
/// human's home readable by other users (and so by jobs), and what's in it.
#[cfg(unix)]
pub fn home_check(home: &Path) -> Option<serde_json::Value> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(home).ok()?.permissions().mode() & 0o7777;
    let private = mode & 0o005 == 0;
    let readable: Vec<String> = if private {
        Vec::new()
    } else {
        HOME_SPOTS.iter().map(|s| home.join(s)).filter(|p| p.exists()).map(|p| p.display().to_string()).collect()
    };
    Some(serde_json::json!({
        "home": home.display().to_string(),
        "mode": format!("{mode:o}"),
        "private": private,
        "readable": readable,
    }))
}

/// No home check yet on Windows: the sheet has nothing to show until
/// k2-node runs there (pending k2-node Windows port).
#[cfg(not(unix))]
pub fn home_check(_home: &Path) -> Option<serde_json::Value> {
    None
}

/// Ask the running node to enroll itself (`enroll-request.toml` in the
/// config dir; `k2-node` reads it within seconds). Exactly one of
/// `enroll` (a code) or `ticket`. Returns the request id.
pub fn write_enroll_request(
    controller: &str,
    enroll: Option<&str>,
    ticket: Option<&str>,
    name: &str,
    by: &str,
) -> Result<String, String> {
    if enroll.is_some() == ticket.is_some() {
        return Err("pass an enroll code or a ticket".into());
    }
    if !super::enroll::valid_name(name) {
        return Err("node names are 1–32 of a-z, 0-9 and '-'".into());
    }
    if !(controller.starts_with("https://") || controller.starts_with("http://")) || controller.contains(['"', '\n', '\\']) {
        return Err("controller must be an http(s) URL".into());
    }
    let id = format!("k2-{}", super::proto::crypto::random_id()?);
    let mut t = toml::Table::new();
    t.insert("id".into(), toml::Value::String(id.clone()));
    t.insert("controller".into(), toml::Value::String(controller.trim_end_matches('/').to_string()));
    if let Some(e) = enroll {
        t.insert("enroll".into(), toml::Value::String(e.trim().to_string()));
    }
    if let Some(tk) = ticket {
        t.insert("ticket".into(), toml::Value::String(tk.trim().to_string()));
    }
    t.insert("name".into(), toml::Value::String(name.to_string()));
    let by: String = by.chars().filter(|c| !c.is_control()).take(64).collect();
    t.insert("requested_by".into(), toml::Value::String(by));
    t.insert("requested_at".into(), toml::Value::Integer(super::now()));
    let body = toml::to_string(&t).map_err(|e| e.to_string())?;
    // 0644: the node user reads it (it isn't in k2nodectl); it is
    // single-use and removed once the node answers.
    let p = config_dir().join("enroll-request.toml");
    write_atomic(&p, &body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644));
    }
    Ok(id)
}

/// The machine owner's approved system packages (`/etc/k2-node-packages.toml`,
/// root-owned; `K2_NODE_PACKAGES_FILE` overrides for tests).
pub fn approved_packages() -> Vec<String> {
    let p = std::env::var_os("K2_NODE_PACKAGES_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/k2-node-packages.toml"));
    read_toml(&p)
        .and_then(|t| t.get("approved").and_then(|a| a.as_array()).cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// The node's answer to a request (`run/enroll-result.json`).
pub fn enroll_result() -> Option<serde_json::Value> {
    let s = std::fs::read_to_string(node_home().join("run/enroll-result.json")).ok()?;
    serde_json::from_str(&s).ok()
}

/// Remove the request file once answered (best effort).
pub fn clear_enroll_request() {
    let _ = std::fs::remove_file(config_dir().join("enroll-request.toml"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_dirs(f: impl FnOnce(&Path, &Path)) {
        // The one env lock (re-entrant), held for the whole test.
        let _env = crate::test_env::lock();
        let base = std::env::temp_dir().join(format!("k2-compute-local-{}-{}", std::process::id(), super::super::now()));
        let home = base.join("home");
        let cfg = base.join("etc");
        std::fs::create_dir_all(home.join("run")).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        {
            let _home = crate::test_env::EnvVar::set("K2_NODE_HOME", &home);
            let _cfg = crate::test_env::EnvVar::set("K2_NODE_CONFIG_DIR", &cfg);
            f(&home, &cfg);
        }
        let _ =std::fs::remove_dir_all(&base);
    }

    #[test]
    fn control_and_policy_round_trip_through_status() {
        with_dirs(|home, cfg| {
            std::fs::write(home.join("run/status.json"), r#"{"state":"online","name":"mini-1"}"#).unwrap();
            set_control(Control::Paused, "rosson\"evil").unwrap();
            let c = std::fs::read_to_string(cfg.join("control.toml")).unwrap();
            let t: toml::Table = c.parse().unwrap();
            assert_eq!(t["state"].as_str(), Some("paused"));
            assert_eq!(t["by"].as_str(), Some("rossonevil"), "quotes can't break the file");
            let p = set_policy(&[("cpu_cap_percent".into(), "60%".into()), ("availability".into(), "plugged-in".into())]).unwrap();
            assert_eq!(p["cpu_cap_percent"].as_integer(), Some(60));
            assert_eq!(p["availability"].as_str(), Some("plugged_in"));
            assert!(set_policy(&[("foreign_locks".into(), "x".into())]).is_err(), "only listed keys");
            assert!(set_policy(&[("cpu_cap_percent".into(), "0".into())]).is_err());
            assert!(set_policy(&[("availability".into(), "sometimes".into())]).is_err());
            let before = std::fs::read_to_string(cfg.join("policy.toml")).unwrap();
            let e = set_policy(&[("cpu_cap_percent".into(), "50".into()), ("network".into(), "none".into())]).unwrap_err();
            assert!(e.starts_with("network_none_not_enforced_yet: network = none isn't enforced on this node"), "{e}");
            assert_eq!(std::fs::read_to_string(cfg.join("policy.toml")).unwrap(), before, "nothing written");
            set_policy(&[("network".into(), "full".into())]).unwrap();
            let s = status();
            assert_eq!(s["installed"], true);
            assert_eq!(s["node"]["state"], "online");
            assert_eq!(s["control"]["state"], "paused");
            assert_eq!(s["policy"]["cpu_cap_percent"], 60);
        });
    }

    /// A walled local node (k2-node 0.46.3+ writes `network_none: true`)
    /// may be set to `network = none`; an older one (field absent or
    /// false) stays refused.
    #[test]
    fn network_none_follows_what_the_local_node_enforces() {
        with_dirs(|home, cfg| {
            std::fs::write(home.join("run/status.json"), r#"{"state":"online","network_none":false}"#).unwrap();
            let e = set_policy(&[("network".into(), "none".into())]).unwrap_err();
            assert!(e.starts_with("network_none_not_enforced_yet:"), "{e}");
            std::fs::write(home.join("run/status.json"), r#"{"state":"online","network_none":true}"#).unwrap();
            let p = set_policy(&[("network".into(), "none".into())]).unwrap();
            assert_eq!(p["network"].as_str(), Some("none"));
            let t: toml::Table = std::fs::read_to_string(cfg.join("policy.toml")).unwrap().parse().unwrap();
            assert_eq!(t["network"].as_str(), Some("none"));
        });
    }

    #[test]
    fn enroll_requests_round_trip_and_home_check_reports_open_homes() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        with_dirs(|home, cfg| {
            let id = write_enroll_request("https://rosson.k2.dev/", Some("ABCDE-FGHJK.0123456789abcdef"), None, "mini-1", "rosson").unwrap();
            let p = cfg.join("enroll-request.toml");
            // 0644 so the node user reads it: Unix file modes.
            #[cfg(unix)]
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o644);
            let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
            assert_eq!(t["id"].as_str(), Some(id.as_str()));
            assert_eq!(t["controller"].as_str(), Some("https://rosson.k2.dev"));
            assert_eq!(t["enroll"].as_str(), Some("ABCDE-FGHJK.0123456789abcdef"));
            assert!(t.get("ticket").is_none());
            assert_eq!(status()["enrollRequestPending"], true);
            assert!(write_enroll_request("https://x.k2.dev", Some("a"), Some("b"), "n", "x").is_err(), "one credential only");
            assert!(write_enroll_request("https://x.k2.dev", None, None, "n", "x").is_err());
            assert!(write_enroll_request("ftp://x", Some("a"), None, "n", "x").is_err());
            assert!(write_enroll_request("https://x\"\n", Some("a"), None, "n", "x").is_err());
            assert!(write_enroll_request("https://x.k2.dev", Some("a"), None, "Bad Name", "x").is_err());
            std::fs::write(home.join("run/enroll-result.json"), format!(r#"{{"id":"{id}","ok":true,"sas":"123 456"}}"#)).unwrap();
            assert_eq!(status()["enrollResult"]["sas"], "123 456");
            clear_enroll_request();
            assert_eq!(status()["enrollRequestPending"], false);

            let h = home.join("human");
            std::fs::create_dir_all(h.join(".ssh")).unwrap();
            #[cfg(unix)]
            {
                std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o755)).unwrap();
                let c = home_check(&h).unwrap();
                assert_eq!(c["private"], false);
                assert_eq!(c["mode"], "755");
                assert_eq!(c["readable"][0], h.join(".ssh").display().to_string());
                std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o700)).unwrap();
                let c = home_check(&h).unwrap();
                assert_eq!(c["private"], true);
                assert_eq!(c["readable"].as_array().unwrap().len(), 0);
            }
            // pending k2-node Windows port: no home check to show yet.
            #[cfg(windows)]
            assert!(home_check(&h).is_none());
        });
    }

    /// F6 (R-F6): the node is found where its service says, a status file
    /// this user can't read is "unreadable" with the fix, and an installed
    /// node is never "not a compute node".
    #[test]
    fn this_computer_finds_the_real_node() {
        let plist = "<plist><dict><key>ProgramArguments</key><array>\n<string>/usr/local/bin/k2-node</string>\n<string>run</string>\n<string>--home</string>\n<string>/opt/k2n/home</string>\n<string>--config-dir</string>\n<string>/opt/k2n/etc</string>\n</array></dict></plist>";
        assert_eq!(service_dirs(plist), (Some(PathBuf::from("/opt/k2n/home")), Some(PathBuf::from("/opt/k2n/etc"))));
        let unit = "[Service]\nUser=k2node\nExecStart=/usr/local/bin/k2-node run --home=/srv/node --config-dir /srv/node-etc\n";
        assert_eq!(service_dirs(unit), (Some(PathBuf::from("/srv/node")), Some(PathBuf::from("/srv/node-etc"))));
        assert_eq!(service_dirs("ExecStart=/bin/k2-node run --home relative"), (None, None), "only absolute paths");
        let on = serde_json::json!({"state": "online"});
        let un = serde_json::json!({"state": "unenrolled"});
        assert_eq!(local_state(Some(&on), false, true), "enrolled");
        assert_eq!(local_state(Some(&un), false, true), "installed_not_enrolled");
        assert_eq!(local_state(None, true, true), "unreadable");
        assert_eq!(local_state(None, false, true), "installed_not_enrolled", "never not a node when it is installed");
        assert_eq!(local_state(None, false, false), "not_installed");
        // A node set up by hand with its own folders: the service file
        // leads to them (no env overrides).
        let _env = crate::test_env::lock();
        let base = std::env::temp_dir().join(format!("k2-compute-local-svc-{}-{}", std::process::id(), super::super::now()));
        let (home, cfg) = (base.join("nodehome"), base.join("nodeetc"));
        std::fs::create_dir_all(home.join("run")).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(home.join("run/status.json"), r#"{"state":"online","name":"hand-1"}"#).unwrap();
        let svc = base.join("k2-node.service");
        std::fs::write(&svc, format!("ExecStart=/x/k2-node run --home {} --config-dir {}\n", home.display(), cfg.display())).unwrap();
        {
            let _h = crate::test_env::EnvVar::remove("K2_NODE_HOME");
            let _c = crate::test_env::EnvVar::remove("K2_NODE_CONFIG_DIR");
            let _s = crate::test_env::EnvVar::set("K2_NODE_SERVICE_FILE", &svc);
            let v = status();
            assert_eq!((v["localState"].as_str(), v["node"]["name"].as_str(), v["installed"].as_bool()), (Some("enrolled"), Some("hand-1"), Some(true)), "{v}");
            assert_eq!(v["home"], home.display().to_string());
            // Gone status file, service still there: installed, not "not a node".
            std::fs::remove_file(home.join("run/status.json")).unwrap();
            assert_eq!(status()["localState"], "installed_not_enrolled");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn writing_without_a_config_dir_says_not_a_node() {
        with_dirs(|_, cfg| {
            std::fs::remove_dir_all(cfg).unwrap();
            let e = set_control(Control::Paused, "x").unwrap_err();
            assert!(e.contains("isn't a compute node"), "{e}");
            assert_eq!(status()["installed"], false);
        });
    }
}
