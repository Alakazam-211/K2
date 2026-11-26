//! `k5 onboarding`: the workspace-add flow's steps, as the shell CLI's
//! `onboarding` arm (`cli/src/router.sh`) and `cmd_onboarding_*`
//! (`cli/src/onboarding.sh`).
//!
//! 1. The settings and the two gates ([`crate::prelude`]); an open tool.
//! 2. The verb: `scan [folder]` (a GET), `adopt <file> [folder]`,
//!    `defer [folder]` and `start-fresh [folder]` (a POST each); `later`
//!    and `fresh` are the old names, with their warning first. The folder
//!    is `cd <it> && pwd` from this one (the logical path), the file is
//!    under it when relative. Any other verb is the usage line, exit 1.
//! 3. One request over TCP, its answer as it came (a refusal's body with
//!    exit 0, as the shell's), and the EXIT trap's lines.
//!
//! A set `CDPATH` is read as `cd` reads it ([`crate::shellpath`]). The
//! shell answers a folder `cd` can't enter (its own line names the
//! script), a `CDPATH` that is not UTF-8, a word that is not UTF-8, a port curl
//! won't take and a `python3` the binary can't tell. A line with `-h` or
//! `--help` in it is the shell's too: since 0.46.17 it prints the
//! onboarding help and sends nothing (`adopt --help` sent an adopt of a
//! file named `--help`), and the front sends it to that page or on.

use super::{curl_port, without_nuls};
use crate::bytes;
use crate::daemon;
use crate::exit::Exit;
use crate::out;
use crate::passport;
use crate::prelude::{self, Closing};
use crate::shellpath::{self, CdPath};
use crate::transport::encode::quote_bytes;
use crate::transport::{Call, Channel, Error};
use k2_client::cli_name;
use std::ffi::OsString;
use std::path::Path;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["onboarding"];
/// The binary answers every form; [`run`] hands the ones it names to
/// the shell.
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// The warning line first (an old name), the endpoint, whether it is
    /// a POST, the folder word, and `adopt`'s file.
    Send {
        warn: Option<&'static str>,
        endpoint: &'static str,
        post: bool,
        folder: String,
        file: Option<String>,
    },
    /// Lines on stderr, exit 1.
    Stop(Vec<&'static str>),
}

/// The words after `onboarding`.
pub fn parse(words: &[&str]) -> Ask {
    let arg = |i: usize| words.get(i).copied().unwrap_or("").to_string();
    let send = |warn, endpoint, post| Ask::Send {
        warn,
        endpoint,
        post,
        folder: arg(1),
        file: None,
    };
    match words.first().copied().unwrap_or("") {
        "scan" => send(None, "/cli/onboarding/scan", false),
        "defer" => send(None, "/cli/onboarding/skip", true),
        "start-fresh" => send(None, "/cli/onboarding/start-fresh", true),
        "later" => send(
            Some(concat!(
                "warning: 'onboarding later' is deprecated; use '",
                cli_name!(),
                " onboarding defer' instead."
            )),
            "/cli/onboarding/skip",
            true,
        ),
        "fresh" => send(
            Some(concat!(
                "warning: 'onboarding fresh' is deprecated; use '",
                cli_name!(),
                " onboarding start-fresh' instead."
            )),
            "/cli/onboarding/start-fresh",
            true,
        ),
        "adopt" => {
            let file = arg(1);
            if file.is_empty() {
                return Ask::Stop(vec![
                    concat!(
                        "Usage: ",
                        cli_name!(),
                        " onboarding adopt <file> [project-path]"
                    ),
                    concat!(
                        "Run '",
                        cli_name!(),
                        " onboarding scan' to see candidate files."
                    ),
                ]);
            }
            Ask::Send {
                warn: None,
                endpoint: "/cli/onboarding/adopt",
                post: true,
                folder: arg(2),
                file: Some(file),
            }
        }
        _ => Ask::Stop(vec![concat!(
            "Usage: ",
            cli_name!(),
            " onboarding <scan|adopt|defer|start-fresh> [args]"
        )]),
    }
}

/// `$(cd "$dir" && pwd)` from the logical folder `pwd`: `.` and `..`
/// taken off the words, links kept. `None`: `cd` can't enter it, or the
/// folder's name is not UTF-8 ([`cd_pwd_bytes`] keeps those).
#[cfg(unix)]
pub fn cd_pwd(pwd: &Path, dir: &str) -> Option<String> {
    String::from_utf8(cd_pwd_bytes(pwd, dir.as_bytes())?).ok()
}

/// [`cd_pwd`] on bytes: the folder's name as the shell has it, UTF-8 or
/// not.
#[cfg(unix)]
pub fn cd_pwd_bytes(pwd: &Path, dir: &[u8]) -> Option<Vec<u8>> {
    let base = if dir.starts_with(b"/") {
        dir.to_vec()
    } else {
        bytes::join(bytes::os_bytes(pwd.as_os_str()), dir)
    };
    let mut parts: Vec<&[u8]> = Vec::new();
    for c in base.split(|b| *b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut joined = b"/".to_vec();
    joined.extend(parts.join(&b'/'));
    if !bytes::path_of(&joined).is_dir() {
        return None;
    }
    while joined.ends_with(b"\n") {
        joined.pop();
    }
    Some(joined)
}

/// Off Unix: the folder by its parts (`.` gone, `..` taken back), from
/// `pwd` unless `dir` is absolute ([`crate::out::pylib::path::cd_pwd`]).
#[cfg(not(unix))]
pub fn cd_pwd(pwd: &Path, dir: &str) -> Option<String> {
    crate::out::pylib::path::cd_pwd(pwd, dir)
}

/// Off Unix: [`cd_pwd`] for a name that is UTF-8, as its bytes.
#[cfg(not(unix))]
pub fn cd_pwd_bytes(pwd: &Path, dir: &[u8]) -> Option<Vec<u8>> {
    cd_pwd(pwd, std::str::from_utf8(dir).ok()?).map(String::into_bytes)
}

/// `$(cd "$dir" && pwd)` from `pwd`, `CDPATH` read as `cd` reads it
/// ([`shellpath::cdpath`]): a folder found through an entry that is not
/// empty is printed by `cd` too, so the value holds it twice, on two
/// lines. `None` where `cd` would fail (the shell's own line). A name that
/// is not UTF-8 can only be `$PWD` itself, which is absolute, so `CDPATH`
/// is not searched for it.
fn cd_in(pwd: &Path, dir: &[u8]) -> Option<Vec<u8>> {
    let Ok(name) = std::str::from_utf8(dir) else {
        return cd_pwd_bytes(pwd, dir);
    };
    match shellpath::cdpath(name) {
        CdPath::NotSearched | CdPath::NoMatch => cd_pwd_bytes(pwd, dir),
        CdPath::Found { path, prints } => {
            let to = cd_pwd_bytes(pwd, path.as_bytes())?;
            Some(if prints {
                [&to[..], b"\n", &to[..]].concat()
            } else {
                to
            })
        }
        CdPath::Unknown => None,
    }
}

/// `k5 onboarding ...`: `args` is the whole command line after
/// `argv[0]`. `None`: the shell CLI answers it.
pub fn run(args: &[OsString]) -> Option<Exit> {
    let words: Vec<&str> = args
        .iter()
        .skip(1)
        .map(|a| a.to_str())
        .collect::<Option<_>>()?;
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return None;
    }
    let ask = parse(&words);
    if !crate::python::family_native(crate::python::here()) {
        return None;
    }
    let pwd = match bytes::here() {
        Ok(p) => p,
        Err(stop) => return stop,
    };
    // Where `cd` would fail, the shell's own line is the answer.
    let target = match &ask {
        Ask::Send { folder, .. } => {
            let f = if folder.is_empty() {
                bytes::os_bytes(pwd.as_os_str())
            } else {
                folder.as_bytes()
            };
            Some(cd_in(&pwd, f)?)
        }
        Ask::Stop(_) => None,
    };
    let mut settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if let Some(gate) = prelude::gate(&settings) {
        return Some(gate.stop());
    }
    settings.port = Some(settings.port_text.as_deref().and_then(curl_port)?);
    let (warn, endpoint, post, file) = match ask {
        Ask::Stop(lines) => {
            for l in lines {
                out::stderr_line(l);
            }
            return Some(Exit::Error);
        }
        Ask::Send {
            warn,
            endpoint,
            post,
            file,
            ..
        } => (warn, endpoint, post, file),
    };
    if let Some(w) = warn {
        out::stderr_line(w);
    }
    let target = target.unwrap_or_default();
    let mut param = format!("project={}", quote_bytes(&target));
    if let Some(f) = file {
        let source = if f.starts_with('/') {
            f.into_bytes()
        } else {
            [&target[..], &b"/"[..], f.as_bytes()].concat()
        };
        param.push_str(&format!("&source={}", quote_bytes(&source)));
    }
    let would_refuse = passport::current(args).would_refuse();
    let mut client = match settings.client(would_refuse) {
        Ok(c) => c,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    let passport = client.passport().is_some();
    let mut closing = Closing::default();
    let call = if post {
        Call::RequestPost(&[&param])
    } else {
        Call::Request(&[&param])
    };
    let exit = match client.call(Channel::Tcp, endpoint, call) {
        Ok(r) => {
            closing.answer(&r, passport);
            match out::write_flushed(&mut std::io::stdout().lock(), &without_nuls(&r.body)) {
                Ok(()) => Exit::Ok,
                Err(e) => out::after_stdout_error(&e),
            }
        }
        Err(e @ Error::NoAnswer(_)) => {
            out::stderr_line(&e.to_string());
            Exit::Error
        }
        Err(e) => Exit::from_curl(e.curl_code()),
    };
    closing.flush(&mut client, exit);
    Some(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_the_shells() {
        assert!(matches!(parse(&[]), Ask::Stop(l) if l.len() == 1));
        assert!(matches!(parse(&["adopt"]), Ask::Stop(l) if l.len() == 2));
        assert!(matches!(
            parse(&["later", "x"]),
            Ask::Send { warn: Some(_), endpoint: "/cli/onboarding/skip", post: true, folder, .. } if folder == "x"
        ));
        assert!(matches!(
            parse(&["adopt", "CLAUDE.md", "/p"]),
            Ask::Send { file: Some(f), folder, .. } if f == "CLAUDE.md" && folder == "/p"
        ));
    }

    #[cfg(not(unix))]
    #[test]
    fn cd_then_pwd_on_windows() {
        let tmp = std::env::temp_dir();
        let t = tmp.to_string_lossy().trim_end_matches('\\').to_string();
        assert_eq!(cd_pwd(Path::new("D:\\"), &t).as_deref(), Some(t.as_str()));
        assert_eq!(cd_pwd(&tmp, ".").as_deref(), Some(t.as_str()));
        assert_eq!(cd_pwd(&tmp.join("x"), "..").as_deref(), Some(t.as_str()));
        assert_eq!(cd_pwd(&tmp, "no-such-folder-k5"), None);
    }

    #[cfg(unix)]
    #[test]
    fn cd_then_pwd() {
        let tmp = std::env::temp_dir();
        let t = tmp.to_string_lossy().trim_end_matches('/').to_string();
        assert_eq!(cd_pwd(Path::new("/"), &t).as_deref(), Some(t.as_str()));
        assert_eq!(cd_pwd(&tmp, ".").as_deref(), Some(t.as_str()));
        assert_eq!(cd_pwd(&tmp, "no-such-folder-k5"), None);
    }
}
