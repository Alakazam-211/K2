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

/// Set `p`'s mode exactly (the umask doesn't decide it).
fn chmod(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).expect("chmod");
}

/// The Steward's exe-relative trust (0.47.3): a program found beside the
/// app is trusted for a service only when it and every folder above it
/// (to the top) belong to the trusted owner and nobody else can write
/// them. Played in a temp folder with this test's own uid as the owner.
#[test]
fn a_program_beside_the_app_is_trusted_only_when_nobody_else_can_change_it() {
    use std::os::unix::fs::MetadataExt;
    let t = Tmp::new("trust");
    let daemon = t.file("usr/bin/k2-daemon", "\x7fELF");
    let script = t.file("usr/lib/K5/_up_/cli/k2", SCRIPT);
    let me = fs::metadata(&t.0).expect("stat").uid();
    let lock_down = || {
        for d in ["", "usr", "usr/bin", "usr/lib", "usr/lib/K5", "usr/lib/K5/_up_", "usr/lib/K5/_up_/cli"] {
            chmod(&t.0.join(d), 0o755);
        }
        chmod(&daemon, 0o755);
        chmod(&script, 0o755);
    };
    lock_down();
    assert_eq!(require_owned_up_to(&daemon, me, &t.0), Ok(()));
    assert_eq!(require_owned_up_to(&script, me, &t.0), Ok(()));

    // Another owner than the trusted one: refused, naming the file.
    let err = require_owned_up_to(&daemon, me + 1, &t.0).expect_err("another owner");
    let who = |uid: u32| if uid == 0 { "root".to_string() } else { format!("uid {uid}") };
    assert_eq!(err, format!("{} is owned by {}, not {}", daemon.display(), who(me), who(me + 1)));

    // The file writable by its group, or by everyone.
    for mode in [0o775, 0o757, 0o777] {
        chmod(&daemon, mode);
        let err = require_owned_up_to(&daemon, me, &t.0).expect_err("a writable file");
        assert_eq!(err, format!("{} can be changed by its group or by everyone (mode {mode:o})", daemon.display()));
    }
    lock_down();

    // A folder above it writable by others (the top one too).
    for (dir, mode) in [("usr/bin", 0o775), ("usr", 0o777), ("", 0o757), ("usr/lib/K5/_up_", 0o770)] {
        chmod(&t.0.join(dir), mode);
        let file = if dir.starts_with("usr/lib") { &script } else { &daemon };
        let err = require_owned_up_to(file, me, &t.0).expect_err("a writable folder");
        let at = if dir.is_empty() { t.0.clone() } else { t.0.join(dir) };
        assert_eq!(err, format!("{} can be changed by its group or by everyone (mode {mode:o})", at.display()), "{dir}");
        lock_down();
    }

    // A link is followed: a link at the place to a file outside the top
    // is refused, and so is one to a writable file inside it.
    let outside = Tmp::new("trust-outside");
    let elsewhere = outside.file("k2-daemon", "\x7fELF");
    let link = t.0.join("usr/bin/k2-daemon-link");
    std::os::unix::fs::symlink(&elsewhere, &link).expect("link");
    let err = require_owned_up_to(&link, me, &t.0).expect_err("a link out of the top");
    assert!(err.contains("resolves to") && err.contains("outside"), "{err}");
    let writable = t.file("usr/bin/writable", "\x7fELF");
    chmod(&writable, 0o666);
    let link2 = t.0.join("usr/bin/k2-daemon-link2");
    std::os::unix::fs::symlink(&writable, &link2).expect("link");
    let err = require_owned_up_to(&link2, me, &t.0).expect_err("a link to a writable file");
    assert!(err.starts_with(&format!("{} can be changed", writable.display())), "{err}");

    // Not there at all.
    let err = require_owned_up_to(&t.0.join("usr/bin/nothing"), me, &t.0).expect_err("missing");
    assert!(err.contains("can't be resolved"), "{err}");

    // The real rule (root, up to /): a temp file is never trusted (it isn't
    // root's, or the temp folder above it is everyone's).
    let err = require_root_owned(&daemon).expect_err("a temp file is not trusted");
    assert!(err.contains(" is owned by ") || err.contains(" can be changed by "), "{err}");

    // The switch's refusal names the app, the part, the path and the reason.
    let msg = not_root_owned_refusal("K5", "daemon", &daemon, "it is owned by uid 1000, not root");
    assert_eq!(
        msg,
        format!(
            "K5 won't register a service for its daemon at {}: it is owned by uid 1000, not root. A program found beside the app must be installed by its package, in folders only root can change; reinstall K5's package.",
            daemon.display()
        )
    );
}
