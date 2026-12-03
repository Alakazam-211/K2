//! The Linux app's copy of the script beside a link to the k5 binary: the
//! heal reads the link as installed, and the copy never writes through a
//! link. Every test works in its own temp folder.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("k2-cli-copy-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&p).expect("create temp dir");
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SCRIPT: &str = "#!/bin/bash\nK2_CLI_VERSION=\"9.9.9\"\necho bundled\n";

/// The bundled script, at `<dir>/bundle/cli/k2`.
fn put_script(dir: &Path) -> PathBuf {
    let cli = dir.join("bundle").join("cli");
    fs::create_dir_all(&cli).expect("create bundle");
    let s = cli.join("k2");
    fs::write(&s, SCRIPT).expect("write script");
    s
}

/// A stand-in k5 binary beside a stand-in daemon: `<dir>/daemon/k5-cli`.
fn put_binary(dir: &Path) -> (PathBuf, Vec<u8>) {
    let d = dir.join("daemon");
    fs::create_dir_all(&d).expect("create daemon dir");
    let bin = d.join("k5-cli");
    let mut body = b"\x7fELF\x02\x01\x01\x00".to_vec();
    body.extend_from_slice(b"K5_CLI_VERSION=9.9.9\0 the rest of the program");
    fs::write(&bin, &body).expect("write binary");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod binary");
    (bin, body)
}

fn target_of(p: &Path) -> PathBuf {
    fs::read_link(p).unwrap_or_else(|e| panic!("{} must be a link: {e}", p.display()))
}

#[test]
fn search_order_matches_the_login_path() {
    let home = PathBuf::from("/home/z");
    let usr_local = Path::new("/usr/local/bin").join(CLI_NAME);
    let distro = Path::new("/usr/bin").join(CLI_NAME);
    let user = home.join(".local/bin").join(CLI_NAME);
    assert_eq!(DISTRO_CLI_PATH, format!("/usr/bin/{CLI_NAME}"), "the brand's own name");
    assert_eq!(search_paths(Some(&home)), vec![usr_local.clone(), distro.clone(), user.clone()]);
    assert_eq!(search_paths(None).len(), 2);
    assert_eq!(search_paths(Some(Path::new(""))).len(), 2);
    assert!(is_distro_package(&distro));
    assert!(!is_distro_package(&usr_local));
    assert!(!is_distro_package(&user));
}

/// Brand k2 keeps the bytes it had before the path came from the brand.
#[test]
fn brand_k2_s_distro_path_is_unchanged() {
    if CLI_NAME == "k2" {
        assert_eq!(DISTRO_CLI_PATH, "/usr/bin/k2");
    } else {
        assert_ne!(DISTRO_CLI_PATH, "/usr/bin/k2", "brand {CLI_NAME} must not search K2's path");
    }
}

/// Another brand's CLI script in the distro folder (K2's `k2` under brand
/// k5; a `k5` stands in under brand k2) is not this brand's CLI: the heal
/// copies the CLI to `~/.local/bin`. Before, brand k5 searched `/usr/bin/k2`,
/// took K2's Arch script for its own and never copied `k5`. The brand's
/// own name in that folder still counts as installed.
#[test]
fn another_brand_s_script_in_the_distro_folder_is_not_installed() {
    let dir = Dir::new("distro");
    let root = dir.0.join("root");
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).expect("create usr/bin");
    let other_name = if CLI_NAME == "k2" { "k5" } else { "k2" };
    let other = usr_bin.join(other_name);
    fs::write(&other, SCRIPT).expect("write the other brand's script");
    assert!(crate::cli_install::is_k2_cli_script(&other), "the stand-in reads as a K2 CLI script");
    let home = dir.0.join("home");
    let dest = crate::cli_install::user_bin_dir(&home).join(CLI_NAME);
    let search = search_paths_under(&root, Some(&home));

    assert!(!search.contains(&other), "{} is searched: {search:?}", other.display());
    assert_eq!(heal_plan(&search, &dest), HealPlan::Copy(dest.clone()));

    let own = usr_bin.join(CLI_NAME);
    fs::write(&own, SCRIPT).expect("write the brand's own script");
    assert_eq!(heal_plan(&search, &dest), HealPlan::Installed(own));
}

#[test]
fn a_gui_binary_named_k2_is_not_the_cli_but_the_k5_binary_is() {
    // 0.46.11: K2's .deb installs the GUI at /usr/bin/k2; it must not read
    // as an installed CLI. The k5 binary (its version mark) does.
    let dir = Dir::new("first");
    let gui = dir.0.join("usr-bin-k2");
    fs::write(&gui, b"\x7fELF\x02\x01\x01\x00").expect("write gui");
    let no_version = dir.0.join("other-k2");
    fs::write(&no_version, "#!/bin/sh\necho hi\n").expect("write other");
    let script = put_script(&dir.0);
    let (bin, _) = put_binary(&dir.0);
    let link = dir.0.join("link-k2");
    symlink(&bin, &link).expect("link to the binary");

    assert_eq!(first_k2_cli(&[gui.clone(), no_version.clone(), script.clone()]), Some(script));
    assert_eq!(first_k2_cli(&[gui.clone(), no_version.clone(), link.clone()]), Some(link));
    assert_eq!(first_k2_cli(&[gui, no_version]), None);
}

/// K2's ruling (slice 10c(iii)): with the switch on, `~/.local/bin/k2` is a
/// link to the binary. The heal reads it as installed, and the copy step,
/// run on it anyway, leaves it: the binary's bytes are unchanged and the
/// link still points at it.
#[test]
fn a_link_to_the_binary_is_never_overwritten() {
    let dir = Dir::new("binary-link");
    let script = put_script(&dir.0);
    let (bin, body) = put_binary(&dir.0);
    let bin_dir = dir.0.join("home").join(".local").join("bin");
    fs::create_dir_all(&bin_dir).expect("create bin");
    let k2 = bin_dir.join("k2");
    symlink(&bin, &k2).expect("link k2");
    let alias = bin_dir.join("k2so");
    symlink(&bin, &alias).expect("link k2so");
    let search = vec![dir.0.join("no-usr-local-k2"), dir.0.join("no-usr-k2"), k2.clone()];

    assert_eq!(heal_plan(&search, &k2), HealPlan::Installed(k2.clone()));

    for link in [&k2, &alias] {
        match copy_script(&script, link).expect("copy step") {
            CopyOutcome::Left { why } => assert!(why.contains("a link to the"), "{why}"),
            other => panic!("the copy step wrote over {}: {other:?}", link.display()),
        }
        assert_eq!(target_of(link), bin, "{} still points at the binary", link.display());
    }
    assert_eq!(fs::read(&bin).expect("read binary"), body, "the binary's bytes are unchanged");
    let left: Vec<_> = fs::read_dir(&bin_dir).expect("list bin").flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 2, "no temp file is left beside the links: {left:?}");
}

/// A link to a binary that is gone (an old bundle, a removed package) is
/// K2's: the link itself is replaced by the copy. The old place is never
/// written: before, the copy opened the link and made a file there.
#[test]
fn a_link_to_a_binary_that_is_gone_is_replaced_never_written_through() {
    let dir = Dir::new("dangling");
    let script = put_script(&dir.0);
    // The old folder is still there, so a copy through the link would
    // make a file in it.
    let gone = dir.0.join("old-daemon").join("k5-cli");
    fs::create_dir_all(gone.parent().expect("parent")).expect("create old folder");
    let k2 = dir.0.join("bin").join("k2");
    fs::create_dir_all(k2.parent().expect("parent")).expect("create bin");
    symlink(&gone, &k2).expect("dangling link");

    assert_eq!(heal_plan(std::slice::from_ref(&k2), &k2), HealPlan::Copy(k2.clone()));
    assert_eq!(copy_script(&script, &k2).expect("copy"), CopyOutcome::LinkReplaced { was: gone.clone() });
    let meta = fs::symlink_metadata(&k2).expect("stat k2");
    assert!(meta.file_type().is_file(), "k2 is now the copy, not a link");
    assert_eq!(fs::read_to_string(&k2).expect("read k2"), SCRIPT);
    assert_eq!(meta.permissions().mode() & 0o777, 0o755);
    assert!(!gone.exists() && !gone.is_symlink(), "nothing was written at the old place");
}

#[test]
fn a_link_that_is_not_k2_s_is_left_and_its_target_untouched() {
    let dir = Dir::new("foreign-link");
    let script = put_script(&dir.0);
    let other = dir.0.join("opt").join("tool");
    fs::create_dir_all(other.parent().expect("parent")).expect("create opt");
    fs::write(&other, b"\x7fELF someone else's program").expect("write other");
    let k2 = dir.0.join("k2");
    symlink(&other, &k2).expect("link");
    match copy_script(&script, &k2).expect("copy") {
        CopyOutcome::Left { why } => assert!(why.contains(&crate::brand::k2_or("not K2's", || format!("not {PRODUCT_NAME}'s"))), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(target_of(&k2), other);
    assert_eq!(fs::read(&other).expect("read other"), b"\x7fELF someone else's program");

    // A dangling link to something that isn't K2's is left too.
    let gone = dir.0.join("k2-gone");
    symlink(dir.0.join("nowhere").join("tool"), &gone).expect("dangling");
    assert!(matches!(copy_script(&script, &gone).expect("copy"), CopyOutcome::Left { .. }));
    assert!(fs::symlink_metadata(&gone).expect("stat").file_type().is_symlink());
}

#[test]
fn a_copy_refreshes_an_old_script_and_leaves_other_files() {
    let dir = Dir::new("files");
    let script = put_script(&dir.0);
    let dest = dir.0.join("bin").join("k2");
    // Nothing there: written, executable.
    assert_eq!(copy_script(&script, &dest).expect("copy"), CopyOutcome::Written);
    assert_eq!(fs::read_to_string(&dest).expect("read"), SCRIPT);
    assert_eq!(fs::metadata(&dest).expect("stat").permissions().mode() & 0o111, 0o111);
    // An older script: refreshed.
    fs::write(&dest, "#!/bin/bash\nK2_CLI_VERSION=\"0.0.1\"\n").expect("old");
    assert!(copy_script(&script, &dest).expect("copy").is_written());
    assert_eq!(fs::read_to_string(&dest).expect("read"), SCRIPT);
    // An empty file (a write that died): K2's to fill.
    fs::write(&dest, b"").expect("empty");
    assert!(copy_script(&script, &dest).expect("copy").is_written());
    // Another program named k2: left byte for byte.
    for other in [&b"\x7fELF\x02\x01\x01\x00"[..], b"#!/bin/sh\necho some other k2\n"] {
        fs::write(&dest, other).expect("other");
        assert!(matches!(copy_script(&script, &dest).expect("copy"), CopyOutcome::Left { .. }));
        assert_eq!(fs::read(&dest).expect("read"), other);
    }
    // A folder: left.
    let folder = dir.0.join("k2-folder");
    fs::create_dir_all(&folder).expect("folder");
    assert_eq!(copy_script(&script, &folder).expect("copy"), CopyOutcome::Left { why: "a folder".to_string() });
}

#[test]
fn a_live_link_to_the_script_is_kept() {
    // A developer's link at a checkout's cli/k2 runs the K2 CLI: kept.
    let dir = Dir::new("script-link");
    let script = put_script(&dir.0);
    let k2 = dir.0.join("k2");
    symlink(&script, &k2).expect("link");
    assert_eq!(heal_plan(std::slice::from_ref(&k2), &k2), HealPlan::Installed(k2.clone()));
    assert!(matches!(copy_script(&script, &k2).expect("copy"), CopyOutcome::Left { .. }));
    assert_eq!(target_of(&k2), script);
}

// ── Uninstall (Settings) ────────────────────────────────────────────────

/// K2's ruling (slice 10c(iv)): the Linux uninstall takes K2's `k5` link
/// (to the script or the k5 binary, even when that target is gone), and
/// never someone else's `k5`; the same rule as the macOS uninstall.
#[test]
fn the_linux_uninstall_removes_k2_s_links_and_copies_and_never_someone_else_s() {
    if crate::brand::BRAND_ID != "k2" {
        return another_brands_linux_uninstall_takes_its_own_names_once();
    }
    let dir = Dir::new("uninstall");
    let home = dir.0.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).expect("create bin");
    let script = put_script(&dir.0);
    let (binary, body) = put_binary(&dir.0);
    let shim = dir.0.join("bundle").join("cli").join("k2so");
    fs::write(&shim, "#!/bin/bash\n# k2so \u{2192} k2 transition shim (0.40.0). K2SO is now K2.\nexec k2 \"$@\"\n").expect("shim");

    // Settings' copy of the script as k2, the shim's copy as k2so, and the
    // switch's k5 link at the binary: all K2's.
    assert!(copy_script(&script, &bin.join("k2")).expect("copy").is_written());
    fs::copy(&shim, bin.join("k2so")).expect("copy shim");
    symlink(&binary, bin.join("k5")).expect("k5 link");
    assert_eq!(uninstall_user(&home).expect("uninstall"), vec![bin.join("k2"), bin.join("k5"), bin.join("k2so")]);
    for n in ["k2", "k5", "k2so"] {
        assert!(fs::symlink_metadata(bin.join(n)).is_err(), "{n} is still there");
    }
    assert_eq!(fs::read(&binary).expect("binary"), body, "the binary itself stays");
    assert_eq!(fs::read_to_string(&script).expect("script"), SCRIPT, "the script itself stays");

    // The switch on: k2 and k5 both link the binary. Then a k5 at the
    // script (the switch went off), and links whose K2 target is gone.
    symlink(&binary, bin.join("k2")).expect("k2 link");
    symlink(&binary, bin.join("k5")).expect("k5 link");
    assert_eq!(uninstall_user(&home).expect("uninstall"), vec![bin.join("k2"), bin.join("k5")]);
    symlink(&script, bin.join("k5")).expect("k5 at the script");
    assert_eq!(uninstall_user(&home).expect("uninstall"), vec![bin.join("k5")]);
    let gone_binary = dir.0.join("old-daemon").join("k5-cli");
    let gone_script = dir.0.join("Old").join("cli").join("k2");
    symlink(&gone_binary, bin.join("k5")).expect("dangling k5");
    symlink(&gone_script, bin.join("k2")).expect("dangling k2");
    symlink(dir.0.join("Old").join("cli").join("k2so"), bin.join("k2so")).expect("dangling k2so");
    assert_eq!(uninstall_user(&home).expect("uninstall"), vec![bin.join("k2"), bin.join("k5"), bin.join("k2so")]);

    // Someone else's: a k5 file, a k5 link to another tool (live or gone),
    // a k5 folder, another program named k2, a k2so that isn't the shim, an
    // empty k2. All stay, byte for byte.
    let other = dir.0.join("opt").join("other").join("bin").join("k5");
    fs::create_dir_all(other.parent().expect("parent")).expect("create other");
    fs::write(&other, "#!/bin/sh\necho another k5 tool\n").expect("other tool");
    fs::write(bin.join("k5"), "#!/bin/sh\necho my own k5\n").expect("own k5");
    fs::write(bin.join("k2"), "#!/bin/sh\necho some other k2\n").expect("other k2");
    fs::write(bin.join("k2so"), "#!/bin/sh\necho some other k2so\n").expect("other k2so");
    assert_eq!(uninstall_user(&home).expect("uninstall"), Vec::<PathBuf>::new());
    assert_eq!(fs::read_to_string(bin.join("k5")).expect("k5"), "#!/bin/sh\necho my own k5\n");
    assert_eq!(fs::read_to_string(bin.join("k2")).expect("k2"), "#!/bin/sh\necho some other k2\n");
    assert_eq!(fs::read_to_string(bin.join("k2so")).expect("k2so"), "#!/bin/sh\necho some other k2so\n");
    fs::remove_file(bin.join("k5")).expect("rm k5");
    symlink(&other, bin.join("k5")).expect("k5 to another tool");
    assert_eq!(uninstall_user(&home).expect("uninstall"), Vec::<PathBuf>::new());
    assert_eq!(target_of(&bin.join("k5")), other);
    fs::remove_file(bin.join("k5")).expect("rm k5");
    symlink(dir.0.join("gone").join("bin").join("k5"), bin.join("k5")).expect("k5 to a gone tool");
    assert_eq!(uninstall_user(&home).expect("uninstall"), Vec::<PathBuf>::new());
    fs::remove_file(bin.join("k5")).expect("rm k5");
    fs::create_dir_all(bin.join("k5")).expect("k5 folder");
    fs::write(bin.join("k2"), b"").expect("empty k2");
    assert_eq!(uninstall_user(&home).expect("uninstall"), Vec::<PathBuf>::new());
    assert!(bin.join("k5").is_dir() && bin.join("k2").is_file());

    // No ~/.local/bin at all: nothing to do.
    let bare = dir.0.join("bare-home");
    fs::create_dir_all(&bare).expect("bare home");
    assert_eq!(uninstall_user(&bare).expect("uninstall"), Vec::<PathBuf>::new());
}

/// The same rule in a brand other than k2 (brand k5: the command `k5`,
/// answering to `k2`): its script copy at its command's name and its links
/// at the binary (`k5`, its first alias) go, each once, in
/// `UNINSTALL_NAMES` order, though `k5` is both the command and the k5
/// link's name there. Files by those names that aren't its CLI stay.
fn another_brands_linux_uninstall_takes_its_own_names_once() {
    let dir = Dir::new("uninstall-brand");
    let home = dir.0.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).expect("create bin");
    let script = put_script(&dir.0);
    let (binary, body) = put_binary(&dir.0);

    assert!(copy_script(&script, &bin.join(ci::CLI_NAME)).expect("copy").is_written());
    let mut want = vec![bin.join(ci::CLI_NAME)];
    for name in [ci::K5_NAME, ci::LEGACY_NAME] {
        let link = bin.join(name);
        if !want.contains(&link) {
            symlink(&binary, &link).expect("link at the binary");
            want.push(link);
        }
    }
    assert_eq!(uninstall_user(&home).expect("uninstall"), want);
    for p in &want {
        assert!(fs::symlink_metadata(p).is_err(), "{} is still there", p.display());
    }
    assert_eq!(fs::read(&binary).expect("binary"), body, "the binary itself stays");
    assert_eq!(fs::read_to_string(&script).expect("script"), SCRIPT, "the script itself stays");

    for p in &want {
        fs::write(p, "#!/bin/sh\necho someone else's\n").expect("someone else's");
    }
    assert_eq!(uninstall_user(&home).expect("uninstall"), Vec::<PathBuf>::new());
    for p in &want {
        assert_eq!(fs::read_to_string(p).expect("read"), "#!/bin/sh\necho someone else's\n");
    }
}
