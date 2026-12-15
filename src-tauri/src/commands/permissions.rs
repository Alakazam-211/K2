//! macOS permission status + request commands.
//!
//! Backs the Settings → Permissions page. Five permissions surface
//! to the user:
//!
//! | Permission | Why K2 needs it | Detection |
//! |---|---|---|
//! | Microphone | Apple Dictation (and any future voice features) | `AVCaptureDevice.authorizationStatus(for:.audio)` |
//! | Full Disk Access | Workspace folders outside `~/Documents` (TCC-protected) | Open two files only Full Disk Access unlocks (see [`disk_access_from_probes`]) |
//! | Accessibility | Programmatic keystroke replay, automation tools | `AXIsProcessTrusted()` |
//! | Apple Events / Automation | AppleScript-driven app integration | (no programmatic check; user opens System Settings) |
//! | Local Network | Mobile companion device discovery on LAN | (no programmatic check; user opens System Settings) |
//!
//! Request actions either prompt directly (microphone via
//! `AVCaptureDevice.requestAccess`) or open the relevant System
//! Settings privacy pane via `x-apple.systempreferences:` URL scheme.

use serde::Serialize;

/// How much of the disk macOS opens to the app, as the Permissions page
/// reads it (`'all' | 'some' | 'none' | 'unknown'`).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskAccess {
    /// Full Disk Access is on: a probe file opened.
    #[serde(rename = "all")]
    All,
    /// Only the folders picked under Files & Folders. Nothing sends this
    /// yet: macOS has no quiet way to tell which folders were picked.
    #[allow(dead_code)]
    #[serde(rename = "some")]
    SomeFolders,
    /// No access at all. Nothing sends this yet: a refused probe doesn't
    /// prove it, because a person may have allowed single folders (Files &
    /// Folders, or the per-folder question) without Full Disk Access, on
    /// every macOS version that has them (14, 15, 26 and 27).
    #[allow(dead_code)]
    #[serde(rename = "none")]
    NoAccess,
    /// The check couldn't tell; System Settings shows what the app can open.
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    /// Full Disk Access, from opening files only it unlocks; see
    /// [`disk_access_from_probes`].
    pub full_disk_access: DiskAccess,
    /// `true` when the app is in System Settings → Privacy & Security
    /// → Accessibility and toggled on.
    pub accessibility: bool,
    /// `true` when AVFoundation reports `.authorized` for audio.
    pub microphone: bool,
}

/// What opening one probe file gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum ProbeRead {
    /// The open worked.
    Readable,
    /// macOS refused it (EPERM or EACCES).
    Refused,
    /// The file isn't there.
    Missing,
    /// Any other error.
    Failed,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn probe_read_from(result: &std::io::Result<std::fs::File>) -> ProbeRead {
    match result {
        Ok(_) => ProbeRead::Readable,
        Err(e) => match e.kind() {
            std::io::ErrorKind::PermissionDenied => ProbeRead::Refused,
            std::io::ErrorKind::NotFound => ProbeRead::Missing,
            _ => ProbeRead::Failed,
        },
    }
}

/// Files whose open is gated by Full Disk Access and that never bring up a
/// question on screen. Never anything in Documents, Desktop, Downloads or
/// iCloud Drive: those ask the person.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn disk_probe_paths(home: &std::path::Path) -> [std::path::PathBuf; 2] {
    [
        home.join("Library/Safari/Bookmarks.plist"),
        home.join("Library/Application Support/com.apple.TCC/TCC.db"),
    ]
}

/// The Full Disk Access answer from the probes, on every macOS version:
///
/// | Probes | Answer |
/// |---|---|
/// | any one readable | `all` |
/// | otherwise (refused, missing, failed, or no probes) | `unknown` |
///
/// A refused read is `unknown`, not `none`: a person may have allowed
/// single folders without Full Disk Access, and that can't be seen quietly.
/// `some` and `none` aren't sent for now.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn disk_access_from_probes(probes: &[ProbeRead]) -> DiskAccess {
    if probes.contains(&ProbeRead::Readable) {
        DiskAccess::All
    } else {
        DiskAccess::Unknown
    }
}

#[cfg(target_os = "macos")]
fn check_full_disk_access() -> DiskAccess {
    let Some(home) = std::env::var_os("HOME") else {
        return disk_access_from_probes(&[]);
    };
    let probes = disk_probe_paths(std::path::Path::new(&home)).map(|p| {
        // Open for read and drop: no bytes are read, the open is the check.
        let opened = std::fs::File::open(p);
        probe_read_from(&opened)
    });
    disk_access_from_probes(&probes)
}

#[cfg(target_os = "macos")]
fn check_accessibility() -> bool {
    // ApplicationServices.framework's AXIsProcessTrusted() returns
    // YES iff the running process is in System Settings →
    // Accessibility and the toggle is on. Linked at app bundle level
    // through Tauri/wry's existing framework wiring.
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

// TODO(objc2): migrate off the frozen `cocoa`/`objc` crates. NOT a
// mechanical rename: AVCaptureDevice has no objc2 binding in this
// dependency tree (objc2-av-foundation is absent from Cargo.lock), so the
// cocoa-NSString + raw msg_send! form stays until that crate is adopted.
#[allow(deprecated)]
#[cfg(target_os = "macos")]
fn check_microphone() -> bool {
    // AVCaptureDevice.authorizationStatus(for: .audio) returns one of
    // .notDetermined (0), .restricted (1), .denied (2), .authorized (3).
    // We treat only `.authorized` as granted — the user has
    // explicitly approved mic access.
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let cls = match Class::get("AVCaptureDevice") {
            Some(c) => c,
            None => return false, // AVFoundation missing — extremely unlikely on macOS
        };
        // AVMediaTypeAudio is an NSString* extern. We can pass a
        // Cocoa NSString of "soun" (the FourCC behind it) — but
        // safer to use the actual symbol via a helper. The crate
        // doesn't expose it, so build the NSString from the literal
        // value AVMediaTypeAudio resolves to: `"soun"`.
        use cocoa::base::nil;
        use cocoa::foundation::NSString;
        let media_type: cocoa::base::id =
            NSString::alloc(nil).init_str("soun");
        let status: i64 =
            msg_send![cls, authorizationStatusForMediaType: media_type];
        // 3 == AVAuthorizationStatusAuthorized
        status == 3
    }
}

#[cfg(not(target_os = "macos"))]
fn check_full_disk_access() -> DiskAccess { DiskAccess::All } // No TCC outside macOS — treat as granted.
#[cfg(not(target_os = "macos"))]
fn check_accessibility() -> bool { true }
#[cfg(not(target_os = "macos"))]
fn check_microphone() -> bool { true }

/// Open the OS's microphone privacy page (§4.6, vs-live V37). `false`: this OS
/// has none (Linux has no permission to grant).
#[tauri::command]
pub fn permissions_open_microphone_settings() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        open_settings_pane("com.apple.preference.security?Privacy_Microphone")?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        k2_client::bg_proc::command("explorer")
            .arg("ms-settings:privacy-microphone")
            .spawn()
            .map(|_| true)
            .map_err(|e| format!("failed to open Settings: {e}"))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Ok(false)
    }
}

/// Open the OS's camera privacy page (video in voice rooms, behind
/// `videoRoomsPreview`). `false`: this OS has none (Linux has no permission
/// to grant).
#[tauri::command]
pub fn permissions_open_camera_settings() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        open_settings_pane("com.apple.preference.security?Privacy_Camera")?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        k2_client::bg_proc::command("explorer")
            .arg("ms-settings:privacy-webcam")
            .spawn()
            .map(|_| true)
            .map_err(|e| format!("failed to open Settings: {e}"))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Ok(false)
    }
}

/// Open the OS's screen recording privacy page (screen sharing in voice
/// rooms). Only macOS has one: Windows has no such permission, and Linux asks
/// per share through its portal. `false` there.
#[tauri::command]
pub fn permissions_open_screen_settings() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        open_settings_pane("com.apple.preference.security?Privacy_ScreenCapture")?;
        Ok(true)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(false)
    }
}

#[tauri::command]
pub fn permissions_get_status() -> PermissionStatus {
    PermissionStatus {
        full_disk_access: check_full_disk_access(),
        accessibility: check_accessibility(),
        microphone: check_microphone(),
    }
}

/// Open a System Settings privacy pane via the `x-apple.systempreferences:`
/// URL scheme. macOS routes the URL to System Settings and pre-selects
/// the requested category.
#[cfg(target_os = "macos")]
fn open_settings_pane(scheme_path: &str) -> Result<(), String> {
    k2_client::bg_proc::command("open")
        .arg(format!("x-apple.systempreferences:{}", scheme_path))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to open System Settings: {e}"))
}

#[cfg(not(target_os = "macos"))]
fn open_settings_pane(_scheme_path: &str) -> Result<(), String> {
    Err("System Settings deep links are macOS-only".into())
}

/// On macOS 27.3 this lands on Privacy & Security scrolled to the Full Disk
/// Access row (not that row's own page); the
/// `com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles` form does
/// the same.
#[tauri::command]
pub fn permissions_request_full_disk_access() -> Result<(), String> {
    open_settings_pane("com.apple.preference.security?Privacy_AllFiles")
}

#[tauri::command]
pub fn permissions_request_accessibility() -> Result<(), String> {
    open_settings_pane("com.apple.preference.security?Privacy_Accessibility")
}

#[tauri::command]
pub fn permissions_request_apple_events() -> Result<(), String> {
    open_settings_pane(
        "com.apple.settings.PrivacySecurity.extension?Privacy_Automation",
    )
}

#[tauri::command]
pub fn permissions_request_local_network() -> Result<(), String> {
    open_settings_pane(
        "com.apple.settings.PrivacySecurity.extension?Privacy_LocalNetwork",
    )
}

/// Microphone is special — AVFoundation has a programmatic prompt
/// (`AVCaptureDevice.requestAccess(for:.audio)`) we can fire directly
/// the FIRST time. After the user has answered (granted OR denied),
/// the same call returns immediately with the cached answer; further
/// requests must go through System Settings. We try the programmatic
/// path first and fall back to opening Settings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneRequestResult {
    pub granted: bool,
    pub opened_settings: bool,
}

// TODO(objc2): same as check_microphone above — cocoa NSString feeding a
// raw msg_send! AVCaptureDevice call; no objc2-av-foundation in the tree.
#[tauri::command]
#[allow(deprecated)]
pub fn permissions_request_microphone() -> Result<MicrophoneRequestResult, String> {
    // Already granted — short-circuit, no prompt, no Settings open.
    if check_microphone() {
        return Ok(MicrophoneRequestResult { granted: true, opened_settings: false });
    }

    #[cfg(target_os = "macos")]
    {
        use objc::runtime::Class;
        use objc::{msg_send, sel, sel_impl};

        unsafe {
            // Check the current status. If it's `.notDetermined` (0),
            // we can fire the programmatic prompt and macOS will show
            // its sheet. Otherwise (denied/restricted), we route to
            // System Settings — AVCaptureDevice's request is a no-op
            // post-decision.
            let cls = match Class::get("AVCaptureDevice") {
                Some(c) => c,
                None => {
                    open_settings_pane(
                        "com.apple.preference.security?Privacy_Microphone",
                    )?;
                    return Ok(MicrophoneRequestResult {
                        granted: false,
                        opened_settings: true,
                    });
                }
            };
            use cocoa::base::nil;
            use cocoa::foundation::NSString;
            let media_type: cocoa::base::id =
                NSString::alloc(nil).init_str("soun");
            let status: i64 =
                msg_send![cls, authorizationStatusForMediaType: media_type];
            // 0 = not determined → safe to fire the programmatic prompt.
            // The prompt is async; the result lands when the user
            // clicks Allow/Don't Allow. We don't block on it. The
            // Permissions page asks for the status again when its
            // window comes back to the front, which catches the answer.
            if status == 0 {
                // Fire-and-forget prompt. We pass a no-op block.
                // objc-foundation doesn't expose blocks easily; the
                // simplest approach is to call requestAccess with
                // a NULL completion handler — AVFoundation tolerates
                // this (no callback fired, but the prompt still
                // shows and the user's answer is persisted).
                let _: () = msg_send![
                    cls,
                    requestAccessForMediaType: media_type
                    completionHandler: std::ptr::null::<std::ffi::c_void>()
                ];
                return Ok(MicrophoneRequestResult {
                    granted: false, // user hasn't answered yet
                    opened_settings: false,
                });
            }
        }

        // Status was denied/restricted — programmatic prompt is a
        // no-op. Open System Settings instead.
        open_settings_pane("com.apple.preference.security?Privacy_Microphone")?;
        Ok(MicrophoneRequestResult { granted: false, opened_settings: true })
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(MicrophoneRequestResult { granted: true, opened_settings: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};
    use std::path::Path;
    use ProbeRead::{Failed, Missing, Readable, Refused};

    #[test]
    fn any_readable_probe_is_all() {
        assert_eq!(disk_access_from_probes(&[Readable]), DiskAccess::All);
        assert_eq!(disk_access_from_probes(&[Readable, Readable]), DiskAccess::All);
        assert_eq!(disk_access_from_probes(&[Refused, Readable]), DiskAccess::All);
        assert_eq!(disk_access_from_probes(&[Readable, Missing]), DiskAccess::All);
        assert_eq!(disk_access_from_probes(&[Failed, Readable]), DiskAccess::All);
    }

    #[test]
    fn refused_probe_is_unknown_never_none() {
        assert_eq!(disk_access_from_probes(&[Refused]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[Refused, Refused]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[Refused, Missing]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[Missing, Refused]), DiskAccess::Unknown);
    }

    #[test]
    fn missing_or_failed_probes_are_unknown() {
        assert_eq!(disk_access_from_probes(&[Missing, Missing]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[Failed, Failed]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[Missing, Failed]), DiskAccess::Unknown);
        assert_eq!(disk_access_from_probes(&[]), DiskAccess::Unknown);
    }

    #[test]
    fn some_and_none_are_never_sent() {
        let all = [Readable, Refused, Missing, Failed];
        for a in all {
            assert_ne!(disk_access_from_probes(&[a]), DiskAccess::SomeFolders);
            assert_ne!(disk_access_from_probes(&[a]), DiskAccess::NoAccess);
            for b in all {
                let got = disk_access_from_probes(&[a, b]);
                assert_ne!(got, DiskAccess::SomeFolders, "{a:?} {b:?}");
                assert_ne!(got, DiskAccess::NoAccess, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn open_errors_map_to_probe_reads() {
        assert_eq!(probe_read_from(&Err(Error::from(ErrorKind::PermissionDenied))), Refused);
        assert_eq!(probe_read_from(&Err(Error::from(ErrorKind::NotFound))), Missing);
        assert_eq!(probe_read_from(&Err(Error::from(ErrorKind::Other))), Failed);
        // EPERM (1) and EACCES (13) are both a refusal.
        #[cfg(unix)]
        {
            assert_eq!(probe_read_from(&Err(Error::from_raw_os_error(1))), Refused);
            assert_eq!(probe_read_from(&Err(Error::from_raw_os_error(13))), Refused);
            assert_eq!(probe_read_from(&Err(Error::from_raw_os_error(2))), Missing);
        }
    }

    #[test]
    fn an_opened_file_is_readable() {
        let path = std::env::current_exe().expect("test binary path");
        assert_eq!(probe_read_from(&std::fs::File::open(path)), Readable);
    }

    #[test]
    fn probes_are_the_two_quiet_files() {
        let home = Path::new("/Users/someone");
        let probes = disk_probe_paths(home);
        assert_eq!(probes[0], Path::new("/Users/someone/Library/Safari/Bookmarks.plist"));
        assert_eq!(
            probes[1],
            Path::new("/Users/someone/Library/Application Support/com.apple.TCC/TCC.db")
        );
        for p in &probes {
            for asking in ["Documents", "Desktop", "Downloads", "Library/Mobile Documents"] {
                assert!(!p.starts_with(home.join(asking)), "{} would ask", p.display());
            }
        }
    }

    #[test]
    fn answers_serialize_as_the_page_reads_them() {
        let cases = [
            (DiskAccess::All, "\"all\""),
            (DiskAccess::SomeFolders, "\"some\""),
            (DiskAccess::NoAccess, "\"none\""),
            (DiskAccess::Unknown, "\"unknown\""),
        ];
        for (answer, json) in cases {
            assert_eq!(serde_json::to_string(&answer).expect("serialize"), json);
        }
        let status = PermissionStatus {
            full_disk_access: DiskAccess::Unknown,
            accessibility: true,
            microphone: false,
        };
        assert_eq!(
            serde_json::to_string(&status).expect("serialize"),
            r#"{"fullDiskAccess":"unknown","accessibility":true,"microphone":false}"#
        );
    }
}
