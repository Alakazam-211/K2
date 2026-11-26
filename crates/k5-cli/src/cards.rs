//! Whether permission cards are on for this caller, as the shell CLI asks
//! before it prints a page that depends on them (`_permission_cli_enabled`
//! and `_permission_probe`, `cli/src/permission.sh`): the study list and
//! usage, the apps page (and its `skins` alias) and the cards-only
//! `permissions` topic.
//!
//! The shell's rule, for a page:
//!
//! - No passport (`HOOK_TOKEN`, after the prelude took a re-minted one
//!   from `SECRETS_DIR`): off, and nothing is asked.
//! - A passport and `HOOK_SOCK` a socket (`[ -S ]`): one `GET
//!   /cli/permission/enabled` on the cell socket, the passport as Bearer.
//! - Else, a port (`PORT`, else the K2 home's `heartbeat.port`; the
//!   prelude's [`Prelude::port`]): the same GET over TCP with `token=` in
//!   the query.
//! - Else off, nothing asked.
//!
//! One try (`_K2_CURL_TRIES=1`), connect 1 s, at most 1 s: a refused
//! connect is not tried again, so help stays quick with the daemon down.
//! On only for a 200 whose body the shell's Python reads as a JSON object
//! with `"enabled"` exactly `true`; anything else is off: no answer in
//! time (curl 28), a close with nothing (52), a reset (56), an empty or
//! non-JSON body, a status other than 200, a refused connect (7). The shell prints nothing for any
//! of them, and neither does this. One request per command: the shell
//! keeps the answer for the rest of the run.
//!
//! [`ask`] decides before anything is sent. It gives `None`, so the page
//! goes to the shell, where the binary can't be sure to send the very
//! same request or read the answer as the shell's Python would: a
//! `PYTHON*` setting it doesn't follow ([`crate::pylocale`]), a port that
//! is not a plain port number, a host that is not an IPv4 address, or a
//! passport, host or port that is not plain ASCII.
//!
//! With no `python3` ([`crate::python::Python3::Missing`]) the shell's
//! probe can't read any answer, so it is always off there. The binary's
//! own probe gives the real answer instead (K2's ruling,
//! [`crate::python::NATIVE_WITHOUT_PYTHON3`]): a 200 whose JSON says
//! `"enabled": true` is on, and neither a
//! `PYTHON*` setting nor the locale counts, as no Python reads it.
//!
//! Where this differs from the shell, on purpose or as a known gap: the
//! binary's own request headers ([`crate::transport`]: its User-Agent,
//! `X-K5-Cli-Version` and `X-K5-Cli-Via: native`), the one line when the
//! daemon's version is not the binary's ([`crate::transport::skew`]), and
//! a body with a NUL in it: the shell drops the NUL (bash 4.4 and later
//! also print a warning on stderr), and so does this, without the warning.

use crate::daemon::{self, Settings};
use crate::offline::{self, Env, Prelude};
use crate::out::json::{self, Text, Value};
use crate::python::{self, Python3};
use crate::transport::{Auth, Client};
use std::borrow::Cow;
use std::net::Ipv4Addr;
use std::path::Path;

pub use crate::pylocale::{Decode, Unread};

/// Who reads the probe's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The shell's `python3`, reading its stdin as `Decode` says.
    Python(Decode),
    /// No `python3`, and the shell's probe it stands for: the answer is
    /// off whatever it says.
    ShellWithout,
    /// No `python3`, and the binary's own probe
    /// ([`crate::python::NATIVE_WITHOUT_PYTHON3`]): the daemon's answer
    /// as it is, a 200 whose JSON says `"enabled": true` on.
    Own,
}

/// What the probe will do, decided before anything is sent.
pub enum Ask {
    /// Off, and nothing is asked: no passport, or neither a socket nor a
    /// port.
    Off,
    /// One request on this client (its channel already chosen by
    /// [`Client::has_cell_socket`]), its answer read by `reader`.
    Request { client: Box<Client>, reader: Reader },
}

/// How `python3` reads stdin and writes stdout in `env`
/// ([`crate::pylocale`]).
pub fn decode(env: &Env) -> Result<Decode, Unread> {
    crate::pylocale::decode(env)
}

/// How `python3` reads a probe's answer in `env`, or `None` (the shell's)
/// for a `PYTHON*` setting the binary doesn't follow. The answer is the
/// daemon's ASCII JSON, and the reader prints nothing, so an encoding the
/// binary doesn't have reads it as Latin-1 does: any encoding that keeps
/// ASCII reads such a body the same way.
pub fn probe_decode(env: &Env) -> Option<Decode> {
    match decode(env) {
        Ok(d) => Some(d),
        Err(Unread::Codec(_)) => Some(Decode::Latin1),
        Err(Unread::Python) => None,
    }
}

/// A port as the shell's URL gives it to curl, when it is plainly one:
/// digits, no leading zero, 1 to 65535.
pub fn plain_port(text: &str) -> Option<u16> {
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|p| *p != 0)
}

/// Printable ASCII with no space: what goes into a header or a query
/// the same way from curl's config and from here.
pub fn plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The shell's settings in `env`: its K2 home (`$HOME/.k2`, else the old
/// name), never the binary's home override.
pub fn shell_settings(env: &Env, cwd: &Path) -> Option<Settings> {
    let home = offline::shell_k2_home(env)?;
    Some(daemon::settings(
        |n| env.get(n).map(|v| v.to_os_string()),
        &home,
        cwd,
    ))
}

/// What the shell's probe does in `env`, or `None`: the page goes to the
/// shell. `p` says whether the shell has a port at all; `would_refuse`:
/// the passport rule's count, on the request.
pub fn ask(env: &Env, p: &Prelude, would_refuse: impl FnOnce() -> bool) -> Option<Ask> {
    // The Codex tab gate let a help word by: off, asked of nobody
    // (`_K2_PERMISSION_ON=0`, `_K2_SF_AGENTS_OFF=0`).
    if crate::codex_gate::held() {
        return Some(Ask::Off);
    }
    let settings = shell_settings(env, Path::new("/"))?;
    let Auth::Passport { passport, sock } = &settings.auth else {
        return Some(Ask::Off);
    };
    if !plain(passport.as_str()) {
        return None;
    }
    let socket = sock
        .as_deref()
        .is_some_and(crate::transport::client::is_socket);
    let port = if socket {
        0
    } else if !p.port {
        return Some(Ask::Off);
    } else {
        // The shell's port, as its URL gives it to curl.
        let port = plain_port(settings.port_text.as_deref()?)?;
        if settings.host.parse::<Ipv4Addr>().is_err() {
            return None;
        }
        port
    };
    let reader = match python::in_env(env) {
        Python3::Present => Reader::Python(probe_decode(env)?),
        Python3::Missing if python::NATIVE_WITHOUT_PYTHON3 => Reader::Own,
        Python3::Missing => {
            probe_decode(env)?;
            Reader::ShellWithout
        }
        Python3::Unknown => return None,
    };
    let client = settings.client_on(port, would_refuse());
    // The re-minted passport the client took must be as plain.
    if !client.passport().is_some_and(|t| plain(t.as_str())) {
        return None;
    }
    // The socket the client checks is the one checked here.
    if client.has_cell_socket() != socket {
        return None;
    }
    Some(Ask::Request {
        client: Box::new(client),
        reader,
    })
}

/// Sends the request, if there is one, and reads the answer.
pub fn on(ask: Ask) -> bool {
    on_tiers(ask).0
}

/// [`on`], and whether the same answer says the card tiers are on
/// (`"cardTiers": true`, the shell's `_card_tiers_in_probe`).
pub fn on_tiers(ask: Ask) -> (bool, bool) {
    match ask {
        Ask::Off => (false, false),
        Ask::Request { mut client, reader } => match client.permission_enabled() {
            Ok(r) if r.status == 200 => {
                let decode = match reader {
                    Reader::Python(decode) => decode,
                    Reader::ShellWithout => return (false, false),
                    Reader::Own => Decode::Lossy,
                };
                let on = enabled(&r.body, decode);
                let tiers = on && object(&r.body, decode).is_some_and(|o| get(&o, "cardTiers") == Some(&Value::Bool(true)));
                (on, tiers)
            }
            _ => (false, false),
        },
    }
}

/// The shell's Python on the body `$(…)` held (NULs dropped):
/// `json.load(sys.stdin)`, when that is a `dict` (a key that comes twice
/// holds its last value). `None` where the Python raises or reads
/// something else.
pub fn object(body: &[u8], decode: Decode) -> Option<Vec<(Text, Value)>> {
    let bytes: Vec<u8> = body.iter().copied().filter(|b| *b != 0).collect();
    let text: Cow<'_, str> = match std::str::from_utf8(&bytes) {
        Ok(_) if decode == Decode::Latin1 => crate::pylocale::latin1(&bytes).into(),
        Ok(t) => t.into(),
        Err(_) if decode == Decode::Lossy => String::from_utf8_lossy(&bytes),
        Err(_) if decode == Decode::Latin1 => crate::pylocale::latin1(&bytes).into(),
        Err(_) => return None,
    };
    match json::parse(&text) {
        Ok(Value::Object(pairs)) => Some(pairs),
        _ => None,
    }
}

/// `v.get(key)` on an [`object`].
pub fn get<'a>(pairs: &'a [(Text, Value)], key: &str) -> Option<&'a Value> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

/// On only for a `dict` whose `"enabled"` is `True`.
pub fn enabled(body: &[u8], decode: Decode) -> bool {
    object(body, decode).is_some_and(|o| get(&o, "enabled") == Some(&Value::Bool(true)))
}

/// `_perm_lines`: a line ending ` #if-cards` only when `on` (without the
/// tag), a line ending ` #if-no-cards` only when off (likewise), every
/// other line as it is; each line printed with a newline after it.
pub fn perm_lines(text: &str, on: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    for line in lines {
        let kept = if let Some(l) = line.strip_suffix(" #if-cards") {
            on.then_some(l)
        } else if let Some(l) = line.strip_suffix(" #if-no-cards") {
            (!on).then_some(l)
        } else {
            Some(line)
        };
        if let Some(l) = kept {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_reads_any_encoding_python_starts_with() {
        assert_eq!(probe_decode(&Env::of(&[])), Some(Decode::Lossy));
        assert_eq!(
            probe_decode(&Env::of(&[("PYTHONIOENCODING", "latin-1")])),
            Some(Decode::Latin1)
        );
        assert_eq!(
            probe_decode(&Env::of(&[("PYTHONIOENCODING", "koi8-r")])),
            Some(Decode::Latin1)
        );
        assert_eq!(probe_decode(&Env::of(&[("PYTHONPATH", "/x")])), None);
    }

    #[test]
    fn a_plain_port() {
        assert_eq!(plain_port("4100"), Some(4100));
        assert_eq!(plain_port("65535"), Some(65535));
        for no in ["", "0", "04100", "65536", " 4100", "41x", "-1"] {
            assert_eq!(plain_port(no), None, "{no:?}");
        }
    }

    #[test]
    fn on_only_for_enabled_true() {
        let on = |b: &str| enabled(b.as_bytes(), Decode::Strict);
        assert!(on(r#"{"enabled":true}"#));
        assert!(on(" {\"enabled\": true, \"x\": [1, NaN]}\n"));
        assert!(on(r#"{"enabled":false,"enabled":true}"#));
        for off in [
            "",
            "{}",
            r#"{"enabled":false}"#,
            r#"{"enabled":"true"}"#,
            r#"{"enabled":1}"#,
            r#"{"enabled":true,"enabled":null}"#,
            r#"[{"enabled":true}]"#,
            r#"{"Enabled":true}"#,
            r#"{"enabled":true}x"#,
            "\u{feff}{\"enabled\":true}",
        ] {
            assert!(!on(off), "{off:?}");
        }
        assert!(enabled(b"{\"enabled\":\0true}", Decode::Strict));
        let bad = b"{\"enabled\":true,\"x\":\"\xff\"}";
        assert!(!enabled(bad, Decode::Strict));
        assert!(enabled(bad, Decode::Lossy));
        assert!(!enabled(b"{\"enabled\":true}\xff", Decode::Lossy));
        assert!(enabled(bad, Decode::Latin1));
        assert!(enabled(
            b"{\"enabled\":true,\"x\":\"\xc3\xa9\"}",
            Decode::Latin1
        ));
        assert!(!enabled(b"{\"enabled\":true}\xff", Decode::Latin1));
    }

    #[test]
    fn perm_lines_both_ways() {
        let t = "a\nb #if-cards\nc #if-no-cards\nd";
        assert_eq!(perm_lines(t, false), "a\nc\nd\n");
        assert_eq!(perm_lines(t, true), "a\nb\nd\n");
        assert_eq!(perm_lines("", true), "");
        assert_eq!(perm_lines("\n", false), "\n");
        assert_eq!(
            perm_lines("x #if-no-cards #if-cards\n", true),
            "x #if-no-cards\n"
        );
        assert_eq!(perm_lines("x #if-no-cards #if-cards\n", false), "");
    }
}
