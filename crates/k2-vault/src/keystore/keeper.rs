//! Keeper KeyStore: the KEK held by the root helper (`k2-root-helper keep
//! …`, protocol ≥ 4; root-helper PRD §7.5). The daemon side ships in
//! 0.45.2 and stays dormant until a helper answers `keep status` with
//! protocol 4 (KV23). Values never pass through the helper; it holds only
//! the KEK and a generation counter.
//!
//! Verbs: `keep status`, `keep kek init|get|stage|commit|abort`,
//! `keep gen get|bump`. The transport is a trait so tests use a fake
//! helper and the daemon uses `sudo -n <helper>`.

use serde::Deserialize;
use zeroize::Zeroize;

use super::{Anchor, KeyHome, KeyStore};
use crate::error::{Result, VaultError};
use crate::secret::Key32;

pub const KEEP_MIN_PROTOCOL: u32 = 4;

/// Runs one helper verb. `args` like `["keep", "kek", "get"]`. Returns
/// stdout bytes; a non-zero exit is an `Err`.
pub trait KeeperTransport: Send + Sync {
    fn call(&self, args: &[&str]) -> Result<Vec<u8>>;
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct KeepStatus {
    pub protocol: u32,
    pub kek: String,
    #[serde(default)]
    pub next: Option<String>,
    pub gen: u64,
    #[serde(default)]
    pub sealed: Option<String>,
}

impl KeepStatus {
    pub fn kek_present(&self) -> bool {
        self.kek == "present"
    }
}

/// Ask the helper for `keep status`; `None` when there's no helper, the
/// call fails, or the protocol is too old.
pub fn probe(t: &dyn KeeperTransport) -> Option<KeepStatus> {
    let out = t.call(&["keep", "status"]).ok()?;
    let s: KeepStatus = serde_json::from_slice(&out).ok()?;
    if s.protocol >= KEEP_MIN_PROTOCOL {
        Some(s)
    } else {
        None
    }
}

pub struct KeeperKeyStore<T: KeeperTransport> {
    t: T,
    /// SHA-256 of the key this process staged (`kek stage` prints it once;
    /// the helper has no verb to read it back). A commit whose expected key
    /// isn't this one commits nothing. The helper serves only this daemon's
    /// user and one daemon runs per user (its singleton lock), so the
    /// stage-to-commit window is this process's, held under the vault's
    /// rotation lock.
    staged: parking_lot::Mutex<Option<[u8; 32]>>,
}

fn sha(k: &Key32) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(k.as_bytes()).into()
}

impl<T: KeeperTransport> KeeperKeyStore<T> {
    pub fn new(t: T) -> Self {
        KeeperKeyStore { t, staged: parking_lot::Mutex::new(None) }
    }

    fn status(&self) -> Result<KeepStatus> {
        let out = self.t.call(&["keep", "status"])?;
        serde_json::from_slice(&out).map_err(|_| VaultError::internal("keeper: bad status reply"))
    }

    fn key_from(mut out: Vec<u8>) -> Result<Key32> {
        if out.len() != 32 {
            out.zeroize();
            return Err(VaultError::internal("keeper: KEK has the wrong length"));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&out);
        out.zeroize();
        Ok(Key32::from_array(arr))
    }

    /// `keep gen get|bump` reply. The root helper (k2-root-helper `keep`,
    /// protocol 4) answers JSON `{"gen":N}`; a bare integer is accepted too.
    fn parse_gen(out: &[u8]) -> Result<u64> {
        #[derive(Deserialize)]
        struct GenReply {
            gen: u64,
        }
        if let Ok(r) = serde_json::from_slice::<GenReply>(out) {
            return Ok(r.gen);
        }
        std::str::from_utf8(out)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| VaultError::internal("keeper: bad gen reply"))
    }
}

impl<T: KeeperTransport> KeyStore for KeeperKeyStore<T> {
    fn kind(&self) -> KeyHome {
        match self.status().ok().and_then(|s| s.sealed) {
            Some(s) if s != "none" => KeyHome::KeeperTpm,
            _ => KeyHome::Keeper,
        }
    }

    fn load(&self) -> Result<Option<Key32>> {
        if !self.status()?.kek_present() {
            return Ok(None);
        }
        Self::key_from(self.t.call(&["keep", "kek", "get"])?).map(Some)
    }

    fn init(&self) -> Result<Key32> {
        if self.status()?.kek_present() {
            return Err(VaultError::conflict("kek_exists", "the root helper already holds a box key"));
        }
        self.t.call(&["keep", "kek", "init"])?;
        Self::key_from(self.t.call(&["keep", "kek", "get"])?)
    }

    fn supports_anchor(&self) -> bool {
        true
    }

    fn anchor(&self) -> Result<Option<Anchor>> {
        let g = Self::parse_gen(&self.t.call(&["keep", "gen", "get"])?)?;
        Ok(Some(Anchor { vault_id: None, gen: g, audit_seq: None, audit_mac: None }))
    }

    fn set_anchor(&self, a: &Anchor) -> Result<()> {
        let mut g = Self::parse_gen(&self.t.call(&["keep", "gen", "get"])?)?;
        // The helper only counts up.
        let mut guard = 0;
        while g < a.gen {
            g = Self::parse_gen(&self.t.call(&["keep", "gen", "bump"])?)?;
            guard += 1;
            if guard > 1_000_000 {
                return Err(VaultError::internal("keeper: gen bump does not advance"));
            }
        }
        Ok(())
    }

    fn rotation_pending(&self) -> Result<bool> {
        Ok(self.status()?.next.as_deref() == Some("present"))
    }

    fn stage_next(&self) -> Result<Key32> {
        let k = Self::key_from(self.t.call(&["keep", "kek", "stage"])?)?;
        *self.staged.lock() = Some(sha(&k));
        Ok(k)
    }

    /// The expected key must be the one this process staged; nothing
    /// staged here is refused too (a key another caller staged through the
    /// helper is never committed on this word). After a restart the open's
    /// settle finishes through `commit_staged_at_open` instead (this store's
    /// `load_next` can't hand the staged key back).
    fn commit_next(&self, expected: &Key32) -> Result<()> {
        let mut g = self.staged.lock();
        if *g != Some(sha(expected)) {
            return Err(super::next_changed());
        }
        self.t.call(&["keep", "kek", "commit"])?;
        *g = None;
        Ok(())
    }

    fn abort_next(&self) -> Result<()> {
        self.t.call(&["keep", "kek", "abort"])?;
        *self.staged.lock() = None;
        Ok(())
    }

    /// The open's settle, only once vault.db no longer opens with the
    /// current key (the switch committed). The helper's staged key is the
    /// one this process staged last, if it staged any (every stage goes
    /// through `stage_next`, which records it; the helper serves only this
    /// user's daemon), or one from before a restart. The settle's header
    /// check decides after the commit. Holds the staged lock so no stage
    /// lands in between.
    fn commit_staged_at_open(&self) -> Result<()> {
        let mut g = self.staged.lock();
        self.t.call(&["keep", "kek", "commit"])?;
        *g = None;
        Ok(())
    }

    /// `kek abort` with nothing staged drops `kek.prev` (helper 0.46.20;
    /// an older helper's abort only drops `kek.next`, so there it leaves
    /// `kek.prev` as before). Never while a key is staged: that abort would
    /// drop the staged key.
    fn retire_prev(&self) -> Result<()> {
        // Held across the check and the abort, so no stage of this process
        // lands in between (the vault also calls this only under its
        // rotation lock or at open).
        let staged = self.staged.lock();
        if staged.is_some() || self.rotation_pending()? {
            return Ok(());
        }
        self.t.call(&["keep", "kek", "abort"]).map(|_| ())
    }

    /// The helper prints the staged key only once, from `kek stage`.
    fn load_next(&self) -> Result<Option<Key32>> {
        if !self.rotation_pending()? {
            return Ok(None);
        }
        Err(VaultError::new(super::NEXT_UNREADABLE, 500, "the root helper keeps the staged box key without a verb to read it"))
    }

    fn remove(&self) -> Result<()> {
        Err(VaultError::forbidden(
            "keeper_remove_refused",
            "the vault never moves its key out of the root helper",
        ))
    }
}

/// A fake helper for tests: holds the KEK and counter in memory.
#[cfg(any(test, feature = "test-util"))]
pub mod fake {
    use parking_lot::Mutex;

    use super::*;

    pub struct FakeHelper {
        pub protocol: u32,
        pub kek: Mutex<Option<[u8; 32]>>,
        pub next: Mutex<Option<[u8; 32]>>,
        /// The key the last commit retired (`kek.prev`).
        pub prev: Mutex<Option<[u8; 32]>>,
        /// Make `kek abort` fail (a helper that couldn't drop the files).
        pub fail_abort: Mutex<bool>,
        pub gen: Mutex<u64>,
        pub calls: Mutex<Vec<String>>,
    }

    impl FakeHelper {
        pub fn new(protocol: u32) -> FakeHelper {
            FakeHelper {
                protocol,
                kek: Mutex::new(None),
                next: Mutex::new(None),
                prev: Mutex::new(None),
                fail_abort: Mutex::new(false),
                gen: Mutex::new(0),
                calls: Mutex::new(vec![]),
            }
        }
    }

    impl KeeperTransport for &FakeHelper {
        fn call(&self, args: &[&str]) -> Result<Vec<u8>> {
            self.calls.lock().push(args.join(" "));
            let present = |o: &Option<[u8; 32]>| if o.is_some() { "present" } else { "absent" };
            match args {
                ["keep", "status"] => Ok(format!(
                    r#"{{"protocol":{},"kek":"{}","next":"{}","gen":{},"sealed":"none"}}"#,
                    self.protocol,
                    present(&self.kek.lock()),
                    present(&self.next.lock()),
                    self.gen.lock()
                )
                .into_bytes()),
                _ if self.protocol < KEEP_MIN_PROTOCOL => Err(VaultError::internal("unknown verb")),
                ["keep", "kek", "init"] => {
                    let mut g = self.kek.lock();
                    if g.is_some() {
                        return Err(VaultError::internal("exists"));
                    }
                    *g = Some(crate::crypto::random_bytes::<32>());
                    Ok(vec![])
                }
                ["keep", "kek", "get"] => self.kek.lock().map(|k| k.to_vec()).ok_or_else(|| VaultError::internal("absent")),
                ["keep", "kek", "stage"] => {
                    let k = crate::crypto::random_bytes::<32>();
                    *self.next.lock() = Some(k);
                    Ok(k.to_vec())
                }
                ["keep", "kek", "commit"] => {
                    let n = self.next.lock().take().ok_or_else(|| VaultError::internal("none staged"))?;
                    *self.prev.lock() = *self.kek.lock();
                    *self.kek.lock() = Some(n);
                    Ok(vec![])
                }
                ["keep", "kek", "abort"] => {
                    if *self.fail_abort.lock() {
                        return Err(VaultError::internal("abort failed"));
                    }
                    *self.next.lock() = None;
                    *self.prev.lock() = None;
                    Ok(vec![])
                }
                // Same reply shape as the real helper: one JSON line.
                ["keep", "gen", "get"] => Ok(format!("{{\"gen\":{}}}\n", self.gen.lock()).into_bytes()),
                ["keep", "gen", "bump"] => {
                    let mut g = self.gen.lock();
                    *g += 1;
                    Ok(format!("{{\"gen\":{}}}\n", *g).into_bytes())
                }
                _ => Err(VaultError::internal("unknown verb")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeHelper;
    use super::*;

    #[test]
    fn probe_needs_protocol_4() {
        let old = FakeHelper::new(2);
        assert!(probe(&&old).is_none());
        let new = FakeHelper::new(4);
        assert_eq!(probe(&&new).expect("p4").protocol, 4);
    }

    #[test]
    fn keeper_round_trip_and_gen() {
        let h = FakeHelper::new(4);
        let ks = KeeperKeyStore::new(&h);
        assert!(ks.load().expect("load").is_none());
        let k = ks.init().expect("init");
        assert!(ks.load().expect("load").expect("present") == k);
        ks.set_anchor(&Anchor { gen: 3, ..Default::default() }).expect("bump");
        assert_eq!(ks.anchor().expect("a").expect("some").gen, 3);
        // Never counts down.
        ks.set_anchor(&Anchor { gen: 1, ..Default::default() }).expect("noop");
        assert_eq!(ks.anchor().expect("a").expect("some").gen, 3);
        assert_eq!(ks.commit_next(&k).expect_err("nothing staged here").code, crate::keystore::NEXT_CHANGED);
        let n = ks.stage_next().expect("stage");
        assert_eq!(ks.commit_next(&k).expect_err("not the staged key").code, crate::keystore::NEXT_CHANGED);
        ks.commit_next(&n).expect("commit");
        assert!(ks.load().expect("load").expect("cur") == n);
        assert_eq!(ks.remove().err().expect("refused").code, "keeper_remove_refused");
    }

    /// The helper's `keep gen` replies are JSON lines (`{"gen":N}\n`);
    /// the daemon also takes a bare integer. Anything else is refused.
    #[test]
    fn gen_reply_parses_the_helper_json_line() {
        type Ks = KeeperKeyStore<&'static FakeHelper>;
        assert_eq!(Ks::parse_gen(b"{\"gen\":7}\n").expect("json"), 7);
        assert_eq!(Ks::parse_gen(b"{\"gen\":0}").expect("json no newline"), 0);
        assert_eq!(Ks::parse_gen(b"12\n").expect("bare"), 12);
        assert!(Ks::parse_gen(b"{\"gen\":\"x\"}").is_err());
        assert!(Ks::parse_gen(b"").is_err());
    }
}
