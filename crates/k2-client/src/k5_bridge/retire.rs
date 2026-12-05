//! Removing K2's old copies after the switch (PRD 7.4, M7, v2.1 V1).
//!
//! Two headless modes, each in the binary that created the items:
//! - `k2-daemon --retire-k2-vault-keys` deletes `dev.k2.vault` `kek`,
//!   `kek.next`, `anchor`, then `k5-retire`;
//! - the app's `--retire-k2-app-items` deletes every `dev.k2.connect.
//!   host-token`, `host-password`, `dev.k2.voice.device` and
//!   `dev.k2.connect.account` item, then `dev.k2.app-retire`.
//!
//! K5 runs them after its commit, with the one-time retire secret on
//! **stdin** (32 raw bytes; never in argv, the environment or a file).
//! Each checks, before it deletes anything:
//! 1. the secret's SHA-256 equals the hash item this binary created at the
//!    serve (and that item's access is still exactly this program's);
//! 2. the real home only (the user record's; every variable ignored); for
//!    the vault mode `~/.k2` must be a link to `~/.k5`;
//! 3. K5's marker is in the real `~/.k5` and its owner program satisfies
//!    K5's daemon requirement (Developer ID, `dev.k5.app.daemon`);
//! 4. vault mode: the real `vault.db`'s header names the same vault as
//!    K2's own anchor, with a higher generation, and none of K2's keys opens
//!    it (K5's new key replaced K2's on this very vault); app mode: K5's
//!    import record says `stored`;
//! 5. no switch is pending.
//!
//! Anything missing or wrong deletes nothing. The state-5 cleanup (no
//! secret; K2's app runs it by itself when it finds K2's copies left on a
//! computer K5 owns) runs checks 2–5, which prove K5 has everything, and
//! asks nobody (Rosson 12-05: the cleanup is automatic once K5 confirmed
//! everything arrived, never a second prompt). Each mode prints one JSON
//! line: names and counts, never values; [`plain_words`] says a refusal
//! plainly.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use zeroize::{Zeroize, Zeroizing};

use super::keychain::Keychain;
use super::peer::{developer_id_requirement, CodeCheck, K5_DAEMON_ID};
use super::secret_buf::SecretBuf;

/// The daemon binary's mode.
pub const VAULT_MODE_ARG: &str = "--retire-k2-vault-keys";
/// The app binary's mode.
pub const APP_MODE_ARG: &str = "--retire-k2-app-items";
/// The state-5 cleanup: the mode without a secret; checks 2–5 decide, and
/// nobody is asked (Rosson 12-05). The flag keeps its 0.46.20 spelling.
pub const CONFIRM_HERE_ARG: &str = "--confirm-here";

/// The retire secret's length.
pub const SECRET_LEN: usize = 32;
/// The daemon's hash item: `dev.k2.vault` / `k5-retire`.
pub const VAULT_HASH_ACCOUNT: &str = "k5-retire";
/// The app's hash item: `dev.k2.app-retire` / `k5-retire`.
pub const APP_HASH_SERVICE: &str = "dev.k2.app-retire";
pub const APP_HASH_ACCOUNT: &str = "k5-retire";
/// The vault's key items, in delete order (`kek.backup`: the narrowing's
/// backup item, `keychain_exact::backup_account("kek")`, when a stop left one).
pub const VAULT_ACCOUNTS: [&str; 4] = ["kek", "kek.next", "kek.backup", "anchor"];
/// The app set's services (brand k2's names), in delete order.
pub const APP_SERVICES: [&str; 4] =
    ["dev.k2.connect.host-token", "dev.k2.connect.host-password", "dev.k2.voice.device", "dev.k2.connect.account"];

/// K2's vault service by this build's brand (`dev.k2.vault`).
pub fn vault_service() -> &'static str {
    crate::brand::ids::KEYCHAIN_VAULT
}

/// Read the secret from stdin: exactly 32 bytes, at most 33 read. Anything
/// else is no secret.
pub fn read_secret(r: &mut impl Read) -> Option<Zeroizing<[u8; SECRET_LEN]>> {
    let mut buf = Zeroizing::new([0u8; SECRET_LEN + 1]);
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    if got != SECRET_LEN {
        return None;
    }
    let mut out = Zeroizing::new([0u8; SECRET_LEN]);
    out.copy_from_slice(&buf[..SECRET_LEN]);
    Some(out)
}

/// SHA-256 of the secret (what the hash items hold, raw).
pub fn digest(secret: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(secret).into()
}

/// Constant-time equality.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    std::hint::black_box(d) == 0
}

/// What a vault header says, and whether any of K2's keys opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultHeader {
    pub vault_id: String,
    pub gen: u64,
    pub a_k2_key_opens_it: bool,
}

/// Reads a vault's header (k2-vault, in the daemon).
pub trait VaultProbe {
    /// The header of `<vault_dir>/vault.db`, read-only, and whether any of
    /// `keys` opens it.
    fn header(&self, vault_dir: &Path, keys: &[&[u8]]) -> Result<VaultHeader, String>;
}

/// Why a mode deleted nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub detail: String,
}

fn no<T>(code: &'static str, detail: impl Into<String>) -> Result<T, Refused> {
    Err(Refused { code, detail: detail.into() })
}

/// What a mode prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub mode: &'static str,
    /// `ok`, `refused` (nothing deleted) or `partial` (a delete failed
    /// part-way; run again).
    pub result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub deleted: Vec<String>,
    pub not_found: Vec<String>,
}

impl Outcome {
    /// A run that deleted nothing.
    pub fn refused(mode: &'static str, r: Refused) -> Outcome {
        Outcome { mode, result: "refused", reason: Some(r.code.into()), detail: Some(r.detail), deleted: vec![], not_found: vec![] }
    }
    /// The exit code: 0 ok, 3 refused, 4 partial.
    pub fn exit_code(&self) -> i32 {
        match self.result {
            "ok" => 0,
            "refused" => 3,
            _ => 4,
        }
    }
    pub fn json_line(&self) -> String {
        serde_json::to_string(self).expect("outcome json")
    }
}

/// A cleanup's outcome in plain words for the screen: `None` when it
/// removed K2's copies (or there were none left); otherwise what stayed and
/// why, with nothing deleted on a refusal.
pub fn plain_words(o: &Outcome) -> Option<String> {
    match o.result {
        "ok" => None,
        "refused" => Some(match o.reason.as_deref() {
            Some("not-on-this-system") => "There's nothing of K2's to remove on this computer.".to_string(),
            _ => "K2\u{2019}s old copies of your sign-ins and vault key are still on this Mac. K5 couldn\u{2019}t confirm that everything arrived, so nothing was removed.".to_string(),
        }),
        _ => Some("Some of K2\u{2019}s old copies couldn\u{2019}t be removed. Nothing K5 needs was touched; open K2 again to try again.".to_string()),
    }
}

/// What the checks need.
pub struct Ctx<'a> {
    pub keychain: &'a dyn Keychain,
    pub code: &'a dyn CodeCheck,
    /// The user record's home ([`super::real_home::real_user_home`]).
    pub real_home: Option<PathBuf>,
}

/// What vouches for this run.
pub enum Proof<'a> {
    /// The retire secret from stdin (`None` when stdin gave none).
    Secret(Option<&'a [u8; SECRET_LEN]>),
    /// The state-5 cleanup: no secret; the arrival checks (2–5) alone
    /// decide, with no person step (Rosson 12-05).
    ArrivalChecked,
}

/// The argv rule: the mode's flag, and nothing else but
/// [`CONFIRM_HERE_ARG`]. A secret passed as an argument (or anything else)
/// refuses.
pub fn parse_args(args: &[String], mode: &str) -> Result<bool, Refused> {
    match args.get(1..).unwrap_or_default() {
        [m] if m == mode => Ok(false),
        [m, c] if m == mode && c == CONFIRM_HERE_ARG => Ok(true),
        _ => no("bad-arguments", format!("{mode} takes no arguments (the secret comes on stdin)")),
    }
}

fn check_secret(ctx: &Ctx, service: &str, account: &str, secret: Option<&[u8; SECRET_LEN]>) -> Result<(), Refused> {
    let Some(secret) = secret else {
        return no("no-secret", "no retire secret on stdin");
    };
    match ctx.keychain.access_is_ours(service, account) {
        Ok(true) => {}
        Ok(false) => return no("retire-hash-not-ours", format!("{service}/{account} isn't this program's own item")),
        Err(e) if e.code == "not-found" => return no("no-retire-hash", format!("no {service}/{account}")),
        Err(e) => return no("keychain-error", e.to_string()),
    }
    let mut buf = SecretBuf::with_capacity(64).map_err(|e| Refused { code: "keychain-error", detail: e.to_string() })?;
    match ctx.keychain.read_into(service, account, &mut buf) {
        Ok(true) => {}
        Ok(false) => return no("no-retire-hash", format!("no {service}/{account}")),
        Err(e) => return no("keychain-error", e.to_string()),
    }
    let mut d = digest(secret);
    let ok = ct_eq(buf.get(0..buf.len()), &d);
    d.zeroize();
    if !ok {
        return no("wrong-secret", "the retire secret doesn't match");
    }
    Ok(())
}

fn real_home<'c>(ctx: &'c Ctx<'_>) -> Result<&'c Path, Refused> {
    ctx.real_home.as_deref().ok_or(Refused { code: "no-home", detail: "this user has no home in the user record".into() })
}

fn check_linked(home: &Path) -> Result<(), Refused> {
    let k2 = crate::paths::k2_home_in(home);
    let k5 = crate::paths::k5_home_in(home);
    let meta = std::fs::symlink_metadata(&k2).map_err(|e| Refused { code: "home-not-moved", detail: format!("{} ({e})", k2.display()) })?;
    if !meta.file_type().is_symlink() {
        return no("home-not-moved", format!("{} isn't a link to {}", k2.display(), k5.display()));
    }
    match (std::fs::canonicalize(&k2), std::fs::canonicalize(&k5)) {
        (Ok(a), Ok(b)) if a == b => Ok(()),
        _ => no("home-not-moved", format!("{} doesn't lead to {}", k2.display(), k5.display())),
    }
}

fn check_marker(ctx: &Ctx, home: &Path) -> Result<(), Refused> {
    let k5 = crate::paths::k5_home_in(home);
    let real = std::fs::canonicalize(&k5).map_err(|e| Refused { code: "no-marker", detail: format!("{} ({e})", k5.display()) })?;
    let path = real.join(crate::takeover_marker::MARKER_FILE);
    let marker = match crate::takeover_marker::read_marker_at(&path) {
        Ok(Some(m)) => m,
        Ok(None) => return no("no-marker", format!("no marker at {}", path.display())),
        Err(e) => return no("no-marker", format!("{}: {e}", path.display())),
    };
    match ctx.code.satisfies(Path::new(&marker.owner_binary), &developer_id_requirement(K5_DAEMON_ID)) {
        Ok(true) => Ok(()),
        Ok(false) => no("marker-owner-not-k5", format!("{} isn't K5's daemon", marker.owner_binary)),
        Err(e) => no("marker-owner-not-k5", e),
    }
}

fn check_not_pending(home: &Path) -> Result<(), Refused> {
    match super::pending::pending_in(home) {
        super::pending::Pending::No => Ok(()),
        super::pending::Pending::Yes { path, .. } => no("pending", format!("a switch is pending ({})", path.display())),
    }
}

/// K2's anchor item: the vault it guards and its generation.
fn k2_anchor(ctx: &Ctx) -> Result<(String, u64), Refused> {
    #[derive(serde::Deserialize)]
    struct Anchor {
        #[serde(rename = "vaultId")]
        vault_id: Option<String>,
        gen: u64,
    }
    let mut buf = SecretBuf::with_capacity(4096).map_err(|e| Refused { code: "keychain-error", detail: e.to_string() })?;
    match ctx.keychain.read_into(vault_service(), "anchor", &mut buf) {
        Ok(true) => {}
        Ok(false) => return no("no-anchor", "K2's vault anchor isn't there"),
        Err(e) => return no("keychain-error", e.to_string()),
    }
    let a: Anchor = serde_json::from_slice(buf.get(0..buf.len())).map_err(|_| Refused { code: "no-anchor", detail: "K2's anchor is unreadable".into() })?;
    let id = a.vault_id.filter(|s| !s.is_empty()).ok_or(Refused { code: "no-anchor", detail: "K2's anchor names no vault".into() })?;
    Ok((id, a.gen))
}

fn check_vault(ctx: &Ctx, probe: &dyn VaultProbe, home: &Path) -> Result<(), Refused> {
    let (anchor_id, anchor_gen) = k2_anchor(ctx)?;
    let mut keys = SecretBuf::with_capacity(256).map_err(|e| Refused { code: "keychain-error", detail: e.to_string() })?;
    let mut ranges = Vec::new();
    for account in ["kek", "kek.next", "kek.backup"] {
        let start = keys.len();
        match ctx.keychain.read_into(vault_service(), account, &mut keys) {
            Ok(true) => ranges.push(start..keys.len()),
            Ok(false) => {}
            Err(e) => return no("keychain-error", e.to_string()),
        }
    }
    let key_refs: Vec<&[u8]> = ranges.iter().map(|r| keys.get(r.clone())).collect();
    let vault_dir = std::fs::canonicalize(crate::paths::k5_home_in(home))
        .map_err(|e| Refused { code: "vault-check", detail: e.to_string() })?
        .join("vault");
    let h = probe.header(&vault_dir, &key_refs).map_err(|e| Refused { code: "vault-check", detail: e })?;
    if h.vault_id != anchor_id {
        return no("vault-check", "the vault there isn't the one K2's anchor guards");
    }
    if h.gen <= anchor_gen {
        return no("vault-check", format!("the vault's generation {} isn't above K2's {anchor_gen}", h.gen));
    }
    if h.a_k2_key_opens_it {
        return no("vault-check", "K2's key still opens the vault (no new key yet)");
    }
    Ok(())
}

/// The vault mode's checks.
pub fn vault_checks(ctx: &Ctx, probe: &dyn VaultProbe, proof: &Proof) -> Result<(), Refused> {
    if let Proof::Secret(s) = proof {
        check_secret(ctx, vault_service(), VAULT_HASH_ACCOUNT, *s)?;
    }
    let home = real_home(ctx)?;
    check_linked(home)?;
    check_marker(ctx, home)?;
    check_vault(ctx, probe, home)?;
    check_not_pending(home)
}

/// The app mode's checks.
pub fn app_checks(ctx: &Ctx, proof: &Proof) -> Result<(), Refused> {
    if let Proof::Secret(s) = proof {
        check_secret(ctx, &crate::brand::keychain_service(APP_HASH_SERVICE), APP_HASH_ACCOUNT, *s)?;
    }
    let home = real_home(ctx)?;
    check_marker(ctx, home)?;
    let k5 = std::fs::canonicalize(crate::paths::k5_home_in(home)).map_err(|e| Refused { code: "no-import", detail: e.to_string() })?;
    if !super::records::import_stored(&k5) {
        return no("no-import", "K5's import record doesn't say stored");
    }
    check_not_pending(home)
}

fn delete_all(ctx: &Ctx, items: &[(String, String)], mode: &'static str) -> Outcome {
    let mut out = Outcome { mode, result: "ok", reason: None, detail: None, deleted: vec![], not_found: vec![] };
    for (service, account) in items {
        let name = format!("{service}/{account}");
        match ctx.keychain.delete(service, account) {
            Ok(true) => out.deleted.push(name),
            Ok(false) => out.not_found.push(name),
            Err(e) => {
                out.result = "partial";
                out.reason = Some(e.code.into());
                out.detail = Some(format!("{name}: {}", e.detail));
                return out;
            }
        }
    }
    out
}

/// Run the vault mode: the checks, then the deletes in order.
pub fn run_vault(ctx: &Ctx, probe: &dyn VaultProbe, proof: &Proof) -> Outcome {
    let mode = &VAULT_MODE_ARG[2..];
    if let Err(r) = vault_checks(ctx, probe, proof) {
        return Outcome::refused(mode, r);
    }
    let s = vault_service();
    let mut items: Vec<(String, String)> = VAULT_ACCOUNTS.iter().map(|a| (s.to_string(), a.to_string())).collect();
    items.push((s.to_string(), VAULT_HASH_ACCOUNT.to_string()));
    delete_all(ctx, &items, mode)
}

/// Run the app mode: the checks, then every app-set item, then the hash.
pub fn run_app(ctx: &Ctx, proof: &Proof) -> Outcome {
    let mode = &APP_MODE_ARG[2..];
    if let Err(r) = app_checks(ctx, proof) {
        return Outcome::refused(mode, r);
    }
    let mut items = Vec::new();
    for svc in APP_SERVICES {
        let svc = crate::brand::keychain_service(svc);
        match ctx.keychain.accounts(&svc) {
            Ok(accounts) => items.extend(accounts.into_iter().map(|a| (svc.clone(), a))),
            Err(e) => return Outcome::refused(mode, Refused { code: "keychain-error", detail: e.to_string() }),
        }
    }
    items.push((crate::brand::keychain_service(APP_HASH_SERVICE), APP_HASH_ACCOUNT.to_string()));
    delete_all(ctx, &items, mode)
}

#[cfg(test)]
#[path = "retire_tests.rs"]
mod tests;
