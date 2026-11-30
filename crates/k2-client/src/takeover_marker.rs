//! "This computer runs K5 now": the bridge's reader of K5's takeover
//! marker (K5 plan, Amendment 3 M1-M9, with the design note's Amendment 4
//! rulings 3 and 4: the marker is read in the home's real folder, and a
//! home moved by a newer version is refused).
//!
//! One question, asked before anything touches the home (the daemon, the
//! app, and the CLI before it starts a daemon): does another program own
//! this home now? If so the caller starts nothing: the daemon logs one
//! line, takes itself out of its supervisor and exits
//! [`EXIT_K5_OWNS_HOME`]; the app says so and quits.
//!
//! The marker is K5's `takeover.json` at the top of the home's real folder
//! (`~/.k5/takeover.json` after the move; the folder `~/.k2` resolves to,
//! whatever its name, when `~/.k2` is a link). Its format is fixed (M3-M5):
//! one JSON object of at most 4096 bytes; the decision reads `marker`
//! (`"k5-home-takeover"`), `v` (an integer of 1 or more) and `owner.binary`
//! (the owner daemon's program path), and the downgrade guard reads
//! `byVersion`. Unknown keys are ignored; a later `v` is read the same way.
//!
//! The reader fails OPEN: anything missing, unreadable or malformed counts
//! as no marker, and the caller starts as always (a wrong stop leaves a
//! server down with nobody at the keyboard; `daemon.lock` still keeps two
//! daemons off one home). It never writes, moves or removes the marker,
//! the link or either folder.
//!
//! Without a K5 home on the machine (no `~/.k5`, `~/.k2` a real folder or
//! missing) this reads one name that is not there and answers
//! [`HomeOwner::Start`] with nothing to log: every boot is as before.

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
pub const EXIT_K5_OWNS_HOME: i32 = 77;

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

/// Why a counted marker stops this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// `owner.binary` is not this program: another install owns the home.
    AnotherProgram,
    /// This program owns it, but the marker was written by a newer version
    /// than this one (a downgrade onto a moved home).
    NewerVersion,
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeOwner {
    /// Start as always. `note` is the one line to log when something
    /// K5-shaped was there but did not count (a link to `.k5` without a
    /// marker, a malformed file); `None` when there was nothing to say.
    Start { note: Option<String> },
    /// K5 owns this home: start nothing.
    K5 { marker: Marker, reason: StopReason },
}

impl HomeOwner {
    /// Whether the caller must stop.
    pub fn stops(&self) -> bool {
        matches!(self, HomeOwner::K5 { .. })
    }

    /// The one log line for this answer, if any.
    pub fn log_line(&self) -> Option<String> {
        match self {
            HomeOwner::Start { note } => note.as_ref().map(|n| format!("[k5-marker] starting: {n}")),
            HomeOwner::K5 { marker, reason } => Some(format!(
                "[k5-marker] this computer runs K5 now ({}; owner {}{}, written by {}): starting nothing",
                match reason {
                    StopReason::AnotherProgram => "the home is owned by another program",
                    StopReason::NewerVersion => "the home was moved by a newer version",
                },
                marker.owner_binary,
                marker.owner_id.as_deref().map(|id| format!(" ({id})")).unwrap_or_default(),
                marker.by_version.as_deref().unwrap_or("an unknown version"),
            )),
        }
    }
}

/// The brand that WRITES the marker. Its own builds never stop on it: K5
/// owning its home is K5's business (the 0.47 takeover keeps `owner.binary`
/// true, M7), so this reader is the bridge's, for every other brand.
pub const MARKER_WRITER_BRAND: &str = "k5";

/// The check for this process: the home override when set, else the user
/// home; this program's own path; `own_version` is the caller's version
/// (the daemon's or the app's `CARGO_PKG_VERSION`). A build of
/// [`MARKER_WRITER_BRAND`] always starts.
pub fn check_this_process(own_version: &str) -> HomeOwner {
    if crate::brand::BRAND_ID == MARKER_WRITER_BRAND {
        return HomeOwner::Start { note: None };
    }
    let over = crate::paths::home_override();
    let user = crate::paths::home_dir();
    let exe = std::env::current_exe().ok();
    check(user.as_deref(), over.as_deref(), exe.as_deref(), own_version)
}

/// The rule (M6, with the marker in the real folder), over explicit inputs.
/// `own_exe` `None` (this program's path is unknown) compares as "another
/// program": a marker that counts then stops.
pub fn check(user_home: Option<&Path>, home_override: Option<&Path>, own_exe: Option<&Path>, own_version: &str) -> HomeOwner {
    let Some(folder) = marker_folder(user_home, home_override) else {
        return HomeOwner::Start { note: None };
    };
    let (dir, k5_shaped) = folder;
    let path = dir.join(MARKER_FILE);
    let marker = match read_marker(&path) {
        Ok(Some(m)) => m,
        Ok(None) => {
            return HomeOwner::Start {
                note: k5_shaped.then(|| format!("the home is K5's folder {} but has no {MARKER_FILE}", dir.display())),
            }
        }
        Err(why) => return HomeOwner::Start { note: Some(format!("{} is not a K5 marker: {why}", path.display())) },
    };
    let same = own_exe.is_some_and(|exe| same_program(exe, Path::new(&marker.owner_binary)));
    if !same {
        return HomeOwner::K5 { marker, reason: StopReason::AnotherProgram };
    }
    if marker.by_version.as_deref().is_some_and(|v| newer_than(v, own_version)) {
        return HomeOwner::K5 { marker, reason: StopReason::NewerVersion };
    }
    HomeOwner::Start { note: Some(format!("{} names this program as the owner (a restart of the owner)", path.display())) }
}

/// The folder to read the marker in, and whether it is K5-shaped (a link,
/// or K5's own name), so a missing marker there is worth a log line:
/// - the override: its real folder, when it is one;
/// - `~/.k2` a link: the folder it resolves to (any name: the marker lives
///   in the real folder, Amendment 4.3); a link to nothing: none;
/// - `~/.k2` a real folder: itself (K5 never marks it, so normally none);
/// - no `~/.k2` and `~/.k5` a folder: `~/.k5`'s real folder;
/// - otherwise none.
fn marker_folder(user_home: Option<&Path>, home_override: Option<&Path>) -> Option<(PathBuf, bool)> {
    if let Some(over) = home_override {
        let real = std::fs::canonicalize(over).ok().filter(|p| p.is_dir())?;
        let k5 = real.file_name().is_some_and(|n| n == crate::paths::K5_HOME_DIR_NAME);
        return Some((real, k5));
    }
    let home = user_home?;
    let k2 = crate::paths::k2_home_in(home);
    match std::fs::symlink_metadata(&k2) {
        Ok(meta) if meta.file_type().is_symlink() => {
            let real = std::fs::canonicalize(&k2).ok().filter(|p| p.is_dir())?;
            Some((real, true))
        }
        Ok(meta) if meta.is_dir() => Some((k2, false)),
        Ok(_) => None,
        Err(_) => {
            let k5 = crate::paths::k5_home_in(home);
            let real = std::fs::canonicalize(&k5).ok().filter(|p| p.is_dir())?;
            Some((real, true))
        }
    }
}

/// The marker at `path` (for the switch's retire modes, which read it in
/// the real `~/.k5`): `Ok(None)` no file, `Err(why)` a file that is not a
/// marker.
pub fn read_marker_at(path: &Path) -> Result<Option<Marker>, String> {
    read_marker(path)
}

/// `Ok(None)`: no file. `Err(why)`: a file that is not a marker.
fn read_marker(path: &Path) -> Result<Option<Marker>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("unreadable ({e})")),
    };
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err(format!("{} bytes, more than {MAX_BYTES}", meta.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("unreadable ({e})"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("{} bytes, more than {MAX_BYTES}", bytes.len()));
    }
    parse_marker(path, &bytes)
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

/// Both paths with links resolved (as written when one does not resolve).
fn same_program(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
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
    use std::io::Write;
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
    let tmp = real_home.join(format!(".{MARKER_FILE}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, real_home.join(MARKER_FILE))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Remove the marker when K5 gives the home back (an undone move, M7):
/// after a rollback the data is under `~/.k2` again, and a marker left in
/// it would stop the very K2 the home was given back to. A missing marker
/// is fine.
pub fn remove_marker(real_home: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(real_home.join(MARKER_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
#[path = "takeover_marker_tests.rs"]
mod tests;
