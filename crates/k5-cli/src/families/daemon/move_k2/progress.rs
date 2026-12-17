//! What the move has done so far, on disk: a move can end between any two
//! steps (a power cut, a killed program, a lost connection), and the next
//! run must know. The record is one small file of root's own,
//! `/var/backups/k2-to-k5/.progress.json`: the backup the move made (also
//! when `--backup-dir` put it elsewhere), the version it moves to, each
//! step as it finished, and whether the move checked itself at the end.
//!
//! A step is written down only after everything it wrote is on the disk
//! (`sync`), and the file is replaced in one rename, so after a power cut it
//! never names a step that isn't there. It may miss the last one: the next
//! run looks at the server itself too (`resume`).

use super::{get, jstr, loads, read_plain, root_chain, root_replace, str_field, Ctx, Value, BACKUP_BASE};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

/// The record's name, in [`BACKUP_BASE`].
pub(super) const FILE: &str = ".progress.json";

/// The steps, as the record names them, in order.
pub(super) const DROP_IN: &str = "exit-77 drop-in";
pub(super) const HELPER: &str = "root helper";
pub(super) const PROGRAM: &str = "k5 program";
pub(super) const DAEMON: &str = "daemon";
pub(super) const COMMAND: &str = "command";
pub(super) const COMMANDS: &str = "links to the command";
pub(super) const RESTART: &str = "restart";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Progress {
    pub(super) backup: PathBuf,
    /// The release being moved to.
    pub(super) version: String,
    pub(super) steps: Vec<String>,
    /// The move finished and checked itself.
    pub(super) done: bool,
}

fn path(ctx: &Ctx) -> PathBuf {
    ctx.at(BACKUP_BASE).join(FILE)
}

impl Progress {
    /// A new move's record: its backup is made, nothing is changed yet.
    pub(super) fn begin(ctx: &Ctx, backup: &Path, version: &str) -> Progress {
        let p = Progress { backup: backup.to_path_buf(), version: version.to_string(), steps: Vec::new(), done: false };
        p.write(ctx);
        p
    }

    /// `step` is finished: everything written so far reaches the disk, then
    /// the record says so.
    pub(super) fn did(&mut self, ctx: &Ctx, step: &str) {
        if !self.steps.iter().any(|s| s == step) {
            self.steps.push(step.to_string());
        }
        self.write(ctx);
    }

    /// The move finished and checked itself.
    pub(super) fn finished(&mut self, ctx: &Ctx) {
        self.done = true;
        self.write(ctx);
    }

    fn json(&self) -> String {
        let steps: Vec<String> = self.steps.iter().map(|s| jstr(s)).collect();
        format!("{{\"v\":1,\"backup\":{},\"k5Version\":{},\"steps\":[{}],\"done\":{}}}\n", jstr(&self.backup.to_string_lossy()), jstr(&self.version), steps.join(","), self.done)
    }

    /// Best effort: a disk that can't take the record must not stop a move
    /// halfway, and the next run finds its way without it.
    fn write(&self, ctx: &Ctx) {
        // SAFETY: sync takes no arguments and has no preconditions.
        unsafe { libc::sync() };
        let p = path(ctx);
        if let Some(dir) = p.parent() {
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o711).create(dir);
        }
        let _ = root_replace(&p, self.json().as_bytes(), 0o600);
    }
}

/// The last move's record, when there is one: root's own file, and the
/// backup it names still holds its `move.json`.
pub(super) fn read(ctx: &Ctx) -> Option<Progress> {
    let p = path(ctx);
    let m = std::fs::symlink_metadata(&p).ok()?;
    if !m.is_file() || m.uid() != ctx.me || root_chain(p.parent()?, &ctx.root, ctx.me).is_err() {
        return None;
    }
    let text = String::from_utf8(read_plain(&p).ok()?).ok()?;
    let got = parse(&text)?;
    got.backup.join(super::MOVE_JSON).is_file().then_some(got)
}

fn parse(text: &str) -> Option<Progress> {
    let v = loads(text).ok()?;
    let Value::Object(pairs) = &v else { return None };
    let backup = PathBuf::from(str_field(pairs, "backup")?);
    let Some(Value::Array(items)) = get(pairs, "steps") else { return None };
    let steps = items.iter().filter_map(|s| if let Value::Str(t) = s { t.as_str().map(str::to_string) } else { None }).collect();
    let done = matches!(get(pairs, "done"), Some(Value::Bool(true)));
    backup.is_absolute().then_some(Progress { backup, version: str_field(pairs, "k5Version")?, steps, done })
}

/// The move was undone: the record goes, so a later move starts clean.
pub(super) fn forget(ctx: &Ctx) {
    let _ = std::fs::remove_file(path(ctx));
}

#[cfg(test)]
mod tests {
    use super::super::FIXED_PATH;
    use super::*;

    #[test]
    fn each_step_is_on_disk_as_it_finishes() {
        let d = std::env::temp_dir().join(format!("k5-move-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: d.clone(), test: true, me, path: FIXED_PATH.into() };
        assert_eq!(read(&ctx), None, "no move was made here");
        // A backup outside the usual folder: the record still names it.
        let backup = d.join("srv/own place");
        std::fs::create_dir_all(&backup).expect("backup");
        let mut p = Progress::begin(&ctx, &backup, "0.47.6-rc.2");
        assert_eq!(read(&ctx), None, "a backup with no move.json is no move to finish");
        std::fs::write(backup.join(super::super::MOVE_JSON), b"{}").expect("move.json");
        assert_eq!(read(&ctx).expect("a record"), p);
        p.did(&ctx, HELPER);
        p.did(&ctx, DAEMON);
        p.did(&ctx, DAEMON);
        let got = read(&ctx).expect("a record");
        assert_eq!((got.steps, got.done), (vec![HELPER.to_string(), DAEMON.to_string()], false));
        p.finished(&ctx);
        assert!(read(&ctx).expect("a record").done);
        let m = std::fs::metadata(path(&ctx)).expect("meta");
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        forget(&ctx);
        assert_eq!(read(&ctx), None);
        for bad in ["", "[]", "{\"v\":1}", "{\"backup\":\"rel\",\"k5Version\":\"1\",\"steps\":[],\"done\":false}", "{\"backup\":\"/b\",\"k5Version\":\"1\"}"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
