//! A K2 run by a systemd user unit (`install-daemon.sh` writes one at
//! `~/.config/systemd/user/k2-daemon.service`): `--from-k2` refuses it in
//! 0.47.6 and says what to do, instead of "there is no system unit".
//!
//! Why it isn't moved yet: the move would have to drive the user's own
//! systemd manager (`systemctl --user` as that user, which needs the
//! manager running: linger, or a login), read and write the unit and its
//! drop-ins under the user's home as that user, restart the daemon there
//! and wait, and put all of it back on `--back-to-k2`, with root never
//! running anything from a folder the user may write. Each of those is a
//! new privileged path through this code, and none of it can be shown end
//! to end in the move's e2e (it plays a system manager). A user unit's K2
//! keeps working on the last K2, and K5's apps connect to it.
//!
//! Root only looks at names here (`lstat` of the unit's path under each
//! home in the user database); it reads nothing in those homes.

use super::{run_root, Ctx, CLI, PRODUCT, SERVER_FROM};
use std::path::{Path, PathBuf};

/// The user-unit names K2's installers wrote (and K2SO's before them).
pub(super) const UNIT_NAMES: [&str; 2] = ["k2-daemon.service", "k2so-daemon.service"];

/// Each account's home from `getent passwd`'s lines: not root's (uid 0),
/// an absolute path, not `/`.
pub(super) fn homes_in(passwd: &str) -> Vec<PathBuf> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 || f[2] == "0" || f[2].parse::<u32>().is_err() {
                return None;
            }
            let home = Path::new(f[5]);
            (home.is_absolute() && f[5] != "/").then(|| home.to_path_buf())
        })
        .collect()
}

/// The user units for K2's daemon under `homes`.
pub(super) fn units_under(homes: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for h in homes {
        for name in UNIT_NAMES {
            let p = h.join(".config").join("systemd").join("user").join(name);
            if std::fs::symlink_metadata(&p).is_ok() && !found.contains(&p) {
                found.push(p);
            }
        }
    }
    found
}

/// The user units for K2's daemon on this computer (every home in the
/// user database) that are live ([`state`]): a stale file is no K2.
pub(super) fn find(ctx: &Ctx) -> Vec<PathBuf> {
    let r = run_root(ctx, "getent", &["passwd"]);
    if !r.ok {
        return Vec::new();
    }
    let homes = homes_in(&r.text());
    units_under(&homes)
        .into_iter()
        .filter(|p| p.parent().and_then(Path::parent).and_then(Path::parent).and_then(Path::parent).is_some_and(|home| state(ctx, home, None, p).is_live()))
        .collect()
}

/// Whether a user unit would run K2's daemon: enabled (an entry for it in
/// a `*.wants` or `*.requires` folder of the user's units: the user's manager starts it,
/// at login or with linger) or running now (a process in that unit under
/// the user's manager). A file that is neither is stale: an old install's
/// leftover, which the move leaves where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UnitState {
    Stale,
    /// Why it is live (the lines name it).
    Live(String),
}

impl UnitState {
    pub(super) fn is_live(&self) -> bool {
        matches!(self, UnitState::Live(_))
    }
}

/// The state of the user unit file `unit` under `home` (root looks at names
/// only: the `*.wants` and `*.requires` folders' entries, and every process's cgroup line in
/// /proc, or the test stand-in's). `uid`: the user's, when known, so only
/// that user's manager counts.
pub(super) fn state(ctx: &Ctx, home: &Path, uid: Option<u32>, unit: &Path) -> UnitState {
    let Some(name) = unit.file_name() else { return UnitState::Stale };
    let units = home.join(".config").join("systemd").join("user");
    if let Ok(dirs) = std::fs::read_dir(&units) {
        for d in dirs.flatten() {
            let wants = d.path();
            if wants.extension().is_some_and(|e| e == "wants" || e == "requires") && std::fs::symlink_metadata(wants.join(name)).is_ok() {
                return UnitState::Live(format!("enabled ({})", wants.join(name).display()));
            }
        }
    }
    let name = name.to_string_lossy();
    if let Ok(procs) = std::fs::read_dir(ctx.at("proc")) {
        for p in procs.flatten() {
            let pid = p.file_name().to_string_lossy().into_owned();
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(cg) = std::fs::read_to_string(p.path().join("cgroup")) else { continue };
            if cgroup_runs_user_unit(&cg, uid, &name) {
                return UnitState::Live(format!("running (pid {pid})"));
            }
        }
    }
    UnitState::Stale
}

/// Whether a process's cgroup text puts it in the user unit `unit` under a
/// user's manager (`.../user@<uid>.service/.../<unit>`), that user's when
/// `uid` is given.
pub(super) fn cgroup_runs_user_unit(cgroup: &str, uid: Option<u32>, unit: &str) -> bool {
    cgroup.lines().filter_map(|l| l.split_once("::").map(|(_, p)| p).or_else(|| l.split_once(":name=systemd:").map(|(_, p)| p))).any(|path| {
        let mut parts = path.split('/');
        let under_manager = parts.by_ref().any(|seg| match seg.strip_prefix("user@").and_then(|s| s.strip_suffix(".service")) {
            Some(u) => uid.is_none_or(|want| u == want.to_string()),
            None => false,
        });
        under_manager && parts.any(|seg| seg == unit)
    })
}

/// The refusal, naming each user unit found and the system unit asked for.
pub(super) fn lines(found: &[PathBuf], unit: &str) -> Vec<String> {
    let shown: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
    vec![
        format!("K2 runs here from a systemd user unit ({}), as install-daemon.sh sets it up; there is no system unit {unit}.", shown.join(", ")),
        "In this release --from-k2 moves a server run by a system unit only (provision-k2-server.sh's layout). Moving a user unit isn't built yet.".to_string(),
        format!("Next step: none now. Keep this server on K2 ({SERVER_FROM} or newer): it keeps working, and {PRODUCT} apps connect to it. Nothing was changed."),
        format!("For the last K2: in the K2 app, connected to this server, Settings, General, Check for updates, Upgrade server; or run K2's install-daemon.sh again as the daemon's user. More: {CLI} study server-move (UPDATE K2; A K2 RUN BY A USER UNIT)."),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx(root: &Path) -> Ctx {
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        Ctx { root: root.to_path_buf(), test: true, me, path: super::super::FIXED_PATH.into() }
    }

    /// A stale file (neither enabled nor running) is no K2; an enabled one
    /// and a running one are, and say why.
    #[test]
    fn only_an_enabled_or_running_user_unit_counts() {
        let d = std::env::temp_dir().join(format!("k5-move-user-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home/k2");
        let units = home.join(".config/systemd/user");
        std::fs::create_dir_all(&units).expect("mkdir");
        let unit = units.join("k2-daemon.service");
        std::fs::write(&unit, b"[Service]\n").expect("write");
        let ctx = test_ctx(&d);
        assert_eq!(state(&ctx, &home, Some(1001), &unit), UnitState::Stale, "a July leftover, disabled and inactive");
        // Enabled: an entry in a *.wants folder.
        std::fs::create_dir_all(units.join("default.target.wants")).expect("mkdir");
        std::os::unix::fs::symlink(&unit, units.join("default.target.wants/k2-daemon.service")).expect("link");
        assert!(matches!(state(&ctx, &home, Some(1001), &unit), UnitState::Live(w) if w.starts_with("enabled")));
        std::fs::remove_file(units.join("default.target.wants/k2-daemon.service")).expect("rm");
        // Or a *.requires folder.
        std::fs::create_dir_all(units.join("default.target.requires")).expect("mkdir");
        std::os::unix::fs::symlink(&unit, units.join("default.target.requires/k2-daemon.service")).expect("link");
        assert!(matches!(state(&ctx, &home, Some(1001), &unit), UnitState::Live(w) if w.starts_with("enabled")), "a *.requires entry");
        std::fs::remove_file(units.join("default.target.requires/k2-daemon.service")).expect("rm");
        // Running: a process in the unit under that user's manager.
        std::fs::create_dir_all(d.join("proc/4242")).expect("mkdir");
        std::fs::write(d.join("proc/4242/cgroup"), b"0::/user.slice/user-1001.slice/user@1001.service/app.slice/k2-daemon.service\n").expect("write");
        assert!(matches!(state(&ctx, &home, Some(1001), &unit), UnitState::Live(w) if w == "running (pid 4242)"));
        assert_eq!(state(&ctx, &home, Some(1002), &unit), UnitState::Stale, "another user's manager");
        std::fs::remove_dir_all(&d).expect("clean up");
        // The system unit's cgroup is no user unit.
        assert!(!cgroup_runs_user_unit("0::/system.slice/k2-daemon.service\n", None, "k2-daemon.service"));
        assert!(cgroup_runs_user_unit("12:name=systemd:/user.slice/user-7.slice/user@7.service/k2-daemon.service\n", Some(7), "k2-daemon.service"));
    }

    #[test]
    fn homes_come_from_every_account_but_root() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\nk2:x:1001:1001::/home/k2:/bin/sh\nnobody:x:65534:65534::/:/usr/sbin/nologin\nodd:x:12:12::rel/home:/bin/sh\nbad:x:zz:1::/home/bad:/bin/sh\nshort:x:1\n";
        assert_eq!(homes_in(passwd), vec![PathBuf::from("/home/k2")]);
    }

    #[test]
    fn a_user_unit_is_found_by_its_name_and_named_in_the_refusal() {
        let d = std::env::temp_dir().join(format!("k5-move-user-units-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(a.join(".config/systemd/user")).expect("mkdir");
        std::fs::create_dir_all(&b).expect("mkdir");
        assert!(units_under(&[a.clone(), b.clone()]).is_empty(), "no unit yet");
        let unit = a.join(".config/systemd/user/k2-daemon.service");
        std::fs::write(&unit, b"[Service]\n").expect("write");
        assert_eq!(units_under(&[a.clone(), b.clone(), a.clone()]), vec![unit.clone()]);
        let l = lines(std::slice::from_ref(&unit), "k2-daemon.service");
        assert!(l[0].contains(&unit.display().to_string()) && l[0].contains("systemd user unit"), "{l:?}");
        assert!(l[1].contains("system unit only"), "{l:?}");
        assert!(l[2].starts_with("Next step:") && l[2].ends_with("Nothing was changed."), "{l:?}");
        assert!(l[2].contains(SERVER_FROM), "{l:?}");
        assert!(l[3].contains("Upgrade server") && l[3].contains("install-daemon.sh") && !l.join(" ").contains("k2 update"), "{l:?}");
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
