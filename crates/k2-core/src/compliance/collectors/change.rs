//! B-3b Change (pack §4.2): `change.update_verify`, `change.packages`,
//! `change.deploys`.
//!
//! TSC: CC6.8 (prevent or detect unauthorised software), CC8.1 (changes
//! are authorised, tested, approved and recorded).
//!
//! `update_verifications` (B-6) lives in `k2.db`, which an unfenced agent
//! can write, so its evidence is self-reported while any agent is unfenced
//! (§3.6). In the Change area the label shows and the status is kept.

use std::sync::Arc;

use serde_json::{json, Value};

use super::common::{allow, collected, db_err, fence_facts_from_db, s, table_exists, DaemonReads, BOOT_ALLOW, UPDATE_ALLOW};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, SELF_REPORTED_RECORD};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};
use crate::product_name;
use crate::update_verifications as uv;

pub const BINARY_VERIFIED: CheckDef = CheckDef {
    id: "change.binary_verified",
    area: Area::Change,
    group: None,
    title: "The running version's signature check is on record",
    criteria: &["CC6.8", "CC8.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("Update ", product_name!(), " through Settings → ", product_name!(), " Server → Update so the signature check is recorded."),
};
pub const SIGNED_PACKAGES: CheckDef = CheckDef {
    id: "change.signed_packages",
    area: Area::Change,
    group: None,
    title: "Installed and updated through a signed path",
    criteria: &["CC6.8"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("Install ", product_name!(), " from the signed updater."),
};
pub const DEPLOY_CHAIN: CheckDef = CheckDef {
    id: "change.deploy_chain",
    area: Area::Change,
    group: None,
    title: "The deploy record verifies",
    criteria: &["CC8.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("The deploy record is broken. Tell ", product_name!(), " support; don't redeploy until it's checked."),
};

static VERIFY_CHECKS: [CheckDef; 1] = [BINARY_VERIFIED];
static PACKAGES_CHECKS: [CheckDef; 1] = [SIGNED_PACKAGES];
static DEPLOYS_CHECKS: [CheckDef; 1] = [DEPLOY_CHAIN];

/// The bundled-app detail line (Steward 11-25, SQ-11).
pub const CODESIGN_OK_REASON: &str = "App signature verified on this Mac. That shows the app is genuine, not that this update was authorised. The update's own signature check ran in the app's updater and isn't on record here.";
/// No record for the running version.
pub const NO_RECORD_REASON: &str =
    "No signature check is on record for this version. It was installed before records were kept, or by another path.";

const VERIFY_SQL: &str = "SELECT id, version, source, result, sig_key_id, started_by, verified_at, applied_at, install_kind \
     FROM update_verifications WHERE version = ?1 ORDER BY id DESC LIMIT 1";

// ── change.update_verify ─────────────────────────────────────────────

/// `change.update_verify@1`: the latest B-6 record for the running version.
pub struct UpdateVerify {
    reads: Arc<dyn DaemonReads>,
}

impl UpdateVerify {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for UpdateVerify {
    fn id(&self) -> &'static str {
        "change.update_verify"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Change
    }
    fn checks(&self) -> &'static [CheckDef] {
        &VERIFY_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (boot, dropped) = allow("boot-status", &self.reads.boot_status()?, BOOT_ALLOW);
        let version = s(&boot, "version").unwrap_or("").to_string();
        let conn = ctx.open_k2_db()?;
        let exists = table_exists(&conn, "update_verifications")?;
        let record = if exists && !version.is_empty() {
            let mut st = conn.prepare(VERIFY_SQL).map_err(db_err)?;
            let mut rows = st.query([version.as_str()]).map_err(db_err)?;
            match rows.next().map_err(db_err)? {
                Some(r) => Some(json!({
                    "id": r.get::<_, i64>(0).map_err(db_err)?,
                    "version": r.get::<_, String>(1).map_err(db_err)?,
                    "source": r.get::<_, String>(2).map_err(db_err)?,
                    "result": r.get::<_, String>(3).map_err(db_err)?,
                    "sigKeyId": r.get::<_, Option<String>>(4).map_err(db_err)?,
                    "startedBy": r.get::<_, Option<String>>(5).map_err(db_err)?,
                    "verifiedAt": r.get::<_, i64>(6).map_err(db_err)?,
                    "appliedAt": r.get::<_, Option<i64>>(7).map_err(db_err)?,
                    "installKind": r.get::<_, String>(8).map_err(db_err)?,
                })),
                None => None,
            }
        } else {
            None
        };
        drop(conn);
        let fence = fence_facts_from_db(ctx);
        Ok(collected(
            json!({
                "runningVersion": version,
                "tableExists": exists,
                "record": record,
                "anyAgentUnfenced": fence["anyAgentUnfenced"],
                "fenceReadable": fence["fenceReadable"],
            }),
            format!("{VERIFY_SQL} (?1 = /boot-status version)"),
            SourceKind::Table,
            "k2.db:update_verifications",
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = BINARY_VERIFIED.id;
        let self_reported = facts.get("anyAgentUnfenced").and_then(Value::as_bool).unwrap_or(true);
        let version = s(facts, "runningVersion").unwrap_or("");
        let (status, reason) = if !facts.get("tableExists").and_then(Value::as_bool).unwrap_or(false) || version.is_empty() {
            (Status::Unknown, NO_RECORD_REASON.to_string())
        } else {
            match facts.get("record").filter(|r| r.is_object()) {
                None => (Status::Unknown, NO_RECORD_REASON.to_string()),
                Some(r) => {
                    let source = s(r, "source").unwrap_or("");
                    let result = s(r, "result").unwrap_or("");
                    let applied = r.get("appliedAt").and_then(Value::as_i64).is_some();
                    match (source, result) {
                        (uv::SOURCE_START_JOB, uv::RESULT_OK) if applied => {
                            let key = s(r, "sigKeyId").map(|k| format!(" (key {k})")).unwrap_or_default();
                            (Status::Pass, format!("The update's signature check passed for {version}{key} and the update was applied."))
                        }
                        (uv::SOURCE_START_JOB, uv::RESULT_OK) => (
                            Status::Unknown,
                            format!("A signature check passed for {version}, but the update isn't marked as applied."),
                        ),
                        (uv::SOURCE_START_JOB, uv::RESULT_BAD_SIG | uv::RESULT_NO_SIG | uv::RESULT_SHA_MISMATCH | uv::RESULT_DOWNLOAD_FAILED) => (
                            Status::Gap,
                            format!("The latest signature check for {version} failed ({result})."),
                        ),
                        (uv::SOURCE_APP_UPDATER, uv::RESULT_CODESIGN_OK) => (Status::Unknown, CODESIGN_OK_REASON.to_string()),
                        (uv::SOURCE_APP_UPDATER, uv::RESULT_CODESIGN_FAILED) => {
                            (Status::Gap, "The app's signature check failed on this Mac.".to_string())
                        }
                        (uv::SOURCE_APP_UPDATER, uv::RESULT_CODESIGN_ERROR) => {
                            (Status::Unknown, "The app's signature couldn't be checked on this Mac.".to_string())
                        }
                        _ => (Status::Unknown, "The signature record has a result this check doesn't know.".to_string()),
                    }
                }
            }
        };
        let reason = if self_reported { format!("{reason} {SELF_REPORTED_RECORD}") } else { reason };
        vec![CheckResult::server(id, status, reason).with_self_reported(self_reported)]
    }
}

// ── change.packages ──────────────────────────────────────────────────

/// `change.packages@1`: the install kind from the cached update check.
pub struct Packages {
    reads: Arc<dyn DaemonReads>,
}

impl Packages {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for Packages {
    fn id(&self) -> &'static str {
        "change.packages"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Change
    }
    fn checks(&self) -> &'static [CheckDef] {
        &PACKAGES_CHECKS
    }

    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (update, dropped) = allow("update-check", &self.reads.update_latest()?, UPDATE_ALLOW);
        Ok(collected(
            json!({"installKind": update.get("installKind").cloned().unwrap_or(Value::Null)}),
            "fn update_routes::handle_latest_known() installKind (cached; never fetches)",
            SourceKind::Function,
            "/cli/daemon/update/latest (in-daemon)",
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = SIGNED_PACKAGES.id;
        let r = match s(facts, "installKind") {
            Some("standalone") => CheckResult::server(id, Status::Pass, "Updates are checked against a signature before they install."),
            Some("unknown") => CheckResult::server(id, Status::Pass, "Install kind not identified; updates use the signed path."),
            Some("bundled-app") => {
                CheckResult::server(id, Status::Pass, "Updates come through the app's signed updater.")
            }
            Some("package") => {
                CheckResult::server(id, Status::Gap, "This install was checked only against an unsigned checksum list.")
            }
            _ => CheckResult::server(id, Status::Unknown, "The install kind couldn't be read."),
        };
        vec![r]
    }
}

// ── change.deploys ───────────────────────────────────────────────────

/// `change.deploys@1`: `deploy::audit::verify` over `deploy_audit`. Its
/// facts are shared with `logging.chains_verify`.
pub struct Deploys;

/// The collector id `logging.chains` reads the deploy chain from.
pub const DEPLOYS_ID: &str = "change.deploys";

impl Collector for Deploys {
    fn id(&self) -> &'static str {
        DEPLOYS_ID
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Change
    }
    fn checks(&self) -> &'static [CheckDef] {
        &DEPLOYS_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let facts = if !table_exists(&conn, "deploy_audit")? {
            json!({"tableExists": false})
        } else {
            match crate::deploy::audit::verify(&conn).map_err(db_err)? {
                Ok(n) => json!({"tableExists": true, "result": "ok", "rows": n}),
                Err(b) => {
                    // Only the position and a fixed kind are kept (R-9).
                    let kind = if b.reason.starts_with("prev_hash") { "removed_or_reordered" } else { "edited" };
                    json!({"tableExists": true, "result": "broken", "brokenAt": b.seq, "kind": kind})
                }
            }
        };
        Ok(collected(
            facts,
            "fn deploy::audit::verify() over k2.db:deploy_audit (seq, subject_kind, subject_id, event, actor, on_behalf_of, at, prev_hash, hash)",
            SourceKind::Function,
            "k2.db:deploy_audit",
            vec!["deploy_audit.payload_json (hashed by the chain, never kept)".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![deploy_result(DEPLOY_CHAIN.id, facts)]
    }
}

/// The deploy chain's result from `change.deploys` facts (shared with
/// `logging.chains_verify`).
pub(super) fn deploy_result(check_id: &'static str, facts: &Value) -> CheckResult {
    if !facts.get("tableExists").and_then(Value::as_bool).unwrap_or(false) {
        return CheckResult::server(check_id, Status::Unknown, "The deploy record isn't in the database.");
    }
    match s(facts, "result") {
        Some("ok") => {
            let n = facts.get("rows").and_then(Value::as_u64).unwrap_or(0);
            CheckResult::server(check_id, Status::Pass, format!("{n} deploy records verify."))
        }
        Some("broken") => {
            let seq = facts.get("brokenAt").and_then(Value::as_i64).unwrap_or(0);
            let how = if s(facts, "kind") == Some("removed_or_reordered") { "a row was removed or re-ordered" } else { "a row was edited" };
            CheckResult::server(check_id, Status::Gap, format!("The deploy record is broken at seq {seq}: {how}."))
                .with_fix(format!(
                    "The deploy record is broken at seq {seq}. Tell {} support; don't redeploy until it's checked.",
                    crate::brand::PRODUCT_NAME
                ))
        }
        _ => CheckResult::server(check_id, Status::Unknown, "The deploy record couldn't be checked."),
    }
}
