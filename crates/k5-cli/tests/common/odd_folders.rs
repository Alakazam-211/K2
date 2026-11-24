//! Folders and settings whose names are not UTF-8, and a working folder
//! that is gone, for the parity rows of [`k5_cli::bytes`]: a working
//! folder `caf\xe9` (with a workspace folder in it, so it is the project),
//! `HOME` as `home\xff` (a link to the rig's home, so the K2 home is still
//! found) and a `PWD` that is not UTF-8 and names no folder.

use super::parity::{Case, Rig, Side, BIN};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;

/// `<rig>/caf\xe9`, made with a `.k2` in it.
pub fn caf(rig: &Rig) -> PathBuf {
    let dir = rig.dir.join(OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir_all(dir.join(".k2")).unwrap();
    dir
}

/// The case run in `<rig>/caf\xe9` ([`caf`]).
pub fn in_caf(rig: &Rig, c: Case) -> Case {
    Case {
        cwd: Some(caf(rig)),
        ..c
    }
}

/// `HOME` as `<rig>/home\xff`, a link to the rig's home, for the case.
pub fn home_not_utf8(rig: &Rig, c: Case) -> Case {
    let link = rig.dir.join(OsStr::from_bytes(b"home\xff"));
    if std::fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(&rig.home, &link).unwrap();
    }
    let mut env = c.env.clone();
    env.push(("HOME", format!("{}/home{{xff}}", rig.dir.display())));
    Case { env, ..c }
}

/// `PWD` as `<proj>/\xff`, which names no folder, for the case.
pub fn pwd_not_utf8(rig: &Rig, c: Case) -> Case {
    let mut env = c.env.clone();
    env.push(("PWD", format!("{}/{{xff}}", rig.proj.display())));
    Case { env, ..c }
}

/// [`Rig::check`], then the bytes: each side's stdout and stderr exactly
/// as written (the check reads them as UTF-8, a bad byte as U+FFFD), the
/// binary's with no `python3` too.
pub fn check_bytes(rig: &Rig, c: &Case) {
    rig.check(c);
    let bash = rig.raw(Side::Bash);
    assert_eq!(
        rig.raw(Side::Rust),
        bash,
        "{}: the bytes, rust and bash",
        c.name
    );
    assert_eq!(
        rig.raw(Side::NoPython3),
        bash,
        "{}: the bytes, rust with no python3 and bash",
        c.name
    );
}

/// The binary alone, run in a folder removed just before it starts, with
/// the case's files and answers: K2's ruling is its own refusal, exit 1
/// and one line, nothing sent, nothing on stdout, no hand-off to the
/// shell.
pub fn check_cwd_gone(rig: &Rig, c: &Case) {
    rig.prepare(Side::Rust, c);
    let gone = rig.dir.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    let mut cmd = Command::new("/bin/sh");
    cmd.env_clear()
        .arg("-c")
        .arg(r#"cd "$1" && rmdir "$1" && shift && exec "$@""#)
        .arg("sh")
        .arg(&gone)
        .arg(BIN)
        .args(rig.argv(c))
        .env("HOME", &rig.home)
        .env("TMPDIR", rig.dir.join("tmp-rust"))
        .current_dir(&rig.dir);
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    for (k, v) in &c.env {
        cmd.env(k, super::parity::os_value(v));
    }
    let o = cmd.output().unwrap();
    let sent = rig.read(Side::Rust, true, c.name);
    assert!(
        !k5_cli::fallthrough::cache_dir(&rig.k2home).exists(),
        "{}: handed to the shell with the folder gone",
        c.name
    );
    assert_eq!(
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
            sent.len()
        ),
        (
            Some(1),
            String::new(),
            format!("{}\n", k5_cli::bytes::CWD_GONE),
            0
        ),
        "{}: the folder gone",
        c.name
    );
}
