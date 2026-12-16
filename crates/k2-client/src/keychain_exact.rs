//! Keychain items whose access list K2 sets and then checks: the vault's
//! box key (`dev.k2.vault` / `kek`, `kek.next`) and the K2 Connect sign-in
//! (`dev.k2.connect.account` / `session`).
//!
//! An item is written by deleting any item at its name, adding a new one
//! that trusts exactly the given applications (each by its designated
//! requirement), and reading the item's access list and data back. When
//! the list isn't exactly what was set (an entry that lets any application
//! read, an application that wasn't asked for, a partition that admits
//! Apple's command-line tools) the new item is deleted and the write is
//! refused. An existing item is never updated in place: an in-place update
//! keeps the old item's access list.
//!
//! Never on the list: `/usr/bin/security`, a script path, an interpreter
//! or "any application" (each would let every program of the user read
//! the item). Programs that need such an item ask the app or the daemon.
//!
//! The logic here is platform-free and runs against [`ExactItems`]; the
//! macOS implementation is [`crate::macos_keychain_exact::MacItems`].
//! Tests use [`fake::FakeItems`] and never touch a real keychain.

use std::path::{Path, PathBuf};

/// An application an item trusts, by its designated requirement (the
/// code-signing identity macOS compares at access time). `path` is where
/// it was taken from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedApp {
    pub path: String,
    pub requirement: String,
}

/// One entry of an item's access list as the keychain reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclEntry {
    /// The entry's authorizations, e.g. `ACLAuthorizationDecrypt`.
    pub authorizations: Vec<String>,
    /// `None`: any application may use the entry. `Some`: these
    /// applications' designated requirements (empty: none, always asks).
    pub apps: Option<Vec<String>>,
    /// The partition list when this is the partition entry.
    pub partitions: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExactError {
    /// A keychain call failed (OSStatus when known).
    Status { op: &'static str, status: i32 },
    /// The item's access list isn't the one that was set.
    AccessMismatch(String),
    /// The data read back isn't the data written.
    Verify(String),
    /// An item is at the name and couldn't be replaced.
    Exists,
    /// A trusted application has no usable code identity.
    NoIdentity(String),
}

impl std::fmt::Display for ExactError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExactError::Status { op, status } => write!(f, "{op}: OSStatus {status}"),
            ExactError::AccessMismatch(s) => write!(f, "the item's access list isn't the one {} set: {s}", crate::brand::PRODUCT_NAME),
            ExactError::Verify(s) => write!(f, "read back: {s}"),
            ExactError::Exists => write!(f, "an item is already at this name and couldn't be replaced"),
            ExactError::NoIdentity(p) => write!(f, "no code identity for {p}"),
        }
    }
}

impl std::error::Error for ExactError {}

/// The keychain operations the writer needs. Every call runs with keychain
/// dialogs off: a call that would need one fails instead.
pub trait ExactItems: Send + Sync {
    /// The item's data, read in process. `Ok(None)`: no item.
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, ExactError>;
    /// Delete the item; a missing item is fine.
    fn delete(&self, service: &str, account: &str) -> Result<(), ExactError>;
    /// Add a new item trusting exactly `trusted`. An item already at the
    /// name is [`ExactError::Exists`]; it is never updated.
    fn add(&self, service: &str, account: &str, label: Option<&str>, data: &[u8], trusted: &[TrustedApp]) -> Result<(), ExactError>;
    /// The item's access list. `Ok(None)`: no item.
    fn access(&self, service: &str, account: &str) -> Result<Option<Vec<AclEntry>>, ExactError>;
    /// The item's label, the name macOS shows for it in its keychain
    /// dialog and in Keychain Access (`""`: none). Read without its data,
    /// so it never asks. `Ok(None)`: no item, or a store that can't say
    /// (nothing is relabelled then).
    fn label(&self, _service: &str, _account: &str) -> Result<Option<String>, ExactError> {
        Ok(None)
    }
    /// `paths` as trusted applications (their designated requirements).
    fn trusted(&self, paths: &[PathBuf]) -> Result<Vec<TrustedApp>, ExactError>;
    /// A requirement's text as the system writes it back (compiled, then
    /// printed), to compare with a trusted application's.
    fn canonical_requirement(&self, text: &str) -> Result<String, ExactError>;
    /// The program at `path` is validly signed (strict, every architecture)
    /// and satisfies `requirement`: its signature checked, not only the
    /// requirement it declares.
    fn check_signature(&self, path: &Path, requirement: &str) -> Result<(), ExactError>;
}

/// Authorizations that hand out the item's data, or the right to change
/// who may: each such entry must trust exactly the set applications.
const READ_AUTHS: &[&str] = &[
    "ACLAuthorizationAny",
    "ACLAuthorizationDecrypt",
    "ACLAuthorizationDerive",
    "ACLAuthorizationExportClear",
    "ACLAuthorizationExportWrapped",
];
const CHANGE_AUTHS: &[&str] = &["ACLAuthorizationChangeACL", "ACLAuthorizationChangeOwner"];
/// Partitions that admit Apple's own tools (`/usr/bin/security` is
/// `apple-tool:`): never on a K2 item.
const OPEN_PARTITIONS: &[&str] = &["apple-tool:", "apple:"];

/// Paths that must never be trusted: they run whatever they are told.
pub fn is_never_trusted(path: &str) -> bool {
    const NEVER: &[&str] = &[
        "/usr/bin/security",
        "/bin/sh",
        "/bin/bash",
        "/bin/zsh",
        "/usr/bin/env",
        "/usr/bin/osascript",
        "/usr/bin/python3",
        "/usr/bin/perl",
        "/usr/bin/ruby",
    ];
    if NEVER.contains(&path) {
        return true;
    }
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("");
    let interpreters = ["sh", "bash", "zsh", "dash", "fish", "env", "node", "bun", "deno", "python", "python3", "perl", "ruby", "osascript", "security"];
    interpreters.contains(&name) || name.ends_with(".sh") || name.ends_with(".py") || name.ends_with(".js")
}

/// Check `entries` against `want`: every entry that hands out the data
/// trusts exactly `want` (as a set, by requirement), never "any
/// application"; entries that change the list trust nothing outside
/// `want`; the partition list admits none of Apple's tools.
pub fn check_exact(entries: &[AclEntry], want: &[TrustedApp]) -> Result<(), ExactError> {
    let mut want_reqs: Vec<&str> = want.iter().map(|a| a.requirement.as_str()).collect();
    want_reqs.sort_unstable();
    want_reqs.dedup();
    let mut read_entries = 0;
    for e in entries {
        if let Some(parts) = &e.partitions {
            if let Some(p) = parts.iter().find(|p| OPEN_PARTITIONS.contains(&p.as_str())) {
                return Err(ExactError::AccessMismatch(format!("the partition list admits `{p}`")));
            }
            continue;
        }
        let reads = e.authorizations.iter().any(|a| READ_AUTHS.contains(&a.as_str()));
        let changes = e.authorizations.iter().any(|a| CHANGE_AUTHS.contains(&a.as_str()));
        if !reads && !changes {
            continue;
        }
        let Some(apps) = &e.apps else {
            return Err(ExactError::AccessMismatch(format!("an entry ({}) lets any application in", e.authorizations.join(","))));
        };
        let mut got: Vec<&str> = apps.iter().map(String::as_str).collect();
        got.sort_unstable();
        got.dedup();
        if reads {
            read_entries += 1;
            if got != want_reqs {
                return Err(ExactError::AccessMismatch(format!("an entry trusts {} application(s), not the {} set", got.len(), want_reqs.len())));
            }
        } else if let Some(extra) = got.iter().find(|g| !want_reqs.contains(g)) {
            return Err(ExactError::AccessMismatch(format!("an entry that changes the list trusts another application ({} chars)", extra.len())));
        }
    }
    if read_entries == 0 {
        return Err(ExactError::AccessMismatch("no entry names who may read the item".into()));
    }
    Ok(())
}

/// Write `data` at `(service, account)` trusting exactly `paths`: delete,
/// add, then read the access list and the data back. On a mismatch the
/// new item is deleted and the write is refused.
pub fn write_exact(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, data: &[u8], paths: &[PathBuf]) -> Result<(), ExactError> {
    let trusted = trusted_apps(items, paths)?;
    write_trusted(items, service, account, label, data, &trusted, ReadBack::Data, None)
}

/// [`write_exact`] for a caller that holds the item's current value
/// (`restore`: a key that just opened vault.db, a sign-in read the old
/// way). When the add or the check fails, `restore` goes back at the name
/// with the exact list, so a failed rewrite never loses the item.
pub fn write_exact_restoring(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, data: &[u8], paths: &[PathBuf], restore: &[u8]) -> Result<(), ExactError> {
    let trusted = trusted_apps(items, paths)?;
    write_trusted(items, service, account, label, data, &trusted, ReadBack::Data, Some(restore))
}

/// How a write is checked after the add.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadBack {
    /// The access list and the data (the writer is one of the readers).
    Data,
    /// The access list only: the writer isn't on the list it set (K5's
    /// handover helper writes for K5's app and daemon), so reading the
    /// data would ask; the readers check it themselves.
    AccessOnly,
}

/// How many times a put-back is tried before the value is reported lost.
const PUT_BACK_TRIES: usize = 3;

#[allow(clippy::too_many_arguments)]
fn write_trusted(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, data: &[u8], trusted: &[TrustedApp], read_back: ReadBack, restore: Option<&[u8]>) -> Result<(), ExactError> {
    // What goes back if the write fails: the value the caller holds, or an
    // item that is already exactly ours (a sign-in, a key). Never the value
    // of an item of another list: that one may be another program's plant.
    let keep = match (restore, read_back) {
        (Some(r), _) => Some(zeroize::Zeroizing::new(r.to_vec())),
        (None, ReadBack::Data) => match items.access(service, account)? {
            Some(e) if check_exact(&e, trusted).is_ok() => items.read(service, account)?.map(zeroize::Zeroizing::new),
            _ => None,
        },
        (None, ReadBack::AccessOnly) => None,
    };
    // Put it back with the exact list and check it; a put-back that fails
    // too is said in the error (the item is gone).
    let put_back = |items: &dyn ExactItems, e: ExactError| -> ExactError {
        let Some(old) = &keep else { return e };
        match items.access(service, account) {
            Ok(None) => {}
            // Something is at the name: ours untouched, or another program's.
            _ => return e,
        }
        // Tried again while the value is in hand (a busy Keychain).
        let mut last = None;
        for attempt in 0..PUT_BACK_TRIES {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let _ = items.delete(service, account);
            }
            match items.add(service, account, label, old, trusted).and_then(|_| verify_exact(items, service, account, old, trusted, read_back)) {
                Ok(()) => return e,
                Err(b) => last = Some(b),
            }
        }
        // Nothing half-written stays at the name (a caller with a backup
        // restores from it; a wrong value here would be read first).
        let _ = items.delete(service, account);
        let b = last.map(|b| b.to_string()).unwrap_or_default();
        ExactError::Verify(format!("{e}; the value held couldn't be put back ({b})"))
    };
    items.delete(service, account)?;
    if let Err(e) = items.add(service, account, label, data, trusted) {
        // An item that came back at the name (another program's) stays as
        // it is: nothing of ours went into it.
        return Err(put_back(items, e));
    }
    if let Err(e) = verify_exact(items, service, account, data, trusted, read_back) {
        let _ = items.delete(service, account);
        return Err(put_back(items, e));
    }
    Ok(())
}

/// A reader pinned to its code identity: the path of the binary, and the
/// designated requirement it must have (our team's Developer ID and its
/// identifier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedReader {
    pub path: PathBuf,
    pub requirement: String,
}

/// Write `data` trusting exactly `readers`, each only when the binary at
/// its path carries exactly its pinned requirement (an unsigned file, one
/// of another team, or any other identity is refused before anything is
/// deleted or written). The access list is read back; the data only when
/// `read_back` says so.
pub fn write_exact_pinned(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, data: &[u8], readers: &[PinnedReader], read_back: ReadBack) -> Result<(), ExactError> {
    let trusted = pinned_apps(items, readers)?;
    write_trusted(items, service, account, label, data, &trusted, read_back, None)
}

/// The trusted applications for `readers`, each checked against its pin.
pub fn pinned_apps(items: &dyn ExactItems, readers: &[PinnedReader]) -> Result<Vec<TrustedApp>, ExactError> {
    let paths: Vec<PathBuf> = readers.iter().map(|r| r.path.clone()).collect();
    let trusted = trusted_apps(items, &paths)?;
    if trusted.len() != readers.len() {
        return Err(ExactError::NoIdentity("a reader has no code identity".into()));
    }
    for (t, r) in trusted.iter().zip(readers) {
        let want = items.canonical_requirement(&r.requirement)?;
        if t.requirement != want {
            return Err(ExactError::NoIdentity(format!("{} isn't the signed program it must be", r.path.display())));
        }
        // The declared text alone isn't proof: the signature must check.
        items.check_signature(&r.path, &r.requirement)?;
    }
    Ok(trusted)
}

fn trusted_apps(items: &dyn ExactItems, paths: &[PathBuf]) -> Result<Vec<TrustedApp>, ExactError> {
    if paths.is_empty() {
        return Err(ExactError::NoIdentity("no application to trust".into()));
    }
    if let Some(p) = paths.iter().find(|p| is_never_trusted(&p.to_string_lossy())) {
        return Err(ExactError::NoIdentity(format!("{} is never trusted", p.display())));
    }
    items.trusted(paths)
}

fn verify_exact(items: &dyn ExactItems, service: &str, account: &str, data: &[u8], trusted: &[TrustedApp], read_back: ReadBack) -> Result<(), ExactError> {
    let entries = items.access(service, account)?.ok_or_else(|| ExactError::Verify("the item is gone after the write".into()))?;
    check_exact(&entries, trusted)?;
    if read_back == ReadBack::AccessOnly {
        return Ok(());
    }
    match items.read(service, account)?.map(zeroize::Zeroizing::new) {
        Some(b) if b.as_slice() == data => Ok(()),
        Some(b) => Err(ExactError::Verify(format!("wrote {} bytes, read back {}", data.len(), b.len()))),
        None => Err(ExactError::Verify("the item is gone after the write".into())),
    }
}

/// Is the item at `(service, account)` exactly as K2 would write it for
/// `paths`? `Ok(None)`: no item.
pub fn is_exact(items: &dyn ExactItems, service: &str, account: &str, paths: &[PathBuf]) -> Result<Option<bool>, ExactError> {
    let Some(entries) = items.access(service, account)? else {
        return Ok(None);
    };
    let trusted = trusted_apps(items, paths)?;
    Ok(Some(check_exact(&entries, &trusted).is_ok()))
}

/// What [`move_to_exact`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    /// No item at the name.
    Missing,
    /// Already exactly as K2 writes it: read in process.
    AlreadyExact(Vec<u8>),
    /// The old item was read, the new one written and checked, the old
    /// one is gone.
    Moved(Vec<u8>),
    /// The narrow write didn't complete: when the probe failed the old item
    /// is left as it was; the value read through `read_old` is returned
    /// either way, so nobody is signed out by it.
    NotMoved(Vec<u8>, String),
    /// The rewrite failed and the value couldn't be put back at the name
    /// either (each put-back tried again while the value is in hand): the
    /// item is gone, and its backup item ([`backup_account`]) still holds
    /// the value. The caller decides whether it may restore from it.
    Lost(Vec<u8>, String),
}

/// Account name of the probe item older builds wrote first (deleted when
/// seen; [`move_to_exact`] now writes the backup item instead).
pub const PROBE_ACCOUNT: &str = "k2-access-probe";

/// The backup item's account for `account`: [`move_to_exact`] writes the
/// held value there, narrow, before it touches the item, and deletes it
/// only after the rewritten item checks out.
pub fn backup_account(account: &str) -> String {
    format!("{account}.backup")
}

/// Re-create an item with the narrow list without asking anyone to sign
/// in again: read the old item while it's still readable (`read_old`, the
/// way it was read before), write the value to a narrow backup item at the
/// same service (it proves a narrow write works here, and it holds the
/// value while the item is rewritten: a stop between the delete and the
/// add leaves it), then write the new item and check it. The backup goes
/// only after the new item checks out. When the backup write fails the
/// old item stays and the caller keeps working with it.
///
/// An item that is already exact but carries another label than `label`
/// (an older build's name for it) is written anew the same way, so the
/// keychain dialog names it as this build does; it still reads as
/// [`Moved::AlreadyExact`].
pub fn move_to_exact(
    items: &dyn ExactItems,
    service: &str,
    account: &str,
    label: Option<&str>,
    paths: &[PathBuf],
    read_old: &dyn Fn() -> Result<Option<Vec<u8>>, ExactError>,
) -> Result<Moved, ExactError> {
    match is_exact(items, service, account, paths)? {
        None => return Ok(Moved::Missing),
        Some(true) => {
            let Some(b) = items.read(service, account)? else {
                return Ok(Moved::Missing);
            };
            return Ok(relabel(items, service, account, label, paths, b));
        }
        Some(false) => {}
    }
    let Some(old) = read_old()? else {
        return Ok(Moved::Missing);
    };
    Ok(rewrite_with_backup(items, service, account, label, paths, old))
}

/// An item already exact but under another label (one an older build
/// named, before the brand's own sign-in name): written anew with `label`
/// the same safe way as a move, backup first. Anything short of a clean
/// rewrite leaves the item as it was, readable; only a lost item is said.
fn relabel(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, paths: &[PathBuf], held: Vec<u8>) -> Moved {
    let Some(want) = label else {
        return Moved::AlreadyExact(held);
    };
    match items.label(service, account) {
        Ok(Some(now)) if now != want => {}
        _ => return Moved::AlreadyExact(held),
    }
    match rewrite_with_backup(items, service, account, label, paths, held) {
        Moved::Moved(b) | Moved::NotMoved(b, _) => Moved::AlreadyExact(b),
        other => other,
    }
}

/// Write `old` anew at the name with `label`, a narrow backup item first
/// (see [`move_to_exact`]).
fn rewrite_with_backup(items: &dyn ExactItems, service: &str, account: &str, label: Option<&str>, paths: &[PathBuf], old: Vec<u8>) -> Moved {
    let _ = items.delete(service, PROBE_ACCOUNT);
    let backup = backup_account(account);
    if let Err(e) = write_exact(items, service, &backup, None, &old, paths) {
        let _ = items.delete(service, &backup);
        return Moved::NotMoved(old, e.to_string());
    }
    // The old value goes back (with the exact list) if the rewrite fails,
    // so a failed move never signs anyone out or loses a key.
    if let Err(e) = write_exact_restoring(items, service, account, label, &old, paths, &old) {
        let put_back = is_exact(items, service, account, paths).ok() == Some(Some(true)) && items.read(service, account).ok().flatten().as_deref() == Some(old.as_slice());
        if !put_back {
            // The backup is the only copy now: it stays.
            return Moved::Lost(old, e.to_string());
        }
        let _ = items.delete(service, &backup);
        return Moved::NotMoved(old, e.to_string());
    }
    let _ = items.delete(service, &backup);
    Moved::Moved(old)
}

/// The applications the K2 Connect sign-in item trusts: the running
/// executable and its bundle peers (the app `k2` and the bundled daemon,
/// which both read and write the item). Nothing else: no
/// `/usr/bin/security`, no CLI, no script.
pub fn connect_trusted_paths(exe: &Path, peers: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = vec![exe.to_path_buf()];
    for p in peers {
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    out.retain(|p| !is_never_trusted(&p.to_string_lossy()));
    out
}

/// In-memory [`ExactItems`] for tests (here and in the daemon's vault
/// key store tests). Models the parts that matter: `add` refuses an
/// existing item, an item keeps the list it was added with, and test
/// hooks for a program that keeps re-creating an open item and for a
/// keychain that doesn't keep the list it was given.
#[cfg(any(test, feature = "test-util"))]
pub mod fake {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Clone)]
    pub struct FakeItem {
        pub data: Vec<u8>,
        pub acl: Vec<AclEntry>,
    }

    #[derive(Default)]
    pub struct FakeItems {
        pub items: Mutex<HashMap<(String, String), FakeItem>>,
        /// Accounts another program re-creates with an open list right
        /// after K2 deletes them.
        pub squat: Mutex<Vec<String>>,
        /// Store this list instead of the one asked for (a keychain that
        /// doesn't keep the given list).
        pub add_stores: Mutex<Option<Vec<AclEntry>>>,
        pub calls: Mutex<Vec<String>>,
        /// The requirement a path's binary carries, when not the fake's
        /// default (`req(path)`): a signed program's designated requirement.
        pub signed: Mutex<HashMap<String, String>>,
        /// Paths whose signature doesn't check (a binary changed after it
        /// was signed, its declared requirement kept).
        pub bad_signature: Mutex<Vec<String>>,
        /// Accounts whose next add stops the program (a panic: a kill or
        /// power loss between the delete and the add).
        pub stop_at_add: Mutex<Vec<String>>,
        /// Accounts whose next add fails (one entry, one failure).
        pub fail_add: Mutex<Vec<String>>,
        /// Accounts whose next add stores other bytes (the check fails).
        pub garble_add: Mutex<Vec<String>>,
        /// Each item's label, as the last add gave it (an item put in
        /// with [`FakeItems::put`] has none: `""`).
        pub labels: Mutex<HashMap<(String, String), String>>,
        /// Accounts whose label can't be read (some macOS paths refuse it).
        pub fail_label: Mutex<Vec<String>>,
    }

    /// The access list a fresh item made for `trusted` has.
    pub fn exact_acl(trusted: &[TrustedApp]) -> Vec<AclEntry> {
        let reqs: Vec<String> = trusted.iter().map(|t| t.requirement.clone()).collect();
        vec![
            AclEntry { authorizations: vec!["ACLAuthorizationEncrypt".into()], apps: None, partitions: None },
            AclEntry {
                authorizations: vec!["ACLAuthorizationDecrypt".into(), "ACLAuthorizationDerive".into(), "ACLAuthorizationExportClear".into()],
                apps: Some(reqs),
                partitions: None,
            },
            AclEntry { authorizations: vec!["ACLAuthorizationChangeACL".into()], apps: Some(vec![]), partitions: None },
            AclEntry { authorizations: vec!["ACLAuthorizationPartitionID".into()], apps: Some(vec![]), partitions: Some(vec!["teamid:TEST".into()]) },
        ]
    }

    /// An item any application may read (what `security add-generic-password
    /// -A` makes, or a list naming `/usr/bin/security`).
    pub fn open_acl() -> Vec<AclEntry> {
        vec![
            AclEntry { authorizations: vec!["ACLAuthorizationAny".into()], apps: None, partitions: None },
            AclEntry { authorizations: vec!["ACLAuthorizationPartitionID".into()], apps: Some(vec![]), partitions: Some(vec!["apple-tool:".into()]) },
        ]
    }

    /// The pre-0.46.20 Connect item: `/usr/bin/security` and the K2
    /// binaries on the list, `apple-tool:` partition.
    pub fn security_tool_acl(trusted: &[TrustedApp]) -> Vec<AclEntry> {
        let mut reqs: Vec<String> = trusted.iter().map(|t| t.requirement.clone()).collect();
        reqs.push("identifier \"com.apple.security\" and anchor apple".into());
        vec![
            AclEntry { authorizations: vec!["ACLAuthorizationDecrypt".into()], apps: Some(reqs), partitions: None },
            AclEntry { authorizations: vec!["ACLAuthorizationPartitionID".into()], apps: Some(vec![]), partitions: Some(vec!["apple-tool:".into()]) },
        ]
    }

    impl FakeItems {
        pub fn new() -> FakeItems {
            FakeItems::default()
        }

        pub fn put(&self, service: &str, account: &str, data: &[u8], acl: Vec<AclEntry>) {
            self.items.lock().expect("fake").insert((service.into(), account.into()), FakeItem { data: data.to_vec(), acl });
        }

        pub fn get(&self, service: &str, account: &str) -> Option<FakeItem> {
            self.items.lock().expect("fake").get(&(service.to_string(), account.to_string())).cloned()
        }

        /// Requirement text the fake gives a path.
        pub fn req(path: &str) -> String {
            format!("identifier \"{path}\" and anchor apple generic")
        }
    }

    impl ExactItems for FakeItems {
        fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, ExactError> {
            self.calls.lock().expect("fake").push(format!("read {account}"));
            Ok(self.get(service, account).map(|i| i.data))
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), ExactError> {
            self.calls.lock().expect("fake").push(format!("delete {account}"));
            self.items.lock().expect("fake").remove(&(service.to_string(), account.to_string()));
            self.labels.lock().expect("fake").remove(&(service.to_string(), account.to_string()));
            if self.squat.lock().expect("fake").iter().any(|a| a == account) {
                self.put(service, account, b"squatter", open_acl());
            }
            Ok(())
        }

        fn add(&self, service: &str, account: &str, label: Option<&str>, data: &[u8], trusted: &[TrustedApp]) -> Result<(), ExactError> {
            self.calls.lock().expect("fake").push(format!("add {account}"));
            let stop = {
                let mut l = self.stop_at_add.lock().expect("fake");
                l.iter().position(|a| a == account).map(|i| l.remove(i)).is_some()
            };
            if stop {
                panic!("stopped before adding {account}");
            }
            let mut g = self.items.lock().expect("fake");
            let key = (service.to_string(), account.to_string());
            if g.contains_key(&key) {
                return Err(ExactError::Exists);
            }
            let take = |list: &Mutex<Vec<String>>| {
                let mut l = list.lock().expect("fake");
                l.iter().position(|a| a == account).map(|i| l.remove(i)).is_some()
            };
            if take(&self.fail_add) {
                return Err(ExactError::Status { op: "add", status: -25293 });
            }
            let mut data = data.to_vec();
            if take(&self.garble_add) {
                data.push(0);
            }
            let acl = self.add_stores.lock().expect("fake").clone().unwrap_or_else(|| exact_acl(trusted));
            if let Some(l) = label {
                self.labels.lock().expect("fake").insert(key.clone(), l.to_string());
            }
            g.insert(key, FakeItem { data, acl });
            Ok(())
        }

        fn access(&self, service: &str, account: &str) -> Result<Option<Vec<AclEntry>>, ExactError> {
            Ok(self.get(service, account).map(|i| i.acl))
        }

        fn label(&self, service: &str, account: &str) -> Result<Option<String>, ExactError> {
            let key = (service.to_string(), account.to_string());
            if self.fail_label.lock().expect("fake").iter().any(|a| a == account) {
                return Err(ExactError::Status { op: "label", status: -25300 });
            }
            if !self.items.lock().expect("fake").contains_key(&key) {
                return Ok(None);
            }
            Ok(Some(self.labels.lock().expect("fake").get(&key).cloned().unwrap_or_default()))
        }

        fn trusted(&self, paths: &[PathBuf]) -> Result<Vec<TrustedApp>, ExactError> {
            let signed = self.signed.lock().expect("fake");
            Ok(paths
                .iter()
                .map(|p| {
                    let s = p.to_string_lossy().to_string();
                    let requirement = signed.get(&s).cloned().unwrap_or_else(|| FakeItems::req(&s));
                    TrustedApp { requirement, path: s }
                })
                .collect())
        }

        fn check_signature(&self, path: &Path, _requirement: &str) -> Result<(), ExactError> {
            if self.bad_signature.lock().expect("fake").iter().any(|p| Path::new(p) == path) {
                return Err(ExactError::NoIdentity(format!("{}: the signature doesn't check", path.display())));
            }
            Ok(())
        }

        fn canonical_requirement(&self, text: &str) -> Result<String, ExactError> {
            Ok(text.trim().to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    const SVC: &str = "dev.k2.test";
    fn paths() -> Vec<PathBuf> {
        vec![PathBuf::from("/Applications/K2.app/Contents/MacOS/k2"), PathBuf::from("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon")]
    }
    fn trusted() -> Vec<TrustedApp> {
        FakeItems::new().trusted(&paths()).expect("trusted")
    }

    #[test]
    fn the_connect_list_is_the_app_and_its_daemon_only() {
        let exe = PathBuf::from("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon");
        let peers = paths();
        let list = connect_trusted_paths(&exe, &peers);
        assert_eq!(list, vec![exe.clone(), peers[0].clone()]);
        assert!(!list.iter().any(|p| p == Path::new("/usr/bin/security")));
        // A peer list that somehow holds a tool or a script drops it.
        let list = connect_trusted_paths(&exe, &[PathBuf::from("/usr/bin/security"), peers[0].clone(), PathBuf::from("/opt/x/run.sh")]);
        assert_eq!(list, vec![exe, peers[0].clone()]);
    }

    #[test]
    fn tools_scripts_and_interpreters_are_never_trusted() {
        for p in ["/usr/bin/security", "/bin/sh", "/bin/zsh", "/usr/bin/env", "/opt/homebrew/bin/node", "/usr/bin/python3", "/tmp/x.sh", "/usr/bin/osascript"] {
            assert!(is_never_trusted(p), "{p}");
        }
        for p in ["/Applications/K2.app/Contents/MacOS/k2", "/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"] {
            assert!(!is_never_trusted(p), "{p}");
        }
        let items = FakeItems::new();
        let err = write_exact(&items, SVC, "a", None, b"x", &[PathBuf::from("/usr/bin/security")]).expect_err("refused");
        assert!(matches!(err, ExactError::NoIdentity(_)), "{err:?}");
        assert!(items.get(SVC, "a").is_none());
    }

    #[test]
    fn check_exact_takes_only_the_set_list() {
        let t = trusted();
        check_exact(&exact_acl(&t), &t).expect("exact");
        // Order and duplicates don't matter; the set does.
        let mut acl = exact_acl(&t);
        acl[1].apps.as_mut().expect("apps").reverse();
        check_exact(&acl, &t).expect("same set");
        // Any application.
        assert!(matches!(check_exact(&open_acl(), &t), Err(ExactError::AccessMismatch(_))));
        // `/usr/bin/security` added (the old Connect list).
        assert!(matches!(check_exact(&security_tool_acl(&t), &t), Err(ExactError::AccessMismatch(_))));
        // One app missing.
        assert!(check_exact(&exact_acl(&t[..1]), &t).is_err());
        // apple-tool: on the partition list even with the right apps.
        let mut acl = exact_acl(&t);
        acl[3].partitions = Some(vec!["teamid:TEST".into(), "apple-tool:".into()]);
        assert!(check_exact(&acl, &t).is_err());
        // A change-list entry open to any application.
        let mut acl = exact_acl(&t);
        acl[2].apps = None;
        assert!(check_exact(&acl, &t).is_err());
        // No reader entry at all: can't confirm.
        assert!(check_exact(&[exact_acl(&t)[0].clone()], &t).is_err());
    }

    #[test]
    fn a_write_deletes_then_adds_and_never_updates_an_open_item() {
        let items = FakeItems::new();
        items.put(SVC, "a", b"old", open_acl());
        write_exact(&items, SVC, "a", Some("label"), b"new", &paths()).expect("write");
        let it = items.get(SVC, "a").expect("item");
        assert_eq!(it.data, b"new");
        check_exact(&it.acl, &trusted()).expect("the new item has the set list");
        let calls = items.calls.lock().expect("calls").clone();
        assert_eq!(&calls[..2], &["delete a".to_string(), "add a".to_string()]);
    }

    #[test]
    fn a_write_refuses_when_an_open_item_comes_back() {
        let items = FakeItems::new();
        items.put(SVC, "a", b"squatter", open_acl());
        items.squat.lock().expect("squat").push("a".into());
        let err = write_exact(&items, SVC, "a", None, b"secret", &paths()).expect_err("refused");
        assert_eq!(err, ExactError::Exists);
        assert_eq!(items.get(SVC, "a").expect("theirs").data, b"squatter", "the secret never went into their item");
    }

    #[test]
    fn a_write_refuses_and_removes_an_item_the_keychain_gave_another_list() {
        let items = FakeItems::new();
        *items.add_stores.lock().expect("hook") = Some(open_acl());
        let err = write_exact(&items, SVC, "a", None, b"secret", &paths()).expect_err("refused");
        assert!(matches!(err, ExactError::AccessMismatch(_)), "{err:?}");
        assert!(items.get(SVC, "a").is_none(), "the item with the wrong list is deleted");
    }

    #[test]
    fn move_to_exact_recreates_the_old_item_without_a_new_sign_in() {
        let items = FakeItems::new();
        items.put(SVC, "session", b"blob", security_tool_acl(&trusted()));
        let read_old = || Ok(Some(b"blob".to_vec()));
        let m = move_to_exact(&items, SVC, "session", Some("K2 Connect sign-in"), &paths(), &read_old).expect("move");
        assert_eq!(m, Moved::Moved(b"blob".to_vec()));
        let it = items.get(SVC, "session").expect("new item");
        assert_eq!(it.data, b"blob");
        check_exact(&it.acl, &trusted()).expect("narrow");
        assert!(items.get(SVC, PROBE_ACCOUNT).is_none(), "the probe is gone");
        assert!(items.get(SVC, &backup_account("session")).is_none(), "the backup goes once the new item checks out");
        // Second start: nothing to do, read in process.
        let m = move_to_exact(&items, SVC, "session", None, &paths(), &|| panic!("the old path isn't used again")).expect("again");
        assert_eq!(m, Moved::AlreadyExact(b"blob".to_vec()));
    }

    /// A rewrite of an item that isn't exact (a 0.46.x key) whose add fails,
    /// or whose check fails: the bytes in hand go back with the exact list.
    #[test]
    fn a_failed_rewrite_puts_back_the_value_held() {
        for (how, hook) in [("add", 0), ("check", 1)] {
            let items = FakeItems::new();
            items.put(SVC, "kek", b"the-key", security_tool_acl(&trusted()));
            if hook == 0 {
                items.fail_add.lock().expect("hook").push("kek".into());
            } else {
                items.garble_add.lock().expect("hook").push("kek".into());
            }
            let m = move_to_exact(&items, SVC, "kek", None, &paths(), &|| Ok(Some(b"the-key".to_vec()))).expect("move");
            assert!(matches!(&m, Moved::NotMoved(b, _) if b == b"the-key"), "{how}: {m:?}");
            let it = items.get(SVC, "kek").unwrap_or_else(|| panic!("{how}: the key is gone"));
            assert_eq!(it.data, b"the-key", "{how}");
            check_exact(&it.acl, &trusted()).unwrap_or_else(|e| panic!("{how}: put back with the exact list: {e}"));
        }
        // A put-back that fails once is tried again while the value is in hand.
        let items = FakeItems::new();
        items.put(SVC, "kek", b"the-key", security_tool_acl(&trusted()));
        items.fail_add.lock().expect("hook").extend(["kek".to_string(), "kek".to_string()]);
        let m = move_to_exact(&items, SVC, "kek", None, &paths(), &|| Ok(Some(b"the-key".to_vec()))).expect("move");
        assert!(matches!(&m, Moved::NotMoved(..)), "{m:?}");
        assert_eq!(items.get(SVC, "kek").expect("put back on the second try").data, b"the-key");
        assert!(items.get(SVC, &backup_account("kek")).is_none(), "the backup goes once the value is back");
        // Every put-back fails: Lost, and the backup keeps the value.
        let items = FakeItems::new();
        items.put(SVC, "kek", b"the-key", security_tool_acl(&trusted()));
        items.fail_add.lock().expect("hook").extend(std::iter::repeat_n("kek".to_string(), 1 + PUT_BACK_TRIES));
        let m = move_to_exact(&items, SVC, "kek", None, &paths(), &|| Ok(Some(b"the-key".to_vec()))).expect("move");
        assert!(matches!(&m, Moved::Lost(b, why) if b == b"the-key" && why.contains("couldn't be put back")), "{m:?}");
        assert!(items.get(SVC, "kek").is_none());
        let b = items.get(SVC, &backup_account("kek")).expect("the backup holds it");
        assert_eq!(b.data, b"the-key");
        check_exact(&b.acl, &trusted()).expect("the backup is narrow");
    }

    /// A stop (kill, power loss) between the rewrite's delete and its add:
    /// the backup item, written narrow first, still holds the value.
    #[test]
    fn a_stop_mid_rewrite_leaves_the_backup() {
        let items = FakeItems::new();
        items.put(SVC, "kek", b"the-key", security_tool_acl(&trusted()));
        items.stop_at_add.lock().expect("hook").push("kek".into());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| move_to_exact(&items, SVC, "kek", None, &paths(), &|| Ok(Some(b"the-key".to_vec())))));
        assert!(r.is_err(), "stopped");
        assert!(items.get(SVC, "kek").is_none(), "stopped after the delete");
        let b = items.get(SVC, &backup_account("kek")).expect("the backup holds the value");
        assert_eq!(b.data, b"the-key");
        check_exact(&b.acl, &trusted()).expect("the backup is narrow");
    }

    #[test]
    fn move_to_exact_keeps_the_old_item_when_the_probe_fails() {
        let items = FakeItems::new();
        let old_acl = security_tool_acl(&trusted());
        items.put(SVC, "session", b"blob", old_acl.clone());
        *items.add_stores.lock().expect("hook") = Some(open_acl());
        let m = move_to_exact(&items, SVC, "session", None, &paths(), &|| Ok(Some(b"blob".to_vec()))).expect("move");
        assert!(matches!(&m, Moved::NotMoved(b, _) if b == b"blob"), "{m:?}");
        let it = items.get(SVC, "session").expect("old item stays");
        assert_eq!((it.data, it.acl), (b"blob".to_vec(), old_acl));
        assert!(items.get(SVC, PROBE_ACCOUNT).is_none());
    }

    /// The label macOS shows in its dialog follows the build: an exact item
    /// an older build named otherwise is written anew under this build's
    /// label, same bytes, same narrow list.
    #[test]
    fn guard_an_exact_item_under_an_old_label_is_relabelled() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("Old Connect sign-in"), b"blob", &paths()).expect("write");
        items.calls.lock().expect("calls").clear();
        let m = move_to_exact(&items, SVC, "session", Some("Acme Account sign-in"), &paths(), &|| panic!("an exact item isn't read the old way")).expect("move");
        assert_eq!(m, Moved::AlreadyExact(b"blob".to_vec()));
        assert_eq!(items.label(SVC, "session").expect("label").as_deref(), Some("Acme Account sign-in"));
        let it = items.get(SVC, "session").expect("item");
        assert_eq!(it.data, b"blob");
        check_exact(&it.acl, &trusted()).expect("narrow");
        assert!(items.get(SVC, &backup_account("session")).is_none(), "the backup goes once the new item checks out");
        // Backed up first, then rewritten.
        let calls = items.calls.lock().expect("calls").clone();
        let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("no {c} in {calls:?}"));
        assert!(at("add session.backup") < at("delete session"), "{calls:?}");
        assert!(at("delete session") < at("add session"), "{calls:?}");
    }

    /// Under the right label already: nothing is written or deleted.
    #[test]
    fn guard_an_exact_item_under_the_right_label_is_left_alone() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("Acme Account sign-in"), b"blob", &paths()).expect("write");
        items.calls.lock().expect("calls").clear();
        let m = move_to_exact(&items, SVC, "session", Some("Acme Account sign-in"), &paths(), &|| panic!("no old read")).expect("move");
        assert_eq!(m, Moved::AlreadyExact(b"blob".to_vec()));
        assert!(!items.calls.lock().expect("calls").iter().any(|c| c.starts_with("add") || c.starts_with("delete")), "nothing rewritten");
    }

    /// A label that can't be read (some macOS paths refuse it): the item is
    /// left as it is and the sign-in reads on, with no error to the person.
    #[test]
    fn guard_an_unreadable_label_leaves_the_item_alone_and_says_nothing() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("Old Connect sign-in"), b"blob", &paths()).expect("write");
        items.fail_label.lock().expect("hook").push("session".into());
        items.calls.lock().expect("calls").clear();
        let m = move_to_exact(&items, SVC, "session", Some("Acme Account sign-in"), &paths(), &|| panic!("no old read")).expect("no error");
        assert_eq!(m, Moved::AlreadyExact(b"blob".to_vec()));
        assert!(!items.calls.lock().expect("calls").iter().any(|c| c.starts_with("add") || c.starts_with("delete")), "nothing touched");
        assert_eq!(items.labels.lock().expect("fake").get(&(SVC.to_string(), "session".to_string())).map(String::as_str), Some("Old Connect sign-in"));
    }

    #[test]
    fn guard_no_label_asked_or_a_failed_relabel_leaves_the_item_as_it_was() {
        let items = FakeItems::new();
        write_exact(&items, SVC, "kek", None, b"the-key", &paths()).expect("write");
        items.calls.lock().expect("calls").clear();
        let m = move_to_exact(&items, SVC, "kek", None, &paths(), &|| panic!("no old read")).expect("move");
        assert_eq!(m, Moved::AlreadyExact(b"the-key".to_vec()));
        assert!(!items.calls.lock().expect("calls").iter().any(|c| c.starts_with("add")), "no label asked: never rewritten");
        // The backup write fails: the item stays, under its old label.
        let items = FakeItems::new();
        write_exact(&items, SVC, "session", Some("Old Connect sign-in"), b"blob", &paths()).expect("write");
        items.fail_add.lock().expect("hook").push(backup_account("session"));
        let m = move_to_exact(&items, SVC, "session", Some("Acme Account sign-in"), &paths(), &|| panic!("no old read")).expect("move");
        assert_eq!(m, Moved::AlreadyExact(b"blob".to_vec()));
        assert_eq!(items.get(SVC, "session").expect("kept").data, b"blob");
        assert_eq!(items.label(SVC, "session").expect("label").as_deref(), Some("Old Connect sign-in"));
    }

    #[test]
    fn move_to_exact_with_no_item_does_nothing() {
        let items = FakeItems::new();
        let m = move_to_exact(&items, SVC, "session", None, &paths(), &|| panic!("no old read")).expect("move");
        assert_eq!(m, Moved::Missing);
        assert!(items.calls.lock().expect("calls").is_empty());
    }
}
