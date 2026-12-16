//! Node health facts (`prd-k2-node-admin-v1` §10.1). Collected by the
//! unprivileged node (none need root), sent as a `health` frame every
//! 5 minutes and on change, ≤ [`MAX_HEALTH_BYTES`]. No floats: loads are
//! in thousandths. A fact the node couldn't read is `None`, never a
//! made-up default.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Cap on one `health` frame's JSON.
pub const MAX_HEALTH_BYTES: usize = 16 * 1024;
/// Cadence when nothing changed.
pub const HEALTH_SECS: u64 = 300;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub at: i64,
    pub boot_id: String,
    pub uptime_secs: Option<u64>,
    /// 1/5/15-minute load average × 1000.
    pub load_milli: Option<[u64; 3]>,
    pub cores: u64,
    pub mem_total_bytes: u64,
    pub mem_available_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    /// `normal` | `warn` | `critical` (macOS pressure level, Linux PSI).
    pub memory_pressure: Option<String>,
    pub disks: Vec<DiskFact>,
    pub updates: Option<Updates>,
    pub sleep: Option<Sleep>,
    pub power: Power,
    pub thermal: Option<Thermal>,
    /// `on` | `off` | `unknown` (macOS `fdesetup status`; Linux: `luks` when
    /// /etc/crypttab lists a volume).
    pub disk_encryption: Option<String>,
    pub os: OsFact,
    pub executor: ExecutorFact,
    /// Jobs that look stuck (S9): no output and no CPU for a while. An
    /// alert, never a kill.
    #[serde(default)]
    pub stuck_jobs: Vec<StuckJob>,
    /// How jobs are walled from the node and the people on the machine
    /// (0.46.3). `None` from older nodes: no wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<SecurityFact>,
    /// Facts that failed to read and why (short codes).
    #[serde(default)]
    pub errors: BTreeMap<String, String>,
    /// Protocol 7 (prd-compute-self-serve-environments §10): the package
    /// manager's upkeep facts. `None` from older nodes and Macs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<PkgHealth>,
    /// 0.46.16: processes of the job user that look like a job's (they
    /// carry `K2_COMPUTE_JOB` or a path under the node's job roots) and
    /// that no live job owns. A report for a person, never a kill. `None`
    /// from older nodes; `Some` with count 0 when the check found none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leftovers: Option<Leftovers>,
}

/// Cap on [`Leftovers::procs`] (the count says how many in all).
pub const MAX_LEFTOVER_PROCS: usize = 8;

/// The node's leftover-process check (see [`Health::leftovers`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leftovers {
    pub count: u32,
    /// The oldest first, at most [`MAX_LEFTOVER_PROCS`].
    #[serde(default)]
    pub procs: Vec<LeftoverProc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftoverProc {
    pub pid: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
    /// Its command line, cut short.
    pub cmd: String,
    /// The `K2_COMPUTE_JOB` it carries: the job that left it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
}

/// What K2 knows about the node's package manager (§10). K2 refreshes a
/// stale apt or zypper index itself; a full OS upgrade and a reboot stay
/// the owner's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PkgHealth {
    /// `apt` | `dnf` | `pacman` | `zypper`.
    pub manager: String,
    /// Seconds since the package index (or pacman's sync database) changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_age_secs: Option<u64>,
    /// The last install found the database out of date and K2 won't sync it
    /// alone (Arch: a full upgrade first). The owner runs the upgrade.
    #[serde(default)]
    pub index_stale: bool,
    /// The manager's signature check is off: K2 installs nothing.
    #[serde(default)]
    pub signing_off: bool,
    /// A distro wrapper the owner should upgrade with (`omarchy-update`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
}

/// The job wall and the machine's open home folders (`k2 compute node
/// health` shows the warnings).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityFact {
    /// [`WALL_JOB_USER`] | [`WALL_SEATBELT`] | [`WALL_NONE`].
    pub wall: String,
    /// The user jobs run as (`k2job` on Linux; the node user otherwise).
    pub job_user: Option<String>,
    /// The node enforces `network = "none"`.
    pub network_none: bool,
    /// Home folders other users can read. Without a wall a job can read
    /// what's readable by everyone there; fix: `sudo k2-node admin homes
    /// --fix` at the machine, or the owner-approved `homes.private` verb.
    #[serde(default)]
    pub open_homes: Vec<String>,
    /// Why the wall is down or partial, in a sentence each.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Linux: jobs run as `k2job` in a sandboxed transient systemd unit.
pub const WALL_JOB_USER: &str = "job_user";
/// macOS: jobs run under a Seatbelt (sandbox-exec) deny profile.
pub const WALL_SEATBELT: &str = "seatbelt";
/// No wall: jobs run as the node user (older nodes, or the wall isn't set up).
pub const WALL_NONE: &str = "none";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskFact {
    /// `root`, `node_home`, …
    pub name: String,
    pub path: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Updates {
    pub pending: Option<u32>,
    pub security: Option<u32>,
    pub reboot_required: Option<bool>,
    /// Unix seconds of the check (the list is cached; daily).
    pub checked_at: i64,
    /// `apt` | `dnf` | `pacman` | `zypper` | `softwareupdate`.
    pub source: String,
}

/// Sleep settings. macOS: `pmset -g` values in minutes (0 = never) and
/// 0/1 switches. Linux: whether the sleep targets are masked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sleep {
    pub sleep: Option<i64>,
    pub disksleep: Option<i64>,
    pub displaysleep: Option<i64>,
    pub womp: Option<i64>,
    pub autorestart: Option<i64>,
    pub powernap: Option<i64>,
    pub standby: Option<i64>,
    /// Linux: `sleep.target` and `suspend.target` both masked.
    pub targets_masked: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    pub has_battery: bool,
    pub on_battery: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thermal {
    /// macOS `CPU_Speed_Limit` (100 = no throttling).
    pub cpu_speed_limit: Option<u32>,
    /// Hottest Linux thermal zone, milli-°C.
    pub max_zone_milli_c: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsFact {
    pub name: String,
    pub version: String,
    pub kernel: String,
    pub arch: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutorFact {
    pub reachable: bool,
    pub version: Option<String>,
    pub remote_admin: Option<String>,
    #[serde(default)]
    pub approval_key_fps: Vec<String>,
    pub auto_update: Option<String>,
    /// Last self-update outcome the executor recorded.
    pub last_update: Option<String>,
    /// `wall.enable` changed the wall's files and k2-node hasn't restarted
    /// onto them yet (root's flag; 0.46.4). Off the wire when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wall_restart_pending: bool,
    /// The controller fingerprint root's admin.toml pins (0.47.6). The
    /// owner server compares it with its own to say "needs one-time pin"
    /// before a remote admin command or update is refused. `None` from
    /// older nodes (and when root pins none); off the wire when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_fp: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StuckJob {
    pub job_id: String,
    pub generation: u32,
    pub quiet_secs: u64,
}

impl Health {
    /// Encoded size check (the frame cap).
    pub fn fits(&self) -> bool {
        serde_json::to_vec(self).map(|v| v.len() <= MAX_HEALTH_BYTES).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_health_is_small_and_round_trips() {
        let h = Health { boot_id: "b".into(), cores: 8, ..Default::default() };
        assert!(h.fits());
        let back: Health = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(back, h);
        // Canonical JSON works (no floats anywhere).
        assert!(crate::canonical::to_string(&h).is_ok());
    }

    /// Mixed fleet: an older node's health (no `security`) still parses,
    /// and a newer node's extra field doesn't break a reader that only
    /// knows the old fields (no `deny_unknown_fields` on `Health`).
    #[test]
    fn security_fact_is_optional_both_ways() {
        let old = r#"{"at":1,"boot_id":"b","uptime_secs":null,"load_milli":null,"cores":4,"mem_total_bytes":1,
            "mem_available_bytes":null,"swap_used_bytes":null,"memory_pressure":null,"disks":[],"updates":null,
            "sleep":null,"power":{"has_battery":false,"on_battery":false},"thermal":null,"disk_encryption":null,
            "os":{"name":"","version":"","kernel":"","arch":""},"executor":{"reachable":false,"version":null,
            "remote_admin":null,"auto_update":null,"last_update":null}}"#;
        let h: Health = serde_json::from_str(old).unwrap();
        assert_eq!(h.security, None);
        assert!(!serde_json::to_string(&h).unwrap().contains("security"), "absent stays absent on the wire");
        let mut v: serde_json::Value = serde_json::from_str(old).unwrap();
        v["security"] = serde_json::json!({"wall": WALL_JOB_USER, "job_user": "k2job", "network_none": true, "open_homes": ["/home/a"], "notes": []});
        v["something_newer"] = serde_json::json!(1);
        let h: Health = serde_json::from_value(v).unwrap();
        let s = h.security.unwrap();
        assert_eq!((s.wall.as_str(), s.network_none, s.open_homes.len()), (WALL_JOB_USER, true, 1));
    }

    /// 0.47.6: the executor's pinned controller rides `executor` as an
    /// optional field. An older node omits it (`None`), `None` stays off
    /// the wire, and `Some` round-trips.
    #[test]
    fn executor_controller_fp_is_optional_both_ways() {
        let old = r#"{"reachable":true,"version":"0.47.5","remote_admin":"full","approval_key_fps":[],"auto_update":"follow","last_update":null}"#;
        let e: ExecutorFact = serde_json::from_str(old).unwrap();
        assert_eq!(e.controller_fp, None);
        assert!(!serde_json::to_string(&e).unwrap().contains("controller_fp"), "absent stays absent on the wire");
        let with = ExecutorFact { reachable: true, controller_fp: Some("ab".repeat(32)), ..Default::default() };
        let text = serde_json::to_string(&with).unwrap();
        assert!(text.contains("\"controller_fp\""), "{text}");
        let back: ExecutorFact = serde_json::from_str(&text).unwrap();
        assert_eq!(back, with);
    }
}
