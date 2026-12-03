//! K5's daemon after its commit (brand k5, macOS; handover PRD 6.9 steps
//! 11-14, 7.2-7.4; checklist C7): the commit line and the re-key, decided
//! from the vault's own audit chain; then the import record to `stored`
//! and K2's retire modes. Run once at every start after the marker step,
//! on its own thread: each step that didn't finish is tried again at the
//! next start (S9, T42). The steps and their rules are
//! `k2_core::k5_bridge::after_commit`.

use k2_core::k5_bridge::after_commit::{run, Chain, MacSystem};

/// The re-key's audit line and who it is stamped as (`system:k5-handover`).
const REKEY_AUDIT: &str = "k5-handover-rekey";
const ACTOR: &str = "k5-handover";
/// The commit's audit line (S1, T39).
const COMMIT_AUDIT: &str = "k5-handover";

fn rekey() -> Result<(), String> {
    let v = crate::vault::get().map_err(|e| format!("the vault isn't open ({})", e.code))?;
    v.rekey_as_system(ACTOR, REKEY_AUDIT).map_err(|e| format!("{}: {}", e.code, e.hint))
}

/// The chain for commit `id`, from the open vault (`vault::get()`, never a
/// file's presence): K5's daemon always opens or creates its vault, so a
/// vault that isn't open is a stop (tried again at the next start), never
/// "nothing to re-key". The read checks the header, every row's MAC and
/// the chain's end (`last_audit_seq_for`); tamper stops it too.
fn chain(id: &str) -> Result<Option<Chain>, String> {
    let v = crate::vault::get().map_err(|e| format!("the vault isn't open ({})", e.code))?;
    let seqs = v.last_audit_seq_for(&[(COMMIT_AUDIT, Some(id)), (REKEY_AUDIT, None)]).map_err(|e| format!("{}: {}", e.code, e.hint))?;
    Ok(Some(Chain { commit: seqs[0], rekey: seqs[1] }))
}

/// The commit line, carrying commit `id` (the marker's).
fn add_commit_line(id: &str) -> Result<(), String> {
    let v = crate::vault::get().map_err(|e| format!("the vault isn't open ({})", e.code))?;
    v.audit_note(COMMIT_AUDIT, &k2_vault::policy::Actor::System(ACTOR.into()), id).map_err(|e| e.hint)
}

/// Start the steps on their own thread (they run K2's programs and the
/// vault's re-key; nothing waits for them).
pub fn spawn() {
    let _ = std::thread::Builder::new().name("k5-after-commit".into()).spawn(|| {
        let Some(real_home) = k2_core::k5_bridge::real_home::real_user_home() else { return };
        let k5_home = k2_core::paths::k5_home_in(&real_home);
        let sys = MacSystem {
            real_home: real_home.clone(),
            k2_app: std::path::PathBuf::from("/Applications/K2.app"),
            vault_service: k2_core::brand::ids::KEYCHAIN_VAULT.to_string(),
            rekey: &rekey,
            chain: &chain,
            add_commit_line: &add_commit_line,
            marker_bytes: Default::default(),
        };
        match run(&k5_home, &sys) {
            Ok(None) => {}
            Ok(Some(rec)) => k2_core::log_debug!("[k5-after-commit] {}: re-key {}, K2's copies {}", rec.result, rec.rekey, rec.k2_copies),
            Err(e) => k2_core::log_debug!("ERROR [k5-after-commit] {e} (the next start tries again)"),
        }
    });
}
