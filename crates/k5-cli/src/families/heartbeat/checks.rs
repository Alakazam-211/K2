//! Wake-when heartbeats (prd-heartbeat-when-v1): `heartbeat add|edit` with
//! a check's flags and `heartbeat signal check`, as the shell's
//! `cli/src/heartbeat-when.sh` answers them (`_hbw_wants`, `_hbw_write`,
//! `cmd_heartbeat_check`, `_hbw_send` and its `_HBW_TEXT_PY` reader). The
//! daemon writes every line they print (`text`); these only send.

use super::py::{dget_v, is, loads, Py, R};
use super::Form;
use crate::exit::Exit;
use crate::families::Shown;
use crate::out::json::Value;
use crate::out::py;
use crate::transport::encode::quote;
use k2_client::cli_name;

pub const CHECK: &str = "/cli/heartbeat/check";

const NO_CLOCK: &str =
    "Error: A wake-when heartbeat has no clock: it wakes when its check finds something. Drop --daily, or make two heartbeats.";

/// `_hbw_wants`: the words name a check (`edit` also by a check's flags).
pub fn wants(edit: bool, args: &[&str]) -> bool {
    args.iter().any(|a| match *a {
        "--when" | "--when-file" => true,
        "--check-every" | "--check-cron" | "--cooldown" | "--fail-after" | "--cwd" | "--timeout" => edit,
        _ => false,
    })
}

/// `_hbw_param`.
fn param(flag: &str) -> &'static str {
    match flag {
        "--check-every" => "checkEvery",
        "--check-cron" => "checkCron",
        "--cooldown" => "cooldown",
        "--timeout" => "timeout",
        "--fail-after" => "failAfter",
        _ => "cwd",
    }
}

fn stop(line: impl Into<String>, exit: Exit) -> Option<Form> {
    Some(Form::Stop(vec![line.into()], exit))
}

/// `_hbw_write add|edit`. `None`: a form the shell answers (a value flag
/// as the last word, an instructions file the binary can't read).
pub fn write(edit: bool, args: &[&str]) -> Option<Form> {
    let (mut name, mut when, mut when_file) = (String::new(), None::<String>, None::<String>);
    let (mut instructions, mut file, mut have_instructions) = (String::new(), String::new(), false);
    let (mut tz, mut json) = (None::<String>, false);
    let mut wp: Vec<String> = Vec::new();
    let mut i = 0;
    if args.first().is_some_and(|a| !a.starts_with("--")) {
        name = args[0].to_string();
        i = 1;
    }
    while i < args.len() {
        let a = args[i];
        let v = args.get(i + 1).copied();
        match a {
            "--name" => name = v?.to_string(),
            "--when" => when = Some(v?.to_string()),
            "--when-file" => when_file = Some(v?.to_string()),
            "--check-every" | "--check-cron" | "--cooldown" | "--timeout" | "--fail-after" | "--cwd" => {
                wp.push(format!("{}={}", param(a), quote(v?)));
            }
            "--instructions" => {
                instructions = v?.to_string();
                have_instructions = true;
            }
            "--instructions-file" => {
                file = v?.to_string();
                have_instructions = true;
            }
            "--tz" => match v {
                Some(z) => tz = Some(z.to_string()),
                None => return stop("Error: --tz needs a zone (for example America/New_York), or server", Exit::Usage),
            },
            "--json" => {
                json = true;
                i += 1;
                continue;
            }
            "--daily" | "--weekly" | "--monthly" | "--yearly" | "--hourly" | "--time" | "--days" | "--months" | "--start" | "--end"
            | "--every" | "--unit" => return stop(NO_CLOCK, Exit::Usage),
            other => {
                return stop(
                    format!("Error: unknown flag for a wake-when heartbeat: {other} (see '{} help heartbeat')", cli_name!()),
                    Exit::Usage,
                )
            }
        }
        i += 2;
    }
    if name.is_empty() {
        let line = if edit {
            format!("Usage: {} heartbeat edit <name> [--when '<command>'|--when-file <script>] [--check-every 15m|--check-cron '<cron>'] [--cooldown 10m] [--timeout 1m] [--fail-after 3] [--cwd <dir>] [--instructions \"...\"]", cli_name!())
        } else {
            format!("Usage: {} heartbeat add <name> --when '<command>'|--when-file <script> [--check-every 15m|--check-cron '<cron>'] [--cooldown 10m] [--timeout 1m] [--fail-after 3] [--cwd <dir>] [--instructions \"...\"|--instructions-file <path>]", cli_name!())
        };
        return stop(line, Exit::Error);
    }
    if when.is_some() && when_file.is_some() {
        return stop("Error: give --when '<command>' or --when-file <script>, not both", Exit::Usage);
    }
    if !file.is_empty() {
        match super::read_instructions(&file)? {
            Ok(t) => instructions = t,
            Err(stop) => return Some(stop),
        }
    }
    let mut params = format!("name={}", quote(&name));
    if let Some(w) = &when {
        params.push_str(&format!("&when={}", quote(w)));
    }
    if let Some(f) = &when_file {
        params.push_str(&format!("&whenFile={}", quote(f)));
    }
    for p in &wp {
        params.push('&');
        params.push_str(p);
    }
    if have_instructions {
        if edit && super::blank(&instructions) {
            return stop("Error: instructions cannot be blank", Exit::Error);
        }
        if !instructions.is_empty() {
            params.push_str(&format!("&instructions={}", quote(&instructions)));
        }
    }
    if let Some(z) = &tz {
        params.push_str(&format!("&tz={}", quote(z)));
    }
    Some(Form::When { endpoint: if edit { super::EDIT } else { super::ADD }, params, json })
}

/// `cmd_heartbeat_check`.
pub fn check(args: &[&str]) -> Option<Form> {
    let (mut name, mut dry, mut json) = (String::new(), false, false);
    for a in args {
        match *a {
            "--dry-run" => dry = true,
            "--json" => json = true,
            f if f.starts_with('-') => return stop(format!("Error: unknown flag for heartbeat signal check: {f}"), Exit::Usage),
            n => {
                if name.is_empty() {
                    name = n.to_string();
                }
            }
        }
    }
    if name.is_empty() {
        return stop(format!("Usage: {} heartbeat signal check <name> [--dry-run] [--json]", cli_name!()), Exit::Error);
    }
    let mut params = format!("name={}", quote(&name));
    if dry {
        params.push_str("&dryRun=1");
    }
    Some(Form::When { endpoint: CHECK, params, json })
}

/// `_HBW_TEXT_PY`: the reply's `text` lines; exit 1 when the check failed.
pub fn text(raw: &str) -> Shown {
    let mut p = Py::default();
    let r = (|| -> R<Exit> {
        let d = loads(raw)?;
        if !matches!(d, Value::Object(_)) {
            p.err("Error: unexpected reply from the daemon");
            return Ok(Exit::Error);
        }
        let Value::Array(lines) = dget_v(&d, "text")? else {
            p.err("Error: this daemon is older than wake-when heartbeats (--when). Update the host.");
            return Ok(Exit::Error);
        };
        for l in &lines {
            p.out(py::str_of(l));
        }
        Ok(if is(&dget_v(&d, "result")?, "failed") { Exit::Error } else { Exit::Ok })
    })();
    p.caught(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_route_as_the_shell_routes_them() {
        assert!(wants(false, &["n", "--when", "true"]));
        assert!(wants(false, &["--name", "n", "--when-file", "x.sh"]));
        assert!(!wants(false, &["--name", "n", "--cooldown", "5m"]), "add: only --when names a check");
        assert!(wants(true, &["n", "--cooldown", "5m"]), "edit: a check's flag does");
        let Some(Form::When { endpoint, params, json }) = write(false, &["n", "--when", "grep -m5 ERROR log", "--check-every", "5m", "--json"]) else {
            panic!("a wake-when add")
        };
        assert_eq!((endpoint, json), (super::super::ADD, true));
        assert_eq!(params, "name=n&when=grep%20-m5%20ERROR%20log&checkEvery=5m");
        assert!(matches!(write(false, &["n", "--when", "x", "--daily"]), Some(Form::Stop(ref l, Exit::Usage)) if l[0] == NO_CLOCK));
        assert!(matches!(write(false, &["n", "--when", "x", "--when-file", "y"]), Some(Form::Stop(_, Exit::Usage))));
        assert!(write(false, &["n", "--when"]).is_none(), "a value flag as the last word is the shell's");
        let Some(Form::When { endpoint, params, .. }) = check(&["n", "--dry-run"]) else { panic!("check") };
        assert_eq!((endpoint, params.as_str()), (CHECK, "name=n&dryRun=1"));
    }

    #[test]
    fn the_reader_prints_the_daemons_lines() {
        let s = text(r#"{"text":["Check n: found something (exit 0, 3 bytes, 0.1s)","  hey"],"result":"found"}"#);
        assert_eq!((s.stdout.as_str(), s.exit), ("Check n: found something (exit 0, 3 bytes, 0.1s)\n  hey\n", Exit::Ok));
        assert_eq!(text(r#"{"text":["x"],"result":"failed"}"#).exit, Exit::Error);
        let old = text(r#"{"success":true}"#);
        assert!(old.stderr.contains("older than wake-when"), "{}", old.stderr);
    }
}
