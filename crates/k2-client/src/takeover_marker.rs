//! K5's takeover marker (K5 plan, Amendment 3 M1-M9; Amendment 4 rulings
//! 3 and 4): the file's format, K5's writer, and a careful reader.
//!
//! The marker is K5's `takeover.json` at the top of the moved home's real
//! folder (`~/.k5/takeover.json`). Its format is fixed (M3-M5): one JSON
//! object of at most 4096 bytes; `marker` (`"k5-home-takeover"`), `v` (an
//! integer of 1 or more) and `owner.binary` (the owner daemon's program
//! path) are read, and `byVersion`. Unknown keys are ignored.
//!
//! The file alone decides nothing. Whether K2 treats this computer as moved
//! to K5 is `k5_bridge::moved` (the K2 side): the home must really have
//! moved and the marker's owner must be K5's signed daemon. A marker in a
//! real `~/.k2`, or naming any other program, is ignored.
//!
//! Built for brand k2 (the reader) and brand k5 (the writer) only.

use std::path::{Path, PathBuf};

/// The marker's file name, at the top of the home's real folder.
pub const MARKER_FILE: &str = "takeover.json";
/// The `marker` key's one value. A file without it is not a marker.
pub const MARKER_VALUE: &str = "k5-home-takeover";
/// The largest marker file read. A larger file is not a marker.
pub const MAX_BYTES: u64 = 4096;
/// The daemon's exit code when K5 owns its home: "stopped for good, do not
/// restart". Not 0 (launchd and systemd restart a clean exit; the daemon
/// uses 0 to ask for that), not 1-5 (the CLI's meanings), not 75 or 76
/// (the Windows supervisor's restart and already-running). The systemd
/// units carry `RestartPreventExitStatus=77`, and the Windows supervisor
/// ends its loop on it.
pub const EXIT_K5_OWNS_HOME: i32 = crate::daemon_lifecycle::EXIT_STOPPED_FOR_GOOD;

/// `brand/k2-bridge-version.txt`, embedded at build time: the one place
/// the bridge's version lives (K5's Linux packages take their K2 floor from
/// the same file, `packaging/linux-brand.py`).
const BRIDGE_VERSION_FILE: &str = include_str!("../../../brand/k2-bridge-version.txt");

/// The bridge, the last K2 release: the oldest K2 that reads this marker
/// and refuses a floor migration (row I6's package version floor). A build
/// older than it can read neither guard, so packaging never puts one back
/// over a home K5 moved, and K5's writer may count on every K2 at or above
/// it stopping. The file's one `x.y.z` line (`#` lines are comments).
pub fn bridge_version() -> &'static str {
    bridge_version_from(BRIDGE_VERSION_FILE).expect("brand/k2-bridge-version.txt holds one x.y.z line")
}

/// The rule of [`bridge_version`] over a file's text: exactly one line
/// that is not blank or a `#` comment, of three numbers joined by dots.
pub fn bridge_version_from(text: &str) -> Option<&str> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let v = lines.next()?;
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (ok && lines.next().is_none()).then_some(v)
}

/// Whether `version` is a K2 that reads the marker (the bridge or later).
pub fn reads_the_marker(version: &str) -> bool {
    !newer_than(bridge_version(), version)
}

/// A marker that counts: the three decision keys, and what the words and
/// the "open K5" button use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// Where it was read.
    pub path: PathBuf,
    /// The format version (1 or more).
    pub v: u64,
    /// The owner daemon's program path, as written.
    pub owner_binary: String,
    /// `owner.kind` (`macos-app`, `systemd-user`, ...), when a string.
    pub owner_kind: Option<String>,
    /// `owner.id` (a bundle id, unit or service name), when a non-empty string.
    pub owner_id: Option<String>,
    /// `byVersion`, when a string.
    pub by_version: Option<String>,
}

/// The marker at `path`: `Ok(None)` no file, `Err(why)` a file that is not
/// a marker. One open, never following a link and never waiting on a FIFO
/// (`O_NOFOLLOW | O_NONBLOCK`), then the open file must be a regular file;
/// at most 4097 bytes are read.
pub fn read_marker_at(path: &Path) -> Result<Option<Marker>, String> {
    Ok(read_marker_with_bytes_at(path)?.map(|(m, _)| m))
}

/// [`read_marker_at`], with the exact bytes it checked (the after-commit
/// steps hash these, never a second read of the file).
pub fn read_marker_with_bytes_at(path: &Path) -> Result<Option<(Marker, Vec<u8>)>, String> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let f = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("unreadable ({e})")),
    };
    let meta = f.metadata().map_err(|e| format!("unreadable ({e})"))?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err(format!("{} bytes, more than {MAX_BYTES}", meta.len()));
    }
    let mut bytes = Vec::with_capacity(MAX_BYTES as usize + 1);
    f.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("unreadable ({e})"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("more than {MAX_BYTES} bytes"));
    }
    Ok(parse_marker(path, &bytes)?.map(|m| (m, bytes)))
}

/// The format check (M3, M4, M6 parts 2 and 3) on a file's bytes.
fn parse_marker(path: &Path, bytes: &[u8]) -> Result<Option<Marker>, String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err("starts with a byte-order mark".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("not JSON ({e})"))?;
    let obj = value.as_object().ok_or("not a JSON object")?;
    if obj.get("marker").and_then(|m| m.as_str()) != Some(MARKER_VALUE) {
        return Err(format!("its \"marker\" is not \"{MARKER_VALUE}\""));
    }
    let v = obj.get("v").and_then(|v| v.as_u64()).filter(|v| *v >= 1).ok_or("its \"v\" is not an integer of 1 or more")?;
    let owner = obj.get("owner").and_then(|o| o.as_object());
    let str_of = |k: &str| owner.and_then(|o| o.get(k)).and_then(|s| s.as_str()).map(str::to_string);
    let owner_binary = str_of("binary").filter(|b| !b.is_empty()).ok_or("its \"owner.binary\" is not a non-empty string")?;
    Ok(Some(Marker {
        path: path.to_path_buf(),
        v,
        owner_binary,
        owner_kind: str_of("kind"),
        owner_id: str_of("id").filter(|s| !s.is_empty()),
        by_version: obj.get("byVersion").and_then(|s| s.as_str()).map(str::to_string),
    }))
}

/// `a` is a later version than `b`, by their numeric `major.minor.patch`
/// (missing parts are 0; a part after `-` or `+` is ignored). Either one
/// unparseable: not newer (the guard needs a version it can read).
pub fn newer_than(a: &str, b: &str) -> bool {
    fn parse(s: &str) -> Option<[u64; 3]> {
        let core = s.trim().trim_start_matches('v').split(['-', '+']).next()?;
        let mut out = [0u64; 3];
        for (n, part) in core.split('.').enumerate() {
            *out.get_mut(n)? = part.parse().ok()?;
        }
        Some(out)
    }
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// What K5 writes (M4, version 1), for its writer (the 0.47 takeover and
/// home move, row I3: `home_move::HomeMarker::write_moved` calls
/// [`write_marker`]). The bridge never writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerRecord {
    /// The owner daemon's program, links resolved (M4 `owner.binary`).
    pub owner_binary: PathBuf,
    /// `macos-app`, `systemd-user`, `systemd-system`, `windows` or `manual`.
    pub owner_kind: String,
    /// Bundle id, unit or service name; empty for `manual`.
    pub owner_id: String,
    /// The old home that was renamed.
    pub moved_from: PathBuf,
    /// Unix seconds, UTC.
    pub moved_at: u64,
    /// The version writing it.
    pub by_version: String,
}

/// Write `<real_home>/takeover.json` (M2, M7): one JSON object of at most
/// 4096 bytes, mode 0600, through a temporary file in the same folder that
/// is flushed and renamed over the name, so a reader sees the whole old
/// file or the whole new one. A program path that is not UTF-8 writes no
/// marker (an error: older builds then simply start). For K5's writer:
/// called LAST, once its daemon has answered ready and the pending-update
/// record is cleared (M7), so a crash or a rollback before that finds no
/// marker and starts.
pub fn write_marker(real_home: &Path, rec: &MarkerRecord) -> std::io::Result<()> {
    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let result = std::fs::rename(&tmp, real_home.join(MARKER_FILE)).and_then(|_| sync_dir(real_home));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// K5's commit (the takeover's one writer): the marker written **exactly
/// once**. Its bytes are the commit's id (their SHA-256 keys the re-key and
/// the retires after the commit), so a second write, after a crash between
/// the marker and `done`, a resume or a daemon update, must never change
/// them. A marker already at the name (anything at it: fail closed) is
/// kept untouched: `Ok(false)`. Otherwise the whole file goes in with no
/// replace (a hard link of the flushed temporary file: it fails if a file
/// appeared meanwhile): `Ok(true)`.
pub fn write_marker_once(real_home: &Path, rec: &MarkerRecord) -> std::io::Result<bool> {
    let dest = real_home.join(MARKER_FILE);
    if std::fs::symlink_metadata(&dest).is_ok() {
        return Ok(false);
    }
    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let linked = std::fs::hard_link(&tmp, &dest);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => sync_dir(real_home).map(|_| true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

fn marker_body(rec: &MarkerRecord) -> std::io::Result<String> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("takeover marker: {what}"));
    let binary = rec.owner_binary.to_str().ok_or_else(|| bad("the owner's program path is not UTF-8"))?;
    if binary.is_empty() || !rec.owner_binary.is_absolute() {
        return Err(bad("the owner's program path must be absolute"));
    }
    let from = rec.moved_from.to_str().ok_or_else(|| bad("the old home's path is not UTF-8"))?;
    let body = serde_json::json!({
        "marker": MARKER_VALUE,
        "v": 1,
        "owner": { "binary": binary, "kind": rec.owner_kind, "id": rec.owner_id },
        "movedFrom": from,
        "movedAt": rec.moved_at,
        "byVersion": rec.by_version,
    })
    .to_string();
    if body.len() as u64 > MAX_BYTES {
        return Err(bad("more than 4096 bytes"));
    }
    Ok(body)
}

/// The body in a flushed 0600 temporary file beside the marker.
fn write_tmp(real_home: &Path, body: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let tmp = real_home.join(format!(".{MARKER_FILE}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

/// Remove the marker when K5 gives the home back (an undone move, M7):
/// after a rollback the data is under `~/.k2` again, and a marker left in
/// it would stop the very K2 the home was given back to. A missing marker
/// is fine.
pub fn remove_marker(real_home: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(real_home.join(MARKER_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(()) => sync_dir(real_home),
    }
}

/// Flush a folder's entries (a rename or unlink in it survives a power cut).
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
#[path = "takeover_marker_tests.rs"]
mod tests;
