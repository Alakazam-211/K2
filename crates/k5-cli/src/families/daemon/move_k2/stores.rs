//! The databases under K2's home (`~/.k2`, four folders deep) that the
//! move's backup copies. The daemon user finds and reads them (`find`,
//! `head`, `sqlite3`, `cat`); root looks only at names and sizes there.
//!
//! Two kinds, each known by its first bytes:
//! - **sqlite** (`*.db`, `*.sqlite`, `*.sqlite3`: the main database, the
//!   vault, Apps' records, ...): sqlite's own `.backup`, then
//!   `integrity_check` on the copy;
//! - **redb** (`*.redb`: Threads, and live documents). The running daemon
//!   holds the file's lock, so no other program can open it, and the daemon
//!   is never stopped for a copy. The file's bytes are copied as they are
//!   and the **copy** is opened and checked in full: a redb commit is a tree
//!   of pages where each page is named with its checksum, from a root that
//!   carries its own, so a copy whose every checksum matches is exactly one
//!   commit of the store. A copy with the daemon's writes halfway in it
//!   doesn't match, and is taken again.

use super::{as_user, as_user_into, interrupt, plain_path, say, space, Ctx, Step, User, FROM_NAME};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

/// What a database is, by its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Sqlite,
    Redb,
}

/// The kind a file's first 16 bytes say, if any.
pub(super) fn kind_of(head: &[u8]) -> Option<Kind> {
    if head == b"SQLite format 3\0" {
        Some(Kind::Sqlite)
    } else if head.starts_with(b"redb\x1a\x0a\xa9\x0d\x0a") {
        Some(Kind::Redb)
    } else {
        None
    }
}

/// How often a redb file is copied again when the daemon wrote to it during
/// the copy, and the pause between.
const REDB_TRIES: u32 = 10;
const REDB_PAUSE: Duration = Duration::from_secs(1);
/// Copies of a store that nothing wrote to meanwhile and that still don't
/// open: after this many, the store itself is what is damaged.
const REDB_QUIET_TRIES: u32 = 3;
/// redb's page cache while a copy is checked (its default is 1 GiB).
const REDB_CACHE: usize = 64 << 20;

/// One database: its path below `~/.k2`, and the space a copy of it takes at
/// most (the file with its write-ahead log or journal, which a copy folds
/// in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Store {
    pub(super) rel: String,
    pub(super) kind: Kind,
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

/// Every database under `~/.k2` (four levels down), found and
/// checked by its header by the daemon user (`find`, `head`); root reads
/// nothing there. Paths relative to `~/.k2`.
pub(super) fn find(ctx: &Ctx, user: &User, k2: &Path) -> Step<Vec<Store>> {
    let ks = k2.to_string_lossy().into_owned();
    let r = as_user(
        ctx,
        user,
        "find",
        &[ks.as_str(), "-maxdepth", "4", "-type", "f", "(", "-name", "*.db", "-o", "-name", "*.sqlite", "-o", "-name", "*.sqlite3", "-o", "-name", "*.redb", ")", "-print0"],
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
        let Some(kind) = head.ok.then(|| kind_of(&head.out)).flatten() else { continue };
        let bytes = if kind == Kind::Sqlite { sqlite_bytes(Path::new(&ps)) } else { len(Path::new(&ps)) };
        dbs.push(Store { rel, kind, bytes });
    }
    Ok(dbs)
}

/// Copies every database in `stores` into `dbdir` (made here), one by one.
///
/// The redb stores first ([`copy_redb`]), `k2.db` and the other sqlite ones
/// after them, right after one another: Threads' lines are in redb and their
/// numbering in `k2.db`, and the daemon goes on writing meanwhile. Numbering
/// from a later moment than the lines leaves gaps, which nothing minds;
/// from an earlier one it would give a new line the number of one that is
/// there.
///
/// `dbdir` is root's alone from the start. The redb copies are root's own
/// files; the daemon user writes the sqlite ones (sqlite's `.backup`, then
/// `PRAGMA integrity_check` on the copy) into a folder of its own beside it,
/// which then becomes root's, and only the files expected there go on, each
/// taken over by [`take_over`].
pub(super) fn copy_all(ctx: &Ctx, user: &User, k2_home: &Path, dbdir: &Path, stores: &[Store]) -> Step<()> {
    let make = |d: &Path| std::fs::DirBuilder::new().mode(0o700).create(d).map_err(|e| vec![format!("make {}: {e}.", d.display())]);
    let name = |s: &Store| s.rel.replace('/', "%");
    make(dbdir)?;
    for s in stores.iter().filter(|s| s.kind == Kind::Redb) {
        copy_redb(ctx, user, &k2_home.join(&s.rel), &dbdir.join(name(s)), REDB_PAUSE)?;
        say(&format!("  {}: copied, every page's checksum ok", s.rel));
    }
    let mut theirs = dbdir.as_os_str().to_os_string();
    theirs.push("-sqlite");
    let theirs = Path::new(&theirs);
    make(theirs)?;
    std::os::unix::fs::chown(theirs, Some(user.uid), Some(user.gid)).map_err(|e| vec![format!("chown {}: {e}.", theirs.display())])?;
    for s in stores.iter().filter(|s| s.kind == Kind::Sqlite) {
        interrupt::check().map_err(|e| vec![format!("{e}.")])?;
        let src = k2_home.join(&s.rel).to_string_lossy().into_owned();
        let dst = theirs.join(name(s)).to_string_lossy().into_owned();
        space::room_for(ctx, theirs, sqlite_bytes(Path::new(&src))).map_err(|e| vec![format!("copy {src}: {e}.")])?;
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
    // The folder is root's from here: nothing in it can be put in another's
    // place any more.
    // SAFETY: getegid has no preconditions.
    let my_gid = unsafe { libc::getegid() };
    std::os::unix::fs::chown(theirs, Some(ctx.me), Some(my_gid)).map_err(|e| vec![format!("chown {} back to root: {e}.", theirs.display())])?;
    for s in stores.iter().filter(|s| s.kind == Kind::Sqlite) {
        let from = theirs.join(name(s));
        take_over(&from, ctx.me, my_gid).and_then(|()| std::fs::rename(&from, dbdir.join(name(s)))).map_err(|e| vec![format!("take over the copy of {}: {e}.", s.rel)])?;
    }
    // Whatever else is left there isn't this move's, and goes.
    std::fs::remove_dir_all(theirs).map_err(|e| vec![format!("remove {}: {e}.", theirs.display())])
}

/// Makes a copy the daemon user wrote root's: opened without following a
/// link at its name (nor waiting on a FIFO), a plain file with this one name
/// only, then owned `uid:gid`, 0600, through the open file.
pub(super) fn take_over(p: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY).open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(std::io::Error::other("not a plain file with one name"));
    }
    std::os::unix::fs::fchown(&f, Some(uid), Some(gid))?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// When a file was last written, and its length: the same before and after a
/// copy means nothing wrote to it meanwhile.
fn written(p: &Path) -> Option<(i64, i64, u64)> {
    std::fs::symlink_metadata(p).ok().map(|m| (m.mtime(), m.mtime_nsec(), m.len()))
}

/// Copies the redb store at `src` to `dst`, a new file of root's own in a
/// folder only root can write (the daemon user reads the bytes, root's file
/// takes them), and checks the copy ([`redb_is_whole`]). Taken again while
/// the daemon writes to the store; refused when it never comes out whole.
pub(super) fn copy_redb(ctx: &Ctx, user: &User, src: &Path, dst: &Path, pause: Duration) -> Step<()> {
    let (s, shown) = (src.to_string_lossy().into_owned(), src.display());
    let mut last = String::new();
    // Tries that failed though nothing wrote to the store meanwhile.
    let mut quiet = 0;
    for i in 0..REDB_TRIES {
        interrupt::check().map_err(|e| vec![format!("{e}.")])?;
        if i > 0 {
            std::thread::sleep(pause);
        }
        if quiet >= REDB_QUIET_TRIES {
            return Err(vec![
                format!("{shown} itself is damaged: its copy doesn't open ({last}), and nothing wrote to it meanwhile."),
                "Back up ~/.k2 yourself and pass --backup-done <where it is> to move without these copies.".to_string(),
            ]);
        }
        let _ = std::fs::remove_file(dst);
        space::room_for(ctx, dst, len(src)).map_err(|e| vec![format!("copy {shown}: {e}.")])?;
        let before = written(src);
        let out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(dst)
            .map_err(|e| vec![format!("make {}: {e}.", dst.display())])?;
        let r = as_user_into(ctx, user, "cat", &["--", s.as_str()], out);
        if !r.ok {
            return Err(vec![format!("copy {shown} as {}: {}.", user.name, r.why())]);
        }
        match redb_is_whole(dst) {
            Ok(()) => return Ok(()),
            Err(e) if space::says_full(&e) => return Err(vec![format!("copy {shown}: {e}.")]),
            Err(e) => {
                last = e;
                quiet += u32::from(written(src) == before);
            }
        }
    }
    Err(vec![format!("{FROM_NAME} wrote to {shown} during each of {REDB_TRIES} tries to copy it (the last: {last}). Run the move again at a quieter moment.")])
}

/// Opens the redb file at `p` (a copy of root's own, nothing else has it
/// open) and checks every page's checksum from the root down. Opening
/// finishes it as redb does after a crash, so the copy opens at once when it
/// is put back.
pub(super) fn redb_is_whole(p: &Path) -> Result<(), String> {
    // A file that isn't whole may also end a check inside redb with a
    // panic: the same answer, without its text on the owner's screen.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::panic::catch_unwind(|| {
        let mut db = redb::Builder::new().set_cache_size(REDB_CACHE).open(p).map_err(|e| e.to_string())?;
        match db.check_integrity() {
            Ok(true) => Ok(()),
            Ok(false) => Err("its last write isn't whole in it".to_string()),
            Err(e) => Err(e.to_string()),
        }
    });
    std::panic::set_hook(hook);
    r.unwrap_or_else(|_| Err("its pages don't fit together".to_string()))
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
        std::fs::write(d.join("not.redb"), b"not a store, whatever its name").expect("not");
        drop(redb::Database::create(d.join("threads.redb")).expect("a store"));
        let threads = len(&d.join("threads.redb"));
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: d.clone() };
        if me != 0 {
            let got = find(&ctx, &user, &d).expect("found");
            assert_eq!(
                got,
                vec![
                    Store { rel: "a/b/x.sqlite".into(), kind: Kind::Sqlite, bytes: 4096 },
                    Store { rel: "k2.db".into(), kind: Kind::Sqlite, bytes: 14_096 },
                    Store { rel: "threads.redb".into(), kind: Kind::Redb, bytes: threads },
                ]
            );
        }
        assert_eq!(sqlite_bytes(&d.join("k2.db")), 14_096);
        assert_eq!(sqlite_bytes(&d.join("gone.db")), 0);
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// A copy is taken over only as a plain file of its own: never through a
    /// link, never one that has another name elsewhere.
    #[test]
    fn a_copy_is_taken_over_only_as_a_plain_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("k5-move-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        // SAFETY: these have no preconditions.
        let (me, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        std::fs::write(d.join("k2.db"), b"db").expect("copy");
        std::fs::set_permissions(d.join("k2.db"), std::fs::Permissions::from_mode(0o644)).expect("chmod");
        take_over(&d.join("k2.db"), me, gid).expect("a plain file");
        assert_eq!(std::fs::metadata(d.join("k2.db")).expect("meta").mode() & 0o777, 0o600);
        std::fs::write(d.join("elsewhere"), b"secret").expect("elsewhere");
        std::fs::set_permissions(d.join("elsewhere"), std::fs::Permissions::from_mode(0o644)).expect("chmod");
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("link.db")).expect("link");
        assert!(take_over(&d.join("link.db"), me, gid).is_err(), "a link");
        std::fs::hard_link(d.join("elsewhere"), d.join("hard.db")).expect("hard link");
        assert!(take_over(&d.join("hard.db"), me, gid).is_err(), "a second name of another file");
        std::fs::create_dir(d.join("dir.db")).expect("dir");
        assert!(take_over(&d.join("dir.db"), me, gid).is_err(), "a folder");
        assert_eq!(std::fs::metadata(d.join("elsewhere")).expect("meta").mode() & 0o777, 0o644, "the other file was changed");
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    const T: redb::TableDefinition<u64, &[u8]> = redb::TableDefinition::new("t");

    fn put(db: &redb::Database, from: u64, n: u64) {
        let w = db.begin_write().expect("write");
        {
            let mut t = w.open_table(T).expect("table");
            for i in from..from + n {
                t.insert(i, vec![(i % 251) as u8; 3000].as_slice()).expect("row");
            }
        }
        w.commit().expect("commit");
    }

    fn rows(p: &Path) -> u64 {
        use redb::{ReadableTable, ReadableTableMetadata};
        let db = redb::Database::open(p).expect("the copy opens");
        let t = db.begin_read().expect("read").open_table(T).expect("table");
        let n = t.len().expect("len");
        for i in 0..n {
            assert_eq!(t.get(i).expect("get").expect("row").value(), vec![(i % 251) as u8; 3000].as_slice(), "row {i}");
        }
        assert_eq!(t.iter().expect("iter").count() as u64, n);
        n
    }

    /// The daemon has the store open and keeps writing to it: the copy opens
    /// and holds whole commits, at least every row from before it was taken.
    #[test]
    fn a_store_the_daemon_is_writing_to_is_copied_whole() {
        let d = std::env::temp_dir().join(format!("k5-move-redb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: d.clone() };
        let src = d.join("k2-threads.redb");
        let db = std::sync::Arc::new(redb::Database::create(&src).expect("store"));
        put(&db, 0, 500);
        assert!(redb::Database::open(&src).is_err(), "the daemon's lock keeps every other program out");
        if me != 0 {
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let writer = {
                let (db, stop) = (db.clone(), stop.clone());
                std::thread::spawn(move || {
                    let mut at = 500;
                    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                        put(&db, at, 5);
                        at += 5;
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    at
                })
            };
            for round in 0..5 {
                let dst = d.join(format!("copy-{round}.redb"));
                copy_redb(&ctx, &user, &src, &dst, Duration::from_millis(30)).expect("a whole copy");
                assert_eq!(std::fs::metadata(&dst).expect("copy").mode() & 0o777, 0o600);
                let n = rows(&dst);
                assert!(n >= 500 && n.is_multiple_of(5), "a whole commit: {n} rows");
            }
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let written = writer.join().expect("writer");
            let dst = d.join("last.redb");
            copy_redb(&ctx, &user, &src, &dst, Duration::from_millis(1)).expect("a quiet copy");
            assert_eq!(rows(&dst), written, "a quiet store's copy holds every row");
        }
        drop(db);
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// A copy with one page of another moment in it is refused, and so is a
    /// store that is damaged itself, with the way on.
    #[test]
    fn a_copy_that_isnt_whole_is_never_kept() {
        use std::os::unix::fs::FileExt;
        let d = std::env::temp_dir().join(format!("k5-move-redb-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        let src = d.join("docs.redb");
        {
            let db = redb::Database::create(&src).expect("store");
            put(&db, 0, 400);
        }
        assert_eq!(redb_is_whole(&src), Ok(()));
        // Every page that holds rows, overwritten in part.
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&src).expect("open");
        let n = f.metadata().expect("meta").len() / 4096;
        for page in 64..n {
            f.write_all_at(b"another moment", page * 4096 + 100).expect("damage");
        }
        drop(f);
        let damaged = std::fs::read(&src).expect("bytes");
        std::fs::write(d.join("one.redb"), &damaged).expect("a copy");
        assert!(redb_is_whole(&d.join("one.redb")).is_err(), "damaged pages are found");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: d.clone() };
        if me != 0 {
            let e = copy_redb(&ctx, &user, &src, &d.join("copy.redb"), Duration::from_millis(1)).expect_err("damaged").join(" ");
            assert!(e.contains("itself is damaged") && e.contains("--backup-done"), "{e}");
            assert!(std::fs::read(&src).expect("bytes") == damaged, "the store itself was written to");
        }
        assert_eq!(kind_of(b"redb\x1a\x0a\xa9\x0d\x0a1234567"), Some(Kind::Redb));
        assert_eq!(kind_of(b"redbook, a text."), None);
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
