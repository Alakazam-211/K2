//! The module's own rows: paths named beneath a root, and every call refusing a link at the
//! last and at a middle component, run through the platform's fast call and through the walk
//! (forced), so the walk is covered where a faster call exists (macOS). Each row prints which
//! path it took (`BENEATH-PATH`).

use std::fs;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        // the premise: which path this row's calls took
        eprintln!("{}", taken::line());
        eprintln!("{}", swapped::line());
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A canonical root `root` holding `a/b.txt` ("inside"), and `out/b.txt` ("outside") beside it.
fn tmp(tag: &str) -> (Tmp, PathBuf) {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "k2mb-beneath-unit-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("root/a")).unwrap();
    fs::create_dir_all(d.join("out")).unwrap();
    let d = fs::canonicalize(d).unwrap();
    fs::write(d.join("root/a/b.txt"), b"inside").unwrap();
    fs::write(d.join("out/b.txt"), b"outside").unwrap();
    let root = d.join("root");
    (Tmp(d), root)
}

fn at(root: &Path, rel: &str) -> Beneath {
    Beneath::new(root, &root.join(rel)).unwrap()
}

fn read_all(at: &Beneath) -> Found<Vec<u8>> {
    open_file(at).unwrap().map(|(mut f, _)| {
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        b
    })
}

fn temp_name(n: u64) -> OsString {
    OsString::from(format!(".t.~mp-{n}.tmp"))
}

#[test]
fn a_path_is_named_beneath_its_root_or_refused_as_outside() {
    let (_t, root) = tmp("names");
    let b = at(&root, "a/b.txt");
    assert_eq!(b.path(), root.join("a/b.txt"));
    assert_eq!(b.parent().path(), root.join("a"));
    assert_eq!(b.name(), Some(OsStr::new("b.txt")));
    assert_eq!(
        Beneath::new(&root, &root.join("a/./b.txt")).unwrap().path(),
        root.join("a/b.txt"),
        "`.` is dropped"
    );
    assert_eq!(
        Beneath::new(&root, &root.join("a/../a/b.txt")),
        Err(Refusal::Outside),
        "`..` is never resolved"
    );
    assert_eq!(
        Beneath::new(&root, &root.parent().unwrap().join("out/b.txt")),
        Err(Refusal::Outside)
    );
    // the root itself: no names, not a file
    let r = Beneath::new(&root, &root).unwrap();
    assert_eq!(r.name(), None);
    assert_eq!(open_file(&r).unwrap().err(), Some(Refusal::NotFile));
    assert_eq!(stat(&r).unwrap().map(|s| s.kind), Ok(Kind::Dir));
}

/// A host may name the root through a link above it (`/var/…` for `/private/var/…`): the
/// ancestor that resolves to the root exactly is the root; nothing below it is resolved.
#[cfg(unix)]
#[test]
fn a_link_above_the_root_is_the_hosts_and_one_below_it_is_never_resolved() {
    let (t, root) = tmp("above");
    std::os::unix::fs::symlink(&root, t.0.join("alias")).unwrap();
    let b = Beneath::new(&root, &t.0.join("alias/a/b.txt")).unwrap();
    assert_eq!(b.path(), root.join("a/b.txt"));
    assert_eq!(read_all(&b), Ok(b"inside".to_vec()));
    // a link below the root that resolves to the root itself is a link on the path
    std::os::unix::fs::symlink(&root, root.join("self")).unwrap();
    let b = Beneath::new(&root, &root.join("self/a/b.txt")).unwrap();
    assert_eq!(read_all(&b), Err(Refusal::Link));
}

/// Every call through `way`: the platform's own way (O_NOFOLLOW_ANY on macOS, else the
/// walk), then the walk, forced.
#[cfg(unix)]
fn both_ways(f: impl Fn(&str)) {
    f("fast");
    force_walk::with(|| f("walk"));
}

#[cfg(unix)]
#[test]
fn a_link_at_the_last_component_is_refused_by_every_call() {
    both_ways(|way| {
        let (_t, root) = tmp(&format!("last-{way}"));
        std::os::unix::fs::symlink(root.join("a/b.txt"), root.join("a/in.txt")).unwrap();
        std::os::unix::fs::symlink(
            root.parent().unwrap().join("out/b.txt"),
            root.join("a/out.txt"),
        )
        .unwrap();
        for name in ["a/in.txt", "a/out.txt"] {
            let l = at(&root, name);
            assert_eq!(read_all(&l), Err(Refusal::Link), "{way}: read {name}");
            assert_eq!(
                stat(&l).unwrap().map(|s| s.kind),
                Ok(Kind::Link),
                "{way}: stat {name}"
            );
            let w = write_atomic(&l, Write::Create, &temp_name, |f| f.write_all(b"x")).unwrap();
            assert_eq!(w.err(), Some(Refusal::Link), "{way}: write {name}");
            assert_eq!(
                remove_file(&l, None).unwrap(),
                Err(Refusal::Link),
                "{way}: remove {name}"
            );
            assert!(
                fs::symlink_metadata(l.path()).unwrap().is_symlink(),
                "{way}: kept"
            );
        }
        assert_eq!(fs::read(root.join("a/b.txt")).unwrap(), b"inside");
        assert_eq!(
            fs::read(root.parent().unwrap().join("out/b.txt")).unwrap(),
            b"outside"
        );
        let names: Vec<_> = fs::read_dir(root.join("a")).unwrap().collect();
        assert_eq!(names.len(), 3, "{way}: no temp file left");
    });
}

#[cfg(unix)]
#[test]
fn a_link_at_a_middle_component_is_refused_by_every_call() {
    both_ways(|way| {
        let (_t, root) = tmp(&format!("middle-{way}"));
        std::os::unix::fs::symlink(root.join("a"), root.join("in")).unwrap();
        std::os::unix::fs::symlink(root.parent().unwrap().join("out"), root.join("out")).unwrap();
        for name in ["in/b.txt", "out/b.txt"] {
            let l = at(&root, name);
            assert_eq!(read_all(&l), Err(Refusal::Link), "{way}: read {name}");
            assert_eq!(
                stat(&l).unwrap().err(),
                Some(Refusal::Link),
                "{way}: stat {name}"
            );
            let w = write_atomic(&l, Write::Create, &temp_name, |f| f.write_all(b"x")).unwrap();
            assert_eq!(w.err(), Some(Refusal::Link), "{way}: write {name}");
            assert_eq!(
                remove_file(&l, None).unwrap(),
                Err(Refusal::Link),
                "{way}: remove {name}"
            );
            let dir = l.parent();
            assert_eq!(
                remove_matching(&dir, &|_| true).unwrap(),
                Err(Refusal::Link),
                "{way}: list {name}"
            );
            assert_eq!(
                create_dirs(&dir.child(OsStr::new("new"))).unwrap(),
                Err(Refusal::Link),
                "{way}: mkdir under {name}"
            );
        }
        assert_eq!(fs::read(root.join("a/b.txt")).unwrap(), b"inside");
        let out = root.parent().unwrap().join("out");
        assert_eq!(fs::read(out.join("b.txt")).unwrap(), b"outside");
        assert_eq!(
            fs::read_dir(&out).unwrap().count(),
            1,
            "{way}: nothing made outside"
        );
        assert!(!root.join("a/new").exists());
    });
}

#[cfg(unix)]
#[test]
fn missing_and_not_files_are_refused_as_such() {
    both_ways(|way| {
        let (_t, root) = tmp(&format!("kinds-{way}"));
        assert_eq!(
            read_all(&at(&root, "a/none.txt")),
            Err(Refusal::Missing),
            "{way}"
        );
        assert_eq!(
            read_all(&at(&root, "none/b.txt")),
            Err(Refusal::Missing),
            "{way}"
        );
        assert_eq!(
            read_all(&at(&root, "a")),
            Err(Refusal::NotFile),
            "{way}: a folder"
        );
        assert_eq!(
            read_all(&at(&root, "a/b.txt/c")),
            Err(Refusal::NotFile),
            "{way}: a file on the way"
        );
        assert_eq!(
            remove_file(&at(&root, "a/none.txt"), None).unwrap(),
            Ok(false)
        );
        assert_eq!(
            remove_file(&at(&root, "a"), None).unwrap(),
            Err(Refusal::NotFile)
        );
    });
}

#[cfg(unix)]
#[test]
fn a_write_is_atomic_within_its_folder_and_keeps_the_permissions() {
    use std::os::unix::fs::PermissionsExt;
    both_ways(|way| {
        let (_t, root) = tmp(&format!("write-{way}"));
        let f = at(&root, "a/b.txt");
        fs::set_permissions(f.path(), fs::Permissions::from_mode(0o640)).unwrap();
        let st = landed(write_atomic(&f, Write::Create, &temp_name, |w| {
            w.write_all(b"new")
        }));
        assert_eq!(fs::read(f.path()).unwrap(), b"new", "{way}");
        assert_eq!(st.len, 3);
        assert_eq!(
            stat(&f).unwrap().unwrap(),
            st,
            "{way}: the stat is the file's"
        );
        let mode = fs::metadata(f.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "{way}: permissions kept");
        // a new file
        let n = at(&root, "a/n.txt");
        landed(write_atomic(&n, Write::Create, &temp_name, |w| {
            w.write_all(b"n")
        }));
        assert_eq!(fs::read(n.path()).unwrap(), b"n");
        // a failed fill leaves the file and no temp file
        let e = write_atomic(&f, Write::Create, &temp_name, |_| {
            Err(io::Error::other("no"))
        });
        assert!(e.is_err());
        assert_eq!(fs::read(f.path()).unwrap(), b"new");
        assert_eq!(fs::read_dir(root.join("a")).unwrap().count(), 2, "{way}");
        // a folder at the file's place is never replaced
        assert_eq!(
            write_atomic(&at(&root, "a"), Write::Create, &temp_name, |w| w
                .write_all(b"x"))
            .unwrap()
            .err(),
            Some(Refusal::NotFile)
        );
    });
}

#[cfg(unix)]
#[test]
fn a_removal_takes_only_the_file_it_was_given() {
    both_ways(|way| {
        let (_t, root) = tmp(&format!("remove-{way}"));
        let f = at(&root, "a/b.txt");
        let seen = stat(&f).unwrap().unwrap();
        fs::write(f.path(), b"changed!").unwrap();
        assert_eq!(
            remove_file(&f, Some(&seen)).unwrap(),
            Ok(false),
            "{way}: changed"
        );
        let seen = stat(&f).unwrap().unwrap();
        assert_eq!(remove_file(&f, Some(&seen)).unwrap(), Ok(true), "{way}");
        assert!(!f.path().exists());
        // the matching files of a folder, never a link
        for n in [".x.tmp", ".y.tmp", "keep.txt"] {
            fs::write(root.join("a").join(n), b"t").unwrap();
        }
        std::os::unix::fs::symlink(root.join("a/keep.txt"), root.join("a/.z.tmp")).unwrap();
        let removed = remove_matching(&at(&root, "a"), &|n| {
            n.to_str().is_some_and(|n| n.ends_with(".tmp"))
        })
        .unwrap();
        assert_eq!(removed, Ok(2), "{way}");
        assert!(root.join("a/keep.txt").exists());
        assert!(fs::symlink_metadata(root.join("a/.z.tmp"))
            .unwrap()
            .is_symlink());
    });
}

#[cfg(unix)]
#[test]
fn folders_are_made_beneath_the_root() {
    both_ways(|way| {
        let (_t, root) = tmp(&format!("mkdir-{way}"));
        let d = at(&root, "a/x/y");
        assert_eq!(create_dirs(&d).unwrap(), Ok(()), "{way}");
        assert!(root.join("a/x/y").is_dir());
        assert_eq!(create_dirs(&d).unwrap(), Ok(()), "{way}: again");
        assert_eq!(
            create_dirs(&at(&root, "a/b.txt/z")).unwrap(),
            Err(Refusal::NotFile),
            "{way}"
        );
    });
}

/// A pipe at the file's place is looked at, never opened (opening one would wait for a writer).
#[cfg(unix)]
#[test]
fn a_pipe_is_refused_without_being_opened() {
    let (_t, root) = tmp("pipe");
    let p = root.join("a/p");
    let made = std::process::Command::new("mkfifo").arg(&p).status();
    if !made.is_ok_and(|s| s.success()) {
        panic!("mkfifo failed: the row needs a pipe");
    }
    both_ways(|way| {
        assert_eq!(read_all(&at(&root, "a/p")), Err(Refusal::NotFile), "{way}");
    });
}

/// A file swapped for a folder between a removal's look and its unlink: the typed refusal, the
/// folder left, never a raw error.
#[cfg(unix)]
#[test]
fn a_file_swapped_for_a_folder_before_the_unlink_is_refused() {
    let (_t, root) = tmp("unlink-folder");
    let f = at(&root, "a/b.txt");
    let p = f.path();
    hook::before(hook::Step::Unlink, move || {
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
    });
    assert_eq!(
        remove_file(&f, None).unwrap_or_else(|e| panic!("a raw error: {e}")),
        Err(Refusal::NotFile),
        "a folder met at the unlink is the typed refusal, never a raw error"
    );
    assert!(f.path().is_dir(), "the folder is left");
}

/// The stat of a write that landed (anything else fails the row).
fn landed(w: io::Result<Found<Wrote>>) -> Stat {
    match w.unwrap().unwrap() {
        Wrote::Landed(st, _) => st,
        Wrote::Replaced => panic!("the write gave up: another file at its place"),
    }
}

/// The two ways a write-back takes the file's place: the swap where the file system has one
/// (Linux, macOS), then the look again and a plain rename (forced).
fn both_renames(f: impl Fn(&str)) {
    f("swap");
    force_recheck::with(|| f("look-again"));
}

/// The names in the folder `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    n.sort();
    n
}

/// The device and inode of the file at `p`.
fn id(p: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(p).unwrap();
    (m.dev(), m.ino())
}

/// A write-back ([`Write::Replace`]) never makes the file, and never writes over a file that
/// isn't the one it looked at: missing at its look or at its rename, it gives up as missing
/// (nothing made, no temp file left); another file at its place (at its caller's look, or an
/// app's rename-save just before the rename) is left as it is ([`Wrote::Replaced`]); a folder
/// put there is the typed refusal; the file it looked at is replaced, its permissions kept.
/// Through the swap and through the look again, each counted. The plants:
/// `writeback-creates-missing` fails it at "a deleted file came back",
/// `writeback-skips-identity` at "the app's file was lost".
#[test]
fn a_write_back_replaces_only_the_file_it_looked_at() {
    use std::os::unix::fs::PermissionsExt;
    both_renames(|way| {
        let (_t, root) = tmp(&format!("replace-{way}"));
        let dir = root.join("a");
        let f = at(&root, "a/b.txt");
        let replace = |seen| Write::Replace { seen };
        let new = |w: &mut File| w.write_all(b"new");
        let ours = |w: &mut File| w.write_all(b"ours");
        // missing at the look: nothing made
        let n = at(&root, "a/none.txt");
        let w = write_atomic(&n, replace(None), &temp_name, new).unwrap();
        assert!(
            !n.path().exists(),
            "{way}: a deleted file came back (missing at the look)"
        );
        assert_eq!(
            w.err(),
            Some(Refusal::Missing),
            "{way}: missing at the look"
        );
        // missing at the rename: nothing made, no temp file left
        let p = f.path();
        hook::before(hook::Step::Rename, move || fs::remove_file(&p).unwrap());
        let w = write_atomic(&f, replace(Some(id(&f.path()))), &temp_name, new).unwrap();
        assert!(
            !f.path().exists(),
            "{way}: a deleted file came back (missing at the rename)"
        );
        assert_eq!(
            w.err(),
            Some(Refusal::Missing),
            "{way}: missing at the rename"
        );
        assert!(names(&dir).is_empty(), "{way}: no temp file left");
        // the file it looked at: replaced, its permissions kept
        fs::write(f.path(), b"old").unwrap();
        fs::set_permissions(f.path(), fs::Permissions::from_mode(0o640)).unwrap();
        let st = landed(write_atomic(
            &f,
            replace(Some(id(&f.path()))),
            &temp_name,
            new,
        ));
        assert_eq!(fs::read(f.path()).unwrap(), b"new", "{way}: replaced");
        assert_eq!(
            stat(&f).unwrap().unwrap(),
            st,
            "{way}: the stat is the file's"
        );
        let mode = fs::metadata(f.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "{way}: permissions kept");
        assert_eq!(names(&dir), ["b.txt"], "{way}: no temp file left");
        // another file at its caller's look: left as it is
        let elsewhere = id(&root.parent().unwrap().join("out/b.txt"));
        let w = write_atomic(&f, replace(Some(elsewhere)), &temp_name, ours).unwrap();
        assert_eq!(
            fs::read(f.path()).unwrap(),
            b"new",
            "{way}: the app's file was lost (another file at the caller's look)"
        );
        assert!(matches!(w, Ok(Wrote::Replaced)), "{way}: {w:?}");
        // an app's rename-save just before the rename: its file left as it is
        let (app, p) = (dir.join(".app-save"), f.path());
        fs::write(&app, b"app").unwrap();
        let app_id = id(&app);
        hook::before(hook::Step::Rename, move || fs::rename(&app, &p).unwrap());
        let w = write_atomic(&f, replace(Some(id(&f.path()))), &temp_name, ours).unwrap();
        assert_eq!(
            fs::read(f.path()).unwrap(),
            b"app",
            "{way}: the app's file was lost (an app's rename-save before the rename)"
        );
        assert_eq!(id(&f.path()), app_id, "{way}: the app's file was lost");
        assert!(matches!(w, Ok(Wrote::Replaced)), "{way}: {w:?}");
        assert_eq!(names(&dir), ["b.txt"], "{way}: no temp file left");
        // a folder put at its place just before the rename: the typed refusal, the folder left
        let p = f.path();
        hook::before(hook::Step::Rename, move || {
            fs::remove_file(&p).unwrap();
            fs::create_dir(&p).unwrap();
        });
        let w = write_atomic(&f, replace(Some(id(&f.path()))), &temp_name, new).unwrap();
        assert_eq!(
            w.err(),
            Some(Refusal::NotFile),
            "{way}: a folder at the rename"
        );
        assert!(f.path().is_dir(), "{way}: the folder is left");
        assert_eq!(names(&dir), ["b.txt"], "{way}: no temp file left");
    });
    // both ways ran: the look again everywhere, the swap where the platform has one
    let (swaps, again) = swapped::counts();
    eprintln!("{}", swapped::line());
    assert!(again > 0, "the look again never ran: {}", swapped::line());
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(
            swaps > 0,
            "the swap never ran here (the file system refused it): {}",
            swapped::line()
        );
    }
}
