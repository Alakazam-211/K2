//! The k2.dev account session in the OS keychain (`dev.k2.connect.account`
//! / `session`): read, write with the trusted-app ACL, clear.
//!
//! Moved out of `k2_core::tunnel::lease` (0.46.4 build-speed lane) so the
//! thin client's `k2_account_session_*` commands share the one writer
//! without linking k2-core. `k2_core::tunnel::lease` re-exports every item
//! here, so daemon call sites are unchanged; the lease renewal loop and the
//! boot migration (`migrate_account_keychain`) stay in k2-core.

use serde::Deserialize;

/// Keychain coordinates for the k2.dev ACCOUNT session. MUST match the
/// renderer's `ACCOUNT_KEYCHAIN_SERVICE` / `SESSION_BLOB_KEY` in
/// `K2ConnectSection.tsx` so the daemon reads the very session the client
/// stored at sign-in.
#[cfg(target_os = "macos")] // consumed only by the mac keychain paths below
pub const ACCOUNT_KEYCHAIN_SERVICE: &str = crate::brand::ids::KEYCHAIN_CONNECT_ACCOUNT;
/// Pre-0.40 service name — read-only fallback, migrated on first read.
#[cfg(target_os = "macos")] // consumed only by the mac keychain paths below
pub const LEGACY_ACCOUNT_KEYCHAIN_SERVICE: &str =
    crate::brand::k2so_legacy_or("com.k2so.connect.account", ACCOUNT_KEYCHAIN_SERVICE);
/// Human-facing item LABEL (kSecAttrLabel). The service above is the
/// stable lookup KEY; the label is the only string macOS shows in the
/// "<app> wants to use your confidential information stored in '<label>'"
/// keychain dialog. macOS owns that dialog's body text entirely (no
/// per-prompt reason string like osascript's `with prompt`), so a clear
/// label is the only lever we have to explain what's being unlocked.
/// Built from the brand's sign-in name (`names.login`), never spelled
/// out. Every write of the item carries it ([`write_session_item`], the
/// handover's write in `k5_bridge::receive`). An item an older build
/// labelled otherwise is never rewritten for its label on a read: it reads
/// as it is ([`read_session_item`]; items are found by service and
/// account, never by label) and takes this label at its next write, the
/// next token refresh.
pub const ACCOUNT_KEYCHAIN_LABEL: &str = concat!(crate::login_name!(), " sign-in");
/// CURRENT session layout (renderer double-prompt fix, `SESSION_BLOB_KEY`
/// in `K2ConnectSection.tsx`): ONE keychain item under this account key
/// holding a JSON blob `{"refreshToken": "...", "email": "..."}`.
#[cfg(target_os = "macos")] // consumed only by the mac keychain paths below
pub const ACCOUNT_SESSION_BLOB_KEY: &str = "session";
/// LEGACY two-item layout: the bare refresh-token string. Read fallback
/// only — the renderer DELETES this key on every fresh sign-in
/// (`saveAccountSession`), so reading it alone silently breaks after the
/// first blob-era sign-in (the K2 Cloud P1-C bug this module fixes).
#[cfg(target_os = "macos")] // consumed only by the mac keychain paths below
pub const ACCOUNT_REFRESH_KEY: &str = "session-refresh-token";
/// LEGACY two-item layout: the companion email item. Read only during
/// migration so the forwarded blob keeps the email the renderer displays.
#[cfg(target_os = "macos")] // consumed only by the mac keychain paths below
pub const ACCOUNT_EMAIL_KEY: &str = "session-email";

// ── Account session material (pure, keychain-free seam) ─────────────────

/// The account session the renderer persists at sign-in, as far as the
/// daemon needs it: the refresh token (drives renewal) plus the account
/// email (carried through rotation write-backs so the renderer's blob
/// keeps the email it displays).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSession {
    pub refresh_token: String,
    /// From the blob's `email` field; `None` when absent/empty (e.g. a
    /// session recovered from the legacy string-only entry).
    pub email: Option<String>,
}

/// Wire shape of the renderer's persisted session blob — see
/// `saveAccountSession` in `K2ConnectSection.tsx`:
/// `JSON.stringify({ refreshToken, email })`.
#[derive(Debug, Deserialize)]
struct SessionBlob {
    #[serde(rename = "refreshToken")]
    refresh_token: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

/// Pure decision seam (unit-testable without a keychain): resolve the
/// session from raw keychain material. `blob` = the JSON under the CURRENT
/// single-item key (`session`); `legacy` = the bare refresh-token string
/// under the OLD key (`session-refresh-token`). The blob wins; a corrupt
/// or token-less blob falls back to the legacy entry — mirroring the
/// renderer's `readAccountSession` order.
pub fn resolve_account_session(
    blob: Option<&str>,
    legacy: Option<&str>,
) -> Option<AccountSession> {
    if let Some(raw) = blob {
        if let Ok(parsed) = serde_json::from_str::<SessionBlob>(raw) {
            if let Some(token) = parsed
                .refresh_token
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                return Some(AccountSession {
                    refresh_token: token.to_string(),
                    email: parsed
                        .email
                        .as_deref()
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .map(str::to_string),
                });
            }
        }
        // Corrupt / token-less blob → fall through to the legacy entry.
    }
    let token = legacy?.trim();
    if token.is_empty() {
        return None;
    }
    Some(AccountSession {
        refresh_token: token.to_string(),
        email: None,
    })
}

/// Serialize a session into the EXACT blob shape the renderer persists and
/// parses back: `{"refreshToken": "...", "email": "..."}`. `email` is
/// always emitted as a string (the renderer reads it with
/// `parsed.email ?? ''` and its `AccountSession` type requires a string).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn session_blob_json(sess: &AccountSession) -> String {
    serde_json::json!({
        "refreshToken": sess.refresh_token,
        "email": sess.email.as_deref().unwrap_or(""),
    })
    .to_string()
}

// ── Keychain (account refresh token) ────────────────────────────────────
//
// 0.46.20: the sign-in item trusts ONLY K2's own signed binaries, each by
// its designated requirement: the app `k2` and the bundled `k2-daemon`
// (both read it, both write it: the app at sign-in, the daemon when the
// refresh token rotates). Never `/usr/bin/security`, a script, an
// interpreter or "any application": each would let every program of the
// user read the sign-in. The item is written IN PROCESS through
// [`crate::keychain_exact`] (delete, add with that list, read the list and
// the data back, refuse a mismatch), so it carries K2's own partition and
// is read in process with keychain dialogs off.
//
// Before 0.46.20 the item was written by `/usr/bin/security` with a `-T`
// list that named `/usr/bin/security` (the daemon read it through that
// tool). The first read after the update re-creates it with the narrow
// list without a new sign-in ([`crate::keychain_exact::move_to_exact`]):
// the old item is read the way it was read before, a probe item proves the
// narrow write works on this Mac, then the item is written anew and
// checked. When the probe fails the old item stays and is used as before.
//
// Nothing else reads this item: the bash CLI has no account-session path
// (it reads the separate per-host token items). The renderer reads it only
// through the app's `k2_account_session_get`, which calls
// [`read_account_session`] in the app process.

/// The applications the sign-in item trusts: the running executable and
/// its bundle peers (app `k2`, bundled `k2-daemon`) that exist on disk.
#[cfg(target_os = "macos")]
pub fn connect_trusted_paths() -> Vec<std::path::PathBuf> {
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    // Resolve symlinks so the list names the real bundle binary.
    let exe = dunce::canonicalize(&exe).unwrap_or(exe);
    let peers: Vec<std::path::PathBuf> = bundle_peer_binaries(&exe).into_iter().filter(|p| p.exists()).collect();
    crate::keychain_exact::connect_trusted_paths(&exe, &peers)
}

/// The app binary `k2` and the bundled `k2-daemon` that share the sign-in
/// item with the process at `exe`, as pure paths (no FS check).
///
/// macOS 0.43.2+: `k2` is in `K2.app/Contents/MacOS/` and the daemon is in
/// `K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/`, so they are no
/// longer siblings. Resolve both from the host app's `Contents/MacOS`
/// whichever of the two is running. A dev/CI build keeps both side by side.
pub fn bundle_peer_binaries(exe: &std::path::Path) -> Vec<std::path::PathBuf> {
    use crate::daemon_lifecycle as dl;
    let Some(host_dir) = dl::bundle_sidecar_dir(exe) else {
        return Vec::new();
    };
    let app = host_dir.join("k2");
    let mut out = Vec::with_capacity(2);
    if let Some(daemon) = dl::bundled_daemon_path(&app) {
        out.push(app);
        out.push(daemon);
    }
    out
}

/// Read the account session stored at sign-in. Order mirrors the
/// renderer's `readAccountSession`: the single-item JSON blob first
/// (current service, then the pre-rename service), then the LEGACY bare
/// refresh-token entry (same service order). Returns `None` when absent
/// (never signed in / signed out) so the caller can skip renewal cleanly
/// rather than erroring.
///
/// The legacy entry is only probed when no blob resolves, so the common
/// post-migration case costs a single keychain read.
#[cfg(target_os = "macos")]
pub fn read_account_session() -> Option<AccountSession> {
    // 1. Current single-item blob (the renderer's SESSION_BLOB_KEY).
    let blob = read_keychain_item(ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY).or_else(
        || read_keychain_item(LEGACY_ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY),
    );
    if let Some(sess) = resolve_account_session(blob.as_deref(), None) {
        return Some(sess);
    }
    // 2. Legacy bare-string entry (pre-blob sign-ins that never re-authed;
    // the boot migration normally converts these before we get here).
    let legacy = read_keychain_item(ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_REFRESH_KEY)
        .or_else(|| read_keychain_item(LEGACY_ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_REFRESH_KEY));
    resolve_account_session(None, legacy.as_deref())
}

/// Read a pre-0.46.20 item the way it was read before: through
/// `/usr/bin/security` (it is on that item's list), or in process when an
/// earlier K2 left it with K2's own partition. Never rewrites it.
#[cfg(target_os = "macos")]
fn read_old_item(service: &str, account: &str) -> Result<Option<Vec<u8>>, crate::keychain_exact::ExactError> {
    use crate::macos_keychain as mk;
    match mk::read(service, account, None) {
        Ok(v) => Ok(v),
        Err(mk::KeychainError::NeedsRepair(_)) => {
            mk::read_in_process(service, account, None).map_err(|e| crate::keychain_exact::ExactError::Verify(e.to_string()))
        }
        Err(e) => Err(crate::keychain_exact::ExactError::Verify(e.to_string())),
    }
}

#[cfg(target_os = "macos")]
fn trimmed(bytes: Vec<u8>) -> Option<String> {
    let s = String::from_utf8(bytes).ok()?;
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// How both readers of the sign-in item (`read_keychain_item` and
/// `read_session_blob_for_handover`, macOS) read it. An item already on the
/// narrow list is only read, whatever its label: no read deletes or
/// rewrites it, so a crash or a second process mid-read can never lose a
/// sign-in over a name. An item on an older list is moved to the narrow
/// one, and that new item carries this build's label.
pub fn read_session_item(
    items: &dyn crate::keychain_exact::ExactItems,
    service: &str,
    account: &str,
    paths: &[std::path::PathBuf],
    read_old: &dyn Fn() -> Result<Option<Vec<u8>>, crate::keychain_exact::ExactError>,
) -> Result<crate::keychain_exact::Moved, crate::keychain_exact::ExactError> {
    crate::keychain_exact::move_to_exact(items, service, account, Some(ACCOUNT_KEYCHAIN_LABEL), paths, read_old)
}

/// The session write ([`try_write_account_session`]): the blob under
/// this build's label ([`ACCOUNT_KEYCHAIN_LABEL`]), so an item an older
/// build labelled otherwise takes the brand's name at its next write.
pub fn write_session_item(
    items: &dyn crate::keychain_exact::ExactItems,
    service: &str,
    account: &str,
    sess: &AccountSession,
    paths: &[std::path::PathBuf],
) -> Result<(), crate::keychain_exact::ExactError> {
    crate::keychain_exact::write_exact(items, service, account, Some(ACCOUNT_KEYCHAIN_LABEL), session_blob_json(sess).as_bytes(), paths)
}

/// Log a keychain problem once per process (the 60 s renewal retries; it
/// never prompts).
#[cfg(target_os = "macos")]
fn warn_once(service: &str, account: &str, what: &str) {
    static WARNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{service}\u{0}{account}");
    let mut w = WARNED.lock().unwrap_or_else(|p| p.into_inner());
    if !w.contains(&key) {
        w.push(key);
        crate::log_debug!("[tunnel/lease] WARN: keychain item {service}/{account}: {what}");
    }
}

/// The current sign-in item is read in process and moved to the narrow
/// list on the way; the legacy items (pre-rename service, two-item layout)
/// are read the old way only so the boot migration can copy them forward,
/// after which they are deleted.
#[cfg(target_os = "macos")]
pub fn read_keychain_item(service: &str, account: &str) -> Option<String> {
    // Test builds never touch the developer's real login keychain.
    if cfg!(any(test, feature = "test-util")) {
        return None;
    }
    if service != ACCOUNT_KEYCHAIN_SERVICE || account != ACCOUNT_SESSION_BLOB_KEY {
        return match read_old_item(service, account) {
            Ok(v) => v.and_then(trimmed),
            Err(e) => {
                warn_once(service, account, &format!("not read (no prompt): {e}"));
                None
            }
        };
    }
    use crate::keychain_exact::Moved;
    let items = crate::macos_keychain_exact::MacItems::default();
    let paths = connect_trusted_paths();
    match read_session_item(&items, service, account, &paths, &|| read_old_item(service, account)) {
        Ok(Moved::Missing) => None,
        Ok(Moved::AlreadyExact(b)) => trimmed(b),
        Ok(Moved::Moved(b)) => {
            crate::log_debug!("[tunnel/lease] {service}/{account} re-created with {}'s own access list (no new sign-in)", crate::brand::PRODUCT_NAME);
            trimmed(b)
        }
        Ok(Moved::NotMoved(b, why)) => {
            warn_once(service, account, &format!("not re-created with {}'s own access list ({why}); read as before", crate::brand::PRODUCT_NAME));
            trimmed(b)
        }
        Ok(Moved::Lost(b, why)) => {
            // Nothing can vouch for a sign-in found later at the backup's
            // name, so it is never read back: this start keeps the value,
            // the next asks for a sign-in.
            let _ = crate::macos_keychain::delete(service, &crate::keychain_exact::backup_account(account), None);
            warn_once(service, account, &format!("couldn't be written back after the rewrite to {}'s own access list ({why}); signed in for this run only", crate::brand::PRODUCT_NAME));
            trimmed(b)
        }
        Err(e) => {
            warn_once(service, account, &format!("not read (no prompt): {e}"));
            None
        }
    }
}

/// The current sign-in item's bytes for the K5 handover's serve side:
/// moved to the narrow list on the way, like [`read_keychain_item`], but
/// an item that can't be read without a prompt is an error (not "no
/// sign-in"). `Ok(None)`: no item. The caller wipes the bytes.
#[cfg(target_os = "macos")]
pub fn read_session_blob_for_handover() -> Result<Option<Vec<u8>>, String> {
    use crate::keychain_exact::Moved;
    let (service, account) = (ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY);
    let items = crate::macos_keychain_exact::MacItems::default();
    match read_session_item(&items, service, account, &connect_trusted_paths(), &|| read_old_item(service, account)) {
        Ok(Moved::Missing) => Ok(None),
        Ok(Moved::AlreadyExact(b)) | Ok(Moved::Moved(b)) | Ok(Moved::NotMoved(b, _)) => Ok(Some(b)),
        Ok(Moved::Lost(b, _)) => {
            let _ = crate::macos_keychain::delete(service, &crate::keychain_exact::backup_account(account), None);
            Ok(Some(b))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Persist the session back to the keychain in the CURRENT single-blob
/// layout the renderer reads first. Supabase rotates the refresh token on
/// every refresh; if we don't write the new one back the NEXT daemon
/// refresh (and the renderer's next mount) would present a spent token.
/// Writing the BLOB (not the legacy string key) is load-bearing: the
/// renderer's `readAccountSession` prefers the blob, so a rotation written
/// anywhere else would strand the renderer on the spent token. Best-effort
/// — a keychain write failure is logged and swallowed (the in-memory token
/// is still good for this run).
#[cfg(target_os = "macos")]
pub fn write_account_session(sess: &AccountSession) {
    let _ = try_write_account_session(sess);
}

/// [`write_account_session`] that says whether the write landed (the
/// keychain write reads the item and its access list back). The daemon's
/// lease loop uses it to know when a rotated refresh token is only in
/// memory, so it never presents the spent one still in the keychain
/// (0.46.6 refresh-loop fix).
#[cfg(target_os = "macos")]
pub fn try_write_account_session(sess: &AccountSession) -> bool {
    let items = crate::macos_keychain_exact::MacItems::default();
    match write_session_item(&items, ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY, sess, &connect_trusted_paths()) {
        Ok(()) => true,
        Err(e) => {
            crate::log_debug!("[tunnel/lease] WARN: failed to persist the refresh token (service={ACCOUNT_KEYCHAIN_SERVICE}): {e}");
            false
        }
    }
}

/// Remove the persisted account session entirely (sign-out): the current
/// single-item blob AND every legacy layout, under BOTH service names —
/// leaving any copy behind would silently re-sign-in via a fallback read.
/// Deletes run in process with dialogs off (deleting isn't gated by the
/// item's partition). Best-effort and idempotent: "not found" is the
/// expected common case.
#[cfg(target_os = "macos")]
pub fn clear_account_session() {
    for service in [ACCOUNT_KEYCHAIN_SERVICE, LEGACY_ACCOUNT_KEYCHAIN_SERVICE] {
        for account in [
            ACCOUNT_SESSION_BLOB_KEY,
            ACCOUNT_REFRESH_KEY,
            ACCOUNT_EMAIL_KEY,
            crate::keychain_exact::PROBE_ACCOUNT,
        ] {
            let _ = crate::macos_keychain::delete(service, account, None);
        }
        let _ = crate::macos_keychain::delete(service, &crate::keychain_exact::backup_account(ACCOUNT_SESSION_BLOB_KEY), None);
    }
}

/// Best-effort removal of the superseded LEGACY layouts under BOTH service
/// names (two-item layout) and the pre-rename service's blob, once their
/// session was copied forward into the current item. Leaving a copy
/// behind would let a later fallback read resurrect a spent refresh token,
/// and those older items name `/usr/bin/security` on their list.
#[cfg(target_os = "macos")]
pub fn purge_legacy_session_items() {
    for service in [ACCOUNT_KEYCHAIN_SERVICE, LEGACY_ACCOUNT_KEYCHAIN_SERVICE] {
        for account in [ACCOUNT_REFRESH_KEY, ACCOUNT_EMAIL_KEY] {
            let _ = crate::macos_keychain::delete(service, account, None);
        }
    }
    if LEGACY_ACCOUNT_KEYCHAIN_SERVICE != ACCOUNT_KEYCHAIN_SERVICE {
        let _ = crate::macos_keychain::delete(LEGACY_ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY, None);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn read_account_session() -> Option<AccountSession> {
    // Non-macOS keychain bridge for the account session is not yet wired
    // (the renderer uses the keyring crate's Secret Service / Credential
    // Manager backends, which have no stable CLI we read here). Renewal is
    // a no-op on those platforms — [`renewal_mode`] resolves to
    // `NoSession` and the connector skips the loop with ONE log line
    // (normal for provisioned/hosted daemons; the tunnel works without
    // the lease). Tracked as a follow-up.
    None
}

#[cfg(not(target_os = "macos"))]
pub fn write_account_session(_sess: &AccountSession) {}

/// Non-macOS: nothing is written (see [`write_account_session`]).
#[cfg(not(target_os = "macos"))]
pub fn try_write_account_session(_sess: &AccountSession) -> bool {
    false
}

/// Non-macOS: the renderer owns the account session via the keyring crate
/// (see [`read_account_session`]'s note); nothing for the daemon to clear.
#[cfg(not(target_os = "macos"))]
pub fn clear_account_session() {}

#[cfg(test)]
mod label_tests {
    use std::path::PathBuf;

    use super::{read_session_item, write_session_item, AccountSession, ACCOUNT_KEYCHAIN_LABEL};
    use crate::keychain_exact::fake::{security_tool_acl, FakeItems};
    use crate::keychain_exact::{check_exact, write_exact, ExactItems, Moved};

    const SVC: &str = "dev.k2.test.connect";
    const BLOB: &[u8] = b"{\"refreshToken\":\"t\",\"email\":\"alice@example.k2.dev\"}";

    fn paths() -> Vec<PathBuf> {
        vec![PathBuf::from("/Applications/Test.app/Contents/MacOS/k2"), PathBuf::from("/Applications/Test.app/Contents/Helpers/Test Daemon.app/Contents/MacOS/k2-daemon")]
    }

    fn writes(items: &FakeItems) -> Vec<String> {
        items.calls.lock().expect("calls").iter().filter(|c| c.starts_with("add") || c.starts_with("delete")).cloned().collect()
    }

    /// The name macOS shows for the item is the brand's sign-in name,
    /// never one spelled out here.
    #[test]
    fn guard_the_sign_in_label_is_built_from_the_login_name() {
        assert_eq!(ACCOUNT_KEYCHAIN_LABEL, format!("{} sign-in", crate::brand::LOGIN_NAME));
    }

    /// An item an older build labelled otherwise reads as it is: same
    /// bytes, its old label kept, nothing deleted or written.
    #[test]
    fn guard_an_item_under_an_old_label_still_reads() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("An older sign-in name"), BLOB, &paths()).expect("write");
        items.calls.lock().expect("calls").clear();
        let m = read_session_item(&items, SVC, "session", &paths(), &|| panic!("an exact item isn't read the old way")).expect("read");
        assert_eq!(m, Moved::AlreadyExact(BLOB.to_vec()));
        assert_eq!(items.label_of(SVC, "session").as_deref(), Some("An older sign-in name"), "the label is left as it was");
        let trusted = items.trusted(&paths()).expect("trusted");
        check_exact(&items.get(SVC, "session").expect("item").acl, &trusted).expect("still narrow");
    }

    /// No read deletes or rewrites the sign-in item, whatever label it
    /// carries (none, an older one, this build's), read once or many times.
    #[test]
    fn guard_no_read_deletes_or_rewrites_the_item() {
        for label in [None, Some("An older sign-in name"), Some(ACCOUNT_KEYCHAIN_LABEL)] {
            let items = FakeItems::new();
            write_exact(&items, SVC, "session", label, BLOB, &paths()).expect("write");
            items.calls.lock().expect("calls").clear();
            for _ in 0..3 {
                let m = read_session_item(&items, SVC, "session", &paths(), &|| panic!("no old read")).expect("read");
                assert_eq!(m, Moved::AlreadyExact(BLOB.to_vec()), "{label:?}");
            }
            assert_eq!(writes(&items), Vec::<String>::new(), "{label:?}: a read wrote");
            assert_eq!(items.label_of(SVC, "session").as_deref(), label, "{label:?}");
        }
    }

    /// The session write carries this build's label, so an item an older
    /// build named otherwise takes it at the next token refresh.
    #[test]
    fn guard_the_session_write_sets_the_new_label() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("An older sign-in name"), BLOB, &paths()).expect("write");
        let sess = AccountSession { refresh_token: "t2".into(), email: Some("alice@example.k2.dev".into()) };
        write_session_item(&items, SVC, "session", &sess, &paths()).expect("write");
        assert_eq!(items.label_of(SVC, "session").as_deref(), Some(ACCOUNT_KEYCHAIN_LABEL));
        assert_eq!(items.get(SVC, "session").expect("item").data, super::session_blob_json(&sess).as_bytes());
        // A fresh install's first write too.
        let items = FakeItems::new();
        write_session_item(&items, SVC, "session", &sess, &paths()).expect("write");
        assert_eq!(items.label_of(SVC, "session").as_deref(), Some(ACCOUNT_KEYCHAIN_LABEL));
    }

    /// An item on an older access list is moved to the narrow one on a
    /// read, as before; the new item it becomes carries this build's label.
    #[test]
    fn guard_an_item_moved_to_the_narrow_list_takes_the_new_label() {
        let items = FakeItems::new();
        let trusted = items.trusted(&paths()).expect("trusted");
        items.put(SVC, "session", BLOB, security_tool_acl(&trusted));
        let m = read_session_item(&items, SVC, "session", &paths(), &|| Ok(Some(BLOB.to_vec()))).expect("read");
        assert_eq!(m, Moved::Moved(BLOB.to_vec()));
        assert_eq!(items.label_of(SVC, "session").as_deref(), Some(ACCOUNT_KEYCHAIN_LABEL));
    }
}
