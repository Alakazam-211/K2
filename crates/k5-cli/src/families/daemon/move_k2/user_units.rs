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
/// user database).
pub(super) fn find(ctx: &Ctx) -> Vec<PathBuf> {
    let r = run_root(ctx, "getent", &["passwd"]);
    if !r.ok {
        return Vec::new();
    }
    units_under(&homes_in(&r.text()))
}

/// The refusal, naming each user unit found and the system unit asked for.
pub(super) fn lines(found: &[PathBuf], unit: &str) -> Vec<String> {
    let shown: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
    vec![
        format!("K2 runs here from a systemd user unit ({}), as install-daemon.sh sets it up; there is no system unit {unit}.", shown.join(", ")),
        "In this release --from-k2 moves a server run by a system unit only (provision-k2-server.sh's layout). Moving a user unit isn't built yet.".to_string(),
        format!("Next step: none now. Keep this server on K2 ({SERVER_FROM} or newer; k2 update brings the last K2): it keeps working, and {PRODUCT} apps connect to it. Nothing was changed."),
        format!("More: {CLI} study server-move (A K2 run by a user unit)."),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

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
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
