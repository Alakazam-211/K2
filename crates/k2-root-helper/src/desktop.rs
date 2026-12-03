//! `desktop packages install` (protocol 16, `namespaces.desktop`): the
//! Linux virtual desktop's distro packages (`prd-linux-virtual-desktop-v1`
//! §2.6, L5; LD-13). Daemon-only: the daemon asks on an Owner's yes.
//!
//! - The names come from [`k2_root_proto::desktop::DESKTOP_PACKAGES`],
//!   picked by the box's package manager; argv carries none.
//! - apt: `--no-install-recommends --no-upgrade`, simulated first; any
//!   `Remv` line is a refusal and nothing is installed.
//! - pacman: `-S --needed` (`--print` first for the list); with
//!   `--noconfirm` a conflict's "remove?" takes its default, no, and the
//!   install stops.
//! - dnf: no list until Fedora's names are checked; refused with the
//!   manual text, nothing installed.
//! - Refused below [`DESKTOP_MIN_FREE_BYTES`] on `/` or `/var`.
//!
//! `desktop x11-dir` (protocol 25, `namespaces.x11dir`): `/tmp/.X11-unix`
//! made when it is missing ([`x11_dir`]). Daemon-only, no argv, no stdin.

use std::ffi::OsStr;

use k2_root_proto::apps::{gib, APT_GET, ENV, FREE_CHECK_PATHS, PACMAN};
use k2_root_proto::desktop::{
    apt_sim_installs, apt_sim_removals, manual_command, packages_for, APT_LOCK_WAIT_SECS,
    DESKTOP_MIN_FREE_BYTES, ICEWM_SESSION, OPENBOX, X11_SOCKET_DIR, X11_SOCKET_DIR_MODE, XVFB,
};
use serde_json::{json, Value as J};

use crate::apps::{exists, package_manager, pm_name, Pm};
use crate::ctx::{Ctx, Fail, HResult, KindStr};
use crate::fsx::{self, Kind};
use crate::mail::split;

fn disk_floor(ctx: &Ctx) -> HResult<()> {
    let low: Vec<String> = FREE_CHECK_PATHS
        .iter()
        .filter_map(|p| (ctx.free_bytes)(&ctx.p(p)).ok().map(|b| (*p, b)))
        .filter(|(_, b)| *b < DESKTOP_MIN_FREE_BYTES)
        .map(|(p, b)| format!("{} free on {p}", gib(b)))
        .collect();
    if low.is_empty() {
        return Ok(());
    }
    Err(Fail::state(format!(
        "low_disk: {}; the desktop packages need {} free on {} first (nothing changed: free some space, then try again)",
        low.join(", "),
        gib(DESKTOP_MIN_FREE_BYTES),
        FREE_CHECK_PATHS.join(" and ")
    )))
}

/// Runs the install; answers what the package manager said it would add.
fn install(ctx: &Ctx, pm: Pm, pkgs: &[&str]) -> HResult<Vec<String>> {
    Ok(match pm {
        Pm::Apt => {
            let fe = "DEBIAN_FRONTEND=noninteractive";
            let lock = format!("DPkg::Lock::Timeout={APT_LOCK_WAIT_SECS}");
            ctx.run_ok(ENV, &[fe, APT_GET, "update", "-q", "-o", &lock], None)?;
            let opts = [
                "-q",
                "--no-install-recommends",
                "--no-upgrade",
                "-o",
                lock.as_str(),
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
            ];
            let mut sim = vec![fe, APT_GET, "install", "-s"];
            sim.extend_from_slice(&opts);
            sim.extend_from_slice(pkgs);
            let out = ctx.run_ok(ENV, &sim, None)?;
            let text = String::from_utf8_lossy(&out.stdout);
            let removes = apt_sim_removals(&text);
            if !removes.is_empty() {
                return Err(Fail::state(format!(
                    "apt_would_remove: installing {} would remove {}; the root helper never removes packages (nothing changed)",
                    pkgs.join(" "),
                    removes.join(" ")
                )));
            }
            let added = apt_sim_installs(&text);
            let mut a = vec![fe, APT_GET, "install", "-y"];
            a.extend_from_slice(&opts);
            a.extend_from_slice(pkgs);
            ctx.run_ok(ENV, &a, None)?;
            added
        }
        Pm::Pacman => {
            let mut p = vec!["-S", "--needed", "--print", "--print-format", "%n"];
            p.extend_from_slice(pkgs);
            let out = ctx.run_ok(PACMAN, &p, None)?;
            let added = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            let mut a = vec!["-S", "--needed", "--noconfirm"];
            a.extend_from_slice(pkgs);
            ctx.run_ok(PACMAN, &a, None)?;
            added
        }
        // packages_install refuses dnf before this (no checked list).
        Pm::Dnf => return Err(Fail::state("no_package_list: dnf (nothing was installed)")),
    })
}

pub fn packages_install(ctx: &Ctx) -> HResult<J> {
    let pm = package_manager(ctx).ok_or_else(|| {
        Fail::state(format!(
            "no_package_manager: the root helper knows the desktop packages for apt, pacman and dnf, and this server has none of them, so nothing was installed. {}",
            manual_command(None)
        ))
    })?;
    let pkgs = packages_for(pm_name(pm)).ok_or_else(|| {
        Fail::state(format!(
            "no_package_list: the root helper has no checked desktop package list for {} yet, so nothing was installed. {}",
            pm_name(pm),
            manual_command(Some(pm_name(pm)))
        ))
    })?;
    disk_floor(ctx)?;
    let added = install(ctx, pm, pkgs)?;
    if !exists(ctx, XVFB) {
        return Err(Fail::state(format!(
            "xvfb_missing: {} finished, but {XVFB} isn't there. Install it by hand: {}",
            pm_name(pm),
            manual_command(Some(pm_name(pm)))
        )));
    }
    let wm = if exists(ctx, ICEWM_SESSION) {
        "icewm"
    } else if exists(ctx, OPENBOX) {
        "openbox"
    } else {
        return Err(Fail::state(format!(
            "window_manager_missing: {} finished, but neither {ICEWM_SESSION} nor {OPENBOX} is there. Install IceWM by hand: {}",
            pm_name(pm),
            manual_command(Some(pm_name(pm)))
        )));
    };
    Ok(json!({
        "packageManager": pm_name(pm),
        "requested": pkgs,
        "added": added,
        "xvfb": true,
        "windowManager": wm,
    }))
}

// ── desktop x11-dir (protocol 25) ─────────────────────────────────────

/// Make [`X11_SOCKET_DIR`] when it is missing: `{"result": "created"}`,
/// or `{"result": "present"}` when a root folder with mode 1777 is
/// already there (an administrator's, or systemd-tmpfiles' at boot).
///
/// - The path is compiled in; argv carries nothing.
/// - `/tmp` is opened without following a link and must be root's with
///   the sticky bit, so once root's folder is in it no other account can
///   rename or remove it between the steps below.
/// - Anything else at the path (a link, a file, another account's
///   folder, a root folder with another mode) is refused and left alone:
///   root never follows, changes or removes what someone else put there.
/// - The folder is made `0700`, opened without following a link, given
///   to root:root, then set to 1777, so it is never open to others before
///   it is root's.
/// - Made by someone else between the look and the `mkdir`: looked at
///   again, under the same rules.
pub fn x11_dir(ctx: &Ctx) -> HResult<J> {
    let (parent, name) = split(X11_SOCKET_DIR);
    let name = OsStr::new(name);
    let tmp = ctx.dir(parent).map_err(|e| {
        let why = e.kind_str();
        Fail::state(format!("refused: {parent}: {} (nothing changed)", why.strip_prefix("refused: ").unwrap_or(&why)))
    })?;
    let st = tmp.stat_self().map_err(|e| Fail::io_err("stat /tmp", e))?;
    check_tmp(st.st_uid, fsx::mode(&st), ctx.root_uid)?;
    for _ in 0..2 {
        if let Some(found) = tmp.lstat(name).map_err(|e| Fail::io_err("stat /tmp/.X11-unix", e))? {
            check_existing(fsx::kind_of(fsx::mode(&found)), found.st_uid, fsx::mode(&found), ctx.root_uid)?;
            return Ok(json!({ "result": "present" }));
        }
        match tmp.mkdir(name, 0o700) {
            Ok(()) => {
                finish(ctx, &tmp, name)?;
                return Ok(json!({ "result": "created" }));
            }
            // Someone made it since the look: look again.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Fail::io_err("make /tmp/.X11-unix", e)),
        }
    }
    Err(Fail::state("refused: /tmp/.X11-unix appeared and went again while the helper looked (nothing changed)"))
}

/// The folder this call just made: root's, then 1777.
fn finish(ctx: &Ctx, tmp: &fsx::Dir, name: &OsStr) -> HResult<()> {
    let d = tmp.sub(name).map_err(|e| Fail::io_err("open /tmp/.X11-unix", e))?;
    let st = d.stat_self().map_err(|e| Fail::io_err("stat /tmp/.X11-unix", e))?;
    if st.st_uid != ctx.root_uid {
        return Err(Fail::state(format!("refused: the new /tmp/.X11-unix belongs to uid {}, not root", st.st_uid)));
    }
    if let Some((uid, gid)) = ctx.root_owner() {
        d.fchown(uid, gid).map_err(|e| Fail::io_err("chown /tmp/.X11-unix", e))?;
    }
    d.fchmod(X11_SOCKET_DIR_MODE).map_err(|e| Fail::io_err("chmod /tmp/.X11-unix", e))?;
    d.fsync().map_err(|e| Fail::io_err("fsync /tmp/.X11-unix", e))?;
    tmp.fsync().map_err(|e| Fail::io_err("fsync /tmp", e))?;
    Ok(())
}

/// `/tmp` itself: root's, with the sticky bit (no other account may move
/// root's folder out of it).
pub(crate) fn check_tmp(uid: u32, mode: u32, root_uid: u32) -> HResult<()> {
    if uid != root_uid {
        return Err(Fail::state("refused: /tmp is not root-owned (nothing changed)"));
    }
    if mode & 0o1000 == 0 {
        return Err(Fail::state("refused: /tmp has no sticky bit (nothing changed)"));
    }
    Ok(())
}

/// What is already at `/tmp/.X11-unix`: only a root folder with mode 1777
/// is right. Everything else is refused and left alone.
pub(crate) fn check_existing(kind: Kind, uid: u32, mode: u32, root_uid: u32) -> HResult<()> {
    match kind {
        Kind::Dir => {}
        Kind::Symlink => return Err(Fail::state("refused: /tmp/.X11-unix is a symlink (left alone)")),
        _ => return Err(Fail::state("refused: /tmp/.X11-unix is not a folder (left alone)")),
    }
    if uid != root_uid {
        return Err(Fail::state(format!("refused: /tmp/.X11-unix belongs to uid {uid}, not root (left alone)")));
    }
    let m = mode & 0o7777;
    if m != X11_SOCKET_DIR_MODE {
        return Err(Fail::state(format!("refused: /tmp/.X11-unix is root's with mode {m:o}, not 1777 (left alone)")));
    }
    Ok(())
}
