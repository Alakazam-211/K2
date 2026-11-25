//! `app cron` (`cmd_app_cron`, `cli/src/app-cron.sh`): the daemon calls
//! an App's own route on a schedule. `add`, `list|ls`, `rm|remove`,
//! `run-now` and `logs`, and the page with no verb.
//!
//! The exits are the family's own: 0 done, 1 a usage mistake (one JSON
//! line, `_app_cron_bad`), a 400 (`_app_db_fail`) or a run-now that
//! failed, 2 a value flag as the last word (`_need_value`'s line), 3
//! refused.
//!
//! - `add`, `rm` POST once (curl's 120 seconds); `run-now` POSTs once
//!   with curl's 3700 seconds (the App's route may run for an hour).
//! - `list` and `logs` are GETs.
//! - `--json`: the answer as it came, then exit 1 when its `ok` is false.
//!   Else the shell's Python, line for line.

use super::call::{Cj, Ctx};
use super::py::{self, Out};
use super::{Answer, Stop};
use crate::exit::Exit;
use crate::families::Raise;
use crate::out::json::{self, Options, Text, Value};
use crate::transport::encode::quote;
use k2_client::cli_name;

/// The help page (`_app_cron_usage`).
pub const PAGE: &str = "app/cron";

/// `_app_cron_bad`'s tail on every hint.
const TAIL: &str = concat!(" (", cli_name!(), " app cron --help)");

/// Which verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    Add,
    List,
    Rm,
    RunNow,
    Logs,
}

impl Sub {
    /// `$sub` after `ls` and `remove` became `list` and `rm`.
    fn name(self) -> &'static str {
        match self {
            Sub::Add => "add",
            Sub::List => "list",
            Sub::Rm => "rm",
            Sub::RunNow => "run-now",
            Sub::Logs => "logs",
        }
    }
}

/// The words of an `app cron <sub>` line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub sub: Sub,
    pub app: String,
    pub json: bool,
    pub schedule: String,
    pub path: String,
    pub method: String,
    pub missed: String,
    pub timeout: String,
    pub id: String,
    pub limit: String,
}

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// No verb: the page, on stdout.
    Page,
    Run(Words),
}

/// `_app_cron_bad <hint>`: `{"error":"usage","hint":…}` with the help
/// tail, exit 1.
fn bad(hint: &str) -> Stop {
    let hint = json::to_string(
        &Value::Str(Text::from(format!("{hint}{TAIL}").as_str())),
        &Options::default(),
    )
    .unwrap_or_default();
    Stop {
        line: format!("{{\"error\":\"usage\",\"hint\":{hint}}}"),
        exit: Exit::Error,
    }
}

/// The words after `cron`. `None`: a help form (the front's or the
/// shell's).
pub fn parse(rest: &[&str]) -> Option<Result<Ask, Stop>> {
    if rest.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return None;
    }
    let sub = match rest.first().copied().unwrap_or("") {
        "add" => Sub::Add,
        "list" | "ls" => Sub::List,
        "rm" | "remove" => Sub::Rm,
        "run-now" => Sub::RunNow,
        "logs" => Sub::Logs,
        "" | "help" => return Some(Ok(Ask::Page)),
        _ => {
            return Some(Err(bad(concat!(
                cli_name!(),
                " app cron add|list|rm|run-now|logs <app-id>"
            ))))
        }
    };
    Some(words(sub, &rest[1..]).map(Ask::Run))
}

/// `cmd_app_cron`'s loop and checks for `sub`.
pub fn words(sub: Sub, words: &[&str]) -> Result<Words, Stop> {
    let mut w = Words {
        sub,
        app: String::new(),
        json: false,
        schedule: String::new(),
        path: String::new(),
        method: String::new(),
        missed: String::new(),
        timeout: String::new(),
        id: String::new(),
        limit: String::new(),
    };
    let mut rest = words;
    while let Some(word) = rest.first().copied() {
        if let Some((flag, v)) = eq_flag(word) {
            *value_of(&mut w, flag) = v.to_string();
            rest = &rest[1..];
            continue;
        }
        match word {
            "--json" => w.json = true,
            "--path" | "--method" | "--missed" | "--timeout" | "--limit" => {
                let Some(v) = rest.get(1) else {
                    return Err(Stop::need_value(word));
                };
                *value_of(&mut w, word) = v.to_string();
                rest = &rest[2..];
                continue;
            }
            _ if word.starts_with('-') => return Err(bad(&format!("unknown flag {word}"))),
            _ if w.app.is_empty() => w.app = word.to_string(),
            _ if sub == Sub::Add && w.schedule.is_empty() => w.schedule = word.to_string(),
            _ if sub != Sub::Add && w.id.is_empty() => w.id = word.to_string(),
            _ => return Err(bad(&format!("unexpected '{word}'"))),
        }
        rest = &rest[1..];
    }
    let cli = cli_name!();
    if w.app.is_empty() {
        return Err(bad(&format!(
            "name the App: {cli} app cron {} <app-id>",
            sub.name()
        )));
    }
    match sub {
        Sub::Add if w.schedule.is_empty() || w.path.is_empty() => Err(bad(concat!(
            cli_name!(),
            " app cron add <app-id> \"<min hour day month weekday>\" --path /api/cron/x"
        ))),
        Sub::Rm | Sub::RunNow if w.id.is_empty() => Err(bad(&format!(
            "{cli} app cron {} <app-id> <cron-id> ({cli} app cron list <app-id>)",
            sub.name()
        ))),
        _ => Ok(w),
    }
}

/// `--path=…` and the other value flags with `=`: the flag and its value.
fn eq_flag(word: &str) -> Option<(&'static str, &str)> {
    ["--path", "--method", "--missed", "--timeout", "--limit"]
        .into_iter()
        .find_map(|flag| {
            word.strip_prefix(flag)
                .and_then(|r| r.strip_prefix('='))
                .map(|v| (flag, v))
        })
}

fn value_of<'a>(w: &'a mut Words, flag: &str) -> &'a mut String {
    match flag {
        "--path" => &mut w.path,
        "--method" => &mut w.method,
        "--missed" => &mut w.missed,
        "--timeout" => &mut w.timeout,
        _ => &mut w.limit,
    }
}

/// Runs it: what it printed, or the exit it ended with.
pub fn run(ctx: &mut Ctx, ask: &Ask) -> Answer {
    let w = match ask {
        Ask::Page => {
            return Ok(crate::families::Shown::out(
                crate::text::help(PAGE).unwrap_or_default(),
            ))
        }
        Ask::Run(w) => w,
    };
    let s = match w.sub {
        Sub::Add => {
            let body = Cj::new()
                .s("app", &w.app)
                .s("schedule", &w.schedule)
                .s("path", &w.path)
                .s("method", &w.method)
                .s("missed", &w.missed)
                .s("timeout", &w.timeout)
                .body();
            ctx.send(true, "/cli/app/cron/add", &body, false)?
        }
        Sub::Rm => {
            let body = Cj::new().s("app", &w.app).s("id", &w.id).body();
            ctx.send(true, "/cli/app/cron/rm", &body, false)?
        }
        Sub::RunNow => {
            let body = Cj::new().s("app", &w.app).s("id", &w.id).body();
            ctx.post_max("/cli/app/cron/run-now", &body, 3700)?
        }
        Sub::List => {
            let q = format!("app={}", quote(&w.app));
            ctx.send(false, "/cli/app/cron", &q, false)?
        }
        Sub::Logs => {
            let mut q = format!("app={}", quote(&w.app));
            if !w.id.is_empty() {
                q.push_str(&format!("&id={}", quote(&w.id)));
            }
            if !w.limit.is_empty() {
                q.push_str(&format!("&limit={}", quote(&w.limit)));
            }
            ctx.send(false, "/cli/app/cron/logs", &q, false)?
        }
    };
    if !s.ok() {
        return Err(super::walls::db_fail(ctx, &s));
    }
    if w.json {
        // `sys.exit(0 if json.load(sys.stdin).get("ok", True) else 1)`.
        return Ok(super::db_set::json_exit(&s.body, |v| {
            Ok(py::truthy(&py::dget_or(v, "ok", Value::Bool(true), 1)?))
        }));
    }
    let mut o = Out::default();
    let r = lines(w.sub, &s.body, &mut o);
    Ok(o.done(r))
}

fn empty_dict() -> Value {
    Value::Object(Vec::new())
}

/// A raise inside `line(c)`, called from `from` of the module.
fn in_line(from: u32, e: Raise) -> Raise {
    let mut frames = vec![(from, "<module>")];
    frames.extend(e.frames.into_iter().map(|(l, _)| (l, "line")));
    Raise {
        frames,
        exception: e.exception,
    }
}

/// `"%s" % x if cond else ""` for `prefix`/`suffix` around `v[key]`.
fn when(v: &Value, key: &str, line: u32, fmt: impl Fn(String) -> String) -> Result<String, Raise> {
    if py::truthy(&py::dget(v, key, line)?) {
        Ok(fmt(py::s(&py::idx(v, key, line)?)))
    } else {
        Ok(String::new())
    }
}

/// The Python's `line(c)`: one cron's line, and its failure streak.
fn cron_line(c: &Value, o: &mut Out) -> Result<(), Raise> {
    let last = py::or(py::dget(c, "last", 6)?, empty_dict());
    let mut tail = String::new();
    if py::truthy(&last) {
        let at = py::dget(&last, "at", 9)?;
        let status = py::dget(&last, "status", 9)?;
        let http = when(&last, "http", 9, |h| format!(" (HTTP {h})"))?;
        tail = format!("  last {} {}{http}", py::s(&at), py::s(&status));
    }
    let id = py::dget(c, "id", 10)?;
    let schedule = py::dget(c, "schedule", 10)?;
    let method = py::dget(c, "method", 10)?;
    let path = py::dget(c, "path", 10)?;
    let next = py::or(py::dget(c, "next", 10)?, py::text("-"));
    let running = if py::truthy(&py::dget(c, "running", 11)?) {
        "  RUNNING"
    } else {
        ""
    };
    o.line(&format!(
        "{}  {} {} {}  next {}{running}{tail}",
        py::s(&id),
        py::left(&schedule, 13),
        py::left(&method, 4),
        py::s(&path),
        py::s(&next)
    ));
    if py::truthy(&py::dget(c, "failuresInARow", 12)?) {
        o.line(&format!(
            "    {} failures in a row",
            py::s(&py::idx(c, "failuresInARow", 13)?)
        ));
    }
    Ok(())
}

/// The shell's printer for `sub` (`K2_CRON_SUB`).
pub fn lines(sub: Sub, body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 3)?;
    let cli = cli_name!();
    match sub {
        Sub::Add => {
            cron_line(&v, o).map_err(|e| in_line(15, e))?;
            let s = py::or(py::dget(&v, "secret", 16)?, empty_dict());
            let rehost = py::or(py::dget(&s, "rehost", 17)?, empty_dict());
            let rh = py::dget(&rehost, "result", 17)?;
            if py::truthy(&py::dget(&s, "made", 18)?) {
                let default = format!("; re-host: {}", py::s(&rh));
                let said = match &rh {
                    Value::Array(_) | Value::Object(_) => {
                        return Err(Raise::at(
                            19,
                            format!(
                                "TypeError: unhashable type: '{}'",
                                crate::out::py::type_name(&rh)
                            ),
                        ))
                    }
                    r if *r == py::text("done") => "; the App was re-hosted to get it".to_string(),
                    r if *r == py::text("not_running") => "; it gets it when it starts".to_string(),
                    _ => default,
                };
                o.line(&format!(
                    "CRON_SECRET made and granted to the App (not shown){said}"
                ));
            } else {
                o.line("CRON_SECRET: the one the App already gets");
            }
            o.line("each call sends Authorization: Bearer $CRON_SECRET; the App checks it");
        }
        Sub::List => {
            let cs = py::or(py::dget(&v, "crons", 24)?, py::empty_list());
            if !py::truthy(&cs) {
                let app = py::s(&py::dget(&v, "app", 26)?);
                o.line(&format!(
                    "no crons on {app} ({cli} app cron add {app} \"*/15 * * * *\" --path /api/cron/x)"
                ));
            }
            for c in py::iter(&cs, 27)? {
                cron_line(&c, o).map_err(|e| in_line(28, e))?;
            }
        }
        Sub::Rm => {
            let removed = py::dget(&v, "removed", 30)?;
            let app = py::dget(&v, "app", 30)?;
            let note = py::dget(&v, "note", 30)?;
            o.line(&format!(
                "removed {} from {} ({})",
                py::s(&removed),
                py::s(&app),
                py::s(&note)
            ));
        }
        Sub::RunNow => {
            let app = py::dget(&v, "app", 32)?;
            let id = py::dget(&v, "id", 32)?;
            let status = py::dget(&v, "status", 32)?;
            let http = when(&v, "http", 32, |h| format!(" (HTTP {h})"))?;
            let detail = when(&v, "detail", 32, |d| format!("  {d}"))?;
            o.line(&format!(
                "{} {}: {}{http}{detail}",
                py::s(&app),
                py::s(&id),
                py::s(&status)
            ));
            if !py::truthy(&py::dget(&v, "ok", 33)?) {
                return Ok(Exit::Error);
            }
        }
        Sub::Logs => {
            let logs = py::or(py::dget(&v, "logs", 36)?, py::empty_list());
            for e in py::iter(&logs, 36)? {
                let id = py::dget(&e, "id", 37)?;
                let path = py::dget(&e, "path", 37)?;
                o.line(&format!("{} {}", py::s(&id), py::s(&path)));
                let runs = py::or(py::dget(&e, "runs", 38)?, py::empty_list());
                for r in py::iter(&runs, 38)? {
                    let at = py::dget(&r, "at", 39)?;
                    let status = py::dget(&r, "status", 39)?;
                    let trigger = py::dget(&r, "trigger", 39)?;
                    let http = when(&r, "http", 39, |h| format!("HTTP {h} "))?;
                    let ms = if py::dget(&r, "ms", 40)? != Value::Null {
                        format!("{} ms ", py::s(&py::idx(&r, "ms", 40)?))
                    } else {
                        String::new()
                    };
                    let detail = py::or(py::dget(&r, "detail", 40)?, py::text(""));
                    o.line(&format!(
                        "  {}  {} {} {http}{ms}{}",
                        py::s(&at),
                        py::left(&status, 15),
                        py::left(&trigger, 9),
                        py::s(&detail)
                    ));
                }
            }
        }
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_read_as_the_shell_reads_them() {
        let Some(Ok(Ask::Run(w))) = parse(&[
            "add",
            "",
            "acme",
            "* * * * *",
            "--path=/api/x",
            "--timeout",
            "",
            "--json",
        ]) else {
            panic!("add")
        };
        assert_eq!(
            (w.app.as_str(), w.schedule.as_str(), w.path.as_str()),
            ("acme", "* * * * *", "/api/x")
        );
        assert!(w.json && w.timeout.is_empty());
        assert_eq!(parse(&[]), Some(Ok(Ask::Page)));
        assert_eq!(parse(&["add", "a", "-h"]), None);
        let Some(Err(stop)) = parse(&["rm", "a", "--limit"]) else {
            panic!("need value")
        };
        assert_eq!(stop.exit, Exit::Usage);
        assert_eq!(stop.line, "Error: --limit takes a value");
        let Some(Err(stop)) = parse(&["remove", "a"]) else {
            panic!("no id")
        };
        assert_eq!(stop.exit, Exit::Error);
        assert!(
            stop.line.contains("app cron rm <app-id> <cron-id>"),
            "{}",
            stop.line
        );
        let Some(Err(stop)) = parse(&["ls", "a", "b", "c"]) else {
            panic!("unexpected")
        };
        assert!(stop.line.contains("unexpected 'c'"), "{}", stop.line);
    }

    #[test]
    fn a_list_prints_as_the_shell_does() {
        let mut o = Out::default();
        let r = lines(
            Sub::List,
            br#"{"app":"shop","crons":[{"id":"c1","schedule":"*/5 * * * *","method":"GET","path":"/x","next":null,"running":true,"last":{"at":"t","status":"failed","http":500},"failuresInARow":3}]}"#,
            &mut o,
        );
        assert_eq!(r.unwrap(), Exit::Ok);
        assert_eq!(
            o.stdout,
            "c1  */5 * * * *   GET  /x  next -  RUNNING  last t failed (HTTP 500)\n    3 failures in a row\n"
        );
        let e = lines(Sub::List, br#"{"crons":[1]}"#, &mut Out::default()).unwrap_err();
        assert_eq!(e.frames, vec![(28, "<module>"), (6, "line")]);
    }
}
