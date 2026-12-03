//! The move lock at the daemon's boot (the Steward's shape A, 12-02).
//!
//! A home move (K5's, its undo, K2's Move back) holds
//! `<user home>/.k2-move.lock` (`k2_core::home_move::MOVE_LOCK_NAME`)
//! across its renames, and closes `daemon.lock` before it renames anything
//! (Windows can't rename a folder with a file open inside it). So every
//! daemon takes the move lock at boot, before it reads the home's layout,
//! opens `daemon.lock` or anything in the home, and lets it go only once it
//! holds `daemon.lock`: a daemon never starts on a half-moved home, and a
//! mover that finds `daemon.lock` free knows no daemon is starting either.
//!
//! Only a move in progress stops a boot (the Steward's M1): a holder still
//! there after [`WAIT`] (Move back waits on the person's answer, which
//! Windows Hello gives up on after two minutes) stops this start with
//! [`EXIT_MOVE_IN_PROGRESS`] so its supervisor starts it again later (the
//! Windows supervisor reads 76 as "wait"). A lock file that can't be used
//! at all (a folder or a link at its name, a file this user can't write, as
//! `sudo k2-daemon` could leave) is logged loudly on stderr and the boot
//! goes on: every mover refuses through that file, so no move can run
//! meanwhile.
//!
//! Only a start that becomes the daemon takes it: `--version` / `--help`
//! and the helpers `run` dispatches instead (the vault-run helper, the
//! agent-exec helper, the skin gateway, the Windows keep-alive supervisor)
//! never take it and never say anything about it ([`skips_lock`]).
//!
//! Those helpers create nothing in the home before a live daemon answers
//! (checked 12-03), so none can make a `~/.k2` while a move renames it.
//! The vault-run helper connects to the daemon's socket (`$K2_HOOK_SOCK`)
//! and writes only to its child's pipes and its own stdout and stderr; a
//! secret file it passes on is one the daemon made, and the run folder it
//! removes afterwards is the daemon's (`vault/run.rs`). The agent-exec
//! helper writes only `0` into an existing cgroup's `cgroup.procs`, opened
//! without create (`agent_fence::join_cgroup`), applies its fence and execs
//! the agent. The skin gateway opens files read-only and proxies to the
//! daemon (`skin_gateway`). The Windows keep-alive supervisor's
//! single-instance guard is a named kernel mutex, and its child's stdio is
//! null with the program's folder as its working folder (`keep_alive`).
//! Their log lines go to stderr (`log_debug!`). K2's first check, which
//! every start of a brand-k2 build runs before its mode, only reads the
//! home, apart from `move_back::clean_stray`, which removes a Move back's
//! leftover link file and makes nothing.
//!
//! K2 0.46.19 and older never take this lock. They never move a home
//! either: the mover is always the newer program (K5's move runs inside
//! K5's daemon after K5's takeover stopped K2, and K5 takes nothing over
//! from a K2 older than 0.46.20; Move back is K2 0.46.20's).
//!
//! With the home override set the lock is skipped only when the override
//! is somewhere other than the user home's `.k2` or `.k5` (rigs and tests
//! run many daemons that way at once; no mover touches such a home).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use k2_core::home_move::{lock_move, MoveLock, MoveLockError};

/// How long a starting daemon waits for a move in progress.
pub const WAIT: Duration = Duration::from_secs(150);

/// The exit when a move still holds the lock after [`WAIT`]: "busy, start
/// me again later" (launchd and systemd start it again; the Windows
/// supervisor reads it as "wait").
pub const EXIT_MOVE_IN_PROGRESS: i32 = crate::keep_alive::EXIT_ALREADY_RUNNING;

static HELD: Mutex<Vec<MoveLock>> = Mutex::new(Vec::new());

fn canon(p: &Path) -> PathBuf {
    let c = dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if cfg!(windows) {
        PathBuf::from(c.to_string_lossy().to_lowercase())
    } else {
        c
    }
}

/// The user homes whose move lock the boot takes: the user record's (K2's
/// Move back and the bridge's checks) and the one the home resolver names
/// (K5's move), once each. None when the home override points anywhere
/// but one of their `.k2` / `.k5` folders.
pub fn homes_for(home_override: Option<&Path>, user_record: Option<&Path>, resolver: Option<&Path>) -> Vec<PathBuf> {
    let candidates: Vec<&Path> = [user_record, resolver].into_iter().flatten().collect();
    if let Some(over) = home_override {
        let over = canon(over);
        let inside = candidates.iter().any(|h| [k2_core::paths::k2_home_in(h), k2_core::paths::k5_home_in(h)].iter().any(|d| canon(d) == over));
        if !inside {
            return Vec::new();
        }
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for h in candidates {
        if !out.iter().any(|o| canon(o) == canon(h)) {
            out.push(h.to_path_buf());
        }
    }
    out
}

fn homes() -> Vec<PathBuf> {
    let over = k2_core::paths::home_override();
    let record = k2_core::k5_bridge::real_home::real_user_home();
    let resolver = k2_core::paths::home_dir();
    homes_for(over.as_deref(), record.as_deref(), resolver.as_deref())
}

/// Whether this start is only `--version` / `--help`: it boots nothing,
/// so it takes no lock (and leaves no lock file behind). The same reading
/// as the early dispatch's (`daemon_main::print_only`), never a second one.
pub fn only_prints(raw_args: &[OsString]) -> bool {
    crate::daemon_main::print_only(raw_args).is_some()
}

/// Whether this start takes no move lock: it only prints, or it becomes a
/// helper (`daemon_main::runs_as_helper`), not the daemon.
pub fn skips_lock(raw_args: &[OsString]) -> bool {
    only_prints(raw_args) || crate::daemon_main::runs_as_helper(raw_args)
}

/// What taking the lock for `homes` came to.
#[derive(Debug)]
pub enum Taken {
    /// Held for every home whose lock file can be used; the others (each
    /// with why) can't be used, and no move runs through them.
    Locked { unusable: Vec<String> },
    /// A move (or another daemon's start) still holds one after `wait`.
    Busy(String),
}

/// Take the move lock for each of `homes`, waiting up to `wait` for a
/// holder; the locks taken are kept for this process until [`release`].
pub fn take_for(homes: &[PathBuf], wait: Duration) -> Taken {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    let mut unusable = Vec::new();
    for home in homes {
        match lock_move(home, wait) {
            Ok(l) => held.push(l),
            Err(MoveLockError::Held(w)) => return Taken::Busy(w),
            Err(MoveLockError::Unusable(w)) => unusable.push(w),
        }
    }
    Taken::Locked { unusable }
}

/// The boot's step: take the move lock (see the module docs), only for a
/// start that becomes the daemon ([`skips_lock`]). A move still in progress
/// after [`WAIT`] stops this process with [`EXIT_MOVE_IN_PROGRESS`]; a lock
/// file that can't be used never stops it. Everything it says goes to
/// stderr (the daemon's log), never stdout.
pub fn take_or_exit(raw_args: &[OsString]) {
    if skips_lock(raw_args) {
        return;
    }
    match take_for(&homes(), WAIT) {
        Taken::Locked { unusable } => {
            for why in unusable {
                eprintln!("[daemon/boot] WARNING: {why}. Starting anyway; no home move can run until it is a plain file this user can write.");
            }
        }
        Taken::Busy(why) => {
            eprintln!("[daemon/boot] a home move is in progress ({why}): not starting now; start again later");
            std::process::exit(EXIT_MOVE_IN_PROGRESS);
        }
    }
}

/// Let the move lock go: once `daemon.lock` is held, or before this
/// process becomes something other than the daemon (a helper, the
/// supervisor).
pub fn release() {
    HELD.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Whether this process holds it (tests).
pub fn held() -> bool {
    !HELD.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// The order, as a property of the sources (the Steward's bite: a boot
    /// that ignores the move lock): K2's first check takes the move lock
    /// right after its two helper modes and before it reads the home; a
    /// K5 build takes it right after where the first check would be; the
    /// daemon lets it go only after `daemon.lock` is held, and before it
    /// becomes a helper or the supervisor.
    #[test]
    fn the_boot_takes_the_move_lock_before_the_home_and_daemon_lock() {
        let boot = include_str!("k5_handover/boot.rs");
        let first = &boot[boot.find("pub fn first(").expect("first()")..];
        let first = &first[..first.find("\n}\n").expect("end of first()")];
        let take = first.find("crate::boot_move_lock::take_or_exit(").expect("the first check takes the move lock");
        for before in ["person_check(raw_args)", "move_back_mode::asked(raw_args)"] {
            assert!(first.find(before).expect(before) < take, "{before} runs before the move lock");
        }
        for after in ["decide(real_user_home()", "first_check()", "tidy(raw_args"] {
            assert!(take < first.find(after).expect(after), "{after} runs before the move lock is taken");
        }

        let main = include_str!("daemon_main.rs");
        let run = &main[main.find("pub fn run()").expect("run()")..];
        let first_call = run.find("crate::k5_handover::boot::first(&raw_args);").expect("first()");
        let k5_take = run.find("crate::boot_move_lock::take_or_exit(").expect("a K5 build takes the move lock in run()");
        assert!(first_call < k5_take);
        assert_eq!(run[..k5_take].trim_end().lines().last().map(str::trim), Some("#[cfg(k2_bridge_receive)]"), "the K5 take is compiled only into a build without the first check");
        for helper in ["vault::run::run_from_args", "agent_fence::run_from_args", "skin_gateway::run_from_args", "keep_alive::run()"] {
            let at = run.find(helper).unwrap_or_else(|| panic!("{helper}"));
            let release = run[..at].rfind("release_boot_move_lock();").unwrap_or_else(|| panic!("no release before {helper}"));
            assert!(k5_take < release && !run[release..at].contains("\n    if "), "the release before {helper} must be in its own branch");
        }
        let lock = main.find("if let Err(e) = acquire_daemon_singleton(&k2_dir, inherited_lock)").expect("the singleton lock");
        let release = main[lock..].find("release_boot_move_lock();").expect("released after daemon.lock is held");
        let migrate = main.find("k2_core::migration_home::migrate_home_dir()").expect("the K2SO move");
        assert!(migrate < lock + release, "the K2SO home move runs under the move lock");
    }

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("k5-bootlock-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// Another holder: its own open of the lock file (a separate open file,
    /// so the lock conflicts even inside this process), as a mover's.
    fn hold_elsewhere(home: &Path) -> std::fs::File {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(k2_core::home_move::move_lock_path(home))
            .unwrap();
        f.try_lock().expect("free");
        f
    }

    /// The runtime half of the bite on the boot (B4 checks the order in the
    /// source): while a mover holds the lock the boot's step really waits,
    /// and goes on as soon as the mover lets go; a holder that stays past
    /// the wait is "busy".
    #[test]
    fn a_booting_daemon_waits_while_a_mover_holds_the_lock() {
        let home = tmp("wait");
        let mover = hold_elsewhere(&home);
        let t = Instant::now();
        assert!(matches!(take_for(std::slice::from_ref(&home), Duration::from_millis(800)), Taken::Busy(_)), "busy while the mover holds it");
        assert!(t.elapsed() >= Duration::from_millis(800), "waited the whole wait");
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            drop(mover);
        });
        let t = Instant::now();
        let r = take_for(std::slice::from_ref(&home), Duration::from_secs(20));
        let waited = t.elapsed();
        let_go.join().unwrap();
        assert!(matches!(r, Taken::Locked { ref unusable } if unusable.is_empty()), "{r:?}");
        assert!(waited >= Duration::from_millis(500) && waited < Duration::from_secs(10), "waited for the mover, then went on ({waited:?})");
        release();
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The Steward's S3 and "both homes": the override skips the lock only
    /// when it is outside the user home's .k2 / .k5; both homes are locked
    /// when they differ, once when they are the same folder.
    #[test]
    fn the_homes_the_boot_locks() {
        let a = tmp("home-a");
        let b = tmp("home-b");
        let elsewhere = tmp("override");
        assert_eq!(homes_for(None, Some(&a), Some(&b)), vec![a.clone(), b.clone()], "both homes");
        assert_eq!(homes_for(None, Some(&a), Some(&a)), vec![a.clone()], "one folder, once");
        let a_slash = PathBuf::from(format!("{}{}", a.display(), std::path::MAIN_SEPARATOR));
        assert_eq!(homes_for(None, Some(&a), Some(&a_slash)).len(), 1, "one folder spelled twice, once");
        assert_eq!(homes_for(Some(&elsewhere.join(".k2")), Some(&a), Some(&b)), Vec::<PathBuf>::new(), "an override elsewhere skips the lock");
        for inside in [k2_core::paths::k2_home_in(&a), k2_core::paths::k5_home_in(&a), k2_core::paths::k2_home_in(&b)] {
            std::fs::create_dir_all(&inside).unwrap();
            assert_eq!(homes_for(Some(&inside), Some(&a), Some(&b)), vec![a.clone(), b.clone()], "an override at {} still locks", inside.display());
        }
        for d in [a, b, elsewhere] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// The Steward's ask: the boot's reading of "only prints" is the early
    /// dispatch's, for every argv that matters; a start that boots never
    /// skips the lock, and one that only prints never takes it.
    #[test]
    fn only_prints_is_exactly_what_the_early_dispatch_prints_for() {
        let s = |v: &[&str]| std::iter::once("k2-daemon").chain(v.iter().copied()).map(OsString::from).collect::<Vec<_>>();
        let mut cases: Vec<Vec<OsString>> = Vec::new();
        for flag in ["--version", "-V", "--help", "-h"] {
            cases.push(s(&[flag]));
            cases.push(s(&["--keep-alive", flag]));
            cases.push(s(&[flag, "--keep-alive"]));
        }
        cases.push(s(&["--host", "-h"]));
        cases.push(s(&["--keep-alive"]));
        cases.push(s(&["--k5-move-back"]));
        cases.push(s(&[]));
        cases.push(s(&["--Version", "-v", "-H", "help", "version"]));
        #[cfg(unix)]
        let not_utf8 = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'-', b'h', 0xff])
        };
        #[cfg(windows)]
        let not_utf8 = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[b'-' as u16, b'h' as u16, 0xD800])
        };
        cases.push(vec![OsString::from("k2-daemon"), not_utf8.clone()]);
        cases.push(vec![OsString::from("k2-daemon"), not_utf8, OsString::from("--version")]);
        for argv in cases {
            // The early dispatch's own reading, on the strings it gets.
            let dispatch = crate::daemon_main::print_only(&argv).is_some();
            let as_strings: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
            let expected = as_strings.iter().skip(1).any(|a| a.as_str() == "--version" || a.as_str() == "-V" || a.as_str() == "--help" || a.as_str() == "-h");
            assert_eq!(dispatch, expected, "{argv:?}: the early dispatch's reading");
            assert_eq!(only_prints(&argv), dispatch, "{argv:?}: the boot's lock and the early dispatch disagree");
        }
    }

    /// The release pass's red (12-02): only a start that becomes the daemon
    /// takes the lock; every helper `run` dispatches, and --version /
    /// --help, skip it (and so never print about it).
    #[test]
    fn only_the_daemon_takes_the_move_lock() {
        let argv = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let mut helpers = vec![
            argv(&["k2-daemon", crate::vault::run::ARG, "--secret", "KEY", "--", "/bin/sh"]),
            argv(&["k2-daemon", crate::vault::run::ARG, "--", "prog", "--version"]),
            argv(&["k2-daemon", k2_core::agent_fence::ARG, "x"]),
            argv(&["k2-daemon", "--skin-gateway", "--listen", "127.0.0.1:1"]),
            argv(&["k2-daemon", "--listen", "127.0.0.1:1", "--skin-gateway"]),
            argv(&["k2-daemon", "--version"]),
            argv(&["k2-daemon", "-h"]),
        ];
        if cfg!(windows) {
            helpers.push(argv(&["k2-daemon", crate::keep_alive::ARG]));
        }
        for a in &helpers {
            assert!(skips_lock(a), "{a:?} takes the move lock");
        }
        let mut daemons = vec![argv(&["k2-daemon"]), argv(&["k2-daemon", "--k5-move-back-not-a-mode"]), argv(&["k2-daemon", "--vault-runx"])];
        if !cfg!(windows) {
            // Off Windows --keep-alive is not a mode: the daemon boots.
            daemons.push(argv(&["k2-daemon", crate::keep_alive::ARG]));
        }
        for a in &daemons {
            assert!(!skips_lock(a), "{a:?} boots the daemon but skips the move lock");
        }
    }

    #[test]
    fn version_and_help_take_no_lock() {
        let argv = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        for v in [&["k2-daemon", "--version"][..], &["k2-daemon", "-V"], &["k2-daemon", "--help"], &["k2-daemon", "-h"], &["k2-daemon", "--keep-alive", "--version"]] {
            assert!(only_prints(&argv(v)), "{v:?}");
        }
        for v in [&["k2-daemon"][..], &["k2-daemon", "--keep-alive"], &["k2-daemon", "--k5-move-back"]] {
            assert!(!only_prints(&argv(v)), "{v:?}");
        }
    }

    /// The bad lock files of the Steward's M1: each lets the boot go on and
    /// makes every mover refuse.
    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    fn bad_lock_files() -> Vec<(&'static str, Box<dyn Fn(&Path)>)> {
        let mut v: Vec<(&'static str, Box<dyn Fn(&Path)>)> = vec![("a folder at its name", Box::new(|p: &Path| std::fs::create_dir_all(p).unwrap()))];
        #[cfg(unix)]
        {
            v.push((
                "a link at its name",
                Box::new(|p: &Path| {
                    let target = p.with_extension("target");
                    std::fs::write(&target, b"").unwrap();
                    std::os::unix::fs::symlink(&target, p).unwrap();
                }),
            ));
            v.push((
                "a file this user can't write",
                Box::new(|p: &Path| {
                    use std::os::unix::fs::PermissionsExt;
                    // As `sudo k2-daemon` would leave it: not this user's to open.
                    assert_ne!(unsafe { libc::geteuid() }, 0, "run as a normal user: root opens any file");
                    std::fs::write(p, b"").unwrap();
                    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
                }),
            ));
        }
        #[cfg(windows)]
        {
            v.push((
                "a link at its name",
                Box::new(|p: &Path| {
                    let target = p.with_extension("target");
                    std::fs::write(&target, b"").unwrap();
                    std::os::windows::fs::symlink_file(&target, p).expect("a file symlink (needs an elevated or developer-mode session)");
                }),
            ));
            v.push((
                "a file this user can't write",
                Box::new(|p: &Path| {
                    std::fs::write(p, b"").unwrap();
                    let mut perm = std::fs::metadata(p).unwrap().permissions();
                    perm.set_readonly(true);
                    std::fs::set_permissions(p, perm).unwrap();
                }),
            ));
        }
        v
    }

    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    fn clear_lock_path(p: &Path) {
        if let Ok(m) = std::fs::symlink_metadata(p) {
            if m.is_dir() {
                std::fs::remove_dir_all(p).unwrap();
            } else {
                #[allow(clippy::permissions_set_readonly_false)]
                {
                    let mut perm = m.permissions();
                    perm.set_readonly(false);
                    let _ = std::fs::set_permissions(p, perm);
                }
                std::fs::remove_file(p).unwrap();
            }
        }
        let _ = std::fs::remove_file(p.with_extension("target"));
    }

    /// A home as K5's move leaves it: a real ~/.k5 and ~/.k2 linking to it.
    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    fn moved_home(tag: &str) -> PathBuf {
        let home = tmp(tag);
        let k5 = k2_core::paths::k5_home_in(&home);
        std::fs::create_dir_all(&k5).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(k5.join("k2.db"), b"db").unwrap();
        k2_core::home_move::make_dir_link(&k5, &k2_core::paths::k2_home_in(&home), k2_core::home_move::LinkStyle::native()).unwrap();
        home
    }

    /// No stored rows name ~/.k5 (a home with no database).
    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    struct NoRows;
    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    impl k2_core::k5_bridge::move_back::StoredPaths for NoRows {
        fn rollback(&self, _k5: &Path) -> k2_core::k5_bridge::move_back::Journal {
            k2_core::k5_bridge::move_back::Journal::NoJournal
        }
        fn rows_under_k5(&self, _k5: &Path) -> Result<usize, String> {
            Ok(0)
        }
    }

    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    fn move_back(home: &Path) -> Result<k2_core::k5_bridge::move_back::Done, k2_core::k5_bridge::move_back::Refusal> {
        use k2_core::k5_bridge::move_back;
        let ok = || Ok::<(), String>(());
        move_back::run(&move_back::Deps {
            real_home: home,
            uid: k2_core::k5_bridge::moved::own_uid(),
            code: k2_core::k5_bridge::moved::code_check(),
            keychain: &k2_core::k5_bridge::keychain::MemKeychain::new(),
            stored: &NoRows,
            confirm: &ok,
            crash: &move_back::NoCrash,
            now: 1_800_000_000,
        })
    }

    /// The Steward's M1: a lock file that can't be used never stops the
    /// daemon's boot (it goes on and says so), while Move back and K5's move
    /// both refuse through it and change nothing.
    #[test]
    #[cfg(k2_bridge_serve)] // Move back is K2's (brand k2 only)
    fn an_unusable_lock_file_lets_the_daemon_boot_and_every_mover_refuses() {
        use k2_core::k5_bridge::move_back::{layout, Layout, Refusal};
        for (what, make) in bad_lock_files() {
            // The daemon's boot: goes on, with the warning.
            let home = moved_home("m1");
            let lock = k2_core::home_move::move_lock_path(&home);
            make(&lock);
            let t = Instant::now();
            let taken = take_for(std::slice::from_ref(&home), Duration::from_secs(5));
            assert!(t.elapsed() < Duration::from_secs(4), "{what}: no wait for a lock that can't be used");
            assert!(matches!(&taken, Taken::Locked { unusable } if unusable.len() == 1), "{what}: the boot goes on, warned: {taken:?}");
            release();
            // Move back refuses and changes nothing.
            match move_back(&home) {
                Err(Refusal::MoveLock(why)) => assert!(why.contains(k2_core::home_move::MOVE_LOCK_NAME), "{what}: {why}"),
                other => panic!("{what}: Move back {other:?}"),
            }
            assert_eq!(layout(&home), Ok(Layout::Linked), "{what}: Move back changed nothing");
            clear_lock_path(&lock);
            let _ = k2_core::home_move::remove_dir_link(&k2_core::paths::k2_home_in(&home));
            std::fs::remove_dir_all(&home).unwrap();

            // K5's move refuses and changes nothing.
            let home = tmp("m1-move");
            std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).unwrap();
            let lock = k2_core::home_move::move_lock_path(&home);
            make(&lock);
            let names = k2_core::home_move::FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() };
            let run = k2_core::home_move::run_move_at(&home, &names, &k2_core::home_move::SystemEnv, "K5 test").expect("runs");
            assert!(matches!(run.outcome, k2_core::home_move::MoveOutcome::Refused(k2_core::home_move::Refusal::MoveLockUnusable { .. })), "{what}: K5's move {:?}", run.outcome);
            assert!(std::fs::symlink_metadata(k2_core::paths::k5_home_in(&home)).is_err(), "{what}: nothing moved");
            clear_lock_path(&lock);
            std::fs::remove_dir_all(&home).unwrap();
        }
    }
}

#[cfg(all(test, windows))]
#[path = "boot_move_lock_win_tests.rs"]
mod win_tests;
