//! Paths and settings as the bytes the shell holds, for a folder, `HOME`
//! or `PWD` whose name is not UTF-8. Bash keeps such a value as it is;
//! the shell's Python reads it with `surrogateescape`, so `json.dumps`
//! writes each byte that is not UTF-8 as `\udcXX` and `quote` (given
//! `os.fsencode` of it) as `%XX`. The binary does the same here instead
//! of handing the line to the shell.
//!
//! Also the working folder that is gone: K2's ruling is a refusal of the
//! binary's own ([`CWD_GONE`]), before anything is sent.

use crate::exit::Exit;
use crate::out::json::Text;
use std::ffi::OsStr;
use std::path::PathBuf;

/// The bytes of an OS string (on Unix, the very bytes the system holds).
pub fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_encoded_bytes()
}

/// `b.decode("utf-8", "surrogateescape")`: each byte that is not part of
/// UTF-8 kept as its stand-in, U+DC80 plus the byte.
pub fn py_str(b: &[u8]) -> Text {
    Text::from_escaped_bytes(b)
}

/// `os.path.join(a, b)` on bytes.
pub fn join(a: &[u8], b: &[u8]) -> Vec<u8> {
    if b.starts_with(b"/") {
        b.to_vec()
    } else if a.is_empty() || a.ends_with(b"/") {
        [a, b].concat()
    } else {
        [a, &b"/"[..], b].concat()
    }
}

/// `os.path.normpath(p)` on bytes (Python 3.12's `posixpath`, which reads
/// only `/` and `.`, so the bytes between them stay as they are).
pub fn normpath(p: &[u8]) -> Vec<u8> {
    if p.is_empty() {
        return b".".to_vec();
    }
    let initial = if p.starts_with(b"//") && !p.starts_with(b"///") {
        2
    } else if p.starts_with(b"/") {
        1
    } else {
        0
    };
    let mut out: Vec<&[u8]> = Vec::new();
    for c in p.split(|b| *b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                if (initial == 0 && out.is_empty()) || out.last() == Some(&&b".."[..]) {
                    out.push(b"..");
                } else if !out.is_empty() {
                    out.pop();
                }
            }
            c => out.push(c),
        }
    }
    let mut s = b"/".repeat(initial);
    s.extend(out.join(&b'/'));
    if s.is_empty() {
        b".".to_vec()
    } else {
        s
    }
}

/// `os.path.expanduser(p)` for `~` and `~/...` from `home` (`HOME`, set
/// and not empty to the caller's rule): its trailing `/` off, `/` when
/// nothing is left. `None` for any other `~` form (a `~name`, or no
/// `HOME`), which the caller reads by its own rule.
pub fn expand_home(p: &[u8], home: Option<&[u8]>) -> Option<Vec<u8>> {
    let Some(rest) = p.strip_prefix(b"~") else {
        return Some(p.to_vec());
    };
    if !(rest.is_empty() || rest.starts_with(b"/")) {
        return None;
    }
    let home = home?;
    let mut h = home;
    while let Some(t) = h.strip_suffix(b"/") {
        h = t;
    }
    let joined = [h, rest].concat();
    Some(if joined.is_empty() {
        b"/".to_vec()
    } else {
        joined
    })
}

/// Whether `p` names something (`os.path.exists`).
pub fn exists(p: &[u8]) -> bool {
    std::fs::metadata(path_of(p)).is_ok()
}

/// A path from its bytes.
#[cfg(unix)]
pub fn path_of(p: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(p))
}

/// A path from its bytes (off Unix, as UTF-8 read loosely).
#[cfg(not(unix))]
pub fn path_of(p: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(p).into_owned())
}

/// The line the binary stops with when the working folder is gone (K2's
/// ruling: bash's own lines there are its start-up noise and a `pwd`
/// error, a named difference).
pub const CWD_GONE: &str = "Error: the current folder no longer exists; cd to one that does.";

/// [`CWD_GONE`] on stderr, and its exit.
pub fn cwd_gone() -> Exit {
    crate::out::stderr_line(CWD_GONE);
    Exit::Error
}

/// The folder as the shell's `pwd` names it ([`crate::daemon::logical_cwd`]).
/// `Err(Some(exit))`: it is gone, and [`cwd_gone`] has said so; `Err(None)`:
/// it can't be read for another reason, which the shell answers.
pub fn here() -> Result<PathBuf, Option<Exit>> {
    match crate::daemon::logical_cwd(std::env::var_os("PWD")) {
        Ok(p) => Ok(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Some(cwd_gone())),
        Err(_) => Err(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_their_bytes() {
        assert_eq!(join(b"/a\xe9", b"x"), b"/a\xe9/x");
        assert_eq!(join(b"/a/", b"/x"), b"/x");
        assert_eq!(normpath(b"/a\xe9/./b/../c/"), b"/a\xe9/c");
        assert_eq!(normpath(b"//a"), b"//a");
        assert_eq!(normpath(b"///a"), b"/a");
        assert_eq!(normpath(b"../x"), b"../x");
        assert_eq!(normpath(b""), b".");
        assert_eq!(
            expand_home(b"~/x", Some(&b"/h\xff/"[..])),
            Some(b"/h\xff/x".to_vec())
        );
        assert_eq!(expand_home(b"~", Some(&b"/"[..])), Some(b"/".to_vec()));
        assert_eq!(expand_home(b"x~", None), Some(b"x~".to_vec()));
        assert_eq!(expand_home(b"~bob/x", Some(&b"/h"[..])), None);
        assert_eq!(expand_home(b"~/x", None), None);
    }

    #[test]
    fn a_byte_that_is_not_utf8_is_its_stand_in() {
        let t = py_str(b"caf\xe9 \xc3\xa9");
        assert_eq!(t.code_points(), vec![0x63, 0x61, 0x66, 0xdce9, 0x20, 0xe9]);
        assert_eq!(py_str(b"plain").as_str(), Some("plain"));
    }
}
