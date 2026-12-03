//! K5's daemon after its commit (brand k5, macOS; handover PRD 6.9 steps
//! 11-14, 7.2-7.4; checklist C7): the import record to `stored` with one
//! commit line in the vault's audit chain, the vault's re-key to a fresh
//! key, then K2's own retire modes. Run once at every start after the
//! marker step, on its own thread: each step that didn't finish is tried
//! again at the next start (S9, T42). The steps and their rules are
//! `k2_core::k5_bridge::after_commit`.

use k2_core::k5_bridge::after_commit::{run, MacSystem};
use k2_core::k5_bridge::import_record::ImportRecord;

/// The re-key's audit line and who it is stamped as (`system:k5-handover`).
const REKEY_AUDIT: &str = "k5-handover-rekey";
const ACTOR: &str = "k5-handover";
/// The commit's audit line (S1, T39).
const COMMIT_AUDIT: &str = "k5-handover";

fn rekey() -> Result<(), String> {
    let v = crate::vault::get().map_err(|e| format!("the vault isn't open ({})", e.code))?;
    v.rekey_as_system(ACTOR, REKEY_AUDIT).map_err(|e| format!("{}: {}", e.code, e.hint))
}

fn audit(rec: &ImportRecord) {
    // Names and counts only.
    let detail = format!(
        "from K2 {}: {} servers ({} signed in), {} passwords, Connect {}, vault key {}",
        rec.from_version, rec.servers.total, rec.servers.signed_in, rec.remembered_passwords, rec.connect, rec.vault_key
    );
    match crate::vault::get() {
        Ok(v) => {
            if let Err(e) = v.audit_note(COMMIT_AUDIT, &k2_vault::policy::Actor::System(ACTOR.into()), &detail) {
                k2_core::log_debug!("ERROR [k5-after-commit] the commit's audit line: {}", e.hint);
            }
        }
        Err(e) => k2_core::log_debug!("ERROR [k5-after-commit] the vault is closed ({}): the commit's audit line waits", e.code),
    }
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
            audit: &audit,
        };
        match run(&k5_home, &sys) {
            Ok(None) => {}
            Ok(Some(rec)) => k2_core::log_debug!("[k5-after-commit] {}: re-key {}, K2's copies {}", rec.result, rec.rekey, rec.k2_copies),
            Err(e) => k2_core::log_debug!("ERROR [k5-after-commit] {e} (the next start tries again)"),
        }
    });
}
