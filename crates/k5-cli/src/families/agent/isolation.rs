//! `cmd_agent_isolation`, `cmd_agent_isolation_layout` and
//! `cmd_agent_whois` (`cli/src/agent-isolation.sh`): an agent's folder
//! fence through `/cli/agent-access/set` (toggle `fence`), the server's
//! agent scopes through `/cli/agent-isolation/layout`, and which agent
//! owns a process through `/cli/agent-whois`. Each is `_compute_call` (or
//! `_compute_send` and `_compute_split`) and its Python printer.
//!
//! `layout on` answered `vault_presence_required` for the
//! `isolation-layout` action asks this computer's owner check over the
//! vault socket ([`crate::confirm::confirm_token`]) from a terminal
//! outside K2, then sends `on` again with its token.
//!
//! A line with `-h` or `--help` is the shell's (the family hands it on
//! before this parses it).

use super::dumps;
use crate::exit::Exit;
use crate::families::app::call::Ctx;
use crate::families::app::py::{self as p, Out};
use crate::families::approve::cp;
use crate::families::{py_get, py_iter, py_len, Raise, Shown};
use crate::out::json::{Text, Value};
use crate::out::py;
use crate::out::pylib::ops;
use crate::transport::Client;
use std::path::PathBuf;

/// `cmd_agent_isolation`'s route: the agent switches' own.
pub const ACCESS: &str = super::identity::ACCESS;
/// `cmd_agent_isolation_layout`'s route.
pub const LAYOUT: &str = "/cli/agent-isolation/layout";
/// `cmd_agent_whois`'s route.
pub const WHOIS: &str = "/cli/agent-whois";
/// The confirm's action for `layout on`.
pub const LAYOUT_ACTION: &str = "isolation-layout";

/// What a line asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// `isolation <workspace> fence|off [--json]`.
    Fence { ws: String, on: bool, json: bool },
    /// `isolation layout on|off|status [--json]`.
    Layout { mode: Mode, json: bool },
    /// `whois <pid> [--json]`.
    Whois { pid: String, json: bool },
    /// The words stop it before anything is sent: stderr, exit 2.
    Usage(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    On,
    Off,
    Status,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::On => "on",
            Mode::Off => "off",
            Mode::Status => "status",
        }
    }
}

fn page(key: &str) -> &'static str {
    crate::text::help(key).expect("the help page is embedded")
}

/// `cmd_help_agent_isolation`.
fn isolation_page() -> &'static str {
    page("agent/isolation")
}

/// `cmd_help_agent_whois`.
fn whois_page() -> &'static str {
    page("agent/whois")
}

fn unknown_flag(w: &str, help: &str) -> Ask {
    Ask::Usage(format!("Unknown flag: {w}\n{help}"))
}

/// `cmd_agent_isolation`'s words (after `isolation`).
pub fn parse_isolation(rest: &[&str]) -> Ask {
    if rest.first() == Some(&"layout") {
        return parse_layout(&rest[1..]);
    }
    let help = isolation_page();
    let (mut ws, mut mode, mut json) = ("", "", false);
    for &w in rest {
        if w == "--json" {
            json = true;
        } else if w.starts_with('-') {
            return unknown_flag(w, help);
        } else if ws.is_empty() {
            ws = w;
        } else if mode.is_empty() {
            mode = w;
        } else {
            return Ask::Usage(help.to_string());
        }
    }
    if ws.is_empty() || mode.is_empty() {
        return Ask::Usage(help.to_string());
    }
    let on = match mode {
        "fence" | "on" => true,
        "off" => false,
        _ => return Ask::Usage(format!("Error: the mode is fence or off (got '{mode}')\n")),
    };
    Ask::Fence {
        ws: ws.to_string(),
        on,
        json,
    }
}

/// `cmd_agent_isolation_layout`'s words (after `layout`).
fn parse_layout(rest: &[&str]) -> Ask {
    let help = isolation_page();
    let (mut mode, mut json): (&str, bool) = ("", false);
    for &w in rest {
        if w == "--json" {
            json = true;
        } else if w.starts_with('-') {
            return unknown_flag(w, help);
        } else if mode.is_empty() {
            mode = w;
        } else {
            return Ask::Usage(help.to_string());
        }
    }
    let mode = match mode {
        "on" => Mode::On,
        "off" => Mode::Off,
        "status" => Mode::Status,
        "" => return Ask::Usage(help.to_string()),
        _ => {
            return Ask::Usage(format!(
                "Error: the layout is on, off or status (got '{mode}')\n"
            ))
        }
    };
    Ask::Layout { mode, json }
}

/// `cmd_agent_whois`'s words (after `whois`).
pub fn parse_whois(rest: &[&str]) -> Ask {
    let help = whois_page();
    let (mut pid, mut json) = ("", false);
    for &w in rest {
        if w == "--json" {
            json = true;
        } else if w.starts_with('-') {
            return unknown_flag(w, help);
        } else if pid.is_empty() {
            pid = w;
        } else {
            return Ask::Usage(help.to_string());
        }
    }
    // `''|*[!0-9]*)`: bash's glob ranges are ASCII.
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return Ask::Usage(help.to_string());
    }
    Ask::Whois {
        pid: pid.to_string(),
        json,
    }
}

/// A string value.
fn s(t: &str) -> Value {
    Value::Str(Text::from(t))
}

/// The line past its words: the request, its reader, the EXIT trap's
/// lines. `vault_sock` is `<K2 home>/vault.sock`.
pub fn run(client: Client, vault_sock: PathBuf, ask: &Ask) -> Exit {
    if let Ask::Usage(text) = ask {
        return Shown::err(text.clone(), Exit::Usage).print();
    }
    let mut ctx = Box::new(Ctx::new(client, false));
    ctx.vault_sock = vault_sock;
    let exit = match ask {
        Ask::Fence { ws, on, json } => {
            let body = dumps(&super::obj(vec![
                ("workspace", s(ws)),
                ("toggle", s("fence")),
                ("value", Value::Bool(*on)),
            ]));
            match cp::call(&mut ctx, true, ACCESS, &body) {
                Err(e) => e,
                Ok(answer) if *json => cp::body_line(&answer),
                Ok(answer) => fence_reader(&answer).print(),
            }
        }
        Ask::Layout { mode, json } => match layout(&mut ctx, *mode) {
            Err(e) => e,
            Ok(answer) if *json => cp::body_line(&answer),
            Ok(answer) => layout_reader(&answer, *mode).print(),
        },
        Ask::Whois { pid, json } => match cp::call(&mut ctx, false, WHOIS, &format!("pid={pid}")) {
            Err(e) => e,
            Ok(answer) if *json => cp::body_line(&answer),
            Ok(answer) => whois_reader(&answer).print(),
        },
        Ask::Usage(_) => unreachable!("answered above"),
    };
    cp::close(ctx, exit)
}

/// The layout POST; for `on` refused with this computer's owner check,
/// the check and the POST again with its token; then any status but 200
/// is `_compute_fail`. The body of the 200.
fn layout(ctx: &mut Ctx, mode: Mode) -> Result<Vec<u8>, Exit> {
    let body = dumps(&super::obj(vec![("mode", s(mode.word()))]));
    let mut split = ctx.send(true, LAYOUT, &body, false)?;
    if mode == Mode::On && split.status != "200" {
        let sid = crate::families::users::read::presence_secret_for(&split.body, LAYOUT_ACTION);
        if !sid.is_empty()
            && !crate::confirm::in_k2_terminal()
            && crate::families::live_socket(Some(&ctx.vault_sock))
        {
            let Some(tok) =
                crate::confirm::confirm_token(&mut ctx.confirm(), LAYOUT_ACTION, &sid, "")
            else {
                return Err(Exit::Refused);
            };
            // `_compute_json`: a `…Token` key is a secret and comes first;
            // an empty value is left out.
            let mut pairs = Vec::new();
            if !tok.is_empty() {
                pairs.push(("confirmToken", s(&tok)));
            }
            pairs.push(("mode", s("on")));
            let again = dumps(&super::obj(pairs));
            drop(tok);
            split = ctx.send(true, LAYOUT, &again, false)?;
        }
    }
    if split.ok() {
        Ok(split.body)
    } else {
        Err(cp::fail(&split))
    }
}

/// `"on" if v.get(key) else "off"`.
fn on_off(v: &Value, key: &str, line: u32) -> Result<&'static str, Raise> {
    Ok(if py_get(v, key, line)?.is_some_and(py::truthy) {
        "on"
    } else {
        "off"
    })
}

/// `v.get(key)` printed with `%s`.
fn get_s(v: &Value, key: &str, line: u32) -> Result<String, Raise> {
    Ok(py_get(v, key, line)?.map_or_else(|| "None".to_string(), py::str_of))
}

/// `v.get(key) or default` printed with `%s`.
fn get_or(v: &Value, key: &str, default: &str, line: u32) -> Result<String, Raise> {
    Ok(match py_get(v, key, line)? {
        Some(x) if py::truthy(x) => py::str_of(x),
        _ => default.to_string(),
    })
}

/// `bool(v.get(key))`.
fn has(v: &Value, key: &str, line: u32) -> Result<bool, Raise> {
    Ok(py_get(v, key, line)?.is_some_and(py::truthy))
}

/// The fence's printer (`python3 -c`, its first line blank).
pub fn fence_reader(body: &[u8]) -> Shown {
    let mut o = Out::default();
    let r = (|| {
        let v = p::load(body, 3)?;
        let state = on_off(&v, "fence", 4)?;
        let ws = get_s(&v, "workspace", 5)?;
        let applies = match py_get(&v, "appliesTo", 5)? {
            Some(x) => py::str_of(x),
            None => "its next terminals".to_string(),
        };
        o.line(&format!("Folder fence is {state} for {ws}: {applies}."));
        Ok(Exit::Ok)
    })();
    o.done(r)
}

/// `whois`'s printer.
pub fn whois_reader(body: &[u8]) -> Shown {
    let mut o = Out::default();
    let r = (|| {
        let v = p::load(body, 3)?;
        let pid = get_s(&v, "pid", 4)?;
        let who = get_s(&v, "who", 4)?;
        o.line(&format!("pid {pid}: {who}"));
        if has(&v, "workspace", 5)? {
            let ws = py::str_of(&p::idx(&v, "workspace", 6)?);
            let fence = on_off(&v, "fence", 6)?;
            o.line(&format!("  workspace: {ws} (folder fence {fence})"));
        }
        o.line(&format!(
            "  cgroup: {}",
            get_or(&v, "cgroup", "unknown", 7)?
        ));
        o.line(&format!(
            "  identity on this box: {}",
            get_s(&v, "identity", 8)?
        ));
        Ok(Exit::Ok)
    })();
    o.done(r)
}

/// The layout's printer, for its mode (`K2_AIL_MODE`).
pub fn layout_reader(body: &[u8], mode: Mode) -> Shown {
    let mut o = Out::default();
    let r = (|| {
        let v = p::load(body, 3)?;
        match mode {
            Mode::Status => status_lines(&mut o, &v)?,
            Mode::On => {
                if has(&v, "changed", 45)? {
                    let applies = get_s(&v, "appliesTo", 46)?;
                    o.line(&format!("Agent scopes are on: {applies}."));
                    nft_lines(&mut o, &v, 47)?;
                } else {
                    o.line("Agent scopes were already on.");
                }
            }
            Mode::Off => {
                let applies = get_s(&v, "appliesTo", 55)?;
                o.line(&format!("Agent scopes are off: {applies}."));
                if has(&v, "message", 56)? {
                    let m = p::idx(&v, "message", 57)?;
                    let Value::Str(_) = &m else {
                        return Err(Raise::no_attribute(57, &m, "rstrip"));
                    };
                    let text = py::str_of(&m);
                    o.line(&format!("  {}.", text.trim_end_matches('.')));
                }
            }
        }
        Ok(Exit::Ok)
    })();
    o.done(r)
}

/// `status`'s lines (the printer's lines 6 to 37).
fn status_lines(o: &mut Out, v: &Value) -> Result<(), Raise> {
    let placing = on_off(v, "placing", 6)?;
    let setting = get_s(v, "setting", 6)?;
    o.line(&format!(
        "Agent scopes: {placing} (the owner's setting: {setting})"
    ));
    if has(v, "whyOff", 7)? {
        o.line(&format!(
            "  why off: {}",
            py::str_of(&p::idx(v, "whyOff", 8)?)
        ));
    }
    let l = p::dget(v, "layout", 9)?;
    if let Value::Object(_) = &l {
        let scopes = p::or(p::dget(&l, "scopes", 11)?, p::empty_list());
        let mut fenced = 0usize;
        for sc in py_iter(&scopes, 12)? {
            let kind = py_get(&sc, "kind", 12)
                .map_err(|r| Raise::inside(12, 12, "<genexpr>", r.exception))?;
            if kind.is_some_and(|k| ops::py_eq(k, &s("fenced"))) {
                fenced += 1;
            }
        }
        let ready = if has(&l, "ready", 13)? { "yes" } else { "no" };
        let p1 = get_s(&l, "p1", 13)?;
        let pid_max = get_s(&l, "pidMax", 13)?;
        o.line(&format!(
            "  slices ready: {ready}; P1: {p1}; kernel.pid_max: {pid_max}"
        ));
        let n = py_len(&scopes, 14)?;
        o.line(&format!("  live scopes: {n} ({fenced} fenced)"));
        if has(&l, "survivors", 15)? {
            let n = py_len(&p::idx(&l, "survivors", 16)?, 16)?;
            o.line(&format!("  agents in the old layout: {n}"));
        }
    } else if has(v, "layoutError", 17)? {
        o.line(&format!(
            "  layout: {}",
            py::str_of(&p::idx(v, "layoutError", 18)?)
        ));
    }
    if has(v, "busPolicy", 19)? || has(v, "delegation", 19)? {
        let bus = get_or(v, "busPolicy", "unknown", 20)?;
        let delegation = get_or(v, "delegation", "unknown", 20)?;
        o.line(&format!(
            "  bus policy: {bus}; the daemon unit's delegation: {delegation}"
        ));
    }
    let fr = p::dget(v, "fullRestart", 21)?;
    if let Value::Object(_) = &fr {
        if has(&fr, "needed", 22)? {
            let ends = get_s(&fr, "endsSessions", 23)?;
            let command = get_s(&fr, "command", 23)?;
            o.line(&format!(
                "  full restart needed (ends {ends} agent session(s)): {command}"
            ));
        }
    }
    if has(v, "boxKind", 24)? {
        o.line(&format!(
            "  box: {}",
            py::str_of(&p::idx(v, "boxKind", 25)?)
        ));
    }
    if has(v, "openAgents", 26)? {
        o.line(&format!("  {}", py::str_of(&p::idx(v, "openAgents", 27)?)));
    }
    let sb = p::dget(v, "sockblock", 28)?;
    if let Value::Object(_) = &sb {
        if has(&sb, "state", 29)? {
            o.line(&format!(
                "  Unix-socket block: {}",
                py::str_of(&p::idx(&sb, "state", 30)?)
            ));
        }
    }
    nft_lines(o, v, 31)?;
    let old = p::or(p::dget(v, "oldLayout", 36)?, p::empty_list());
    for item in py_iter(&old, 36)? {
        let agent = get_s(&item, "agent", 37)?;
        let why = get_s(&item, "why", 37)?;
        o.line(&format!("  old layout: {agent} ({why})"));
    }
    // What the owner should fix (RED, YELLOW) and what holds in part
    // (NOTE), then the sockets the block refused.
    let warnings = p::or(p::dget(v, "warnings", 38)?, p::empty_list());
    for w in py_iter(&warnings, 38)? {
        let tag = get_s(&w, "tag", 39)?;
        let text = get_s(&w, "text", 39)?;
        o.line(&format!("  {tag}: {text}"));
        if has(&w, "fix", 40)? {
            o.line(&format!("    fix: {}", py::str_of(&p::idx(&w, "fix", 41)?)));
        }
    }
    let refused = match &sb {
        Value::Object(_) => p::or(p::dget(&sb, "refused", 42)?, p::empty_list()),
        _ => p::empty_list(),
    };
    for r in py_iter(&refused, 42)? {
        let path = get_s(&r, "path", 43)?;
        let ws = get_s(&r, "workspace", 43)?;
        let count = get_s(&r, "count", 43)?;
        let last = get_s(&r, "last", 43)?;
        o.line(&format!("  refused socket: {path} (agent {ws}, {count} time(s), last {last})"));
    }
    walls_lines(o, v)
}

/// 0.47.1 walls (`v["walls"]`): the mode in words, then what record mode
/// counted (the ten largest rows). Every read is a `.get` on a dict the
/// line checked, so nothing here raises.
fn walls_lines(o: &mut Out, v: &Value) -> Result<(), Raise> {
    let wl = p::dget(v, "walls", 44)?;
    let Value::Object(_) = &wl else { return Ok(()) };
    if !p::truthy(&p::dget(&wl, "mode", 45)?) {
        return Ok(());
    }
    o.line(&format!("  walls: {}", p::s(&p::dget(&wl, "means", 46)?)));
    let wr = p::dget(&wl, "wouldRefuse", 47)?;
    let Value::Object(_) = &wr else { return Ok(()) };
    let total = p::dget(&wr, "total", 48)?;
    if !p::truthy(&total) {
        return Ok(());
    }
    o.line(&format!("    would refuse, in all: {}", p::s(&total)));
    let Value::Array(top) = p::dget(&wr, "top", 50)? else { return Ok(()) };
    for r in top.iter().take(10) {
        if let Value::Object(_) = r {
            let f = |k: &str| p::dget(r, k, 53).map(|x| p::s(&x));
            o.line(&format!("    {} x{}: agent {}, {}", f("kind")?, f("n")?, f("ws")?, f("what")?));
        }
    }
    Ok(())
}

/// The agents table's lines (`v["nft"]`, for `status` and a changed `on`):
/// its state, then each of its `why` lines as the daemon sent them. `at`
/// is the printer's line of `nt = v.get("nft")` (31 in `status`, 41 in
/// `on`).
fn nft_lines(o: &mut Out, v: &Value, at: u32) -> Result<(), Raise> {
    let nt = p::dget(v, "nft", at)?;
    if let Value::Object(_) = &nt {
        if has(&nt, "state", at + 1)? {
            o.line(&format!(
                "  agents table (log-only, drops nothing): {}",
                py::str_of(&p::idx(&nt, "state", at + 2)?)
            ));
            let why = p::or(p::dget(&nt, "why", at + 3)?, p::empty_list());
            for w in py_iter(&why, at + 3)? {
                o.line(&format!("    {}", py::str_of(&w)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words() {
        assert_eq!(
            parse_isolation(&["qa", "fence"]),
            Ask::Fence {
                ws: "qa".into(),
                on: true,
                json: false
            }
        );
        assert_eq!(
            parse_isolation(&["", "qa", "--json", "off"]),
            Ask::Fence {
                ws: "qa".into(),
                on: false,
                json: true
            }
        );
        assert!(matches!(parse_isolation(&["qa"]), Ask::Usage(_)));
        assert!(matches!(
            parse_isolation(&["qa", "fence", "x"]),
            Ask::Usage(_)
        ));
        assert_eq!(
            parse_isolation(&["qa", "maybe"]),
            Ask::Usage("Error: the mode is fence or off (got 'maybe')\n".into())
        );
        assert_eq!(
            parse_isolation(&["layout", "status", "--json"]),
            Ask::Layout {
                mode: Mode::Status,
                json: true
            }
        );
        assert_eq!(
            parse_isolation(&["layout", "up"]),
            Ask::Usage("Error: the layout is on, off or status (got 'up')\n".into())
        );
        match parse_isolation(&["layout", "-"]) {
            Ask::Usage(t) => assert!(t.starts_with("Unknown flag: -\n"), "{t}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            parse_whois(&["12", "--json"]),
            Ask::Whois {
                pid: "12".into(),
                json: true
            }
        );
        assert!(matches!(parse_whois(&["1x"]), Ask::Usage(_)));
        assert!(matches!(parse_whois(&["\u{663}"]), Ask::Usage(_)));
        assert!(matches!(parse_whois(&[]), Ask::Usage(_)));
    }

    #[test]
    fn the_status_lines() {
        let r = layout_reader(
            br#"{"placing":true,"setting":"on","whyOff":null,"busPolicy":"active","fullRestart":{"needed":true,"endsSessions":3,"command":"c"},"layout":{"ready":true,"p1":"refused","pidMax":4194304,"scopes":[{"kind":"fenced"},{"kind":"open"}],"survivors":["a"]},"oldLayout":[{"agent":"x"}]}"#,
            Mode::Status,
        );
        assert_eq!(
            r.stdout,
            "Agent scopes: on (the owner's setting: on)\n  slices ready: yes; P1: refused; kernel.pid_max: 4194304\n  live scopes: 2 (1 fenced)\n  agents in the old layout: 1\n  bus policy: active; the daemon unit's delegation: unknown\n  full restart needed (ends 3 agent session(s)): c\n  old layout: x (None)\n"
        );
        assert_eq!(r.exit, Exit::Ok);
    }

    #[test]
    fn the_warning_and_refused_socket_lines() {
        let r = layout_reader(
            br#"{"placing":false,"setting":"off","sockblock":{"state":"enforce: x","refused":[{"workspace":"w1","path":"/run/user/1/bus","count":2,"last":"t"}]},"warnings":[{"level":"red","tag":"RED","text":"the bus policy is missing","fix":"k2 agent isolation layout on"},{"tag":"NOTE","text":"held by enforce"}]}"#,
            Mode::Status,
        );
        assert_eq!(
            r.stdout,
            "Agent scopes: off (the owner's setting: off)\n  Unix-socket block: enforce: x\n  RED: the bus policy is missing\n    fix: k2 agent isolation layout on\n  NOTE: held by enforce\n  refused socket: /run/user/1/bus (agent w1, 2 time(s), last t)\n"
        );
        assert_eq!(r.exit, Exit::Ok);
        let r = layout_reader(br#"{"warnings":7}"#, Mode::Status);
        assert!(r.stderr.contains("\", line 38, in <module>\n"), "{}", r.stderr);
    }

    #[test]
    fn the_agents_table_lines() {
        let r = layout_reader(
            br#"{"placing":true,"setting":"on","sockblock":{"state":"on"},"nft":{"state":"stale","why":["a slice was re-made",3],"what":"not printed"},"oldLayout":[{"agent":"x","why":"y"}]}"#,
            Mode::Status,
        );
        assert_eq!(
            r.stdout,
            "Agent scopes: on (the owner's setting: on)\n  Unix-socket block: on\n  agents table (log-only, drops nothing): stale\n    a slice was re-made\n    3\n  old layout: x (y)\n"
        );
        let r = layout_reader(
            br#"{"changed":true,"appliesTo":"now","nft":{"state":"logging","why":[]}}"#,
            Mode::On,
        );
        assert_eq!(
            r.stdout,
            "Agent scopes are on: now.\n  agents table (log-only, drops nothing): logging\n"
        );
        let r = layout_reader(br#"{"changed":false,"nft":{"state":"logging"}}"#, Mode::On);
        assert_eq!(r.stdout, "Agent scopes were already on.\n");
        let r = layout_reader(br#"{"nft":{"state":"","why":["x"]}}"#, Mode::Status);
        assert_eq!(r.stdout, "Agent scopes: off (the owner's setting: None)\n");
        let r = layout_reader(br#"{"nft":{"state":"on","why":7}}"#, Mode::Status);
        assert!(r.stderr.contains("\", line 34, in <module>\n"));
        assert!(r
            .stderr
            .ends_with("TypeError: 'int' object is not iterable\n"));
        assert_eq!(r.exit, Exit::Error);
        let r = layout_reader(
            br#"{"changed":true,"nft":{"state":"on","why":true}}"#,
            Mode::On,
        );
        assert!(r.stderr.contains("\", line 50, in <module>\n"));
        assert!(r
            .stderr
            .ends_with("TypeError: 'bool' object is not iterable\n"));
    }

    #[test]
    fn a_shape_python_can_t_read_raises_where_it_does() {
        let r = layout_reader(br#"{"layout":{"scopes":[1]}}"#, Mode::Status);
        assert_eq!(r.stdout, "Agent scopes: off (the owner's setting: None)\n");
        assert!(r
            .stderr
            .ends_with("AttributeError: 'int' object has no attribute 'get'\n"));
        assert_eq!(r.exit, Exit::Error);
        let r = layout_reader(br#"{"appliesTo":"now","message":5}"#, Mode::Off);
        assert_eq!(r.stdout, "Agent scopes are off: now.\n");
        assert!(r
            .stderr
            .ends_with("AttributeError: 'int' object has no attribute 'rstrip'\n"));
        let r = layout_reader(br#"{"appliesTo":"now","message":"done.."}"#, Mode::Off);
        assert_eq!(r.stdout, "Agent scopes are off: now.\n  done.\n");
    }

    #[test]
    fn the_whois_and_fence_lines() {
        let r = whois_reader(
            br#"{"pid":12,"who":"agent qa","workspace":"/srv/qa","fence":true,"cgroup":"","identity":true}"#,
        );
        assert_eq!(
            r.stdout,
            "pid 12: agent qa\n  workspace: /srv/qa (folder fence on)\n  cgroup: unknown\n  identity on this box: True\n"
        );
        let r = fence_reader(br#"{"fence":false,"workspace":"qa"}"#);
        assert_eq!(
            r.stdout,
            "Folder fence is off for qa: its next terminals.\n"
        );
        let r = fence_reader(br#"{"fence":true,"workspace":"qa","appliesTo":null}"#);
        assert_eq!(r.stdout, "Folder fence is on for qa: None.\n");
    }
}
