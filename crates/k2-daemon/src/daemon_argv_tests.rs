use std::ffi::OsString;

use super::*;

fn argv(a: &[&str]) -> Vec<OsString> {
    std::iter::once("k2-daemon").chain(a.iter().copied()).map(OsString::from).collect()
}

fn ok(a: &[&str]) -> bool {
    check(&argv(a)).is_ok()
}

#[test]
fn the_daemon_itself_and_the_common_modes() {
    assert!(ok(&[]), "no arguments: the daemon");
    for a in [&["--version"][..], &["-V"], &["--help"], &["-h"], &["--garbage", "--version"], &["--help", "--garbage"]] {
        assert!(ok(a), "{a:?}: prints, never boots");
    }
    assert!(ok(&["--vault-run", "--secret", "KEY", "--", "/bin/sh", "--anything", "--version"]));
    assert!(ok(&["--agent-exec", "whatever", "it", "reads"]));
    assert!(ok(&["--skin-gateway", "--listen", "127.0.0.1:1"]));
    assert!(ok(&["--listen", "127.0.0.1:1", "--skin-gateway"]), "the helper's own parser takes it from here");
}

#[test]
fn anything_else_is_refused_with_a_usage_line() {
    for a in [
        &["--not-a-mode"][..],
        &["--vault-runx"],
        &["--k5-move-back-not-a-mode"],
        &["serve"],
        &["--foo", "--vault-run"],
        &["--foo", "--k5-person-check", "restore"],
        &[""],
    ] {
        let e = check(&argv(a)).expect_err(&format!("{a:?} must be refused"));
        assert!(e.starts_with("k2-daemon: unknown argument "), "{e}");
        assert!(e.contains("nothing was started"), "{e}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let v = vec![OsString::from("k2-daemon"), OsString::from_vec(vec![0xff, 0xfe])];
        assert!(check(&v).is_err(), "a token that isn't UTF-8 is no mode");
    }
}

#[test]
fn the_keep_alive_supervisor_is_windows_and_alone() {
    assert_eq!(ok(&["--keep-alive"]), cfg!(windows));
    assert!(!ok(&["--keep-alive", "--extra"]));
}

#[test]
fn each_brand_takes_its_own_handover_modes_and_never_the_other_s() {
    let k2 = cfg!(k2_bridge_serve);
    assert_eq!(ok(&["--k5-person-check", "restore"]), k2, "brand k2's daemon asks the person; K5's has no such mode");
    assert_eq!(ok(&["--k5-move-back"]), k2);
    assert_eq!(ok(&["--retire-k2-vault-keys", "--confirm-here"]), k2);
    assert_eq!(ok(&["--k5-home-undo"]), cfg!(all(unix, k2_bridge_receive)), "K5's takeover undo, macOS and Linux");
}

#[test]
fn a_finder_launch_s_process_serial_number_is_the_daemon_on_macos_only() {
    assert_eq!(ok(&["-psn_0_12345"]), cfg!(target_os = "macos"));
    assert!(!ok(&["-psn_0_12345", "--foo"]));
}

/// Every mode the daemon's dispatch answers, by the expression `run` (or
/// the K2 handover's first check) compares the argument with, and its word.
/// A mode added to the dispatch fails this test until it is listed here and
/// in [`modes`].
const DISPATCHED: &[(&str, &str, fn() -> bool)] = &[
    ("crate::vault::run::ARG", "--vault-run", || true),
    ("k2_core::agent_fence::ARG", "--agent-exec", || true),
    ("\"--skin-gateway\"", "--skin-gateway", || true),
    ("crate::keep_alive::ARG", "--keep-alive", || cfg!(windows)),
    ("crate::k5_takeover::UNDO_HOME_ARG", "--k5-home-undo", || cfg!(all(unix, k2_bridge_receive))),
    ("crate::k5_takeover::VAULT_SWEEP_ARG", "--k5-vault-sweep", || cfg!(all(target_os = "macos", k2_bridge_receive))),
    ("PERSON_CHECK_ARG", "--k5-person-check", || cfg!(k2_bridge_serve)),
    ("MOVE_BACK_ARG", "--k5-move-back", || cfg!(k2_bridge_serve)),
    ("VAULT_MODE_ARG", "--retire-k2-vault-keys", || cfg!(k2_bridge_serve)),
];

/// The argument comparisons in a piece of source: `a == X` and `a != X`.
fn compared(src: &str) -> Vec<String> {
    let mut out = vec![];
    for op in ["a == ", "a != "] {
        let mut rest = src;
        while let Some(i) = rest.find(op) {
            rest = &rest[i + op.len()..];
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':' || c == '"' || c == '-')).unwrap_or(rest.len());
            out.push(rest[..end].to_string());
        }
    }
    out
}

fn between<'a>(src: &'a str, from: &str, to: &str) -> &'a str {
    let i = src.find(from).unwrap_or_else(|| panic!("no {from:?}"));
    let j = src[i..].find(to).unwrap_or_else(|| panic!("no {to:?} after {from:?}")) + i;
    &src[i..j]
}

#[test]
fn every_mode_the_daemon_dispatches_is_on_the_list() {
    let main = include_str!("daemon_main.rs");
    let run = between(main, "pub fn run() {", "tokio::runtime::Builder::new_multi_thread()");
    let boot = include_str!("k5_handover/boot.rs");
    let first = between(boot, "pub fn first(", "\n}\n");
    let person = between(boot, "fn person_check(", "\n}\n");
    let decide = between(boot, "pub fn decide(", "\n}\n");
    let back = between(include_str!("k5_handover/move_back_mode.rs"), "pub fn asked(", "\n}\n");
    let mut found = vec![];
    for src in [run, first, person, decide, back] {
        found.extend(compared(src));
    }
    assert!(found.len() >= 6, "the scan found the dispatch: {found:?}");
    for f in &found {
        assert!(
            DISPATCHED.iter().any(|(expr, _, _)| expr == f),
            "the daemon dispatches on {f}, which isn't on the argument list (daemon_argv::modes and this test's DISPATCHED)"
        );
    }
    // `first` hands over to `person_check` and Move back by function, not by
    // comparing: both are on the list through their own comparisons.
    assert!(first.contains("person_check(raw_args)") && first.contains("move_back_mode::asked(raw_args)"));
    let listed: Vec<&str> = modes().iter().map(|m| m.arg).collect();
    for (expr, word, here) in DISPATCHED {
        assert_eq!(listed.contains(word), here(), "{expr} ({word}) in this build's list: expected {}", here());
        assert_eq!(ok(&[word]), here(), "{word} accepted by check in this build: expected {}", here());
    }
    // And nothing on the list that the dispatch doesn't answer.
    for m in modes() {
        let printed = crate::daemon_main::print_only(&["k2-daemon", m.arg]).is_some();
        assert!(printed || DISPATCHED.iter().any(|(_, w, _)| *w == m.arg), "{} is listed but nothing dispatches on it", m.arg);
    }
}

#[test]
fn the_check_runs_first_in_run_before_any_home() {
    let main = include_str!("daemon_main.rs");
    let run = between(main, "pub fn run() {", "tokio::runtime::Builder::new_multi_thread()");
    let check_at = run.find("crate::daemon_argv::check(&raw_args)").expect("run checks the command line");
    for later in ["k5_handover::boot::first", "boot_move_lock::take_or_exit", "crate::vault::run::run_from_args", "handoff::capture_process_context"] {
        let at = run.find(later).unwrap_or_else(|| panic!("{later} in run"));
        assert!(check_at < at, "the argument check comes before {later}");
    }
}

#[test]
fn help_lists_this_build_s_modes() {
    let h = help_lines();
    assert!(h.contains("--vault-run") && h.contains("--skin-gateway"), "{h}");
    assert_eq!(h.contains("--k5-person-check"), cfg!(k2_bridge_serve), "{h}");
    assert!(!h.contains("--version"), "the print modes are in the help's own lines");
    assert!(!h.contains("--k5-vault-sweep"), "the undo's internal step is never listed: {h}");
}
