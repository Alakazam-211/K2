//! Password reset links for this server's logins (0.46.20).
//!
//! An Owner makes one for an Admin, Member or Voice & Chat only login; an
//! Admin only for a Member or Voice & Chat only login ([`may_make`]). There
//! is never a link for an Owner login, and an Admin never makes one for
//! another Admin. Agents never make one (the daemon's route takes a
//! person's credential and this computer's own user check first).
//!
//! A link is 32 random bytes (`k2pr_` + base64url), shown once to its
//! maker. Only its SHA-256 is kept, in `~/.k2/login-reset-links.json`
//! (0600), with the login, the maker and a 30-minute expiry. It works once:
//! [`take`] removes the row whatever it finds. A new link for the same
//! login cancels the older one.

use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::connect_users::Role;

/// What every link starts with.
pub const TOKEN_PREFIX: &str = "k2pr_";
/// How long a link lives.
pub const TTL_MINUTES: i64 = 30;

/// One link, as kept (the hash, never the link).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// SHA-256 of the whole link token, hex.
    pub hash: String,
    pub login: String,
    /// `owner-token` or `user:<login>`.
    pub maker: String,
    /// The maker's role when it made the link (wire form).
    pub maker_role: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    links: Vec<Link>,
}

/// A link just made: the token (shown once) and when it ends.
#[derive(Debug, Clone)]
pub struct Made {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    /// Older links for the same login this one cancelled.
    pub cancelled: usize,
}

/// What [`take`] found for a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// A live link (now used up).
    Live(Link),
    /// A link past its expiry (now removed).
    Expired(Link),
    /// No such link: never made, used, or cancelled by a newer one.
    Unknown,
}

/// Who may make a link for whom.
pub fn may_make(maker: Role, target: Role) -> bool {
    matches!((maker, target), (Role::Owner, Role::Admin | Role::Member | Role::VoiceChat) | (Role::Admin, Role::Member | Role::VoiceChat))
}

/// Why [`may_make`] says no, in words for the refusal.
pub fn refusal(maker: Role, target: Role) -> String {
    match (maker, target) {
        (_, Role::Owner) => format!(
            "there is no reset link for an Owner login: an Owner who can't sign in is reset by root on the server ({} users reset-owner-password <login> prints how)",
            crate::brand::CLI_NAME
        ),
        (Role::Admin, Role::Admin) => "an Admin can't make a reset link for another Admin: ask an Owner".to_string(),
        (m, t) => format!("a {} can't make a reset link for a {} login", m.label(), t.label()),
    }
}

static LOCK: Mutex<()> = Mutex::new(());

/// `~/.k2/login-reset-links.json`.
pub fn store_path() -> PathBuf {
    crate::paths::k2_home().join("login-reset-links.json")
}

fn load() -> Result<Store, String> {
    match std::fs::read(store_path()) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("reset links store unreadable: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(e) => Err(format!("reset links store unreadable: {e}")),
    }
}

fn save(s: &Store) -> Result<(), String> {
    let p = store_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("mkdir {}: {e}", d.display()))?;
    }
    let body = serde_json::to_vec_pretty(s).map_err(|e| format!("encode reset links: {e}"))?;
    crate::fs_atomic::atomic_write_private(&p, &body).map_err(|e| format!("write {}: {e}", p.display()))
}

/// The hex SHA-256 a link is kept under.
pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.trim().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A token as a link carries it: the prefix and 43 base64url characters.
pub fn looks_like_token(t: &str) -> bool {
    t.strip_prefix(TOKEN_PREFIX).is_some_and(|r| r.len() == 43 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

fn new_token() -> String {
    use argon2::password_hash::rand_core::{OsRng, RngCore};
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("{TOKEN_PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// Make a link for `login` (already checked with [`may_make`] by the
/// caller), cancelling any older one for it and dropping expired rows.
pub fn make(login: &str, maker: &str, maker_role: Role, now: DateTime<Utc>) -> Result<Made, String> {
    let login = crate::connect_users::normalize_username(login)?;
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut s = load()?;
    s.links.retain(|l| l.expires_at > now);
    let before = s.links.len();
    s.links.retain(|l| l.login != login);
    let cancelled = before - s.links.len();
    let token = new_token();
    let expires_at = now + Duration::minutes(TTL_MINUTES);
    s.links.push(Link {
        hash: hash_token(&token),
        login,
        maker: maker.to_string(),
        maker_role: maker_role.as_wire().to_string(),
        created_at: now,
        expires_at,
    });
    save(&s)?;
    Ok(Made { token, expires_at, cancelled })
}

/// Use a link: whatever row matches is removed (one use), and expired
/// rows are dropped. A malformed token never reads the store.
pub fn take(token: &str, now: DateTime<Utc>) -> Result<Taken, String> {
    let token = token.trim();
    if !looks_like_token(token) {
        return Ok(Taken::Unknown);
    }
    let hash = hash_token(token);
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut s = load()?;
    let found = s.links.iter().position(|l| l.hash == hash).map(|i| s.links.remove(i));
    let before = s.links.len();
    s.links.retain(|l| l.expires_at > now);
    if found.is_some() || s.links.len() != before {
        save(&s)?;
    }
    Ok(match found {
        Some(l) if l.expires_at > now => Taken::Live(l),
        Some(l) => Taken::Expired(l),
        None => Taken::Unknown,
    })
}

/// The live links (for a status read; never a token).
pub fn live(now: DateTime<Utc>) -> Result<Vec<Link>, String> {
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    Ok(load()?.links.into_iter().filter(|l| l.expires_at > now).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_make_a_link() {
        use Role::*;
        for (m, t, ok) in [
            (Owner, Admin, true),
            (Owner, Member, true),
            (Owner, VoiceChat, true),
            (Owner, Owner, false),
            (Admin, Member, true),
            (Admin, VoiceChat, true),
            (Admin, Admin, false),
            (Admin, Owner, false),
            (Member, Member, false),
            (Member, VoiceChat, false),
            (VoiceChat, VoiceChat, false),
        ] {
            assert_eq!(may_make(m, t), ok, "{m:?} -> {t:?}");
        }
        assert!(refusal(Owner, Owner).contains("no reset link for an Owner"));
        assert!(refusal(Admin, Admin).contains("another Admin"));
    }

    #[test]
    fn a_link_is_kept_hashed_works_once_and_expires() {
        let _home = crate::test_env::TempHome::new();
        let now = Utc::now();
        let m = make("Mia", "owner-token", Role::Owner, now).expect("make");
        assert!(looks_like_token(&m.token), "{}", m.token);
        assert_eq!(m.expires_at, now + Duration::minutes(30));
        let raw = std::fs::read_to_string(store_path()).expect("store");
        assert!(!raw.contains(&m.token), "only the hash is kept");
        assert!(raw.contains(&hash_token(&m.token)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(store_path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
        match take(&m.token, now + Duration::minutes(29)).expect("take") {
            Taken::Live(l) => assert_eq!((l.login.as_str(), l.maker.as_str()), ("mia", "owner-token")),
            other => panic!("{other:?}"),
        }
        assert_eq!(take(&m.token, now + Duration::minutes(29)).expect("again"), Taken::Unknown, "one use");
        // Expired: refused, and gone.
        let m = make("mia", "owner-token", Role::Owner, now).expect("make");
        assert!(matches!(take(&m.token, now + Duration::minutes(30)).expect("late"), Taken::Expired(_)));
        assert_eq!(take(&m.token, now).expect("after"), Taken::Unknown);
        // A newer link cancels the older one.
        let old = make("mia", "owner-token", Role::Owner, now).expect("old");
        let new = make("mia", "user:ada", Role::Admin, now).expect("new");
        assert_eq!(new.cancelled, 1);
        assert_eq!(take(&old.token, now).expect("old"), Taken::Unknown, "cancelled");
        assert!(matches!(take(&new.token, now).expect("new"), Taken::Live(_)));
        // Another login's link is untouched by a new one.
        let a = make("mia", "owner-token", Role::Owner, now).expect("a");
        let b = make("bo", "owner-token", Role::Owner, now).expect("b");
        assert_eq!(b.cancelled, 0);
        assert!(matches!(take(&a.token, now).expect("a"), Taken::Live(_)));
        // Not a token: never matches.
        assert_eq!(take("k2pr_short", now).expect("short"), Taken::Unknown);
        assert_eq!(take(&b.token.to_uppercase(), now).expect("case"), Taken::Unknown);
    }
}
