//! B-3d Backups (pack §4.4): `backup.status`, `backup.drills`.
//!
//! TSC: A1.2 (backup and recovery infrastructure), A1.3 (recovery plan
//! testing), CC9.1.
//!
//! The source, `GET /cli/backup/status`, isn't on any build yet (K2 Q23),
//! so both checks read unknown with the pack's reason and fix. The rules
//! for the proposed shape are written when the backup lane lands it.

use serde_json::{json, Value};

use super::common::collected;
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};
use crate::product_name;

/// The fix both checks show while the source is missing (T-BAK-1).
pub const ENROL_FIX: &str = "Ask your provider to enrol this server in backups.";
/// The reason both checks show while the source is missing.
pub const NO_SOURCE_REASON: &str = concat!(product_name!(), " can't read backup status on this build.");

pub const SNAPSHOT_FRESH: CheckDef = CheckDef {
    id: "backups.snapshot_fresh",
    area: Area::Backups,
    group: None,
    title: "Recent off-box, append-only backup",
    criteria: &["A1.2", "CC9.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: ENROL_FIX,
};
pub const RESTORE_DRILL: CheckDef = CheckDef {
    id: "backups.restore_drill",
    area: Area::Backups,
    group: None,
    title: "Restore drills in the last 90 days",
    criteria: &["A1.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: ENROL_FIX,
};

static STATUS_CHECKS: [CheckDef; 1] = [SNAPSHOT_FRESH];
static DRILLS_CHECKS: [CheckDef; 1] = [RESTORE_DRILL];

fn no_source() -> Collected {
    collected(
        json!({"sourceOnThisBuild": false}),
        "route GET /cli/backup/status (not on this build)",
        SourceKind::Route,
        "/cli/backup/status",
        Vec::new(),
        None,
    )
}

fn unknown(check: &'static str) -> Vec<CheckResult> {
    vec![CheckResult::server(check, Status::Unknown, NO_SOURCE_REASON).with_fix(ENROL_FIX)]
}

/// `backup.status@1`
pub struct Snapshot;

impl Collector for Snapshot {
    fn id(&self) -> &'static str {
        "backup.status"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Backups
    }
    fn checks(&self) -> &'static [CheckDef] {
        &STATUS_CHECKS
    }
    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        Ok(no_source())
    }
    fn evaluate(&self, _facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        unknown(SNAPSHOT_FRESH.id)
    }
}

/// `backup.drills@1`
pub struct Drills;

impl Collector for Drills {
    fn id(&self) -> &'static str {
        "backup.drills"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Backups
    }
    fn checks(&self) -> &'static [CheckDef] {
        &DRILLS_CHECKS
    }
    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        Ok(no_source())
    }
    fn evaluate(&self, _facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        unknown(RESTORE_DRILL.id)
    }
}
