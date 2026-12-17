//! The databases under K2's home (`~/.k2`, four folders deep) that the
//! move's backup copies. The daemon user finds and reads them (`find`,
//! `head`, `sqlite3`); root looks only at names and sizes there.

use super::{as_user, plain_path, say, space, Ctx, Step, User};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

/// One database: its path below `~/.k2`, and the space a copy of it takes at
/// most (the file with its write-ahead log or journal, which a copy folds
/// in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Store {
    pub(super) rel: String,
    pub(super) bytes: u64,
}

/// The length of the file at `p` (no link followed); 0 when there is none.
fn len(p: &Path) -> u64 {
    std::fs::symlink_metadata(p).map(|m| if m.is_file() { m.len() } else { 0 }).unwrap_or(0)
}

/// The space a copy of the sqlite database at `p` takes at most.
fn sqlite_bytes(p: &Path) -> u64 {
    let beside = |suffix: &str| {
        let mut n = p.as_os_str().to_os_string();
        n.push(suffix);
        len(Path::new(&n))
    };
    len(p) + beside("-wal") + beside("-journal")
}

/// Every sqlite database under `~/.k2` (four levels down), found and
/// checked by its header by the daemon user (`find`, `head`); root reads
/// nothing there. Paths relative to `~/.k2`.
pub(super) fn find(ctx: &Ctx, user: &User, k2: &Path) -> Step<Vec<Store>> {
    let ks = k2.to_string_lossy().into_owned();
    let r = as_user(
        ctx,
        user,
        "find",
        &[ks.as_str(), "-maxdepth", "4", "-type", "f", "(", "-name", "*.db", "-o", "-name", "*.sqlite", "-o", "-name", "*.sqlite3", ")", "-print0"],
    );
    if !r.ok {
        return Err(vec![format!("Couldn't list the databases under {ks} as {}: {}. Nothing was changed.", user.name, r.why())]);
    }
    let mut found: Vec<String> = r.out.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    found.sort();
    let mut dbs = Vec::new();
    for ps in found {
        let Some(rel) = ps.strip_prefix(&format!("{ks}/")).map(str::to_string) else { continue };
        if !plain_path(&ps) {
            return Err(vec![
                format!("Can't back up {ps} safely (a quote or another odd character in its path)."),
                "Back up ~/.k2 yourself and pass --backup-done <where it is>. Nothing was changed.".to_string(),
            ]);
        }
        let head = as_user(ctx, user, "head", &["-c", "16", "--", ps.as_str()]);
        if head.ok && head.out == b"SQLite format 3\0" {
            dbs.push(Store { bytes: sqlite_bytes(Path::new(&ps)), rel });
        }
    }
    Ok(dbs)
}

/// Copies every database in `stores` into `dbdir` (made here), one by one:
/// sqlite's `.backup`, then `PRAGMA integrity_check` on the copy, both as
/// the daemon user, then the folder is handed to root.
pub(super) fn copy_all(ctx: &Ctx, user: &User, k2_home: &Path, dbdir: &Path, stores: &[Store]) -> Step<()> {
    std::fs::DirBuilder::new().mode(0o700).create(dbdir).map_err(|e| vec![format!("make {}: {e}.", dbdir.display())])?;
    std::os::unix::fs::chown(dbdir, Some(user.uid), Some(user.gid)).map_err(|e| vec![format!("chown {}: {e}.", dbdir.display())])?;
    for s in stores {
        let src = k2_home.join(&s.rel).to_string_lossy().into_owned();
        let dst = dbdir.join(s.rel.replace('/', "%")).to_string_lossy().into_owned();
        space::room_for(ctx, dbdir, sqlite_bytes(Path::new(&src))).map_err(|e| vec![format!("copy {src}: {e}.")])?;
        let cmd = format!(".backup '{dst}'");
        let r = as_user(ctx, user, "sqlite3", &["-init", "/dev/null", "-cmd", ".timeout 15000", "--", src.as_str(), cmd.as_str()]);
        if !r.ok {
            return Err(vec![format!("sqlite3 .backup of {src} failed: {}.", r.why())]);
        }
        let chk = as_user(ctx, user, "sqlite3", &["-init", "/dev/null", "--", dst.as_str(), "PRAGMA integrity_check;"]);
        if !chk.ok || chk.text().trim() != "ok" {
            return Err(vec![format!("The copy of {src} doesn't pass integrity_check ({}).", chk.text().lines().next().unwrap_or(&chk.why()))]);
        }
        say(&format!("  {}: sqlite .backup, integrity_check ok", s.rel));
    }
    // The copies are root's from here (the daemon user made them).
    // SAFETY: getegid has no preconditions.
    let my_gid = unsafe { libc::getegid() };
    std::os::unix::fs::chown(dbdir, Some(ctx.me), Some(my_gid)).map_err(|e| vec![format!("chown {} back to root: {e}.", dbdir.display())])
}

#[cfg(test)]
mod tests {
    use super::super::FIXED_PATH;
    use super::*;
    use std::path::PathBuf;

    /// A database's size counts its write-ahead log: with a busy daemon the
    /// log may hold more than the file.
    #[test]
    fn a_databases_size_counts_its_log() {
        let d = std::env::temp_dir().join(format!("k5-move-stores-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).expect("scratch");
        let db = [&b"SQLite format 3\0"[..], &[0; 4080]].concat();
        std::fs::write(d.join("k2.db"), &db).expect("db");
        std::fs::write(d.join("k2.db-wal"), vec![1; 10_000]).expect("wal");
        std::fs::write(d.join("a/b/x.sqlite"), &db).expect("x");
        std::fs::write(d.join("not.db"), b"not a database").expect("not");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: d.clone() };
        if me != 0 {
            let got = find(&ctx, &user, &d).expect("found");
            assert_eq!(got, vec![Store { rel: "a/b/x.sqlite".into(), bytes: 4096 }, Store { rel: "k2.db".into(), bytes: 14_096 }]);
        }
        assert_eq!(sqlite_bytes(&d.join("k2.db")), 14_096);
        assert_eq!(sqlite_bytes(&d.join("gone.db")), 0);
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
