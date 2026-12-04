//! Second-step sign-in factors (plan-sso-hydra-mfa F0, 0.47.2): one core
//! shared by Connect logins and App users.
//!
//! - **TOTP** ([`totp`]): RFC 6238, SHA-1, 6 digits, 30 s, ±1 step,
//!   constant-time compare, and a replay guard: a code is accepted only for
//!   a time step later than the last accepted one, recorded with a
//!   conditional UPDATE so two sign-ins racing with one code can't both pass.
//! - **Recovery codes** ([`recovery`]): 10 one-time codes, kept as keyed
//!   digests; a used code is refused.
//! - **Secrets in the vault** ([`secrets`]): seeds and the recovery-code key
//!   are `system` entries of engine `auth-factors`, behind the
//!   [`FactorSecrets`] seam (the daemon's vault adapter implements it;
//!   k2-core doesn't link the vault). k2.db (migration 0351) holds only
//!   references and metadata. A vault that isn't open fails every check
//!   closed ([`FactorError::VaultLocked`]).
//!
//! **The recovery-code key's life.** One key per server, made the first time
//! codes are issued. Each digest row keeps the key's id
//! ([`recovery::key_id`]). A code whose row carries another key's id (the
//! key was lost with a vault restore, or destroyed on purpose) answers
//! [`FactorError::Corrupt`], never `WrongCode`, so it is not counted as a
//! failed attempt. Making a key while digests from another key exist is
//! logged. Rotating: destroy the `recovery-key` entry; the next issue makes
//! a new key (logged), and every subject whose codes carry the old id is
//! asked for a new set at their next sign-in
//! ([`recovery_codes_need_reissue`], which M1 checks after the second step
//! passes by authenticator). Until then their old codes are refused as
//! `Corrupt`, so a person with no authenticator left needs an admin reset.
//!
//! No counters or lockout here: every failure comes back typed, and the
//! caller counts it in the sign-in guard (`crate::signin_guard`) with the
//! password's keys. No audit rows here either: the routes write them. No
//! error or `Debug` output carries a seed, code or digest.
//!
//! Dark: no route, CLI verb or setting calls this module yet (M1/U1 do).

pub mod recovery;
pub mod secrets;
pub mod totp;

#[cfg(test)]
mod tests;

use rusqlite::{params, Connection, OptionalExtension};
use zeroize::Zeroizing;

pub use secrets::FactorSecrets;

/// A pending TOTP enrolment must be confirmed within this long.
pub const PENDING_TTL_SECS: i64 = 600;
/// The only method this build stores.
pub const METHOD_TOTP: &str = "totp";
const STATUS_PENDING: &str = "pending";
const STATUS_ACTIVE: &str = "active";
/// Longest subject id or scope accepted.
const MAX_SUBJECT_PART: usize = 256;

/// Who a factor belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// A Connect login, by its id.
    Connect { login_id: String },
    /// An App user: the App's service id and the principal's id.
    AppUser { service_id: String, principal_id: String },
}

impl Subject {
    fn kind(&self) -> &'static str {
        match self {
            Subject::Connect { .. } => "connect",
            Subject::AppUser { .. } => "app_user",
        }
    }

    fn scope(&self) -> &str {
        match self {
            Subject::Connect { .. } => "",
            Subject::AppUser { service_id, .. } => service_id,
        }
    }

    fn id(&self) -> &str {
        match self {
            Subject::Connect { login_id } => login_id,
            Subject::AppUser { principal_id, .. } => principal_id,
        }
    }

    fn validate(&self) -> Result<(), FactorError> {
        let ok = |s: &str| !s.contains('\0') && s.len() <= MAX_SUBJECT_PART;
        let scope_ok = match self {
            Subject::Connect { .. } => true,
            Subject::AppUser { service_id, .. } => !service_id.trim().is_empty() && ok(service_id),
        };
        if self.id().trim().is_empty() || !ok(self.id()) || !scope_ok {
            return Err(FactorError::BadSubject);
        }
        Ok(())
    }

    /// The bytes a recovery digest binds to: kind, scope and id, NUL apart.
    pub(crate) fn digest_input(&self) -> Vec<u8> {
        [self.kind().as_bytes(), self.scope().as_bytes(), self.id().as_bytes()].join(&0u8)
    }
}

/// Why a factor operation didn't pass. `WrongCode`, `Replayed` and
/// `Malformed` are failed attempts ([`FactorError::is_failed_attempt`]);
/// the rest mean the check couldn't be made, and the sign-in is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactorError {
    /// The vault isn't open: no seed or key can be read (fail closed).
    VaultLocked,
    /// No factor of that kind (or no pending enrolment) for the subject.
    NotEnrolled,
    /// The pending enrolment is older than [`PENDING_TTL_SECS`].
    EnrolmentExpired,
    /// The code doesn't match.
    WrongCode,
    /// A right code for a step already used, or older than one used.
    Replayed,
    /// Not a code's shape.
    Malformed,
    /// The subject's ids are empty, too long or hold a NUL.
    BadSubject,
    /// A row points at a secret the vault doesn't have, or a stored value
    /// has the wrong shape. Fails closed.
    Corrupt(String),
    /// The database or vault refused (fixed words and codes only).
    Store(String),
}

impl FactorError {
    /// Does this count as a failed sign-in attempt?
    pub fn is_failed_attempt(&self) -> bool {
        matches!(self, FactorError::WrongCode | FactorError::Replayed | FactorError::Malformed)
    }
}

impl std::fmt::Display for FactorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FactorError::VaultLocked => f.write_str("this server's vault is locked, so the second step can't be checked"),
            FactorError::NotEnrolled => f.write_str("no second step is set up for this sign-in"),
            FactorError::EnrolmentExpired => f.write_str("the authenticator set-up expired; start again"),
            FactorError::WrongCode => f.write_str("that code isn't right"),
            FactorError::Replayed => f.write_str("that code was already used; wait for the next one"),
            FactorError::Malformed => f.write_str("that isn't a code"),
            FactorError::BadSubject => f.write_str("not a sign-in this server knows"),
            FactorError::Corrupt(w) => write!(f, "the second-step record is damaged: {w}"),
            FactorError::Store(w) => write!(f, "the second-step store failed: {w}"),
        }
    }
}

impl std::error::Error for FactorError {}

fn db(e: rusqlite::Error) -> FactorError {
    FactorError::Store(format!("database: {}", e.sqlite_error_code().map(|c| format!("{c:?}")).unwrap_or_else(|| "error".into())))
}

/// A started TOTP enrolment: what the person's authenticator app needs.
/// Shown once; `Debug` hides the seed.
pub struct TotpEnrolment {
    pub factor_id: String,
    /// `otpauth://totp/…` for a QR code.
    pub otpauth_uri: Zeroizing<String>,
    /// The seed in base32, for typing in by hand.
    pub secret_base32: Zeroizing<String>,
}

impl std::fmt::Debug for TotpEnrolment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpEnrolment").field("factor_id", &self.factor_id).finish_non_exhaustive()
    }
}

/// A fresh set of recovery codes, shown once; `Debug` hides them.
pub struct RecoveryCodes(pub Vec<Zeroizing<String>>);

impl std::fmt::Debug for RecoveryCodes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecoveryCodes({} codes)", self.0.len())
    }
}

/// Which factor passed a second step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passed {
    /// An authenticator code, for this time step.
    Totp { step: u64 },
    /// A recovery code; this many are left.
    Recovery { left: u32 },
}

/// What a subject has set up (no secrets; for settings, People and the
/// compliance report).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub totp_enrolled_at: Option<i64>,
    pub totp_last_used_at: Option<i64>,
    pub totp_pending: bool,
    pub recovery_codes_left: u32,
}

/// The label an authenticator app shows: `issuer` is the brand's product
/// name with this server's name (`K5 (alice.k5.dev)` in brand k5),
/// `account` the person's sign-in name. The caller builds both from the
/// brand and the server's names; nothing here spells a product name.
pub struct OtpLabel<'a> {
    pub issuer: &'a str,
    pub account: &'a str,
}

/// The issuer label for `server_name`, from the brand.
pub fn otp_issuer(server_name: &str) -> String {
    format!("{} ({server_name})", crate::brand::PRODUCT_NAME)
}

struct FactorRow {
    id: String,
    secret_ref: String,
    created_at: i64,
    last_step: Option<i64>,
}

fn find_row(conn: &Connection, s: &Subject, status: &str) -> Result<Option<FactorRow>, FactorError> {
    conn.query_row(
        "SELECT id, secret_ref, created_at, last_step FROM auth_factors
         WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3 AND method = ?4 AND status = ?5",
        params![s.kind(), s.scope(), s.id(), METHOD_TOTP, status],
        |r| Ok(FactorRow { id: r.get(0)?, secret_ref: r.get(1)?, created_at: r.get(2)?, last_step: r.get(3)? }),
    )
    .optional()
    .map_err(db)
}

fn seed_for(secrets: &dyn FactorSecrets, row: &FactorRow) -> Result<Zeroizing<Vec<u8>>, FactorError> {
    if !row.secret_ref.starts_with(secrets::TOTP_PREFIX) {
        return Err(FactorError::Corrupt("a factor names an entry outside its engine".into()));
    }
    let seed = secrets.get(&row.secret_ref)?.ok_or_else(|| FactorError::Corrupt("a factor's seed is missing".into()))?;
    if seed.len() != totp::SEED_BYTES {
        return Err(FactorError::Corrupt("a factor's seed has the wrong length".into()));
    }
    Ok(seed)
}

fn unix(now: i64) -> Result<u64, FactorError> {
    u64::try_from(now).map_err(|_| FactorError::Store("the clock is before 1970".into()))
}

fn totp_err(r: totp::Reject) -> FactorError {
    match r {
        totp::Reject::Malformed => FactorError::Malformed,
        totp::Reject::Wrong => FactorError::WrongCode,
        totp::Reject::Replayed => FactorError::Replayed,
    }
}

/// Start (or restart) TOTP set-up: a new seed in the vault and a pending
/// row. An earlier pending set-up is replaced. An active factor stays in
/// force until [`confirm_totp`] replaces it.
pub fn begin_totp(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    label: &OtpLabel<'_>,
    now: i64,
) -> Result<TotpEnrolment, FactorError> {
    subject.validate()?;
    let mut seed = Zeroizing::new([0u8; totp::SEED_BYTES]);
    getrandom::getrandom(&mut seed[..]).map_err(|e| FactorError::Store(format!("random: {e}")))?;
    let factor_id = uuid::Uuid::new_v4().simple().to_string();
    let secret_ref = format!("{}{factor_id}", secrets::TOTP_PREFIX);
    secrets.put_new(&secret_ref, &seed[..])?;

    let old = find_row(conn, subject, STATUS_PENDING)?;
    let tx = conn.unchecked_transaction().map_err(db)?;
    if let Some(o) = &old {
        tx.execute("DELETE FROM auth_factors WHERE id = ?1", params![o.id]).map_err(db)?;
    }
    tx.execute(
        "INSERT INTO auth_factors (id, subject_kind, subject_scope, subject_id, method, status, secret_ref, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![factor_id, subject.kind(), subject.scope(), subject.id(), METHOD_TOTP, STATUS_PENDING, secret_ref, now],
    )
    .map_err(db)?;
    tx.commit().map_err(db)?;
    if let Some(o) = old {
        secrets.destroy(&o.secret_ref)?;
    }
    Ok(TotpEnrolment {
        factor_id,
        otpauth_uri: Zeroizing::new(totp::otpauth_uri(label.issuer, label.account, &seed[..])),
        secret_base32: Zeroizing::new(totp::base32(&seed[..])),
    })
}

/// Finish TOTP set-up with the first code from the person's app. The
/// pending factor becomes the active one (replacing any earlier active
/// factor, whose seed is destroyed) and the code's step is recorded.
pub fn confirm_totp(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    code: &str,
    now: i64,
) -> Result<u64, FactorError> {
    subject.validate()?;
    let pending = find_row(conn, subject, STATUS_PENDING)?.ok_or(FactorError::NotEnrolled)?;
    if now > pending.created_at + PENDING_TTL_SECS {
        return Err(FactorError::EnrolmentExpired);
    }
    let seed = seed_for(secrets, &pending)?;
    let step = totp::accept(&seed, code, unix(now)?, None).map_err(totp_err)?;
    let step_i = i64::try_from(step).map_err(|_| FactorError::Store("time step out of range".into()))?;
    let old = find_row(conn, subject, STATUS_ACTIVE)?;
    let tx = conn.unchecked_transaction().map_err(db)?;
    if let Some(o) = &old {
        tx.execute("DELETE FROM auth_factors WHERE id = ?1", params![o.id]).map_err(db)?;
    }
    let n = tx
        .execute(
            "UPDATE auth_factors SET status = ?1, confirmed_at = ?2, last_step = ?3, last_used_at = ?2
             WHERE id = ?4 AND status = ?5",
            params![STATUS_ACTIVE, now, step_i, pending.id, STATUS_PENDING],
        )
        .map_err(db)?;
    if n != 1 {
        return Err(FactorError::NotEnrolled);
    }
    tx.commit().map_err(db)?;
    if let Some(o) = old {
        secrets.destroy(&o.secret_ref)?;
    }
    Ok(step)
}

/// Check an authenticator code for the subject's active factor and record
/// its step. Fails closed when the vault is locked.
pub fn verify_totp(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    code: &str,
    now: i64,
) -> Result<u64, FactorError> {
    subject.validate()?;
    let row = find_row(conn, subject, STATUS_ACTIVE)?.ok_or(FactorError::NotEnrolled)?;
    let seed = seed_for(secrets, &row)?;
    let last = row.last_step.map(u64::try_from).transpose().map_err(|_| FactorError::Corrupt("a negative time step".into()))?;
    let step = totp::accept(&seed, code, unix(now)?, last).map_err(totp_err)?;
    record_step(conn, &row.id, step, now)?;
    Ok(step)
}

/// Store `step` as the factor's last accepted step, only if it is later
/// than the stored one. Two sign-ins racing with one code both pass the
/// check above; only one of them moves the step, the other is `Replayed`.
fn record_step(conn: &Connection, factor_id: &str, step: u64, now: i64) -> Result<(), FactorError> {
    let step_i = i64::try_from(step).map_err(|_| FactorError::Store("time step out of range".into()))?;
    let n = conn
        .execute(
            "UPDATE auth_factors SET last_step = ?1, last_used_at = ?2
             WHERE id = ?3 AND status = ?4 AND (last_step IS NULL OR last_step < ?1)",
            params![step_i, now, factor_id, STATUS_ACTIVE],
        )
        .map_err(db)?;
    if n != 1 {
        return Err(FactorError::Replayed);
    }
    Ok(())
}

/// A recovery-code key and its id.
struct RecoveryKey {
    key: Zeroizing<Vec<u8>>,
    id: String,
}

/// Write a log line (and, in tests, keep it for the test to read).
fn log_event(line: String) {
    crate::log_debug!("[auth-factors] {line}");
    #[cfg(test)]
    tests::EVENTS.with(|v| v.borrow_mut().push(line));
}

/// The recovery-code key; made (once) when `create` and missing. Making
/// one while digests from another key exist is logged (rotation, or a key
/// lost with a vault restore).
fn recovery_key(conn: &Connection, secrets: &dyn FactorSecrets, create: bool) -> Result<Option<RecoveryKey>, FactorError> {
    let check = |k: Zeroizing<Vec<u8>>| {
        if k.len() == recovery::KEY_BYTES {
            let id = recovery::key_id(&k);
            Ok(RecoveryKey { key: k, id })
        } else {
            Err(FactorError::Corrupt("the recovery-code key has the wrong length".into()))
        }
    };
    if let Some(k) = secrets.get(secrets::RECOVERY_KEY)? {
        return check(k).map(Some);
    }
    if !create {
        return Ok(None);
    }
    let mut k = Zeroizing::new([0u8; recovery::KEY_BYTES]);
    getrandom::getrandom(&mut k[..]).map_err(|e| FactorError::Store(format!("random: {e}")))?;
    if let Err(e) = secrets.put_new(secrets::RECOVERY_KEY, &k[..]) {
        // Another call made it first: use theirs. Anything else stands.
        return match secrets.get(secrets::RECOVERY_KEY)? {
            Some(theirs) => check(theirs).map(Some),
            None => Err(e),
        };
    }
    let made = check(Zeroizing::new(k.to_vec()))?;
    let (subjects, codes): (i64, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM (SELECT DISTINCT subject_kind, subject_scope, subject_id
                                           FROM auth_recovery_codes WHERE key_id != ?1)),
                    (SELECT COUNT(*) FROM auth_recovery_codes WHERE key_id != ?1)",
            params![made.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db)?;
    if codes > 0 {
        log_event(format!(
            "new recovery-code key {} made while {codes} code(s) of {subjects} sign-in(s) carry another key; they are asked for a new set at their next sign-in",
            made.id
        ));
    }
    Ok(Some(made))
}

/// Make a new set of recovery codes for the subject, replacing any earlier
/// set (used or not). The codes are returned once and kept only as digests.
pub fn issue_recovery_codes(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    now: i64,
) -> Result<RecoveryCodes, FactorError> {
    subject.validate()?;
    let key = recovery_key(conn, secrets, true)?.ok_or_else(|| FactorError::Store("no recovery-code key".into()))?;
    let codes = recovery::generate().map_err(FactorError::Store)?;
    let tx = conn.unchecked_transaction().map_err(db)?;
    tx.execute(
        "DELETE FROM auth_recovery_codes WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3",
        params![subject.kind(), subject.scope(), subject.id()],
    )
    .map_err(db)?;
    for c in &codes {
        let norm = recovery::normalize(c).ok_or_else(|| FactorError::Corrupt("a made code doesn't read back".into()))?;
        tx.execute(
            "INSERT INTO auth_recovery_codes (subject_kind, subject_scope, subject_id, digest, key_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![subject.kind(), subject.scope(), subject.id(), recovery::digest(&key.key, subject, &norm), key.id, now],
        )
        .map_err(db)?;
    }
    tx.commit().map_err(db)?;
    Ok(RecoveryCodes(codes))
}

fn recovery_left(conn: &Connection, s: &Subject) -> Result<u32, FactorError> {
    conn.query_row(
        "SELECT COUNT(*) FROM auth_recovery_codes
         WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3 AND used_at IS NULL",
        params![s.kind(), s.scope(), s.id()],
        |r| r.get::<_, u32>(0),
    )
    .map_err(db)
}

/// Spend one recovery code. A code already used, another subject's code or
/// a made-up one is `WrongCode`. Fails closed when the vault is locked.
pub fn use_recovery_code(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    code: &str,
    now: i64,
) -> Result<u32, FactorError> {
    subject.validate()?;
    let norm = recovery::normalize(code).ok_or(FactorError::Malformed)?;
    let Some(key) = recovery_key(conn, secrets, false)? else {
        return if recovery_left(conn, subject)? > 0 {
            Err(FactorError::Corrupt("recovery codes exist but their key is missing".into()))
        } else {
            Err(FactorError::NotEnrolled)
        };
    };
    // The subject's codes, by whether they were made under this key.
    let (ours, others): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(key_id = ?4), 0), COALESCE(SUM(key_id != ?4), 0) FROM auth_recovery_codes
             WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3",
            params![subject.kind(), subject.scope(), subject.id(), key.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db)?;
    if ours == 0 && others == 0 {
        return Err(FactorError::NotEnrolled);
    }
    if ours == 0 {
        // Made under a key this server no longer holds: not the person's
        // mistake, so not a failed attempt. A new set is needed.
        return Err(FactorError::Corrupt("these recovery codes were made with a key this server no longer has".into()));
    }
    let n = conn
        .execute(
            "UPDATE auth_recovery_codes SET used_at = ?1
             WHERE subject_kind = ?2 AND subject_scope = ?3 AND subject_id = ?4 AND digest = ?5 AND key_id = ?6
               AND used_at IS NULL",
            params![now, subject.kind(), subject.scope(), subject.id(), recovery::digest(&key.key, subject, &norm), key.id],
        )
        .map_err(db)?;
    if n != 1 {
        return Err(FactorError::WrongCode);
    }
    recovery_left(conn, subject)
}

/// Should the subject be given a new set of recovery codes? True when any
/// of their codes was made under a key other than the current one (or the
/// key is gone). M1 asks after the second step passes by authenticator.
/// Needs the vault (the key's id); locked: `VaultLocked`.
pub fn recovery_codes_need_reissue(conn: &Connection, secrets: &dyn FactorSecrets, subject: &Subject) -> Result<bool, FactorError> {
    subject.validate()?;
    let current = recovery_key(conn, secrets, false)?.map(|k| k.id).unwrap_or_default();
    let stale: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM auth_recovery_codes
             WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3 AND key_id != ?4",
            params![subject.kind(), subject.scope(), subject.id(), current],
            |r| r.get(0),
        )
        .map_err(db)?;
    Ok(stale > 0)
}

/// The one second-step check every door calls: six digits go to the
/// authenticator, a recovery-code shape to the recovery codes, anything
/// else is `Malformed`.
pub fn verify_second_step(
    conn: &Connection,
    secrets: &dyn FactorSecrets,
    subject: &Subject,
    code: &str,
    now: i64,
) -> Result<Passed, FactorError> {
    if totp::normalize(code).is_some() {
        return verify_totp(conn, secrets, subject, code, now).map(|step| Passed::Totp { step });
    }
    if recovery::normalize(code).is_some() {
        return use_recovery_code(conn, secrets, subject, code, now).map(|left| Passed::Recovery { left });
    }
    subject.validate()?;
    Err(FactorError::Malformed)
}

/// Remove every factor and recovery code of the subject (the person turns
/// the second step off, or an admin resets it). Seeds are destroyed first;
/// if the vault can't, nothing is removed. The caller bumps the login's
/// session epoch.
pub fn remove_all(conn: &Connection, secrets: &dyn FactorSecrets, subject: &Subject) -> Result<(), FactorError> {
    subject.validate()?;
    let refs: Vec<String> = {
        let mut st = conn
            .prepare("SELECT secret_ref FROM auth_factors WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3")
            .map_err(db)?;
        let rows = st.query_map(params![subject.kind(), subject.scope(), subject.id()], |r| r.get(0)).map_err(db)?;
        rows.collect::<Result<_, _>>().map_err(db)?
    };
    for r in &refs {
        secrets.destroy(r)?;
    }
    let tx = conn.unchecked_transaction().map_err(db)?;
    for table in ["auth_factors", "auth_recovery_codes"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3"),
            params![subject.kind(), subject.scope(), subject.id()],
        )
        .map_err(db)?;
    }
    tx.commit().map_err(db)
}

/// What the subject has set up. Needs no vault.
pub fn summary(conn: &Connection, subject: &Subject) -> Result<Summary, FactorError> {
    subject.validate()?;
    let active: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT confirmed_at, last_used_at FROM auth_factors
             WHERE subject_kind = ?1 AND subject_scope = ?2 AND subject_id = ?3 AND method = ?4 AND status = ?5",
            params![subject.kind(), subject.scope(), subject.id(), METHOD_TOTP, STATUS_ACTIVE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db)?;
    Ok(Summary {
        totp_enrolled_at: active.and_then(|a| a.0),
        totp_last_used_at: active.and_then(|a| a.1),
        totp_pending: find_row(conn, subject, STATUS_PENDING)?.is_some(),
        recovery_codes_left: recovery_left(conn, subject)?,
    })
}
