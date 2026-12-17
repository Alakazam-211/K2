//! The move's backup, made before anything on the server changes: the
//! binaries, the unit and its drop-ins, the root helper, `daemon.toml` and
//! the commands (root only), a copy of every database, the tunnel
//! certificate and key, and last `move.json`, which says where each came
//! from.
//!
//! A backup that fails leaves nothing behind: the folder is this run's own
//! (it was made new), so all of it is deleted, with every folder above it
//! that this run made, and the lines say what is left and whether K2 still
//! answers. Nothing else is ever deleted.

use super::commands::{self, Plan};
use super::stores::{self, Store};
use super::{boot_status, gateways, interrupt, jstr, move_json, read_plain, root_replace, say, sha_hex, space, tunnel_files, write_new, Ctx, Step, Unit, User, BACKUP_BASE, DAEMON_TOML_REL, MOVE_JSON};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// What the backup saves, and where.
pub(super) struct Job<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) user: &'a User,
    pub(super) unit: &'a Unit,
    pub(super) k2_home: &'a Path,
    pub(super) backup: &'a Path,
    pub(super) old_daemon: Option<&'a [u8]>,
    pub(super) k5cli_path: &'a Path,
    pub(super) old_k5: Option<&'a [u8]>,
    pub(super) helper_path: &'a Path,
    pub(super) old_helper: Option<&'a [u8]>,
    pub(super) cmds: &'a Plan,
    pub(super) dbs: &'a [Store],
    pub(super) k2_version: &'a str,
    pub(super) k5_version: &'a str,
    pub(super) added_dropin: Option<&'a str>,
    pub(super) backup_done: Option<&'a str>,
    pub(super) ignored_units: &'a [String],
}

/// Takes the backup: the skin gateways `move.json` recorded. On a failure
/// everything this run made is deleted, and the lines say so.
pub(super) fn take(j: &Job) -> Step<Vec<gateways::Gateway>> {
    let mut made: Vec<PathBuf> = Vec::new();
    write_all(j, &mut made).map_err(|why| {
        let left = undo(&made, j.backup);
        failed_lines(why, made.iter().any(|m| m == j.backup).then_some(j.backup), &left, &boot_status(&j.user.home).map(|(v, p, _, _)| format!("{p} {v}")), &j.unit.name)
    })
}

/// The folders earlier runs left in the backup folder without their
/// `move.json`: each was cut off while it made its backup (it is written
/// last), before anything on the server changed.
pub(super) fn unfinished(ctx: &Ctx) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(ctx.at(BACKUP_BASE)).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir() && std::fs::symlink_metadata(p.join(MOVE_JSON)).is_err()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// Deletes what this run made (`made`): its backup folder with everything
/// in it, and each folder above it that it made, only when nothing else is
/// in it. The backup folder and why, when it couldn't be deleted.
fn undo(made: &[PathBuf], backup: &Path) -> Option<(PathBuf, String)> {
    let mut left = None;
    for p in made.iter().rev() {
        if p == backup {
            left = std::fs::remove_dir_all(p).err().map(|e| (p.clone(), e.to_string()));
        } else {
            let _ = std::fs::remove_dir(p);
        }
    }
    left
}

/// A failed backup's lines: why, what is left of it, and how K2 is.
/// `made`: the backup folder, when this run made it; `left`: the same when
/// it couldn't be deleted; `running`: what answers /boot-status now, or why
/// nothing does.
pub(super) fn failed_lines(why: Vec<String>, made: Option<&Path>, left: &Option<(PathBuf, String)>, running: &Result<String, String>, unit: &str) -> Vec<String> {
    let full = why.iter().any(|l| space::says_full(l));
    let mut l = vec!["The backup failed, so the move stopped before changing anything:".to_string()];
    l.extend(why.into_iter().map(|w| format!("  {w}")));
    match (made, left) {
        (None, _) => l.push("Nothing on the server was changed, and nothing was written.".to_string()),
        (Some(b), None) => l.push(format!("Nothing on the server was changed. The unfinished backup ({}) was deleted.", b.display())),
        (_, Some((p, e))) => l.push(format!("Nothing on the server was changed, but the unfinished backup couldn't be deleted ({e}): {} still takes {} MB. Delete it: sudo rm -rf {}", p.display(), space::mb_up(space::folder_bytes(p)), p.display())),
    }
    match running {
        Ok(p) => l.push(format!("{p} is still running and answers.")),
        Err(e) => l.push(format!("The daemon doesn't answer now ({e}). Look at it: systemctl status {unit}")),
    }
    if full {
        l.push(format!("The disk was full for a moment while the daemon was running, so it may have failed to save something then. If something in it (Threads, say) doesn't open, restart it: sudo systemctl restart {unit}"));
        l.push("Free disk space, then run the move again (--dry-run says how much it needs).".to_string());
    } else {
        l.push("Put that right, then run the move again.".to_string());
    }
    l
}

/// Makes `p` and the folders above it that aren't there, each noted in
/// `made` in the order it was made.
fn make_folders(p: &Path, made: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut todo = Vec::new();
    let mut at = Some(p);
    while let Some(a) = at {
        if std::fs::symlink_metadata(a).is_ok() {
            break;
        }
        todo.push(a.to_path_buf());
        at = a.parent();
    }
    for d in todo.into_iter().rev() {
        std::fs::DirBuilder::new().mode(0o755).create(&d)?;
        made.push(d);
    }
    Ok(())
}

fn write_all(j: &Job, made: &mut Vec<PathBuf>) -> Step<Vec<gateways::Gateway>> {
    let (ctx, user, backup) = (j.ctx, j.user, j.backup);
    let backup_s = backup.to_string_lossy().into_owned();
    if let Some(parent) = backup.parent() {
        make_folders(parent, made).map_err(|e| vec![format!("make {}: {e}.", parent.display())])?;
        if parent.ends_with("k2-to-k5") {
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o711));
        }
    }
    // A new folder, never one that was there: everything in it is this run's.
    std::fs::DirBuilder::new().mode(0o711).create(backup).map_err(|e| vec![format!("make {backup_s}: {e}.")])?;
    made.push(backup.to_path_buf());
    let _ = std::fs::set_permissions(backup, std::fs::Permissions::from_mode(0o711));
    let sys = backup.join("system");
    std::fs::DirBuilder::new().mode(0o700).create(&sys).map_err(|e| vec![format!("make {}: {e}.", sys.display())])?;
    let mut saved: Vec<(String, String, String)> = Vec::new();
    let mut save = |what: &str, from: &str, bytes: &[u8]| -> Step<()> {
        interrupt::check().map_err(|e| vec![format!("{e}.")])?;
        space::room_for(ctx, &sys, bytes.len() as u64).and_then(|()| write_new(&sys.join(what), bytes, 0o600).map_err(|e| e.to_string())).map_err(|e| vec![format!("save {what}: {e}.")])?;
        saved.push((what.to_string(), from.to_string(), sha_hex(bytes)));
        Ok(())
    };
    if let Some(b) = j.old_daemon {
        save("k2-daemon", &j.unit.exec, b)?;
    }
    if let Some(b) = j.old_k5 {
        save("k5-cli", &j.k5cli_path.to_string_lossy(), b)?;
    }
    if !j.unit.fragment.is_empty() {
        let b = read_plain(Path::new(&j.unit.fragment)).map_err(|e| vec![format!("read {}: {e}.", j.unit.fragment)])?;
        save("unit", &j.unit.fragment, &b)?;
    }
    for (i, d) in j.unit.dropins.iter().enumerate() {
        let b = read_plain(Path::new(d)).map_err(|e| vec![format!("read {d}: {e}.")])?;
        save(&format!("dropin-{i}"), d, &b)?;
    }
    if let Some(b) = j.old_helper {
        save("k2-root-helper", &j.helper_path.to_string_lossy(), b)?;
    }
    let toml = ctx.at(DAEMON_TOML_REL);
    if let Ok(b) = read_plain(&toml) {
        save("daemon.toml", &toml.to_string_lossy(), &b)?;
    }
    let cmds_json = commands::save(&sys, j.cmds)?;
    if !j.dbs.is_empty() {
        stores::copy_all(ctx, user, j.k2_home, &backup.join("db"), j.dbs)?;
    }
    interrupt::check().map_err(|e| vec![format!("{e}.")])?;
    let tunnel = tunnel_files::save(ctx, user, j.k2_home, backup)?;
    if !tunnel.is_empty() {
        say(&format!("  {}: copied to {}/{} (as {})", tunnel.join(", "), backup_s, tunnel_files::DIR, user.name));
    }
    // The daemon user has written all it had to: the backup is root's alone.
    std::fs::set_permissions(backup, std::fs::Permissions::from_mode(0o700)).map_err(|e| vec![format!("close {backup_s}: {e}.")])?;
    let names: Vec<String> = j.dbs.iter().map(|d| d.rel.clone()).collect();
    let record = move_json(j.unit, user, j.k2_version, j.k5_version, &saved, j.added_dropin, &names, j.backup_done, &cmds_json);
    // More keys, before the closing brace: the stale user units left, and
    // the skin gateways the move stops and checks.
    let gws = gateways::find(&j.unit.exec, user.uid);
    let mut extra = vec![format!("\"skinGateways\":{}", gateways::json(&gws))];
    // Threads' lines were copied before their numbering (stores::copy_all):
    // the guide's restore script takes only a backup that says so.
    extra.push("\"databaseOrder\":\"redb-before-sqlite\"".to_string());
    if !j.ignored_units.is_empty() {
        let list: Vec<String> = j.ignored_units.iter().map(|p| jstr(p)).collect();
        extra.push(format!("\"ignoredUserUnits\":[{}]", list.join(",")));
    }
    let record = format!("{},{}}}\n", record.trim_end().trim_end_matches('}'), extra.join(","));
    // Whole or not there at all, also through a power cut: a backup with a
    // move.json is a whole one.
    root_replace(&backup.join(MOVE_JSON), record.as_bytes(), 0o600).map_err(|e| vec![format!("{MOVE_JSON}: {e}.")])?;
    say(&format!("  saved {} files and {} databases; {MOVE_JSON} written", saved.len(), j.dbs.len()));
    Ok(gws)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what this run made goes: its own folder, and the folders above
    /// it that it made, never one that holds something else.
    #[test]
    fn a_failed_backup_deletes_only_what_this_run_made() {
        let d = std::env::temp_dir().join(format!("k5-move-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        // Nothing was there: all of it goes, up to the folder that was.
        let mut made = Vec::new();
        make_folders(&d.join("var/backups/k2-to-k5"), &mut made).expect("made");
        assert_eq!(made, [d.join("var"), d.join("var/backups"), d.join("var/backups/k2-to-k5")]);
        let b = d.join("var/backups/k2-to-k5/T1");
        std::fs::create_dir(&b).expect("backup");
        made.push(b.clone());
        std::fs::create_dir(b.join("system")).expect("system");
        std::fs::write(b.join("system/k2-daemon"), b"part").expect("part");
        assert_eq!(undo(&made, &b), None);
        assert!(!d.join("var").exists(), "folders this run made stay");
        // An earlier backup beside it, and its folder: both stay.
        std::fs::create_dir_all(d.join("b/T0")).expect("earlier");
        std::fs::write(d.join("b/T0/move.json"), b"{}").expect("earlier");
        let mut made = Vec::new();
        make_folders(&d.join("b"), &mut made).expect("there already");
        assert_eq!(made, Vec::<PathBuf>::new());
        std::fs::create_dir(d.join("b/T1")).expect("T1");
        made.push(d.join("b/T1"));
        assert_eq!(undo(&made, &d.join("b/T1")), None);
        assert!(d.join("b/T0/move.json").is_file() && !d.join("b/T1").exists());
        // Nothing made yet: nothing deleted.
        assert_eq!(undo(&[], &d.join("b/T0")), None);
        assert!(d.join("b/T0").is_dir());
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// The lines say what is true: deleted, or what is left and how to
    /// delete it; K2 answering or not; a full disk and what it may have
    /// cost the running daemon.
    #[test]
    fn a_failed_backups_lines_say_what_is_left() {
        let b = Path::new("/var/backups/k2-to-k5/T");
        let l = failed_lines(vec!["save k2-daemon: Permission denied.".into()], Some(b), &None, &Ok("K2 0.46.21".into()), "k2-daemon.service").join("\n");
        assert!(l.contains("Nothing on the server was changed. The unfinished backup (/var/backups/k2-to-k5/T) was deleted."), "{l}");
        assert!(l.contains("K2 0.46.21 is still running and answers."), "{l}");
        assert!(!l.contains("disk was full"), "{l}");
        let left = Some((b.to_path_buf(), "Read-only file system".to_string()));
        let l = failed_lines(vec!["save k2-daemon: No space left on device (os error 28).".into()], Some(b), &left, &Err("no answer".into()), "k2-daemon.service").join("\n");
        assert!(l.contains("couldn't be deleted (Read-only file system): /var/backups/k2-to-k5/T still takes"), "{l}");
        assert!(l.contains("Delete it: sudo rm -rf /var/backups/k2-to-k5/T"), "{l}");
        assert!(!l.contains("was deleted"), "{l}");
        assert!(l.contains("doesn't answer now (no answer)"), "{l}");
        assert!(l.contains("restart it: sudo systemctl restart k2-daemon.service"), "{l}");
        let l = failed_lines(vec!["make /var/backups/k2-to-k5: Read-only file system.".into()], None, &None, &Ok("K2 0.46.21".into()), "k2-daemon.service").join("\n");
        assert!(l.contains("nothing was written") && !l.contains("deleted"), "{l}");
    }
}
