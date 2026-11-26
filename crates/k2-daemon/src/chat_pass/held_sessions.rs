//! The Sew sessions K2 holds for people, kept across daemon restarts.
//!
//! **Why.** `POST /api/v1/auth/k2` is a sign-in: every call starts a new Sew
//! session with a new *lineage*. `POST /api/v1/auth/renew` keeps the
//! lineage. A phone's e2ee device scope is a hash of the Sew install and
//! the lineage of the session its call credential came from, so each new
//! lineage makes the phone enrol another device, up to Sew's cap (20). K2
//! therefore keeps one lineage per held session and renews it; it signs in
//! again only when the lineage has ended (signed out, revoked, or expired
//! before it could be renewed). Keeping the session here means a daemon
//! restart renews it instead of signing in.
//!
//! **Keys.** `voice:<login sid>` (the voice BFF: room joins, DM calls and
//! the kit door, one per login session, so one per phone pairing) and
//! `home:<external id>` (the Home chat follower, one per person).
//!
//! **Where:** `~/.k2/sew/held-sessions.json` (0600, written atomically),
//! beside K2's other small Sew records. It holds Sew session tokens (an
//! hour each, renewed), so it is private like K2's other stores. Entries
//! expired for [`PRUNE_AFTER_SECS`] are dropped on every write.
//!
//! **Best effort:** a failed read or write is logged and the session is
//! still used; the cost is one more sign-in after a restart.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The file's format.
const FORMAT: u32 = 1;

/// An entry this long past its expiry is dropped on the next write.
pub const PRUNE_AFTER_SECS: i64 = 24 * 3600;

/// One held Sew session: the newest token of its lineage.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldSession {
    pub token: String,
    pub expires_at: i64,
    /// Sew's member id, when Sew named it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub member_id: String,
    /// The pass `sub` the lineage was opened for: a renew pass carries the
    /// same `sub` and `sid`. Empty when K2 can't mint one alone (an App
    /// session's pass comes from the App's own door).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
}

impl std::fmt::Debug for HeldSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldSession")
            .field("token", &"***")
            .field("expires_at", &self.expires_at)
            .field("member_id", &self.member_id)
            .field("sub", &self.sub)
            .finish()
    }
}

/// Where held sessions are kept. Production: [`FileStore`]; tests use
/// [`MemoryStore`] (one per test, so nothing reaches `~/.k2`).
pub trait HeldStore: Send + Sync {
    fn load(&self, key: &str) -> Option<HeldSession>;
    fn save(&self, key: &str, s: &HeldSession);
    fn forget(&self, key: &str);
    /// Every key that starts with `prefix`.
    fn keys(&self, prefix: &str) -> Vec<String>;
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FileBody {
    format: u32,
    #[serde(default)]
    sessions: BTreeMap<String, HeldSession>,
}

/// `~/.k2/sew/held-sessions.json`.
pub struct FileStore;

static FILE_LOCK: Mutex<()> = Mutex::new(());

/// `~/.k2/sew/held-sessions.json`.
pub fn path() -> PathBuf {
    k2_core::paths::k2_home().join("sew").join("held-sessions.json")
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn read_file() -> Result<BTreeMap<String, HeldSession>, String> {
    let p = path();
    match std::fs::read_to_string(&p) {
        Ok(raw) if raw.trim().is_empty() => Ok(BTreeMap::new()),
        Ok(raw) => {
            let f: FileBody = serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", p.display()))?;
            if f.format != FORMAT {
                return Err(format!("{} has format {}, expected {FORMAT}", p.display(), f.format));
            }
            Ok(f.sessions)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("read {}: {e}", p.display())),
    }
}

fn write_file(mut sessions: BTreeMap<String, HeldSession>) -> Result<(), String> {
    let cut = now() - PRUNE_AFTER_SECS;
    sessions.retain(|_, s| s.expires_at > cut);
    let p = path();
    let body = serde_json::to_vec_pretty(&FileBody { format: FORMAT, sessions }).map_err(|e| format!("serialize held sessions: {e}"))?;
    k2_core::fs_atomic::atomic_write_private(&p, &body).map_err(|e| format!("write {}: {e}", p.display()))
}

fn edit(f: impl FnOnce(&mut BTreeMap<String, HeldSession>)) {
    let _g = FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut m = match read_file() {
        Ok(m) => m,
        Err(e) => {
            // A broken file is replaced: the worst case is a sign-in.
            k2_core::log_debug!("[sew-sessions] {e}; starting the held sessions file again");
            BTreeMap::new()
        }
    };
    f(&mut m);
    if let Err(e) = write_file(m) {
        k2_core::log_debug!("[sew-sessions] {e}");
    }
}

impl HeldStore for FileStore {
    fn load(&self, key: &str) -> Option<HeldSession> {
        let _g = FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        match read_file() {
            Ok(mut m) => m.remove(key),
            Err(e) => {
                k2_core::log_debug!("[sew-sessions] {e}");
                None
            }
        }
    }
    fn save(&self, key: &str, s: &HeldSession) {
        edit(|m| {
            m.insert(key.to_string(), s.clone());
        });
    }
    fn forget(&self, key: &str) {
        edit(|m| {
            m.remove(key);
        });
    }
    fn keys(&self, prefix: &str) -> Vec<String> {
        let _g = FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        read_file().map(|m| m.into_keys().filter(|k| k.starts_with(prefix)).collect()).unwrap_or_default()
    }
}

/// An in-memory store (tests; a "restart" keeps it and drops the caches).
#[derive(Default)]
pub struct MemoryStore(Mutex<BTreeMap<String, HeldSession>>);

impl HeldStore for MemoryStore {
    fn load(&self, key: &str) -> Option<HeldSession> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).get(key).cloned()
    }
    fn save(&self, key: &str, s: &HeldSession) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).insert(key.to_string(), s.clone());
    }
    fn forget(&self, key: &str) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).remove(key);
    }
    fn keys(&self, prefix: &str) -> Vec<String> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).keys().filter(|k| k.starts_with(prefix)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempHome;

    fn s(token: &str, expires_at: i64) -> HeldSession {
        HeldSession { token: token.into(), expires_at, member_id: "41".into(), sub: "k2:owner".into() }
    }

    /// The file keeps a session across a fresh store (a restart), is
    /// private, forgets on request and drops long-expired entries.
    #[test]
    fn the_file_store_keeps_sessions_privately_and_prunes_old_ones() {
        let _home = TempHome::new();
        let now = now();
        FileStore.save("voice:cu_a", &s("sews_a", now + 3600));
        FileStore.save("voice:cu_old", &s("sews_old", now - PRUNE_AFTER_SECS - 10));
        FileStore.save("home:k2:owner", &s("sews_h", now + 3600));
        assert_eq!(FileStore.load("voice:cu_a"), Some(s("sews_a", now + 3600)), "a new store (a restart) reads it back");
        assert_eq!(FileStore.load("voice:cu_old"), None, "a long-expired entry is dropped on write");
        assert_eq!(FileStore.keys("voice:"), vec!["voice:cu_a".to_string()]);
        FileStore.forget("voice:cu_a");
        assert_eq!(FileStore.load("voice:cu_a"), None);
        assert!(FileStore.load("home:k2:owner").is_some(), "other keys stay");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path()).expect("written").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!format!("{:?}", s("sews_secret", 1)).contains("sews_secret"), "Debug never prints a token");
    }
}
