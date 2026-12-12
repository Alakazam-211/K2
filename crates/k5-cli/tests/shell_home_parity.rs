//! The shell CLI's home is the k5 command's (the 0.47.0 blocker, 12-04).
//! Brand k5 resolves `~/.k5` on a fresh machine and holds a home beside
//! K2's (`k2_client::k5_bridge::home_choice`); the shell it carries used to
//! spell `~/.k2` whatever the binary resolved. Now brand k5's shell takes
//! the binary's answer on every hand-off (`K5_SHELL_HOME`, inside the
//! user's home after links are resolved), runs the same rule as a script,
//! and on a home on hold says the binary's line and writes nothing.
//!
//! - A fresh K5 machine (only `~/.k5`): a verb the binary hands to the
//!   shell reaches the daemon, from both sides, and no `~/.k2` appears.
//! - Air-gap reads the brand's home's `settings.json`.
//! - A home on hold (K2's home here with nothing chosen, or a switch
//!   pending): the binary hands nothing over and the shell run as a
//!   script refuses, each with the same line and exit 77, writing nothing.
//! - The handed home is refused outside the user's home, links resolved.
//! - The script-mode rule is the binary's, state by state.
//!
//! Brand k2's shell has none of it (its home is `~/.k2`, as before): each
//! test says what holds there.

#![cfg(unix)]

mod common;

use common::parity::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

/// This build receives the switch to K5 (brand k5): its home follows
/// `home_choice`, and its shell finds that home itself.
const K5: bool = cfg!(k2_bridge_receive);

static N: AtomicUsize = AtomicUsize::new(0);

/// A temporary user home, removed after.
struct Home {
    dir: PathBuf,
    home: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "k5-shell-home-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Home { dir, home }
    }

    /// Every path under the home, sorted: what a run must leave as it was.
    /// (Only the hold test reads it, in a brand with the K5 bridge.)
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    fn tree(&self) -> Vec<String> {
        fn walk(d: &Path, root: &Path, out: &mut Vec<String>) {
            let Ok(rd) = std::fs::read_dir(d) else { return };
            for e in rd {
                let p = e.unwrap().path();
                out.push(p.strip_prefix(root).unwrap().display().to_string());
                if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
                    walk(&p, root, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.home, &self.home, &mut out);
        out.sort();
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn env(cmd: &mut Command, home: &Path, extra: &[(&str, &str)]) {
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").expect("a PATH"))
        .env("HOME", home)
        .env("LANG", "C.UTF-8");
    for (k, v) in extra {
        cmd.env(k, v);
    }
}

/// The brand's shell CLI run as a script (no k5 command in the call).
fn shell<S: AsRef<std::ffi::OsStr>>(home: &Path, args: &[S], extra: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new("bash");
    cmd.arg(shell_cli()).args(args);
    env(&mut cmd, home, extra);
    cmd.output().expect("run the shell CLI")
}

/// The k5 command.
fn front<S: AsRef<std::ffi::OsStr>>(home: &Path, args: &[S]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args);
    env(&mut cmd, home, &[]);
    cmd.output().expect("run the k5 command")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A verb with a request the parity rig compares (the binary answers it).
const VERB: &str = "domain";

/// A line the binary always hands to the shell: an unknown verb with a
/// word that is not UTF-8 (the binary answers UTF-8 lines only; the same
/// line front_binary.rs hands over). The shell's connection gate reads the
/// port and token in its home, then it says the command is unknown (exit
/// 1); read from the wrong home, it says it can't connect.
fn handed() -> Vec<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    let line = vec![
        std::ffi::OsString::from("nosuchverb"),
        std::ffi::OsString::from_vec(b"x\xff".to_vec()),
    ];
    assert_eq!(
        k5_cli::front::route(&line),
        k5_cli::front::Route::Fallthrough,
        "the binary answers {line:?} itself now: pick another fall-through line"
    );
    line
}

/// The shell's line for [`handed`] once its gate passed.
const UNKNOWN: &str = "Unknown command: nosuchverb\n";

/// A fresh K5 machine (the user home holds only the brand's home, `~/.k5`
/// in brand k5) with the daemon's port and token there: a verb the binary
/// hands to the shell gets past the shell's connection gate, from the k5
/// command (its hand-off passes the home) and from the shell run as a
/// script (the rule finds it), and `domain list` sends its one request
/// alike from both sides of the parity rig. No `~/.k2` is ever made (the
/// rig fails a run that finds one). Brand k2: the same, over `~/.k2`.
#[test]
fn a_fresh_machine_reaches_the_daemon_from_both_sides() {
    let h = Home::new("fresh");
    let brand = h.home.join(if K5 { ".k5" } else { ".k2" });
    std::fs::create_dir_all(&brand).unwrap();
    std::fs::write(brand.join("heartbeat.port"), "1").unwrap();
    std::fs::write(brand.join("heartbeat.token"), "tok").unwrap();
    for (side, out) in [
        ("k5 command", front(&h.home, &handed())),
        ("shell script", shell(&h.home, &handed(), &[])),
    ] {
        assert_eq!(out.status.code(), Some(1), "{side}: {out:?}");
        assert!(
            text(&out.stderr).starts_with(UNKNOWN),
            "{side} didn't get past the gate: {}",
            text(&out.stderr)
        );
    }
    if K5 {
        assert!(
            std::fs::symlink_metadata(h.home.join(".k2")).is_err(),
            "a ~/.k2 was made"
        );
    }
    let rig = Rig::new(VERB, "fresh");
    let want = if K5 { ".k5" } else { ".k2" };
    assert_eq!(rig.k2home, rig.home.join(want));
    rig.check(&case(
        "list on a fresh machine",
        &["list"],
        &[],
        vec![ok(r#"{"ok":true,"domains":[]}"#)],
        owner_and_port,
        0,
        1,
    ));
    if K5 {
        assert!(
            std::fs::symlink_metadata(rig.home.join(".k2")).is_err(),
            "a ~/.k2 was made"
        );
    }
}

/// Air-gap reads the brand's home's settings.json: `connect login` (which
/// refuses under air-gap before anything else) is refused with the file
/// in `~/.k5` alone in brand k5 (`~/.k2` in brand k2), from the script and
/// from a hand-off (the binary's answer), and not with air-gap off there.
#[test]
fn air_gap_reads_the_brand_s_home() {
    let h = Home::new("airgap");
    let brand = h.home.join(if K5 { ".k5" } else { ".k2" });
    std::fs::create_dir_all(&brand).unwrap();
    let handed = brand.to_str().unwrap().to_string();
    let says_airgap = |o: &Output| text(&o.stderr).contains("air-gap is on");
    std::fs::write(brand.join("settings.json"), r#"{"airgap": true}"#).unwrap();
    for (how, out) in [
        ("script", shell(&h.home, &["connect", "login"], &[])),
        (
            "hand-off",
            shell(&h.home, &["connect", "login"], &[(SHELL_HOME, &handed)]),
        ),
    ] {
        assert_eq!(out.status.code(), Some(1), "{how}: {out:?}");
        assert!(says_airgap(&out), "{how}: {}", text(&out.stderr));
    }
    std::fs::write(brand.join("settings.json"), r#"{"airgap": false}"#).unwrap();
    let out = shell(&h.home, &["connect", "login"], &[]);
    assert!(!says_airgap(&out), "air-gap off: {}", text(&out.stderr));
    if K5 {
        assert!(
            std::fs::symlink_metadata(h.home.join(".k2")).is_err(),
            "a ~/.k2 was made"
        );
    }
}

/// The variable a hand-off names the home in.
const SHELL_HOME: &str = k5_cli::called_as::SHELL_HOME_VAR;

/// A server that kept K2's home (brand k5: K5's daemon recorded it,
/// `home_choice::keep_k2_home`): the k5 command and its shell agree on
/// `~/.k2` in place. A verb the binary hands over gets past the shell's
/// connection gate with `~/.k2`'s port and token from both sides, air-gap
/// is read from `~/.k2/settings.json` from both sides (and the hand-off
/// names `~/.k2`), nothing holds, and no `~/.k5` appears. Brand k2: the
/// same home is its own.
#[test]
fn a_servers_kept_home_is_k2_from_both_sides() {
    let h = Home::new("kept");
    let k2 = h.home.join(".k2");
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::write(k2.join("heartbeat.port"), "1").unwrap();
    std::fs::write(k2.join("heartbeat.token"), "tok").unwrap();
    #[cfg(k2_bridge_receive)]
    {
        use k2_client::k5_bridge::home_choice as hc;
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        hc::keep_k2_home(&h.home, uid).expect("record the server's decision");
        assert_eq!(hc::home_in(&h.home), k2, "the binary's home");
        assert_eq!(hc::command_line_hold_in(&h.home), None);
        let resolved = k5_cli::home::k2_home_with(|_| None, || Some(h.home.clone())).expect("the k5 command's home");
        assert_eq!(resolved, k2, "the k5 command's resolved home");
    }
    for (side, out) in [
        ("k5 command", front(&h.home, &handed())),
        ("shell script", shell(&h.home, &handed(), &[])),
    ] {
        assert_eq!(out.status.code(), Some(1), "{side}: {out:?}");
        assert!(
            text(&out.stderr).starts_with(UNKNOWN),
            "{side} didn't get past the gate with ~/.k2's port and token: {}",
            text(&out.stderr)
        );
    }
    std::fs::write(k2.join("settings.json"), r#"{"airgap": true}"#).unwrap();
    let handed_home = k2.to_str().unwrap().to_string();
    for (how, out) in [
        ("script", shell(&h.home, &["connect", "login"], &[])),
        (
            "hand-off",
            shell(&h.home, &["connect", "login"], &[(SHELL_HOME, &handed_home)]),
        ),
    ] {
        assert_eq!(out.status.code(), Some(1), "{how}: {out:?}");
        assert!(text(&out.stderr).contains("air-gap is on"), "{how} didn't read ~/.k2: {}", text(&out.stderr));
    }
    assert!(
        std::fs::symlink_metadata(h.home.join(".k5")).is_err(),
        "a ~/.k5 was made beside the kept home"
    );
    assert!(std::fs::symlink_metadata(&k2).unwrap().is_dir(), "~/.k2 is still the real folder");
}

/// A home on hold (brand k5): K2's home here with nothing chosen, then a
/// switch pending. The k5 command hands nothing to its shell, its own
/// verbs that read the home stop too, and the shell run as a script
/// refuses, each with the same line on stderr, nothing on stdout and exit
/// 77 (a help word still answers); neither writes anything under the user home (no
/// `~/.k5` appears, K2's home is as it was). Brand k2 holds nothing: the
/// same home is its own, the line is never said and exit 77 never comes.
// A brand with no K5 bridge (a partner's) has no hold: k2_client::k5_bridge
// is configured out there.
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
#[test]
fn a_home_on_hold_hands_nothing_over_and_writes_nothing() {
    // Brand k5's lines (home_choice exists in a brand k5 build only); in
    // brand k2 the words no run there may say.
    #[cfg(k2_bridge_receive)]
    let (undecided, pending_line) = {
        use k2_client::k5_bridge::home_choice as hc;
        (hc::HELD_UNDECIDED_LINE, hc::HELD_PENDING_LINE)
    };
    #[cfg(not(k2_bridge_receive))]
    let (undecided, pending_line) = ("K5 isn't set up yet", "Finishing the switch to K5");
    let h = Home::new("held");
    let k2 = h.home.join(".k2");
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::write(k2.join("heartbeat.port"), "1").unwrap();
    std::fs::write(k2.join("heartbeat.token"), "k2-own").unwrap();
    let pending = k2.join(k2_client::k5_bridge::pending::PENDING_FILE);
    for (state, line) in [("undecided", undecided), ("pending", pending_line)] {
        if state == "pending" {
            std::fs::write(&pending, "{}").unwrap();
        }
        let before = h.tree();
        for (side, out) in [
            ("k5 command", front(&h.home, &handed())),
            ("shell script", shell(&h.home, &handed(), &[])),
            // A verb the binary answers itself, by reading the home.
            (
                "k5 command, a native verb",
                front(&h.home, &["agent", "list"]),
            ),
        ] {
            if K5 {
                assert_eq!(out.status.code(), Some(77), "{state}, {side}: {out:?}");
                assert_eq!(text(&out.stdout), "", "{state}, {side}");
                assert_eq!(text(&out.stderr), format!("{line}\n"), "{state}, {side}");
            } else {
                assert_ne!(
                    out.status.code(),
                    Some(77),
                    "{state}, {side} in brand k2: {out:?}"
                );
                assert!(
                    !text(&out.stderr).contains(line),
                    "{state}, {side} in brand k2"
                );
            }
            if K5 {
                assert_eq!(
                    h.tree(),
                    before,
                    "{state}, {side} wrote under the user home"
                );
            }
        }
        // The bare help on hold: the page where the home holds a port and
        // a token (K2's, while a switch is pending), else the hold's line
        // and exit 77 (no port or token is there by design); never "can't
        // connect".
        let out = front(&h.home, &["--help"]);
        let said = text(&out.stderr);
        assert!(
            !said.contains("Cannot connect"),
            "{state}, help on hold: {out:?}"
        );
        if K5 && out.status.code() != Some(0) {
            assert_eq!(
                out.status.code(),
                Some(77),
                "{state}, help on hold: {out:?}"
            );
            assert_eq!(said, format!("{line}\n"), "{state}, help on hold");
        }
        if K5 && state == "undecided" {
            assert_eq!(
                out.status.code(),
                Some(77),
                "undecided: no port or token: {out:?}"
            );
        }
    }
}

/// The handed home is taken only inside the user's home, links resolved
/// (brand k5): outside it, through a link out of it, relative or empty,
/// it is refused with one line and exit 1, before anything is read. A home
/// inside it is used as handed, even where the script's rule would pick
/// another (the shell takes the binary's answer, never its own guess): an
/// air-gap file there is read. Brand k2's shell never reads the variable.
#[test]
fn the_handed_home_stays_inside_the_user_s_home() {
    let h = Home::new("bound");
    let outside = h.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("settings.json"), r#"{"airgap": true}"#).unwrap();
    let link = h.home.join(".k5");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let refused = |o: &Output| text(&o.stderr).contains(&format!("{SHELL_HOME} ("));
    let bad = [
        "/".to_string(),
        outside.display().to_string(),
        link.display().to_string(),
        link.join("..")
            .join("..")
            .join("outside")
            .display()
            .to_string(),
        ".k5".to_string(),
        String::new(),
    ];
    for value in &bad {
        let out = shell(&h.home, &["connect", "login"], &[(SHELL_HOME, value)]);
        if K5 {
            assert_eq!(out.status.code(), Some(1), "{value:?}: {out:?}");
            assert!(refused(&out), "{value:?}: {}", text(&out.stderr));
            assert!(!text(&out.stderr).contains("air-gap"), "{value:?} was read");
        } else {
            assert!(
                !refused(&out),
                "brand k2 read {SHELL_HOME}: {}",
                text(&out.stderr)
            );
        }
    }
    // Inside: a folder of its own, not the rule's ~/.k5.
    std::fs::remove_file(&link).unwrap();
    let alt = h.home.join("alt");
    std::fs::create_dir_all(&alt).unwrap();
    std::fs::write(alt.join("settings.json"), r#"{"airgap": true}"#).unwrap();
    let out = shell(
        &h.home,
        &["connect", "login"],
        &[(SHELL_HOME, alt.to_str().unwrap())],
    );
    if K5 {
        assert!(
            text(&out.stderr).contains("air-gap is on"),
            "the handed home wasn't read: {out:?}"
        );
    } else {
        assert!(
            !text(&out.stderr).contains("air-gap is on"),
            "brand k2 read {SHELL_HOME}"
        );
    }
    // Inside and not there yet (a fresh machine's ~/.k5): taken.
    let out = shell(
        &h.home,
        &["connect", "login"],
        &[(SHELL_HOME, h.home.join(".k5").to_str().unwrap())],
    );
    assert!(!refused(&out), "{}", text(&out.stderr));
}

/// The script-mode rule (brand k5's stand-in, `_k5_home_rule`) is the
/// binary's (`home_choice::home_in` and `command_line_hold_in`) in every
/// state of a user home. Brand k2's shell carries none of it.
#[test]
fn the_script_rule_is_the_binary_s() {
    let script = std::fs::read_to_string(shell_cli()).expect("the shell CLI");
    #[cfg(not(k2_bridge_receive))]
    {
        assert!(
            !script.contains("\n_k5_home_rule() {"),
            "brand k2's shell has K5's home rule"
        );
        assert!(!script.contains("\n_k5_shell_home; export K2_HOME"));
    }
    #[cfg(k2_bridge_receive)]
    script_rule_against_the_binary_s(&script);
}

/// [`the_script_rule_is_the_binary_s`] in brand k5: each state's home and
/// hold, from the stand-in's `_k5_home_rule` and from `home_choice`.
#[cfg(k2_bridge_receive)]
fn script_rule_against_the_binary_s(script: &str) {
    let from = script
        .find("\n_k5_dir() {")
        .expect("the stand-in's functions")
        + 1;
    let to = script
        .find("\n_k5_shell_home; export K2_HOME")
        .expect("the stand-in's call");
    let functions = &script[from..to];
    use k2_client::k5_bridge::home_choice as hc;
    let pending = k2_client::k5_bridge::pending::PENDING_FILE;
    type Setup = fn(&Path);
    let fresh_choice: Setup = |h| {
        let p = hc::start_fresh_path(h).expect("a journal folder");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"{}").unwrap();
    };
    // A server's decision (K5's daemon writes it there).
    let kept: Setup = |h| {
        let p = hc::keep_path(h).expect("a journal folder");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"{}").unwrap();
    };
    // K2's home as a person has it; and the folder an earlier K5 left on a
    // computer with no K2 (`hc::K5_LEFT_IN_K2_HOME`).
    let k2s_home: Setup = |h| {
        std::fs::create_dir_all(h.join(".k2")).unwrap();
        std::fs::write(h.join(".k2/k2.db"), b"db").unwrap();
    };
    let leftover: Setup = |h| {
        std::fs::create_dir_all(h.join(".k2")).unwrap();
        std::fs::write(h.join(".k2/.cli-install.lock"), b"").unwrap();
    };
    let states: Vec<(&str, Box<dyn Fn(&Path)>)> = vec![
        ("nothing", Box::new(|_| {})),
        (
            "K2's home",
            Box::new(k2s_home),
        ),
        (
            "K2's home, pending",
            Box::new(move |h| {
                k2s_home(h);
                std::fs::write(h.join(".k2").join(pending), b"{}").unwrap();
            }),
        ),
        (
            "K2's home, Start fresh",
            Box::new(move |h| {
                k2s_home(h);
                fresh_choice(h);
            }),
        ),
        ("K5's leftover lock", Box::new(leftover)),
        ("an empty ~/.k2", Box::new(|h| std::fs::create_dir_all(h.join(".k2")).unwrap())),
        (
            "the leftover lock and the Linux unit's logs",
            Box::new(move |h| {
                leftover(h);
                std::fs::write(h.join(".k2/daemon.stdout.log"), b"").unwrap();
                std::fs::write(h.join(".k2/daemon.stderr.log"), b"a line").unwrap();
            }),
        ),
        (
            "the leftover lock and a file",
            Box::new(move |h| {
                leftover(h);
                std::fs::write(h.join(".k2/note"), b"").unwrap();
            }),
        ),
        (
            "a lock that holds something",
            Box::new(move |h| {
                leftover(h);
                std::fs::write(h.join(".k2/.cli-install.lock"), b"x").unwrap();
            }),
        ),
        (
            "a link at the lock's name",
            Box::new(|h| {
                std::fs::create_dir_all(h.join(".k2")).unwrap();
                std::os::unix::fs::symlink("/dev/null", h.join(".k2/.cli-install.lock")).unwrap();
            }),
        ),
        (
            "the leftover lock, Start fresh",
            Box::new(move |h| {
                leftover(h);
                fresh_choice(h);
            }),
        ),
        (
            "the leftover lock, pending",
            Box::new(move |h| {
                leftover(h);
                std::fs::write(h.join(".k2").join(pending), b"{}").unwrap();
            }),
        ),
        (
            "moved",
            Box::new(|h| {
                std::fs::create_dir_all(h.join(".k5")).unwrap();
                std::os::unix::fs::symlink(".k5", h.join(".k2")).unwrap();
            }),
        ),
        (
            "a link elsewhere",
            Box::new(|h| {
                std::fs::create_dir_all(h.join("disk")).unwrap();
                std::os::unix::fs::symlink(h.join("disk"), h.join(".k2")).unwrap();
            }),
        ),
        (
            "a link elsewhere, Start fresh",
            Box::new(move |h| {
                std::fs::create_dir_all(h.join("disk")).unwrap();
                std::os::unix::fs::symlink(h.join("disk"), h.join(".k2")).unwrap();
                fresh_choice(h);
            }),
        ),
        (
            "a file at ~/.k2",
            Box::new(|h| std::fs::write(h.join(".k2"), b"x").unwrap()),
        ),
        (
            "K2's home, kept by a server",
            Box::new(move |h| {
                k2s_home(h);
                kept(h);
            }),
        ),
        (
            "K2's home, kept, pending",
            Box::new(move |h| {
                k2s_home(h);
                std::fs::write(h.join(".k2").join(pending), b"{}").unwrap();
                kept(h);
            }),
        ),
        (
            "a link elsewhere, kept",
            Box::new(move |h| {
                std::fs::create_dir_all(h.join("disk")).unwrap();
                std::os::unix::fs::symlink(h.join("disk"), h.join(".k2")).unwrap();
                kept(h);
            }),
        ),
        (
            "a dangling link, kept",
            Box::new(move |h| {
                std::os::unix::fs::symlink(h.join("gone"), h.join(".k2")).unwrap();
                kept(h);
            }),
        ),
        (
            "a file at ~/.k2, kept",
            Box::new(move |h| {
                std::fs::write(h.join(".k2"), b"x").unwrap();
                kept(h);
            }),
        ),
        (
            "nothing, kept",
            Box::new(move |h| kept(h)),
        ),
        (
            "pending in ~/.k5 alone",
            Box::new(move |h| {
                std::fs::create_dir_all(h.join(".k5")).unwrap();
                std::fs::write(h.join(".k5").join(pending), b"{}").unwrap();
            }),
        ),
        (
            "~/.k5 a link, ~/.k2 into it",
            Box::new(|h| {
                std::fs::create_dir_all(h.join("real5")).unwrap();
                std::os::unix::fs::symlink(h.join("real5"), h.join(".k5")).unwrap();
                std::os::unix::fs::symlink(".k5", h.join(".k2")).unwrap();
            }),
        ),
    ];
    for (name, setup) in states {
        let h = Home::new("rule");
        setup(&h.home);
        let want_home = hc::home_in(&h.home);
        let want_hold = match hc::command_line_hold_in(&h.home) {
            Some(l) if l == hc::HELD_PENDING_LINE => "pending",
            Some(l) if l == hc::HELD_UNDECIDED_LINE => "undecided",
            Some(l) => panic!("{name}: an unknown line {l}"),
            None => "",
        };
        let probe = format!(
            "{functions}\n_k5_home_rule \"$1\"; printf '%s|%s' \"$K2_HOME\" \"$_K5_HOLD\"\n"
        );
        let out = Command::new("bash")
            .arg("-c")
            .arg(&probe)
            .arg("probe")
            .arg(&h.home)
            .output()
            .expect("run the rule");
        assert!(out.status.success(), "{name}: {out:?}");
        assert_eq!(
            text(&out.stdout),
            format!("{}|{want_hold}", want_home.display()),
            "{name}: the shell's rule against the binary's"
        );
    }
}
