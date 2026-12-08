//! `desktop packages install` (protocol 16, `namespaces.desktop`; L5 of
//! `prd-linux-virtual-desktop-v1`) over the temp root and fakes of
//! `tests.rs`. Nothing here runs apt, pacman or dnf for real.

use std::rc::Rc;

use k2_root_proto::apps::{APT_GET, DNF, ENV, PACMAN};
use k2_root_proto::desktop::{ICEWM_SESSION, XVFB};
use k2_root_proto::verbs::{exit, Class, Verb};

use super::apps_tests::{bin, calls_of, json, rule};
use super::{box_root, ok, T};

const ARGV: &[&str] = &["desktop", "packages", "install"];

/// apt's update, simulation and install as the helper runs them for the
/// desktop: the closed list, never a recommend, never an upgrade of what
/// is there, a bounded wait for the dpkg lock.
const APT_OPTS: &str = "-q --no-install-recommends --no-upgrade -o DPkg::Lock::Timeout=120 -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold";
const FE: &str = "DEBIAN_FRONTEND=noninteractive /usr/bin/apt-get";
const APT_LIST: &str = "xvfb icewm fonts-dejavu-core";

fn apt_update() -> String {
    format!("{FE} update -q -o DPkg::Lock::Timeout=120")
}
fn apt_sim() -> String {
    format!("{FE} install -s {APT_OPTS} {APT_LIST}")
}
fn apt_install() -> String {
    format!("{FE} install -y {APT_OPTS} {APT_LIST}")
}

/// Installing through `prog` puts Xvfb and IceWM's session in place, like
/// the real packages do (only the real install, not a simulation).
fn installs_the_desktop(t: &T, prog: &str) {
    let root = t.root.clone();
    t.exec.0.borrow_mut().effects.push((
        prog.into(),
        Rc::new(move |args: &[String]| {
            let sim = args.iter().any(|a| a == "-s" || a == "--print");
            let installing = args.iter().any(|a| a == "install" || a == "-S");
            if installing && !sim {
                for abs in [XVFB, ICEWM_SESSION] {
                    let p = crate::ctx::under(&root, abs);
                    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                    std::fs::write(&p, "#!fake\n").unwrap();
                }
            }
        }),
    ));
}

const SIM_OK: &str = "Inst x11-xkb-utils (7.7+8build2 Ubuntu:24.04/noble [amd64])\n\
                      Inst xserver-common (2:21.1.12-1ubuntu1.4 Ubuntu:24.04/noble-updates [all])\n\
                      Inst xvfb (2:21.1.12-1ubuntu1.4 Ubuntu:24.04/noble-updates [amd64])\n\
                      Inst icewm (3.4.5-1build3 Ubuntu:24.04/noble [amd64])\n\
                      Conf xvfb (2:21.1.12-1ubuntu1.4 Ubuntu:24.04/noble-updates [amd64])\n";

#[test]
fn desktop_packages_install_takes_no_package_names() {
    assert_eq!(Verb::parse(ARGV), Ok(Verb::DesktopPackagesInstall));
    for extra in [
        &["desktop", "packages", "install", "xterm"][..],
        &["desktop", "packages", "install", "icewm"],
        &["desktop", "packages", "install", "--", "xvfb"],
        &["desktop", "packages", "install", "-o", "APT::Get::Remove=true"],
        &["desktop", "packages", "remove"],
        &["desktop", "packages"],
    ] {
        assert!(Verb::parse(extra).is_err(), "{extra:?} must not parse");
        let t = box_root();
        bin(&t, APT_GET);
        let o = t.call(extra);
        assert_eq!(o.code, exit::ARGV, "{extra:?}: {}", o.stderr);
        assert!(t.calls().is_empty(), "{extra:?} ran {:?}", t.calls());
    }
}

#[test]
fn desktop_packages_install_is_the_daemons_call_only() {
    assert_eq!(Verb::DesktopPackagesInstall.class(), Class::Daemon);
    assert_eq!(Verb::DesktopPackagesInstall.namespace(), "desktop");
    assert!(Verb::DesktopPackagesInstall.takes_lock());
    assert_eq!(Verb::DesktopPackagesInstall.stdin_cap(), None);
    assert!(k2_root_proto::verbs::catalog().contains(&Verb::DesktopPackagesInstall));
    // An agent (any caller but the daemon, which checks for an Owner's
    // yes) is refused before anything runs.
    let t = box_root();
    bin(&t, APT_GET);
    t.as_agent();
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::NOT_DAEMON, "{}", o.stderr);
    assert!(t.non_query_calls().is_empty(), "{:?}", t.non_query_calls());
}

#[test]
fn desktop_packages_install_on_apt_simulates_then_installs_only_the_list() {
    let t = box_root();
    bin(&t, APT_GET);
    rule(&t, ENV, "-s", 0, SIM_OK);
    installs_the_desktop(&t, ENV);
    let o = t.call(ARGV);
    ok(&o);
    assert_eq!(calls_of(&t, ENV), vec![apt_update(), apt_sim(), apt_install()]);
    // Nothing else ran as root: no other package manager, no removal.
    assert!(calls_of(&t, DNF).is_empty() && calls_of(&t, PACMAN).is_empty());
    let v = json(&o);
    assert_eq!(v["packageManager"], "apt");
    assert_eq!(v["requested"], serde_json::json!(["xvfb", "icewm", "fonts-dejavu-core"]));
    assert_eq!(v["added"], serde_json::json!(["x11-xkb-utils", "xserver-common", "xvfb", "icewm"]));
    assert_eq!(v["xvfb"], true);
    assert_eq!(v["windowManager"], "icewm");
    // The audit line says which fixed packages went in.
    let audit = t.audit.0.borrow();
    let line = audit.last().unwrap();
    assert!(line.contains("\"verb\":\"desktop packages install\""), "{line}");
    assert!(line.contains("\"packages\":[\"xvfb\",\"icewm\",\"fonts-dejavu-core\"]"), "{line}");
}

#[test]
fn desktop_packages_install_refuses_a_simulation_that_removes_anything() {
    let t = box_root();
    bin(&t, APT_GET);
    let sim = format!("{SIM_OK}Remv xserver-xephyr:amd64 [2:21.1.12-1ubuntu1.4]\n");
    rule(&t, ENV, "-s", 0, &sim);
    installs_the_desktop(&t, ENV);
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.starts_with("apt_would_remove:"), "{}", o.stderr);
    assert!(o.stderr.contains("xserver-xephyr"), "{}", o.stderr);
    assert!(o.stderr.contains("nothing changed"), "{}", o.stderr);
    // The simulation ran; the install never did.
    assert_eq!(calls_of(&t, ENV), vec![apt_update(), apt_sim()]);
    assert!(!t.p(XVFB).exists());
}

#[test]
fn desktop_packages_install_with_no_known_package_manager_installs_nothing_and_says_how() {
    let t = box_root();
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.starts_with("no_package_manager:"), "{}", o.stderr);
    assert!(o.stderr.contains("nothing was installed"), "{}", o.stderr);
    assert!(o.stderr.contains("Install Xvfb, IceWM and a DejaVu font"), "{}", o.stderr);
    assert!(t.non_query_calls().is_empty(), "{:?}", t.non_query_calls());
}

#[test]
fn desktop_packages_install_on_pacman_uses_its_fixed_list() {
    let t = box_root();
    bin(&t, PACMAN);
    rule(&t, PACMAN, "--print", 0, "imlib2\nicewm\nttf-dejavu\n");
    installs_the_desktop(&t, PACMAN);
    let o = t.call(ARGV);
    ok(&o);
    assert_eq!(
        calls_of(&t, PACMAN),
        vec![
            "-S --needed --print --print-format %n xorg-server-xvfb icewm ttf-dejavu".to_string(),
            "-S --needed --noconfirm xorg-server-xvfb icewm ttf-dejavu".to_string(),
        ]
    );
    let v = json(&o);
    assert_eq!(v["packageManager"], "pacman");
    assert_eq!(v["added"], serde_json::json!(["imlib2", "icewm", "ttf-dejavu"]));

}

#[test]
fn desktop_packages_install_on_dnf_installs_nothing_until_fedoras_names_are_checked() {
    let t = box_root();
    bin(&t, DNF);
    installs_the_desktop(&t, DNF);
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.starts_with("no_package_list:"), "{}", o.stderr);
    assert!(o.stderr.contains("nothing was installed"), "{}", o.stderr);
    assert!(o.stderr.contains("Install Xvfb, IceWM and a DejaVu font"), "{}", o.stderr);
    assert!(calls_of(&t, DNF).is_empty(), "{:?}", calls_of(&t, DNF));
    assert!(t.non_query_calls().is_empty(), "{:?}", t.non_query_calls());
}

#[test]
fn desktop_packages_install_refuses_a_nearly_full_disk_before_apt() {
    let mut t = box_root();
    bin(&t, APT_GET);
    t.ctx.free_bytes = |_| Ok(k2_root_proto::desktop::DESKTOP_MIN_FREE_BYTES - 1);
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.starts_with("low_disk:"), "{}", o.stderr);
    assert!(calls_of(&t, ENV).is_empty(), "{:?}", calls_of(&t, ENV));
}

#[test]
fn desktop_packages_install_fails_when_xvfb_is_still_missing_afterwards() {
    let t = box_root();
    bin(&t, APT_GET);
    rule(&t, ENV, "-s", 0, SIM_OK);
    // apt answers 0 but nothing lands (a held or diverted package).
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.starts_with("xvfb_missing:"), "{}", o.stderr);
}

#[test]
fn desktop_packages_install_reports_openbox_when_only_it_is_there() {
    let t = box_root();
    bin(&t, APT_GET);
    bin(&t, XVFB);
    bin(&t, k2_root_proto::desktop::OPENBOX);
    rule(&t, ENV, "-s", 0, "");
    // Everything was already there: apt adds nothing; IceWM's package is
    // listed but a box that has openbox alone still gets a desktop.
    let o = t.call(ARGV);
    ok(&o);
    let v = json(&o);
    assert_eq!(v["added"], serde_json::json!([]));
    assert_eq!(v["windowManager"], "openbox");
}

#[test]
fn helper_version_says_it_speaks_the_desktop_namespace() {
    let t = box_root();
    let o = t.call(&["helper", "version"]);
    ok(&o);
    let v = json(&o);
    assert_eq!(v["protocol"], 26, "26 is 0.47.2's agent walls record mode (W-B2); 25 is the first bump after 0.46.20 (sudo for agents, desktop x11-dir); 24 is 0.46.20's root owner reset; 22 is 0.46.20's (fenced sessions' terminal devices); 21 is the report card's compliance read, on top of 20; 20 is the first bump after 0.46.18; 19 was the first after 0.46.17; desktop came in 16 (additive); 18 is 0.46.17's one bump");
    assert_eq!(v["namespaces"]["desktop"], true);
    assert_eq!(k2_root_proto::version::DESKTOP_MIN_PROTOCOL, 16);
}

// ── desktop x11-dir (protocol 25, `namespaces.x11dir`) ────────────────

mod x11_dir {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    use k2_root_proto::verbs::{exit, Class, Verb};

    use super::super::apps_tests::json;
    use super::super::{box_root, ok, NoRead, T};
    use crate::fsx::Kind;

    const ARGV: &[&str] = &["desktop", "x11-dir"];

    /// The box's /tmp: root's (the test's root_uid is the runner), 1777.
    fn tmp(t: &T) -> PathBuf {
        let p = t.p("/tmp");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o1777)).unwrap();
        p
    }

    fn x11(t: &T) -> PathBuf {
        t.p("/tmp/.X11-unix")
    }

    fn mode_of(p: &std::path::Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn refused(t: &T, want: &str) -> String {
        let o = t.call(ARGV);
        assert_eq!(o.code, exit::STATE, "{}", o.stderr);
        assert!(o.stderr.contains(want), "{} should say {want}", o.stderr);
        o.stderr
    }

    #[test]
    fn a_missing_folder_is_made_roots_1777_then_is_present() {
        let t = box_root();
        tmp(&t);
        let o = t.call(ARGV);
        ok(&o);
        assert_eq!(json(&o)["result"], "created");
        let m = std::fs::symlink_metadata(x11(&t)).unwrap();
        assert!(m.file_type().is_dir(), "a real folder, not a link");
        assert_eq!(m.permissions().mode() & 0o7777, 0o1777, "writable by all, sticky");
        assert_eq!(m.uid(), t.ctx.root_uid, "root's");
        let line: serde_json::Value = serde_json::from_str(&t.audit.0.borrow().last().unwrap().clone()).unwrap();
        assert_eq!(
            (line["verb"].as_str(), line["x11Dir"].as_str(), line["class"].as_str()),
            (Some("desktop x11-dir"), Some("created"), Some("daemon"))
        );
        // Again: the same folder is there, nothing changes.
        let o = t.call(ARGV);
        ok(&o);
        assert_eq!(json(&o)["result"], "present");
        assert_eq!(std::fs::symlink_metadata(x11(&t)).unwrap().ino(), m.ino(), "never made twice");
        // No process ran for any of it.
        assert!(t.non_query_calls().is_empty(), "{:?}", t.non_query_calls());
    }

    #[test]
    fn a_folder_an_administrator_made_is_already_done() {
        // What K2 Web makes by hand (install -d -m 1777) or systemd-tmpfiles
        // at boot: root's, 1777. Accepted as it is.
        let t = box_root();
        tmp(&t);
        std::fs::create_dir(x11(&t)).unwrap();
        std::fs::set_permissions(x11(&t), std::fs::Permissions::from_mode(0o1777)).unwrap();
        std::fs::write(x11(&t).join("X0"), b"a live session's socket").unwrap();
        let ino = std::fs::symlink_metadata(x11(&t)).unwrap().ino();
        let o = t.call(ARGV);
        ok(&o);
        assert_eq!(json(&o)["result"], "present");
        assert_eq!(std::fs::symlink_metadata(x11(&t)).unwrap().ino(), ino);
        assert_eq!(mode_of(&x11(&t)), 0o1777);
        assert_eq!(std::fs::read(x11(&t).join("X0")).unwrap(), b"a live session's socket", "what is inside is never touched");
    }

    #[test]
    fn a_link_at_the_path_is_refused_and_neither_it_nor_its_target_changes() {
        let t = box_root();
        tmp(&t);
        // Someone's own folder, which a link would hand X servers' sockets to.
        let theirs = t.p("/home-elsewhere");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&theirs, x11(&t)).unwrap();
        refused(&t, "symlink");
        assert!(std::fs::symlink_metadata(x11(&t)).unwrap().file_type().is_symlink(), "the link stays");
        assert_eq!(mode_of(&theirs), 0o700, "never chmod'ed through the link");
        // A link to a folder that is already 1777 is no better.
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o1777)).unwrap();
        refused(&t, "symlink");
        // A dangling link: nothing is made at its target either.
        std::fs::remove_dir(&theirs).unwrap();
        refused(&t, "symlink");
        assert!(std::fs::symlink_metadata(&theirs).is_err(), "nothing made through the link");
        assert!(std::fs::symlink_metadata(x11(&t)).unwrap().file_type().is_symlink());
    }

    #[test]
    fn a_file_or_a_root_folder_with_another_mode_is_refused_and_left_alone() {
        let t = box_root();
        tmp(&t);
        std::fs::write(x11(&t), b"not a folder").unwrap();
        refused(&t, "not a folder");
        assert_eq!(std::fs::read(x11(&t)).unwrap(), b"not a folder");
        std::fs::remove_file(x11(&t)).unwrap();
        for m in [0o755, 0o777, 0o1755] {
            std::fs::create_dir(x11(&t)).unwrap();
            std::fs::set_permissions(x11(&t), std::fs::Permissions::from_mode(m)).unwrap();
            refused(&t, &format!("mode {m:o}, not 1777"));
            assert_eq!(mode_of(&x11(&t)), m, "{m:o} is left as it is");
            std::fs::remove_dir(x11(&t)).unwrap();
        }
    }

    #[test]
    fn tmp_must_be_roots_and_sticky_and_never_a_link() {
        let mut t = box_root();
        let p = tmp(&t);
        // Not sticky: another account could move root's folder away.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o777)).unwrap();
        refused(&t, "sticky");
        assert!(std::fs::symlink_metadata(x11(&t)).is_err(), "nothing made");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o1777)).unwrap();
        // Not root's (the test's root_uid stands in for 0).
        // SAFETY: getuid has no preconditions.
        let me = unsafe { libc::getuid() };
        t.ctx.root_uid = me + 1;
        refused(&t, "not root-owned");
        assert!(std::fs::symlink_metadata(x11(&t)).is_err(), "nothing made");
        t.ctx.root_uid = me;
        // /tmp a link to a look-alike: never followed.
        let real = t.p("/tmp-real");
        std::fs::rename(&p, &real).unwrap();
        symlink(&real, &p).unwrap();
        let o = t.call(ARGV);
        assert_eq!(o.code, exit::STATE, "{}", o.stderr);
        assert!(o.stderr.contains("symlink") || o.stderr.contains("not a directory"), "{}", o.stderr);
        assert!(std::fs::symlink_metadata(real.join(".X11-unix")).is_err(), "nothing made behind the link");
    }

    /// The checks alone, for what a non-root test can't make on disk.
    #[test]
    fn the_checks_take_only_a_root_folder_with_mode_1777() {
        use crate::desktop::{check_existing, check_tmp};
        let no = |r: crate::ctx::HResult<()>, want: &str| {
            let f = r.expect_err(want);
            assert_eq!(f.code, exit::STATE);
            assert!(f.msg.contains(want), "{} should say {want}", f.msg);
            assert!(f.msg.starts_with("refused: "), "{}", f.msg);
        };
        assert_eq!(check_existing(Kind::Dir, 0, 0o041777, 0), Ok(()));
        // Another account's folder: whoever owns it could swap anyone's socket.
        no(check_existing(Kind::Dir, 1001, 0o041777, 0), "belongs to uid 1001, not root");
        no(check_existing(Kind::Symlink, 0, 0o120777, 0), "symlink");
        no(check_existing(Kind::File, 0, 0o101777, 0), "not a folder");
        no(check_existing(Kind::Other, 0, 0o141777, 0), "not a folder");
        no(check_existing(Kind::Dir, 0, 0o040777, 0), "mode 777, not 1777");
        no(check_existing(Kind::Dir, 0, 0o040755, 0), "mode 755, not 1777");
        no(check_existing(Kind::Dir, 0, 0o043777, 0), "mode 3777, not 1777");
        assert_eq!(check_tmp(0, 0o041777, 0), Ok(()));
        no(check_tmp(1001, 0o041777, 0), "not root-owned");
        no(check_tmp(0, 0o040777, 0), "sticky");
    }

    #[test]
    fn it_is_the_daemons_call_takes_nothing_and_helper_version_names_it() {
        assert_eq!(Verb::parse(ARGV), Ok(Verb::DesktopX11Dir));
        assert_eq!(Verb::DesktopX11Dir.class(), Class::Daemon);
        assert_eq!(Verb::DesktopX11Dir.namespace(), "desktop");
        assert_eq!(Verb::DesktopX11Dir.stdin_cap(), None);
        assert!(k2_root_proto::verbs::catalog().contains(&Verb::DesktopX11Dir));
        let t = box_root();
        tmp(&t);
        // An agent may not ask root for it.
        t.as_agent();
        assert_eq!(t.call(ARGV).code, exit::NOT_DAEMON);
        assert!(std::fs::symlink_metadata(x11(&t)).is_err(), "nothing made for an agent");
        t.as_daemon();
        for extra in ["/tmp/.X11-unix", "/etc", "1777", "--force", ""] {
            assert_eq!(t.call(&["desktop", "x11-dir", extra]).code, exit::ARGV, "{extra}");
            assert!(std::fs::symlink_metadata(x11(&t)).is_err(), "{extra}");
        }
        let o = crate::run(&t.ctx, ARGV, NoRead);
        assert_eq!(json(&o)["result"], "created");
        let v = json(&t.call(&["helper", "version"]));
        assert_eq!(v["namespaces"]["x11dir"], true, "{v}");
        assert_eq!(v["protocol"], 26, "{v}");
        assert_eq!(k2_root_proto::version::X11_DIR_MIN_PROTOCOL, 25);
    }
}
