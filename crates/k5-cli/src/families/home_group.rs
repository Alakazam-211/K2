//! `k5 home-group list|add` (0.47.1, prd-hire-placement-v1): a person's
//! Home groups (the group bar on Home), and putting an agent in one, as
//! the shell CLI's `cmd_home_group` answers them (`cli/src/home-group.sh`):
//!
//! - `GET /cli/agents/home-groups` → `{ok, person, groups[{id,name}],
//!   focusGroupsOn}`;
//! - `POST /cli/agents/home-groups/add {group, workspace[, dryRun]}`: the
//!   daemon finds the group (id, name in any case, the start of one name)
//!   and the workspace (handle, name or path), and checks who may.
//!
//! Each is one `cli_send_json` ([`Client::send_json`]): the cell socket
//! first in a session, then TCP after "not served" or a failed connect.
//!
//! What runs, in the shell's order:
//!
//! 1. The settings and the two gates ([`crate::prelude::gate`]).
//! 2. The hire family's `id` tool (`agent-teams`), locked: in a session a
//!    passport the daemon no longer knows with its socket gone, and no
//!    passport at all, are refused with exit 3 ([`crate::prelude::id_tool`]).
//! 3. The words ([`parse`]): the verb (the bare noun, or a flag first, is
//!    `list`), `--json`, `--dry-run`, `--` (every word after it is a word),
//!    any other `-…` is `unknown flag`. A stop is `_hg_usage`'s line,
//!    plain or JSON as `--json` stood when it was read, exit 2.
//! 4. The verb. `add` sends the workspace as typed, unless it has a `/` or
//!    is `.` or `..`: then `os.path.abspath(os.path.expanduser(ws))`.
//! 5. `_hg_check_answer` on the answer ([`check`]): no answer is
//!    `daemon_unreachable` (exit 1); an answer that is no JSON is
//!    `daemon_error`; a refusal or an error is the daemon's code and hint
//!    (3 for 401 and 403; 4 for 404, `ambiguous` and `no_home_groups`;
//!    else 1).
//! 6. The EXIT trap's lines ([`crate::prelude::Closing`]).
//!
//! The shell CLI answers these forms itself ([`run`] returns `None`): any
//! form with `-h` or `--help` before a bare `--`; a word that is not
//! UTF-8; an `add` whose workspace starts with `~` and has a `/` with a
//! `HOME` that is not UTF-8 or a user the binary can't look up, or whose
//! path is relative from a folder that is not UTF-8; a port that is set
//! but is no port curl takes; a `python3` the binary can't tell; and the
//! shared Codex server check.
//!
//! Where this differs from the shell: an answer that is not UTF-8 is read
//! with U+FFFD for each bad byte (the daemon sends none). The command's
//! name in the lines is the brand's ([`k2_client::brand::CLI_NAME`]); the
//! shell types `k2` there.

use super::{curl_port, hook_sock, s, without_nuls, Shown};
use crate::daemon::{self, Settings};
use crate::exit::Exit;
use crate::out::json::{self, Options, Text, Value};
use crate::out::pylib::{json as pyjson, ops, path as pypath};
use crate::out::{self, py};
use crate::passport;
use crate::prelude::{self, Closing};
use crate::python;
use crate::transport::{Client, Error};
use std::ffi::OsString;
use std::path::Path;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["home-group", "home-groups"];
/// The binary answers every form; [`run`] hands the ones it names to
/// the shell.
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

/// The tool's name in the shell's tool policy: the hire family's.
pub const TOOL: &str = "agent-teams";

/// The list's route.
pub const LIST: &str = "/cli/agents/home-groups";
/// `add`'s route.
pub const ADD: &str = "/cli/agents/home-groups/add";

/// A verb and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    List,
    /// The group, the workspace.
    Add(String, String),
}

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub verb: Verb,
    pub json: bool,
    pub dry_run: bool,
}

/// `_hg_usage <why>`: its hint and whether `--json` stood when it was
/// read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub why: String,
    pub json: bool,
}

impl Usage {
    /// The line on stderr: exit 2.
    pub fn print(&self) -> Exit {
        let hint = format!(
            "{} (usage: {} home-group list | add <group> <workspace>)",
            self.why,
            cli()
        );
        out::stderr_line(&err_line(self.json, &s("usage"), &s(&hint)));
        Exit::Usage
    }
}

/// The command's name, as every hint prints it.
fn cli() -> &'static str {
    k2_client::brand::CLI_NAME
}

/// `json.dumps(v)`: Python's defaults.
fn dumps(v: &Value) -> String {
    json::to_string(v, &Options::default())
        .expect("json.dumps with ensure_ascii writes any value json.loads gave")
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (Text::from(k), v)).collect())
}

/// `{"error": {"code", "hint"}}` with `--json`, else `Error (<code>):
/// <hint>`.
fn err_line(json: bool, code: &Value, hint: &Value) -> String {
    if json {
        dumps(&obj(vec![(
            "error",
            obj(vec![("code", code.clone()), ("hint", hint.clone())]),
        )]))
    } else {
        format!("Error ({}): {}", py::str_of(code), py::str_of(hint))
    }
}

/// `x or default`.
fn or(x: Option<&Value>, default: Value) -> Value {
    match x {
        Some(v) if py::truthy(v) => v.clone(),
        _ => default,
    }
}

/// `d.get(key)` on a dict, else `None`.
fn get<'a>(d: &'a Value, key: &str) -> Option<&'a Value> {
    match d {
        Value::Object(pairs) => super::get(pairs, key),
        _ => None,
    }
}

/// `cmd_home_group`'s words (after the noun; `-h` and `--help` never
/// reach here).
pub fn parse(words: &[&str]) -> Result<Form, Usage> {
    let (verb, rest) = match words.split_first() {
        Some((first, rest)) if !first.is_empty() && !first.starts_with('-') => (*first, rest),
        _ => ("list", words),
    };
    let mut json = false;
    let mut dry_run = false;
    let mut args: Vec<String> = Vec::new();
    let mut ended = false;
    for w in rest {
        if ended {
            args.push((*w).to_string());
            continue;
        }
        match *w {
            "--" => ended = true,
            "--json" => json = true,
            "--dry-run" => dry_run = true,
            _ if w.starts_with('-') => {
                return Err(Usage {
                    why: format!("unknown flag '{w}'"),
                    json,
                })
            }
            _ => args.push((*w).to_string()),
        }
    }
    let usage = |why: &str| Usage {
        why: why.to_string(),
        json,
    };
    let verb = match verb {
        "list" | "ls" => {
            if !args.is_empty() {
                return Err(usage("list takes no arguments"));
            }
            if dry_run {
                return Err(usage("--dry-run goes with add"));
            }
            Verb::List
        }
        "add" => {
            if args.len() != 2 {
                return Err(usage("add takes a group and a workspace"));
            }
            Verb::Add(args[0].clone(), args[1].clone())
        }
        other => return Err(usage(&format!("unknown verb '{other}'"))),
    };
    Ok(Form {
        verb,
        json,
        dry_run,
    })
}

/// The workspace as `add`'s Python sends it: as typed, unless it has a
/// `/` or is `.` or `..` (then `os.path.abspath(os.path.expanduser(ws))`).
/// `None`: the binary can't tell what Python would give.
pub fn workspace_word(ws: &str, home: Option<&str>) -> Option<String> {
    if !(ws.contains('/') || ws == "." || ws == "..") {
        return Some(ws.to_string());
    }
    let expanded = pypath::expanduser(ws, home)?;
    if !expanded.starts_with('/') {
        std::env::current_dir().ok()?.to_str()?;
    }
    Some(pypath::abspath(&expanded))
}

/// `add`'s request body.
pub fn add_body(group: &str, ws: &str, dry_run: bool) -> String {
    let mut pairs = vec![("group", s(group)), ("workspace", s(ws))];
    if dry_run {
        pairs.push(("dryRun", Value::Bool(true)));
    }
    dumps(&obj(pairs))
}

/// `k5 home-group ...`: `args` is the whole command line after `argv[0]`.
/// `None`: the shell CLI answers it (see the module's notes).
pub fn run(args: &[OsString]) -> Option<Exit> {
    let hook_sock = hook_sock();
    if hook_sock.is_some() && prelude::codex_env(std::env::vars_os().map(|(name, _)| name)) {
        return None;
    }
    let words: Vec<&str> = args
        .iter()
        .skip(1)
        .map(|a| a.to_str())
        .collect::<Option<_>>()?;
    if crate::dashdash::wants_help(&words) {
        return None;
    }
    if !python::family_native(python::here()) {
        return None;
    }
    // No HOME: the shell's (as `focus-group`'s).
    let home = std::env::var_os("HOME")?;
    // `add`'s workspace, as its Python makes it: the shell's when the
    // binary can't tell (`~…/…` reads HOME as text).
    let ws = match parse(&words) {
        Ok(Form {
            verb: Verb::Add(_, ws),
            ..
        }) => {
            let home = if ws.starts_with('~') && ws.contains('/') {
                Some(home.to_str()?)
            } else {
                None
            };
            Some(workspace_word(&ws, home)?)
        }
        _ => None,
    };
    for name in k2_client::env_names::PROJECT_PATH {
        if let Some(v) = std::env::var_os(name) {
            v.to_str()?;
        }
    }
    let settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if prelude::gate(&settings).is_none()
        && settings.port_text.as_deref().and_then(curl_port).is_none()
    {
        return None;
    }
    Some(run_with(args, &words, ws, hook_sock.as_deref(), settings))
}

fn run_with(
    args: &[OsString],
    words: &[&str],
    ws: Option<String>,
    hook_sock: Option<&Path>,
    mut settings: Settings,
) -> Exit {
    if let Some(gate) = prelude::gate(&settings) {
        return gate.stop();
    }
    let would_refuse = passport::current(args).would_refuse();
    if let Some(stop) = prelude::id_tool(&settings, hook_sock, would_refuse, TOOL) {
        return stop;
    }
    let form = match parse(words) {
        Ok(f) => f,
        Err(u) => return u.print(),
    };
    // `run` hands a port curl won't take to the shell.
    settings.port = settings.port_text.as_deref().and_then(curl_port);
    let mut client = match settings.client(would_refuse) {
        Ok(c) => c,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Exit::Error;
        }
    };
    let mut closing = Closing::default();
    let exit = {
        let mut cx = Cx {
            client: &mut client,
            closing: &mut closing,
            json: form.json,
        };
        let r = match &form.verb {
            Verb::List => cx.list(),
            Verb::Add(group, typed) => {
                let ws = ws.clone().unwrap_or_else(|| typed.clone());
                cx.add(&add_body(group, &ws, form.dry_run))
            }
        };
        match r {
            Ok(shown) => shown.print(),
            Err(exit) => exit,
        }
    };
    closing.flush(&mut client, exit);
    exit
}

/// An answer as the shell held it in `raw="$(cli_send_json …)"`: the
/// body (NULs dropped) and the status (0: no answer).
pub struct Raw {
    pub body: String,
    pub status: u16,
}

/// `_hg_check_answer <what>` on `raw`: `Ok` when the answer is a good
/// one, else its line on stderr and its exit.
pub fn check(raw: &Raw, what: &str, json: bool) -> Result<(), Shown> {
    let fail = |code: &str, hint: String| {
        Shown::err(err_line(json, &s(code), &s(&hint)) + "\n", Exit::Error)
    };
    if raw.status == 0 {
        return Err(fail(
            "daemon_unreachable",
            format!(
                "no answer from the {} daemon ({what})",
                k2_client::brand::PRODUCT_NAME
            ),
        ));
    }
    let Ok(d) = pyjson::loads(&raw.body) else {
        let head: String = raw.body.chars().take(300).collect();
        return Err(fail(
            "daemon_error",
            format!("unparseable answer (HTTP {}): {head}", raw.status),
        ));
    };
    let err = get(&d, "error").cloned();
    if raw.status >= 300 || err.as_ref().is_some_and(py::truthy) {
        let (code, hint) = match &err {
            Some(e @ Value::Object(_)) => {
                let code = or(get(e, "code"), s("error"));
                let hint = match get(e, "hint").filter(|v| py::truthy(v)) {
                    Some(h) => h.clone(),
                    None => or(get(e, "message"), s("")),
                };
                (code, hint)
            }
            other => {
                let hint = match other {
                    Some(e) if py::truthy(e) => py::str_of(e),
                    _ => format!("HTTP {}", raw.status),
                };
                (s("error"), s(&hint))
            }
        };
        let line = if json {
            dumps(&d)
        } else {
            format!("Error ({}): {}", py::str_of(&code), py::str_of(&hint))
        };
        let exit = if matches!(raw.status, 401 | 403) {
            Exit::Refused
        } else if raw.status == 404
            || ops::py_eq(&code, &s("ambiguous"))
            || ops::py_eq(&code, &s("no_home_groups"))
        {
            Exit::NotFound
        } else {
            Exit::Error
        };
        return Err(Shown::err(line + "\n", exit));
    }
    Ok(())
}

/// The list's printer on its body.
pub fn list_text(body: &str, json: bool) -> Shown {
    let d = pyjson::loads(body).unwrap_or(Value::Null);
    if json {
        return Shown::out(dumps(&d) + "\n");
    }
    let groups: Vec<&Value> = match get(&d, "groups") {
        Some(Value::Array(items)) => items
            .iter()
            .filter(|g| matches!(g, Value::Object(_)))
            .collect(),
        _ => Vec::new(),
    };
    if groups.is_empty() {
        return Shown::out(
            "No Home groups yet. They are made on Home (the group bar), by the person.\n",
        );
    }
    let mut stdout = String::new();
    for g in groups {
        let name = or(get(g, "name"), s("?"));
        let id = or(get(g, "id"), s(""));
        stdout.push_str(&format!(
            "  {} {}\n",
            super::py_left(&s(&py::str_of(&name)), 24),
            py::str_of(&id)
        ));
    }
    Shown::out(stdout)
}

/// `add`'s printer on its body.
pub fn add_text(body: &str, json: bool) -> Shown {
    let d = pyjson::loads(body).unwrap_or(Value::Null);
    if json {
        return Shown::out(dumps(&d) + "\n");
    }
    let g = match get(&d, "group") {
        Some(g @ Value::Object(_)) => py::str_of(&or(get(g, "name"), s("?"))),
        _ => "?".to_string(),
    };
    let w = py::str_of(&or(get(&d, "workspace"), s("it")));
    let line = if get(&d, "dryRun").is_some_and(py::truthy) {
        format!("DRY RUN: {w} would go in Home group {g}.")
    } else if get(&d, "changed").is_some_and(py::truthy) {
        format!("{w} is in Home group {g} now.")
    } else {
        format!("{w} is in Home group {g} already.")
    };
    Shown::out(line + "\n")
}

/// The command under way.
struct Cx<'a> {
    client: &'a mut Client,
    closing: &'a mut Closing,
    json: bool,
}

impl Cx<'_> {
    /// `raw="$(cli_send_json …)"`. A line that ended the command (a POST
    /// the cell socket may have run, or a session that would send the
    /// owner token) is printed here, and its exit is the error.
    fn send(&mut self, post: bool, path: &str, payload: &str) -> Result<Raw, Exit> {
        let passport = self.client.passport().is_some();
        match self.client.send_json(post, path, payload) {
            Ok(r) => {
                self.closing.answer(&r, passport);
                Ok(Raw {
                    body: String::from_utf8_lossy(&without_nuls(&r.body)).into_owned(),
                    status: r.status,
                })
            }
            Err(e @ (Error::MaybeApplied { .. } | Error::NoOwnerInSession { .. })) => {
                out::stderr_line(&e.to_string());
                Err(Exit::Error)
            }
            Err(_) => Ok(Raw {
                body: String::new(),
                status: 0,
            }),
        }
    }

    fn list(&mut self) -> Result<Shown, Exit> {
        let raw = self.send(false, LIST, "")?;
        check(&raw, LIST, self.json).map_err(|shown| shown.print())?;
        Ok(list_text(&raw.body, self.json))
    }

    fn add(&mut self, body: &str) -> Result<Shown, Exit> {
        let raw = self.send(true, ADD, body)?;
        check(&raw, ADD, self.json).map_err(|shown| shown.print())?;
        Ok(add_text(&raw.body, self.json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words() {
        assert_eq!(
            parse(&[]).unwrap(),
            Form {
                verb: Verb::List,
                json: false,
                dry_run: false
            }
        );
        assert!(parse(&["--json"]).unwrap().json);
        assert_eq!(parse(&["ls"]).unwrap().verb, Verb::List);
        assert_eq!(
            parse(&["add", "--json", "--", "-x", "scout"]).unwrap().verb,
            Verb::Add("-x".into(), "scout".into())
        );
        let f = parse(&["add", "Work", "scout", "--dry-run", "--json"]).unwrap();
        assert!(f.dry_run && f.json);
        let u = parse(&["list", "--dry-run"]).unwrap_err();
        assert_eq!(u.why, "--dry-run goes with add");
        let u = parse(&["add", "x", "--bogus", "--json"]).unwrap_err();
        assert_eq!(
            u,
            Usage {
                why: "unknown flag '--bogus'".into(),
                json: false
            }
        );
        assert_eq!(parse(&[""]).unwrap_err().why, "list takes no arguments");
        assert_eq!(
            parse(&["add", "Work"]).unwrap_err().why,
            "add takes a group and a workspace"
        );
        assert_eq!(parse(&["nope"]).unwrap_err().why, "unknown verb 'nope'");
    }

    #[test]
    fn the_workspace_and_the_body() {
        assert_eq!(workspace_word("scout", None).unwrap(), "scout");
        assert_eq!(workspace_word("~", Some("/h")).unwrap(), "~");
        assert_eq!(workspace_word("~/a/../b", Some("/h/")).unwrap(), "/h/b");
        assert_eq!(workspace_word("/x//y/.", None).unwrap(), "/x/y");
        assert_eq!(
            add_body("Work", "scout", true),
            r#"{"group": "Work", "workspace": "scout", "dryRun": true}"#
        );
    }

    #[test]
    fn the_check_and_the_lines() {
        let raw = |body: &str, status| Raw {
            body: body.into(),
            status,
        };
        assert!(check(&raw(r#"{"ok":true}"#, 200), LIST, false).is_ok());
        let e = check(&raw("", 0), LIST, false).unwrap_err();
        assert_eq!(e.exit, Exit::Error);
        let e = check(
            &raw(r#"{"error":{"code":"ambiguous","hint":"two"}}"#, 409),
            ADD,
            false,
        )
        .unwrap_err();
        assert_eq!(
            (e.stderr.as_str(), e.exit),
            ("Error (ambiguous): two\n", Exit::NotFound)
        );
        let e = check(&raw(r#"{"error":"no"}"#, 403), ADD, true).unwrap_err();
        assert_eq!(
            (e.stderr.as_str(), e.exit),
            ("{\"error\": \"no\"}\n", Exit::Refused)
        );
        assert_eq!(
            list_text(r#"{"groups":[{"id":"h1","name":"Work"},3]}"#, false).stdout,
            "  Work                     h1\n"
        );
        assert!(list_text(r#"{"groups":5}"#, false)
            .stdout
            .starts_with("No Home groups yet."));
        assert_eq!(
            add_text(
                r#"{"ok":true,"changed":false,"group":{"name":"Work"}}"#,
                false
            )
            .stdout,
            "it is in Home group Work already.\n"
        );
    }
}
