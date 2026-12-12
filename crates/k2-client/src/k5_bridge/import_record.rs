//! K5's import record, `<K5 home>/app-state/k2-handover.json` (PRD 6.8,
//! 4.5, 16; checklist C8/C9): what came over from K2, for K5's screens (the
//! welcome, 6d, the "Came over from K2" card) and for support. Names and
//! counts only, never a value. A same-user file: it steers wording, never
//! a decision about a key (PRD 12.3.3).
//!
//! K2 0.46.20 reads one field of it: `result == "stored"` (its
//! `--retire-k2-app-items` precondition, `records::import_stored`). K5
//! writes `stored` only at its commit.
//!
//! Also here: the one list of failure reasons K5 shows ([`reason`],
//! [`classify`]): every code the helper, K2's serve (as `k2-refused:<code>`)
//! and the engine can give maps to one of them.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{APP_STATE_DIR, IMPORT_RECORD};

/// The reasons K5 shows on 6d (and keeps in the record). Final names.
pub mod reason {
    /// K2 wasn't waiting for the handover: never armed on this computer,
    /// or the 15-minute arm ran out before K5 collected (PRD 12.1 row 2).
    pub const K2_NOT_WAITING: &str = "k2-not-waiting";
    /// K2's app was still gathering what it hands over when K5's wait ended.
    pub const K2_NOT_HANDED_OVER: &str = "k2-not-handed-over";
    /// K2 was closed while K5 waited for its handover.
    pub const K2_CLOSED: &str = "k2-closed-handing-over";
    /// K5 stopped after receiving, before it saved everything (the app or
    /// the helper quit or crashed; 12.1 row 3; a handoff file left at
    /// `serving`, 12.3.4 row 4).
    pub const K5_STOPPED: &str = "k5-stopped";
    /// Reading or writing an item would have shown a keychain prompt
    /// (`item` says which).
    pub const KEYCHAIN_WOULD_PROMPT: &str = "keychain-would-prompt";
    /// Another program had an item at one of K5's names that came back, or
    /// the keychain kept another access list (M3; `item` says which).
    pub const KEYCHAIN_ITEM_SQUATTED: &str = "keychain-item-squatted";
    /// The keychain answered an error (`item` says which).
    pub const KEYCHAIN_ERROR: &str = "keychain-error";
    /// K2 couldn't confirm this copy of K5 is genuine (K2 refused the
    /// helper's code signature: M2).
    pub const K5_NOT_GENUINE: &str = "k5-not-genuine";
    /// K5 couldn't confirm it was talking to K2 (the socket's listener
    /// failed the check: another program took K2's socket, T4b).
    pub const K2_NOT_GENUINE: &str = "k2-not-genuine";
    /// This K5 is older than K2 accepts (K2's `minReceiver` floor).
    pub const K5_TOO_OLD: &str = "k5-too-old";
    /// K2 is older than 0.46.20: not a 6d line, K5 shows PRD 4.3 (b).
    pub const K2_TOO_OLD: &str = "k2-too-old";
    /// This computer's server couldn't move and was put back (L4's
    /// rollback; `step` in the detail).
    pub const MOVED_HOME_ROLLBACK: &str = "moved-home-rollback";
    /// The switch stopped partway and was undone (12.1 rows 5-7; a
    /// handoff file `aborted`).
    pub const UNDONE: &str = "undone";
    /// K2 was restored before the switch finished (the pending flag was
    /// gone when the engine looked again, 12.3.7 item 2).
    pub const K2_RESTORED: &str = "k2-restored";
    /// Anything else (K2's log or K5's journal has the code).
    pub const UNEXPECTED: &str = "unexpected";

    /// Every reason, for the screens' table and its test.
    pub const ALL: [&str; 15] = [
        K2_NOT_WAITING,
        K2_NOT_HANDED_OVER,
        K2_CLOSED,
        K5_STOPPED,
        KEYCHAIN_WOULD_PROMPT,
        KEYCHAIN_ITEM_SQUATTED,
        KEYCHAIN_ERROR,
        K5_NOT_GENUINE,
        K2_NOT_GENUINE,
        K5_TOO_OLD,
        K2_TOO_OLD,
        MOVED_HOME_ROLLBACK,
        UNDONE,
        K2_RESTORED,
        UNEXPECTED,
    ];
}

/// Which item a keychain reason is about.
pub mod item {
    pub const VAULT_KEY: &str = "vault-key";
    pub const SIGN_INS: &str = "sign-ins";
    pub const CONNECT: &str = "connect";
}

/// A failure, as the record keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    /// One of [`reason::ALL`].
    pub code: String,
    /// For the keychain reasons: one of [`item`]'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// The raw code it came from (support; not shown).
    pub raw: String,
}

/// The item a keychain name is about (K2's or K5's service names).
fn item_of(detail: &str) -> Option<&'static str> {
    if detail.contains(".vault") {
        Some(item::VAULT_KEY)
    } else if detail.contains(".connect.account") {
        Some(item::CONNECT)
    } else if detail.contains(".connect.host-") || detail.contains(".voice.device") {
        Some(item::SIGN_INS)
    } else {
        None
    }
}

/// Map a raw code (the helper's, `k2-refused:<K2's serve code>`, or the
/// engine's) and its detail to the one reason K5 shows.
pub fn classify(raw: &str, detail: &str) -> Reason {
    let r = |code: &str, item: Option<&str>| Reason { code: code.into(), item: item.map(str::to_string), raw: raw.chars().take(80).collect() };
    if let Some(k2) = raw.strip_prefix("k2-refused:") {
        // K2's serve refused the helper; K2 sends the code only.
        return match k2 {
            c if c.starts_with("peer-check") => r(reason::K5_NOT_GENUINE, None),
            "k5-too-old" => r(reason::K5_TOO_OLD, None),
            // K2's serve reads only its vault items with that code.
            "keychain-would-prompt" => r(reason::KEYCHAIN_WOULD_PROMPT, Some(item::VAULT_KEY)),
            "keychain-error" => r(reason::KEYCHAIN_ERROR, Some(item::VAULT_KEY)),
            "connect-read" => r(reason::KEYCHAIN_ERROR, Some(item::CONNECT)),
            // The arm ended (served already, or the app's items never came).
            "no-app-set" | "already-served" => r(reason::K2_NOT_WAITING, None),
            _ => r(reason::UNEXPECTED, None),
        };
    }
    match raw {
        "k2-not-armed" => r(reason::K2_NOT_WAITING, None),
        "k2-not-handed-over" => r(reason::K2_NOT_HANDED_OVER, None),
        "k2-closed-handing-over" => r(reason::K2_CLOSED, None),
        // K5's own app or daemon beside the helper isn't our signed program.
        "k5-readers-not-ours" => r(reason::K5_NOT_GENUINE, None),
        c if c.starts_with("peer-check") => r(reason::K2_NOT_GENUINE, None),
        "k2-too-old" => r(reason::K2_TOO_OLD, None),
        "keychain-would-prompt" | "keychain-item-squatted" | "keychain-error" => {
            let code = reason::ALL.into_iter().find(|c| *c == raw).unwrap_or(reason::UNEXPECTED);
            r(code, item_of(detail))
        }
        "k5-stopped" | "pipe-closed" => r(reason::K5_STOPPED, None),
        "moved-home-rollback" => r(reason::MOVED_HOME_ROLLBACK, None),
        c if c.starts_with("moved-home-rollback:") => r(reason::MOVED_HOME_ROLLBACK, None),
        "undone" | "aborted" => r(reason::UNDONE, None),
        "k2-restored" => r(reason::K2_RESTORED, None),
        _ => r(reason::UNEXPECTED, None),
    }
}

/// One server that came over (no secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLine {
    pub host_id: String,
    /// What K5 shows: the origin's host (K2 0.46.20 sends no label).
    pub label: String,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// A sign-in came over for it.
    pub signed_in: bool,
    pub has_password: bool,
    /// The sign-in's username, from K2's saved entry when it could be read
    /// (`k2_labels`): a remembered password needs it to sign in again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// The servers part.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Servers {
    pub total: u64,
    pub signed_in: u64,
    /// Labels of the servers that ask to sign in again (no sign-in came).
    pub ask_again: Vec<String>,
    pub list: Vec<ServerLine>,
}

/// This computer's server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServer {
    pub moved: bool,
    /// Unix seconds of the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// The import record, v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub v: u64,
    /// `received` (the helper saved the items; not committed yet),
    /// `stored` (committed: what K2 0.46.20 reads), `failed`.
    pub result: String,
    /// What K5's screens read: `ok` (stored) or `failed`. (`none`, no K2
    /// home, is no record at all: [`FirstLaunch`].)
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// The K2 version it came from.
    pub from_version: String,
    pub received_at: u64,
    #[serde(default)]
    pub servers: Servers,
    /// Where the servers' labels came from: `k2-storage` (K2's saved
    /// list, display only) or `origin` (the address's host name).
    #[serde(default = "origin_source")]
    pub label_source: String,
    pub remembered_passwords: u64,
    pub voice_devices: u64,
    /// The K2 Connect sign-in came over.
    pub connect: bool,
    /// The vault key came over (Mac).
    pub vault_key: bool,
    #[serde(default)]
    pub local_server: LocalServer,
    /// `done`, `pending` (K5 tries at each start), `none` (no vault key
    /// came: nothing to re-key).
    pub rekey: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rekey_error: Option<String>,
    /// K2's other copies: `pending` (not tried yet), `removed`, `kept`
    /// (another account on this Mac still uses K2), `left` (K2 was gone
    /// before K5 could run its retire modes; or they refused).
    pub k2_copies: String,
    /// Each retire mode's one-line result (names and counts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retires: Vec<serde_json::Value>,
    /// The undo didn't finish (PRD 12.2): K5 runs no local server and keeps
    /// its journal; its own line, not 6d.
    #[serde(default)]
    pub rollback_incomplete: bool,
    /// The served K2 Connect session's SHA-256 (the handoff file's
    /// `session_sha`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_sha256: Option<String>,
}

pub mod rekey {
    pub const DONE: &str = "done";
    pub const PENDING: &str = "pending";
    pub const NONE: &str = "none";
}

pub mod copies {
    pub const PENDING: &str = "pending";
    pub const REMOVED: &str = "removed";
    pub const KEPT: &str = "kept";
    pub const LEFT: &str = "left";
}

/// The cleanup of K2's old copies runs by itself once K5
/// confirmed everything arrived; when it couldn't, K5 says so plainly.
/// `None` while nothing needs saying (not tried yet, removed, or kept for
/// another account). This app is named by the build's `PRODUCT_NAME`
/// (K.11, K2's answer 5); only K2, the app it replaced, is written out.
pub fn copies_notice(rec: &ImportRecord) -> Option<String> {
    if rec.k2_copies != copies::LEFT {
        return None;
    }
    let me = crate::brand::PRODUCT_NAME;
    if rec.retires.is_empty() {
        return Some(format!("K2\u{2019}s old copies of your sign-ins are still on this Mac: K2 was removed before {me} could clear them. {me} has its own copies and doesn\u{2019}t use them."));
    }
    Some(format!("K2\u{2019}s old copies of your sign-ins and vault key are still on this Mac. {me} couldn\u{2019}t confirm that everything arrived, so nothing was removed. {me} tries again each time it starts while K2 is here."))
}

fn host_label(origin: &str) -> String {
    let rest = origin.split_once("://").map(|(_, r)| r).unwrap_or(origin);
    let host = rest.rsplit_once(':').map(|(h, _)| h).unwrap_or(rest);
    host.trim_start_matches('[').trim_end_matches(']').to_string()
}

impl ImportRecord {
    /// The record at the helper's `start` (step 2): `received`.
    pub fn received(got: &super::receive::Received, now: u64) -> ImportRecord {
        let list: Vec<ServerLine> = got
            .hosts
            .iter()
            .map(|h| ServerLine { host_id: h.host_id.clone(), label: host_label(&h.origin), origin: h.origin.clone(), server_id: h.server_id.clone(), signed_in: h.has_token, has_password: h.has_password, username: None })
            .collect();
        let count = |pre: &str| got.written.iter().filter(|w| w.contains(pre)).count() as u64;
        ImportRecord {
            v: 1,
            result: "received".into(),
            outcome: "ok".into(),
            reason: None,
            from_version: got.from_version.clone(),
            received_at: now,
            servers: Servers {
                total: list.len() as u64,
                signed_in: list.iter().filter(|s| s.signed_in).count() as u64,
                ask_again: list.iter().filter(|s| !s.signed_in).map(|s| s.label.clone()).collect(),
                list,
            },
            label_source: origin_source(),
            remembered_passwords: count(".connect.host-password/"),
            voice_devices: count(".voice.device/"),
            connect: count(".connect.account/") > 0,
            vault_key: got.vault,
            local_server: LocalServer::default(),
            rekey: if got.vault { rekey::PENDING } else { rekey::NONE }.into(),
            rekey_error: None,
            k2_copies: copies::PENDING.into(),
            retires: Vec::new(),
            rollback_incomplete: false,
            session_sha256: got.session_sha256.clone(),
        }
    }

    /// A failed switch with its reason.
    pub fn failed(raw: &str, detail: &str, from_version: &str, now: u64) -> ImportRecord {
        ImportRecord {
            v: 1,
            result: "failed".into(),
            outcome: "failed".into(),
            reason: Some(classify(raw, detail)),
            from_version: from_version.into(),
            received_at: now,
            servers: Servers::default(),
            label_source: origin_source(),
            remembered_passwords: 0,
            voice_devices: 0,
            connect: false,
            vault_key: false,
            local_server: LocalServer::default(),
            rekey: rekey::NONE.into(),
            rekey_error: None,
            k2_copies: copies::PENDING.into(),
            retires: Vec::new(),
            rollback_incomplete: false,
            session_sha256: None,
        }
    }
}

fn origin_source() -> String {
    "origin".into()
}

pub fn path_in(k5_home: &Path) -> PathBuf {
    k5_home.join(APP_STATE_DIR).join(IMPORT_RECORD)
}

/// Read it: `Ok(None)` no record. A link or a non-file isn't a record.
pub fn read(k5_home: &Path) -> Result<Option<ImportRecord>, String> {
    read_at(&path_in(k5_home))
}

fn read_at(p: &Path) -> Result<Option<ImportRecord>, String> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_file() && m.len() <= 1 << 20 => {}
        Ok(_) => return Err(format!("{} isn't a record", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} ({e})", p.display())),
    }
    let b = std::fs::read(p).map_err(|e| format!("{} ({e})", p.display()))?;
    serde_json::from_slice(&b).map(Some).map_err(|e| format!("{} is malformed ({e})", p.display()))
}

/// Write it atomically, 0600 (temp file in the folder, fsync, rename).
pub fn write(k5_home: &Path, rec: &ImportRecord) -> std::io::Result<()> {
    let p = path_in(k5_home);
    std::fs::create_dir_all(p.parent().expect("a folder"))?;
    write_at(&p, rec)
}

/// The record of a switch that didn't finish (K.11, K2's answer 2): its
/// reason, for K5's first screen when it opens again. In K5's journal
/// folder, never in a home: a `~/.k5` made before the switch would make
/// the next switch refuse (both homes real, the takeover's preflight), and
/// K2's home is K2's. The first screen is the only reader
/// (`k5_switch_failed`); a later switch replaces it, and once a switch is
/// done or Start fresh is chosen that screen never shows again.
pub const FAILED_FILE: &str = "k2-handover-failed.json";

/// [`FAILED_FILE`] in K5's journal folder `journal_dir`.
pub fn failed_path_in(journal_dir: &Path) -> PathBuf {
    journal_dir.join(FAILED_FILE)
}

/// Write a failed switch's record in `journal_dir` (made `0700` when
/// missing, as the takeover's preflight wants it), `0600`, atomically.
pub fn write_failed_in(journal_dir: &Path, rec: &ImportRecord) -> std::io::Result<()> {
    if std::fs::symlink_metadata(journal_dir).is_err() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(journal_dir)?;
    }
    write_at(&failed_path_in(journal_dir), rec)
}

/// The failed switch's record in `journal_dir`: `Ok(None)` none.
pub fn read_failed_in(journal_dir: &Path) -> Result<Option<ImportRecord>, String> {
    read_at(&failed_path_in(journal_dir))
}

/// Remove it (a new switch began). Not there is fine.
pub fn clear_failed_in(journal_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(failed_path_in(journal_dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// [`write_failed_in`] K5's journal folder for the user record's home.
pub fn write_failed(rec: &ImportRecord) -> Result<PathBuf, String> {
    let dir = failed_journal_dir()?;
    write_failed_in(&dir, rec).map_err(|e| format!("write {}: {e}", failed_path_in(&dir).display()))?;
    Ok(failed_path_in(&dir))
}

/// K5's journal folder for the user record's home.
pub fn failed_journal_dir() -> Result<PathBuf, String> {
    let home = super::real_home::real_user_home().ok_or("this user has no home in the user record")?;
    super::handoff::journal_dir(&home).ok_or_else(|| "K5's journal folder can't be named".to_string())
}

/// The failed record for K2's refusal while K5 waited (the wait's
/// `failed`, K2's raw serve code): classified as `k2-refused:<code>`.
pub fn failed_in_k2(k2_code: &str, from_version: &str, now: u64) -> ImportRecord {
    ImportRecord::failed(&format!("k2-refused:{k2_code}"), "", from_version, now)
}

/// Write `rec` at `p` atomically, 0600.
fn write_at(p: &Path, rec: &ImportRecord) -> std::io::Result<()> {
    let dir = p.parent().expect("a folder");
    let body = serde_json::to_vec_pretty(rec).map_err(std::io::Error::other)?;
    // A new file under a name nobody can guess: never an existing file,
    // never through a link a same-user program left there.
    let tmp = dir.join(format!(".{IMPORT_RECORD}.{}.tmp", temp_suffix()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(&body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, p)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// 16 random bytes in hex (the time and the process id only if the
/// system's random source can't be read; `create_new` still refuses any
/// file already there).
fn temp_suffix() -> String {
    use std::io::Read as _;
    let mut b = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_ok();
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b[..8].copy_from_slice(&(t as u64).to_le_bytes());
        b[8..12].copy_from_slice(&std::process::id().to_le_bytes());
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What K5 knows at a launch with no import record (PRD 4.3): whether
/// K2's home is on this computer, K2's version, and whether a switch ever
/// ran (K2's serve record exists).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstLaunch {
    pub k2_home: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k2_version: Option<String>,
    pub switch_ran: bool,
}

/// The facts in `real_home`. `k2_version` is read from the K2.app at
/// `k2_app` (its `Info.plist`), when given and readable.
pub fn first_launch(real_home: &Path, k2_app: Option<&Path>) -> FirstLaunch {
    let k2 = real_home.join(super::receive::k2::HOME_DIR);
    let k2_home = std::fs::symlink_metadata(&k2).is_ok();
    let switch_ran = super::records::serve_record_path(&k2).exists();
    let k2_version = k2_app.and_then(|a| std::fs::read_to_string(a.join("Contents/Info.plist")).ok()).and_then(|t| plist_string(&t, "CFBundleShortVersionString"));
    FirstLaunch { k2_home, k2_version, switch_ran }
}

/// A `<key>k</key><string>v</string>` pair from an XML plist's text.
fn plist_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("<key>{key}</key>"))?;
    let rest = &text[at..];
    let s = rest.find("<string>")? + "<string>".len();
    let e = rest[s..].find("</string>")?;
    Some(rest[s..s + e].trim().to_string()).filter(|v| !v.is_empty() && v.len() <= 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_maps_to_one_final_reason() {
        let cases = [
            ("k2-not-armed", "", reason::K2_NOT_WAITING, None),
            (crate::takeover::handover_hooks::NOT_HANDED_OVER, "", reason::K2_NOT_HANDED_OVER, None),
            (crate::takeover::handover_hooks::K2_CLOSED, "", reason::K2_CLOSED, None),
            ("peer-check:requirement", "", reason::K2_NOT_GENUINE, None),
            ("k2-refused:peer-check:flags", "", reason::K5_NOT_GENUINE, None),
            ("k2-refused:k5-too-old", "", reason::K5_TOO_OLD, None),
            ("k2-refused:keychain-would-prompt", "", reason::KEYCHAIN_WOULD_PROMPT, Some(item::VAULT_KEY)),
            ("k2-refused:connect-read", "", reason::KEYCHAIN_ERROR, Some(item::CONNECT)),
            ("k2-refused:no-app-set", "", reason::K2_NOT_WAITING, None),
            ("k2-refused:memory", "", reason::UNEXPECTED, None),
            ("k2-too-old", "", reason::K2_TOO_OLD, None),
            ("keychain-item-squatted", "dev.k5.vault/kek: list", reason::KEYCHAIN_ITEM_SQUATTED, Some(item::VAULT_KEY)),
            ("keychain-item-squatted", "dev.k5.connect.host-token/h: list", reason::KEYCHAIN_ITEM_SQUATTED, Some(item::SIGN_INS)),
            ("keychain-would-prompt", "dev.k5.connect.account/session: x", reason::KEYCHAIN_WOULD_PROMPT, Some(item::CONNECT)),
            ("keychain-error", "dev.k5.voice.device/d: x", reason::KEYCHAIN_ERROR, Some(item::SIGN_INS)),
            ("bad-bundle", "", reason::UNEXPECTED, None),
            ("moved-home-rollback:rename", "", reason::MOVED_HOME_ROLLBACK, None),
            ("aborted", "", reason::UNDONE, None),
            ("k2-restored", "", reason::K2_RESTORED, None),
            ("pipe-closed", "", reason::K5_STOPPED, None),
        ];
        for (raw, detail, code, it) in cases {
            let r = classify(raw, detail);
            assert_eq!((r.code.as_str(), r.item.as_deref()), (code, it), "{raw}");
            assert!(reason::ALL.contains(&r.code.as_str()));
            assert_eq!(r.raw, raw);
        }
    }

    #[test]
    fn the_record_round_trips_and_k2_reads_stored_only() {
        let d = std::env::temp_dir().join(format!("k5-import-{}", uuid::Uuid::new_v4()));
        let got = super::super::receive::Received {
            from_version: "0.46.20".into(),
            hosts: vec![
                super::super::receive::Host { host_id: "a".into(), origin: "https://lab.k2.dev:443".into(), secure: true, server_id: Some("00ff".into()), has_token: true, has_password: true },
                super::super::receive::Host { host_id: "b".into(), origin: "http://[::1]:7300".into(), secure: false, server_id: None, has_token: false, has_password: false },
            ],
            written: vec!["dev.k5.connect.account/session".into(), "dev.k5.connect.host-token/a".into(), "dev.k5.connect.host-password/a".into()],
            vault: true,
            session_sha256: Some("ab".into()),
            k2_version: "0.46.20".into(),
            k2_cdhash: "00".into(),
        };
        let mut rec = ImportRecord::received(&got, 7);
        assert_eq!(rec.servers.total, 2);
        assert_eq!(rec.servers.signed_in, 1);
        assert_eq!(rec.servers.ask_again, ["::1"]);
        assert_eq!(rec.servers.list[0].label, "lab.k2.dev");
        assert_eq!(rec.remembered_passwords, 1);
        assert!(rec.connect && rec.vault_key);
        assert_eq!(rec.rekey, rekey::PENDING);
        write(&d, &rec).unwrap();
        assert_eq!(read(&d).unwrap().unwrap(), rec);
        assert!(!super::super::records::import_stored(&d), "received isn't stored");
        rec.result = "stored".into();
        write(&d, &rec).unwrap();
        assert!(super::super::records::import_stored(&d), "K2 0.46.20's reader takes it");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path_in(&d)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let f = ImportRecord::failed("k2-refused:peer-check:requirement", "", "0.46.20", 9);
        assert_eq!(f.outcome, "failed");
        assert_eq!(f.reason.unwrap().code, reason::K5_NOT_GENUINE);
    }

    /// K.11's `k11-k2-stopped` table: K2's raw serve code from the wait
    /// becomes one final reason (the screen's words are keyed by it, never
    /// by the raw code).
    #[test]
    fn k2s_serve_codes_from_the_wait_map_to_the_k11_reasons() {
        let cases = [
            ("peer-check:flags", reason::K5_NOT_GENUINE, None),
            ("peer-check:requirement", reason::K5_NOT_GENUINE, None),
            ("k5-too-old", reason::K5_TOO_OLD, None),
            ("keychain-would-prompt", reason::KEYCHAIN_WOULD_PROMPT, Some(item::VAULT_KEY)),
            ("keychain-error", reason::KEYCHAIN_ERROR, Some(item::VAULT_KEY)),
            ("connect-read", reason::KEYCHAIN_ERROR, Some(item::CONNECT)),
            ("no-app-set", reason::K2_NOT_WAITING, None),
            ("already-served", reason::K2_NOT_WAITING, None),
            ("refused", reason::UNEXPECTED, None),
            ("", reason::UNEXPECTED, None),
        ];
        for (code, want, it) in cases {
            let rec = failed_in_k2(code, "0.46.20", 4);
            assert_eq!(rec.result, "failed");
            let r = rec.reason.expect("a reason");
            assert_eq!((r.code.as_str(), r.item.as_deref()), (want, it), "{code}");
            assert_eq!(r.raw, format!("k2-refused:{code}"));
        }
    }

    /// K.11, K2's answer 5: the copies notice names this app by the
    /// build's PRODUCT_NAME; only K2, the app it replaced, is written out.
    #[test]
    fn the_copies_notice_names_this_app_by_the_brand() {
        let src = include_str!("import_record.rs");
        let body = &src[src.find("pub fn copies_notice(").expect("copies_notice")..];
        let body = &body[..body.find("\n}\n").expect("its end")];
        assert!(body.contains("crate::brand::PRODUCT_NAME"), "{body}");
        assert!(!body.contains("K5"), "this app's name is never written out: {body}");
        let mut rec = ImportRecord::failed("x", "", "0.46.20", 0);
        rec.k2_copies = copies::LEFT.into();
        let me = crate::brand::PRODUCT_NAME;
        assert!(copies_notice(&rec).is_some_and(|n| n.contains(&format!("before {me} could clear them"))));
        rec.retires.push(serde_json::json!({"mode": "vault", "result": "refused"}));
        assert!(copies_notice(&rec).is_some_and(|n| n.contains(&format!("{me} tries again each time it starts"))));
    }

    #[test]
    fn first_launch_facts() {
        let home = std::env::temp_dir().join(format!("k5-first-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(first_launch(&home, None), FirstLaunch { k2_home: false, k2_version: None, switch_ran: false });
        let k2 = home.join(super::super::receive::k2::HOME_DIR);
        std::fs::create_dir_all(k2.join("app-state")).unwrap();
        let app = home.join("K2.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "<dict><key>CFBundleShortVersionString</key>\n<string>0.46.20</string></dict>").unwrap();
        let f = first_launch(&home, Some(&app));
        assert!(f.k2_home && !f.switch_ran);
        assert_eq!(f.k2_version.as_deref(), Some("0.46.20"));
        std::fs::write(super::super::records::serve_record_path(&k2), "{}").unwrap();
        assert!(first_launch(&home, None).switch_ran);
    }
}
