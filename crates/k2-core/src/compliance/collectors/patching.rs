//! B-3e Patching (pack §4.5): `patch.k2_version`.
//!
//! TSC: CC7.1 (detect and fix vulnerabilities and configuration changes).
//!
//! Reads only the cached `latestKnown` (`~/.k2/update/latest-known.json`,
//! through the daemon's `handle_latest_known`). It never fetches: no
//! collector makes a network call (§3.1).

use std::sync::Arc;

use serde_json::{json, Value};

use super::common::{allow, collected, parse_version, s, DaemonReads, BOOT_ALLOW, DAY_MS, UPDATE_ALLOW};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};
use crate::product_name;

/// A cached check older than this reads unknown.
pub const MAX_CHECK_AGE_DAYS: i64 = 7;

pub const K2_VERSION: CheckDef = CheckDef {
    id: "patching.k2_version",
    area: Area::Patching,
    group: None,
    title: "Running the latest version or the one before",
    criteria: &["CC7.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("Update ", product_name!(), " in Settings → ", product_name!(), " Server."),
};

static CHECKS: [CheckDef; 1] = [K2_VERSION];

/// `patch.k2_version@1`
pub struct K2Version {
    reads: Arc<dyn DaemonReads>,
}

impl K2Version {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for K2Version {
    fn id(&self) -> &'static str {
        "patch.k2_version"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Patching
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CHECKS
    }

    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (boot, mut dropped) = allow("boot-status", &self.reads.boot_status()?, BOOT_ALLOW);
        let (update, d2) = allow("update-check", &self.reads.update_latest()?, UPDATE_ALLOW);
        dropped.extend(d2);
        let running = s(&boot, "version").or_else(|| s(&update, "current")).map(str::to_string);
        let latest = update.get("latestKnown").filter(|l| l.is_object()).map(|l| {
            json!({
                "version": l.get("version").cloned().unwrap_or(Value::Null),
                "checkedAtMs": l.get("checkedAt").and_then(Value::as_i64).map(|secs| secs * 1000),
                "previous": l.get("previous").cloned().unwrap_or(Value::Null),
            })
        });
        Ok(collected(
            json!({
                "running": running,
                "airgap": boot.pointer("/airgap/enabled").and_then(Value::as_bool).unwrap_or(false),
                "latestKnown": latest,
            }),
            "fn update_routes::handle_latest_known() latestKnown {version, checkedAt, previous} (cached; never fetches); /boot-status version, airgap.enabled",
            SourceKind::Function,
            "~/.k2/update/latest-known.json",
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![rule(facts, ctx.now_ms)]
    }
}

fn rule(facts: &Value, now_ms: i64) -> CheckResult {
    let id = K2_VERSION.id;
    let unknown = |why: String| CheckResult::server(id, Status::Unknown, why);
    if facts.get("airgap").and_then(Value::as_bool).unwrap_or(false) {
        return unknown("This server is air-gapped, so the latest version isn't known.".into());
    }
    let Some(running_s) = s(facts, "running") else {
        return unknown("The running version couldn't be read.".into());
    };
    let Some(latest) = facts.get("latestKnown").filter(|l| l.is_object()) else {
        return unknown("No update check is cached yet, so the latest version isn't known.".into());
    };
    let Some(latest_s) = s(latest, "version") else {
        return unknown("No update check is cached yet, so the latest version isn't known.".into());
    };
    match latest.get("checkedAtMs").and_then(Value::as_i64) {
        Some(at) if now_ms - at <= MAX_CHECK_AGE_DAYS * DAY_MS => {}
        Some(at) => {
            let days = (now_ms - at).max(0) / DAY_MS;
            return unknown(format!("The last update check was {days} days ago, so the latest version isn't known."));
        }
        None => return unknown("The cached update check has no date.".into()),
    }
    let (Some(run), Some(lat)) = (parse_version(running_s), parse_version(latest_s)) else {
        return unknown("A version number couldn't be read.".into());
    };
    if run >= lat {
        return CheckResult::server(id, Status::Pass, format!("Running {running_s}, the latest known version."));
    }
    if let Some(prev_s) = s(latest, "previous") {
        return match parse_version(prev_s) {
            Some(prev) if run >= prev => CheckResult::server(
                id,
                Status::Pass,
                format!("Running {running_s}; the latest is {latest_s} and the one before it is {prev_s}."),
            ),
            Some(_) => CheckResult::server(
                id,
                Status::Gap,
                format!("Running {running_s}; the latest is {latest_s}, and this is older than the one before it ({prev_s})."),
            ),
            None => unknown("A version number couldn't be read.".into()),
        };
    }
    if (run.0, run.1) != (lat.0, lat.1) {
        return unknown(format!(
            "Running {running_s}; the latest is {latest_s}, a newer release line, and the release before it isn't known."
        ));
    }
    if lat.2 - run.2 <= 1 {
        CheckResult::server(id, Status::Pass, format!("Running {running_s}; the latest is {latest_s}, one release ahead."))
    } else {
        CheckResult::server(id, Status::Gap, format!("Running {running_s}; the latest is {latest_s}, {} releases ahead.", lat.2 - run.2))
    }
}
