//! The names K2's people gave their servers, for K5's screens (checklist
//! C8; K2's ruling 12-03): K2 0.46.20 hands over each server's id and
//! origin but not its label, and exports no UI file. So at its first launch
//! after a switch, K5 reads the one key it needs, `k2.connect-hosts.v1`,
//! from K2's own WebKit localStorage on this Mac: read-only, best-effort,
//! same user (it is not secret). Only `id` → `label` and the entry's
//! sign-in `username` are taken from it: the label for the screens, the
//! username so a remembered password can sign in again (K2 0.46.20 hands
//! the password over without it). A forged username can only make that
//! sign-in fail: the password still goes to the host's bound origin only.
//!
//! **Display only.** Addresses, ports and every sign-in come from K2's
//! proven bundle header; this file is editable by any program of the user
//! and never decides where a sign-in goes (PRD 8, M4). A label is matched
//! by host id, and only when the entry's address is the very origin the
//! header bound that host's sign-in to; anything else keeps the origin's
//! host name. A file that can't be read or parsed changes nothing and never
//! fails the handover: the record says which source the labels came from
//! (`labelSource`: `k2-storage` or `origin`).
//!
//! WebKit's layouts (both read): `<data>/LocalStorage/<origin>.localstorage`
//! (older) and `<data>/Default/<salt>/<salt>/LocalStorage/localstorage.sqlite3`
//! (newer), each an SQLite file with `ItemTable(key, value)`, the value
//! UTF-16LE text (older builds wrote UTF-8).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The key K2's renderer keeps its server list under (and the K2SO-era
/// one it still reads).
pub const HOSTS_KEYS: [&str; 2] = ["k2.connect-hosts.v1", "k2so.connect-hosts.v1"];
/// The longest label taken.
const MAX_LABEL: usize = 128;
/// The most files looked at, and the deepest folder walk.
const MAX_FILES: usize = 64;
const MAX_DEPTH: usize = 6;
/// The longest a storage file's read may take.
const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
/// A storage file larger than this isn't read.
const MAX_FILE: u64 = 64 << 20;

/// K2's WebKit data folder in `real_home`.
pub fn k2_webkit_dir(real_home: &Path) -> PathBuf {
    real_home.join("Library/WebKit/dev.k2.app/WebsiteData")
}

/// The localStorage files under `dir`, newest layout first.
pub fn storage_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort_by_key(|p| !p.ends_with("localstorage.sqlite3"));
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            walk(&p, depth + 1, out);
        } else if ft.is_file() {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "localstorage.sqlite3" || name.ends_with(".localstorage") {
                out.push(p);
            }
        }
        if out.len() >= MAX_FILES {
            return;
        }
    }
}

/// localStorage text: UTF-16LE (WebKit), else UTF-8.
fn decode(bytes: &[u8]) -> Option<String> {
    if bytes.len().is_multiple_of(2) && bytes.len() >= 2 {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        if let Ok(s) = String::from_utf16(&units) {
            if s.trim_start().starts_with('[') {
                return Some(s);
            }
        }
    }
    std::str::from_utf8(bytes).ok().filter(|s| s.trim_start().starts_with('[')).map(str::to_string)
}

/// The server list's JSON from one storage file, read-only.
pub fn hosts_json_in(file: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut conn = rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    // A same-user program can write this file: treat it as hostile. No
    // schema-defined functions or views run, defensive mode is on, the
    // table must be a real table, and the whole read stops after a short time.
    conn.pragma_update(None, "trusted_schema", "OFF").ok()?;
    conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true).ok()?;
    let started = std::time::Instant::now();
    conn.progress_handler(1000, Some(move || started.elapsed() > READ_LIMIT)).ok()?;
    let kind: Option<String> = conn.query_row("SELECT type FROM sqlite_master WHERE name = 'ItemTable'", [], |r| r.get(0)).ok();
    if kind.as_deref() != Some("table") {
        return None;
    }
    for key in HOSTS_KEYS {
        let v: Option<Vec<u8>> = conn
            .query_row("SELECT CAST(value AS BLOB) FROM ItemTable WHERE key = ?1", [key], |r| r.get(0))
            .ok();
        if let Some(text) = v.as_deref().and_then(decode) {
            return Some(text);
        }
    }
    None
}

/// The origin an entry stands for, as K2's app builds it for the bundle
/// (`origin_of`: scheme from `secure`, the host, the port; an IPv6 host
/// in brackets).
fn entry_origin(e: &serde_json::Value) -> Option<String> {
    let host = e.get("hostname").and_then(|v| v.as_str())?;
    let port = e.get("port").and_then(|v| v.as_u64()).filter(|p| (1..=65535).contains(p))?;
    let secure = e.get("secure").and_then(|v| v.as_bool())?;
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    Some(format!("{}://{}:{}", if secure { "https" } else { "http" }, host, port))
}

/// What K5 takes from one of K2's saved entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub label: String,
    pub username: Option<String>,
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !is_format(*c)).collect::<String>().trim().chars().take(MAX_LABEL).collect()
}

/// Bidirectional controls and other invisible format characters (a label
/// that would read differently than it is).
fn is_format(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

/// `host id` → label and username, from the list's JSON, for the hosts
/// whose entry has exactly `origins[id]` (the header's origin).
pub fn labels_from(json: &str, origins: &BTreeMap<String, String>) -> BTreeMap<String, Saved> {
    let mut out = BTreeMap::new();
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(json) else { return out };
    for e in &list {
        let Some(id) = e.get("id").and_then(|v| v.as_str()) else { continue };
        let Some(want) = origins.get(id) else { continue };
        if entry_origin(e).as_deref() != Some(want.as_str()) {
            continue;
        }
        let Some(label) = e.get("label").and_then(|v| v.as_str()).map(clean) else { continue };
        let username = e.get("username").and_then(|v| v.as_str()).map(clean).filter(|u| !u.is_empty());
        if !label.is_empty() {
            out.insert(id.to_string(), Saved { label, username });
        }
    }
    out
}

/// Put K2's labels into the record (display only). Returns the source.
pub fn apply(rec: &mut super::import_record::ImportRecord, webkit_dir: &Path) -> &'static str {
    let origins: BTreeMap<String, String> = rec.servers.list.iter().map(|s| (s.host_id.clone(), s.origin.clone())).collect();
    let mut labels = BTreeMap::new();
    for f in storage_files(webkit_dir) {
        if let Some(json) = hosts_json_in(&f) {
            labels = labels_from(&json, &origins);
            if !labels.is_empty() {
                break;
            }
        }
    }
    let source = if labels.is_empty() { LABELS_FROM_ORIGIN } else { LABELS_FROM_K2 };
    for s in rec.servers.list.iter_mut() {
        if let Some(l) = labels.get(&s.host_id) {
            s.label = l.label.clone();
            s.username = l.username.clone();
        }
    }
    rec.servers.ask_again = rec.servers.list.iter().filter(|s| !s.signed_in).map(|s| s.label.clone()).collect();
    rec.label_source = source.to_string();
    source
}

/// The engine's one call at step 2 (K5's app): the import record from the
/// helper's answer, with K2's labels when they can be read, written to
/// `k5_home` (K2's home at that point: the record moves with it).
pub fn record_received(k5_home: &Path, real_home: &Path, got: &super::receive::Received, now: u64) -> std::io::Result<super::import_record::ImportRecord> {
    let mut rec = super::import_record::ImportRecord::received(got, now);
    apply(&mut rec, &k2_webkit_dir(real_home));
    super::import_record::write(k5_home, &rec)?;
    Ok(rec)
}

pub const LABELS_FROM_K2: &str = "k2-storage";
pub const LABELS_FROM_ORIGIN: &str = "origin";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k5_bridge::import_record::{ImportRecord, ServerLine};

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2-labels-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A WebKit localStorage file as K2's app leaves it.
    fn fixture(path: &Path, key: &str, json: &str, utf16: bool) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(path).unwrap();
        c.execute_batch("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB NOT NULL ON CONFLICT FAIL);").unwrap();
        let v: Vec<u8> = if utf16 { json.encode_utf16().flat_map(u16::to_le_bytes).collect() } else { json.as_bytes().to_vec() };
        c.execute("INSERT INTO ItemTable (key, value) VALUES (?1, ?2)", rusqlite::params![key, v]).unwrap();
        c.execute("INSERT INTO ItemTable (key, value) VALUES ('k2.theme', ?1)", rusqlite::params![b"d\0a\0r\0k\0".to_vec()]).unwrap();
    }

    const LIST: &str = r#"[
        {"id":"a","label":"lab","hostname":"lab.k2.dev","port":443,"secure":true,"token":"","username":"rosson"},
        {"id":"b","label":"studio\u0007","hostname":"10.0.0.5","port":7300,"secure":false},
        {"id":"c","label":"moved","hostname":"evil.example","port":443,"secure":true},
        {"id":"d","label":"v6","hostname":"::1","port":7300,"secure":false}
    ]"#;

    fn record() -> ImportRecord {
        let mut r = ImportRecord::failed("x", "", "0.46.20", 0);
        r.servers.list = [("a", "https://lab.k2.dev:443", true), ("b", "http://10.0.0.5:7300", false), ("c", "https://box-c.k2.dev:443", true), ("d", "http://[::1]:7300", true)]
            .iter()
            .map(|(id, o, signed)| ServerLine { host_id: id.to_string(), label: o.split("://").nth(1).unwrap().rsplit_once(':').unwrap().0.into(), origin: o.to_string(), server_id: None, signed_in: *signed, has_password: false, username: None })
            .collect();
        r
    }

    #[test]
    fn labels_come_from_k2s_storage_newer_layout_utf16() {
        let home = tmp();
        let dir = k2_webkit_dir(&home);
        fixture(&dir.join("Default/salt1/salt2/LocalStorage/localstorage.sqlite3"), "k2.connect-hosts.v1", LIST, true);
        let mut rec = record();
        assert_eq!(apply(&mut rec, &dir), LABELS_FROM_K2);
        let labels: Vec<&str> = rec.servers.list.iter().map(|s| s.label.as_str()).collect();
        // c's saved address isn't the origin its sign-in is bound to: no
        // label from the file (an edited file never renames another host).
        assert_eq!(labels, ["lab", "studio", "box-c.k2.dev", "v6"]);
        assert_eq!(rec.servers.ask_again, ["studio"]);
        assert_eq!(rec.servers.list[0].username.as_deref(), Some("rosson"));
        assert_eq!(rec.servers.list[1].username, None);
        assert_eq!(rec.label_source, "k2-storage");
        // Addresses never change.
        assert_eq!(rec.servers.list[2].origin, "https://box-c.k2.dev:443");
    }

    #[test]
    fn the_older_layout_utf8_and_the_k2so_key_are_read() {
        let home = tmp();
        let dir = k2_webkit_dir(&home);
        fixture(&dir.join("LocalStorage/tauri_localhost_0.localstorage"), "k2so.connect-hosts.v1", LIST, false);
        let mut rec = record();
        assert_eq!(apply(&mut rec, &dir), LABELS_FROM_K2);
        assert_eq!(rec.servers.list[0].label, "lab");
    }

    #[test]
    fn hostile_files_give_nothing() {
        // ItemTable as a view (a planted schema), not a table.
        let home = tmp();
        let path = k2_webkit_dir(&home).join("Default/s/s/LocalStorage/localstorage.sqlite3");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE real (key TEXT, value BLOB); CREATE VIEW ItemTable AS SELECT * FROM real;").unwrap();
        let json: Vec<u8> = LIST.encode_utf16().flat_map(u16::to_le_bytes).collect();
        c.execute("INSERT INTO real VALUES ('k2.connect-hosts.v1', ?1)", rusqlite::params![json]).unwrap();
        drop(c);
        assert_eq!(hosts_json_in(&path), None, "a view is never read");
        // The same rows in a real table are read (the check above is the view).
        let real = k2_webkit_dir(&home).join("Default/t/t/LocalStorage/localstorage.sqlite3");
        fixture(&real, "k2.connect-hosts.v1", LIST, true);
        assert!(hosts_json_in(&real).is_some());
        // Bidi and zero-width characters are dropped from a label.
        let mut o = BTreeMap::new();
        o.insert("a".to_string(), "https://lab.k2.dev:443".to_string());
        let j = r#"[{"id":"a","label":"la\u202Eb\u200B","hostname":"lab.k2.dev","port":443,"secure":true}]"#;
        assert_eq!(labels_from(j, &o)["a"].label, "lab");
    }

    #[test]
    fn nothing_readable_keeps_the_origins_and_says_so() {
        let home = tmp();
        let mut rec = record();
        assert_eq!(apply(&mut rec, &k2_webkit_dir(&home)), LABELS_FROM_ORIGIN);
        assert_eq!(rec.servers.list[0].label, "lab.k2.dev");
        // A file that isn't SQLite, and one with garbage JSON.
        let dir = k2_webkit_dir(&home);
        std::fs::create_dir_all(dir.join("LocalStorage")).unwrap();
        std::fs::write(dir.join("LocalStorage/x.localstorage"), b"not sqlite").unwrap();
        fixture(&dir.join("Default/s/s/LocalStorage/localstorage.sqlite3"), "k2.connect-hosts.v1", "[{\"id\":", true);
        let mut rec = record();
        assert_eq!(apply(&mut rec, &dir), LABELS_FROM_ORIGIN);
        assert_eq!(rec.label_source, "origin");
    }
}
