//! A backup's record (`move.json`), read back and checked: what the move
//! saved, from where, and what it changed. The move back puts these files
//! back; both ways use it to say whose each part of the server is now.

use super::commands::{self, Back};
use super::{boot_status, check_exec, check_unit_name, check_user_name, get, loads, not_own, read_place, read_plain, root_chain, sha_hex, str_field, whose, writer_for, Ctx, FROM_MARK, FROM_NAME, Saved, Step, User, Value, MOVE_JSON, PRODUCT};
use super::{gateways, AtTarget};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What `move.json` and the files beside it hold.
#[derive(Debug, Clone)]
pub(super) struct Record {
    pub(super) unit: String,
    pub(super) user: String,
    pub(super) exec: String,
    pub(super) k2_version: String,
    pub(super) k5_version: String,
    /// The drop-in the move added, when the unit lacked the exit-77 line.
    pub(super) added_dropin: Option<String>,
    pub(super) saved: Vec<Saved>,
    pub(super) commands: Vec<Back>,
    /// The Apps whose skin gateway ran at the move.
    pub(super) gateways: Vec<String>,
}

/// Reads the backup at `backup` (a folder of root's own, as the move makes
/// it) and checks every saved file against its sha256 in `move.json`.
pub(super) fn read(ctx: &Ctx, backup: &Path) -> Step<Record> {
    let shown = backup.display();
    let bm = std::fs::symlink_metadata(backup).map_err(|e| vec![format!("--back-to-k2 {shown}: {e}. Nothing was changed.")])?;
    if !bm.is_dir() || root_chain(backup, &ctx.root, ctx.me).is_err() {
        return Err(vec![format!("{shown}: not a backup folder this move made (a folder owned by root, it and every folder above it writable by no one else). Nothing was changed.")]);
    }
    let rec_path = backup.join(MOVE_JSON);
    let rm = std::fs::symlink_metadata(&rec_path).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", rec_path.display())])?;
    if !rm.is_file() || rm.uid() != ctx.me || rm.mode() & 0o077 != 0 {
        return Err(vec![format!("{}: not the move's own record (a root-only file). Nothing was changed.", rec_path.display())]);
    }
    let text = String::from_utf8(read_plain(&rec_path).map_err(|e| vec![format!("{}: {e}", rec_path.display())])?).map_err(|_| vec![format!("{MOVE_JSON} isn't text")])?;
    let v = loads(&text).map_err(|_| vec![format!("{MOVE_JSON} isn't JSON. Nothing was changed.")])?;
    let Value::Object(pairs) = &v else {
        return Err(vec![format!("{MOVE_JSON} isn't an object. Nothing was changed.")]);
    };
    let need = |k: &str| str_field(pairs, k).filter(|s| !s.is_empty()).ok_or_else(|| vec![format!("{MOVE_JSON} has no {k}. Nothing was changed.")]);
    let unit = need("unit")?;
    let user = need("user")?;
    let exec = need("exec")?;
    let k2_version = need("k2Version")?;
    let k5_version = need("k5Version")?;
    check_unit_name(&unit)?;
    check_user_name(&user)?;
    check_exec(&exec)?;
    let sys = backup.join("system");
    let mut saved: Vec<Saved> = Vec::new();
    if let Some(Value::Array(items)) = get(pairs, "files") {
        for it in items {
            let Value::Object(f) = it else { continue };
            let (Some(what), Some(from), Some(sha)) = (str_field(f, "what"), str_field(f, "from"), str_field(f, "sha256")) else { continue };
            if what.contains('/') || what.starts_with('.') || !Path::new(&from).is_absolute() {
                return Err(vec![format!("{MOVE_JSON}: a bad entry ({what} from {from}). Nothing was changed.")]);
            }
            let p = sys.join(&what);
            let bytes = read_plain(&p).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", p.display())])?;
            let got = sha_hex(&bytes);
            if got != sha {
                return Err(vec![format!("{} doesn't match {MOVE_JSON} (sha256 {got}, recorded {sha}). Nothing was changed.", p.display())]);
            }
            saved.push(Saved { what, from, bytes });
        }
    }
    let commands = commands::read_back(get(pairs, "commands"), &sys)?;
    let gateways = gateways::apps_in(get(pairs, "skinGateways")).map_err(|e| vec![e])?;
    let Some(old_daemon) = saved.iter().find(|s| s.what == "k2-daemon") else {
        return Err(vec!["The backup has no saved k2-daemon. Nothing was changed.".to_string()]);
    };
    if let Some(found) = not_own(FROM_MARK, &old_daemon.bytes) {
        if found != "none" {
            return Err(vec![format!("The saved daemon carries brand mark {found}, not {FROM_NAME}'s. Nothing was changed.")]);
        }
    }
    // The one drop-in a move adds has one place.
    let added_dropin = str_field(pairs, "addedDropIn");
    if let Some(d) = &added_dropin {
        let place = ctx.at(&format!("etc/systemd/system/{unit}.d")).join(super::EXIT77_DROPIN);
        if Path::new(d) != place {
            return Err(vec![format!("{MOVE_JSON}: {d} isn't the move's drop-in ({}). Nothing was changed.", place.display())]);
        }
    }
    Ok(Record { unit, user, exec, k2_version, k5_version, added_dropin, saved, commands, gateways })
}

/// Whose each part the move changes is now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Parts {
    /// As the backup has it (K2's).
    pub(super) k2s: Vec<PathBuf>,
    /// Not as the backup has it: this product's, or the move's own.
    pub(super) k5s: Vec<PathBuf>,
}

impl Record {
    /// Whether the backup is of a whole K2: none of the commands it saved is
    /// this product's.
    pub(super) fn is_whole_k2(&self) -> bool {
        !self.commands.iter().any(|c| c.was.is_ours())
    }

    /// Looks at every part the move changes: is it as the backup has it?
    pub(super) fn parts(&self, ctx: &Ctx, user: &User) -> Parts {
        let mut p = Parts::default();
        let mut put = |same: bool, path: PathBuf| if same { p.k2s.push(path) } else { p.k5s.push(path) };
        for s in &self.saved {
            let dst = PathBuf::from(&s.from);
            let now = match s.what.as_str() {
                "k2-daemon" | "k5-cli" => writer_for(ctx, user, &dst).and_then(|w| read_place(ctx, user, w, &dst)).ok().flatten(),
                _ => read_plain(&dst).ok(),
            };
            let same = now.as_deref() == Some(s.bytes.as_slice());
            // The unit, its drop-ins and daemon.toml: the move doesn't
            // write them, so they are named only when they differ.
            if !same || matches!(s.what.as_str(), "k2-daemon" | "k5-cli" | "k2-root-helper") {
                put(same, dst);
            }
        }
        if !self.saved.iter().any(|s| s.what == "k5-cli") {
            let k5 = Path::new(&self.exec).with_file_name("k5-cli");
            if matches!(writer_for(ctx, user, &k5).and_then(|w| read_place(ctx, user, w, &k5)).map(|b| whose(&b)), Ok(AtTarget::Own)) {
                put(false, k5);
            }
        }
        if let Some(d) = self.added_dropin.as_deref().filter(|d| std::fs::symlink_metadata(d).is_ok()) {
            put(false, PathBuf::from(d));
        }
        for c in &self.commands {
            put(commands::is_back(ctx, user, c), c.path.clone());
        }
        p
    }

    /// What state the server is in, in lines: whose each part is, what
    /// runs now, and what a restart of the computer would start.
    pub(super) fn state_lines(&self, ctx: &Ctx, user: &User) -> Vec<String> {
        let running = boot_status(&user.home).map(|(v, p, _, ph)| if ph == "ready" { format!("{p} {v}") } else { format!("{p} {v}, starting ({ph})") });
        lines_of(&self.parts(ctx, user), &running, Path::new(&self.exec))
    }
}

/// [`Record::state_lines`]' words.
pub(super) fn lines_of(p: &Parts, running: &Result<String, String>, exec: &Path) -> Vec<String> {
    let list = |v: &[PathBuf]| v.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
    let mut l = vec!["The server now:".to_string()];
    if !p.k2s.is_empty() {
        l.push(format!("  as before the move: {}", list(&p.k2s)));
    }
    if !p.k5s.is_empty() {
        l.push(format!("  {PRODUCT}'s, or the move's own: {}", list(&p.k5s)));
    }
    match running {
        Ok(r) => l.push(format!("  running: {r}")),
        Err(e) => l.push(format!("  running: no daemon answers ({e})")),
    }
    let next = if p.k2s.iter().any(|x| x == exec) { FROM_NAME } else { PRODUCT };
    l.push(format!("  a restart of this computer starts {next}"));
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_says_whose_each_part_is_and_what_a_restart_starts() {
        let exec = Path::new("/home/k2/.local/bin/k2-daemon");
        let helper = PathBuf::from("/usr/local/libexec/k2-root-helper");
        let half = Parts { k2s: vec![exec.to_path_buf()], k5s: vec![helper.clone()] };
        let l = lines_of(&half, &Ok("K2 0.46.21".into()), exec);
        assert_eq!(
            l,
            [
                "The server now:".to_string(),
                "  as before the move: /home/k2/.local/bin/k2-daemon".to_string(),
                format!("  {PRODUCT}'s, or the move's own: /usr/local/libexec/k2-root-helper"),
                "  running: K2 0.46.21".to_string(),
                "  a restart of this computer starts K2".to_string(),
            ]
        );
        let swapped = Parts { k2s: vec![helper], k5s: vec![exec.to_path_buf()] };
        let l = lines_of(&swapped, &Err("127.0.0.1:1: refused".into()), exec);
        assert_eq!(l[3], "  running: no daemon answers (127.0.0.1:1: refused)");
        assert_eq!(l[4], format!("  a restart of this computer starts {PRODUCT}"));
    }
}
