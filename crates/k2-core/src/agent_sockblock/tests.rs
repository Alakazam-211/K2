//! The block's pure parts: the filter's decisions (through the
//! interpreter, for both architectures and both modes), the address parser
//! (also with arbitrary bytes), the switch, and on Linux the path rule
//! against a real folder with real sockets.

use super::filter::{self, Arch, SeccompData, RET_ALLOW, RET_ERRNO, RET_USER_NOTIF};
use super::*;

const ENOSYS_RET: u32 = RET_ERRNO | 38;
const EPERM_RET: u32 = RET_ERRNO | 1;

fn call(arch: Arch, nr: u32, args: [u64; 6]) -> SeccompData {
    SeccompData { nr: nr as i32, arch: arch.audit(), instruction_pointer: 0x7fff_0000_1234, args }
}

#[test]
fn the_filter_decides_each_call_as_the_review_lists() {
    for arch in [Arch::X86_64, Arch::Aarch64] {
        let n = arch.nrs();
        let e = filter::program(arch, Mode::Enforce);
        let r = filter::program(arch, Mode::Record);
        let both = |d: &SeccompData| (filter::run(&e, d), filter::run(&r, d));
        // 5. connect: always notifies, whatever its arguments.
        for args in [[3, 0x1000, 110, 0, 0, 0], [u64::MAX; 6], [0; 6]] {
            assert_eq!(both(&call(arch, n.connect, args)), (RET_USER_NOTIF, RET_USER_NOTIF), "{arch:?} connect {args:?}");
        }
        // 2. io_uring_setup.
        assert_eq!(both(&call(arch, n.io_uring_setup, [1, 0x1000, 0, 0, 0, 0])), (ENOSYS_RET, RET_USER_NOTIF), "{arch:?}");
        // 3. seccomp(): only with the new-listener flag (bit 3), in the low word.
        let sc = |flags: u64| both(&call(arch, n.seccomp, [1, flags, 0x1000, 0, 0, 0]));
        assert_eq!(sc(1 << 3), (EPERM_RET, RET_USER_NOTIF), "{arch:?} new listener");
        assert_eq!(sc((1 << 3) | (1 << 5) | 1), (EPERM_RET, RET_USER_NOTIF), "{arch:?} new listener with others");
        assert_eq!(sc(0), (RET_ALLOW, RET_ALLOW), "{arch:?} a plain filter");
        assert_eq!(sc(1), (RET_ALLOW, RET_ALLOW), "{arch:?} tsync");
        assert_eq!(sc(1 << 35), (RET_ALLOW, RET_ALLOW), "{arch:?} a high bit the kernel ignores");
        // 4. socket()/socketpair(): AF_UNIX + datagram, type flags masked.
        for nr in [n.socket, n.socketpair] {
            let s = |dom: u64, ty: u64| both(&call(arch, nr, [dom, ty, 0, 0, 0, 0]));
            assert_eq!(s(1, 2), (EPERM_RET, RET_USER_NOTIF), "{arch:?} {nr} unix dgram");
            assert_eq!(s(1, 2 | 0o4000 | 0o2000000), (EPERM_RET, RET_USER_NOTIF), "{arch:?} {nr} unix dgram, nonblock+cloexec");
            assert_eq!(s(1, 1), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} unix stream");
            // K1: every other Unix type (raw is datagram to the kernel).
            for ty in [0u64, 3, 4, 6, 7, 10, 15, 3 | 0o2000000] {
                assert_eq!(s(1, ty), (EPERM_RET, RET_USER_NOTIF), "{arch:?} {nr} unix type {ty}");
            }
            assert_eq!(s(1, 5 | 0o4000 | 0o2000000), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} unix seqpacket, flags");
            assert_eq!(s(1, 5), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} unix seqpacket");
            assert_eq!(s(1, 1 | 0o4000), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} unix stream nonblock");
            assert_eq!(s(2, 2), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} inet dgram");
            assert_eq!(s(10, 1), (RET_ALLOW, RET_ALLOW), "{arch:?} {nr} inet6 stream");
            // The kernel reads int arguments: high words don't count.
            assert_eq!(s(1 | (7 << 32), 2 | (9 << 32)), (EPERM_RET, RET_USER_NOTIF), "{arch:?} {nr} high words");
        }
        // 6. Everything else.
        for nr in [0u32, 1, 2, 59, 221, 56, 435, 424] {
            if [n.connect, n.io_uring_setup, n.seccomp, n.socket, n.socketpair].contains(&nr) {
                continue;
            }
            assert_eq!(both(&call(arch, nr, [1, 2, 3, 4, 5, 6])), (RET_ALLOW, RET_ALLOW), "{arch:?} nr {nr}");
        }
        // 1. Another architecture: refused before the number is looked at.
        for other in [0x4000_0003u32, 0x4000_0028, Arch::X86_64.audit(), Arch::Aarch64.audit()] {
            if other == arch.audit() {
                continue;
            }
            let mut d = call(arch, n.connect, [0; 6]);
            d.arch = other;
            // K2: record lets them run from the filter (no notification per call).
            assert_eq!(both(&d), (ENOSYS_RET, RET_ALLOW), "{arch:?} from arch {other:#x}");
            d.nr = 1;
            assert_eq!(both(&d), (ENOSYS_RET, RET_ALLOW), "{arch:?} write from arch {other:#x}");
        }
    }
    // x32 numbers on x86-64, including a connect through them.
    let e = filter::program(Arch::X86_64, Mode::Enforce);
    let r = filter::program(Arch::X86_64, Mode::Record);
    for nr in [0x4000_0000u32 | 42, 0x4000_0000 | 41, 0x4000_0000, 0xffff_ffff] {
        assert_eq!(filter::run(&e, &call(Arch::X86_64, nr, [0; 6])), ENOSYS_RET, "x32 {nr:#x}");
        assert_eq!(filter::run(&r, &call(Arch::X86_64, nr, [0; 6])), RET_ALLOW, "x32 {nr:#x} in record");
    }
    assert!(Arch::X86_64.foreign(&call(Arch::X86_64, 0x4000_002a, [0; 6])));
    assert!(!Arch::X86_64.foreign(&call(Arch::X86_64, 42, [0; 6])));
    assert!(!Arch::Aarch64.foreign(&call(Arch::Aarch64, 0x4000_002a, [0; 6])), "no x32 on aarch64");
}

#[test]
fn the_filter_program_is_well_formed() {
    for arch in [Arch::X86_64, Arch::Aarch64] {
        for mode in [Mode::Enforce, Mode::Record] {
            let p = filter::program(arch, mode);
            assert!(p.len() < 64, "a short program: {}", p.len());
            assert_eq!(p.last().map(|i| i.code), Some(filter::RET_K), "it ends with a return");
            // The first instruction loads the architecture word.
            assert_eq!((p[0].code, p[0].k), (filter::LD_W_ABS, 4));
            for (pc, i) in p.iter().enumerate() {
                if i.code & 0x07 == 0x05 {
                    assert!(pc + 1 + usize::from(i.jt) < p.len() && pc + 1 + usize::from(i.jf) < p.len(), "jump at {pc} stays inside");
                }
                if i.code == filter::LD_W_ABS {
                    assert!(i.k % 4 == 0 && i.k < 64, "load at {pc} inside seccomp_data");
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_kernel_numbers_and_layouts_match() {
    let native = Arch::native().expect("x86-64 or aarch64");
    let n = native.nrs();
    assert_eq!(n.socket as libc::c_long, libc::SYS_socket);
    assert_eq!(n.socketpair as libc::c_long, libc::SYS_socketpair);
    assert_eq!(n.connect as libc::c_long, libc::SYS_connect);
    assert_eq!(n.seccomp as libc::c_long, libc::SYS_seccomp);
    assert_eq!(n.io_uring_setup as libc::c_long, libc::SYS_io_uring_setup);
    assert_eq!(std::mem::size_of::<SeccompData>(), 64);
    assert_eq!(std::mem::size_of::<sys::Notif>(), 80);
    assert_eq!(std::mem::size_of::<sys::NotifResp>(), 24);
    assert_eq!(sys::IOCTL_NOTIF_RECV, 0xC050_2100);
    assert_eq!(sys::IOCTL_NOTIF_SEND, 0xC018_2101);
    assert_eq!(sys::IOCTL_NOTIF_ID_VALID, 0x4008_2102);
    assert_eq!(filter::AF_UNIX as i32, libc::AF_UNIX);
    assert_eq!(filter::SOCK_DGRAM as i32, libc::SOCK_DGRAM);
    assert_eq!((filter::SOCK_STREAM as i32, filter::SOCK_SEQPACKET as i32), (libc::SOCK_STREAM, libc::SOCK_SEQPACKET));
}

fn sun(path: &[u8]) -> Vec<u8> {
    let mut v = 1u16.to_ne_bytes().to_vec();
    v.extend_from_slice(path);
    v
}

#[test]
fn unix_addresses_parse_as_the_kernel_reads_them() {
    assert_eq!(parse_unix(&sun(b"/run/user/1000/bus\0")), UnixName::Path(b"/run/user/1000/bus".to_vec()));
    // No terminator: the length ends it.
    assert_eq!(parse_unix(&sun(b"/tmp/x")), UnixName::Path(b"/tmp/x".to_vec()));
    // An embedded zero byte ends the name there.
    assert_eq!(parse_unix(&sun(b"/tmp/a\0/../b")), UnixName::Path(b"/tmp/a".to_vec()));
    assert_eq!(parse_unix(&sun(b"\0dbus-abc")), UnixName::Abstract(b"dbus-abc".to_vec()));
    assert_eq!(parse_unix(&sun(b"rel/sock\0")), UnixName::Path(b"rel/sock".to_vec()));
    // Only the family (unnamed), too short, too long, another family.
    assert_eq!(parse_unix(&sun(b"")), UnixName::Invalid);
    assert_eq!(parse_unix(&[1]), UnixName::Invalid);
    assert_eq!(parse_unix(&[]), UnixName::Invalid);
    assert_eq!(parse_unix(&sun(&[b'a'; 109])), UnixName::Invalid);
    assert_eq!(parse_unix(&sun(&[b'a'; 108])), UnixName::Path(vec![b'a'; 108]));
    let mut inet = sun(b"/tmp/x\0");
    inet[0] = 2;
    assert_eq!(parse_unix(&inet), UnixName::Invalid);
    assert_eq!(shown(&UnixName::Abstract(b"x".to_vec())).as_deref(), Some("@x"));
}

/// Arbitrary bytes never panic the parser, and what it returns holds.
#[test]
fn the_address_parser_takes_arbitrary_bytes() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for round in 0..200_000 {
        let len = (next() % 140) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // Half the time a Unix family, so the path forms get reached.
        if round % 2 == 0 && len >= 2 {
            b[..2].copy_from_slice(&1u16.to_ne_bytes());
        }
        if round % 7 == 0 && len >= 3 {
            b[2] = b'/';
        }
        match parse_unix(&b) {
            UnixName::Path(p) => {
                assert!(!p.is_empty() && p.len() <= SUN_LEN_MAX - 2 && !p.contains(&0), "{b:?}");
                assert_eq!(p[0], b[2]);
                assert!(len > 2 && len <= SUN_LEN_MAX);
            }
            UnixName::Abstract(a) => {
                assert_eq!(b[2], 0);
                assert_eq!(a.len(), len - 3);
            }
            UnixName::Invalid => assert!(len <= 2 || len > SUN_LEN_MAX || u16::from_ne_bytes([b[0], b[1]]) != 1),
        }
    }
}

/// Enforce is the default where the kernel supports the block; record only
/// when the switch says `record`; where the block can't run, the default
/// starts sessions without it (record, which never starts there).
#[test]
fn the_switch_and_paths() {
    for unset in [None, Some(""), Some("1"), Some("on"), Some("strict"), Some(" ON ")] {
        assert_eq!(switch_from(unset), Switch::Default, "{unset:?}");
        assert_eq!(mode_for(switch_from(unset), true), Some(Mode::Enforce), "{unset:?}: enforce is the default where supported");
        assert_eq!(mode_for(switch_from(unset), false), Some(Mode::Record), "{unset:?}: unsupported: the session starts without the block");
    }
    assert_eq!(mode_for(switch_from(Some(" Enforce ")), true), Some(Mode::Enforce));
    assert_eq!(mode_for(switch_from(Some("enforce")), false), Some(Mode::Enforce), "an explicit enforce stays enforce (sessions don't start)");
    for sup in [true, false] {
        assert_eq!(mode_for(switch_from(Some("record")), sup), Some(Mode::Record), "record only when asked for");
        assert_eq!(mode_for(switch_from(Some("RECORD")), sup), Some(Mode::Record));
    }
    for off in ["off", "0", "false", "no", "OFF"] {
        assert_eq!(mode_for(switch_from(Some(off)), true), None, "{off}");
    }
    assert_eq!(kernel_version("6.8.0-149-generic\n"), Some((6, 8)));
    assert_eq!(kernel_version("5.19.17"), Some((5, 19)));
    assert_eq!(kernel_version("x"), None);
    assert!(plain_absolute("/home/u/.k2/run/cells/s.sock"));
    for bad in ["rel/x", "/a/../b", "/a/./b", "/a//b", "", "/a\0b"] {
        assert!(!plain_absolute(bad), "{bad:?}");
    }
    let spec = BlockSpec { mode: Mode::Record, hook_sock: None, k2_uid: 1, tmp_dir: "/t".into(), log: "/l".into(), allow: vec![] };
    let j = serde_json::to_value(&spec).unwrap();
    assert_eq!(j["mode"], "record");
    assert!(j.get("hook_sock").is_none());
    assert!(j.get("allow").is_none(), "an empty allow list isn't written (an older helper reads the plan)");
    assert_eq!(serde_json::from_value::<BlockSpec>(j).unwrap(), spec);
    let spec = BlockSpec { allow: vec!["/run/user/1/ssh-agent.sock".into()], ..spec };
    assert_eq!(serde_json::from_value::<BlockSpec>(serde_json::to_value(&spec).unwrap()).unwrap(), spec);
}

/// The owner's allow list: exact plain paths; comments and blanks skipped;
/// the buses and K2's own folder never taken, with why.
#[test]
fn the_allow_list_takes_plain_paths_and_never_the_buses() {
    let home = std::path::Path::new("/home/u/.k2");
    let text = "# ssh-agent\n/run/user/1000/ssh-agent.sock  # mine\n\n/srv/app/api.sock\n/run/user/1000/ssh-agent.sock\n\
                /run/user/1000/bus\n/run/user/1000/systemd/private\n/run/systemd/private\n/run/dbus/system_bus_socket\n\
                /var/run/dbus/system_bus_socket\n/home/u/.k2/vault.sock\n/home/u/.k2\nrel.sock\n/a/../b\n";
    let (ok, never) = allow_entries(text, home, 1000);
    assert_eq!(ok, vec!["/run/user/1000/ssh-agent.sock".to_string(), "/srv/app/api.sock".to_string()], "exact paths, once each");
    let refused: Vec<&str> = never.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        refused,
        vec![
            "/run/user/1000/bus",
            "/run/user/1000/systemd/private",
            "/run/systemd/private",
            "/run/dbus/system_bus_socket",
            "/var/run/dbus/system_bus_socket",
            "/home/u/.k2/vault.sock",
            "/home/u/.k2",
            "rel.sock",
            "/a/../b",
        ]
    );
    assert!(never[0].1.contains("outside the fence"), "{never:?}");
    assert!(never[5].1.contains("own folder"), "{never:?}");
    // A bus is a bus by its kind, whoever's runtime folder it is in.
    assert!(never_allowed("/run/user/1001/bus", home, 1000).is_some_and(|w| w.contains("session bus")));
    // Container runtimes, tmux and screen, X11: never, each with why.
    for (p, why) in [
        ("/run/user/1000/podman/podman.sock", "container runtime"),
        ("/run/podman/podman.sock", "container runtime"),
        ("/run/user/1000/docker.sock", "container runtime"),
        ("/var/run/docker.sock", "container runtime"),
        ("/run/docker.sock", "container runtime"),
        ("/run/containerd/containerd.sock", "container runtime"),
        ("/run/user/1000/containerd/containerd.sock", "container runtime"),
        ("/tmp/tmux-1000/default", "multiplexer"),
        ("/tmp/tmux-1001/default", "multiplexer"),
        ("/run/user/1000/tmux-1000/default", "multiplexer"),
        ("/run/screen/S-u/123.pts-0.box", "multiplexer"),
        ("/home/u/.screen/123.pts-0.box", "multiplexer"),
        ("/tmp/.X11-unix/X0", "display server"),
        ("/run/systemd/resolve/io.systemd.Resolve", "session bus"),
        ("/var/run/systemd/private", "session bus"),
        ("/var/snap/lxd/common/lxd/unix.socket", "container runtime"),
        ("/var/lib/incus/unix.socket", "container runtime"),
        ("/run/incus/unix.socket", "container runtime"),
        ("/run/libvirt/libvirt-sock", "container runtime"),
        ("/run/user/1000/libvirt/libvirt-sock", "container runtime"),
        ("/run/user/1000/zellij/0.41.2/main", "multiplexer"),
        ("/run/user/1000/at-spi/bus_0", "display server"),
        ("/tmp/dbus-AbCdEf", "session bus"),
        ("/tmp/kitty-1000", "remote control"),
        ("/run/user/1000/wezterm/gui-sock-1234", "remote control"),
        ("/run/user/1000/vscode-ipc-1234.sock", "remote control"),
        ("/run/user/1000/emacs/server", "remote control"),
        ("/run/user/1000/nvim.1234.0", "remote control"),
        // By kind, not by name: a folder named for one fails closed.
        ("/srv/kittycat/api.sock", "remote control"),
    ] {
        let w = never_allowed(p, home, 1000).unwrap_or_else(|| panic!("{p} must never be allowed"));
        assert!(w.contains(why), "{p}: {w}");
    }
    let (ok, never) = allow_entries("/run/user/1000/podman/podman.sock\n", home, 1000);
    assert!(ok.is_empty(), "rootless podman's socket is refused: {ok:?}");
    assert!(never[0].1.contains("container runtime"), "{never:?}");
    // An ssh-agent stays allowable, and is named for the status's warning.
    for p in ["/tmp/ssh-XXXXabcd/agent.1234", "/run/user/1000/keyring/ssh", "/run/user/1000/gnupg/S.gpg-agent.ssh", "/run/user/1000/ssh-agent.socket"] {
        assert!(never_allowed(p, home, 1000).is_none(), "{p}");
        assert!(looks_like_ssh_agent(p), "{p}");
    }
    assert!(!looks_like_ssh_agent("/srv/app/api.sock"));
    let many: String = (0..ALLOW_MAX + 3).map(|i| format!("/s/{i}.sock\n")).collect();
    let (ok, never) = allow_entries(&many, home, 1000);
    assert_eq!((ok.len(), never.len()), (ALLOW_MAX, 3), "a cap on the list");
}

/// The status names the sockets the logs say were refused, per workspace.
#[test]
fn the_status_names_refused_sockets_from_the_logs() {
    let root = crate::test_env::short_tmp(format!("k2sbl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("ws1")).unwrap();
    std::fs::create_dir_all(root.join("ws2")).unwrap();
    std::fs::write(
        root.join("ws1").join(LOG_NAME),
        concat!(
            "{\"t\":\"2026-11-28T10:00:00.000Z\",\"event\":\"start\",\"mode\":\"enforce\"}\n",
            "{\"t\":\"2026-11-28T10:00:01.000Z\",\"pid\":5,\"call\":\"connect\",\"family\":\"unix\",\"path\":\"/run/user/1/bus\",\"verdict\":\"refuse\",\"mode\":\"enforce\",\"applied\":\"refused\",\"reason\":\"x\"}\n",
            "{\"t\":\"2026-11-28T10:00:02.000Z\",\"pid\":5,\"call\":\"connect\",\"family\":\"unix\",\"path\":\"/run/user/1/bus\",\"verdict\":\"refuse\",\"mode\":\"enforce\",\"applied\":\"refused\",\"reason\":\"x\"}\n",
            "{\"t\":\"2026-11-28T10:00:03.000Z\",\"pid\":5,\"call\":\"connect\",\"family\":\"unix\",\"path\":\"/h/.k2/run/s.sock\",\"verdict\":\"allow\",\"mode\":\"enforce\",\"applied\":\"allowed\",\"reason\":\"x\"}\n",
            "not json\n",
        ),
    )
    .unwrap();
    let r = refused_from_logs(&root);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!((r[0]["workspace"].as_str(), r[0]["path"].as_str(), r[0]["count"].as_u64()), (Some("ws1"), Some("/run/user/1/bus"), Some(2)));
    assert_eq!(r[0]["last"], "2026-11-28T10:00:02.000Z");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
mod paths {
    use super::super::supervisor::{Check, HookRule, Rules, TmpRule};
    use super::super::sys;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};

    fn rules(tmp: &Path, hook: Option<&Path>, uid: u32) -> Rules {
        let c = std::ffi::CString::new(tmp.to_str().unwrap()).unwrap();
        let dir = sys::open_resolved(libc::AT_FDCWD, &c, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let dev = sys::fstat(dir.as_raw_fd()).unwrap().st_dev;
        Rules {
            hook: hook.map(|h| HookRule { path: h.to_str().unwrap().as_bytes().to_vec(), uid }),
            tmp: Some(TmpRule { prefix: tmp.to_str().unwrap().as_bytes().to_vec(), dir, dev }),
            allow: Vec::new(),
        }
    }

    fn allowed(r: &Rules, p: &Path) -> Result<(), String> {
        match r.check(p.to_str().unwrap().as_bytes()) {
            Check::Allowed(..) => Ok(()),
            Check::Refused(why) => Err(why),
        }
    }

    /// The S4 forms, against real sockets: a link, `..`, a hard link, a
    /// file that isn't a socket, all refused; a real socket in the temp
    /// folder (also through a link that stays inside) allowed, and a
    /// connect through its `/proc/self/fd` name reaches it.
    #[test]
    fn the_temp_folder_rule_holds_on_a_real_folder() {
        let root: PathBuf = crate::test_env::short_tmp(format!("k2sb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (tmp, out) = (root.join("t"), root.join("o"));
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let tmp = std::fs::canonicalize(&tmp).unwrap();
        let out = std::fs::canonicalize(&out).unwrap();
        let _own = UnixListener::bind(tmp.join("sub/own.sock")).unwrap();
        let _bus = UnixListener::bind(out.join("bus")).unwrap();
        std::fs::write(tmp.join("plain"), "x").unwrap();
        std::os::unix::fs::symlink(out.join("bus"), tmp.join("link")).unwrap();
        std::os::unix::fs::symlink("sub/own.sock", tmp.join("inside")).unwrap();
        // An absolute link counts as leaving, even to a socket inside (what
        // openat2's RESOLVE_BENEATH does).
        std::os::unix::fs::symlink(tmp.join("sub/own.sock"), tmp.join("inside_abs")).unwrap();
        std::os::unix::fs::symlink(&out, tmp.join("dirlink")).unwrap();
        let r = rules(&tmp, None, 0);
        allowed(&r, &tmp.join("sub/own.sock")).expect("a real socket in its temp folder");
        allowed(&r, &tmp.join("inside")).expect("a link that stays inside");
        allowed(&r, &tmp.join("sub/../sub/own.sock")).expect(".. that stays inside");
        for (p, what) in [
            (tmp.join("link"), "a link out to another socket"),
            (tmp.join("inside_abs"), "an absolute link, even to a socket inside"),
            (tmp.join("dirlink/bus"), "a link to another folder on the way"),
            (tmp.join("../o/bus"), ".. out of the folder"),
            (tmp.join("sub/../../o/bus"), ".. out, deeper"),
            (tmp.join("plain"), "a file that isn't a socket"),
            (tmp.join("missing.sock"), "a name that isn't there"),
            (out.join("bus"), "a socket outside the folder"),
            (tmp.clone(), "the folder itself"),
        ] {
            let e = allowed(&r, &p).expect_err(what);
            println!("{what}: refused: {e}");
        }
        assert!(allowed(&r, Path::new("relative.sock")).is_err());
        // A hard link of a socket (the fenced agent can't make one across its
        // fence; one made inside has two names): refused.
        match std::fs::hard_link(tmp.join("sub/own.sock"), tmp.join("hard")) {
            Ok(()) => {
                let e = allowed(&r, &tmp.join("hard")).expect_err("a hard link");
                assert!(e.contains("names"), "{e}");
                let e = allowed(&r, &tmp.join("sub/own.sock")).expect_err("the original now has two names too");
                assert!(e.contains("names"), "{e}");
            }
            Err(e) => println!("this file system refused a hard link of a socket ({e}); that case wasn't checked here"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hook_rule_wants_its_exact_socket() {
        let root: PathBuf = crate::test_env::short_tmp(format!("k2sbh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cells")).unwrap();
        std::fs::create_dir_all(root.join("t")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let hook = root.join("cells/s.sock");
        let l = UnixListener::bind(&hook).unwrap();
        // SAFETY: no preconditions.
        let me = unsafe { libc::geteuid() };
        let r = rules(&root.join("t"), Some(hook.as_path()), me);
        allowed(&r, &hook).expect("its own hook socket");
        // Connecting through the checked handle reaches the same listener.
        let Check::Allowed(fd, _) = r.check(hook.to_str().unwrap().as_bytes()) else { panic!("allowed above") };
        let s = std::os::unix::net::UnixStream::connect(format!("/proc/self/fd/{}", fd.as_raw_fd())).expect("connect through /proc/self/fd");
        let (peer, _) = l.accept().unwrap();
        drop((s, peer));
        // Another owner, a link on the way, a non-socket, a near miss.
        let other = rules(&root.join("t"), Some(hook.as_path()), me + 1);
        assert!(allowed(&other, &hook).unwrap_err().contains("uid"));
        std::os::unix::fs::symlink(root.join("cells"), root.join("cl")).unwrap();
        let via_link = root.join("cl/s.sock");
        let r2 = rules(&root.join("t"), Some(via_link.as_path()), me);
        assert!(allowed(&r2, &via_link).unwrap_err().contains("link"), "a link on the way");
        std::fs::remove_file(&hook).unwrap();
        std::fs::write(&hook, "x").unwrap();
        assert!(allowed(&r, &hook).unwrap_err().contains("socket"));
        assert!(allowed(&r, &root.join("cells/s.sock2")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An allowed socket: only its exact path, a real socket, no link on
    /// the way; connecting through the checked handle reaches it.
    /// The owner's list read from disk: an entry reached through a link to
    /// K2's home is refused by its real path.
    #[test]
    fn the_allow_list_on_disk_judges_real_paths() {
        let root: PathBuf = crate::test_env::short_tmp(format!("k2sbr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let k2 = root.join("k2");
        let ws = k2.join("agents/w1");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(root.join("srv")).unwrap();
        std::os::unix::fs::symlink(&k2, root.join("alias")).unwrap();
        let text = format!("{}\n{}\n", root.join("alias/vault.sock").display(), root.join("srv/api.sock").display());
        std::fs::write(ws.join(super::super::ALLOW_NAME), text).unwrap();
        let (ok, never) = super::super::allow_list(&ws, &k2, 1000);
        assert_eq!(ok, vec![root.join("srv/api.sock").display().to_string()], "{never:?}");
        assert_eq!(never.len(), 1, "{never:?}");
        assert!(never[0].1.contains("real path"), "{never:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_allow_rule_takes_its_exact_socket() {
        let root: PathBuf = crate::test_env::short_tmp(format!("k2sba-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("t")).unwrap();
        std::fs::create_dir_all(root.join("o/sub")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let agent = root.join("o/sub/agent.sock");
        let l = UnixListener::bind(&agent).unwrap();
        let _other = UnixListener::bind(root.join("o/sub/other.sock")).unwrap();
        std::os::unix::fs::symlink(root.join("o"), root.join("ol")).unwrap();
        let mut r = rules(&root.join("t"), None, 0);
        assert!(allowed(&r, &agent).is_err(), "not allowed before it is listed");
        r.allow = vec![agent.to_str().unwrap().as_bytes().to_vec(), root.join("ol/sub/other.sock").to_str().unwrap().as_bytes().to_vec()];
        allowed(&r, &agent).expect("the listed socket");
        let Check::Allowed(fd, why) = r.check(agent.to_str().unwrap().as_bytes()) else { panic!("allowed above") };
        assert!(why.contains("owner allows"), "{why}");
        let s = std::os::unix::net::UnixStream::connect(format!("/proc/self/fd/{}", fd.as_raw_fd())).expect("connect through /proc/self/fd");
        let (peer, _) = l.accept().unwrap();
        drop((s, peer));
        assert!(allowed(&r, &root.join("o/sub/other.sock")).is_err(), "a neighbour isn't listed");
        assert!(allowed(&r, &root.join("ol/sub/other.sock")).unwrap_err().contains("link"), "a listed path through a link");
        // A listed socket with a second name (a hard link): refused.
        match std::fs::hard_link(&agent, root.join("o/sub/hard")) {
            Ok(()) => assert!(allowed(&r, &agent).unwrap_err().contains("names"), "a hard link"),
            Err(e) => panic!("hard link of a socket on this file system: {e}"),
        }
        std::fs::remove_file(root.join("o/sub/hard")).unwrap();
        std::fs::remove_file(&agent).unwrap();
        std::fs::write(&agent, "x").unwrap();
        assert!(allowed(&r, &agent).unwrap_err().contains("socket"), "a listed path that isn't a socket");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The walk used where `openat2` is missing gives the same answers as
    /// `openat2` for the forms the rule meets.
    #[test]
    fn the_walk_resolves_as_openat2_does() {
        let root: PathBuf = crate::test_env::short_tmp(format!("k2sbw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("t/sub")).unwrap();
        std::fs::create_dir_all(root.join("o")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        std::fs::write(root.join("t/sub/f"), "x").unwrap();
        std::fs::write(root.join("o/g"), "y").unwrap();
        std::os::unix::fs::symlink("sub/f", root.join("t/rel")).unwrap();
        std::os::unix::fs::symlink(root.join("o/g"), root.join("t/abs")).unwrap();
        std::os::unix::fs::symlink("../o/g", root.join("t/up")).unwrap();
        std::os::unix::fs::symlink("loop", root.join("t/loop")).unwrap();
        let c = std::ffi::CString::new(root.join("t").to_str().unwrap()).unwrap();
        let t = sys::walk(libc::AT_FDCWD, c.as_bytes(), libc::O_PATH | libc::O_DIRECTORY, 0).unwrap();
        let beneath = sys::RESOLVE_BENEATH | sys::RESOLVE_NO_MAGICLINKS;
        let ino = |p: &Path| std::fs::metadata(p).map(|m| std::os::unix::fs::MetadataExt::ino(&m)).unwrap();
        let got = |rel: &str, resolve: u64| -> Result<u64, i32> {
            let via_walk = sys::walk(t.as_raw_fd(), rel.as_bytes(), libc::O_PATH, resolve).map(|fd| sys::fstat(fd.as_raw_fd()).unwrap().st_ino);
            let rc = std::ffi::CString::new(rel).unwrap();
            let via_kernel = sys::openat2(t.as_raw_fd(), &rc, libc::O_PATH | libc::O_CLOEXEC, resolve).map(|fd| sys::fstat(fd.as_raw_fd()).unwrap().st_ino);
            if let Err(e) = &via_kernel {
                if e.raw_os_error() != Some(libc::ENOSYS) {
                    assert_eq!(via_walk.as_ref().map_err(|e| e.raw_os_error()), via_kernel.as_ref().map_err(|e| e.raw_os_error()), "{rel} {resolve:#x}: the walk and openat2 differ");
                }
            } else {
                assert_eq!(via_walk.as_ref().ok(), via_kernel.as_ref().ok(), "{rel}: the walk and openat2 differ");
            }
            via_walk.map_err(|e| e.raw_os_error().unwrap())
        };
        let f = ino(&root.join("t/sub/f"));
        assert_eq!(got("sub/f", beneath), Ok(f));
        assert_eq!(got("rel", beneath), Ok(f), "a link that stays inside");
        assert_eq!(got("sub/../sub/f", beneath), Ok(f));
        assert_eq!(got("abs", beneath), Err(libc::EXDEV), "an absolute link");
        assert_eq!(got("up", beneath), Err(libc::EXDEV), "a link out by ..");
        assert_eq!(got("../o/g", beneath), Err(libc::EXDEV), ".. out");
        assert_eq!(got("loop", beneath), Err(libc::ELOOP), "a link loop");
        assert_eq!(got("rel", sys::RESOLVE_NO_SYMLINKS), Err(libc::ELOOP), "no links at all");
        assert_eq!(got("sub/f/x", beneath), Err(libc::ENOTDIR));
        assert_eq!(got("missing", beneath), Err(libc::ENOENT));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Rulings 2 and 7: a box without what the block needs says so in
/// /boot-status; Yama scope 2 or 3 stops the block, 0 and 1 don't.
#[test]
fn the_status_says_when_the_block_is_not_running() {
    assert_eq!(yama_refusal(None), None);
    assert_eq!(yama_refusal(Some(0)), None);
    assert_eq!(yama_refusal(Some(1)), None);
    for s in [2, 3] {
        assert!(yama_refusal(Some(s)).unwrap().contains(&format!("ptrace_scope is {s}")));
    }
    // The default: enforce where the kernel runs the block.
    let on = status_for(None, Ok(()), Some(1));
    assert_eq!((on["running"].as_bool(), on["mode"].as_str(), on["kernel"].as_str(), on["blocking"].as_bool()), (Some(true), Some("enforce"), Some("ok"), Some(true)), "{on}");
    assert!(on["warning"].is_null(), "{on}");
    assert!(on["switch"].as_str().unwrap().contains("unset"), "{on}");
    // Record only when asked for, with a warning while it records.
    let rec = status_for(Some("record"), Ok(()), Some(1));
    assert_eq!((rec["mode"].as_str(), rec["blocking"].as_bool()), (Some("record"), Some(false)), "{rec}");
    assert!(rec["state"].as_str().unwrap().contains("nothing is refused"), "{rec}");
    assert!(rec["warning"].as_str().unwrap().contains("only records"), "{rec}");
    // A box that can't run it: said plainly, and sessions still start.
    let why = yama_refusal(Some(2)).unwrap();
    let un = status_for(None, Err(why.clone()), Some(2));
    assert_eq!((un["running"].as_bool(), un["blocking"].as_bool()), (Some(false), Some(false)), "{un}");
    assert!(un["state"].as_str().unwrap().starts_with(NOT_BLOCKED) && un["state"].as_str().unwrap().contains("run without"), "{un}");
    assert!(un["warning"].as_str().unwrap().starts_with(NOT_BLOCKED), "{un}");
    assert_eq!(un["yamaPtraceScope"].as_u64(), Some(2));
    let enf = status_for(Some("enforce"), Err("kernel 5.15: the Unix-socket block needs 5.19 or later".into()), None);
    assert!(enf["state"].as_str().unwrap().contains("don't start"), "{enf}");
    assert_eq!(enf["switch"], "K2_AGENT_SOCKBLOCK=enforce");
    let off = status_for(Some("off"), Ok(()), None);
    assert_eq!((off["running"].as_bool(), off["mode"].as_str()), (Some(false), Some("off")));
    assert!(off["warning"].as_str().unwrap().contains("off"), "{off}");
}

/// K3: past its cap the pool queues (a blocking connect waits), it never
/// turns a job away while a thread exists, and every job runs.
#[cfg(target_os = "linux")]
#[test]
fn the_pool_queues_past_its_cap() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    let pool = super::supervisor::Pool::new(2);
    let gate = Arc::new(Barrier::new(3));
    let (busy, done) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let peak = Arc::new(AtomicUsize::new(0));
    for i in 0..10 {
        let (gate, busy, done, peak) = (gate.clone(), busy.clone(), done.clone(), peak.clone());
        let job: Box<dyn FnOnce() + Send> = Box::new(move || {
            let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            if i < 2 {
                // The first two hold both threads until the test lets go.
                gate.wait();
            }
            busy.fetch_sub(1, Ordering::SeqCst);
            done.fetch_add(1, Ordering::SeqCst);
        });
        assert!(pool.submit(job).is_ok(), "job {i} was turned away");
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(done.load(Ordering::SeqCst), 0, "the queued jobs wait while both threads are held");
    gate.wait();
    let t = std::time::Instant::now();
    while done.load(Ordering::SeqCst) < 10 {
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "only {} of 10 ran", done.load(Ordering::SeqCst));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(peak.load(Ordering::SeqCst) <= 2, "never more than the cap at once: {}", peak.load(Ordering::SeqCst));
}
