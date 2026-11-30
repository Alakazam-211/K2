//! The shell's gates on a page line ([`k5_cli::front_gate`]) on the
//! parity rig ([`common::parity`]): `cli/k2` and the binary with the
//! owner fallback off (`K2_NO_OWNER_FALLBACK=1`, no passport) and the
//! owner token on disk, the same stdout, stderr, exit and requests (none).
//! The binary answers each one itself, with `python3` on `PATH` and
//! without (the rig's third run), but for the line both gates pass that
//! the binary still hands to the shell ([`Compare::Shell`]).
//!
//! - The guard refuses (exit 3): a help-word page, a family's captured
//!   help, the unknown command and a retired verb.
//! - `Cannot connect` (exit 1): an offline line (`-h`, `--help`, `help`)
//!   whose family doesn't skip the connection gate.
//! - `Cannot connect` on a page through the cards filter (`app user chat
//!   -h`, `skin user chat -h`, `app --help`): the shell's, handed to it.
//! - Both gates pass: `hostchat media --help`, which skips the connection
//!   gate, prints its help here; `mail create --help` goes to the shell.
//! - The same lines with the owner fallback on: the page, as before.

#![cfg(unix)]

mod common;

use common::parity::*;

fn guard() -> Vec<(&'static str, &'static str)> {
    vec![("K2_NO_OWNER_FALLBACK", "1")]
}

fn row(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &guard(), vec![], owner_and_port, code, 0)
}

fn owner(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], owner_and_port, code, 0)
}

#[test]
fn the_guard_refuses_a_page_line() {
    for (verb, args) in [
        ("agents", &["create"][..]),
        ("agent", &["team", "help"]),
        ("app", &["auth", "help"]),
        ("setup", &["help"]),
        ("chat", &["help"]),
        ("help-advanced", &[]),
        ("who", &[]),
        ("nope", &[]),
    ] {
        let rig = Rig::new(verb, "guard");
        rig.check(&row("refused", args, 3));
    }
}

#[test]
fn an_offline_line_meets_the_connection_gate() {
    for (verb, args) in [
        ("help", &[][..]),
        ("help", &["nope"]),
        ("msg", &["--help"]),
        ("done", &["--help"]),
        ("mail", &["status", "--help"]),
    ] {
        let rig = Rig::new(verb, "offline");
        rig.check(&row("cannot connect", args, 1));
    }
}

#[test]
fn a_line_both_gates_pass() {
    let rig = Rig::new("hostchat", "pass");
    rig.check(&row("its help", &["media", "--help"], 0));
    let rig = Rig::new("mail", "pass");
    rig.check(&Case {
        compare: Compare::Shell,
        ..row("the shell's", &["create", "--help"], 0)
    });
}

/// A page through the cards filter (a C row of `src/help_captured.txt`)
/// that the connection gate stops is the app family's line: the binary
/// hands it to the shell, which prints the gate.
#[test]
fn a_cards_page_at_the_connection_gate_goes_to_the_shell() {
    for (verb, args) in [
        ("app", &["user", "chat", "-h"][..]),
        ("skin", &["user", "chat", "-h"]),
        ("skin", &["user", "chat", "--help"]),
        ("app", &["user", "meta", "--help"]),
        ("app", &["user", "import", "-h"]),
        ("app", &["--help"]),
    ] {
        let words: Vec<&str> = std::iter::once(verb).chain(args.iter().copied()).collect();
        let form = k5_cli::text::captured_form(&words).expect("a captured form");
        assert!(
            matches!(form.variant, Some(k5_cli::text::Variant::CardsOn(_))),
            "{words:?} is no C row"
        );
        let c = Case {
            compare: Compare::Shell,
            ..row("the shell's", args, 1)
        };
        Rig::new(verb, "cards").check(&c);
        let rig = Rig::new(verb, "cards-handed");
        rig.binary(&c, false);
        assert!(
            k5_cli::fallthrough::cache_dir(&rig.k2home).exists(),
            "{words:?}: the binary answered a line it hands to the shell"
        );
    }
}

#[test]
fn with_the_owner_fallback_on_the_pages_stay() {
    for (verb, args, code) in [
        // A retired verb's line.
        ("agents", &["create"][..], 1),
        ("setup", &["help"], 0),
        ("help-advanced", &[], 0),
        ("msg", &["--help"], 0),
        ("hostchat", &["media", "--help"], 0),
    ] {
        let rig = Rig::new(verb, "owner");
        rig.check(&owner("the page", args, code));
    }
}
