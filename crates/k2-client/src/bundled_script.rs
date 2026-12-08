//! Where an installed app's shell CLI is, in every brand (0.47.1).
//!
//! The shell CLI's file is `k2` in every brand that ships it
//! (tauri.conf.json's `../cli/k2`; scripts/brand-values.mjs puts a brand's
//! own copy at that same place). The command's NAME is the brand's (`k5`):
//! the links in a bin folder carry it, the file in the app doesn't. K5
//! 0.47.0 looked for `_up_/cli/k5` and found nothing, so its switch from K2
//! stopped at "this app's command isn't beside it". Every caller that finds
//! the app's own script goes through here:
//!
//! - macOS ([`bundled_script_for_exe`]):
//!   `<X>.app/Contents/Resources/` + [`BUNDLE_SCRIPT_PLACE`]. release.sh
//!   Step 3 (scripts/lib/bundled-script-check.sh) fails a build whose app
//!   has no script there, and tests/packaging/bundled-script-place.sh holds
//!   each brand's Tauri overlay to the same place.
//! - Linux ([`linux_install_for_exe`]): what an installed package put down.
//!   An AppImage has no fixed place for either, so it is refused with what
//!   to do instead.

use std::path::{Path, PathBuf};

/// The shell CLI's file name in an app, in every brand.
pub const SCRIPT_FILE: &str = "k2";

/// Where the script sits under an app's `Contents/Resources` (Tauri puts
/// `../cli/k2` at `_up_/cli/k2`). tests/packaging/bundled-script-place.sh
/// and scripts/lib/bundled-script-check.sh read this line.
pub const BUNDLE_SCRIPT_PLACE: &str = "_up_/cli/k2";

/// The script a packaged macOS app ships, found from one of its programs
/// (the app's `Contents/MacOS/<exe>`, a sidecar there, or the daemon's
/// nested helper). `None` for a build in `target/` or a missing file.
pub fn bundled_script_for_exe(exe: &Path) -> Option<PathBuf> {
    crate::cli_install::packaged_cli_for_exe(exe, SCRIPT_FILE)
}

/// What a Linux package installed for the app at `exe` (links resolved,
/// as `current_exe` gives it there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxInstall {
    /// The daemon (`/usr/bin/k2-daemon`).
    pub daemon: PathBuf,
    /// The shell CLI the command's links run.
    pub script: PathBuf,
}

/// Why the app can't name its installed programs: an AppImage.
pub fn appimage_refusal(app_name: &str) -> String {
    format!(
        "{app_name} is running from its AppImage, which has no fixed place for {app_name}'s daemon and command. Install {app_name}'s package (deb, rpm or Arch), then open {app_name} from there to switch."
    )
}

/// Is `exe` an AppImage's program? `appimage_env`: the AppImage runtime's
/// `APPIMAGE` variable is set. Its mount is `/tmp/.mount_*`.
pub fn is_appimage(exe: &Path, appimage_env: bool) -> bool {
    appimage_env || exe.to_string_lossy().contains("/.mount_")
}

/// The package's programs for the app at `exe`:
///
/// - deb and rpm (`tauri build`): the app `<prefix>/bin/<gui>`, its
///   resources `<prefix>/lib/<product>/_up_/cli/k2` (tauri-utils'
///   `resource_dir`), the daemon `<prefix>/bin/k2-daemon` (the daemon deb).
/// - Arch (packaging/arch): the app `<prefix>/lib/k2/k2-gui` (`/usr/bin/k5-app`
///   links to it), the script `<prefix>/bin/k2` (`/usr/bin/k5` links to
///   it), the daemon `<prefix>/bin/k2-daemon`.
///
/// Each must be there: the script must be a K2 shell CLI
/// ([`crate::cli_install::is_k2_cli_script`]), the daemon a file. An
/// AppImage ([`is_appimage`]) is refused first.
pub fn linux_install_for_exe(exe: &Path, app_name: &str, appimage_env: bool) -> Result<LinuxInstall, String> {
    if is_appimage(exe, appimage_env) {
        return Err(appimage_refusal(app_name));
    }
    let dir = exe.parent().ok_or_else(|| format!("{} has no folder", exe.display()))?;
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|x| x == n);
    // Arch: <prefix>/lib/k2/<gui>.
    let arch_prefix = (named(dir, "k2") && dir.parent().is_some_and(|l| named(l, "lib"))).then(|| dir.parent().and_then(Path::parent)).flatten();
    let daemon_name = crate::daemon_lifecycle::DAEMON_BINARY_NAME;
    let mut daemons = vec![dir.join(daemon_name)];
    let mut scripts = Vec::new();
    if let Some(prefix) = dir.parent() {
        scripts.push(prefix.join("lib").join(app_name).join(BUNDLE_SCRIPT_PLACE));
    }
    if let Some(prefix) = arch_prefix {
        daemons.push(prefix.join("bin").join(daemon_name));
        scripts.push(prefix.join("bin").join(SCRIPT_FILE));
    }
    let daemon = daemons.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        format!("{app_name}'s daemon isn't installed beside {} (install {app_name}'s daemon package)", exe.display())
    })?;
    let script = scripts
        .into_iter()
        .find(|p| p.as_path() != exe && crate::cli_install::is_k2_cli_script(p))
        .ok_or_else(|| format!("{app_name}'s command isn't installed with {} (reinstall {app_name}'s package)", exe.display()))?;
    Ok(LinuxInstall { daemon, script })
}

#[cfg(all(test, unix))]
#[path = "bundled_script_tests.rs"]
mod tests;
