//! B-3g Availability (pack §4.7): `avail.capacity`, `avail.uptime`.
//!
//! TSC: A1.1 (capacity is monitored), A1.2.
//!
//! Uptime is self-reported by the server itself, so it never passes: an
//! external monitor is needed to prove it. The start time is read in the
//! daemon (C-6, B-8), never over HTTP.

use std::sync::Arc;

use serde_json::{json, Value};

use super::common::{allow, collected, dir_bytes, s, DaemonReads, BOOT_ALLOW};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};
use crate::disk_guard;
use crate::product_name;

/// Free space at or under this share of the volume is a gap.
pub const MIN_FREE_PCT: f64 = 20.0;
/// The reason `availability.uptime` always shows.
pub const UPTIME_REASON: &str = "Uptime is self-reported by this server. An external monitor is needed to prove it.";
/// The fix when disk alerts are off.
pub const ALERTS_OFF_FIX: &str = concat!("Turn disk alerts back on in Settings → ", product_name!(), " Server → Resources.");

pub const DISK_FREE: CheckDef = CheckDef {
    id: "availability.disk_free",
    area: Area::Availability,
    group: None,
    title: "Free disk space, with disk alerts on",
    criteria: &["A1.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Free up disk space or add storage.",
};
pub const UPTIME: CheckDef = CheckDef {
    id: "availability.uptime",
    area: Area::Availability,
    group: None,
    title: "Uptime is monitored from outside",
    criteria: &["A1.1", "A1.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Point an external uptime monitor at this server.",
};

static CAPACITY_CHECKS: [CheckDef; 1] = [DISK_FREE];
static UPTIME_CHECKS: [CheckDef; 1] = [UPTIME];

// ── avail.capacity ───────────────────────────────────────────────────

/// `avail.capacity@1`: free space on the volume holding `~/.k2`, the disk
/// guard's mode (`K2_DISK_GUARD` > `~/.k2/disk-guard.json` > the platform
/// default) and lines, and the size of `~/.k2/compliance/` (§2.6).
pub struct Capacity;

impl Collector for Capacity {
    fn id(&self) -> &'static str {
        "avail.capacity"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Availability
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CAPACITY_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let fs = disk_guard::probe(&ctx.k2_home)
            .ok_or_else(|| CollectError::new(ErrorCode::ReadFailed, "the disk holding the data folder couldn't be read"))?;
        // The guard's own file, read from this home; unreadable means defaults
        // (as `disk_guard::load_settings`).
        let saved: disk_guard::Settings = std::fs::read_to_string(ctx.k2_home.join(disk_guard::SETTINGS_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let env = std::env::var(disk_guard::ENV_MODE).ok();
        let (mode, source) = disk_guard::resolve_mode(env.as_deref(), saved.mode, disk_guard::Mode::platform_default());
        let denom = fs.used_bytes.saturating_add(fs.free_bytes);
        let free_pct = if denom == 0 { 0.0 } else { (fs.free_bytes as f64 * 1000.0 / denom as f64).round() / 10.0 };
        let store = ctx.k2_home.join(crate::compliance::DIR_NAME);
        Ok(collected(
            json!({
                "freeBytes": fs.free_bytes,
                "totalBytes": fs.total_bytes,
                "freePct": free_pct,
                "mode": mode.as_str(),
                "modeSource": source,
                "lines": saved.lines.to_json(),
                "complianceStoreBytes": dir_bytes(&store),
            }),
            "fn disk_guard::probe(~/.k2); fn disk_guard::resolve_mode(K2_DISK_GUARD, ~/.k2/disk-guard.json mode, platform default)",
            SourceKind::Function,
            "~/.k2/disk-guard.json, statvfs(~/.k2)",
            vec!["disk-guard.json updatedBy, updatedAt".into(), "mount point and device id".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = DISK_FREE.id;
        let Some(free) = facts.get("freePct").and_then(Value::as_f64) else {
            return vec![CheckResult::server(id, Status::Unknown, "Free disk space couldn't be read.")];
        };
        let mode = s(facts, "mode").unwrap_or("");
        if mode == "off" {
            return vec![CheckResult::server(id, Status::Gap, format!("Disk alerts are off. {free}% of the disk is free."))
                .with_fix(ALERTS_OFF_FIX)];
        }
        if free <= MIN_FREE_PCT {
            return vec![CheckResult::server(id, Status::Gap, format!("Only {free}% of the disk holding the data folder is free."))];
        }
        vec![CheckResult::server(id, Status::Pass, format!("{free}% of the disk is free; disk alerts are `{mode}`."))]
    }
}

// ── avail.uptime ─────────────────────────────────────────────────────

/// `avail.uptime@1`: the daemon's start time and instance id. Always
/// unknown (self-reported).
pub struct Uptime {
    reads: Arc<dyn DaemonReads>,
}

impl Uptime {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for Uptime {
    fn id(&self) -> &'static str {
        "avail.uptime"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Availability
    }
    fn checks(&self) -> &'static [CheckDef] {
        &UPTIME_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (boot, dropped) = match self.reads.boot_status() {
            Ok(b) => allow("boot-status", &b, BOOT_ALLOW),
            Err(_) => (json!({}), Vec::new()),
        };
        let started = ctx.daemon_started_at_ms.or_else(|| boot.get("startedAt").and_then(Value::as_i64));
        Ok(collected(
            json!({
                "startedAtMs": started,
                "uptimeMs": started.map(|t| (ctx.now_ms - t).max(0)),
                "instanceId": boot.get("instanceId").cloned().unwrap_or(Value::Null),
            }),
            "daemon start time (in-daemon, B-8 startedAt); /boot-status instanceId",
            SourceKind::Function,
            "/boot-status (in-daemon)",
            dropped,
            None,
        ))
    }

    fn evaluate(&self, _facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![CheckResult::server(UPTIME.id, Status::Unknown, UPTIME_REASON)]
    }
}
