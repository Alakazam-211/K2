//! B-3c Logging (pack §4.3): `logging.chains`, `logging.retention`.
//!
//! TSC: CC2.1 (relevant, quality information), CC7.2 (monitoring and
//! retaining system events for the period under review).
//!
//! The vault audit chain is checked only through the framework's
//! [`VaultChainCheck`](crate::compliance::VaultChainCheck): inside
//! `k2-vault`, on a read-only snapshot, in bounded passes, returning only a
//! result (§3.8). The real `k2-vault` call is wired by the daemon; until it
//! is, the vault item reads unknown.
//!
//! **S-1 (Steward).** Known limit of the walk: on a chain longer than one
//! pass, a row changed or deleted after the walk read it isn't seen by
//! that walk, and an unfenced agent can time it. So the walk's `Ok` is
//! never stored as a pass by itself:
//!
//! - The walk finishes; its instant is kept ([`Chains`] holds the latest
//!   walk in memory). Then, never before, the vault's tamper flags are
//!   read (its status and the doctor): tamper is a gap. (The lock state is
//!   read before the walk too, so a locked vault isn't walked.)
//! - The vault's own full check (open, the minute tick, a rekey;
//!   [`VaultChainCheck::last_full_check`](crate::compliance::VaultChainCheck::last_full_check))
//!   that *started after the walk finished* decides it: clean is a pass,
//!   a finding is a gap at the row it names. It covers rows *changed*
//!   after the walk read them (a changed row breaks the MAC chain);
//!   deleted or truncated newest rows are caught by the walk's own
//!   end-of-chain read against the header (a plain tail cut by the vault's
//!   minute check too). A middle row deleted after the walk read it is
//!   caught by the vault's own full check, which S-1 waits for; tested by
//!   `k2_daemon::compliance_reads::tests::compliance_vault_middle_row_deleted_after_the_walk_is_a_gap_at_its_seq`.
//!   Anything else (none yet, one
//!   that started before the walk finished, one that couldn't read) is
//!   unknown, "Checking: waiting for the vault's own full check to agree.",
//!   and the collector asks for a follow-up of this check
//!   [`FOLLOW_UP_DELAY`] later.
//! - A follow-up doesn't walk again: it confirms the kept walk. After
//!   [`MAX_FOLLOW_UPS`] follow-ups that didn't confirm, the line stays
//!   unknown ("didn't agree in time"), never a pass. A walk that broke, didn't
//!   finish or couldn't read is reported as before and needs no follow-up.
//!
//! **Known limit (stated on the pass, [`VAULT_KNOWN_LIMIT`]).** A plain
//! tail cut is caught twice: by the walk's end-of-chain read against the
//! header and by the vault's own minute check (`verify_audit_full` checks
//! that the chain ends at the header's signed head). So with S-1 the one
//! case still open is a header rollback: someone running as the server's
//! user who saved an earlier copy of `vault.db`'s header (still validly
//! MAC'd) can put it back with the newest rows cut, and the chain then
//! ends where that header says. It closes once K2's vault fix lands; then
//! this collector also compares the head against the KeyStore anchor. That
//! is a later item, not built here.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::access::{read_auth_log, AUTH_LOG};
use super::change::{deploy_result, DEPLOYS_ID};
use super::common::{allow, collected, day_of, parse_ts_ms, s, table_exists, whole_days, DaemonReads, DAY_MS, DOCTOR_ALLOW};
use crate::compliance::follow_up::FOLLOW_UP_DELAY;
use crate::compliance::framework::{
    CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Subject, MAX_FOLLOW_UPS,
};
use crate::compliance::vault::{confirm_walk, BreakKind, ChainCheck, ChainUnknown, Confirmation, HEADER_REASON};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status, SubjectKind};
use crate::product_name;

pub const CHAINS_VERIFY: CheckDef = CheckDef {
    id: "logging.chains_verify",
    area: Area::Logging,
    group: None,
    title: "Audit records verify",
    criteria: &["CC2.1", "CC7.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("An audit record doesn't verify. Tell ", product_name!(), " support and keep a backup of the file."),
};
pub const RETENTION: CheckDef = CheckDef {
    id: "logging.retention",
    area: Area::Logging,
    group: None,
    title: "Logs are kept as long as the retention target",
    criteria: &["CC7.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Keep your own copy of each log that keeps less than the target, or lower the target only if your policy allows.",
};

static CHAINS_CHECKS: [CheckDef; 1] = [CHAINS_VERIFY];
static RETENTION_CHECKS: [CheckDef; 1] = [RETENTION];

/// App audit days checked (the last 30, as `GET /cli/app/audit?verify=1`).
pub const APP_AUDIT_DAYS: i64 = 30;

/// The vault line's known limit, on its pass (Steward-approved wording).
pub const VAULT_KNOWN_LIMIT: &str = concat!(
    "Someone running as the server's user who saved an earlier copy of the vault's header can roll back its newest record entries to that point, and this check won't see it until a later ",
    product_name!(),
    " release."
);

/// S-1: a walk that passed, waiting for the vault's own check.
pub const CHECKING_REASON: &str = "Checking: waiting for the vault's own full check to agree.";
/// S-1: the follow-ups ran out and the vault's own check never confirmed.
pub const UNCONFIRMED_REASON: &str =
    "The vault's own full check didn't agree in time, so this isn't a pass. Run the checks again.";

/// Rebuild the vault chain result from `ChainCheck::facts()`.
fn chain_from_facts(v: &Value) -> ChainCheck {
    match s(v, "result") {
        Some("ok") => ChainCheck::Ok { rows: v.get("rows").and_then(Value::as_u64).unwrap_or(0) },
        Some("broken") => ChainCheck::BrokenAt {
            seq: v.get("brokenAt").and_then(Value::as_i64).unwrap_or(0),
            kind: if s(v, "kind") == Some("gap") { BreakKind::Gap } else { BreakKind::Changed },
        },
        Some("incomplete") => ChainCheck::Incomplete {
            checked: v.get("checked").and_then(Value::as_u64).unwrap_or(0),
            total: v.get("total").and_then(Value::as_u64).unwrap_or(0),
        },
        _ => ChainCheck::Unknown {
            why: match s(v, "why") {
                Some("locked") => ChainUnknown::Locked,
                Some("not_on_this_build") => ChainUnknown::NotOnThisBuild,
                _ => ChainUnknown::ReadFailed,
            },
        },
    }
}

fn store(id: &str, name: &str) -> Subject {
    Subject::new(SubjectKind::Store, id, name, None)
}

// ── logging.chains ───────────────────────────────────────────────────

/// A vault walk that passed, kept so a follow-up can confirm it (S-1).
#[derive(Clone, Copy, Debug)]
struct Walk {
    finished: Instant,
    rows: u64,
}

/// `logging.chains@2`: the vault, App audit and deploy chains. (v2: the
/// vault walk's pass waits for the vault's own check, S-1.)
pub struct Chains {
    reads: Arc<dyn DaemonReads>,
    /// The latest vault walk that passed; `None` after one that didn't.
    walk: Mutex<Option<Walk>>,
}

impl Chains {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads, walk: Mutex::new(None) }
    }

    fn kept_walk(&self) -> Option<Walk> {
        *self.walk.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn keep_walk(&self, w: Option<Walk>) {
        *self.walk.lock().unwrap_or_else(|p| p.into_inner()) = w;
    }
}

/// The confirmation's facts: `state` is `clean` | `tamper` (with `seq`) |
/// `waiting` | `unconfirmed` (the last follow-up didn't confirm).
fn confirm_facts(c: Confirmation, follow_up: u8, reused: bool) -> Value {
    let (state, seq) = match c {
        Confirmation::Clean => ("clean", None),
        Confirmation::Tamper { seq } => ("tamper", Some(seq)),
        Confirmation::Waiting if follow_up >= MAX_FOLLOW_UPS => ("unconfirmed", None),
        Confirmation::Waiting => ("waiting", None),
    };
    json!({"state": state, "seq": seq, "followUp": follow_up, "walkReused": reused})
}

/// The vault line for a walk that passed (S-1): a pass only with the
/// vault's own clean check, started after the walk finished.
fn confirmed_vault_item(id: &'static str, rows: u64, confirm: &Value) -> CheckResult {
    let subject = store("vault", "Vault audit record");
    match s(confirm, "state") {
        Some("clean") => CheckResult::item(
            id,
            subject,
            Status::Pass,
            format!("The vault record's chain checks out ({rows} rows), and the vault's own full check after it agrees. {VAULT_KNOWN_LIMIT}"),
        ),
        Some("tamper") => {
            let seq = confirm.get("seq").and_then(Value::as_i64).unwrap_or(0);
            vault_gap_at(id, subject, seq, &format!("The vault's own full check found that row {seq} doesn't verify."))
        }
        Some("unconfirmed") => CheckResult::item(id, subject, Status::Unknown, UNCONFIRMED_REASON),
        _ => CheckResult::item(id, subject, Status::Unknown, CHECKING_REASON),
    }
}

/// A vault gap naming its row; row 0 is the header.
fn vault_gap_at(id: &'static str, subject: Subject, seq: i64, reason: &str) -> CheckResult {
    use crate::brand::PRODUCT_NAME;
    if seq == 0 {
        return CheckResult::item(id, subject, Status::Gap, HEADER_REASON).with_fix(format!(
            "The `vault` record's header doesn't verify. Tell {PRODUCT_NAME} support and keep a backup of `vault.db`."
        ));
    }
    CheckResult::item(id, subject, Status::Gap, reason).with_fix(format!(
        "The `vault` record doesn't verify from row {seq}. Tell {PRODUCT_NAME} support and keep a backup of `vault.db`."
    ))
}

impl Collector for Chains {
    fn id(&self) -> &'static str {
        "logging.chains"
    }
    fn version(&self) -> u32 {
        2
    }
    fn area(&self) -> Area {
        Area::Logging
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CHAINS_CHECKS
    }

    /// S-1: one follow-up while the walk waits for the vault's own check.
    fn follow_up_after(&self, facts: &Value) -> Option<Duration> {
        (facts.pointer("/vault/confirm/state").and_then(Value::as_str) == Some("waiting")).then_some(FOLLOW_UP_DELAY)
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let mut redactions = Vec::new();
        // App audit: the last 30 days that still have call rows.
        let app_path = ctx.k2_home.join("apps").join("app-audit.db");
        let app = if !app_path.is_file() {
            json!({"present": false})
        } else {
            let read = || -> Result<Value, CollectError> {
                let conn = ctx.open_db_ro(&app_path)?;
                if !table_exists(&conn, "calls")? {
                    return Ok(json!({"present": true, "readable": true, "days": []}));
                }
                let since = day_of(ctx.now_ms - APP_AUDIT_DAYS * DAY_MS);
                let days = crate::app_audit::days(&conn).map_err(super::common::db_err)?;
                let mut out = Vec::new();
                for d in days.into_iter().filter(|d| d.as_str() >= since.as_str()) {
                    match crate::app_audit::verify_day(&conn, &d).map_err(super::common::db_err)? {
                        Ok(n) => out.push(json!({"day": d, "rows": n})),
                        Err(seq) => out.push(json!({"day": d, "brokenAt": seq})),
                    }
                }
                Ok(json!({"present": true, "readable": true, "days": out}))
            };
            read().unwrap_or_else(|_| json!({"present": true, "readable": false}))
        };
        // Vault (S-1): the walk first (a locked vault isn't walked; a
        // follow-up confirms the kept walk instead of walking again), then
        // the tamper flags, then the vault's own full check.
        let locked = ctx.vault_meta.status().ok().is_some_and(|st| st.locked);
        let kept = if ctx.follow_up > 0 { self.kept_walk() } else { None };
        let (chain, walk) = match kept {
            Some(w) => (ChainCheck::Ok { rows: w.rows }, Some(w)),
            None if locked => (ChainCheck::Unknown { why: ChainUnknown::Locked }, None),
            None => {
                // Leave the collector time to hand back an unfinished result
                // before the runner's own timeout drops it.
                let margin = Duration::from_millis(1500).min(ctx.remaining() / 4);
                let deadline = ctx.deadline().checked_sub(margin).unwrap_or_else(Instant::now);
                let chain = ctx.vault_chain.verify_audit_chain_at(deadline);
                let walk = match chain {
                    ChainCheck::Ok { rows } => Some(Walk { finished: Instant::now(), rows }),
                    _ => None,
                };
                self.keep_walk(walk);
                (chain, walk)
            }
        };
        // After the walk, never before: the tamper flags (status, allow-listed
        // by the reader, and the doctor).
        let status = ctx.vault_meta.status().ok();
        let doctor_tamper = match self.reads.vault_doctor() {
            Ok(body) => {
                let (kept, dropped) = allow("vault-doctor", &body, DOCTOR_ALLOW);
                redactions.extend(dropped);
                let codes: Vec<&str> = kept
                    .get("findings")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|f| s(f, "code")).collect())
                    .unwrap_or_default();
                Some(codes.contains(&"vault_tamper"))
            }
            Err(_) => None,
        };
        // Last: the vault's own full check, read after the walk finished.
        let confirm = walk.map(|w| {
            let c = confirm_walk(w.finished, ctx.vault_chain.last_full_check());
            confirm_facts(c, ctx.follow_up, kept.is_some())
        });
        let facts = json!({
            "vault": {
                "chain": chain.facts(),
                "confirm": confirm,
                "status": status.as_ref().map(|st| json!({"keyHome": st.key_home, "tamper": st.tamper, "locked": st.locked})),
                "doctorTamper": doctor_tamper,
            },
            "app": app,
        });
        Ok(collected(
            facts,
            "fn VaultChainCheck::verify_audit_chain_at(deadline); fn VaultMetaReader::status() and vault doctor findings[].code after it; fn VaultChainCheck::last_full_check(); fn app_audit::verify_day() for each of the last 30 days; deploy chain from change.deploys",
            SourceKind::Function,
            "vault.db:audit (snapshot), ~/.k2/apps/app-audit.db:calls, k2.db:deploy_audit",
            redactions,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = CHAINS_VERIFY.id;
        let mut items = Vec::new();

        // Vault.
        let v = facts.get("vault").cloned().unwrap_or(Value::Null);
        let chain = chain_from_facts(v.get("chain").unwrap_or(&Value::Null));
        let tamper = v.pointer("/status/tamper").and_then(Value::as_bool) == Some(true)
            || v.get("doctorTamper").and_then(Value::as_bool) == Some(true);
        let confirm = v.get("confirm").cloned().unwrap_or(Value::Null);
        let vault = if let ChainCheck::BrokenAt { seq, .. } = chain {
            vault_gap_at(id, store("vault", "Vault audit record"), seq, &chain.reason())
        } else if s(&confirm, "state") == Some("tamper") {
            confirmed_vault_item(id, 0, &confirm)
        } else if tamper {
            CheckResult::item(id, store("vault", "Vault audit record"), Status::Gap, "The vault reports that its record was tampered with.")
                .with_fix(format!("The `vault` record doesn't verify. Tell {} support and keep a backup of `vault.db`.", crate::brand::PRODUCT_NAME))
        } else if let ChainCheck::Ok { rows } = chain {
            // S-1: never a pass from the walk alone.
            confirmed_vault_item(id, rows, &confirm)
        } else {
            let mut reason = chain.reason();
            if let Some(d) = chain.detail() {
                reason.push_str(&format!(" Detail: {d}."));
            }
            CheckResult::item(id, store("vault", "Vault audit record"), chain.status(), reason)
        };
        items.push(vault);

        // App audit.
        let app = facts.get("app").cloned().unwrap_or(Value::Null);
        let app_item = if !app.get("present").and_then(Value::as_bool).unwrap_or(false) {
            CheckResult::item(id, store("app_audit", "App audit record"), Status::Pass, "No App audit record on this server.")
        } else if !app.get("readable").and_then(Value::as_bool).unwrap_or(false) {
            CheckResult::item(id, store("app_audit", "App audit record"), Status::Unknown, "The App audit record couldn't be opened.")
        } else {
            let days: &[Value] = app.get("days").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            match days.iter().find(|d| d.get("brokenAt").is_some()) {
                Some(b) => {
                    let day = s(b, "day").unwrap_or("?");
                    let seq = b.get("brokenAt").and_then(Value::as_i64).unwrap_or(0);
                    CheckResult::item(
                        id,
                        store("app_audit", "App audit record"),
                        Status::Gap,
                        format!("The App audit record doesn't verify on {day}, from row {seq}."),
                    )
                    .with_fix(format!(
                        "The App audit record doesn't verify from {day} row {seq}. Tell {} support and keep a backup of `app-audit.db`.",
                        crate::brand::PRODUCT_NAME
                    ))
                }
                None => CheckResult::item(
                    id,
                    store("app_audit", "App audit record"),
                    Status::Pass,
                    format!("The App audit record verifies for {} day{} with calls.", days.len(), if days.len() == 1 { "" } else { "s" }),
                ),
            }
        };
        items.push(app_item);

        // Deploy audit (shared evidence with change.deploy_chain).
        let mut deploy = match ctx.facts_of(DEPLOYS_ID) {
            Some(f) => deploy_result(id, f),
            None => CheckResult::server(id, Status::Unknown, "The deploy record wasn't read in this run."),
        };
        deploy.subject = store("deploy_audit", "Deploy record");
        items.push(deploy);

        let status = crate::compliance::rollup(items.iter().map(|r| r.status));
        let reason = match status {
            Status::Pass => format!("Every audit record verifies. These are MAC chains, so only the key holder can check them. {VAULT_KNOWN_LIMIT}"),
            _ => items.iter().find(|r| r.status == status).map(|r| r.reason.clone()).unwrap_or_default(),
        };
        let mut server = CheckResult::server(id, status, reason);
        if let Some(fix) = items.iter().find(|r| r.status == status).and_then(|r| r.fix.clone()) {
            server = server.with_fix(fix);
        }
        items.insert(0, server);
        items
    }
}

// ── logging.retention ────────────────────────────────────────────────

/// `logging.retention@1`: each log's real retention against
/// `compliance.retentionDays` (B-9).
pub struct Retention;

impl Collector for Retention {
    fn id(&self) -> &'static str {
        "logging.retention"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Logging
    }
    fn checks(&self) -> &'static [CheckDef] {
        &RETENTION_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let auth = match read_auth_log(&ctx.k2_home)? {
            None => json!({"present": false}),
            Some((lines, files, _)) => {
                let oldest = lines.iter().filter_map(|l| s(&l.v, "ts").and_then(parse_ts_ms)).min();
                json!({
                    "present": true,
                    "oldestKeptMs": oldest,
                    "rotated": files.iter().any(|(n, _)| n == super::access::AUTH_LOG_OLD),
                    "rotateBytes": crate::auth_audit::ROTATE_BYTES,
                })
            }
        };
        Ok(collected(
            json!({
                "authAudit": auth,
                "appAudit": {
                    "callDays": crate::app_audit::KEEP_CALL_DAYS,
                    "summaryDays": crate::app_audit::KEEP_SUMMARY_DAYS,
                    "failureDays": crate::app_audit::KEEP_FAILURE_DAYS,
                },
                "deployAudit": "kept for good",
                "vaultAudit": "kept for good",
                "evidenceMinDays": 365,
            }),
            format!("file ~/.k2/{AUTH_LOG}(.1) oldest ts; const app_audit::KEEP_CALL_DAYS, KEEP_SUMMARY_DAYS, KEEP_FAILURE_DAYS; deploy and vault audit are never pruned"),
            SourceKind::File,
            format!("~/.k2/{AUTH_LOG}"),
            vec!["auth-audit lines: only the oldest ts is kept".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = RETENTION.id;
        let target = i64::from(ctx.settings.compliance.retention_days);
        let mut items = Vec::new();

        // auth-audit.jsonl: size-capped, so a gap unless its oldest record
        // is older than the target.
        let auth = facts.get("authAudit").cloned().unwrap_or(Value::Null);
        let auth_item = match auth.get("oldestKeptMs").and_then(Value::as_i64) {
            Some(oldest) if auth.get("present").and_then(Value::as_bool) == Some(true) => {
                let days = whole_days(ctx.now_ms - oldest);
                if days >= target {
                    CheckResult::item(id, store("auth_audit", "auth-audit"), Status::Pass, format!("auth-audit keeps {days} days; the target is {target}."))
                } else {
                    CheckResult::item(id, store("auth_audit", "auth-audit"), Status::Gap, format!("auth-audit keeps {days} days; the target is {target}."))
                        .with_fix(format!(
                            "`auth-audit.jsonl` keeps {days} days; the target is {target}. Keep your own copy of `auth-audit.jsonl`, or lower the target only if your policy allows."
                        ))
                }
            }
            _ => CheckResult::item(id, store("auth_audit", "auth-audit"), Status::Unknown, "auth-audit's retention can't be told: it has no records yet."),
        };
        items.push(auth_item);

        // App audit: calls 30 d, summaries 365 d, failures 90 d.
        let a = facts.get("appAudit").cloned().unwrap_or(Value::Null);
        let calls = a.get("callDays").and_then(Value::as_i64).unwrap_or(0);
        let summaries = a.get("summaryDays").and_then(Value::as_i64).unwrap_or(0);
        let failures = a.get("failureDays").and_then(Value::as_i64).unwrap_or(0);
        let keeps = format!("calls {calls} d, summaries {summaries} d, failures {failures} d");
        let least = calls.min(summaries).min(failures);
        items.push(if least >= target {
            CheckResult::item(id, store("app_audit", "App audit"), Status::Pass, format!("App audit keeps {keeps}; the target is {target}."))
        } else {
            CheckResult::item(id, store("app_audit", "App audit"), Status::Gap, format!("App audit keeps {keeps}; the target is {target}."))
                .with_fix(format!(
                    "App audit keeps {least} days of calls; the target is {target}. Keep your own copy of the App audit, or lower the target only if your policy allows."
                ))
        });

        items.push(CheckResult::item(id, store("deploy_audit", "Deploy record"), Status::Pass, "The deploy record is kept for good."));
        items.push(CheckResult::item(id, store("vault_audit", "Vault audit record"), Status::Pass, "The vault audit record is kept for good."));
        let evidence = facts.get("evidenceMinDays").and_then(Value::as_i64).unwrap_or(365).max(target);
        items.push(CheckResult::item(
            id,
            store("compliance_evidence", "Report card evidence"),
            Status::Pass,
            format!("Report card evidence is kept {evidence} days."),
        ));

        let status = crate::compliance::rollup(items.iter().map(|r| r.status));
        let short: Vec<String> = items.iter().filter(|r| r.status == Status::Gap).map(|r| r.subject.name.clone()).collect();
        let server = match status {
            Status::Pass => CheckResult::server(id, Status::Pass, format!("Every log keeps at least the {target}-day target.")),
            Status::Gap => {
                let first = items.iter().find(|r| r.status == Status::Gap).map(|r| r.reason.clone()).unwrap_or_default();
                CheckResult::server(id, Status::Gap, format!("{first} Short of the target: {}.", short.join(", ")))
            }
            Status::Unknown => CheckResult::server(id, Status::Unknown, "A log's retention can't be determined."),
        };
        items.insert(0, server);
        items
    }
}
