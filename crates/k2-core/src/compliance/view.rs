//! Reading the card (pack §3.4, §3.5, §10.2): staleness applied on every
//! read, the roll-up, and the check-result JSON shape. Staleness is never
//! stored, so a stale row can never show as pass.

use serde::Serialize;

use super::framework::{CheckDef, Collector, SERVER_SUBJECT_ID};
use super::store::StoredResult;
use super::{rfc3339, rollup, Area, OwnerLabel, OwnerMode, Status, SubjectKind, LABEL_UNSIGNED};
use crate::brand::PRODUCT_NAME;

const HOUR_MS: i64 = 3_600_000;

/// Reason on a check with no items (T-ROLL-3): pass, never `n/a`.
pub const NO_ITEMS_REASON: &str = "Nothing to check on this server.";
/// Reason on a check that has never run.
pub const NEVER_RUN_REASON: &str = "The checks haven't run yet. Run the checks.";

/// "The check changed in this K2 version. Run the checks again."
pub fn changed_reason() -> String {
    format!("The check changed in this {PRODUCT_NAME} version. Run the checks again.")
}

/// "Evidence is 31 h old (limit 26 h). Run the checks again."
pub fn stale_reason(age_h: i64, limit_h: i64) -> String {
    format!("Evidence is {age_h} h old (limit {limit_h} h). Run the checks again.")
}

/// A row's status and reason as of `now_ms` (§3.4). `binary_version` is
/// the producing collector's version in this binary, when it still exists.
/// Evidence from an older collector version, or older than its window,
/// reads unknown; it never shows the last known status.
pub fn effective_status(row: &StoredResult, now_ms: i64, binary_version: Option<u32>) -> (Status, String) {
    if let (Some(bin), Some(ev)) = (binary_version, row.collector_version) {
        if bin > ev {
            return (Status::Unknown, changed_reason());
        }
    }
    if now_ms > row.stale_after {
        let age_h = (now_ms - row.collected_at).max(0) / HOUR_MS;
        let limit_h = (row.stale_after - row.collected_at).max(0) / HOUR_MS;
        return (Status::Unknown, stale_reason(age_h, limit_h));
    }
    (row.status, row.reason.clone())
}

/// One item under a check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub subject_kind: SubjectKind,
    pub subject_id: String,
    pub subject_name: String,
    #[serde(skip)]
    pub subject_owner: Option<String>,
    pub status: Status,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    pub self_reported: bool,
    #[serde(skip)]
    pub evidence_id: Option<String>,
    /// Set only when this item's owner label differs from its check's
    /// ([`Collector::item_owner`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_label: Option<OwnerLabel>,
}

/// One check, as §3.5 shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckView {
    pub id: &'static str,
    pub area: Area,
    pub group: Option<&'static str>,
    pub title: &'static str,
    pub status: Status,
    pub reason: String,
    /// The fix line for a gap or unknown; None for a pass.
    pub fix: Option<String>,
    pub owner_label: OwnerLabel,
    pub criteria: Vec<&'static str>,
    pub evidence_id: Option<String>,
    pub related_evidence_ids: Vec<String>,
    /// RFC 3339 UTC; None when the check has never run.
    pub collected_at: Option<String>,
    /// `access.grants@1`
    pub collector: String,
    pub stale_after: Option<String>,
    pub self_reported: bool,
    pub label: &'static str,
    pub items: Vec<ItemView>,
}

/// Build one check from its stored rows (the newest run's, see
/// [`super::store::Store::latest_results`]). The check's status is the worst
/// of its rows after staleness; a server row (`-`) is the headline, the
/// rest are items.
pub fn build_check_view(
    def: &CheckDef,
    collector_id: &str,
    collector_version: u32,
    rows: &[StoredResult],
    now_ms: i64,
    mode: OwnerMode,
) -> CheckView {
    let eff: Vec<(Status, String, &StoredResult)> = rows
        .iter()
        .map(|r| {
            let bin = (r.collector_id.as_deref() == Some(collector_id)).then_some(collector_version);
            let (s, why) = effective_status(r, now_ms, bin);
            (s, why, r)
        })
        .collect();
    let status = rollup(eff.iter().map(|(s, _, _)| *s));
    let server = eff.iter().find(|(_, _, r)| r.subject_kind == SubjectKind::Server && r.subject_id == SERVER_SUBJECT_ID);
    let reason = match server {
        Some((s, why, _)) if *s == status => why.clone(),
        _ => eff
            .iter()
            .find(|(s, _, _)| *s == status)
            .map(|(_, why, _)| why.clone())
            .unwrap_or_else(|| NO_ITEMS_REASON.to_string()),
    };
    let fix_for = |s: Status, own: &Option<String>| -> Option<String> {
        (s != Status::Pass).then(|| own.clone().unwrap_or_else(|| def.fix.to_string()))
    };
    let check_fix = match server {
        Some((s, _, r)) if *s == status => fix_for(status, &r.fix),
        _ => {
            let own = eff.iter().find(|(s, _, _)| *s == status).and_then(|(_, _, r)| r.fix.clone());
            fix_for(status, &own)
        }
    };
    let main = server.or_else(|| eff.first());
    let mut related: Vec<String> = Vec::new();
    for (_, _, r) in &eff {
        for id in r.related_evidence.iter().chain(r.evidence_id.iter()) {
            if Some(id) != main.and_then(|(_, _, m)| m.evidence_id.as_ref()) && !related.contains(id) {
                related.push(id.clone());
            }
        }
    }
    let items = eff
        .iter()
        .filter(|(_, _, r)| !(r.subject_kind == SubjectKind::Server && r.subject_id == SERVER_SUBJECT_ID))
        .map(|(s, why, r)| ItemView {
            subject_kind: r.subject_kind,
            subject_id: r.subject_id.clone(),
            subject_name: r.subject_name.clone(),
            subject_owner: r.subject_owner.clone(),
            status: *s,
            reason: why.clone(),
            fix: if *s == Status::Gap { fix_for(*s, &r.fix) } else { None },
            self_reported: r.self_reported,
            evidence_id: r.evidence_id.clone(),
            owner_label: None,
        })
        .collect();
    CheckView {
        id: def.id,
        area: def.area,
        group: def.group,
        title: def.title,
        status,
        reason,
        fix: check_fix,
        owner_label: def.owner_label(mode),
        criteria: def.criteria.to_vec(),
        evidence_id: main.and_then(|(_, _, r)| r.evidence_id.clone()),
        related_evidence_ids: related,
        collected_at: rows.iter().map(|r| r.collected_at).min().map(rfc3339),
        collector: format!("{collector_id}@{collector_version}"),
        stale_after: rows.iter().map(|r| r.stale_after).min().map(rfc3339),
        self_reported: rows.iter().any(|r| r.self_reported),
        label: LABEL_UNSIGNED,
        items,
    }
}

/// Every check of every collector, from the store's latest rows. A check
/// with no stored rows reads unknown ([`NEVER_RUN_REASON`]).
pub fn build_card(
    collectors: &[std::sync::Arc<dyn Collector>],
    rows: &[StoredResult],
    now_ms: i64,
    mode: OwnerMode,
) -> Vec<CheckView> {
    let mut out = Vec::new();
    for c in collectors {
        for def in c.checks() {
            let mine: Vec<StoredResult> = rows.iter().filter(|r| r.check_id == def.id).cloned().collect();
            if mine.is_empty() {
                let mut v = build_check_view(def, c.id(), c.version(), &[], now_ms, mode);
                v.status = Status::Unknown;
                v.reason = NEVER_RUN_REASON.to_string();
                v.fix = Some(def.fix.to_string());
                out.push(v);
            } else {
                let mut v = build_check_view(def, c.id(), c.version(), &mine, now_ms, mode);
                let check_label = v.owner_label;
                for item in &mut v.items {
                    item.owner_label =
                        c.item_owner(def.id, item.subject_kind, &item.subject_name, mode).filter(|l| *l != check_label);
                }
                out.push(v);
            }
        }
    }
    out
}

/// While the owner split is unknown (the login store is missing and logins
/// were used here), no check whose collector depends on the split shows a
/// pass: a pass, on the check or an item, reads unknown with the reason.
pub const SPLIT_UNKNOWN_REASON: &str =
    "Whether a hosting provider runs this server can't be told while its login store (connect-users.json) is missing, so this check can't pass.";

pub fn hold_split_passes(card: &mut [CheckView], collectors: &[std::sync::Arc<dyn Collector>]) {
    for v in card.iter_mut() {
        let dependent = collectors.iter().any(|c| c.depends_on_owner_split() && c.checks().iter().any(|d| d.id == v.id));
        if !dependent {
            continue;
        }
        if v.status == Status::Pass {
            v.status = Status::Unknown;
            v.reason = SPLIT_UNKNOWN_REASON.to_string();
        }
        for item in &mut v.items {
            if item.status == Status::Pass {
                item.status = Status::Unknown;
                item.reason = SPLIT_UNKNOWN_REASON.to_string();
            }
        }
    }
}

/// An area's status: the worst of its checks.
pub fn area_status(checks: &[CheckView], area: Area) -> Status {
    rollup(checks.iter().filter(|c| c.area == area).map(|c| c.status))
}
