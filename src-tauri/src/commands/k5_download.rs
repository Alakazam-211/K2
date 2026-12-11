//! The K5 download and its checks (handover v2, state 4a; and 5′'s
//! [Download K5], which runs the same checks and never arms).
//!
//! What runs, in order (PRD 4.2, 6.4; the lead builder's answers 11-30):
//! 1. The successor block from this app's own feed (`latest.json`),
//!    verified here with the update keys and offered on this target. The
//!    renderer never names a URL: everything comes from the signed block.
//! 2. An installed K5 (`/Applications` or `~/Applications`) that passes
//!    step 6's checks is used as it is, and nothing is downloaded.
//! 3. Free space (6b): the download and the app beside it.
//! 4. The download, then its minisign signature
//!    (`k2_release_keys::verify_successor_download`): nothing is opened or
//!    mounted before it passes.
//! 5. macOS: the disk image is mounted read-only and K5.app is copied with
//!    `ditto` to `/Applications` (or `~/Applications` when that folder isn't
//!    writable). The checks then run on that installed copy, and the arm
//!    names its absolute path: K2's daemon serves only a helper running
//!    from inside it (`peer::Identity::Receiver`).
//! 6. macOS checks on the installed copy: K5.app satisfies the Developer ID
//!    requirement for `dev.k5.app` (strict, nested code too), it is
//!    notarized (Gatekeeper's `spctl --assess` accepts it with "source=
//!    Notarized Developer ID": it reads the stapled ticket, or asks Apple,
//!    itself), and `Contents/Helpers/K5 Handover.app`
//!    satisfies the requirement for `dev.k5.app.handover` with a signed
//!    `CFBundleVersion` at or above the floor. The app's floor is
//!    `max(0.47.0, the block's minReceiver)`; the daemon's serve holds the
//!    helper to its own stored floor again, and that one is authoritative.
//!
//! Every tool run here is one macOS ships in the base system. Never one
//! of the Xcode shims in `/usr/bin` (`stapler`, `xcrun`, `git`, `make`,
//! `cc`, ...): on a Mac with only the Command Line Tools `stapler` fails
//! ("requires Xcode"), and on one with neither it opens the "install the
//! command line developer tools" dialog. A test holds the files to that.
//!
//! Cancel works until the copy starts. A copy whose checks fail is removed
//! again (only one this run put there). Nothing here reads a key, arms, or
//! talks to the daemon.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use k2_client::k5_bridge::version::{accept_min_receiver, MemFloor, Version};
#[cfg(any(target_os = "macos", test))] // receiver_version_ok's, which only the macOS path calls
use k2_client::k5_bridge::version::meets_floor;
use serde::Serialize;
use tauri::Emitter;

/// K5's app bundle id (the block names it too, and must agree).
pub const K5_APP_ID: &str = "dev.k5.app";
/// The progress event: `{downloaded, total}` (bytes; `total` 0 when the
/// server didn't say).
pub const PROGRESS_EVENT: &str = "k5-download-progress";
/// The largest download accepted.
const MAX_DOWNLOAD: u64 = 2 * 1024 * 1024 * 1024;

/// What the renderer gets when K5 is ready for the confirm view.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K5Ready {
    /// The checked K5: the app bundle on macOS (what the arm names), the
    /// downloaded file elsewhere.
    pub k5_app: String,
    /// K5 was installed already and passed the checks: nothing downloaded.
    pub already_installed: bool,
    /// K5's version from the block.
    pub version: String,
}

/// Why the download or a check stopped. `code` picks Design's words.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K5Fail {
    /// `airgap`, `not-offered`, `busy`, `cancelled`, `download-stopped`
    /// (6a), `no-space` (6b), `download-signature`, `install-failed`,
    /// `k5-name-taken`, `k5-signature`, `k5-not-notarized`,
    /// `receiver-missing`, `receiver-signature`, `receiver-too-old`.
    pub code: &'static str,
    /// For the log and support (never a secret).
    pub detail: String,
    /// `download-stopped`: how far it got.
    pub downloaded: Option<u64>,
    pub total: Option<u64>,
    /// `no-space`: what K5 needs free.
    pub need_bytes: Option<u64>,
}

impl K5Fail {
    pub fn new(code: &'static str, detail: impl Into<String>) -> K5Fail {
        K5Fail { code, detail: detail.into(), downloaded: None, total: None, need_bytes: None }
    }
}

#[derive(Debug, Clone, Serialize)]
struct Progress {
    downloaded: u64,
    total: u64,
}

static CANCEL: AtomicBool = AtomicBool::new(false);
static RUNNING: Mutex<bool> = Mutex::new(false);
/// The file the last download checked (Windows and Linux: what
/// [`k5_download_launch`] runs).
static CHECKED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The floor this app holds K5's helper to: `max(0.47.0, minReceiver)`.
pub fn app_floor(min_receiver: Option<&str>) -> Result<Version, String> {
    let mem = MemFloor::default();
    match min_receiver {
        Some(m) => accept_min_receiver(&mem, m),
        None => k2_client::k5_bridge::version::current_floor(&mem),
    }
}

/// The helper's signed version against the floor.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn receiver_version_ok(version: Option<&str>, floor: &Version) -> Result<(), K5Fail> {
    match version {
        Some(v) if meets_floor(v, floor) => Ok(()),
        Some(v) => Err(K5Fail::new("receiver-too-old", format!("the handover helper is {v}, below {floor}"))),
        None => Err(K5Fail::new("receiver-too-old", "the handover helper has no readable version")),
    }
}

/// Bytes K5 needs free: the download and the app copied beside it.
pub fn need_bytes(download: u64) -> u64 {
    download.saturating_mul(3)
}

/// `spctl --assess -vv --type execute` said it is notarized.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn spctl_says_notarized(output: &str) -> bool {
    output.lines().any(|l| l.trim() == "source=Notarized Developer ID")
}

/// The notarization part of step 6, from Gatekeeper's verdict alone:
/// `spctl --assess -vv --type execute` accepted the app (exit 0) and named
/// its source "Notarized Developer ID". Gatekeeper checks the stapled
/// ticket (or asks Apple) itself, so no `stapler` (an Xcode tool) runs.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn notarized_verdict(spctl_ok: bool, spctl_out: &str) -> Result<(), K5Fail> {
    if spctl_ok && spctl_says_notarized(spctl_out) {
        Ok(())
    } else {
        Err(K5Fail::new("k5-not-notarized", format!("spctl: {}", spctl_out.trim())))
    }
}

/// The block's product name as a bundle file name: letters, digits, space,
/// `.` and `-` only.
pub fn app_file_name(name: &str) -> Option<String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '.')
        && !name.contains("..");
    ok.then(|| format!("{name}.app"))
}

/// Where K5 goes: `/Applications` when it's writable, else
/// `~/Applications`.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn install_dir(applications_writable: bool, home: Option<&Path>) -> Option<PathBuf> {
    if applications_writable {
        return Some(PathBuf::from("/Applications"));
    }
    home.map(|h| h.join("Applications"))
}

fn emit(app: &tauri::AppHandle, downloaded: u64, total: u64) {
    let _ = app.emit(PROGRESS_EVENT, Progress { downloaded, total });
}

fn cancelled() -> Result<(), K5Fail> {
    if CANCEL.load(Ordering::SeqCst) {
        return Err(K5Fail::new("cancelled", "cancelled"));
    }
    Ok(())
}

/// The verified successor offered on this computer.
fn offered_successor() -> Result<(k2_release_keys::Successor, String), K5Fail> {
    if k2_client::airgap::enabled_for_client() {
        return Err(K5Fail::new("airgap", k2_client::airgap::TEACHING));
    }
    let body = crate::commands::updater::fetch_latest_manifest().map_err(|e| K5Fail::new("not-offered", e))?;
    let raw: serde_json::Value = serde_json::from_str(&body).map_err(|e| K5Fail::new("not-offered", e.to_string()))?;
    let s = match k2_release_keys::check_successor(&raw) {
        k2_release_keys::SuccessorCheck::Verified(s) => s,
        k2_release_keys::SuccessorCheck::Absent => return Err(K5Fail::new("not-offered", "the feed names no new app")),
        k2_release_keys::SuccessorCheck::Refused(why) => return Err(K5Fail::new("not-offered", why)),
    };
    if s.bundle_id != K5_APP_ID {
        return Err(K5Fail::new("not-offered", format!("the block names {}, not {K5_APP_ID}", s.bundle_id)));
    }
    let target = k2_release_keys::this_target();
    let offer = s.offer(&target, env!("CARGO_PKG_VERSION"), chrono::Utc::now().timestamp());
    if !offer.offered() {
        return Err(K5Fail::new("not-offered", offer.code()));
    }
    Ok((s, target))
}

fn http_client() -> Result<reqwest::blocking::Client, K5Fail> {
    reqwest::blocking::Client::builder()
        .user_agent("bridge-download")
        .connect_timeout(std::time::Duration::from_secs(20))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if attempt.url().scheme() != "https" {
                attempt.error("refusing a non-HTTPS redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| K5Fail::new("download-stopped", e.to_string()))
}

/// Free bytes on the volume holding `path` (its nearest existing parent).
#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let mut p = path.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out buffer; c is NUL-terminated.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    // Windows: no free-space check yet (std has no call for it); the
    // download stops with 6a's words when the disk fills.
    None
}

fn space_check(places: &[&Path], download: u64) -> Result<(), K5Fail> {
    let need = need_bytes(download);
    for p in places {
        if free_bytes(p).is_some_and(|free| free < need) {
            let mut f = K5Fail::new("no-space", format!("{} has less than {need} bytes free", p.display()));
            f.need_bytes = Some(need);
            return Err(f);
        }
    }
    Ok(())
}

/// A fresh private folder for the download.
fn staging_dir() -> Result<PathBuf, K5Fail> {
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("k5-download");
    std::fs::create_dir_all(&base).map_err(|e| K5Fail::new("install-failed", format!("{}: {e}", base.display())))?;
    #[cfg(unix)]
    {
        crate::commands::linux_pkg_update::make_private_dir(&base)
            .map_err(|e| K5Fail::new("install-failed", format!("{}: {e}", base.display())))
    }
    #[cfg(not(unix))]
    {
        let d = base.join(format!("run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
        Ok(d)
    }
}

/// Download `url` to `dest`, with progress, the size cap, cancel and the
/// free-space check once the size is known.
fn download(app: &tauri::AppHandle, url: &str, dest: &Path, space_places: &[&Path]) -> Result<u64, K5Fail> {
    use std::io::{Read, Write};
    let resp = http_client()?
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| K5Fail::new("download-stopped", e.to_string()))?;
    let total = resp.content_length().unwrap_or(0);
    if total > MAX_DOWNLOAD {
        return Err(K5Fail::new("download-stopped", format!("the download is larger than {MAX_DOWNLOAD} bytes")));
    }
    if total > 0 {
        space_check(space_places, total)?;
    }
    let mut out = std::fs::File::create(dest).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    let mut resp = resp;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    emit(app, 0, total);
    loop {
        if let Err(e) = cancelled() {
            return Err(e);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let mut f = K5Fail::new("download-stopped", e.to_string());
                f.downloaded = Some(got);
                f.total = Some(total);
                return Err(f);
            }
        };
        if let Err(e) = out.write_all(&buf[..n]) {
            let mut f = K5Fail::new("download-stopped", e.to_string());
            f.downloaded = Some(got);
            f.total = Some(total);
            return Err(f);
        }
        got += n as u64;
        if got > MAX_DOWNLOAD {
            return Err(K5Fail::new("download-stopped", format!("the download is larger than {MAX_DOWNLOAD} bytes")));
        }
        if last_emit.elapsed() >= std::time::Duration::from_millis(150) {
            emit(app, got, total);
            last_emit = std::time::Instant::now();
        }
    }
    out.sync_all().map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    if total > 0 && got != total {
        let mut f = K5Fail::new("download-stopped", format!("got {got} of {total} bytes"));
        f.downloaded = Some(got);
        f.total = Some(total);
        return Err(f);
    }
    emit(app, got, total.max(got));
    Ok(got)
}

/// The downloaded file's signature (the block's platform entry, the
/// update keys). Nothing opens the file before this passes.
fn verify_download(s: &k2_release_keys::Successor, target: &str, file: &Path) -> Result<(), K5Fail> {
    let bytes = std::fs::read(file).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    k2_release_keys::verify_successor_download(s, target, &bytes)
        .map(|_| ())
        .map_err(|e| K5Fail::new("download-signature", e))
}

// ── macOS: install the app and check it where it will run ───────────

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use k2_client::k5_bridge::mac::code::MacCode;
    use k2_client::k5_bridge::peer::{developer_id_requirement, CodeCheck, RECEIVER_BUNDLE, RECEIVER_ID};

    fn run(cmd: &str, args: &[&std::ffi::OsStr]) -> (bool, String) {
        match k2_client::bg_proc::command(cmd).args(args).stdin(std::process::Stdio::null()).output() {
            Ok(o) => {
                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&o.stderr));
                (o.status.success(), text)
            }
            Err(e) => (false, e.to_string()),
        }
    }

    /// A bundle's `CFBundleVersion` (read after its strict signature check
    /// passed, so the sealed Info.plist is the signed one).
    pub fn bundle_version(bundle: &Path) -> Option<String> {
        let plist = bundle.join("Contents").join("Info.plist");
        let (ok, out) =
            run("/usr/bin/plutil", &["-extract".as_ref(), "CFBundleVersion".as_ref(), "raw".as_ref(), "-o".as_ref(), "-".as_ref(), plist.as_os_str()]);
        let v = out.trim().to_string();
        (ok && !v.is_empty()).then_some(v)
    }

    pub fn bundle_id(bundle: &Path) -> Option<String> {
        let plist = bundle.join("Contents").join("Info.plist");
        let (ok, out) = run(
            "/usr/bin/plutil",
            &["-extract".as_ref(), "CFBundleIdentifier".as_ref(), "raw".as_ref(), "-o".as_ref(), "-".as_ref(), plist.as_os_str()],
        );
        let v = out.trim().to_string();
        (ok && !v.is_empty()).then_some(v)
    }

    /// Step 6 on an app where it runs.
    pub fn check_installed(app: &Path, floor: &Version) -> Result<(), K5Fail> {
        let req = developer_id_requirement(K5_APP_ID);
        match MacCode.satisfies(app, &req) {
            Ok(true) => {}
            Ok(false) => return Err(K5Fail::new("k5-signature", format!("{} isn't Developer ID code named {K5_APP_ID}", app.display()))),
            Err(e) => return Err(K5Fail::new("k5-signature", e)),
        }
        let (ok, out) = run("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), app.as_os_str()]);
        if !ok {
            return Err(K5Fail::new("k5-signature", format!("codesign --verify --deep --strict: {}", out.trim())));
        }
        // Notarized: Gatekeeper's own verdict (no Xcode tool; see the top).
        let (a_ok, a_out) = run("/usr/sbin/spctl", &["--assess".as_ref(), "-vv".as_ref(), "--type".as_ref(), "execute".as_ref(), app.as_os_str()]);
        notarized_verdict(a_ok, &a_out)?;
        let helper = app.join("Contents").join("Helpers").join(RECEIVER_BUNDLE);
        if !helper.join("Contents").join("Info.plist").is_file() {
            return Err(K5Fail::new("receiver-missing", format!("{} has no {RECEIVER_BUNDLE}", app.display())));
        }
        match MacCode.satisfies(&helper, &developer_id_requirement(RECEIVER_ID)) {
            Ok(true) => {}
            Ok(false) => return Err(K5Fail::new("receiver-signature", format!("{RECEIVER_BUNDLE} isn't Developer ID code named {RECEIVER_ID}"))),
            Err(e) => return Err(K5Fail::new("receiver-signature", e)),
        }
        receiver_version_ok(bundle_version(&helper).as_deref(), floor)
    }

    /// K5.app already in /Applications or ~/Applications, if any.
    pub fn installed(file_name: &str) -> Vec<PathBuf> {
        let mut places = vec![PathBuf::from("/Applications").join(file_name)];
        if let Some(h) = k2_client::k5_bridge::real_home::real_user_home() {
            places.push(h.join("Applications").join(file_name));
        }
        places.into_iter().filter(|p| p.join("Contents").join("Info.plist").is_file()).collect()
    }

    fn applications_writable() -> bool {
        let c = std::ffi::CString::new("/Applications").expect("no NUL");
        // SAFETY: a NUL-terminated path.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    /// Mount `dmg` read-only, copy its app to the install folder, unmount.
    /// Returns the installed path.
    pub fn install(dmg: &Path, staging: &Path, file_name: &str) -> Result<PathBuf, K5Fail> {
        let home = k2_client::k5_bridge::real_home::real_user_home();
        let dir = install_dir(applications_writable(), home.as_deref())
            .ok_or_else(|| K5Fail::new("install-failed", "no folder to install the new app into"))?;
        std::fs::create_dir_all(&dir).map_err(|e| K5Fail::new("install-failed", format!("{}: {e}", dir.display())))?;
        let dest = dir.join(file_name);
        if dest.exists() {
            // Only ever replace K5 itself.
            if bundle_id(&dest).as_deref() != Some(K5_APP_ID) {
                return Err(K5Fail::new("k5-name-taken", format!("{} is another app", dest.display())));
            }
        }
        let mnt = staging.join("mnt");
        std::fs::create_dir(&mnt).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
        let (ok, out) = run(
            "/usr/bin/hdiutil",
            &["attach".as_ref(), "-nobrowse".as_ref(), "-readonly".as_ref(), "-noautoopen".as_ref(), "-mountpoint".as_ref(), mnt.as_os_str(), dmg.as_os_str()],
        );
        if !ok {
            return Err(K5Fail::new("install-failed", format!("hdiutil attach: {}", out.trim())));
        }
        let copied = (|| {
            let src = mnt.join(file_name);
            if bundle_id(&src).as_deref() != Some(K5_APP_ID) {
                return Err(K5Fail::new("install-failed", format!("the disk image has no {file_name} named {K5_APP_ID}")));
            }
            if dest.exists() {
                std::fs::remove_dir_all(&dest).map_err(|e| K5Fail::new("install-failed", format!("{}: {e}", dest.display())))?;
            }
            let (ok, out) = run("/usr/bin/ditto", &[src.as_os_str(), dest.as_os_str()]);
            if !ok {
                let _ = std::fs::remove_dir_all(&dest);
                return Err(K5Fail::new("install-failed", format!("ditto: {}", out.trim())));
            }
            Ok(dest.clone())
        })();
        let _ = run("/usr/bin/hdiutil", &["detach".as_ref(), "-quiet".as_ref(), mnt.as_os_str()]);
        copied
    }
}

/// Run 4a: the download and its checks, or an installed K5's checks.
fn run(app: &tauri::AppHandle) -> Result<K5Ready, K5Fail> {
    let (s, target) = offered_successor()?;
    let floor = app_floor(s.min_receiver.as_deref()).map_err(|e| K5Fail::new("not-offered", e))?;
    let file_name = app_file_name(&s.name).ok_or_else(|| K5Fail::new("not-offered", format!("{:?} isn't an app name", s.name)))?;
    let url = s
        .platforms
        .get(&target)
        .map(|p| p.url.clone())
        .ok_or_else(|| K5Fail::new("not-offered", format!("no download for {target}")))?;

    #[cfg(target_os = "macos")]
    {
        // An installed K5 that passes the checks: no download.
        for app_path in mac::installed(&file_name) {
            if mac::check_installed(&app_path, &floor).is_ok() {
                return Ok(K5Ready { k5_app: app_path.display().to_string(), already_installed: true, version: s.version.clone() });
            }
        }
    }
    cancelled()?;
    let staging = staging_dir()?;
    let result = (|| {
        let file = staging.join(k2_release_keys::url_asset_name(&url).unwrap_or("successor.download"));
        let apps = PathBuf::from("/Applications");
        download(app, &url, &file, &[staging.as_path(), apps.as_path()])?;
        cancelled()?;
        verify_download(&s, &target, &file)?;
        cancelled()?;
        #[cfg(target_os = "macos")]
        {
            let installed = mac::install(&file, &staging, &file_name)?;
            if let Err(e) = mac::check_installed(&installed, &floor) {
                let _ = std::fs::remove_dir_all(&installed);
                return Err(e);
            }
            Ok(K5Ready { k5_app: installed.display().to_string(), already_installed: false, version: s.version.clone() })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = &floor;
            let kept = keep_download(&file, &file_name)?;
            *CHECKED.lock().unwrap_or_else(|p| p.into_inner()) = Some(kept.clone());
            Ok(K5Ready { k5_app: kept.display().to_string(), already_installed: false, version: s.version.clone() })
        }
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Windows and Linux: keep the checked file where it can be run (the
/// AppImage in ~/Applications, executable; the Windows setup beside the
/// cache).
#[cfg(not(target_os = "macos"))]
fn keep_download(file: &Path, file_name: &str) -> Result<PathBuf, K5Fail> {
    let _ = file_name;
    let name = file.file_name().ok_or_else(|| K5Fail::new("install-failed", "no file name"))?;
    let dir = if cfg!(windows) {
        dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("k5-download")
    } else {
        k2_client::k5_bridge::real_home::real_user_home()
            .map(|h| h.join("Applications"))
            .ok_or_else(|| K5Fail::new("install-failed", "no home folder"))?
    };
    std::fs::create_dir_all(&dir).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    let dest = dir.join(name);
    std::fs::copy(file, &dest).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).map_err(|e| K5Fail::new("install-failed", e.to_string()))?;
    }
    Ok(dest)
}

/// 4a: download K5 (or use an installed one) and check it. Progress on
/// [`PROGRESS_EVENT`]. Never arms.
#[tauri::command]
pub async fn k5_download_start(app: tauri::AppHandle) -> Result<K5Ready, K5Fail> {
    {
        let mut running = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        if *running {
            return Err(K5Fail::new("busy", "a download is already running"));
        }
        *running = true;
    }
    CANCEL.store(false, Ordering::SeqCst);
    let out = tokio::task::spawn_blocking(move || run(&app))
        .await
        .unwrap_or_else(|e| Err(K5Fail::new("install-failed", e.to_string())));
    *RUNNING.lock().unwrap_or_else(|p| p.into_inner()) = false;
    out
}

/// Cancel in 4a (the download stops at its next read; a copy already
/// started finishes, and its checks still run).
#[tauri::command]
pub fn k5_download_cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Windows and Linux: run the file the last download checked (the K5
/// installer or AppImage). macOS opens K5 with `k5_bridge_open_k5`.
#[tauri::command]
pub fn k5_download_launch() -> Result<(), String> {
    let path = CHECKED.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or("nothing has been downloaded and checked")?;
    k2_client::bg_proc::command(&path).spawn().map(|_| ()).map_err(|e| format!("couldn't start {} ({e})", path.display()))
}

/// deb, rpm and Arch: the command that installs K5 from its package, or
/// null on any other install (the sheet then offers the download). The
/// package comes from the block's `<target>-<kind>` entry (`linux-x86_64-deb`,
/// `-rpm`, `-arch`), verified like every entry.
#[tauri::command]
pub async fn k5_package_command() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "linux")]
        {
            let Ok(kind) = crate::commands::linux_pkg_update::this_install() else { return Ok(None) };
            let raw: serde_json::Value = serde_json::from_str(&crate::commands::updater::fetch_latest_manifest()?).map_err(|e| e.to_string())?;
            let s = match k2_release_keys::check_successor(&raw) {
                k2_release_keys::SuccessorCheck::Verified(s) => s,
                _ => return Ok(None),
            };
            let key = format!("{}-{}", k2_release_keys::this_target(), package_suffix(kind));
            Ok(s.platforms.get(&key).map(|p| package_command(kind, &p.url)))
        }
        #[cfg(not(target_os = "linux"))]
        Ok(None)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "linux")]
fn package_suffix(kind: crate::commands::linux_pkg_update::PackageKind) -> &'static str {
    use crate::commands::linux_pkg_update::PackageKind;
    match kind {
        PackageKind::Deb => "deb",
        PackageKind::Rpm => "rpm",
        PackageKind::Arch => "arch",
    }
}

/// The command to paste: fetch the package, then install it with the
/// system's tool (the URL is from the signed block, quoted).
#[cfg(target_os = "linux")]
pub fn package_command(kind: crate::commands::linux_pkg_update::PackageKind, url: &str) -> String {
    use crate::commands::linux_pkg_update::PackageKind;
    let file = k2_release_keys::url_asset_name(url).unwrap_or("k5-package");
    let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let install = match kind {
        PackageKind::Deb => format!("sudo apt-get install -y ./{}", q(file)),
        PackageKind::Rpm => format!("sudo dnf install -y ./{}", q(file)),
        PackageKind::Arch => format!("sudo pacman -U --noconfirm ./{}", q(file)),
    };
    format!("curl -fLO {} && {install}", q(url))
}

/// State 5's muted line: this K2 runs from the Trash (K5 moved it there),
/// so "K5 has moved K2 to the Trash." is true; otherwise the multi-user
/// guard kept it.
#[tauri::command]
pub fn k5_bridge_k2_in_trash() -> bool {
    std::env::current_exe().is_ok_and(|p| p.components().any(|c| c.as_os_str() == ".Trash"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_floor_is_the_built_in_one_or_a_higher_min_receiver() {
        let v = |s: &str| Version::parse(s).expect("version");
        assert_eq!(app_floor(None).expect("floor"), v("0.47.0"));
        assert_eq!(app_floor(Some("0.46.99")).expect("floor"), v("0.47.0"), "never below the built-in floor");
        assert_eq!(app_floor(Some("0.47.2")).expect("floor"), v("0.47.2"));
        assert_eq!(app_floor(Some("not a version")).expect("floor"), v("0.47.0"));
    }

    #[test]
    fn the_helper_version_is_held_to_the_floor() {
        let floor = app_floor(Some("0.47.2")).expect("floor");
        assert!(receiver_version_ok(Some("0.47.2"), &floor).is_ok());
        assert!(receiver_version_ok(Some("0.47.10"), &floor).is_ok());
        for low in ["0.47.1", "0.47.2-rc.1", "0.46.99", "soon"] {
            assert_eq!(receiver_version_ok(Some(low), &floor).expect_err(low).code, "receiver-too-old", "{low}");
        }
        assert_eq!(receiver_version_ok(None, &floor).expect_err("none").code, "receiver-too-old");
        let built_in = app_floor(None).expect("floor");
        assert!(receiver_version_ok(Some("0.47.0-rc.3"), &built_in).is_err(), "an RC sorts below its release");
    }

    #[test]
    fn notarization_needs_spctl_s_notarized_source() {
        assert!(spctl_says_notarized("/Applications/K5.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: …"));
        assert!(!spctl_says_notarized("/Applications/K5.app: accepted\nsource=Developer ID\n"));
        assert!(!spctl_says_notarized("rejected"));
        assert!(!spctl_says_notarized("/tmp/source=Notarized Developer ID.app: rejected\nsource=Unnotarized Developer ID\n"));
    }

    /// What spctl prints for the real, notarized K5 on a Mac with only the
    /// Command Line Tools (where `stapler validate` fails: "requires Xcode").
    const SPCTL_NOTARIZED: &str =
        "/Applications/K5.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: Example (TEAMID1234)\n";

    #[test]
    fn spctl_s_notarized_verdict_alone_passes_with_no_stapler() {
        assert_eq!(notarized_verdict(true, SPCTL_NOTARIZED), Ok(()));
    }

    #[test]
    fn k5_download_is_not_notarized_unless_spctl_accepts_it_as_notarized() {
        for (ok, out) in [
            (true, "/Applications/K5.app: accepted\nsource=Developer ID\norigin=Developer ID Application: Example (TEAMID1234)\n"),
            (false, "/Applications/K5.app: rejected\nsource=Unnotarized Developer ID\norigin=Developer ID Application: Example (TEAMID1234)\n"),
            (false, "/Applications/K5.app: rejected (the code is valid but does not seem to be an app)\nsource=Notarized Developer ID\n"),
            (false, SPCTL_NOTARIZED),
            (true, ""),
            (false, "couldn't run spctl"),
        ] {
            let f = notarized_verdict(ok, out).expect_err(out);
            assert_eq!(f.code, "k5-not-notarized", "{out}");
            assert!(f.detail.starts_with("spctl: "), "{}", f.detail);
        }
    }

    /// The tools these files run on a person's Mac are ones macOS ships in
    /// its base system; the Xcode shims in /usr/bin (stapler, xcrun, git,
    /// make, cc, ...) fail without Xcode or open Apple's install dialog.
    /// Code only: comments, and these tests, are not held to it.
    #[test]
    fn k5_download_and_the_switch_never_run_an_xcode_shim() {
        const SAFE: [&str; 9] = ["hdiutil", "ditto", "plutil", "codesign", "spctl", "security", "launchctl", "osascript", "open"];
        const SHIMS: [&str; 4] = ["stapler", "xcrun", "xcode-select", "xcodebuild"];
        for (name, src) in [
            ("k5_download.rs", include_str!("k5_download.rs")),
            ("k5_bridge.rs", include_str!("k5_bridge.rs")),
            ("k5_takeover.rs", include_str!("k5_takeover.rs")),
            ("k5_receive.rs", include_str!("k5_receive.rs")),
        ] {
            let code_part = src.split("#[cfg(test)]\nmod tests {").next().expect("the file");
            let code: Vec<&str> = code_part
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .map(|l| l.split(" // ").next().expect("a line"))
                .collect();
            let mut tools = 0;
            for line in &code {
                for shim in SHIMS {
                    assert!(!line.contains(shim), "{name} runs {shim}: {line}");
                }
                for dir in ["\"/usr/bin/", "\"/usr/sbin/", "\"/bin/", "\"/sbin/"] {
                    for (i, _) in line.match_indices(dir) {
                        let rest = &line[i + dir.len()..];
                        let tool = &rest[..rest.find('"').expect("a closed string")];
                        assert!(SAFE.contains(&tool), "{name} runs {dir}{tool}, not a base-system tool on the safe list: {line}");
                        tools += 1;
                    }
                }
            }
            if name == "k5_download.rs" {
                // spctl, codesign, plutil, hdiutil, ditto: a scan that finds
                // none is reading the wrong thing.
                assert!(tools >= 5, "{name}: only {tools} tool paths found");
            }
        }
    }

    #[test]
    fn the_app_name_comes_from_the_block_and_stays_a_file_name() {
        assert_eq!(app_file_name("K5").as_deref(), Some("K5.app"));
        for bad in ["", "../K5", "K5/x", "K5\n", "a..b"] {
            assert!(app_file_name(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn k5_goes_to_applications_or_the_home_applications_folder() {
        assert_eq!(install_dir(true, Some(Path::new("/Users/p"))), Some(PathBuf::from("/Applications")));
        assert_eq!(install_dir(false, Some(Path::new("/Users/p"))), Some(PathBuf::from("/Users/p/Applications")));
        assert_eq!(install_dir(false, None), None);
    }

    #[test]
    fn space_is_the_download_and_the_app_beside_it() {
        assert_eq!(need_bytes(100), 300);
        assert_eq!(need_bytes(u64::MAX), u64::MAX);
        let root = std::env::temp_dir();
        assert!(space_check(&[root.as_path()], 1).is_ok());
        if free_bytes(&root).is_some() {
            let f = space_check(&[root.as_path()], u64::MAX / 4).expect_err("not that much space");
            assert_eq!(f.code, "no-space");
            assert_eq!(f.need_bytes, Some(need_bytes(u64::MAX / 4)));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_package_command_quotes_the_signed_url_and_uses_the_system_tool() {
        use crate::commands::linux_pkg_update::PackageKind;
        let url = "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/k5_0.47.0_amd64.deb";
        assert_eq!(
            package_command(PackageKind::Deb, url),
            format!("curl -fLO '{url}' && sudo apt-get install -y ./'k5_0.47.0_amd64.deb'")
        );
        assert!(package_command(PackageKind::Arch, url).contains("sudo pacman -U --noconfirm ./"));
    }
}
