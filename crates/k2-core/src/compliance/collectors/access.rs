//! B-3a Access (pack §4.1): `access.users`, `access.mfa`, `access.sso`,
//! `access.auth_policy`, `access.user_events`, `access.grants`.
//!
//! TSC: CC6.1 (logical access, unique identification, MFA), CC1.3, CC6.2
//! (registration and removal of users), CC6.3 (least privilege, periodic
//! review of access).
//!
//! Redaction (§2.5): from `connect-users.json` only `id, username, role,
//! disabled, created_at, must_change_password` (and `token_epoch` as
//! changed yes / no); `connect-sessions.json` and `daemon.token` are never
//! opened, so lock keys are never read (R-2). From `auth-audit.jsonl` only
//! `event, user, outcome, ingress, actor, ts`; a failed line's `user` that
//! matches no account is stored as `unknown_username`, whatever the
//! running version (R-5, Q25); client IPs are kept only as daily failed
//! counts per /24 (IPv4) or /48 (IPv6) prefix.

use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use serde_json::{json, Map, Value};

use super::common::{
    collected, day_of, parse_ts_ms, read_json, read_projects, s, whole_days, MAX_JSON_BYTES, SWITCH_COLUMNS,
};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx, Subject};
use crate::compliance::redact::allow_fields;
use crate::compliance::{Area, OwnerLabel, OwnerMode, SourceKind, Status, SubjectKind};
use crate::product_name;

/// `~/.k2/connect-users.json`
pub const USERS_FILE: &str = "connect-users.json";
/// `~/.k2/auth-audit.jsonl` and its one rotated copy.
pub const AUTH_LOG: &str = "auth-audit.jsonl";
pub const AUTH_LOG_OLD: &str = "auth-audit.jsonl.1";
/// What a failed line's typed name that matches no account is stored as.
/// The audit writer's own constant (0.46.20: it writes this value itself).
pub const UNKNOWN_USERNAME: &str = crate::auth_audit::UNKNOWN_USERNAME;
/// The website-management Owner login on a hosted server (§4.1, Q3).
pub const OPS_LOGIN: &str = "k2cloud";
/// Shared or generic login names (case-insensitive, §4.1).
pub const GENERIC_NAMES: &[&str] =
    &["admin", "administrator", "root", "ops", "team", "shared", "support", "test", "user", "guest"];
/// Per-event rows kept in one evidence item (newest first kept); the daily
/// counts always cover every line.
pub const MAX_EVENT_ROWS: usize = 5_000;

pub const NAMED_LOGINS: CheckDef = CheckDef {
    id: "access.named_logins",
    area: Area::Access,
    group: None,
    title: "Each person signs in with their own login",
    criteria: &["CC6.1", "CC1.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Give each person their own login and disable shared or generic ones.",
};
pub const MFA_ADMINS: CheckDef = CheckDef {
    id: "access.mfa_admins",
    area: Area::Access,
    group: None,
    title: "MFA required for Owner and Admin",
    criteria: &["CC6.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "MFA is optional by default. Turn on MFA for admins in Settings → Access → Sign-in.",
};
pub const SSO: CheckDef = CheckDef {
    id: "access.sso",
    area: Area::Access,
    group: None,
    title: "Single sign-on providers pass their daily re-check",
    criteria: &["CC6.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Check the identity provider in Settings → Access → Sign-in.",
};
pub const LOCKOUT_PASSWORD: CheckDef = CheckDef {
    id: "access.lockout_password",
    area: Area::Access,
    group: None,
    title: "Login lockout and minimum password length",
    criteria: &["CC6.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Set the minimum password length to at least 8 in Settings → Access.",
};
pub const LOGIN_LOG_COMPLETE: CheckDef = CheckDef {
    id: "access.login_log_complete",
    area: Area::Access,
    group: None,
    title: "Login history is complete",
    criteria: &["CC6.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Keep your own copy of the login log if you need a complete history.",
};
pub const STANDING_GRANTS: CheckDef = CheckDef {
    id: "access.standing_grants",
    area: Area::Access,
    group: None,
    title: "Standing grants have an expiry or a review",
    criteria: &["CC6.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Review each standing grant in Settings → Agents and turn off what isn't needed. These grants have no expiry or review date.",
};

static USERS_CHECKS: [CheckDef; 1] = [NAMED_LOGINS];
static MFA_CHECKS: [CheckDef; 1] = [MFA_ADMINS];
static SSO_CHECKS: [CheckDef; 1] = [SSO];
static POLICY_CHECKS: [CheckDef; 1] = [LOCKOUT_PASSWORD];
static EVENTS_CHECKS: [CheckDef; 1] = [LOGIN_LOG_COMPLETE];
static GRANTS_CHECKS: [CheckDef; 1] = [STANDING_GRANTS];

fn users_ref() -> String {
    format!("~/.k2/{USERS_FILE}")
}

/// Read `connect-users.json`. Missing is `source_missing`.
fn read_users_file(home: &Path) -> Result<Value, CollectError> {
    read_json(&home.join(USERS_FILE))?.ok_or_else(|| CollectError::unavailable("connect-users.json isn't on this server"))
}

/// Lowercased usernames of every account in `connect-users.json` (used to
/// map typed names; never stored). Missing or unreadable: none, so every
/// failed name maps to `unknown_username` (the safe side).
fn account_names(home: &Path) -> HashSet<String> {
    let Ok(Some(v)) = read_json(&home.join(USERS_FILE)) else { return HashSet::new() };
    v.get("users")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|u| s(u, "username")).map(|n| n.trim().to_ascii_lowercase()).collect())
        .unwrap_or_default()
}

// ── access.users ─────────────────────────────────────────────────────

/// `access.users@1`: logins from `connect-users.json` (R-2 allow-list).
pub struct Users;

impl Collector for Users {
    fn id(&self) -> &'static str {
        "access.users"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &USERS_CHECKS
    }
    /// A rented server's operations login reads as the provider's.
    fn depends_on_owner_split(&self) -> bool {
        true
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let src = read_users_file(&ctx.k2_home)?;
        let (mut kept, mut dropped) = allow_fields(
            &src,
            &[
                "users[].id",
                "users[].username",
                "users[].role",
                "users[].disabled",
                "users[].created_at",
                "users[].must_change_password",
            ],
        );
        // token_epoch is kept only as "changed: yes / no" (R-2).
        if let (Some(out), Some(inp)) =
            (kept.get_mut("users").and_then(Value::as_array_mut), src.get("users").and_then(Value::as_array))
        {
            for (o, i) in out.iter_mut().zip(inp) {
                let changed = i.get("token_epoch").and_then(Value::as_u64).is_some_and(|n| n > 0);
                if let Some(obj) = o.as_object_mut() {
                    obj.insert("tokenEpochChanged".into(), json!(changed));
                }
            }
        }
        dropped.retain(|d| d != "users[].token_epoch");
        dropped.push("users[].token_epoch (kept as tokenEpochChanged)".into());
        let users = kept.get("users").cloned().unwrap_or_else(|| json!([]));
        Ok(collected(
            json!({"users": users}),
            format!("file ~/.k2/{USERS_FILE} users[].{{id, username, role, disabled, created_at, must_change_password, token_epoch>0}}"),
            SourceKind::File,
            users_ref(),
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = NAMED_LOGINS.id;
        let hosted = ctx.owner_mode == OwnerMode::Hosted;
        let users: &[Value] = facts.get("users").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let mut out = Vec::new();
        let mut generic = Vec::new();
        let mut owners = Vec::new();
        let mut admins = Vec::new();
        let mut ops_present = false;
        for u in users {
            let name = s(u, "username").unwrap_or("").to_string();
            let enabled = !u.get("disabled").and_then(Value::as_bool).unwrap_or(false);
            if !enabled || name.is_empty() {
                continue;
            }
            let uid = s(u, "id").filter(|i| !i.is_empty()).unwrap_or(name.as_str()).to_string();
            let is_ops = hosted && name.eq_ignore_ascii_case(OPS_LOGIN);
            if is_ops {
                ops_present = true;
                out.push(CheckResult::item(
                    id,
                    Subject::new(SubjectKind::Login, uid, name.clone(), None),
                    Status::Pass,
                    // R1's per-deployment operator fact replaces this neutral wording.
                    "This server is run by a hosting provider. Its operations login is present; its standing access is the hosting provider's break-glass access.",
                ));
                continue;
            }
            match s(u, "role") {
                Some("owner") => owners.push(name.clone()),
                Some("admin") => admins.push(name.clone()),
                _ => {}
            }
            if GENERIC_NAMES.iter().any(|g| name.eq_ignore_ascii_case(g)) {
                generic.push(name.clone());
                out.push(
                    CheckResult::item(
                        id,
                        Subject::new(SubjectKind::Login, uid, name.clone(), None),
                        Status::Gap,
                        format!("`{name}` is a shared or generic login name."),
                    )
                    .with_fix(format!("Give each person their own login and disable `{name}`.")),
                );
            }
        }
        let summary = format!(
            "Owner: {}. Admins: {}.",
            if owners.is_empty() { "none".to_string() } else { owners.join(", ") },
            if admins.is_empty() { "none".to_string() } else { admins.join(", ") }
        );
        let server = if !generic.is_empty() {
            let list = generic.iter().map(|g| format!("`{g}`")).collect::<Vec<_>>().join(", ");
            CheckResult::server(id, Status::Gap, format!("Logins with a shared or generic name: {list}."))
                .with_fix(format!("Give each person their own login and disable {list}."))
        } else if owners.is_empty() {
            let why = if ops_present {
                "No enabled Owner login besides the hosting provider's operations login, so no named person owns this server."
            } else {
                "No enabled Owner login is on record, so no named person owns this server."
            };
            CheckResult::server(id, Status::Unknown, why)
        } else {
            // R1's per-deployment operator fact replaces this neutral wording.
            let tail = if ops_present { " This server is run by a hosting provider; its operations login is present." } else { "" };
            CheckResult::server(id, Status::Pass, format!("{summary}{tail}"))
        };
        out.insert(0, server);
        out
    }

    fn item_owner(&self, check_id: &str, kind: SubjectKind, subject_name: &str, mode: OwnerMode) -> Option<OwnerLabel> {
        (check_id == NAMED_LOGINS.id
            && mode == OwnerMode::Hosted
            && kind == SubjectKind::Login
            && subject_name.eq_ignore_ascii_case(OPS_LOGIN))
        .then_some(OwnerLabel::Alakazam)
    }
}

// ── access.mfa ───────────────────────────────────────────────────────

/// `access.mfa@1`. Detected by the `auth.mfaPolicy` field in the settings
/// snapshot, never by a version number (K2 Q6). On a build without it the
/// check reads unknown.
pub struct Mfa;

impl Collector for Mfa {
    fn id(&self) -> &'static str {
        "access.mfa"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &MFA_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let settings = serde_json::to_value(&*ctx.settings)
            .map_err(|_| CollectError::new(ErrorCode::Internal, "the settings snapshot couldn't be read"))?;
        let policy = settings.pointer("/auth/mfaPolicy").and_then(Value::as_str).map(str::to_string);
        let mut facts = json!({"mfaOnThisBuild": policy.is_some(), "mfaPolicy": policy});
        let mut redactions = Vec::new();
        if policy.is_some() {
            let src = read_users_file(&ctx.k2_home)?;
            let (kept, dropped) = allow_fields(
                &src,
                &["users[].username", "users[].role", "users[].disabled", "users[].mfa.enrolledAt", "users[].mfa.method"],
            );
            facts["users"] = kept.get("users").cloned().unwrap_or_else(|| json!([]));
            redactions = dropped;
        }
        Ok(collected(
            facts,
            format!("settings auth.mfaPolicy; file ~/.k2/{USERS_FILE} users[].{{username, role, disabled, mfa.enrolledAt, mfa.method}}"),
            SourceKind::File,
            format!("~/.k2/settings.json, {}", users_ref()),
            redactions,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = MFA_ADMINS.id;
        if !facts.get("mfaOnThisBuild").and_then(Value::as_bool).unwrap_or(false) {
            return vec![CheckResult::server(id, Status::Unknown, concat!("MFA isn't available on this ", product_name!(), " build."))];
        }
        let policy = s(facts, "mfaPolicy").unwrap_or("");
        let users: &[Value] = facts.get("users").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let missing: Vec<String> = users
            .iter()
            .filter(|u| !u.get("disabled").and_then(Value::as_bool).unwrap_or(false))
            .filter(|u| matches!(s(u, "role"), Some("owner") | Some("admin")))
            .filter(|u| u.pointer("/mfa/enrolledAt").is_none_or(Value::is_null))
            .filter_map(|u| s(u, "username").map(str::to_string))
            .collect();
        match policy {
            "admins" | "everyone" if missing.is_empty() => vec![CheckResult::server(
                id,
                Status::Pass,
                format!("MFA policy is `{policy}` and every Owner and Admin is enrolled."),
            )],
            "admins" | "everyone" => {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                vec![CheckResult::server(id, Status::Gap, format!("Not enrolled in MFA: {list}."))
                    .with_fix(format!("MFA is optional by default. Turn on MFA for admins in Settings → Access → Sign-in, and ask {list} to enrol."))]
            }
            "off" | "optional" => vec![CheckResult::server(
                id,
                Status::Gap,
                format!("MFA policy is `{policy}`, so Owners and Admins can sign in without it."),
            )],
            _ => vec![CheckResult::server(id, Status::Unknown, "The MFA policy has a value this check doesn't know.")],
        }
    }
}

// ── access.sso ───────────────────────────────────────────────────────

/// `access.sso@1`. SSO isn't on any build yet (K2 Q6); with no identity
/// provider configured the check passes ("SSO isn't in use. It's
/// optional."), as the pack's stub rule says. The rule for configured
/// providers is in [`Sso::evaluate`] for when the source exists.
pub struct Sso;

impl Collector for Sso {
    fn id(&self) -> &'static str {
        "access.sso"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &SSO_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let settings = serde_json::to_value(&*ctx.settings)
            .map_err(|_| CollectError::new(ErrorCode::Internal, "the settings snapshot couldn't be read"))?;
        // No SSO source on this build: the connection list (vault engine
        // metadata) isn't readable here yet. `configReadable` stays true
        // only while no connection is configured.
        let configured = settings.pointer("/auth/sso").is_some();
        Ok(collected(
            json!({"ssoOnThisBuild": false, "connections": [], "configReadable": !configured}),
            "settings auth.sso (SSO connections: not on this build)",
            SourceKind::Constant,
            "~/.k2/settings.json",
            Vec::new(),
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = SSO.id;
        if !facts.get("configReadable").and_then(Value::as_bool).unwrap_or(true) {
            return vec![CheckResult::server(id, Status::Unknown, "SSO is configured but its settings can't be read.")];
        }
        let conns: &[Value] = facts.get("connections").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        if conns.is_empty() {
            return vec![CheckResult::server(id, Status::Pass, "SSO isn't in use. It's optional.")];
        }
        let day = 24 * 3_600_000;
        let mut bad = Vec::new();
        for c in conns {
            let name = s(c, "name").unwrap_or("?").to_string();
            let ok = c.get("lastCheckOk").and_then(Value::as_bool).unwrap_or(false);
            let fresh = c.get("lastCheckAt").and_then(Value::as_i64).is_some_and(|at| ctx.now_ms - at <= day);
            if !ok || !fresh {
                bad.push(name);
            }
        }
        if bad.is_empty() {
            vec![CheckResult::server(id, Status::Pass, "Every identity provider passed its re-check in the last 24 h.")]
        } else {
            let list = bad.iter().map(|b| format!("`{b}`")).collect::<Vec<_>>().join(", ");
            vec![CheckResult::server(id, Status::Gap, format!("Re-check failed or older than 24 h: {list}."))
                .with_fix(format!("Check the identity provider {list} in Settings → Access → Sign-in."))]
        }
    }
}

// ── access.auth_policy ───────────────────────────────────────────────

/// `access.auth_policy@1`: the lockout constants and the password policy.
pub struct AuthPolicy;

impl Collector for AuthPolicy {
    fn id(&self) -> &'static str {
        "access.auth_policy"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &POLICY_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        // A missing file (or field) is the default policy the daemon enforces.
        let (policy, source, dropped) = match read_json(&ctx.k2_home.join(USERS_FILE))? {
            Some(src) => {
                let (kept, dropped) = allow_fields(
                    &src,
                    &["policy.minLength", "policy.requireSpecial", "policy.requireNumber", "policy.requireUppercase"],
                );
                match kept.get("policy") {
                    Some(p) if p.is_object() => (p.clone(), "file", dropped),
                    _ => (default_policy(), "default", dropped),
                }
            }
            None => (default_policy(), "default", Vec::new()),
        };
        let min = policy.get("minLength").and_then(Value::as_u64);
        if min.is_none() {
            return Err(CollectError::new(ErrorCode::ParseFailed, "the password policy has no minimum length"));
        }
        Ok(collected(
            json!({
                "policy": policy,
                "policySource": source,
                "lockoutThreshold": crate::connect_users::LOCKOUT_THRESHOLD,
                "lockoutMinutes": crate::connect_users::LOCKOUT_DURATION_MINUTES,
                "appLoginLockout": {
                    "threshold": crate::signin_guard::PAIR_LIMIT,
                    "minutes": crate::signin_guard::LOCK_SECS / 60,
                },
                // 0.46.20: both doors count per login and address, per
                // login from every address, and per address (crate::signin_guard).
                "lockoutScope": {
                    "perLoginAndAddress": crate::signin_guard::PAIR_LIMIT,
                    "perLogin": crate::signin_guard::ACCOUNT_LIMIT,
                    "perAddress": crate::signin_guard::ADDRESS_LIMIT,
                    "windowMinutes": crate::signin_guard::WINDOW_SECS / 60,
                    "addressBlockMinutes": crate::signin_guard::ADDRESS_LOCK_SECS / 60,
                    "maxLockMinutes": crate::signin_guard::MAX_LOCK_SECS / 60,
                },
            }),
            format!("file ~/.k2/{USERS_FILE} policy; const connect_users::LOCKOUT_THRESHOLD, LOCKOUT_DURATION_MINUTES"),
            SourceKind::File,
            users_ref(),
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = LOCKOUT_PASSWORD.id;
        let Some(min) = facts.pointer("/policy/minLength").and_then(Value::as_u64) else {
            return vec![CheckResult::server(id, Status::Unknown, "The password policy can't be read.")];
        };
        let threshold = facts.get("lockoutThreshold").and_then(Value::as_u64).unwrap_or(0);
        let minutes = facts.get("lockoutMinutes").and_then(Value::as_i64).unwrap_or(0);
        let lockout = format!("Lockout after {threshold} failures for {minutes} min (a {} constant).", crate::brand::PRODUCT_NAME);
        if min >= 8 {
            vec![CheckResult::server(id, Status::Pass, format!("{lockout} Minimum password length {min}."))]
        } else {
            vec![CheckResult::server(id, Status::Gap, format!("{lockout} Minimum password length is {min}, under 8."))]
        }
    }
}

fn default_policy() -> Value {
    let p = crate::connect_users::PasswordPolicy::default();
    json!({
        "minLength": p.min_length,
        "requireSpecial": p.require_special,
        "requireNumber": p.require_number,
        "requireUppercase": p.require_uppercase,
    })
}

// ── access.user_events ───────────────────────────────────────────────

/// One line of `auth-audit.jsonl`, already parsed.
pub(super) struct AuditLine {
    pub v: Value,
}

/// Both generations of the auth log, oldest first, plus each file's name
/// and size. Unparseable lines are counted, never kept.
pub(super) fn read_auth_log(home: &Path) -> Result<Option<(Vec<AuditLine>, Vec<(String, u64)>, usize)>, CollectError> {
    let mut lines = Vec::new();
    let mut files = Vec::new();
    let mut bad = 0usize;
    let mut any = false;
    for name in [AUTH_LOG_OLD, AUTH_LOG] {
        let p = home.join(name);
        let meta = match std::fs::metadata(&p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(CollectError::new(ErrorCode::ReadFailed, "the login log couldn't be read")),
        };
        any = true;
        if meta.len() > MAX_JSON_BYTES {
            return Err(CollectError::new(ErrorCode::ReadFailed, "the login log is too big to read"));
        }
        files.push((name.to_string(), meta.len()));
        let text = std::fs::read(&p).map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the login log couldn't be read"))?;
        for raw in text.split(|b| *b == b'\n') {
            if raw.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Value>(raw) {
                Ok(v) if v.is_object() => lines.push(AuditLine { v }),
                _ => bad += 1,
            }
        }
    }
    Ok(any.then_some((lines, files, bad)))
}

/// A line's outcome is a success (`ok`, or `ok <detail>` on switch lines).
fn is_ok(outcome: &str) -> bool {
    outcome == "ok" || outcome.starts_with("ok ")
}

/// The daily-count prefix of a client IP: `a.b.c.0/24` for IPv4 (and
/// IPv4-mapped IPv6), the first 48 bits for IPv6. None for `-` or junk.
pub fn ip_prefix(ip: &str) -> Option<String> {
    let t = ip.trim();
    let addr: IpAddr = t
        .parse()
        .ok()
        .or_else(|| t.parse::<std::net::SocketAddr>().ok().map(|s| s.ip()))
        .or_else(|| t.trim_start_matches('[').trim_end_matches(']').parse().ok())?;
    let v4 = |a: Ipv4Addr| {
        let o = a.octets();
        format!("{}/24", Ipv4Addr::new(o[0], o[1], o[2], 0))
    };
    Some(match addr {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(m) => v4(m),
            None => {
                let g = a.segments();
                format!("{}/48", Ipv6Addr::new(g[0], g[1], g[2], 0, 0, 0, 0, 0))
            }
        },
    })
}

/// The `user` a line is stored with (R-5): a failed line's name that
/// matches no account is `unknown_username`; a match is stored in its
/// account's form. Never gated on the running version (Q25).
pub fn stored_user(user: &str, failed: bool, accounts: &HashSet<String>) -> String {
    if !failed || user == UNKNOWN_USERNAME {
        return user.to_string();
    }
    let norm = user.trim().to_ascii_lowercase();
    if !norm.is_empty() && accounts.contains(&norm) {
        norm
    } else {
        UNKNOWN_USERNAME.to_string()
    }
}

/// `access.user_events@1`: the login log (R-5).
pub struct UserEvents;

impl Collector for UserEvents {
    fn id(&self) -> &'static str {
        "access.user_events"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &EVENTS_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let query = format!("file ~/.k2/{AUTH_LOG_OLD}, ~/.k2/{AUTH_LOG} lines {{event, user, outcome, ingress, actor, ts}}; ip as daily failed counts per /24 or /48");
        let source_ref = format!("~/.k2/{AUTH_LOG}");
        let redactions = vec![
            "ip (kept only as daily failed-login counts per /24 or /48 prefix)".to_string(),
            "client".to_string(),
            format!("user on failed lines with no matching account (stored as {UNKNOWN_USERNAME})"),
            "every other field".to_string(),
        ];
        let Some((lines, files, unparseable)) = read_auth_log(&ctx.k2_home)? else {
            return Ok(collected(json!({"present": false}), query, SourceKind::File, source_ref, redactions, None));
        };
        let accounts = account_names(&ctx.k2_home);
        let mut rows: Vec<Value> = Vec::with_capacity(lines.len());
        let mut failed_day: BTreeMap<String, u64> = BTreeMap::new();
        let mut prefix_day: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
        let mut unknown_day: BTreeMap<String, u64> = BTreeMap::new();
        let (mut oldest, mut newest): (Option<i64>, Option<i64>) = (None, None);
        for l in &lines {
            let v = &l.v;
            let ts = s(v, "ts").unwrap_or("");
            let at = parse_ts_ms(ts);
            if let Some(at) = at {
                oldest = Some(oldest.map_or(at, |o| o.min(at)));
                newest = Some(newest.map_or(at, |n| n.max(at)));
            }
            let outcome = s(v, "outcome").unwrap_or("");
            let failed = !is_ok(outcome);
            let user = stored_user(s(v, "user").unwrap_or(""), failed, &accounts);
            if failed {
                let day = at.map(day_of).unwrap_or_else(|| "unknown".to_string());
                *failed_day.entry(day.clone()).or_default() += 1;
                if user == UNKNOWN_USERNAME {
                    *unknown_day.entry(day.clone()).or_default() += 1;
                }
                if let Some(p) = s(v, "ip").and_then(ip_prefix) {
                    *prefix_day.entry(day).or_default().entry(p).or_default() += 1;
                }
            }
            let mut row = Map::new();
            row.insert("ts".into(), json!(ts));
            row.insert("event".into(), json!(s(v, "event").unwrap_or("")));
            row.insert("user".into(), json!(user));
            row.insert("outcome".into(), json!(outcome));
            row.insert("ingress".into(), json!(s(v, "ingress").unwrap_or("")));
            if let Some(a) = s(v, "actor") {
                row.insert("actor".into(), json!(a));
            }
            rows.push(Value::Object(row));
        }
        let total = rows.len();
        let dropped_rows = total.saturating_sub(MAX_EVENT_ROWS);
        let rows: Vec<Value> = rows.into_iter().skip(dropped_rows).collect();
        let facts = json!({
            "present": true,
            "files": files.iter().map(|(n, b)| json!({"name": n, "bytes": b})).collect::<Vec<_>>(),
            "rotated": files.iter().any(|(n, _)| n == AUTH_LOG_OLD),
            "lines": total,
            "unparseable": unparseable,
            "oldestKeptMs": oldest,
            "newestMs": newest,
            "failedPerDay": failed_day,
            "failedPerPrefixPerDay": prefix_day,
            "unknownUsernamePerDay": unknown_day,
            "eventRowsKept": rows.len(),
            "eventRowsDropped": dropped_rows,
            "events": rows,
        });
        let window = oldest.zip(newest);
        Ok(collected(facts, query, SourceKind::File, source_ref, redactions, window))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let mut reason = "Login history can't be shown as complete: the log rotates and drops old records.".to_string();
        if let Some(oldest) = facts.get("oldestKeptMs").and_then(Value::as_i64) {
            reason.push_str(&format!(" Oldest kept record: {} ({} days ago).", day_of(oldest), whole_days(ctx.now_ms - oldest)));
        }
        vec![CheckResult::server(LOGIN_LOG_COMPLETE.id, Status::Unknown, reason)]
    }
}

// ── access.grants ────────────────────────────────────────────────────

/// Toggle names in `agent-access-set` lines and the switch column each
/// writes (`sidecar_routes.rs`). Used only to say who turned a switch on,
/// where the log still has it; a switch with no line reads "not on
/// record". B-3i's shared toggle table replaces this.
const TOGGLE_COLUMNS: &[(&str, &str)] = &[
    ("agents_hire", "agents_can_hire_agents"),
    ("app_users", "agents_can_manage_app_users"),
    ("apps_manage_full", "agents_can_manage_apps_full"),
    ("apps_open", "agents_can_publish_open_apps"),
    ("chat_manage", "agents_can_manage_chat"),
    ("chat_refresh", "agents_can_refresh_chat"),
    ("compute", "agents_can_use_compute"),
    ("compute_manage", "agents_can_manage_compute"),
    ("compute_operate", "agents_can_operate_compute"),
    ("db_upgrade", "agents_can_upgrade_postgres"),
    ("desktop", "agents_can_use_desktop"),
    ("gardens_manage", "agents_can_manage_gardens"),
    ("org_chart_manage", "agents_can_manage_org_chart"),
    ("permission_cards", "agents_can_request_permissions"),
    ("projects_manage", "agents_can_manage_projects"),
    ("sim", "agents_can_use_sim"),
    ("vault_manage", "agents_can_manage_vault"),
];

/// The switch that only lets an agent ask (Q8): not a standing grant.
pub const CAN_ASK_COLUMN: &str = "agents_can_request_permissions";

/// `access.grants@1`: standing grants, derived (§4.1).
pub struct Grants;

impl Collector for Grants {
    fn id(&self) -> &'static str {
        "access.grants"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &GRANTS_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let (projects, sql) = read_projects(&conn)?;
        // Who turned each switch on: the latest `agent-access-set` line.
        let mut set_by: BTreeMap<(String, &'static str), (String, Option<i64>)> = BTreeMap::new();
        if let Ok(Some((lines, _, _))) = read_auth_log(&ctx.k2_home) {
            for l in &lines {
                if s(&l.v, "event") != Some("agent-access-set") {
                    continue;
                }
                let outcome = s(&l.v, "outcome").unwrap_or("");
                let mut parts = outcome.split_whitespace();
                let (Some("ok"), Some(handle), Some(tv)) = (parts.next(), parts.next(), parts.next()) else { continue };
                let Some((toggle, value)) = tv.split_once('=') else { continue };
                let Some((_, col)) = TOGGLE_COLUMNS.iter().find(|(t, _)| *t == toggle) else { continue };
                if value != "true" {
                    set_by.remove(&(handle.to_ascii_lowercase(), *col));
                    continue;
                }
                let by = s(&l.v, "user").unwrap_or("").to_string();
                let at = s(&l.v, "ts").and_then(parse_ts_ms);
                set_by.insert((handle.to_ascii_lowercase(), *col), (by, at));
            }
        }
        let mut switches = Vec::new();
        let mut can_ask = Vec::new();
        for p in &projects {
            for (col, on) in &p.switches {
                if !on {
                    continue;
                }
                if *col == CAN_ASK_COLUMN {
                    can_ask.push(json!({"workspaceId": p.id, "agent": p.name, "note": "can ask for access"}));
                    continue;
                }
                let who = set_by.get(&(p.name.to_ascii_lowercase(), *col));
                switches.push(json!({
                    "workspaceId": p.id,
                    "agent": p.name,
                    "principal": p.principal,
                    "column": col,
                    "grantedBy": who.map(|w| w.0.clone()),
                    "grantedAtMs": who.and_then(|w| w.1),
                }));
            }
        }
        let principals: BTreeMap<&str, Option<&String>> = projects.iter().map(|p| (p.id.as_str(), p.principal.as_ref())).collect();
        let (vault_readable, vault_grants, expiring) = match ctx.vault_meta.grants() {
            Ok(gs) => {
                let expiring = gs.iter().filter(|g| g.expires_at.is_some()).count();
                let standing: Vec<Value> = gs
                    .iter()
                    .filter(|g| g.expires_at.is_none())
                    .map(|g| {
                        json!({
                            "grantId": g.grant_id,
                            "secretId": g.secret_id,
                            "consumer": g.consumer,
                            "delivery": g.delivery,
                            "grantedBy": g.granted_by,
                            "grantedAtMs": g.granted_at,
                            "principal": principals.get(g.consumer.as_str()).copied().flatten(),
                        })
                    })
                    .collect();
                (true, standing, expiring)
            }
            Err(_) => (false, Vec::new(), 0),
        };
        let facts = json!({
            "switchColumns": SWITCH_COLUMNS.len(),
            "switches": switches,
            "canAsk": can_ask,
            "vaultReadable": vault_readable,
            "vaultGrants": vault_grants,
            "expiringVaultGrants": expiring,
        });
        Ok(collected(
            facts,
            format!("{sql}; vault grants metadata WHERE expires_at IS NULL; file ~/.k2/{AUTH_LOG} agent-access-set lines"),
            SourceKind::Table,
            "k2.db:projects, vault.db:grants",
            vec!["projects.path".into(), "vault grants: values never read".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = STANDING_GRANTS.id;
        let empty = Vec::new();
        let switches = facts.get("switches").and_then(Value::as_array).unwrap_or(&empty);
        let vault = facts.get("vaultGrants").and_then(Value::as_array).unwrap_or(&empty);
        let vault_readable = facts.get("vaultReadable").and_then(Value::as_bool).unwrap_or(false);
        let mut out = Vec::new();
        // (granted at, description, by) for the "oldest" line.
        let mut dated: Vec<(i64, String, String)> = Vec::new();
        for sw in switches {
            let ws = s(sw, "workspaceId").unwrap_or("");
            let agent = s(sw, "agent").unwrap_or(ws);
            let col = s(sw, "column").unwrap_or("");
            let by = s(sw, "grantedBy").filter(|b| !b.is_empty());
            let at = sw.get("grantedAtMs").and_then(Value::as_i64);
            let reason = match (at, by) {
                (Some(at), Some(by)) => format!("No expiry. Turned on {} by {by}.", day_of(at)),
                _ => "No expiry. Who turned it on isn't on record.".to_string(),
            };
            if let (Some(at), Some(by)) = (at, by) {
                dated.push((at, format!("switch {col} on {agent}"), by.to_string()));
            }
            out.push(CheckResult::item(
                id,
                Subject::new(SubjectKind::Grant, format!("{ws}:{col}"), format!("{agent}: {col}"), s(sw, "principal").map(str::to_string)),
                Status::Gap,
                reason,
            ));
        }
        for g in vault {
            let gid = s(g, "grantId").unwrap_or("");
            let consumer = s(g, "consumer").unwrap_or("");
            let by = s(g, "grantedBy").unwrap_or("");
            let at = g.get("grantedAtMs").and_then(Value::as_i64);
            let reason = match at {
                Some(at) => format!("No expiry. Granted {} by {by}.", day_of(at)),
                None => format!("No expiry. Granted by {by}."),
            };
            if let Some(at) = at {
                dated.push((at, format!("vault grant to {consumer}"), by.to_string()));
            }
            out.push(CheckResult::item(
                id,
                Subject::new(
                    SubjectKind::Grant,
                    gid,
                    format!("{consumer}: {} ({})", s(g, "secretId").unwrap_or(""), s(g, "delivery").unwrap_or("")),
                    s(g, "principal").map(str::to_string),
                ),
                Status::Gap,
                reason,
            ));
        }
        let n = out.len();
        let server = if n > 0 {
            let mut reason = format!("{n} standing grant{} {} no expiry or review on record.", if n == 1 { "" } else { "s" }, if n == 1 { "has" } else { "have" });
            if let Some((at, what, by)) = dated.iter().min_by_key(|d| d.0) {
                reason.push_str(&format!(" Oldest: {}, {what}, granted by {by}.", day_of(*at)));
            }
            CheckResult::server(id, Status::Gap, reason)
        } else if !vault_readable {
            CheckResult::server(id, Status::Unknown, "The vault's grants can't be read, so standing grants can't be counted.")
        } else {
            let ask = facts.get("canAsk").and_then(Value::as_array).map_or(0, Vec::len);
            let tail = if ask > 0 { format!(" {ask} agent{} can ask for access (not a grant).", if ask == 1 { "" } else { "s" }) } else { String::new() };
            CheckResult::server(id, Status::Pass, format!("No standing grants on record.{tail}"))
        };
        out.insert(0, server);
        out
    }
}
