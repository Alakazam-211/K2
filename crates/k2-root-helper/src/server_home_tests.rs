//! The three rules in the module docs, on a temp root.

use std::os::unix::fs::symlink;
use std::path::Path;

use super::*;
use crate::tests::home_box;

const HOME: &str = "/home/k2";

fn me() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

/// The answer for what `make` puts in the home (its real path is given).
fn says(make: impl Fn(&Path)) -> &'static str {
    let t = home_box();
    let home = t.p(HOME);
    std::fs::create_dir_all(&home).unwrap();
    make(&home);
    name_in(&t.ctx, HOME, me())
}

fn dir(p: std::path::PathBuf) {
    std::fs::create_dir_all(p).unwrap();
}

type Make = fn(&Path);

/// Everything that can sit at `~/.k5` beside a server's `~/.k2`.
const BESIDE: [(&str, Make); 6] = [
    ("nothing", |_| {}),
    ("a folder", |h| dir(h.join(".k5"))),
    ("a folder K5 ran in", |h| {
        dir(h.join(".k5/run/cells"));
        std::fs::write(h.join(".k5/k2.db"), b"db").unwrap();
    }),
    ("a file", |h| std::fs::write(h.join(".k5"), b"").unwrap()),
    ("a link to ~/.k2", |h| symlink(".k2", h.join(".k5")).unwrap()),
    ("a dangling link", |h| symlink("gone", h.join(".k5")).unwrap()),
];

/// Rule 1: a server on `~/.k2` is answered as before, whatever is beside it.
#[test]
fn a_real_k2_folder_is_the_answer_whatever_is_beside_it() {
    for (what, beside) in BESIDE {
        assert_eq!(says(|h| { dir(h.join(".k2")); beside(h); }), ".k2", "{what}");
    }
}

/// Rule 2: K5's own home, with no link, with the link a fresh K5 makes and
/// with the one a move leaves.
#[test]
fn k5s_own_home_is_found() {
    assert_eq!(says(|h| dir(h.join(".k5"))), ".k5", "no ~/.k2");
    for text in [".k5", "/home/k2/.k5"] {
        assert_eq!(says(|h| { dir(h.join(".k5")); symlink(text, h.join(".k2")).unwrap(); }), ".k5", "{text}");
    }
}

/// Rule 3: anything else is `.k2`, where the caller finds what it found
/// before. A `~/.k5` that is a link, a file or missing is never used, and a
/// `~/.k2` link counts only with exactly K5's text.
#[test]
fn anything_else_is_as_before() {
    for (what, beside) in BESIDE.iter().filter(|(w, _)| !w.contains("folder")) {
        assert_eq!(says(beside), ".k2", "no ~/.k2, ~/.k5 is {what}");
        assert_eq!(says(|h| { symlink(".k5", h.join(".k2")).unwrap(); if !what.contains("~/.k2") { beside(h); } }), ".k2", "K5's link, ~/.k5 is {what}");
    }
    for text in ["/home/other/.k5", "../other/.k5", ".k5/", "./.k5", "/home/k2/.k5/../x", "/data/k2", "/etc", ".k5x"] {
        assert_eq!(says(|h| { dir(h.join(".k5")); symlink(text, h.join(".k2")).unwrap(); }), ".k2", "a link to {text}");
    }
    assert_eq!(says(|h| { dir(h.join(".k5")); std::fs::write(h.join(".k2"), b"").unwrap(); }), ".k2", "~/.k2 is a file");
}

/// Somebody else's `~/.k5`, or `~/.k2` link, is never used; and the home
/// itself is never reached through a link.
#[test]
fn another_owner_or_a_linked_home_is_as_before() {
    let t = home_box();
    let home = t.p(HOME);
    dir(home.join(".k5"));
    assert_eq!(name_in(&t.ctx, HOME, me()), ".k5");
    assert_eq!(name_in(&t.ctx, HOME, me() + 1), ".k2", "the folder is another user's");
    symlink(".k5", home.join(".k2")).unwrap();
    assert_eq!(name_in(&t.ctx, HOME, me() + 1), ".k2", "and so is the link");
    symlink(&home, t.p("/home/linked")).unwrap();
    assert_eq!(name_in(&t.ctx, "/home/linked", me()), ".k2", "no link on the way");
    assert_eq!(name_in(&t.ctx, "/home/nobody", me()), ".k2", "no such home");
}

/// The environment says nothing.
#[test]
fn the_environment_is_never_read() {
    let src = include_str!("server_home.rs");
    for word in ["std::env", "var_os", "env::var", "argv", "K2_HOME"] {
        assert!(!src.contains(word), "{word}");
    }
}
