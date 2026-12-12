//! `k5 msg log [--with …] [--since …] [--dir in|out] [--limit N]
//! [--workspace …] [--json]` and `k5 msg show <m_…> [--workspace …]
//! [--json]`: this workspace's own messages, as the shell's `cmd_msg_log`
//! and `cmd_msg_show` (`cli/src/msg-log.sh`) ask and `_msg_log_read`
//! prints them.
//!
//! The words, as the shell's loops read them, each refusal exit 2 with
//! nothing sent (after the gates, as `who`). Then `cli_request
//! /cli/msg/log` (or `/cli/msg/show`) over TCP on the left of a pipe into
//! the reader ([`reader`]), the query's words in the shell's order. A
//! `-h`/`--help` anywhere is the shell's (its usage pages live there
//! only).

use super::super::{get, pipefail, raised, request_piped_tcp, Raise, Shown};
use super::py::{self, dumps_indent, Printed};
use crate::exit::Exit;
use crate::out;
use crate::out::json::{Text, Value};
use crate::out::py::str_of;
use crate::prelude::Closing;
use crate::transport::encode::quote;
use k2_client::cli_name;
use std::ffi::OsString;
use std::path::Path;

/// The routes.
pub const LOG_ENDPOINT: &str = "/cli/msg/log";
pub const SHOW_ENDPOINT: &str = "/cli/msg/show";

/// Which verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Log,
    Show,
}

/// What the words ask for: the query's words, in the shell's order, and
/// `--json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub query: Vec<String>,
    pub json: bool,
}

const SHOW_USAGE: &str = concat!("Usage: ", cli_name!(), " msg show <m_…> [--json]");

/// `cmd_msg_log`'s loop: the ask, or the line it stops with (exit 2).
pub fn parse_log(words: &[&str]) -> Result<Ask, String> {
    let (mut with, mut since, mut dir, mut limit, mut ws) = (None, None, None, None, None);
    let mut json = false;
    let mut i = 0;
    while i < words.len() {
        match words[i] {
            "--json" => json = true,
            flag @ ("--with" | "--since" | "--dir" | "--limit" | "--workspace") => {
                let Some(v) = words.get(i + 1) else {
                    return Err(format!(
                        concat!(cli_name!(), " msg log: {} needs a value (", cli_name!(), " msg log --help)"),
                        flag
                    ));
                };
                let slot = match flag {
                    "--with" => &mut with,
                    "--since" => &mut since,
                    "--dir" => &mut dir,
                    "--limit" => &mut limit,
                    _ => &mut ws,
                };
                *slot = Some(v.to_string());
                i += 1;
            }
            w => {
                return Err(format!(
                    concat!(cli_name!(), " msg log: unknown word '{}' (", cli_name!(), " msg log --help)"),
                    w
                ))
            }
        }
        i += 1;
    }
    let mut query = Vec::new();
    for (key, v) in [("workspace", ws), ("with", with), ("since", since), ("dir", dir), ("limit", limit)] {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            query.push(format!("{key}={}", quote(&v)));
        }
    }
    Ok(Ask { query, json })
}

/// `cmd_msg_show`'s loop: the ask, or the line it stops with (exit 2).
pub fn parse_show(words: &[&str]) -> Result<Ask, String> {
    let (mut id, mut ws, mut json) = (String::new(), String::new(), false);
    let mut i = 0;
    while i < words.len() {
        match words[i] {
            "--json" => json = true,
            "--workspace" => {
                let Some(v) = words.get(i + 1) else {
                    return Err(concat!(
                        cli_name!(),
                        " msg show: --workspace needs a value (",
                        cli_name!(),
                        " msg show --help)"
                    )
                    .to_string());
                };
                ws = v.to_string();
                i += 1;
            }
            w if w.starts_with('-') => return Err(format!("{SHOW_USAGE}  (unknown flag {w})")),
            w => {
                if !id.is_empty() {
                    return Err(format!("{SHOW_USAGE}  (one id only)"));
                }
                id = w.to_string();
            }
        }
        i += 1;
    }
    if id.is_empty() {
        return Err(format!(
            concat!("{}  (the id in [from … · m_…], or from ", cli_name!(), " msg log)"),
            SHOW_USAGE
        ));
    }
    let mut query = vec![format!("id={}", quote(&id))];
    if !ws.is_empty() {
        query.push(format!("workspace={}", quote(&ws)));
    }
    Ok(Ask { query, json })
}

/// `k5 msg log …` / `k5 msg show …`. `None`: the shell's.
pub fn run(mode: Mode, args: &[OsString], words: &[&str], hook_sock: Option<&Path>) -> Option<Exit> {
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return None;
    }
    let parsed = match mode {
        Mode::Log => parse_log(words),
        Mode::Show => parse_show(words),
    };
    let mut client = match super::client(args, hook_sock)? {
        Ok(c) => c,
        Err(exit) => return Some(exit),
    };
    let ask = match parsed {
        Ok(a) => a,
        Err(line) => {
            out::stderr_line(&line);
            return Some(Exit::Usage);
        }
    };
    let endpoint = match mode {
        Mode::Log => LOG_ENDPOINT,
        Mode::Show => SHOW_ENDPOINT,
    };
    let mut closing = Closing::default();
    let query: Vec<&str> = ask.query.iter().map(String::as_str).collect();
    let piped = request_piped_tcp(&mut client, &mut closing, endpoint, &query);
    let shown = reader(&piped.body, mode, ask.json);
    let printed = shown.print();
    let exit = if printed == shown.exit {
        pipefail(piped.exit, shown.exit)
    } else {
        printed
    };
    closing.flush(&mut client, exit);
    Some(exit)
}

/// `_msg_log_read <mode> <json>` on what the call printed.
pub fn reader(raw: &[u8], mode: Mode, json: bool) -> Shown {
    let mut p = Printed::default();
    let Some(d) = py::loads(raw) else {
        return Shown::err(py::daemon_answered(raw) + "\n", Exit::Error);
    };
    match lines(&d, raw, mode, json, &mut p) {
        Ok(code) => Shown {
            stdout: p.stdout,
            stderr: p.stderr,
            exit: Exit::from_curl(code),
        },
        Err(r) => raised(p.stdout, p.stderr, &r),
    }
}

/// `"" if v is None else str(v)`, and its length in code points.
fn text_of(v: Option<&Value>) -> (String, usize) {
    match v {
        None | Some(Value::Null) => (String::new(), 0),
        Some(Value::Str(t)) => (str_of(&Value::Str(t.clone())), t.code_points().len()),
        Some(other) => {
            let s = str_of(other);
            let n = s.chars().count();
            (s, n)
        }
    }
}

/// A held message and the agent pane's states as plain words, as the
/// shell's `WORDS`; any other state as it is. The pair is the text and
/// its width in characters, as [`text_of`] gives it.
fn state_words((s, n): (String, usize)) -> (String, usize) {
    let words = match s.as_str() {
        "held_in_pane" => "held in the agent's pane",
        "waiting_in_turn" => "waiting for the agent's turn",
        "accepted" => "accepted by the agent",
        "refused" => "refused by the agent",
        "held_at_prompt" => "waiting for a permission prompt to be answered",
        _ => return (s, n),
    };
    (words.to_string(), words.chars().count())
}

/// `"%-<width>s" % s`.
fn pad((s, n): (String, usize), width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(n)))
}

fn lines(d: &Value, raw: &[u8], mode: Mode, json: bool, p: &mut Printed) -> Result<i32, Raise> {
    let exits = [("not_found", 4), ("usage", 2), ("forbidden", 3)];
    if let Some(code) = py::error_branch(d, p, &exits, false)? {
        return Ok(code);
    }
    let Value::Object(pairs) = d else {
        p.err(&py::daemon_answered(raw));
        return Ok(1);
    };
    if json {
        p.line(&dumps_indent(d));
        return Ok(0);
    }
    if mode == Mode::Show {
        if let Some(Value::Array(view)) = get(pairs, "view") {
            for r in view {
                if let Value::Array(kv) = r {
                    if kv.len() == 2 {
                        let label = pad(text_of(Some(&kv[0])), 9);
                        p.line(&format!("{label} {}", text_of(Some(&kv[1])).0));
                    }
                }
            }
        }
        if let Some(t @ Value::Str(_)) = get(pairs, "text") {
            p.line("");
            p.line(&str_of(t));
        }
        return Ok(0);
    }
    let rows: Vec<&Vec<(Text, Value)>> = match get(pairs, "items") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|m| match m {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for m in &rows {
        let f = |k: &str| text_of(get(m, k));
        let line = format!(
            "{}  {}  {}  {}  {}",
            f("id").0,
            f("time").0,
            pad(f("dir"), 4),
            pad(state_words(f("state")), 13),
            f("peer").0
        );
        let summary = f("summary").0;
        if summary.is_empty() {
            p.line(&line);
        } else {
            p.line(&format!("{line}  {summary}"));
        }
    }
    if rows.is_empty() {
        p.line("No messages.");
    }
    if matches!(get(pairs, "more"), Some(Value::Bool(true))) {
        p.line("Older ones match too: --limit N (up to 500) or --since <time>.");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_words_as_the_shell_reads_them() {
        let ask = parse_log(&["--json", "--dir", "in", "--with", "ops team", "--since", "2h", "--limit", "5", "--workspace", "ws"]).unwrap();
        assert!(ask.json);
        assert_eq!(ask.query, ["workspace=ws", "with=ops%20team", "since=2h", "dir=in", "limit=5"]);
        assert_eq!(parse_log(&["--with", ""]).unwrap().query, Vec::<String>::new(), "an empty value is not sent");
        let k = |s: &str| s.replace("k2 ", &format!("{} ", cli_name!()));
        assert_eq!(parse_log(&["--since"]), Err(k("k2 msg log: --since needs a value (k2 msg log --help)")));
        assert_eq!(parse_log(&["ops"]), Err(k("k2 msg log: unknown word 'ops' (k2 msg log --help)")));
    }

    #[test]
    fn the_show_words_as_the_shell_reads_them() {
        let k = |s: &str| s.replace("k2 ", &format!("{} ", cli_name!()));
        let ask = parse_show(&["m_1", "--workspace", "w s", "--json"]).unwrap();
        assert_eq!((ask.query, ask.json), (vec!["id=m_1".to_string(), "workspace=w%20s".to_string()], true));
        assert_eq!(parse_show(&[]), Err(k("Usage: k2 msg show <m_…> [--json]  (the id in [from … · m_…], or from k2 msg log)")));
        assert_eq!(parse_show(&["a", "b"]), Err(k("Usage: k2 msg show <m_…> [--json]  (one id only)")));
        assert_eq!(parse_show(&["a", "-x"]), Err(k("Usage: k2 msg show <m_…> [--json]  (unknown flag -x)")));
        assert_eq!(parse_show(&["--workspace"]), Err(k("k2 msg show: --workspace needs a value (k2 msg show --help)")));
    }

    /// The agent pane's hold states (written from 0.47.6) print as plain
    /// words, as the shell prints them; an unknown state prints as it is.
    #[test]
    fn the_reader_prints_the_agent_panes_hold_states_as_words() {
        let log = br#"{"items":[{"id":"m_1","time":"t","dir":"out","state":"held_in_pane","peer":"ops"},{"id":"m_2","time":"t","dir":"out","state":"waiting_in_turn","peer":"ops"},{"id":"m_3","time":"t","dir":"in","state":"accepted","peer":"qa"},{"id":"m_4","time":"t","dir":"in","state":"refused","peer":"qa"},{"id":"m_5","time":"t","dir":"in","state":"later","peer":"qa"}]}"#;
        assert_eq!(
            reader(log, Mode::Log, false).stdout,
            "m_1  t  out   held in the agent's pane  ops\n\
             m_2  t  out   waiting for the agent's turn  ops\n\
             m_3  t  in    accepted by the agent  qa\n\
             m_4  t  in    refused by the agent  qa\n\
             m_5  t  in    later          qa\n"
        );
    }

    #[test]
    fn the_reader_prints_rows_and_views() {
        let log = br#"{"items":[{"id":"m_1","time":"2026-12-11 16:06:13Z","dir":"out","state":"typed_in_busy","peer":"ops","summary":"Need a review"},{"id":"m_2","time":"t","dir":"in","state":"failed","peer":"qa","summary":""},3],"more":true}"#;
        let s = reader(log, Mode::Log, false);
        assert_eq!(
            s.stdout,
            "m_1  2026-12-11 16:06:13Z  out   typed_in_busy  ops  Need a review\n\
             m_2  t  in    failed         qa\n\
             Older ones match too: --limit N (up to 500) or --since <time>.\n"
        );
        assert_eq!(reader(br#"{"items":[]}"#, Mode::Log, false).stdout, "No messages.\n");
        let show = br#"{"view":[["id","m_1"],["state","typed_in: idle"],["x"]],"text":"hello\nthere"}"#;
        assert_eq!(reader(show, Mode::Show, false).stdout, "id        m_1\nstate     typed_in: idle\n\nhello\nthere\n");
        let e = reader(br#"{"ok":false,"error":{"code":"not_found","hint":"no message"}}"#, Mode::Show, false);
        assert_eq!((e.stderr.as_str(), e.exit), ("Error: not_found: no message\n", Exit::from_curl(4)));
        let e = reader(b"[1]", Mode::Log, false);
        assert_eq!((e.stderr.as_str(), e.exit), ("Error: daemon answered: [1]\n", Exit::Error));
    }
}
