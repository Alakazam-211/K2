//! The real `k2-daemon` binary refuses a command line it doesn't take
//! (exit 2, a usage line) and reads no home: an unknown argument once booted
//! a real daemon, and a K5 daemon given brand k2's `--k5-person-check` took
//! over the person's `~/.k2`. Each run gets a temp home with a `~/.k2` and a
//! marker in it; after the run the folder is still a plain folder with the
//! marker, and there is no `~/.k5`. A run still going after 20 s booted:
//! it is killed and the test fails.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// 0.47.3, through the real process path: K5's app runs the daemon with
/// `--k5-vault-sweep` (`takeover::entry::run_vault_sweep`, the undo's
/// call). With no undo of a K5 takeover running here it refuses (exit 1),
/// says why, and deletes nothing: it refuses before it opens the keychain.
/// The user record's real home is read, so a machine with a K5 takeover
/// in progress fails this test loudly instead of running it.
#[cfg(all(target_os = "macos", k2_bridge_receive))]
#[test]
fn the_apps_vault_sweep_runs_the_daemon_which_refuses_without_an_undo() {
    let home = k2_core::k5_bridge::real_home::real_user_home().expect("a user record");
    let journal = k2_core::k5_bridge::handoff::journal_dir(&home).expect("a journal folder").join(k2_core::takeover::plan::JOURNAL_FILE);
    assert!(std::fs::symlink_metadata(&journal).is_err(), "a K5 takeover is in progress on this machine ({}): run this on a compute node", journal.display());
    let e = k2_core::takeover::entry::run_vault_sweep(Path::new(env!("CARGO_BIN_EXE_k2-daemon"))).expect_err("refused");
    assert!(e.contains("(exit 1)"), "{e}");
    assert!(e.contains("no K5 takeover is in progress") && e.contains("nothing was deleted"), "{e}");
}

struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("k2-argv-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(p.join(".k2")).expect("temp home");
        std::fs::write(p.join(".k2").join("marker"), b"K2's own folder").expect("marker");
        Home(p)
    }

    fn untouched(&self) {
        let k2 = self.0.join(".k2");
        let meta = std::fs::symlink_metadata(&k2).expect("~/.k2 still there");
        assert!(meta.is_dir() && !meta.file_type().is_symlink(), "~/.k2 is still a plain folder");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const REPARSE_POINT: u32 = 0x400;
            assert_eq!(meta.file_attributes() & REPARSE_POINT, 0, "~/.k2 is not a junction");
        }
        assert_eq!(std::fs::read(k2.join("marker")).expect("marker"), b"K2's own folder");
        assert!(!self.0.join(".k5").exists(), "no ~/.k5 was made");
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run the daemon with `args` and a temp home; (exit code, stdout, stderr).
fn run(home: &Path, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_k2-daemon"));
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().into_owned();
        if k.starts_with("K2_") || k.starts_with("K5_") || k.starts_with("K2SO_") {
            cmd.env_remove(&k);
        }
    }
    cmd.env("HOME", home).env("USERPROFILE", home).env("K2_HOME", home.join(".k2"));
    let mut child = cmd.spawn().expect("start k2-daemon");
    let start = Instant::now();
    loop {
        if child.try_wait().expect("wait").is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("k2-daemon {args:?} was still running after 20 s: it booted instead of answering");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().expect("output");
    (
        out.status.code().expect("an exit code"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// This build's modes, as its own `--help` lists them.
fn help() -> String {
    let home = Home::new();
    let (code, out, _) = run(&home.0, &["--help"]);
    assert_eq!(code, 0);
    home.untouched();
    out
}

#[test]
fn an_unknown_argument_is_refused_and_no_home_is_read() {
    for args in [&["--not-a-mode"][..], &["serve"], &["--foo", "--vault-run"]] {
        let home = Home::new();
        let (code, _, err) = run(&home.0, args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains("unknown argument"), "{args:?}: {err}");
        home.untouched();
    }
}

#[test]
fn the_other_brand_s_person_check_moves_nothing() {
    let brand_k2 = help().contains("--k5-person-check");
    let home = Home::new();
    let (code, _, err) = run(&home.0, &["--k5-person-check", "restore"]);
    if brand_k2 {
        // Brand k2's own mode: nobody can answer in a test (4), nothing read.
        assert_eq!(code, 4, "brand k2: {err}");
    } else {
        assert_eq!(code, 2, "brand k5 has no person check: {err}");
        assert!(err.contains("unknown argument"), "{err}");
    }
    home.untouched();
}

#[test]
fn a_known_argument_still_works() {
    let home = Home::new();
    let (code, out, _) = run(&home.0, &["--version"]);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), format!("k2-daemon {}", env!("CARGO_PKG_VERSION")));
    home.untouched();
    let h = help();
    assert!(h.contains("--vault-run") && h.contains("any other argument is refused"), "{h}");
}
