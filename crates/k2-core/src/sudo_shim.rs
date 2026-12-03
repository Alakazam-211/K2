//! 0.47.1 — the sudo shim (`~/.k2/bin/sudo`), staged exactly like the
//! browser-open shim ([`crate::open_shim`]).
//!
//! The daemon embeds `scripts/k2-sudo` (POSIX sh) and writes it at boot to
//! `~/.k2/bin/sudo`, 0755, when it's missing or its
//! `# K2_SUDO_SHIM_VERSION:` line differs. `terminal::daemon_pty` puts
//! `~/.k2/bin` first on every K2 session's PATH, so a session's `sudo …`
//! reaches the shim: inside a K2 session it hands the words to `k2 sudo`
//! (the daemon decides from the workspace's fence, at that moment);
//! outside one it runs the real sudo, unchanged. Unix only: Windows has no
//! sudo to stand in for.

use std::path::{Path, PathBuf};

/// The shim, embedded from `scripts/k2-sudo`.
pub const SHIM_CONTENT: &str = include_str!("../../../scripts/k2-sudo");

const VERSION_PREFIX: &str = "# K2_SUDO_SHIM_VERSION:";

/// `<home>/.k2/bin/sudo`.
pub fn shim_path_at(home: &Path) -> PathBuf {
    crate::open_shim::bin_dir_at(home).join("sudo")
}

fn shim_version(content: &str) -> Option<&str> {
    content.lines().find_map(|l| l.strip_prefix(VERSION_PREFIX)).map(str::trim)
}

fn on_disk_is_current(path: &Path) -> bool {
    let embedded = shim_version(SHIM_CONTENT);
    match std::fs::read_to_string(path) {
        Ok(disk) => embedded.is_some() && shim_version(&disk) == embedded,
        Err(_) => false,
    }
}

/// Stage into an explicit home (tests). Returns the shim's path.
pub fn stage_at(home: &Path) -> Result<PathBuf, String> {
    let bin = crate::open_shim::bin_dir_at(home);
    std::fs::create_dir_all(&bin).map_err(|e| format!("create {}: {e}", bin.display()))?;
    let path = shim_path_at(home);
    if !on_disk_is_current(&path) {
        std::fs::write(&path, SHIM_CONTENT).map_err(|e| format!("write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("chmod 0755 {}: {e}", path.display()))?;
        }
    }
    Ok(path)
}

/// Stage against the real `$HOME` (daemon boot). `Ok(None)` off Unix.
pub fn stage() -> Result<Option<PathBuf>, String> {
    if !cfg!(unix) {
        return Ok(None);
    }
    let home = crate::paths::home_dir().ok_or("no home dir")?;
    stage_at(&home).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_home(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "k2-sudo-shim-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn the_shim_is_posix_sh_with_a_version_and_never_handles_a_token() {
        assert_eq!(SHIM_CONTENT.lines().next(), Some("#!/bin/sh"));
        assert!(shim_version(SHIM_CONTENT).is_some_and(|v| !v.is_empty()));
        // It reads whether a passport is there, never its value onto an argv.
        assert!(!SHIM_CONTENT.contains("$K2_HOOK_TOKEN\"") && !SHIM_CONTENT.contains("${K2_HOOK_TOKEN}"), "the shim never expands the token");
        // Outside a session: the real sudo, unchanged.
        assert!(SHIM_CONTENT.contains("exec \"$s\" \"$@\""));
        // A refusal never tells anyone to type sudo or use a terminal.
        let lower = SHIM_CONTENT.to_lowercase();
        for line in lower.lines().filter(|l| l.contains("echo")) {
            assert!(!line.contains("terminal") && !line.contains("type sudo"), "{line}");
        }
    }

    #[test]
    fn stage_writes_sudo_0755_and_refreshes_an_old_version() {
        let home = tmp_home("stage");
        let path = stage_at(&home).expect("stage");
        assert_eq!(path, crate::open_shim::bin_dir_at(&home).join("sudo"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SHIM_CONTENT);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        }
        std::fs::write(&path, "#!/bin/sh\n# K2_SUDO_SHIM_VERSION: 0\nexit 9\n").unwrap();
        stage_at(&home).expect("restage");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SHIM_CONTENT, "an old version is replaced");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
