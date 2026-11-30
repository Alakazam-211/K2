//! What the SOC 2 report card reads from this daemon (build pack
//! `build-k5-report-card-r0-v1` §2.5 R-1 and R-10, §3.8). Everything is
//! read in this process, with the functions the routes use: never over
//! HTTP, never with the owner token. Collectors put every JSON body through
//! their own field allow-lists.
//!
//! - [`LiveReads`] ([`DaemonReads`]): the full `/boot-status` body, the
//!   cached update check (never fetches), the vault doctor (as the Owner
//!   sees it), the tunnel's booleans (the trait's default) and the daemon
//!   user's own non-root `sudo -n -l`; for B-11, the fixed OS read commands
//!   (the daemon's user, never root), the root helper's `compliance
//!   nft-input-policy` (only through a helper probed as `Root`; never on
//!   macOS) and the provider firewall record with the current public
//!   view's hash. `system_root` keeps the trait's default (`/`). K2's card
//!   answers check stays the trait's default (unavailable) until
//!   `card_answers` lands.
//! - [`LiveVaultMeta`] ([`VaultMetaReader`]): the vault's key home, tamper
//!   yes / no and lock state, and grant metadata. No decrypt, no key, no
//!   value: it never holds the vault past one call.
//! - [`LiveVaultChain`] ([`VaultChainCheck`]): `k2-vault`'s bounded verify
//!   on a read-only snapshot; only its result crosses. **[Steward]** And
//!   (S-1) when the vault's own full check last started and what it found
//!   (`LocalVault::last_full_audit_check`: an instant and integers), which
//!   a walk's pass waits for.
//! - A vault that isn't open (locked, or failed to open) reads unknown:
//!   status says `locked`, the chain is `unknown (locked)`, grants and the
//!   doctor are `vault_locked`.
//! - Fence: the framework's `NoFenceSource` until K2's per-session
//!   `FenceState` record lands, so the fence state reads unknown
//!   and never fenced.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use k2_core::compliance::{
    BreakKind, ChainCheck, ChainUnknown, CollectError, DaemonReads, ErrorCode, FullCheckOutcome, GrantMeta, NftRead,
    OsCommand, OsOutput, SudoListOutput, SudoRequest, VaultChainCheck, VaultFullCheck, VaultMetaReader, VaultStatusMeta,
};
use k2_vault::vault::{AuditBreak, AuditChainCheck, FullAuditCheck, FullAuditOutcome, WAL_WARN_BYTES};
use k2_vault::{Actor, Consumer, ConsumerKind, ListFilter, LocalVault, SecretStore, Selector};
use serde_json::{json, Value};

/// The in-process daemon reads (R-10).
pub struct LiveReads {
    /// A test's own vault; `None` (the daemon) reads the daemon's vault.
    vault: Option<Arc<LocalVault>>,
}

impl LiveReads {
    /// The daemon's reads, on the daemon's vault.
    pub fn daemon() -> Self {
        Self { vault: None }
    }

    /// Tests: the same reads on the test's own vault.
    #[cfg(test)]
    pub(crate) fn with_vault(vault: Arc<LocalVault>) -> Self {
        Self { vault: Some(vault) }
    }
}

impl DaemonReads for LiveReads {
    fn boot_status(&self) -> Result<Value, CollectError> {
        Ok(crate::boot_status::full_view_value(&k2_core::app_settings::load()))
    }

    fn update_latest(&self) -> Result<Value, CollectError> {
        Ok(crate::update_routes::latest_known_value())
    }

    fn vault_doctor(&self) -> Result<Value, CollectError> {
        let vault = open_vault(&self.vault)?;
        crate::vault_routes::doctor_for_compliance(&vault)
            .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the vault doctor couldn't run"))
    }

    fn sudo_list(&self, req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
        sudo_list(req)
    }

    fn os_command(&self, cmd: &OsCommand) -> Result<OsOutput, CollectError> {
        os_command(cmd)
    }

    /// Only a helper the probe found as `Root` is asked; the probe's own
    /// `helper version` JSON says whether it has the op. In unit tests the
    /// probe is the root helper's seam (missing), so nothing is called.
    fn nft_input_policy(&self) -> NftRead {
        let st = crate::root_helper::state();
        let version = (st.kind == crate::root_helper::Kind::Root).then_some(st.version_json.as_ref()).flatten();
        k2_core::compliance::nft_input_policy_via_helper(version, |argv| crate::root_helper::call(argv, None))
    }

    /// As `GET /cli/firewall/ports` reads it: who applies the list, K2
    /// Web's apply note (unix seconds), and the current public view's hash.
    fn firewall_view(&self) -> Result<Value, CollectError> {
        let cfg = k2_core::firewall::load_checked()
            .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the firewall settings couldn't be read"))?;
        let port = crate::apps::box_service_routes::daemon_ports().first().copied().unwrap_or(0);
        let view_hash = crate::firewall::public_view_hash(port)
            .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the firewall view couldn't be built"))?;
        let upstream = cfg.upstream.as_ref().map(|a| {
            json!({
                "hash": a.hash,
                "provider": a.provider,
                "appliedAt": a.applied_at,
                "recordedAt": a.recorded_at,
                "by": a.by,
            })
        });
        Ok(json!({ "managedBy": cfg.managed_by(), "upstream": upstream, "viewHash": view_hash }))
    }
}

#[cfg(not(test))]
fn os_command(cmd: &OsCommand) -> Result<OsOutput, CollectError> {
    k2_core::compliance::os_command_in_daemon(cmd)
}

/// Tests never run a real OS command: every one reads as not installed
/// (`source_missing`), so its check reads unknown.
#[cfg(test)]
fn os_command(_cmd: &OsCommand) -> Result<OsOutput, CollectError> {
    Err(CollectError::unavailable("no OS commands in this test"))
}

#[cfg(not(test))]
fn sudo_list(req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
    k2_core::compliance::sudo_list_in_daemon(req)
}

/// Tests never run a real `sudo`: a test sets the output it wants here.
#[cfg(test)]
pub(crate) static FAKE_SUDO: Mutex<Option<SudoListOutput>> = Mutex::new(None);

#[cfg(test)]
fn sudo_list(_req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
    FAKE_SUDO
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or(CollectError::unavailable("no sudo output in this test"))
}

/// A reader's own vault when it has one, else the daemon's
/// (`crate::vault::get()`).
fn vault_of(own: &Option<Arc<LocalVault>>) -> Result<Arc<LocalVault>, k2_vault::VaultError> {
    match own {
        Some(v) => Ok(Arc::clone(v)),
        None => crate::vault::get(),
    }
}

fn open_vault(own: &Option<Arc<LocalVault>>) -> Result<Arc<LocalVault>, CollectError> {
    vault_of(own).map_err(|_| CollectError::new(ErrorCode::VaultLocked, "the vault is locked"))
}

// ── the vault [Steward] ─────────────────────────────────────────────────

/// Vault status and grant metadata (R-1). Add metadata methods only.
pub struct LiveVaultMeta {
    /// A test's own vault; `None` (the daemon) reads the daemon's vault.
    vault: Option<Arc<LocalVault>>,
}

impl LiveVaultMeta {
    /// The daemon's reader, on the daemon's vault.
    pub fn daemon() -> Self {
        Self { vault: None }
    }

    /// Tests: the same reader on the test's own vault.
    #[cfg(test)]
    pub(crate) fn with_vault(vault: Arc<LocalVault>) -> Self {
        Self { vault: Some(vault) }
    }
}

impl VaultMetaReader for LiveVaultMeta {
    fn status(&self) -> Result<VaultStatusMeta, CollectError> {
        Ok(match vault_of(&self.vault) {
            Ok(v) => status_meta(&v.status()),
            Err(_) => VaultStatusMeta { key_home: None, tamper: None, locked: true },
        })
    }

    fn grants(&self) -> Result<Vec<GrantMeta>, CollectError> {
        let vault = open_vault(&self.vault)?;
        grant_meta(&vault)
    }
}

/// The status fields a collector may keep (R-10): key home, tamper yes /
/// no, lock state. Never the tamper text.
pub(crate) fn status_meta(st: &k2_vault::VaultStatus) -> VaultStatusMeta {
    VaultStatusMeta { key_home: Some(st.key_home.clone()), tamper: Some(st.tamper != "ok"), locked: false }
}

/// Every grant the Owner can see, as metadata (R-1): ids, consumer,
/// delivery, who and when. Grants carry no value; nothing is decrypted.
/// One secret whose grants can't be read fails the whole read (unknown).
/// A grant row that fails its MAC is left out of the list, and the vault
/// flags tamper for it (the card's tamper check shows it).
pub(crate) fn grant_meta(v: &LocalVault) -> Result<Vec<GrantMeta>, CollectError> {
    let failed = |_| CollectError::new(ErrorCode::ReadFailed, "the vault's grants couldn't be read");
    let filter = ListFilter { include_system: true, scope: None, include_destroyed: false };
    let mut out = Vec::new();
    for m in v.list(&filter, &Actor::Owner).map_err(failed)? {
        for g in v.grants(&Selector::Id(m.id.clone()), &Actor::Owner).map_err(failed)? {
            out.push(GrantMeta {
                consumer: consumer_label(&g.consumer),
                delivery: g.delivery.as_str().to_string(),
                // Vault rows always write RFC 3339; an unreadable time
                // reads as the oldest possible, never as new.
                granted_at: text_ts_ms(&g.granted_at).unwrap_or(0),
                expires_at: g.expires_at.as_deref().and_then(text_ts_ms),
                grant_id: g.id,
                secret_id: g.secret_id,
                granted_by: g.granted_by,
            });
        }
    }
    Ok(out)
}

/// A workspace consumer is its `projects.id` (how the Access and Agents
/// collectors key workspaces); any other is `kind:id` (`app:…`,
/// `published_service:…`).
fn consumer_label(c: &Consumer) -> String {
    match c.kind {
        ConsumerKind::Workspace => c.id.clone(),
        _ => c.label(),
    }
}

/// A vault TEXT timestamp as unix ms: RFC 3339 (what the vault writes),
/// or SQLite's `YYYY-MM-DD HH:MM:SS` in UTC.
pub(crate) fn text_ts_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(t.timestamp_millis());
    }
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok().map(|t| t.and_utc().timestamp_millis())
}

/// The vault audit chain check (§3.8): `k2-vault`'s snapshot verify. The
/// key and the rows stay in `k2-vault`; this sees only the result.
pub struct LiveVaultChain {
    /// A test's own vault; `None` (the daemon) reads the daemon's vault.
    vault: Option<Arc<LocalVault>>,
}

impl LiveVaultChain {
    /// The daemon's check, on the daemon's vault.
    pub fn daemon() -> Self {
        Self { vault: None }
    }

    /// Tests: the same check on the test's own vault.
    #[cfg(test)]
    pub(crate) fn with_vault(vault: Arc<LocalVault>) -> Self {
        Self { vault: Some(vault) }
    }
}

impl VaultChainCheck for LiveVaultChain {
    fn verify_audit_chain_at(&self, deadline: Instant) -> ChainCheck {
        let Ok(vault) = vault_of(&self.vault) else { return ChainCheck::Unknown { why: ChainUnknown::Locked } };
        let r = vault.verify_audit_chain_at(deadline);
        note_wal(vault.audit_wal_bytes(), k2_core::compliance::now_ms());
        chain_check(r)
    }

    /// S-1: the vault's own full check (open, the minute tick, a rekey).
    /// None while the vault is locked.
    fn last_full_check(&self) -> Option<VaultFullCheck> {
        vault_of(&self.vault).ok()?.last_full_audit_check().map(full_check)
    }
}

/// `k2-vault`'s full-check record as the framework's.
pub(crate) fn full_check(c: FullAuditCheck) -> VaultFullCheck {
    VaultFullCheck {
        started: c.started,
        outcome: match c.outcome {
            FullAuditOutcome::Clean => FullCheckOutcome::Clean,
            FullAuditOutcome::Tamper { seq } => FullCheckOutcome::Tamper { seq },
            FullAuditOutcome::Failed => FullCheckOutcome::Failed,
        },
    }
}

/// `k2-vault`'s result as the framework's.
pub(crate) fn chain_check(r: AuditChainCheck) -> ChainCheck {
    match r {
        AuditChainCheck::Ok { rows } => ChainCheck::Ok { rows },
        AuditChainCheck::BrokenAt { seq, kind } => ChainCheck::BrokenAt {
            seq,
            kind: match kind {
                AuditBreak::Gap => BreakKind::Gap,
                AuditBreak::Changed => BreakKind::Changed,
            },
        },
        AuditChainCheck::Incomplete { checked, total } => ChainCheck::Incomplete { checked, total },
        AuditChainCheck::ReadFailed => ChainCheck::Unknown { why: ChainUnknown::ReadFailed },
    }
}

// ── the vault `-wal` warning (§3.8) ─────────────────────────────────────

/// The last-run line's warning when the vault's `-wal` file was over
/// 256 MiB during the run. Never a check's status.
pub const WAL_WARNING: &str = "The vault's write-ahead log is over 256 MiB.";

/// The vault `-wal` size the last chain check saw, and when (unix ms).
static WAL_SEEN: Mutex<Option<(u64, i64)>> = Mutex::new(None);

pub(crate) fn note_wal(bytes: u64, at_ms: i64) {
    *WAL_SEEN.lock().unwrap_or_else(|p| p.into_inner()) = Some((bytes, at_ms));
}

/// [`WAL_WARNING`] for a run that started at `started_ms` (and finished at
/// `finished_ms`, when it has), if its chain check saw a `-wal` over
/// 256 MiB. Kept in memory: a restart forgets it until the next run.
pub fn wal_warning(started_ms: i64, finished_ms: Option<i64>) -> Option<&'static str> {
    let (bytes, at) = (*WAL_SEEN.lock().unwrap_or_else(|p| p.into_inner()))?;
    let in_run = at >= started_ms && finished_ms.is_none_or(|f| at <= f);
    (bytes > WAL_WARN_BYTES && in_run).then_some(WAL_WARNING)
}

#[cfg(test)]
#[path = "compliance_reads_tests.rs"]
mod tests;
