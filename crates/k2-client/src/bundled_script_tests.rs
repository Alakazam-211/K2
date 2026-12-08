use super::*;
use std::fs;

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("k2-bundled-script-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("make the temp folder");
        Tmp(fs::canonicalize(&p).expect("canonical temp folder"))
    }
    fn file(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("make the folder");
        fs::write(&p, body).expect("write");
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SCRIPT: &str = "#!/bin/bash\n# K5 CLI\nK2_CLI_VERSION=\"0.47.1\"\n";

/// K5 0.47.0's app as it shipped: `_up_/cli/{k2,k2so}`, no `_up_/cli/k5`.
/// The app, its sidecars and the daemon's nested helper all find `k2`.
#[test]
fn a_k5_app_as_shipped_finds_its_script_at_cli_k2() {
    let t = Tmp::new("mac");
    let contents = "Applications/K5.app/Contents";
    let script = t.file(&format!("{contents}/Resources/_up_/cli/k2"), SCRIPT);
    t.file(&format!("{contents}/Resources/_up_/cli/k2so"), "#!/bin/bash\nexec k2\n");
    let app = t.file(&format!("{contents}/MacOS/k2"), "");
    let k5_cli = t.file(&format!("{contents}/MacOS/k5-cli"), "");
    let daemon = t.file(&format!("{contents}/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon"), "");
    for exe in [&app, &k5_cli, &daemon] {
        assert_eq!(bundled_script_for_exe(exe), Some(script.clone()), "from {}", exe.display());
    }
    // What 0.47.0 asked for is not there, and never was.
    assert_eq!(crate::cli_install::packaged_cli_for_exe(&app, "k5"), None);
    assert_eq!(script.strip_prefix(t.0.join(contents).join("Resources")).expect("under Resources"), Path::new(BUNDLE_SCRIPT_PLACE));
}

#[test]
fn a_build_in_target_or_an_app_without_its_script_has_none() {
    let t = Tmp::new("none");
    let app = t.file("Applications/K5.app/Contents/MacOS/k2", "");
    assert_eq!(bundled_script_for_exe(&app), None, "no script in the app");
    let dev = t.file("target/release/k2", "");
    t.file("target/release/k2-daemon", "");
    assert_eq!(bundled_script_for_exe(&dev), None, "a checkout's build");
}

#[test]
fn the_place_is_the_file_name_under_cli() {
    assert_eq!(Path::new(BUNDLE_SCRIPT_PLACE).file_name().and_then(|n| n.to_str()), Some(SCRIPT_FILE));
    assert_eq!(Path::new(BUNDLE_SCRIPT_PLACE).parent(), Some(Path::new("_up_/cli")));
}

/// deb and rpm: `/usr/bin/k5-app`, `/usr/lib/K5/_up_/cli/k2`, and the
/// daemon deb's `/usr/bin/k2-daemon`.
#[test]
fn a_deb_or_rpm_install_names_its_daemon_and_script() {
    let t = Tmp::new("deb");
    let exe = t.file("usr/bin/k5-app", "\x7fELF");
    let daemon = t.file("usr/bin/k2-daemon", "\x7fELF");
    let script = t.file("usr/lib/K5/_up_/cli/k2", SCRIPT);
    assert_eq!(linux_install_for_exe(&exe, "K5", false), Ok(LinuxInstall { daemon, script }));
}

/// Arch (k5-0.47.0-x86_64.pkg.tar.zst): `/usr/lib/k2/k2-gui` (what
/// `/usr/bin/k5-app` links to), `/usr/bin/k2` (the script; `/usr/bin/k5`
/// links to it), `/usr/bin/k2-daemon`.
#[test]
fn an_arch_install_names_its_daemon_and_script() {
    let t = Tmp::new("arch");
    let exe = t.file("usr/lib/k2/k2-gui", "\x7fELF");
    t.file("usr/lib/k2/frpc", "\x7fELF");
    let daemon = t.file("usr/bin/k2-daemon", "\x7fELF");
    let script = t.file("usr/bin/k2", SCRIPT);
    assert_eq!(linux_install_for_exe(&exe, "K5", false), Ok(LinuxInstall { daemon, script }));
}

#[test]
fn a_missing_daemon_or_script_is_named() {
    let t = Tmp::new("missing");
    let exe = t.file("usr/bin/k5-app", "\x7fELF");
    let err = linux_install_for_exe(&exe, "K5", false).expect_err("no daemon");
    assert!(err.contains("K5's daemon isn't installed"), "{err}");
    t.file("usr/bin/k2-daemon", "\x7fELF");
    let err = linux_install_for_exe(&exe, "K5", false).expect_err("no script");
    assert!(err.contains("K5's command isn't installed"), "{err}");
    // A file at the place that isn't the shell CLI doesn't count.
    t.file("usr/lib/K5/_up_/cli/k2", "\x7fELF not a script");
    let err = linux_install_for_exe(&exe, "K5", false).expect_err("not a script");
    assert!(err.contains("K5's command isn't installed"), "{err}");
}

#[test]
fn an_appimage_is_refused_with_what_to_do() {
    let t = Tmp::new("appimage");
    // Everything an install would have, inside the AppImage's mount.
    let exe = t.file(".mount_K5abc/usr/bin/k5-app", "\x7fELF");
    t.file(".mount_K5abc/usr/bin/k2-daemon", "\x7fELF");
    t.file(".mount_K5abc/usr/lib/K5/_up_/cli/k2", SCRIPT);
    let err = linux_install_for_exe(&exe, "K5", false).expect_err("an AppImage's mount");
    assert_eq!(err, appimage_refusal("K5"));
    assert!(err.contains("Install K5's package (deb, rpm or Arch)"), "{err}");
    // The runtime's variable alone, wherever it extracted to.
    let exe = t.file("usr/bin/k5-app", "\x7fELF");
    t.file("usr/bin/k2-daemon", "\x7fELF");
    t.file("usr/lib/K5/_up_/cli/k2", SCRIPT);
    assert_eq!(linux_install_for_exe(&exe, "K5", true), Err(appimage_refusal("K5")));
    assert!(linux_install_for_exe(&exe, "K5", false).is_ok());
}
