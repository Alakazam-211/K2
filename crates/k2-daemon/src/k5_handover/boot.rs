//! The first thing K2's daemon does (PRD 11.2, v2.1 V2).
//!
//! Called at the very top of `daemon_main::run`, before the vault and fence
//! helpers, the keep-alive supervisor, the hand-off receive
//! (`K2_HANDOFF_FD`), the singleton lock and anything that reads an
//! environment override:
//! 1. a pending switch to K5 (the flag in the user record's home, fail
//!    closed) stops the daemon with exit 77. Nothing skips this: not
//!    `K2_ALLOW_MULTI_DAEMON`, not `K2_HANDOFF_FD`, not `K2_HOME` or `HOME`;
//! 2. `--retire-k2-vault-keys` runs (it refuses on its own while pending,
//!    and is meant for after K5's commit, when the marker is there);
//!    Before 2 and 3, the move lock (`crate::boot_move_lock`): a daemon
//!    starting while a home move runs waits for it;
//! 3. the home moved to K5 (`k5_bridge::moved`, facts only: ~/.k2 a link
//!    into a private ~/.k5 whose marker names K5's signed daemon) stops it:
//!    one log line, out of its supervisor, exit 77. K5's folder without
//!    those facts stops it too, but leaves the supervisor alone: a file
//!    alone never stops K2 for good.

use std::ffi::OsString;

use k2_core::k5_bridge::pending::{first_check, pending_in, FirstCheck};
use k2_core::k5_bridge::real_home::real_user_home;
use k2_core::k5_bridge::retire::VAULT_MODE_ARG;
use k2_core::k5_bridge::EXIT_STOPPED_FOR_K5;

/// What the first check decided, for a given home and argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot {
    /// Go on with the normal start.
    Go,
    /// Stop with exit 77 (a pending switch); the line to log.
    StopPending(String),
    /// Run the vault retire mode.
    Retire,
}

/// The decision before the marker step, over explicit inputs (tests).
pub fn decide(real_home: Option<&std::path::Path>, raw_args: &[OsString]) -> Boot {
    if let Some(home) = real_home {
        let p = pending_in(home);
        if p.is_pending() {
            let line = FirstCheck::Pending(p).line().unwrap_or_default();
            return Boot::StopPending(line);
        }
    }
    if raw_args.get(1).is_some_and(|a| a == VAULT_MODE_ARG) {
        return Boot::Retire;
    }
    Boot::Go
}

/// `k2-daemon --k5-person-check <restore|cleanup>`: the person's step for
/// K2's app on Windows (Windows Hello, else the credential prompt), with
/// the fixed words for that id. It starts nothing and reads nothing of the
/// home, so it may run while a switch is pending (that is when Restore
/// needs it). Exit 0 approved, 3 declined, 4 nobody can answer, 2 usage.
/// Elsewhere it answers 4: the app asks the person itself.
fn person_check(raw_args: &[OsString]) -> Option<i32> {
    use k2_core::k5_bridge::person::{reason, PERSON_CHECK_ARG, PERSON_UNAVAILABLE};
    if raw_args.get(1).is_none_or(|a| a != PERSON_CHECK_ARG) {
        return None;
    }
    let id = match raw_args.get(2..) {
        Some([id]) => id.to_str().unwrap_or(""),
        _ => return Some(2),
    };
    let Some(words) = reason(id) else { return Some(2) };
    #[cfg(windows)]
    {
        use k2_core::k5_bridge::person::{PERSON_DECLINED, PERSON_OK};
        return Some(match crate::vault::windows_presence::confirm(words) {
            crate::vault::windows_presence::Answer::Approved => PERSON_OK,
            crate::vault::windows_presence::Answer::Declined(_) => PERSON_DECLINED,
            crate::vault::windows_presence::Answer::Unavailable(_) => PERSON_UNAVAILABLE,
        });
    }
    #[allow(unreachable_code)]
    {
        let _ = words;
        Some(PERSON_UNAVAILABLE)
    }
}

/// Run the first check for this process; returns only when the daemon may
/// go on.
pub fn first(raw_args: &[OsString]) {
    if let Some(code) = person_check(raw_args) {
        std::process::exit(code);
    }
    // Move back (PRD 12.3.5): the person-confirmed way from an unconfirmed
    // move back to K2's own folder. It runs while a switch looks pending
    // (that is when it is needed) and decides from facts under the lock.
    if super::move_back_mode::asked(raw_args) {
        std::process::exit(super::move_back_mode::run(raw_args));
    }
    // The move lock (the Steward's shape A): before this process reads or
    // changes the home, wait out a home move in progress; held until the
    // daemon holds daemon.lock (`daemon_main`), so it never starts on a
    // half-moved home.
    crate::boot_move_lock::take_or_exit(raw_args);
    match decide(real_user_home().as_deref(), raw_args) {
        Boot::StopPending(line) => {
            eprintln!("[daemon/boot] {line}");
            std::process::exit(EXIT_STOPPED_FOR_K5);
        }
        Boot::Retire => {
            let args: Vec<String> = raw_args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
            std::process::exit(super::retire_mode::run(&args));
        }
        Boot::Go => {}
    }
    let c = first_check();
    if let Some(line) = c.line() {
        eprintln!("[daemon/boot] {line}");
    }
    match c {
        // Moved, and the facts agree: out of the supervisor, for good.
        FirstCheck::MovedToK5(_) => std::process::exit(crate::k5_home::stop_for_good()),
        // K5's folder without the facts (or a switch that began since the
        // check above): start nothing, but leave the supervisor alone, so a
        // forged file never stops K2 for good.
        FirstCheck::Unconfirmed(_) | FirstCheck::Pending(_) => std::process::exit(EXIT_STOPPED_FOR_K5),
        FirstCheck::Go => {}
    }
    tidy(raw_args, real_user_home().as_deref());
}

/// A Move back stopped after its second rename left a link file that
/// points nowhere: remove it (nothing live changes). Only a start that
/// becomes the daemon tidies, holding the move lock; a helper start
/// (`boot_move_lock::skips_lock`) leaves it, so it never races a Move back
/// that is between its steps (b) and (c).
fn tidy(raw_args: &[OsString], home: Option<&std::path::Path>) {
    if crate::boot_move_lock::skips_lock(raw_args) {
        return;
    }
    if let Some(home) = home {
        match k2_core::k5_bridge::move_back::clean_stray(home) {
            Ok(0) => {}
            Ok(n) => eprintln!("[daemon/boot] removed {n} link file(s) a move back left"),
            Err(e) => eprintln!("[daemon/boot] a move back's link file stays: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::k5_bridge::pending::PENDING_FILE;

    fn home() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("k5-boot-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join(".k2")).unwrap();
        d
    }

    fn argv(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    /// K5's home-move hooks (lane L4) are compiled only into a build that
    /// receives the switch: brand k2 (this build) and every partner brand
    /// have no call to them (the Steward's v2.4 review, rule 6). The
    /// release job checks the same on the built programs' symbols.
    #[test]
    fn brand_k2_has_no_home_move_boot_call() {
        let daemon_main = include_str!("../daemon_main.rs");
        let ptyd = include_str!("../../../k2-core/src/terminal/ptyd/client.rs");
        let gated = |src: &str, call: &str| {
            let lines: Vec<&str> = src.lines().collect();
            let at: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains(call)).map(|(i, _)| i).collect();
            assert!(!at.is_empty(), "{call} not found");
            for i in at {
                assert_eq!(lines[i - 1].trim(), "#[cfg(k2_bridge_receive)]", "{call} at line {} isn't compiled out", i + 1);
            }
        };
        gated(daemon_main, "k2_core::home_rewrite::at_boot(");
        gated(daemon_main, "k2_core::home_move::finish_after_ready(");
        gated(ptyd, "previous: crate::home_move::previous_homes(home),");
        const { assert!(!cfg!(k2_bridge_receive), "brand k2 never receives the switch") };
    }

    /// The person-check helper takes only the fixed reason ids, never
    /// words from its caller.
    /// A Move back's leftover link file (`~/.k2` moved back, the link file
    /// to the gone `~/.k5` still there): only a start that becomes the
    /// daemon removes it; a helper start leaves it (the Steward, 12-03).
    #[test]
    fn only_a_daemon_start_tidies_a_move_backs_link_file() {
        let h = std::env::temp_dir().join(format!("k5-tidy-{}", uuid::Uuid::new_v4()));
        let k5 = k2_core::paths::k5_home_in(&h);
        std::fs::create_dir_all(&k5).unwrap();
        let link = h.join(format!("{}1800000000", k2_core::k5_bridge::move_back::LINK_PREFIX));
        k2_core::home_move::make_dir_link(&k5, &link, k2_core::home_move::LinkStyle::native()).unwrap();
        std::fs::rename(&k5, k2_core::paths::k2_home_in(&h)).unwrap();
        assert!(matches!(k2_core::k5_bridge::move_back::layout(&h), Ok(k2_core::k5_bridge::move_back::Layout::AfterB { .. })));
        for helper in [vec!["k2-daemon", crate::vault::run::ARG, "--", "x"], vec!["k2-daemon", k2_core::agent_fence::ARG], vec!["k2-daemon", "--skin-gateway"], vec!["k2-daemon", "--version"]] {
            tidy(&argv(&helper), Some(&h));
            assert!(std::fs::symlink_metadata(&link).is_ok(), "{helper:?} removed the link file");
        }
        tidy(&argv(&["k2-daemon"]), Some(&h));
        assert!(std::fs::symlink_metadata(&link).is_err(), "the daemon's start removes it");
        assert!(std::fs::symlink_metadata(k2_core::paths::k2_home_in(&h)).unwrap().is_dir());
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn the_person_check_takes_only_fixed_reasons() {
        assert_eq!(person_check(&argv(&["k2-daemon"])), None);
        assert_eq!(person_check(&argv(&["k2-daemon", "--k5-person-check"])), Some(2));
        assert_eq!(person_check(&argv(&["k2-daemon", "--k5-person-check", "approve paying 500 dollars"])), Some(2));
        assert_eq!(person_check(&argv(&["k2-daemon", "--k5-person-check", "restore", "extra"])), Some(2));
        #[cfg(not(windows))]
        assert_eq!(person_check(&argv(&["k2-daemon", "--k5-person-check", "restore"])), Some(4), "only Windows asks through the daemon");
    }

    /// T44 (the rule): with a pending flag the daemon stops, whatever the
    /// arguments ask for, the retire mode included.
    #[test]
    fn t44_pending_stops_first_for_every_argv() {
        let h = home();
        std::fs::write(h.join(".k2").join(PENDING_FILE), b"{}").unwrap();
        for a in [vec!["k2-daemon"], vec!["k2-daemon", VAULT_MODE_ARG], vec!["k2-daemon", "--keep-alive"], vec!["k2-daemon", "--skin-gateway"]] {
            assert!(matches!(decide(Some(&h), &argv(&a)), Boot::StopPending(_)), "{a:?}");
        }
        std::fs::remove_file(h.join(".k2").join(PENDING_FILE)).unwrap();
        assert_eq!(decide(Some(&h), &argv(&["k2-daemon"])), Boot::Go);
        assert_eq!(decide(Some(&h), &argv(&["k2-daemon", VAULT_MODE_ARG])), Boot::Retire);
    }

    /// T44's order, as a property of `run`'s source: the first check is the
    /// first statement after argv is read, before the hand-off receive, the
    /// singleton lock, and every read of K2_ALLOW_MULTI_DAEMON / K2_HANDOFF_FD.
    #[test]
    fn t44_the_check_runs_before_the_handoff_and_the_lock() {
        let src = include_str!("../daemon_main.rs");
        let run = src.find("pub fn run()").expect("run()");
        let body = &src[run..];
        let first = body.find("crate::k5_handover::boot::first(&raw_args)").expect("the first check is in run()");
        let raw = body.find("let raw_args").expect("argv");
        assert!(raw < first);
        // Nothing but comments and attributes between argv and the check,
        // except the command-line refusal (crate::daemon_argv): it reads
        // argv alone (no home, no environment) and only exits 2 on a
        // command line this build doesn't take, so it can't open a way
        // past a pending switch. daemon_argv_tests keeps it before this.
        let refusal = [
            "if let Err(usage) = crate::daemon_argv::check(&raw_args) {",
            "eprintln!(\"{usage}\");",
            "std::process::exit(crate::daemon_argv::EXIT_USAGE);",
            "}",
        ];
        let mut refusal_seen = 0;
        for line in body[raw..first].lines().skip(1) {
            let t = line.trim();
            if t.is_empty() || t.starts_with("//") || t.starts_with("#[") {
                continue;
            }
            assert!(refusal_seen < refusal.len() && t == refusal[refusal_seen], "code before the first check: {t}");
            refusal_seen += 1;
        }
        assert!(refusal_seen == 0 || refusal_seen == refusal.len(), "the command-line refusal before the first check is cut short");
        for later in ["successor_receive()", "acquire_daemon_singleton(&k2_dir", "vault::run::ARG", "agent_fence::ARG", "keep_alive::run()"] {
            let at = body.find(later).unwrap_or_else(|| panic!("{later} in run's file"));
            assert!(first < at, "{later} runs before the first check");
        }
        // The environment escapes are read only after it.
        for var in ["K2_ALLOW_MULTI_DAEMON", "K2_HANDOFF_FD"] {
            if let Some(at) = src.find(&format!("var_os(\"{var}\")")) {
                assert!(at > run + first || at < run, "{var} read in run() before the first check");
            }
        }
    }
}
