//! `k5 compliance <verb>`: the SOC 2 readiness report card, as the shell
//! CLI's `cmd_compliance` answers it (`cli/src/compliance.sh`), byte for
//! byte: the same requests, stdout, stderr and exit code.
//!
//! - `report [--area A] [--gaps] [--json]`: `GET /cli/compliance/card`,
//!   the filters in the query (`area=`, `status=gap`).
//! - `check <id> [--json]`, `evidence <id> [--raw] [--json]`:
//!   `GET /cli/compliance/check?id=` and `/evidence?id=[&raw=1]`; a 404 is
//!   exit 4 (`_compute_call_nf 4`).
//! - `run [<id>] [--json]`: `POST /cli/compliance/run {check?}`, no
//!   `persist`: while collection is off the daemon runs on demand and
//!   saves nothing, and the reader says so. 200 and 202 are answers.
//! - `runs [--limit N] [--json]`: `GET /cli/compliance/runs[?limit=]`.
//! - `settings [--enable|--disable] [--retention-days N] [--os-patch-days
//!   N] [--json]`: `POST /cli/compliance/settings` with only the fields
//!   given ([`Given`], as `_compute_json`).
//! - `purge (--evidence <id>… | --collector <id>) --reason-code <code>
//!   [--note <text>]`: `POST /cli/compliance/purge` over TCP (202), the
//!   server's confirm text, the vault confirm for `compliance-purge`
//!   bound to the purge id ([`confirm::confirm_token`]), then the confirm
//!   call with only `purgeId` and `confirmToken`, and the record.
//!
//! What runs, in the shell's order:
//!
//! 1. The settings and the gates (`prelude.sh`). The help (`compliance`
//!    alone, `help`, or `-h`/`--help` before a bare `--`) skips the
//!    connection gate; `-h`/`--help` passes the virtual desktop's guard
//!    too ([`prelude::gate`]).
//! 2. The tool: `compliance` is an `id` tool for every line but its bare
//!    line and help word ([`crate::tools::tool_id`]): in a session a
//!    stale passport and no passport at all are refused first
//!    ([`prelude::id_tool`]), and the passport is the credential.
//! 3. The words ([`parse`]): each stop is the verb's usage line, exit 2.
//! 4. The requests, as `_compute_send`/`_compute_split` make them
//!    ([`Ctx::send`]); a status the verb doesn't take is `_compute_fail`'s
//!    line and exit (no App refusal registry: `_K2_REFUSAL_AREA` is empty).
//! 5. `--json`: the answer as it came and a newline. Else the shell's one
//!    reader, `$_CMP_PY`, in the verb's mode ([`render`]). It reads every
//!    field defensively, so the one failure is an answer that is no JSON
//!    object: one line, exit 1.
//! 6. The EXIT trap's lines.
//!
//! The shell answers these itself ([`run`] returns `None`): a session
//! with `CODEX_*` set (the shared Codex lookup), a word that is not UTF-8,
//! a port curl won't take, and a `python3` the binary can't tell.
//!
//! Where this differs from the shell: an answer that is not UTF-8 is read
//! with U+FFFD for each bad byte (the daemon sends none). The command's
//! and the product's names are the brand's ([`cli_name!`],
//! [`product_name!`]).

use super::app::call::{fail_line_in, Ctx, Given, Split};
use super::{curl_port, ljust, Shown};
use crate::daemon::{self, Settings};
use crate::exit::Exit;
use crate::out::json::{self, Options, Text, Value};
use crate::out::{py, pylib};
use crate::transport::encode::quote;
use crate::{confirm, out, passport, prelude, python};
use k2_client::{cli_name, product_name};
use std::ffi::OsString;
use std::path::Path;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["compliance"];
/// Every form is the family's.
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

/// The tool's name in the shell's tool policy.
pub const TOOL: &str = "compliance";

pub const CARD: &str = "/cli/compliance/card";
pub const CHECK: &str = "/cli/compliance/check";
pub const EVIDENCE: &str = "/cli/compliance/evidence";
pub const RUN: &str = "/cli/compliance/run";
pub const RUNS: &str = "/cli/compliance/runs";
pub const SETTINGS: &str = "/cli/compliance/settings";
pub const PURGE: &str = "/cli/compliance/purge";
/// The vault confirm action a purge takes, bound to its purge id.
pub const PURGE_ACTION: &str = "compliance-purge";
/// `purge --reason-code`'s words.
pub const REASON_CODES: &[&str] = &["secret_value", "typed_password", "customer_data", "other"];

/// The reader's one failure line.
pub const UNREADABLE: &str = "compliance: the server\u{2019}s answer isn\u{2019}t one this command can read";
/// No purge id in the purge's answer.
pub const NO_PURGE: &str = "compliance: the server named no purge to confirm; nothing was removed";

/// `check` or `evidence`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum One {
    Check,
    Evidence,
}

impl One {
    fn word(self) -> &'static str {
        match self {
            One::Check => "check",
            One::Evidence => "evidence",
        }
    }
}

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// The help page: the bare line, `help`, or `-h`/`--help` before a
    /// bare `--`.
    Help,
    Report {
        area: String,
        gaps: bool,
        json: bool,
    },
    One {
        verb: One,
        id: String,
        raw: bool,
        json: bool,
    },
    Run {
        id: String,
        json: bool,
    },
    Runs {
        limit: String,
        json: bool,
    },
    /// `on`: `""` (not given), `"1"` or `"0"`, as `_compute_json`'s `_b`.
    Settings {
        on: String,
        keep: String,
        patch: String,
        json: bool,
    },
    Purge {
        ids: Vec<String>,
        collector: String,
        code: String,
        note: String,
    },
    /// The verb's usage line (`""`: the family's), exit 2.
    Usage(&'static str),
}

/// `_compliance_usage_line <verb>`.
pub fn usage_line(verb: &str) -> String {
    let c = concat!(cli_name!(), " compliance");
    match verb {
        "report" => format!("usage: {c} report [--area <area>] [--gaps] [--json]"),
        "check" => format!("usage: {c} check <id> [--json]"),
        "evidence" => format!("usage: {c} evidence <id> [--raw] [--json]"),
        "run" => format!("usage: {c} run [<id>] [--json]"),
        "runs" => format!("usage: {c} runs [--limit <n>] [--json]"),
        "settings" => format!("usage: {c} settings [--enable|--disable] [--retention-days <n>] [--os-patch-days <n>] [--json]"),
        "purge" => format!("usage: {c} purge (--evidence <id>... | --collector <id>) --reason-code secret_value|typed_password|customer_data|other [--note <text>]"),
        _ => format!("usage: {c} report|check|evidence|run|runs|settings|purge ({c} --help)"),
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The words after `compliance`, as `cmd_compliance` reads them.
pub fn parse(words: &[&str]) -> Ask {
    if crate::dashdash::wants_help(words) {
        return Ask::Help;
    }
    let verb = words.first().copied().unwrap_or("");
    let rest = words.get(1..).unwrap_or_default();
    match verb {
        "" | "help" => Ask::Help,
        "report" => report(rest),
        "check" => one(One::Check, rest),
        "evidence" => one(One::Evidence, rest),
        "run" => run_words(rest),
        "runs" => runs(rest),
        "settings" => settings(rest),
        "purge" => purge(rest),
        _ => Ask::Usage(""),
    }
}

fn report(w: &[&str]) -> Ask {
    let (mut area, mut gaps, mut json) = (String::new(), false, false);
    let mut i = 0;
    while i < w.len() {
        match w[i] {
            "--json" => json = true,
            "--gaps" => gaps = true,
            "--area" => {
                let Some(v) = w.get(i + 1) else {
                    return Ask::Usage("report");
                };
                area = v.to_string();
                i += 1;
            }
            _ => return Ask::Usage("report"),
        }
        i += 1;
    }
    Ask::Report { area, gaps, json }
}

fn one(verb: One, w: &[&str]) -> Ask {
    let (mut id, mut raw, mut json) = (String::new(), false, false);
    for word in w {
        match *word {
            "--json" => json = true,
            "--raw" if verb == One::Evidence => raw = true,
            "--raw" => return Ask::Usage(verb.word()),
            x if x.starts_with('-') => return Ask::Usage(verb.word()),
            x => {
                if !id.is_empty() {
                    return Ask::Usage(verb.word());
                }
                id = x.to_string();
            }
        }
    }
    if id.is_empty() {
        return Ask::Usage(verb.word());
    }
    Ask::One {
        verb,
        id,
        raw,
        json,
    }
}

fn run_words(w: &[&str]) -> Ask {
    let (mut id, mut json) = (String::new(), false);
    for word in w {
        match *word {
            "--json" => json = true,
            x if x.starts_with('-') => return Ask::Usage("run"),
            x => {
                if !id.is_empty() {
                    return Ask::Usage("run");
                }
                id = x.to_string();
            }
        }
    }
    Ask::Run { id, json }
}

fn runs(w: &[&str]) -> Ask {
    let (mut limit, mut json) = (String::new(), false);
    let mut i = 0;
    while i < w.len() {
        match w[i] {
            "--json" => json = true,
            "--limit" => {
                let Some(v) = w.get(i + 1) else {
                    return Ask::Usage("runs");
                };
                limit = v.to_string();
                i += 1;
            }
            _ => return Ask::Usage("runs"),
        }
        i += 1;
    }
    if !limit.is_empty() && !digits(&limit) {
        return Ask::Usage("runs");
    }
    Ask::Runs { limit, json }
}

fn settings(w: &[&str]) -> Ask {
    let (mut on, mut keep, mut patch, mut json) =
        (String::new(), String::new(), String::new(), false);
    let mut i = 0;
    while i < w.len() {
        match w[i] {
            "--json" => json = true,
            "--enable" if on != "0" => on = "1".into(),
            "--disable" if on != "1" => on = "0".into(),
            f @ ("--retention-days" | "--os-patch-days") => {
                let Some(v) = w.get(i + 1).filter(|v| digits(v)) else {
                    return Ask::Usage("settings");
                };
                if f == "--retention-days" {
                    keep = v.to_string();
                } else {
                    patch = v.to_string();
                }
                i += 1;
            }
            _ => return Ask::Usage("settings"),
        }
        i += 1;
    }
    if on.is_empty() && keep.is_empty() && patch.is_empty() {
        return Ask::Usage("settings");
    }
    Ask::Settings {
        on,
        keep,
        patch,
        json,
    }
}

fn purge(w: &[&str]) -> Ask {
    let (mut ids, mut collector, mut code, mut note) =
        (Vec::new(), String::new(), String::new(), String::new());
    let mut i = 0;
    while i < w.len() {
        let slot = match w[i] {
            "--evidence" | "--collector" | "--reason-code" | "--note" => w[i],
            _ => return Ask::Usage("purge"),
        };
        let Some(v) = w.get(i + 1) else {
            return Ask::Usage("purge");
        };
        match slot {
            "--evidence" => ids.push(v.to_string()),
            "--collector" => collector = v.to_string(),
            "--reason-code" => code = v.to_string(),
            _ => note = v.to_string(),
        }
        i += 2;
    }
    if !REASON_CODES.contains(&code.as_str()) || ids.is_empty() == collector.is_empty() {
        return Ask::Usage("purge");
    }
    Ask::Purge {
        ids,
        collector,
        code,
        note,
    }
}

/// `k5 compliance ...`. `None`: the shell's (see the module's notes).
pub fn run(args: &[OsString]) -> Option<Exit> {
    let hook_sock = super::hook_sock();
    if hook_sock.is_some() && prelude::codex_env(std::env::vars_os().map(|(name, _)| name)) {
        return None;
    }
    let words: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let rest = words.get(1..).unwrap_or_default();
    let ask = parse(rest);
    if !python::family_native(python::here()) {
        return None;
    }
    let settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if ask != Ask::Help && prelude::gate(&settings).is_none() {
        // A port curl won't take is the shell's.
        curl_port(settings.port_text.as_deref()?)?;
    }
    Some(run_with(args, rest, ask, hook_sock.as_deref(), settings))
}

fn run_with(
    args: &[OsString],
    rest: &[&str],
    ask: Ask,
    hook_sock: Option<&Path>,
    mut settings: Settings,
) -> Exit {
    // The virtual desktop's guard lets a line with -h or --help by; the
    // connection gate lets every help form by.
    match (&ask, prelude::gate(&settings)) {
        (_, None) => {}
        (Ask::Help, Some(_)) if crate::dashdash::wants_help(rest) => {}
        (Ask::Help, Some(g @ prelude::Gate::VirtualDesktop)) => return g.stop(),
        (Ask::Help, Some(_)) => {}
        (_, Some(g)) => return g.stop(),
    }
    let would_refuse = passport::current(args).would_refuse();
    let sub = rest.first().copied().unwrap_or("");
    if !crate::tools::tool_id("compliance", sub).is_empty() {
        if let Some(stop) = prelude::id_tool(&settings, hook_sock, would_refuse, TOOL) {
            return stop;
        }
    }
    match ask {
        Ask::Help => {
            return Shown::out(crate::text::help("compliance").unwrap_or_default()).print()
        }
        Ask::Usage(verb) => {
            out::stderr_line(&usage_line(verb));
            return Exit::Usage;
        }
        _ => {}
    }
    settings.port = settings.port_text.as_deref().and_then(curl_port);
    let client = match settings.client(would_refuse) {
        Ok(c) => c,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Exit::Error;
        }
    };
    let words: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
    let mut ctx = Ctx::new(client, super::app::call::args_json(&words));
    ctx.app_refusals = false;
    ctx.vault_sock = confirm::sock_path(&settings.home);
    let exit = verb(&mut ctx, ask);
    let Ctx {
        mut client,
        closing,
        ..
    } = ctx;
    closing.flush(&mut client, exit);
    exit
}

/// `_compute_fail "$_CP_STATUS" "$_CP_BODY" <not found>`.
fn fail(ctx: &Ctx, s: &Split, not_found: Exit) -> Exit {
    out::stderr_line(&fail_line_in(&s.status, &s.body, ctx.args_json, false));
    match s.status.as_str() {
        "400" | "413" => Exit::Usage,
        "404" => not_found,
        _ => Exit::Refused,
    }
}

/// `_compute_call_nf <not found> GET <path> <query>`.
fn get(ctx: &mut Ctx, path: &str, q: &str, not_found: Exit) -> Result<Vec<u8>, Exit> {
    let s = ctx.send(false, path, q, false)?;
    if s.ok() {
        Ok(s.body)
    } else {
        Err(fail(ctx, &s, not_found))
    }
}

/// `_compliance_post <path> <json> [tcp]`: 200 and 202 are answers.
fn post(ctx: &mut Ctx, path: &str, body: &str, tcp: bool) -> Result<Vec<u8>, Exit> {
    let s = ctx.send(true, path, body, tcp)?;
    if matches!(s.status.as_str(), "200" | "202") {
        Ok(s.body)
    } else {
        Err(fail(ctx, &s, Exit::Refused))
    }
}

/// `_compliance_show <mode> [json]`.
fn show(body: &[u8], mode: Mode, json: bool) -> Exit {
    if json {
        return Shown::out(format!("{}\n", String::from_utf8_lossy(body))).print();
    }
    render(mode, body).print()
}

fn verb(ctx: &mut Ctx, ask: Ask) -> Exit {
    let r = match ask {
        Ask::Report { area, gaps, json } => {
            let mut q = String::new();
            if !area.is_empty() {
                q = format!("area={}", quote(&area));
            }
            if gaps {
                q = if q.is_empty() {
                    "status=gap".to_string()
                } else {
                    format!("{q}&status=gap")
                };
            }
            let mode = if !area.is_empty() || gaps {
                Mode::Detail
            } else {
                Mode::Summary
            };
            get(ctx, CARD, &q, Exit::Refused).map(|b| show(&b, mode, json))
        }
        Ask::One {
            verb,
            id,
            raw,
            json,
        } => {
            let mut q = format!("id={}", quote(&id));
            if raw {
                q.push_str("&raw=1");
            }
            let (path, mode) = match verb {
                One::Check => (CHECK, Mode::Check),
                One::Evidence => (EVIDENCE, Mode::Evidence),
            };
            get(ctx, path, &q, Exit::NotFound).map(|b| {
                if raw && !json {
                    render(Mode::Raw, &b).print()
                } else {
                    show(&b, mode, json)
                }
            })
        }
        Ask::Run { id, json } => {
            let body = Given::new().put("check", &id).body();
            post(ctx, RUN, &body, false).map(|b| show(&b, Mode::Run, json))
        }
        Ask::Runs { limit, json } => {
            let q = if limit.is_empty() {
                String::new()
            } else {
                format!("limit={limit}")
            };
            get(ctx, RUNS, &q, Exit::Refused).map(|b| show(&b, Mode::Runs, json))
        }
        Ask::Settings {
            on,
            keep,
            patch,
            json,
        } => {
            let body = Given::new()
                .put("enabled_b", &on)
                .put("retentionDays_n", &keep)
                .put("osPatchDays_n", &patch)
                .body();
            let s = match ctx.send(true, SETTINGS, &body, false) {
                Ok(s) => s,
                Err(e) => return e,
            };
            if !s.ok() {
                return fail(ctx, &s, Exit::Refused);
            }
            Ok(show(&s.body, Mode::Settings, json))
        }
        Ask::Purge {
            ids,
            collector,
            code,
            note,
        } => purge_flow(ctx, &ids, &collector, &code, &note),
        Ask::Help | Ask::Usage(_) => Ok(Exit::Ok),
    };
    r.unwrap_or_else(|e| e)
}

/// `_compliance_purge`: the request, the server's text, the confirm in
/// person, then the confirm call with only the purge id and the token.
fn purge_flow(
    ctx: &mut Ctx,
    ids: &[String],
    collector: &str,
    code: &str,
    note: &str,
) -> Result<Exit, Exit> {
    let scope = if ids.is_empty() {
        String::new()
    } else {
        let list = Value::Array(ids.iter().map(|i| Value::Str(Text::from(i.as_str()))).collect());
        json::to_string(&list, &Options::default()).unwrap_or_default()
    };
    let body = Given::new()
        .put("evidenceIds_j", &scope)
        .put("collector", collector)
        .put("reasonCode", code)
        .put("note", note)
        .body();
    let asked = post(ctx, PURGE, &body, true)?;
    let exit = render(Mode::PurgeAsked, &asked).print();
    if exit != Exit::Ok {
        return Err(exit);
    }
    let pid = purge_id(&asked);
    if pid.is_empty() {
        out::stderr_line(NO_PURGE);
        return Err(Exit::Error);
    }
    let Some(tok) = confirm::confirm_token(&mut ctx.confirm(), PURGE_ACTION, &pid, "") else {
        return Err(Exit::Refused);
    };
    let body = Given::new()
        .put("purgeId", &pid)
        .put("confirmToken", &tok)
        .body();
    drop(tok);
    let done = post(ctx, PURGE, &body, true)?;
    Ok(render(Mode::PurgeDone, &done).print())
}

/// `pid="$(… purge-id)"`: the purge id, its trailing newlines gone.
fn purge_id(body: &[u8]) -> String {
    match load(body) {
        Some(v) => s(&get_key(&v, "purgeId")).trim_end_matches('\n').to_string(),
        None => String::new(),
    }
}

// ── the reader ($_CMP_PY) ────────────────────────────────────────────

/// The reader's modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Summary,
    Detail,
    Check,
    Evidence,
    Raw,
    Run,
    Runs,
    Settings,
    PurgeAsked,
    PurgeDone,
}

/// `json.load(sys.stdin)`, and an object; else `None`.
fn load(body: &[u8]) -> Option<Value> {
    match pylib::json::loads(&String::from_utf8_lossy(body)) {
        Ok(v @ Value::Object(_)) => Some(v),
        _ => None,
    }
}

/// `v.get(key)` on an object; `None` (null) for anything else.
fn get_key(v: &Value, key: &str) -> Value {
    match v {
        Value::Object(pairs) => super::get(pairs, key).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// `d(x)`: the object, or an empty one.
fn d(v: Value) -> Value {
    match v {
        Value::Object(_) => v,
        _ => Value::Object(Vec::new()),
    }
}

/// `l(x)`: the list, or an empty one.
fn l(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    }
}

/// `s(x)`: the string, or `""`.
fn s(v: &Value) -> String {
    match v {
        Value::Str(_) => py::str_of(v),
        _ => String::new(),
    }
}

/// `n(x)` as `%d` prints it: an int's digits, else `0`.
fn n(v: &Value) -> String {
    match v {
        Value::Int(digits) => digits.clone(),
        _ => "0".to_string(),
    }
}

/// `st(x)`: a status word, else `unknown`.
fn st(v: &Value) -> &'static str {
    match s(v).as_str() {
        "pass" if matches!(v, Value::Str(_)) => "pass",
        "gap" if matches!(v, Value::Str(_)) => "gap",
        _ => "unknown",
    }
}

fn is_str(v: &Value, want: &str) -> bool {
    matches!(v, Value::Str(_)) && s(v) == want
}

/// `when(x)`: `YYYY-MM-DD HH:MM UTC` for an RFC 3339 time, else the text.
fn when(v: &Value) -> String {
    let x = s(v);
    let b = x.as_bytes();
    let shape = b"0000-00-00T00:00";
    let fits = b.len() >= shape.len()
        && shape.iter().zip(b).all(|(want, got)| match want {
            b'0' => got.is_ascii_digit(),
            other => other == got,
        });
    if fits {
        format!("{} {} UTC", &x[..10], &x[11..16])
    } else {
        x
    }
}

/// `"  %-8s %-27s %s"` and the fix line.
fn row(o: &mut String, k: &Value, name: &str) {
    let status = st(&get_key(k, "status"));
    line(
        o,
        &format!(
            "  {} {} {}",
            ljust(status, 8),
            ljust(name, 27),
            s(&get_key(k, "reason"))
        ),
    );
    let fix = s(&get_key(k, "fix"));
    if status != "pass" && !fix.is_empty() {
        line(o, &format!("           Fix: {fix}"));
    }
}

fn line(o: &mut String, text: &str) {
    o.push_str(text);
    o.push('\n');
}

fn areas(c: &Value) -> Vec<Value> {
    l(&get_key(c, "areas")).into_iter().map(d).collect()
}

/// An int's sign against 1: `f == 1`, `f > 1`.
fn cmp_one(digits: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match digits {
        "1" => Ordering::Equal,
        "0" => Ordering::Less,
        d if d.starts_with('-') => Ordering::Less,
        _ => Ordering::Greater,
    }
}

fn summary(o: &mut String, c: &Value) {
    line(
        o,
        &format!(
            "{} SOC 2 readiness, {}, as of {}",
            product_name!(),
            s(&get_key(c, "server")),
            when(&get_key(c, "asOf"))
        ),
    );
    let banner = s(&get_key(c, "banner"));
    if !banner.is_empty() {
        line(o, &banner);
    }
    // Why the server reads hosted when that is a fault (its login store is
    // missing or unreadable): the server's words, never quiet.
    let note = s(&get_key(c, "ownerSplitNote"));
    if !note.is_empty() {
        line(o, &note);
    }
    if matches!(get_key(c, "enabled"), Value::Bool(false)) {
        line(
            o,
            "Collection is off on this server: no evidence is kept, and a run checks now without saving.",
        );
    }
    let aa = areas(c);
    line(o, "");
    if aa.is_empty() {
        line(o, "No checks to show.");
    } else {
        line(o, &format!("{} {} Why", ljust("Area", 14), ljust("Status", 9)));
        for a in &aa {
            let title = s(&get_key(a, "title"));
            let title = if title.is_empty() {
                s(&get_key(a, "area"))
            } else {
                title
            };
            line(
                o,
                &format!(
                    "{} {} {}",
                    ljust(&title, 14),
                    ljust(st(&get_key(a, "status")), 9),
                    s(&get_key(a, "why"))
                ),
            );
        }
    }
    let m = d(get_key(c, "summary"));
    let mut labels = std::collections::BTreeSet::new();
    for a in &aa {
        for k in l(&get_key(a, "checks")) {
            let label = s(&get_key(&d(k), "label"));
            if !label.is_empty() {
                labels.insert(label);
            }
        }
    }
    let mut text = format!(
        "{} pass, {} gap, {} unknown.",
        n(&get_key(&m, "pass")),
        n(&get_key(&m, "gap")),
        n(&get_key(&m, "unknown"))
    );
    if !labels.is_empty() {
        let joined: Vec<String> = labels.into_iter().collect();
        text.push_str(&format!(" Evidence: {}.", joined.join(", ")));
    }
    let r = get_key(c, "lastRun");
    let run = matches!(r, Value::Object(_));
    if run {
        let mut notes: Vec<String> = Vec::new();
        if is_str(&get_key(&r, "state"), "running") {
            notes.push("running".into());
        }
        let f = n(&get_key(&r, "collectorsFailed"));
        match cmp_one(&f) {
            std::cmp::Ordering::Equal => notes.push("1 collector failed".into()),
            std::cmp::Ordering::Greater => notes.push(format!("{f} collectors failed")),
            std::cmp::Ordering::Less => {}
        }
        if matches!(get_key(&r, "persisted"), Value::Bool(false)) {
            notes.push("not saved".into());
        }
        let tail = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join("; "))
        };
        text.push_str(&format!(
            " Last run {}{tail}.",
            when(&get_key(&r, "startedAt"))
        ));
    } else {
        text.push_str(" No run on record.");
    }
    line(o, "");
    line(o, &text);
    if run {
        for w in l(&get_key(&r, "warnings")) {
            let w = s(&w);
            if !w.is_empty() {
                line(o, &format!("Warning: {w}"));
            }
        }
    }
    if let Some(first) = aa.first() {
        line(
            o,
            &format!(
                "Details: {} compliance report --area {}",
                cli_name!(),
                s(&get_key(first, "area"))
            ),
        );
    }
}

fn joined(v: &Value) -> Vec<String> {
    l(v).iter().map(s).filter(|x| !x.is_empty()).collect()
}

/// The shell's reader, `python3 -c "$_CMP_PY" <mode>`, on an answer.
pub fn render(mode: Mode, body: &[u8]) -> Shown {
    let Some(v) = load(body) else {
        return Shown {
            stdout: String::new(),
            stderr: format!("{UNREADABLE}\n"),
            exit: Exit::Error,
        };
    };
    let cli = cli_name!();
    let mut o = String::new();
    let g = |k: &str| get_key(&v, k);
    match mode {
        Mode::Summary => summary(&mut o, &v),
        Mode::Detail => {
            let aa = areas(&v);
            if aa.is_empty() {
                line(&mut o, "No checks to show.");
            }
            for (i, a) in aa.iter().enumerate() {
                if i > 0 {
                    line(&mut o, "");
                }
                let title = s(&get_key(a, "title"));
                let title = if title.is_empty() {
                    s(&get_key(a, "area"))
                } else {
                    title
                };
                line(
                    &mut o,
                    &format!("{title}  {}", st(&get_key(a, "status"))),
                );
                for k in l(&get_key(a, "checks")) {
                    let k = d(k);
                    let id = s(&get_key(&k, "id"));
                    row(&mut o, &k, &id);
                }
            }
        }
        Mode::Check => {
            line(&mut o, &format!("{}  {}", s(&g("id")), st(&g("status"))));
            for f in ["title", "reason"] {
                let t = s(&g(f));
                if !t.is_empty() {
                    line(&mut o, &t);
                }
            }
            let fix = s(&g("fix"));
            if st(&g("status")) != "pass" && !fix.is_empty() {
                line(&mut o, &format!("Fix: {fix}"));
            }
            line(&mut o, "");
            let ev = s(&g("evidenceId"));
            if !ev.is_empty() {
                line(
                    &mut o,
                    &format!("Evidence  {ev} ({cli} compliance evidence {ev})"),
                );
            }
            if !s(&g("collectedAt")).is_empty() {
                let by = s(&g("collector"));
                let by = if by.is_empty() {
                    String::new()
                } else {
                    format!(" by {by}")
                };
                line(&mut o, &format!("Collected {}{by}", when(&g("collectedAt"))));
            }
            let label = s(&g("label"));
            if !label.is_empty() {
                let me = if matches!(g("selfReported"), Value::Bool(true)) {
                    ", self-reported"
                } else {
                    ""
                };
                line(&mut o, &format!("Label     {label}{me}"));
            }
            let cr = joined(&g("criteria"));
            if !cr.is_empty() {
                line(&mut o, &format!("Criteria  {}", cr.join(", ")));
            }
            let mut owner = s(&g("ownerLabel"));
            // A rented server's provider part names no one (the per-deployment operator fact replaces this in the next report card release).
            if owner == "alakazam" {
                owner = "hosting provider".to_string();
            }
            if !owner.is_empty() {
                line(&mut o, &format!("Owner     {owner}"));
            }
            let items: Vec<Value> = l(&g("items")).into_iter().map(d).collect();
            if !items.is_empty() {
                line(&mut o, "");
            }
            for k in &items {
                let name = s(&get_key(k, "subjectName"));
                let name = if name.is_empty() {
                    s(&get_key(k, "subjectId"))
                } else {
                    name
                };
                row(&mut o, k, &name);
            }
        }
        Mode::Evidence => {
            let ev = s(&g("id"));
            let stale = if s(&g("staleAfter")).is_empty() {
                String::new()
            } else {
                format!(", stale after {}", when(&g("staleAfter")))
            };
            line(
                &mut o,
                &format!(
                    "{ev}  {}  collected {}{stale}",
                    s(&g("collector")),
                    when(&g("collectedAt"))
                ),
            );
            let outcome = s(&g("outcome"));
            if !outcome.is_empty() && outcome != "ok" {
                let err = s(&g("error"));
                let err = if err.is_empty() {
                    String::new()
                } else {
                    format!(": {err}")
                };
                line(&mut o, &format!("Outcome  {outcome}{err}"));
            }
            let src = d(g("source"));
            let (kind, rf) = (s(&get_key(&src, "kind")), s(&get_key(&src, "ref")));
            if !kind.is_empty() || !rf.is_empty() {
                line(&mut o, &format!("Source   {kind} {rf}"));
            }
            let query = s(&g("query"));
            if !query.is_empty() {
                line(&mut o, &format!("Query    {query}"));
            }
            let sha = s(&g("rawSha256"));
            let note = s(&g("rawNote"));
            if !sha.is_empty() {
                line(
                    &mut o,
                    &format!(
                        "Raw      sha256 {sha}, {} bytes ({cli} compliance evidence {ev} --raw)",
                        n(&g("rawSize"))
                    ),
                );
            } else if !note.is_empty() {
                line(&mut o, &format!("Raw      {note}"));
            }
            let label = s(&g("label"));
            if !label.is_empty() {
                let me = if matches!(g("selfReported"), Value::Bool(true)) {
                    ", self-reported"
                } else {
                    ""
                };
                line(&mut o, &format!("Label    {label}{me}"));
            }
            let rd = joined(&g("redactions"));
            if !rd.is_empty() {
                line(&mut o, &format!("Redacted {}", rd.join(", ")));
            }
            if !matches!(g("facts"), Value::Null) {
                line(
                    &mut o,
                    &format!("Facts    {cli} compliance evidence {ev} --json"),
                );
            }
        }
        Mode::Raw => {
            let r = g("raw");
            if !matches!(r, Value::Str(_)) {
                let note = s(&g("rawNote"));
                let note = if note.is_empty() {
                    "This answer holds no raw evidence.".to_string()
                } else {
                    note
                };
                return Shown {
                    stdout: String::new(),
                    stderr: format!("{note}\n"),
                    exit: Exit::Error,
                };
            }
            o.push_str(&s(&r));
        }
        Mode::Run => {
            let c = g("card");
            if matches!(c, Value::Object(_)) {
                summary(&mut o, &c);
                line(&mut o, "");
            }
            let sc = s(&g("scope"));
            let state = s(&g("state"));
            let state = if state.is_empty() {
                "unknown".to_string()
            } else {
                state
            };
            let scope = if sc.is_empty() || sc == "all" {
                "every check".to_string()
            } else {
                sc
            };
            line(
                &mut o,
                &format!("Run {}: {state}, {scope}.", s(&g("runId"))),
            );
            if matches!(g("persisted"), Value::Bool(false)) {
                line(&mut o, &format!("Not saved: collection is off on this server. The Owner turns it on with {cli} compliance settings --enable"));
            } else if is_str(&g("state"), "running") {
                line(
                    &mut o,
                    &format!("It runs in the background: {cli} compliance runs"),
                );
            }
        }
        Mode::Runs => {
            let rr: Vec<Value> = l(&g("runs")).into_iter().map(d).collect();
            if rr.is_empty() {
                line(&mut o, "No runs on record.");
            }
            for r in &rr {
                let sc = s(&get_key(r, "scope"));
                let tail = if sc.is_empty() || sc == "all" {
                    String::new()
                } else {
                    format!("  {sc}")
                };
                line(
                    &mut o,
                    &format!(
                        "{}  {} {} {}  {} ok, {} failed{tail}",
                        s(&get_key(r, "runId")),
                        ljust(&s(&get_key(r, "trigger")), 8),
                        ljust(&s(&get_key(r, "state")), 8),
                        when(&get_key(r, "startedAt")),
                        n(&get_key(r, "collectorsOk")),
                        n(&get_key(r, "collectorsFailed"))
                    ),
                );
            }
        }
        Mode::Settings => {
            let on = if matches!(g("enabled"), Value::Bool(true)) {
                "on"
            } else {
                "off"
            };
            line(&mut o, &format!("Collection: {on}."));
            line(
                &mut o,
                &format!(
                    "Retention: {} days. OS patch window: {} days.",
                    n(&g("retentionDays")),
                    n(&g("osPatchDays"))
                ),
            );
            if matches!(g("changed"), Value::Bool(false)) {
                line(&mut o, "Nothing changed.");
            }
        }
        Mode::PurgeAsked => {
            line(
                &mut o,
                &format!("Purge {}: {}", s(&g("purgeId")), s(&g("confirmText"))),
            );
            let confirm = s(&g("confirm"));
            if !confirm.is_empty() {
                line(&mut o, &confirm);
            }
            if !s(&g("expiresAt")).is_empty() {
                line(&mut o, &format!("It expires at {}.", when(&g("expiresAt"))));
            }
        }
        Mode::PurgeDone => {
            let c = d(g("counts"));
            line(
                &mut o,
                &format!(
                    "Removed {} evidence items, {} blobs and {} results (purge {}, reason {}).",
                    n(&get_key(&c, "evidence")),
                    n(&get_key(&c, "blobs")),
                    n(&get_key(&c, "results")),
                    s(&g("purgeId")),
                    s(&g("reasonCode"))
                ),
            );
            for (label, key) in [("Evidence ids", "evidenceIds"), ("Blob hashes", "blobSha256")] {
                let xs = joined(&g(key));
                if !xs.is_empty() {
                    line(&mut o, &format!("{label}: {}", xs.join(", ")));
                }
            }
            let collector = s(&g("collector"));
            if !collector.is_empty() {
                line(&mut o, &format!("Collector: {collector}"));
            }
            let nr = joined(&g("notReached"));
            if !nr.is_empty() {
                line(
                    &mut o,
                    &format!(
                        "Not reached: {}. Check those copies yourself.",
                        nr.join(", ")
                    ),
                );
            }
        }
    }
    Shown::out(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(mode: Mode, body: &str) -> String {
        let shown = render(mode, body.as_bytes());
        assert_eq!(shown.exit, Exit::Ok, "{}", shown.stderr);
        shown.stdout
    }

    #[test]
    fn the_words() {
        let report = |area: &str, gaps, json| Ask::Report {
            area: area.into(),
            gaps,
            json,
        };
        assert_eq!(parse(&[]), Ask::Help);
        assert_eq!(parse(&["help"]), Ask::Help);
        assert_eq!(parse(&["report", "--x", "-h"]), Ask::Help);
        assert_eq!(parse(&["nope"]), Ask::Usage(""));
        assert_eq!(parse(&["report"]), report("", false, false));
        assert_eq!(
            parse(&["report", "--area", "--json", "--gaps"]),
            report("--json", true, false)
        );
        assert_eq!(parse(&["report", "--area"]), Ask::Usage("report"));
        assert_eq!(parse(&["report", "x"]), Ask::Usage("report"));
        assert_eq!(parse(&["check"]), Ask::Usage("check"));
        assert_eq!(parse(&["check", "a", "b"]), Ask::Usage("check"));
        assert_eq!(parse(&["check", "--raw", "a"]), Ask::Usage("check"));
        assert_eq!(
            parse(&["check", "", "a"]),
            Ask::One {
                verb: One::Check,
                id: "a".into(),
                raw: false,
                json: false
            }
        );
        assert_eq!(
            parse(&["evidence", "e", "--raw", "--json"]),
            Ask::One {
                verb: One::Evidence,
                id: "e".into(),
                raw: true,
                json: true
            }
        );
        assert_eq!(
            parse(&["run"]),
            Ask::Run {
                id: String::new(),
                json: false
            }
        );
        assert_eq!(parse(&["run", "a", "b"]), Ask::Usage("run"));
        assert_eq!(parse(&["runs", "--limit", "2x"]), Ask::Usage("runs"));
        assert_eq!(
            parse(&["runs", "--limit", ""]),
            Ask::Runs {
                limit: String::new(),
                json: false
            }
        );
        assert_eq!(parse(&["settings"]), Ask::Usage("settings"));
        assert_eq!(
            parse(&["settings", "--enable", "--disable"]),
            Ask::Usage("settings")
        );
        assert_eq!(
            parse(&["settings", "--enable", "--enable", "--os-patch-days", "07"]),
            Ask::Settings {
                on: "1".into(),
                keep: String::new(),
                patch: "07".into(),
                json: false
            }
        );
        assert_eq!(parse(&["purge", "--evidence", "a"]), Ask::Usage("purge"));
        assert_eq!(
            parse(&["purge", "--evidence", "a", "--collector", "c", "--reason-code", "other"]),
            Ask::Usage("purge")
        );
        assert_eq!(
            parse(&["purge", "--evidence", "a", "--evidence", "b", "--reason-code", "other", "--note", "-n"]),
            Ask::Purge {
                ids: vec!["a".into(), "b".into()],
                collector: String::new(),
                code: "other".into(),
                note: "-n".into()
            }
        );
    }

    #[test]
    fn the_summary_reads_statuses_as_words() {
        let body = r#"{"server":"server-01","asOf":"2026-11-26T03:14:40Z","banner":"B","enabled":false,
            "summary":{"pass":1,"gap":2,"unknown":-3},
            "lastRun":{"state":"running","collectorsFailed":2,"persisted":false,"startedAt":"x","warnings":["w",1]},
            "areas":[{"area":"access","title":"Access","status":"gap","why":"y","checks":[{"label":"b"},{"label":"a"},3]},
                     {"area":"vendors","status":"odd"}, 7]}"#;
        let want = format!(
            "{} SOC 2 readiness, server-01, as of 2026-11-26 03:14 UTC\nB\n\
             Collection is off on this server: no evidence is kept, and a run checks now without saving.\n\n\
             Area           Status    Why\nAccess         gap       y\nvendors        unknown   \n\
             {:<14} unknown   \n\n\
             1 pass, 2 gap, -3 unknown. Evidence: a, b. Last run x (running; 2 collectors failed; not saved).\n\
             Warning: w\nDetails: {} compliance report --area access\n",
            product_name!(),
            "",
            cli_name!()
        );
        assert_eq!(text(Mode::Summary, body), want);
    }

    #[test]
    fn the_summary_says_why_a_server_reads_hosted_when_its_login_store_is_missing() {
        let body = r#"{"server":"server-01","asOf":"2026-11-26T03:14:40Z","banner":"B","enabled":true,"ownerSplit":"hosted",
            "ownerSplitNote":"The login store is missing.","lastRun":null,"summary":{"pass":0,"gap":0,"unknown":0},"areas":[]}"#;
        let out = text(Mode::Summary, body);
        assert!(out.contains("\nB\nThe login store is missing.\n"), "{out}");
        let quiet = body.replace(r#""ownerSplitNote":"The login store is missing.","#, "");
        assert!(!text(Mode::Summary, &quiet).contains("login store"));
    }

    #[test]
    fn an_answer_it_cannot_read() {
        for body in ["", "not json", "[]", "\"s\"", "null"] {
            let shown = render(Mode::Summary, body.as_bytes());
            assert_eq!(
                (shown.stdout.as_str(), shown.stderr.as_str(), shown.exit),
                ("", format!("{UNREADABLE}\n").as_str(), Exit::Error),
                "{body}"
            );
        }
    }

    #[test]
    fn raw_as_stored_or_the_note() {
        assert_eq!(text(Mode::Raw, r#"{"raw":"a\nb"}"#), "a\nb");
        let shown = render(Mode::Raw, br#"{"raw":null,"rawNote":"for Owners"}"#);
        assert_eq!((shown.stderr.as_str(), shown.exit), ("for Owners\n", Exit::Error));
        let shown = render(Mode::Raw, b"{}");
        assert_eq!(shown.stderr, "This answer holds no raw evidence.\n");
    }

    #[test]
    fn the_run_while_off_says_not_saved() {
        let out = text(
            Mode::Run,
            r#"{"runId":"cr_a","state":"ok","scope":"all","persisted":false,"card":{"areas":[]}}"#,
        );
        assert!(out.contains("No checks to show."), "{out}");
        assert!(out.contains("\nRun cr_a: ok, every check.\nNot saved: collection is off on this server."), "{out}");
        let out = text(Mode::Run, r#"{"runId":"cr_b","state":"running","scope":"x.y"}"#);
        assert_eq!(
            out,
            format!(
                "Run cr_b: running, x.y.\nIt runs in the background: {} compliance runs\n",
                cli_name!()
            )
        );
    }

    #[test]
    fn when_takes_only_the_rfc3339_shape() {
        let w = |t: &str| when(&Value::Str(Text::from(t)));
        assert_eq!(w("2026-11-26T03:14:40Z"), "2026-11-26 03:14 UTC");
        assert_eq!(w("2026-11-26T03:14"), "2026-11-26 03:14 UTC");
        assert_eq!(w("2026-11-26 03:14"), "2026-11-26 03:14");
        assert_eq!(w("2026-11-26T03:1"), "2026-11-26T03:1");
        assert_eq!(when(&Value::Int("5".into())), "");
    }

    /// Every name a line prints is the brand's.
    #[test]
    fn the_lines_name_the_brand() {
        let cli = k2_client::brand::CLI_NAME;
        assert!(usage_line("").starts_with(&format!("usage: {cli} compliance ")));
        let out = text(Mode::Evidence, r#"{"id":"e1","rawSha256":"ab","rawSize":3,"facts":{}}"#);
        assert!(out.contains(&format!("({cli} compliance evidence e1 --raw)")), "{out}");
        assert!(out.contains(&format!("Facts    {cli} compliance evidence e1 --json")), "{out}");
        let out = text(Mode::Summary, "{}");
        assert!(out.starts_with(k2_client::brand::PRODUCT_NAME), "{out}");
    }
}
