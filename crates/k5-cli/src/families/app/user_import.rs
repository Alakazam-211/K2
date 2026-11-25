//! `app user import <app> --file users.jsonl [--apply] [--role R]
//! [--json]`, App users from another user store with their own ids, as
//! the shell CLI's `_app_user_import` (`cli/src/app-db.sh`, through
//! `cmd_skin`'s `user` arm) answers it. A dry run unless `--apply`.
//!
//! - A usage mistake is one JSON line on stderr and exit 1, nothing sent:
//!   an unknown flag (the word as typed, not escaped), no App or no
//!   `--file`, a file `test -r` can't read.
//! - The file is read as Python reads it in text mode with UTF-8: line
//!   ends (`\r\n`, `\r`) become `\n` and a BOM stays. A file that isn't
//!   UTF-8 is refused before anything is sent: one plain line, exit 2. A
//!   folder is Python's `IsADirectoryError` traceback, exit 1.
//! - The body is `json.dumps({"app", "lines", "apply"[, "role"]})` (ASCII
//!   escapes), POSTed once with curl's `--max-time 600`. The file's bytes
//!   are only ever in that body, never in argv or the environment.
//! - A 200 or a 409 is printed (`--json` as it came, else the shell's
//!   Python line for line); exit 1 when the answer lists clashes. Any
//!   other status is `_app_db_fail`: a 400 is its line and exit 1, the
//!   rest `_compute_fail`.

use super::call::Ctx;
use super::py::{self, Out};
use super::wallet::raw;
use super::{Answer, Stop};
use crate::exit::Exit;
use crate::families::{py_len, Raise, Shown};
use crate::out::json::{self, Options, Text, Value};
use crate::out::py as pyfmt;
use k2_client::{cli_name, product_name};

/// No App or no `--file`.
const USAGE: &str = concat!(
    "{\"error\":\"usage\",\"hint\":\"",
    cli_name!(),
    " app user import <app> --file users.jsonl [--apply] [--role R]: one JSON object per line (id, email, encrypted_password, raw_app_meta_data, raw_user_meta_data, created_at, banned_until)\"}"
);

/// An unknown flag's hint, after `unexpected <flag>`.
const UNEXPECTED_TAIL: &str = concat!(
    " (",
    cli_name!(),
    " app user import <app> --file users.jsonl [--apply] [--role R])\"}"
);

/// The counts line, with `{}` where each value goes.
const COUNTS: &str = concat!(
    "  new {}, updated {}, unchanged {} \u{b7} without a password {} \u{b7} disabled (banned) {} \u{b7} ",
    product_name!(),
    " password kept {}"
);

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub app: String,
    pub file: String,
    pub apply: bool,
    pub role: String,
    pub json: bool,
}

/// The words after `import`. `None`: a help form (the front's).
pub fn parse(words: &[&str]) -> Option<Result<Ask, Stop>> {
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return None;
    }
    Some(walk(words))
}

/// `_app_user_import`'s loop and its first check.
fn walk(words: &[&str]) -> Result<Ask, Stop> {
    let mut a = Ask {
        app: String::new(),
        file: String::new(),
        apply: false,
        role: String::new(),
        json: false,
    };
    let mut rest = words;
    while let Some(w) = rest.first().copied() {
        // `x="${2-}"; if [ $# -ge 2 ]; then shift 2; else shift; fi`.
        let slot = match w {
            "--file" => Some(&mut a.file),
            "--app" => Some(&mut a.app),
            "--role" => Some(&mut a.role),
            _ => None,
        };
        if let Some(slot) = slot {
            *slot = rest.get(1).copied().unwrap_or("").to_string();
            rest = rest.get(2..).unwrap_or_default();
            continue;
        }
        if let Some(v) = w.strip_prefix("--file=") {
            a.file = v.to_string();
        } else if let Some(v) = w.strip_prefix("--app=") {
            a.app = v.to_string();
        } else if let Some(v) = w.strip_prefix("--role=") {
            a.role = v.to_string();
        } else if w == "--apply" {
            a.apply = true;
        } else if w == "--json" {
            a.json = true;
        } else if w.starts_with('-') {
            return Err(Stop {
                line: format!("{{\"error\":\"usage\",\"hint\":\"unexpected {w}{UNEXPECTED_TAIL}"),
                exit: Exit::Error,
            });
        } else if a.app.is_empty() {
            a.app = w.to_string();
        }
        rest = &rest[1..];
    }
    if a.app.is_empty() || a.file.is_empty() {
        return Err(Stop {
            line: USAGE.to_string(),
            exit: Exit::Error,
        });
    }
    Ok(a)
}

/// `[ -r "$file" ]`.
#[cfg(unix)]
fn readable(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: a valid NUL-terminated path and a plain mode.
    unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 }
}

#[cfg(not(unix))]
fn readable(path: &str) -> bool {
    std::fs::File::open(path).is_ok()
}

/// What reading the file as the shell's Python does came to.
enum Read {
    /// The text, line ends made `\n`.
    Text(String),
    /// Not UTF-8: the refusal's line, exit 2.
    NotUtf8,
    /// `open()` raised (at line 4).
    Raised(Raise),
}

/// `with open(path, encoding="utf-8") as f: lines = f.read()`.
fn read(path: &str) -> Read {
    let shown = pyfmt::repr(&Value::Str(Text::from(path)));
    if std::path::Path::new(path).is_dir() {
        return Read::Raised(Raise::at(
            4,
            format!("IsADirectoryError: [Errno 21] Is a directory: {shown}"),
        ));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            let n = e.raw_os_error().unwrap_or(0);
            let class = match e.kind() {
                std::io::ErrorKind::NotFound => "FileNotFoundError",
                std::io::ErrorKind::PermissionDenied => "PermissionError",
                _ => "OSError",
            };
            let words = e.to_string();
            let words = words
                .strip_suffix(&format!(" (os error {n})"))
                .unwrap_or(&words)
                .to_string();
            return Read::Raised(Raise::at(
                4,
                format!("{class}: [Errno {n}] {words}: {shown}"),
            ));
        }
    };
    match String::from_utf8(bytes) {
        Ok(text) => Read::Text(text.replace("\r\n", "\n").replace('\r', "\n")),
        Err(_) => Read::NotUtf8,
    }
}

/// The request's body: `print(json.dumps(b))`.
fn body(a: &Ask, lines: &str) -> String {
    let mut pairs = vec![
        (Text::from("app"), Value::Str(Text::from(a.app.as_str()))),
        (Text::from("lines"), Value::Str(Text::from(lines))),
        (Text::from("apply"), Value::Bool(a.apply)),
    ];
    if !a.role.is_empty() {
        pairs.push((Text::from("role"), Value::Str(Text::from(a.role.as_str()))));
    }
    json::to_string(&Value::Object(pairs), &Options::default()).unwrap_or_default()
}

/// Runs it: what it printed, or the exit it ended with.
pub fn run(ctx: &mut Ctx, a: &Ask) -> Answer {
    if !readable(&a.file) {
        // The name as typed, not escaped (the shell's echo).
        return Ok(Shown::err(
            format!(
                "{{\"error\":\"usage\",\"hint\":\"can't read {}\"}}\n",
                a.file
            ),
            Exit::Error,
        ));
    }
    let lines = match read(&a.file) {
        Read::Text(t) => t,
        Read::NotUtf8 => {
            return Ok(Shown::err(
                format!(
                    "Error: {} isn't UTF-8 text; save it as UTF-8 and try again\n",
                    a.file
                ),
                Exit::Usage,
            ))
        }
        Read::Raised(e) => return Ok(Out::default().done(Err(e))),
    };
    let body = body(a, &lines);
    let s = ctx.post_max("/cli/app/user/import", &body, 600)?;
    if !matches!(s.status.as_str(), "200" | "409") {
        return Err(super::walls::db_fail(ctx, &s));
    }
    if a.json {
        // `printf '%s\n' "$_CP_BODY"`, then `sys.exit(1 if
        // json.load(sys.stdin).get("clashes") else 0)`.
        let mut shown = raw(&s.body);
        let r = py::load(&s.body, 1)
            .and_then(|v| py::dget(&v, "clashes", 1))
            .map(|c| {
                if py::truthy(&c) {
                    Exit::Error
                } else {
                    Exit::Ok
                }
            });
        let tail = Out::default().done(r);
        shown.stderr = tail.stderr;
        shown.exit = tail.exit;
        return Ok(shown);
    }
    Ok(super::access::answer(&s.body, false, lines_of))
}

/// The shell's printer, line for line (line 1 is the empty rest of the
/// `python3 -c '` line).
fn lines_of(body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 3)?;
    let done = py::truthy(&py::dget(&v, "written", 4)?);
    let app = py::dget(&v, "app", 5)?;
    let what = if done {
        "imported"
    } else if py::truthy(&py::dget(&v, "apply", 5)?) {
        "refused, nothing written"
    } else {
        "dry run, nothing written"
    };
    o.line(&format!("App users for {}: {what}", py::s(&app)));
    let counts: Vec<String> = [
        "new",
        "updated",
        "unchanged",
        "passwordless",
        "disabled",
        "keptK2Password",
    ]
    .iter()
    .map(|k| py::dget(&v, k, 7).map(|x| py::s(&x)))
    .collect::<Result<_, _>>()?;
    let mut line = String::new();
    let mut parts = COUNTS.split("{}");
    for c in &counts {
        line.push_str(parts.next().unwrap_or_default());
        line.push_str(c);
    }
    line.push_str(parts.next().unwrap_or_default());
    o.line(&line);
    let names = py::or(py::dget(&v, "derivedUsernames", 8)?, py::empty_list());
    for n in py::iter(&py::head(&names, 20, 9)?, 9)? {
        o.line(&format!(
            "  username {} for {} (from the email)",
            py::s(&py::dget(&n, "username", 10)?),
            py::s(&py::dget(&n, "id", 10)?)
        ));
    }
    let len = py_len(&names, 11)?;
    if len > 20 {
        o.line(&format!(
            "  ... and {} more usernames (--json lists every one)",
            len - 20
        ));
    }
    for c in py::iter(&py::or(py::dget(&v, "clashes", 13)?, py::empty_list()), 13)? {
        let at = py::dget(&c, "line", 14)?;
        let reason = py::dget(&c, "reason", 14)?;
        let email = if py::truthy(&py::dget(&c, "email", 14)?) {
            format!(" ({})", py::s(&py::idx(&c, "email", 14)?))
        } else {
            String::new()
        };
        o.line(&format!(
            "  clash line {}: {}{email}",
            py::s(&at),
            py::s(&reason)
        ));
    }
    if py::truthy(&py::dget(&v, "clashes", 15)?) {
        o.err("  fix the clashing lines (or leave them out) and run again; --apply writes nothing while any clash");
        return Ok(Exit::Error);
    }
    if !done {
        o.line("  run again with --apply to write; ids are kept, bcrypt passwords work and become Argon2 at each first sign-in");
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(words: &[&str]) -> Result<Ask, String> {
        parse(words)
            .expect("the binary's")
            .map_err(|stop| format!("{} {}", stop.exit.code(), stop.line))
    }

    fn printed(body: &str) -> (String, String, i32) {
        let shown = super::super::access::answer(body.as_bytes(), false, lines_of);
        (shown.stdout, shown.stderr, shown.exit.code())
    }

    #[test]
    fn the_words_as_the_shells_loop_reads_them() {
        let a = ask(&[
            "shop",
            "other",
            "--file",
            "u.jsonl",
            "--role=member",
            "--apply",
        ])
        .unwrap();
        assert_eq!(
            (a.app.as_str(), a.file.as_str(), a.role.as_str(), a.apply),
            ("shop", "u.jsonl", "member", true)
        );
        // `--app` wins over a name before it; a name after it is ignored.
        let a = ask(&["x", "--app", "shop", "y", "--file=f"]).unwrap();
        assert_eq!(a.app, "shop");
        // A value flag as the last word takes nothing: the usage line.
        assert!(ask(&["shop", "--file"])
            .unwrap_err()
            .starts_with("1 {\"error\":\"usage\""));
        assert_eq!(
            ask(&["shop", "--frob"]).unwrap_err(),
            format!(
                "1 {{\"error\":\"usage\",\"hint\":\"unexpected --frob ({} app user import <app> --file users.jsonl [--apply] [--role R])\"}}",
                cli_name!()
            )
        );
    }

    #[test]
    fn the_body_is_the_file_as_python_reads_it() {
        let a = ask(&["shop", "--file", "f"]).unwrap();
        assert_eq!(
            body(&a, "\u{feff}{\"email\":\"caf\u{e9}\"}\n\u{1F600}"),
            r#"{"app": "shop", "lines": "\ufeff{\"email\":\"caf\u00e9\"}\n\ud83d\ude00", "apply": false}"#
        );
        let a = ask(&["shop", "--file", "f", "--role", "r", "--apply"]).unwrap();
        assert!(body(&a, "").ends_with(r#""apply": true, "role": "r"}"#));
    }

    #[test]
    fn the_printer_reads_as_the_shell_does() {
        let (out, err, code) = printed(
            r#"{"app":"shop","apply":false,"written":false,"new":2,"updated":0,"unchanged":0,"passwordless":0,"disabled":0,"keptK2Password":0,"derivedUsernames":[{"id":"i1","username":"ada"}],"clashes":[]}"#,
        );
        assert!(out.starts_with("App users for shop: dry run, nothing written\n"));
        assert!(out.contains("  username ada for i1 (from the email)\n"));
        assert!(out.ends_with("become Argon2 at each first sign-in\n"));
        assert_eq!((err.as_str(), code), ("", 0));
        let (out, err, code) = printed(
            r#"{"app":"c","apply":true,"clashes":[{"line":2,"reason":"taken","email":"d@example.com"},{"line":3,"reason":"r"}]}"#,
        );
        assert!(out.contains("refused, nothing written"));
        assert!(out.contains("  clash line 2: taken (d@example.com)\n  clash line 3: r\n"));
        assert!(err.starts_with("  fix the clashing lines"));
        assert_eq!(code, 1);
        let many: Vec<String> = (0..23)
            .map(|i| format!("{{\"id\":\"i{i}\",\"username\":\"u{i}\"}}"))
            .collect();
        let (out, _, _) = printed(&format!(
            "{{\"written\":true,\"derivedUsernames\":[{}]}}",
            many.join(",")
        ));
        assert!(out.contains("  username u19 for i19"));
        assert!(!out.contains("u20"));
        assert!(out.contains("  ... and 3 more usernames (--json lists every one)\n"));
        let (_, err, code) = printed("[]");
        assert!(err.ends_with("AttributeError: 'list' object has no attribute 'get'\n"));
        assert_eq!(code, 1);
    }
}
