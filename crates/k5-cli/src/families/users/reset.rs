//! 0.46.20's password resets, as the shell's `_users_reset_link` and
//! `_users_reset_owner_password` answer them (`cli/src/clone.sh`).
//!
//! - `reset-link <username> [--json]`: one POST of `/cli/users/reset-link`
//!   through [`Users::post_checked`]; when it answers `confirm_required`
//!   and stdin is a terminal, the maker's own password again, by Python's
//!   getpass on the terminal, and the POST again with it as
//!   `confirmPassword`. Then the reader ([`read_link`]).
//! - `reset-owner-password <login>`: no request. Not as root, only on
//!   Linux, the first root helper that is there and executable, and its
//!   `helper version` must announce the reset (`namespaces.ownerreset` and
//!   protocol 24); then the one root command to run.

use super::read::{head, loads, or, text, unparseable};
use super::{held, pw_value, s, Form, Stop, Users};
use crate::cards::Decode;
use crate::confirm;
use crate::exit::Exit;
use crate::families::tunnel::Out;
use crate::families::{get, py_get, py_space, raised, Raise, Shown};
use crate::out::json::{self, Options, Value};
use crate::out::py;
use crate::prompt::{self, Getpass, Secret};
use crate::transport::Call;
use k2_client::{cli_name, product_name};

/// The reset link's route.
pub const RESET_LINK: &str = "/cli/users/reset-link";
pub const LINK_USAGE: &str = concat!(
    "Usage: ",
    cli_name!(),
    " users reset-link <username> [--json]"
);
pub const OWNER_USAGE: &str = concat!(
    "Usage: ",
    cli_name!(),
    " users reset-owner-password <login>"
);
/// `_USERS_ROOT_HELPERS`, in the shell's order.
pub const ROOT_HELPERS: [&str; 2] = [
    "/usr/local/libexec/k2-root-helper",
    "/usr/lib/k2/k2-root-helper",
];
/// `_USERS_HELPER_TOO_OLD` (the daemon's words too).
pub const HELPER_TOO_OLD: &str =
    "this server's root helper is too old for an owner reset; update it";
/// The getpass prompt for the maker's own password.
pub const PROMPT: &str = "Your own password (to make the link): ";
/// A password flag on `reset-owner-password`.
pub const NEVER_TAKES_PASSWORD: &str = "Error: this command never takes the password. The root helper asks for it: run the command this one prints (users reset-owner-password <login>).";

const UNPARSEABLE: &str = "Error: daemon returned an unparseable response: ";

/// The codes the reader counts as a refusal (exit 3).
const REFUSED_CODES: [&str; 8] = [
    "not_allowed",
    "person_only",
    "role_required",
    "confirm_failed",
    "confirm_required",
    "confirm_locked",
    "vault_presence_required",
    "owner_only",
];

/// `reset-link`'s words.
pub fn parse_link(rest: &[&str]) -> Form {
    let (mut user, mut json) = (String::new(), false);
    for w in rest {
        match *w {
            "--json" => json = true,
            "--help" | "-h" => return Form::Stop(Stop::help()),
            _ if w.starts_with('-') => {
                return Form::Stop(Stop::usage(format!("Error: unknown flag '{w}'")))
            }
            _ if user.is_empty() => user = w.to_string(),
            _ => return Form::Stop(Stop::usage(format!("Error: unexpected argument '{w}'"))),
        }
    }
    if user.is_empty() {
        return Form::Stop(Stop::usage(LINK_USAGE));
    }
    Form::ResetLink { user, json }
}

/// `reset-owner-password`'s words.
pub fn parse_owner(rest: &[&str]) -> Form {
    let mut login = String::new();
    for w in rest {
        match *w {
            "--password" | "--pass" | "--password-stdin" => {
                return Form::Stop(Stop::usage(NEVER_TAKES_PASSWORD))
            }
            _ if w.starts_with("--password=") || w.starts_with("--pass=") => {
                return Form::Stop(Stop::usage(NEVER_TAKES_PASSWORD))
            }
            "--help" | "-h" => return Form::Stop(Stop::help()),
            _ if w.starts_with('-') => {
                return Form::Stop(Stop::usage(format!("Error: unknown flag '{w}'")))
            }
            _ if login.is_empty() => login = w.to_string(),
            _ => return Form::Stop(Stop::usage(format!("Error: unexpected argument '{w}'"))),
        }
    }
    if login.is_empty() {
        return Form::Stop(Stop::usage(OWNER_USAGE));
    }
    Form::ResetOwner { login }
}

/// `reset-link`'s run: the POST, the password again where the shell asks
/// it, then the reader.
pub fn link(u: &mut Users<'_>, user: &str, as_json: bool, decode: Decode) -> Result<Exit, Exit> {
    let body = confirm::dumps(&confirm::object(vec![("username", s(user))]));
    let mut resp = u.post_checked(RESET_LINK, &body)?;
    if error_code(&resp) == "confirm_required" && prompt::stdin_is_tty() {
        // Typed: never over plain http to another computer.
        if !crate::prelude::plain_http::password_transport_ok() {
            return Ok(Exit::Usage);
        }
        // Python's getpass: the controlling terminal, else stdin's ([`super::run`]
        // handed the line to the shell when neither can be used).
        let got = match prompt::getpass_tty(PROMPT) {
            Some(g) => g,
            None => match prompt::getpass_stdin_tty(PROMPT) {
                Some(g) => g,
                None => return Ok(Exit::Error),
            },
        };
        // `pw="$(python3 … getpass …)" || return 1`.
        let pw = match got {
            Getpass::Line(line) => Secret::new(held(line.expose())),
            Getpass::Cancelled => return Ok(Exit::Error),
        };
        if crate::pylocale::secret_refused(decode, pw.expose()) {
            return Ok(crate::pylocale::secret_refusal("password"));
        }
        if decode == Decode::Strict {
            if let Err(e) = std::str::from_utf8(pw.expose()) {
                let at = e.valid_up_to();
                let r = Raise::at(
                    4,
                    format!(
                        "UnicodeDecodeError: 'utf-8' codec can't decode byte 0x{:02x} in position {at}: invalid start byte",
                        pw.expose()[at]
                    ),
                );
                return Ok(raised(String::new(), String::new(), &r).print());
            }
        }
        let body = confirm::dumps(&confirm::object(vec![
            ("username", s(user)),
            ("confirmPassword", pw_value(&pw)),
        ]));
        drop(pw);
        resp = u.held(RESET_LINK, Call::PostJson(body.as_bytes()))?;
        drop(body);
    }
    Ok(read_link(&resp, as_json).print())
}

/// The first reader: `d["error"]["code"]`, or empty (an answer that is no
/// JSON, or not UTF-8, reads as `{}`).
fn error_code(resp: &[u8]) -> String {
    let Ok(t) = std::str::from_utf8(resp) else {
        return String::new();
    };
    let d = json::parse(if t.is_empty() { "{}" } else { t }).unwrap_or(Value::Null);
    let Value::Object(p) = &d else {
        return String::new();
    };
    let Some(Value::Object(e)) = get(p, "error") else {
        return String::new();
    };
    match get(e, "code") {
        Some(c) => py::str_of(c),
        None => String::new(),
    }
}

/// `reset-link`'s reader.
pub fn read_link(raw: &[u8], as_json: bool) -> Shown {
    let t = text(raw);
    let Some(d) = loads(&t) else {
        return unparseable(UNPARSEABLE, &t);
    };
    let mut o = Out::default();
    let r = read_link_body(&mut o, &d, &t, as_json);
    o.done(r)
}

fn read_link_body(o: &mut Out, d: &Value, t: &str, as_json: bool) -> Result<Exit, Raise> {
    let p = match d {
        Value::Object(p) => Some(p),
        _ => None,
    };
    let err = p
        .and_then(|p| get(p, "error"))
        .cloned()
        .unwrap_or(Value::Null);
    let ok = p.is_some_and(|p| get(p, "ok").is_some_and(py::truthy));
    let p = match p {
        Some(p) if ok && err == Value::Null => p,
        _ => return link_failed(o, &err, t),
    };
    if as_json {
        o.out(&json::to_string(d, &Options::default()).unwrap_or_default());
        return Ok(Exit::Ok);
    }
    let username = super::str_opt(get(p, "username"));
    let minutes = py::str_of(get(p, "minutes").unwrap_or(&Value::Int("30".into())));
    o.out(&format!(
        "Reset link for {username} (works once, for {minutes} minutes; shown only now):"
    ));
    o.out(&format!("  {}", super::str_opt(get(p, "link"))));
    o.out(&format!(
        "Send it to them yourself. A new link for {username} cancels this one."
    ));
    if let Some(n) = get(p, "cancelled").filter(|v| py::truthy(v)) {
        let one = match n {
            Value::Int(d) => d == "1",
            Value::Float(f) => *f == 1.0,
            Value::Bool(b) => *b,
            _ => false,
        };
        let digits = py::percent_d(n).map_err(|e| Raise::at(24, e))?;
        o.out(&format!(
            "(It cancelled {digits} older link{}.)",
            if one { "" } else { "s" }
        ));
    }
    Ok(Exit::Ok)
}

/// The reader's failure: the hint, and 3 for a refusal, else 1.
fn link_failed(o: &mut Out, err: &Value, t: &str) -> Result<Exit, Raise> {
    let (code, hint) = match err {
        Value::Object(ep) => (
            or(get(ep, "code"), s("")),
            or(get(ep, "hint"), or(get(ep, "code"), s("error"))),
        ),
        other => {
            let h = head(t);
            let last = s(if h.is_empty() { "empty response" } else { &h });
            (s(""), s(&py::str_of(&or(Some(other), last))))
        }
    };
    o.err(&format!("Error: {}", py::str_of(&hint)));
    // `code in (…) or "forbidden" in hint.lower() or "token" in hint.lower()`.
    let coded =
        matches!(&code, Value::Str(c) if c.as_str().is_some_and(|c| REFUSED_CODES.contains(&c)));
    let refused = coded || {
        let Value::Str(_) = &hint else {
            return Err(Raise::no_attribute(16, &hint, "lower"));
        };
        let low = py::str_of(&hint).to_lowercase();
        low.contains("forbidden") || low.contains("token")
    };
    Ok(if refused { Exit::Refused } else { Exit::Error })
}

/// `reset-owner-password <login>`: what the shell prints, nothing sent.
pub fn owner(login: &str) -> Exit {
    // `[ "$(id -u)" = "0" ]`.
    // SAFETY: geteuid only reads the process's ids. (Windows has no root: never.)
    #[cfg(unix)]
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    if root {
        return Shown::err(
            format!("Error: do not run this CLI with sudo. Run the root helper itself: sudo /usr/local/libexec/k2-root-helper reset-owner-password {login}\n"),
            Exit::Usage,
        )
        .print();
    }
    // `[ "$(uname -s)" != "Linux" ]`.
    if !cfg!(target_os = "linux") {
        return Shown::err(
            format!(
                "Error: reset-owner-password is for a Linux server's root helper. On a Mac or a Windows PC the owner resets it in person: {} users set-password {login} (this computer's own check).\n",
                cli_name!()
            ),
            Exit::Usage,
        )
        .print();
    }
    let Some(helper) = ROOT_HELPERS.iter().find(|h| executable(h)) else {
        return Shown::err(
            format!(
                "Error: this server has no root helper; install it first ({} root-helper status says how).\n",
                cli_name!()
            ),
            Exit::Error,
        )
        .print();
    };
    let too_old = format!(
        "Error: {HELPER_TOO_OLD} ({} root-helper status)\n",
        cli_name!()
    );
    match probe(helper) {
        Ok(true) => Shown::out(format!(
            "Run this from your own login on the server (SSH or the console), never from an agent or a {product} terminal:\n\n  sudo {helper} reset-owner-password {login}\n\nIt asks for the new password (twice, not shown). The password is temporary: {login} chooses a new one at the next sign-in.\n{login} is signed out everywhere and sees a notice in the app and on a paired phone: your password was reset by an administrator of this server.\n",
            product = product_name!()
        ))
        .print(),
        Ok(false) => Shown::err(too_old, Exit::Refused).print(),
        // The probe's Python raised: its traceback, then the line.
        Err(r) => Shown::err(r.text() + &too_old, Exit::Refused).print(),
    }
}

/// `[ -x "$h" ]`.
#[cfg(unix)]
fn executable(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: access only reads the NUL-ended path.
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

#[cfg(not(unix))]
fn executable(_path: &str) -> bool {
    false
}

/// `"$helper" helper version 2>/dev/null | python3 -I -c '…'` under
/// `pipefail`: true when both ends exit 0, the Python's `ok`. `Err`: the
/// Python raised (its traceback goes to stderr; the pipe fails).
fn probe(helper: &str) -> Result<bool, Raise> {
    use std::process::{Command, Stdio};
    let run = Command::new(helper)
        .args(["helper", "version"])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let (stdout, helper_ok) = match run {
        Ok(o) => (o.stdout, o.status.success()),
        // bash's own exec error goes to /dev/null too; the Python reads
        // nothing.
        Err(_) => (Vec::new(), false),
    };
    let announced = announces_reset(&stdout)?;
    Ok(helper_ok && announced)
}

/// The probe's Python on the helper's output: `json.load` (any failure is
/// exit 1: false), then `isinstance(v, dict) and (v.get("namespaces") or
/// {}).get("ownerreset") is True and int(v.get("protocol") or 0) >= 24`.
pub fn announces_reset(stdout: &[u8]) -> Result<bool, Raise> {
    let Ok(t) = std::str::from_utf8(stdout) else {
        return Ok(false);
    };
    let Ok(v) = json::parse(t) else {
        return Ok(false);
    };
    let Value::Object(p) = &v else {
        return Ok(false);
    };
    let ns = or(get(p, "namespaces"), Value::Object(Vec::new()));
    if py_get(&ns, "ownerreset", 7)? != Some(&Value::Bool(true)) {
        return Ok(false);
    }
    let proto = or(get(p, "protocol"), Value::Int("0".into()));
    let digits = py_int(&proto).map_err(|e| Raise::at(7, e))?;
    Ok(at_least_24(&digits))
}

/// `int(v)`: its digits, or Python's exception line.
fn py_int(v: &Value) -> Result<String, String> {
    match v {
        Value::Int(_) | Value::Bool(_) | Value::Float(_) => py::percent_d(v),
        Value::Str(t) => {
            let raw = py::str_of(v);
            let invalid = || {
                format!(
                    "ValueError: invalid literal for int() with base 10: {}",
                    py::repr(&Value::Str(t.clone()))
                )
            };
            let w = raw.trim_matches(py_space);
            let (neg, body) = match w.strip_prefix('-') {
                Some(b) => (true, b),
                None => (false, w.strip_prefix('+').unwrap_or(w)),
            };
            // Digits, a single `_` only between two of them.
            let ok = !body.is_empty()
                && !body.starts_with('_')
                && !body.ends_with('_')
                && !body.contains("__")
                && body.chars().all(|c| c.is_ascii_digit() || c == '_');
            if !ok {
                return Err(invalid());
            }
            let digits: String = body.chars().filter(|c| *c != '_').collect();
            let digits = digits.trim_start_matches('0');
            Ok(match (neg, digits.is_empty()) {
                (_, true) => "0".to_string(),
                (true, false) => format!("-{digits}"),
                (false, false) => digits.to_string(),
            })
        }
        other => Err(format!(
            "TypeError: int() argument must be a string, a bytes-like object or a real number, not '{}'",
            py::type_name(other)
        )),
    }
}

/// `n >= 24` on an integer's digits.
fn at_least_24(digits: &str) -> bool {
    if digits.starts_with('-') {
        return false;
    }
    digits.len() > 2 || digits.parse::<u32>().is_ok_and(|n| n >= 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_reads_the_announcement_as_the_shell_python_does() {
        let yes = br#"{"protocol":24,"namespaces":{"ownerreset":true}}"#;
        assert_eq!(announces_reset(yes), Ok(true));
        let newer = br#"{"protocol":"0025","namespaces":{"ownerreset":true}}"#;
        assert_eq!(announces_reset(newer), Ok(true));
        let old = br#"{"protocol":23,"namespaces":{"ownerreset":true}}"#;
        assert_eq!(announces_reset(old), Ok(false));
        let no_flag = br#"{"protocol":30,"namespaces":{"ownerreset":1}}"#;
        assert_eq!(announces_reset(no_flag), Ok(false));
        assert_eq!(announces_reset(b"not json"), Ok(false));
        assert_eq!(announces_reset(b"[1]"), Ok(false));
        let r = announces_reset(br#"{"namespaces":[1]}"#).expect_err("a list has no get");
        assert!(
            r.exception.starts_with("AttributeError: 'list'"),
            "{}",
            r.exception
        );
        let r = announces_reset(br#"{"protocol":"x","namespaces":{"ownerreset":true}}"#)
            .expect_err("int('x') raises");
        assert_eq!(
            r.exception,
            "ValueError: invalid literal for int() with base 10: 'x'"
        );
    }

    #[test]
    fn the_words_end_as_the_shell_says() {
        assert_eq!(
            parse_owner(&["--password=x", "ann"]),
            Form::Stop(Stop::usage(NEVER_TAKES_PASSWORD))
        );
        assert_eq!(parse_owner(&[]), Form::Stop(Stop::usage(OWNER_USAGE)));
        assert_eq!(
            parse_owner(&["ann"]),
            Form::ResetOwner {
                login: "ann".into()
            }
        );
        assert_eq!(
            parse_link(&["bo", "--json"]),
            Form::ResetLink {
                user: "bo".into(),
                json: true
            }
        );
        assert_eq!(
            parse_link(&["bo", "--x"]),
            Form::Stop(Stop::usage("Error: unknown flag '--x'"))
        );
    }
}
