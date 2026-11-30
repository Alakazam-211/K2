//! The two records (PRD 6.8): K2's serve record and K5's import record.
//! Both are same-user files: they are for the person and for support, not
//! a lock (what keeps the handover one-time is the person step and that
//! nothing live is left in K2 afterwards).
//!
//! The serve record also carries the refresh freeze (PRD 6.5, S2): from
//! the serve on, K2's daemon doesn't renew the K2 Connect session it
//! handed over, at this start or any later one, until the ack says the
//! handover was rolled back or refused. The freeze is bound to the session
//! that was served (its SHA-256, a one-way digest of a random token): a new
//! sign-in in K2 is a new session the freeze doesn't cover.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{APP_STATE_DIR, IMPORT_RECORD, SERVE_RECORD};

/// The ack's results (PRD 6.5).
pub const ACK_STORED: &str = "stored";
pub const ACK_REFUSED: &str = "refused";
pub const ACK_ROLLED_BACK: &str = "rolled-back";

/// K2's serve record, `<K2 home>/app-state/k5-handover-served.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServeRecord {
    pub v: u64,
    /// When the person confirmed (unix seconds).
    pub armed_at: Option<u64>,
    /// The person check's result: `approved`, or why not.
    pub local_auth: Option<String>,
    /// The receiver K2 served to.
    pub peer_identifier: Option<String>,
    pub peer_version: Option<String>,
    /// Hex.
    pub peer_cdhash: Option<String>,
    /// What was served: names and counts, never values.
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub counts: serde_json::Map<String, serde_json::Value>,
    /// When it was served.
    pub served_at: Option<u64>,
    /// The receiver's ack: `stored`, `refused`, `rolled-back`; `None` when
    /// none came.
    pub ack: Option<String>,
    pub ack_reason: Option<String>,
    /// Hex SHA-256 of the K2 Connect session that was served, when one was.
    pub frozen_session_sha256: Option<String>,
}

impl ServeRecord {
    /// A new serve is refused once one was stored.
    pub fn stored(&self) -> bool {
        self.ack.as_deref() == Some(ACK_STORED)
    }

    /// Whether K2 must not renew the session whose SHA-256 is
    /// `session_sha256`: a session was served and the ack didn't undo it.
    pub fn freezes(&self, session_sha256: &str) -> bool {
        let Some(frozen) = self.frozen_session_sha256.as_deref() else { return false };
        let lifted = matches!(self.ack.as_deref(), Some(ACK_ROLLED_BACK) | Some(ACK_REFUSED));
        !lifted && frozen.eq_ignore_ascii_case(session_sha256)
    }
}

/// Where the serve record is for a K2 home.
pub fn serve_record_path(k2_home: &Path) -> PathBuf {
    k2_home.join(APP_STATE_DIR).join(SERVE_RECORD)
}

/// Read the serve record. A missing record is `Ok(None)`; an unreadable or
/// malformed one is an error (the freeze then holds: see
/// [`freeze_holds`]).
pub fn read_serve_record(k2_home: &Path) -> Result<Option<ServeRecord>, String> {
    let p = serve_record_path(k2_home);
    match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{} is malformed ({e})", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {} ({e})", p.display())),
    }
}

/// Write it atomically, mode 0600.
pub fn write_serve_record(k2_home: &Path, rec: &ServeRecord) -> std::io::Result<()> {
    let p = serve_record_path(k2_home);
    let dir = p.parent().expect("the record has a folder");
    std::fs::create_dir_all(dir)?;
    let body = serde_json::to_vec_pretty(rec).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{SERVE_RECORD}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    {
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(&body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &p)
}

/// Whether K2's daemon must skip renewing the session whose SHA-256 is
/// `session_sha256`, at this start or now. A record that can't be read
/// keeps the freeze (fail closed: renewing a handed-over session would
/// revoke K5's copy).
pub fn freeze_holds(k2_home: &Path, session_sha256: &str) -> bool {
    match read_serve_record(k2_home) {
        Ok(None) => false,
        Ok(Some(r)) => r.freezes(session_sha256),
        Err(_) => true,
    }
}

/// Hex SHA-256 of a session blob, ASCII whitespace at either end ignored
/// (the serve reads the item's raw bytes, the renewal its trimmed text).
pub fn session_sha256(blob: &[u8]) -> String {
    use sha2::Digest;
    let start = blob.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(blob.len());
    let end = blob.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(start, |e| e + 1);
    sha2::Sha256::digest(&blob[start..end]).iter().map(|b| format!("{b:02x}")).collect()
}

/// K5's import record, `<K5 home>/app-state/k2-handover.json` (K5 writes
/// it; K2 reads only `result`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub v: u64,
    /// `stored` once the handover's items are K5's.
    pub result: String,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// Whether K5's import record in `k5_home` says `stored`.
pub fn import_stored(k5_home: &Path) -> bool {
    let p = k5_home.join(APP_STATE_DIR).join(IMPORT_RECORD);
    let Ok(meta) = std::fs::symlink_metadata(&p) else { return false };
    if !meta.is_file() || meta.len() > 1 << 20 {
        return false;
    }
    std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice::<ImportRecord>(&b).ok())
        .is_some_and(|r| r.v >= 1 && r.result == ACK_STORED)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-records-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// T38: the freeze is in the record, so a restarted daemon still honours it.
    #[test]
    fn t38_the_freeze_survives_a_restart_until_the_ack_lifts_it() {
        let home = tmp();
        let s = session_sha256(b"{\"refresh\":\"abc\"}");
        assert!(!freeze_holds(&home, &s), "no serve, no freeze");
        let mut rec = ServeRecord { v: 1, frozen_session_sha256: Some(s.clone()), served_at: Some(1), ..Default::default() };
        write_serve_record(&home, &rec).unwrap();
        // A "restart": read back from disk.
        assert!(freeze_holds(&home, &s), "served, no ack: frozen");
        assert!(!freeze_holds(&home, &session_sha256(b"a new sign-in")), "a new session isn't frozen");
        assert!(freeze_holds(&home, &session_sha256(b" {\"refresh\":\"abc\"}\n")), "the same session, read with a newline");
        rec.ack = Some(ACK_STORED.into());
        write_serve_record(&home, &rec).unwrap();
        assert!(freeze_holds(&home, &s), "stored: frozen for good");
        assert!(read_serve_record(&home).unwrap().unwrap().stored());
        rec.ack = Some(ACK_ROLLED_BACK.into());
        write_serve_record(&home, &rec).unwrap();
        assert!(!freeze_holds(&home, &s), "rolled back: lifted");
        rec.ack = Some(ACK_REFUSED.into());
        write_serve_record(&home, &rec).unwrap();
        assert!(!freeze_holds(&home, &s), "refused: lifted");
        // A record that can't be read keeps the freeze.
        std::fs::write(serve_record_path(&home), b"{not json").unwrap();
        assert!(freeze_holds(&home, &s));
    }

    #[cfg(unix)]
    #[test]
    fn the_record_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let home = tmp();
        write_serve_record(&home, &ServeRecord { v: 1, ..Default::default() }).unwrap();
        let mode = std::fs::metadata(serve_record_path(&home)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn import_record_reads_only_stored() {
        let k5 = tmp();
        assert!(!import_stored(&k5));
        std::fs::create_dir_all(k5.join(APP_STATE_DIR)).unwrap();
        let p = k5.join(APP_STATE_DIR).join(IMPORT_RECORD);
        std::fs::write(&p, br#"{"v":1,"result":"rolled-back"}"#).unwrap();
        assert!(!import_stored(&k5));
        std::fs::write(&p, br#"{"v":1,"result":"stored","fromVersion":"0.46.20"}"#).unwrap();
        assert!(import_stored(&k5));
        std::fs::write(&p, b"garbage").unwrap();
        assert!(!import_stored(&k5));
    }
}
