//! Agent sudo (0.47.1, `prd-agent-toolchains-v1`, the owner's final shape
//! 12-03): what an agent's `sudo …` does on this server.
//!
//! The shim (`scripts/k2-sudo`, staged as `~/.k2/bin/sudo`) hands an agent
//! session's `sudo` to `k2 sudo`, which posts the raw words to
//! `POST /cli/sudo/run`. The daemon parses them (`k2_root_proto::sudo`, the
//! one parser) and decides, from the workspace's fence **at this request**
//! (never the session's start):
//!
//! - **Fenced** (any mode but `off`, an unreadable one included): no root,
//!   ever: `no_root_fenced`, with no way to ask. Even with "Agents can use
//!   sudo without a password" on, even for a package install. The owner's
//!   way to give root is to turn the fence off. ([`FENCED_ONE_OFF_CARD`]
//!   keeps a one-off card for a fenced agent in code, off.)
//! - **A cwd inside a fenced workspace's folder**: refused for every caller
//!   (`cwd_in_fenced_workspace`), so an unfenced agent can't reach into a
//!   fenced one's files as root.
//! - **The switch on** (K5's drop-in, or a NOPASSWD:ALL drop-in set outside
//!   K5): `passthrough`; the shim then runs the real sudo. Audited first.
//! - **A package install** ([`k2_root_proto::sudo::classify`]): the root
//!   helper runs it (`exec run`, approval `install`), no card.
//! - **Anything else**: refused at once with the standard permission wall
//!   (`sudo_needs_person`), whose last line is the `sudo.run` Ask-with
//!   line carrying the exact argv ([`k2_root_proto::rootexec::argv_line`]).
//!   The owner's Allow (a fresh confirm, once) runs exactly that argv
//!   (`permission::actions::sudo_run`, approval `card`, ref = the request).
//!
//! Every request and outcome is one `auth_audit` row (`agent-sudo`): the
//! exact argv line, the agent, the kind and the result. Never stdin, never
//! the output. The owner reads them at `GET /cli/sudo/log`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use k2_core::{log_debug, product_name};
use k2_root_proto::login::{LoginVerb, Status as LoginStatus};
use k2_root_proto::rootexec::{self, Approval, RunRequest, RunResult};
use k2_root_proto::sudo::{self, Invocation, Parsed, Use};
use k2_root_proto::version::{EXEC_MIN_PROTOCOL, LOGIN_MIN_PROTOCOL};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;

pub const RUN: &str = "/cli/sudo/run";
pub const CANCEL: &str = "/cli/sudo/cancel";
pub const WHOAMI: &str = "/cli/sudo/whoami";
pub const LOG: &str = "/cli/sudo/log";
pub const ROUTES: &[&str] = &[RUN, CANCEL, WHOAMI, LOG];
pub const POST_ROUTES: &[&str] = &[RUN, CANCEL];
/// Raw words (32 KiB of argv at most) and up to 64 KiB of stdin, JSON-escaped.
pub const MAX_BODY: usize = 512 * 1024;

/// The `auth_audit` event of every row here.
pub const AUDIT_EVENT: &str = "agent-sudo";
/// The `sudo.run` card's confirm action (`ConfirmAction::SudoRun`).
pub const CONFIRM_ACTION: &str = "sudo-run";

/// A fenced agent's request goes to the `sudo.run` card instead of a
/// refusal. Off: fenced means no root. Not documented anywhere a person
/// reads; the owner's way to give root is to turn the fence off.
pub const FENCED_ONE_OFF_CARD: bool = false;

/// Refusal codes.
pub const NO_ROOT_FENCED: &str = "no_root_fenced";
pub const CWD_IN_FENCED: &str = "cwd_in_fenced_workspace";
/// Any root command but an install, switch off: the `sudo.run` wall.
pub const NEEDS_PERSON: &str = "sudo_needs_person";
/// A command a card can't carry (too long, a control character, or a
/// secret-looking word).
pub const NOT_CARDABLE: &str = "sudo_not_cardable";
pub const NO_ROOT_HELPER: &str = "no_root_helper";

/// The `sudo.run` card's longest argv line.
pub const CARD_ARGV_MAX: usize = 1024;

pub const FENCED_MESSAGE: &str = "This agent is fenced; root is off. To give it root, the owner turns its fence off.";
pub const TEACH_MESSAGE: &str = concat!(
    "Root commands other than package installs need your person's OK. Ask with the line below; when they approve, ",
    product_name!(),
    " runs exactly that command once and gives you its output and exit code."
);
const CARDS_OFF_MESSAGE: &str = "Root commands other than package installs need your person's OK, and permission cards are off for this agent, so it can't be asked for from here.";

/// The one rule for root installs: an agent may install packages as root
/// exactly when its workspace isn't fenced, read now. Used everywhere.
pub fn may_install(ws: &str) -> bool {
    !crate::agent_isolation::is_fenced(ws)
}

// ── the root helper, behind a seam ──────────────────────────────────

/// What the routes need from the root helper (tests swap it).
pub(crate) trait Host: Send + Sync {
    /// `Ok` when the helper offers `namespaces.<ns>` at protocol ≥ 25.
    fn gate(&self, ns: &'static str) -> Result<(), String>;
    fn exec_run(&self, req: &RunRequest) -> Result<RunResult, String>;
    fn exec_stop(&self, id: &str) -> Result<(), String>;
    /// A `login` verb; stdout as text.
    fn login(&self, verb: LoginVerb, stdin: Option<&[u8]>) -> Result<String, String>;
}

struct RealHost;

impl Host for RealHost {
    fn gate(&self, ns: &'static str) -> Result<(), String> {
        if !cfg!(target_os = "linux") {
            return Err(format!("root isn't available to agents on {}", std::env::consts::OS));
        }
        if let Some(e) = crate::root_helper::system_helpers_off() {
            return Err(e);
        }
        let min = if ns == "login" { LOGIN_MIN_PROTOCOL } else { EXEC_MIN_PROTOCOL };
        let st = crate::root_helper::state();
        if !st.usable(min) {
            return Err(format!("this server's root helper is missing or older than protocol {min}"));
        }
        let on = st.version_json.as_ref().and_then(|v| v.pointer(&format!("/namespaces/{ns}"))).and_then(Value::as_bool) == Some(true);
        if on {
            Ok(())
        } else {
            Err(format!("this server's root helper doesn't offer {ns}"))
        }
    }

    fn exec_run(&self, req: &RunRequest) -> Result<RunResult, String> {
        let body = serde_json::to_vec(req).map_err(|e| format!("request: {e}"))?;
        let out = crate::root_helper::call(&["exec".into(), "run".into()], Some(&body))?;
        serde_json::from_slice(&out).map_err(|e| format!("root helper answer: {e}"))
    }

    fn exec_stop(&self, id: &str) -> Result<(), String> {
        crate::root_helper::call(&["exec".into(), "stop".into(), id.into()], None).map(|_| ())
    }

    fn login(&self, verb: LoginVerb, stdin: Option<&[u8]>) -> Result<String, String> {
        let mut argv = vec!["login".to_string()];
        argv.extend(verb.tail());
        crate::root_helper::call_text(&argv, stdin)
    }
}

thread_local! {
    static TEST_HOST: RefCell<Option<Arc<dyn Host>>> = const { RefCell::new(None) };
}

/// The helper in use: the real one, or this thread's test seam.
pub(crate) fn host() -> Arc<dyn Host> {
    if let Some(h) = TEST_HOST.with(|t| t.borrow().clone()) {
        return h;
    }
    Arc::new(RealHost)
}

/// Swap this thread's helper (tests); `None` puts the real one back.
#[cfg(test)]
pub(crate) fn set_host_for_test(h: Option<Arc<dyn Host>>) {
    TEST_HOST.with(|t| *t.borrow_mut() = h);
}

/// `login status`, or `None` without the login verbs.
pub(crate) fn login_status(h: &dyn Host) -> Option<LoginStatus> {
    h.gate("login").ok()?;
    let text = h.login(LoginVerb::Status, None).map_err(|e| log_debug!("[sudo] login status: {e}")).ok()?;
    serde_json::from_str(&text).map_err(|e| log_debug!("[sudo] login status answer: {e}")).ok()
}

/// "Agents can use sudo without a password": `off`, `on` (K5's drop-in) or
/// `on-outside` (only a drop-in K5 didn't write).
pub(crate) fn nopasswd_word(st: Option<&LoginStatus>) -> &'static str {
    match st {
        Some(s) if s.nopasswd => "on",
        Some(s) if !s.nopasswd_outside.is_empty() => "on-outside",
        _ => "off",
    }
}

// ── the cwd rule ────────────────────────────────────────────────────

/// `p` with `.` and `..` resolved by name (for a folder that isn't there).
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `p` with links resolved: the whole path when it exists, else its
/// longest existing ancestor resolved and the rest added by name.
fn canonical(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    let mut base = p.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        let (Some(name), Some(parent)) = (base.file_name().map(|n| n.to_os_string()), base.parent().map(Path::to_path_buf)) else {
            return lexical(p);
        };
        rest.push(name);
        base = parent;
        if let Ok(mut c) = std::fs::canonicalize(&base) {
            for r in rest.iter().rev() {
                c.push(r);
            }
            return lexical(&c);
        }
    }
}

/// The id of a fenced workspace whose folder holds `cwd` (links resolved),
/// if any. A database error answers "yes" (`?`): never read as no fence.
pub fn fenced_workspace_holding(cwd: &str) -> Option<String> {
    let at = canonical(Path::new(cwd));
    let rows: Result<Vec<(String, String)>, rusqlite::Error> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.prepare("SELECT id, path FROM projects WHERE TRIM(isolation_mode) != 'off'").and_then(|mut s| {
            let it = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            it.collect()
        })
    };
    match rows {
        Ok(rows) => rows.into_iter().find(|(_, path)| !path.trim().is_empty() && at.starts_with(canonical(Path::new(path)))).map(|(id, _)| id),
        Err(e) => {
            log_debug!("[sudo] WARN fenced workspaces can't be read ({e}); every cwd is refused");
            Some("?".into())
        }
    }
}

// ── runs in flight (for `cancel`) ───────────────────────────────────

fn running() -> &'static Mutex<HashMap<String, String>> {
    static R: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("the OS random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What one run needs.
pub(crate) struct RunSpec<'a> {
    pub workspace: &'a str,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub stdin: String,
    pub timeout_secs: u32,
    pub approval: Approval,
    pub approval_ref: String,
}

/// Run one root command through the helper (`exec run`), tracked for
/// `cancel` while it runs.
pub(crate) fn exec(h: &dyn Host, s: RunSpec<'_>) -> Result<RunResult, String> {
    let issued = now_secs();
    let req = RunRequest {
        v: rootexec::WIRE_V,
        id: format!("rr_{}", hex(8)),
        argv: s.argv,
        cwd: s.cwd,
        env: s.env,
        stdin: s.stdin,
        timeout_secs: s.timeout_secs.clamp(1, sudo::MAX_TIMEOUT_SECS),
        workspace: s.workspace.to_string(),
        nonce: hex(16),
        issued_at: issued,
        expires_at: issued + 300,
        approval: s.approval,
        approval_ref: s.approval_ref,
    };
    req.check()?;
    running().lock().unwrap_or_else(|p| p.into_inner()).insert(req.id.clone(), s.workspace.to_string());
    let r = h.exec_run(&req);
    running().lock().unwrap_or_else(|p| p.into_inner()).remove(&req.id);
    r
}

// ── audit ───────────────────────────────────────────────────────────

/// One `agent-sudo` row: who, the exact argv line, the kind, the outcome.
/// Never stdin or output.
pub(crate) fn audit(who: &str, outcome: &str, ingress: &str, detail: Value) {
    let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, who, outcome, ingress, "-", "k2-sudo");
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        log_debug!("[sudo] WARN audit row not written: {e}");
    }
}

fn result_json(r: &RunResult, kind: &str, approval: Approval, notices: &[String]) -> Value {
    json!({
        "status": "done",
        "id": r.id,
        "kind": kind,
        "approval": approval.as_str(),
        "exit": r.exit,
        "timedOut": r.timed_out,
        "stopped": r.stopped,
        "stdout": r.stdout,
        "stderr": r.stderr,
        "millis": r.millis,
        "notices": notices,
    })
}

// ── responses ───────────────────────────────────────────────────────

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        502 => "502 Bad Gateway",
        _ => "500 Internal Server Error",
    }
}

fn answer(status: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(status), content_type: "application/json", body: v.to_string() }
}

fn refused(code: &str, message: impl Into<String>) -> CliResponse {
    answer(403, json!({ "status": "refused", "code": code, "message": message.into() }))
}

fn no_helper(why: &str) -> CliResponse {
    answer(409, json!({ "status": "refused", "code": NO_ROOT_HELPER, "message": format!("Root isn't available on this server ({why}).") }))
}

pub fn too_large() -> CliResponse {
    answer(413, json!({ "status": "refused", "code": "too_large", "message": format!("a request here is at most {} KiB", MAX_BODY / 1024) }))
}

fn bad(message: impl Into<String>) -> CliResponse {
    answer(400, json!({ "status": "refused", "code": "usage", "message": message.into() }))
}

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
}

/// Who asks, for these routes.
enum Asker<'a> {
    /// A harness session (an agent).
    Agent { ws: &'a str },
    /// A K2 shell tab: a person typing inside K2 (its workspace's fence
    /// still decides).
    Shell { ws: &'a str },
    /// The owner token (a terminal outside K2).
    Owner,
}

fn asker(who: &Who) -> Option<Asker<'_>> {
    match who {
        Who::Agent { project_id, .. } => Some(Asker::Agent { ws: project_id }),
        Who::Shell { project_id, .. } => Some(Asker::Shell { ws: project_id }),
        Who::Owner => Some(Asker::Owner),
        _ => None,
    }
}

fn handle_of(ws: &str) -> String {
    crate::permission::present::workspace_handle(ws)
}

/// Every `/cli/sudo/*` route. `ingress`: `tcp` or `cell`.
pub fn handle(path: &str, who: &Who, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    if is_post_route(path) && !is_post {
        return answer(405, json!({ "error": "POST required" }));
    }
    let h = host();
    match path {
        RUN => run(h.as_ref(), who, body, ingress),
        CANCEL => cancel(h.as_ref(), who, body),
        WHOAMI => whoami(h.as_ref(), who),
        LOG => log(who, params),
        _ => CliResponse::not_found(),
    }
}

fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

// ── POST /cli/sudo/run ──────────────────────────────────────────────

fn run(h: &dyn Host, who: &Who, body: &[u8], ingress: &str) -> CliResponse {
    let Some(asker) = asker(who) else {
        return refused("forbidden", "an agent session, a K2 shell tab or the owner token");
    };
    let v: Value = match serde_json::from_slice(body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return bad("the body is a JSON object: {\"args\": [...], \"cwd\": \"/abs\"}"),
    };
    let Some(args) = v.get("args").and_then(Value::as_array) else {
        return bad("args: the words after sudo, as a list");
    };
    let args: Vec<String> = match args.iter().map(|a| a.as_str().map(str::to_string)).collect::<Option<Vec<_>>>() {
        Some(a) => a,
        None => return bad("args: every word is a string"),
    };
    let stdin = str_field(&v, "stdin").unwrap_or("").to_string();
    if stdin.len() > sudo::MAX_STDIN || stdin.contains('\0') {
        return bad(format!("stdin is at most {} KiB of text", sudo::MAX_STDIN / 1024));
    }
    let inv = match sudo::parse_sudo(&args) {
        Ok(Parsed::Run(inv)) => inv,
        Ok(local) => return local_answer(h, who, &local),
        Err(r) => return refused(r.code, r.message),
    };
    let cwd = match inv.chdir.as_deref().or_else(|| str_field(&v, "cwd")).unwrap_or("/") {
        c if sudo::abs_path_ok(c) => c.to_string(),
        c => return bad(format!("cwd {c:?} is not an absolute folder")),
    };
    let line = rootexec::argv_line(&inv.argv);
    let (who_user, ws) = match &asker {
        Asker::Agent { ws } => (format!("agent:{}", handle_of(ws)), Some(*ws)),
        Asker::Shell { ws } => (format!("shell:{}", handle_of(ws)), Some(*ws)),
        Asker::Owner => ("owner".to_string(), None),
    };
    let base = json!({ "workspace": ws, "argv": line, "cwd": cwd, "stdinBytes": stdin.len() });
    let row = |outcome: &str, extra: Value| {
        let mut d = base.clone();
        if let (Some(o), Some(e)) = (d.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        audit(&who_user, outcome, ingress, d);
    };

    // The fence, now.
    if let Some(ws) = ws {
        let (folder, fenced) = crate::agent_isolation::workspace_and_fence(ws);
        if folder.is_none() && !fenced {
            row("refused", json!({ "code": "no_workspace" }));
            return refused("no_workspace", "this session's workspace is gone");
        }
        if fenced && !(FENCED_ONE_OFF_CARD && matches!(asker, Asker::Agent { .. })) {
            row("refused", json!({ "code": NO_ROOT_FENCED }));
            return refused(NO_ROOT_FENCED, FENCED_MESSAGE);
        }
        if let Some(held_by) = fenced_workspace_holding(&cwd) {
            row("refused", json!({ "code": CWD_IN_FENCED, "fencedWorkspace": held_by }));
            return refused(CWD_IN_FENCED, "That folder belongs to a fenced agent; root never runs there. Run it from another folder.");
        }
    }

    // A person (a K2 shell tab, the owner token): the real sudo.
    if !matches!(asker, Asker::Agent { .. }) {
        row("passthrough", json!({ "kind": "person" }));
        return answer(200, json!({ "status": "passthrough", "notices": inv.notices }));
    }
    let ws = ws.unwrap_or_default();
    let fenced_card = crate::agent_isolation::is_fenced(ws);

    // "Agents can use sudo without a password".
    if !fenced_card && nopasswd_word(login_status(h).as_ref()) != "off" {
        row("passthrough", json!({ "kind": "switch" }));
        return answer(200, json!({ "status": "passthrough", "notices": inv.notices }));
    }

    if let Err(why) = h.gate("exec") {
        row("refused", json!({ "code": NO_ROOT_HELPER }));
        return no_helper(&why);
    }

    // A package install: no card.
    if let (Use::Install(kind), false) = (sudo::classify(&inv.argv), fenced_card) {
        if !may_install(ws) {
            row("refused", json!({ "code": NO_ROOT_FENCED }));
            return refused(NO_ROOT_FENCED, FENCED_MESSAGE);
        }
        let spec = RunSpec {
            workspace: ws,
            argv: inv.argv.clone(),
            cwd: cwd.clone(),
            env: inv.env.clone(),
            stdin,
            timeout_secs: inv.timeout_secs.unwrap_or(sudo::DEFAULT_TIMEOUT_SECS),
            approval: Approval::Install,
            approval_ref: String::new(),
        };
        return match exec(h, spec) {
            Ok(r) => {
                row("done", json!({ "kind": kind.as_str(), "approval": "install", "id": r.id, "exit": r.exit, "timedOut": r.timed_out, "stopped": r.stopped }));
                answer(200, result_json(&r, kind.as_str(), Approval::Install, &inv.notices))
            }
            Err(e) => {
                let (code, why) = helper_failure(&e);
                row("failed", json!({ "kind": kind.as_str(), "approval": "install", "code": code }));
                answer(502, json!({ "status": "refused", "code": "root_run_failed", "helperCode": code, "message": format!("Nothing ran: {why}.") }))
            }
        };
    }

    // Anything else: the person's OK, on the `sudo.run` card.
    card_refusal(&inv, &cwd, &stdin, ws, row)
}

/// The argv a card carries: `VAR=value` words become `env VAR=value …`.
pub(crate) fn card_argv(inv: &Invocation) -> Vec<String> {
    if inv.env.is_empty() {
        return inv.argv.clone();
    }
    let mut out = vec!["env".to_string()];
    out.extend(inv.env.iter().map(|(n, v)| format!("{n}={v}")));
    out.extend(inv.argv.iter().cloned());
    out
}

/// Why `line` can't go on a card, if it can't.
pub(crate) fn not_cardable_why(line: &str) -> Option<&'static str> {
    if line.chars().count() > CARD_ARGV_MAX {
        Some("This command is too long to go on a card. Put it in a script inside your workspace and ask for that.")
    } else if line.chars().any(char::is_control) {
        Some("This command holds a control character (a newline or a tab), so it can't go on a card.")
    } else if crate::permission::routes::secret_shaped(line) {
        Some("This command holds what looks like a secret, and a secret never goes on a card. Read it from the vault inside a script instead.")
    } else {
        None
    }
}

fn card_refusal(inv: &Invocation, cwd: &str, stdin: &str, ws: &str, row: impl Fn(&str, Value)) -> CliResponse {
    let argv = card_argv(inv);
    let line = rootexec::argv_line(&argv);
    if let Some(why) = not_cardable_why(&line) {
        row("refused", json!({ "code": NOT_CARDABLE }));
        return refused(NOT_CARDABLE, why);
    }
    let mut message = if k2_core::permission::gate::enabled_for(ws) { TEACH_MESSAGE.to_string() } else { CARDS_OFF_MESSAGE.to_string() };
    if !stdin.is_empty() {
        message.push_str(" Text piped in isn't carried: the approved command runs with no input.");
    }
    row("refused", json!({ "code": NEEDS_PERSON, "card": crate::permission::actions::sudo_run::ACTION, "cardArgv": line }));
    answer(
        403,
        json!({
            "status": "refused",
            "code": NEEDS_PERSON,
            "message": message,
            "argv": line,
            "cwd": cwd,
            "notices": inv.notices,
        }),
    )
}

/// A helper refusal as a code and plain words for the agent (lane A: the
/// bare code on stderr, exit 2 or 3). The helper's own text goes only to
/// the daemon log: it can name install steps for the owner.
pub(crate) fn helper_failure(e: &str) -> (&'static str, &'static str) {
    log_debug!("[sudo] root helper: {e}");
    const KNOWN: &[(&str, &str)] = &[
        (rootexec::NOT_AN_INSTALL, "the root helper didn't take it as a package install"),
        (rootexec::NONCE_USED, "the request went stale; ask again"),
        (rootexec::EXPIRED, "the request went stale; ask again"),
        (rootexec::PROGRAM_NOT_FOUND, "that program isn't on this server's root PATH"),
        (rootexec::PROGRAM_NOT_ROOT_OWNED, "that program isn't owned by root, so root won't run it"),
        ("busy", "the root helper is busy; try again in a minute"),
        (rootexec::BAD_REQUEST, "the root helper refused the request"),
    ];
    KNOWN.iter().find(|(c, _)| e.contains(c)).copied().unwrap_or(("root_run_failed", "the root helper didn't run it (the server's log says why)"))
}

fn local_answer(h: &dyn Host, who: &Who, local: &Parsed) -> CliResponse {
    let (word, text) = match local {
        Parsed::Help => (
            "help",
            concat!(
                "sudo here runs one command as root for this agent through ",
                product_name!(),
                ". Package installs run at once; any other command needs a person's OK on a card. A fenced agent has no root. Options: -n, -D <dir>, -T <secs>, -u root."
            )
            .to_string(),
        ),
        Parsed::Version => ("version", format!("{} sudo (root helper protocol {EXEC_MIN_PROTOCOL})", product_name!())),
        Parsed::List => ("list", whoami_text(&whoami_value(h, who))),
        Parsed::Validate => ("validate", "There is no sudo ticket to refresh here: each command is decided on its own.".into()),
        Parsed::Reset => ("reset", String::new()),
        Parsed::Run(_) => unreachable!("a run is not a local answer"),
    };
    answer(200, json!({ "status": "local", "answer": word, "text": text }))
}

// ── POST /cli/sudo/cancel ───────────────────────────────────────────

fn cancel(h: &dyn Host, who: &Who, body: &[u8]) -> CliResponse {
    let Some(asker) = asker(who) else {
        return refused("forbidden", "an agent session, a K2 shell tab or the owner token");
    };
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(id) = str_field(&v, "id").filter(|i| rootexec::run_id_ok(i)) else {
        return bad("id: the run's rr_ id");
    };
    let owner_ws = running().lock().unwrap_or_else(|p| p.into_inner()).get(id).cloned();
    let Some(owner_ws) = owner_ws else {
        return answer(404, json!({ "status": "refused", "code": "not_running", "message": "no such run is running" }));
    };
    let mine = match asker {
        Asker::Agent { ws } | Asker::Shell { ws } => ws == owner_ws,
        Asker::Owner => true,
    };
    if !mine {
        return answer(404, json!({ "status": "refused", "code": "not_running", "message": "no such run is running" }));
    }
    match h.exec_stop(id) {
        Ok(()) => answer(200, json!({ "status": "stopping", "id": id })),
        Err(e) => {
            log_debug!("[sudo] exec stop {id}: {e}");
            answer(502, json!({ "status": "refused", "code": "root_stop_failed", "message": "the root helper didn't stop it" }))
        }
    }
}

// ── GET /cli/sudo/whoami ────────────────────────────────────────────

fn whoami_value(h: &dyn Host, who: &Who) -> Value {
    let (fenced, person) = match asker(who) {
        Some(Asker::Agent { ws }) => (crate::agent_isolation::is_fenced(ws), false),
        Some(Asker::Shell { ws }) => (crate::agent_isolation::is_fenced(ws), true),
        _ => (false, true),
    };
    let helper = h.gate("exec").is_ok();
    let nopasswd = nopasswd_word(login_status(h).as_ref());
    let root = if fenced {
        "none"
    } else if person || nopasswd != "off" {
        "passthrough"
    } else if helper {
        "installs+cards"
    } else {
        "none"
    };
    json!({ "fenced": fenced, "root": root, "nopasswd": nopasswd, "helper": helper })
}

fn whoami_text(v: &Value) -> String {
    match v["root"].as_str().unwrap_or("none") {
        "none" if v["fenced"] == json!(true) => FENCED_MESSAGE.to_string(),
        "none" => "Root isn't available on this server.".to_string(),
        "passthrough" => "Root commands run with the server's own sudo (agents may use sudo without a password).".to_string(),
        _ => "Package installs run as root at once. Any other root command needs your person's OK on a card, once per command.".to_string(),
    }
}

fn whoami(h: &dyn Host, who: &Who) -> CliResponse {
    if asker(who).is_none() && !matches!(who, Who::Login { .. }) {
        return refused("forbidden", "an agent session, a K2 shell tab or a person");
    }
    answer(200, whoami_value(h, who))
}

// ── GET /cli/sudo/log ───────────────────────────────────────────────

fn log(who: &Who, params: &HashMap<String, String>) -> CliResponse {
    if !(who.is_admin() || matches!(who, Who::Shell { .. })) {
        return refused("owner_only", "the owner (or an admin) reads the root log");
    }
    let limit = params.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(k2_core::auth_audit::DEFAULT_TAIL);
    // Read wide, then keep these events.
    match k2_core::auth_audit::tail(k2_core::auth_audit::MAX_TAIL) {
        Ok(rows) => {
            let mut rows: Vec<Value> = rows
                .into_iter()
                .filter(|r| matches!(r.get("event").and_then(Value::as_str), Some(AUDIT_EVENT) | Some(crate::server_login_routes::AUDIT_EVENT)))
                .collect();
            let keep = limit.clamp(1, k2_core::auth_audit::MAX_TAIL);
            if rows.len() > keep {
                rows.drain(..rows.len() - keep);
            }
            answer(200, json!({ "rows": rows }))
        }
        Err(e) => answer(500, json!({ "status": "refused", "code": "audit_unreadable", "message": e })),
    }
}

// ── the card's run (`permission::actions::sudo_run`) ────────────────

/// Why the approved run can't go ahead now (the fence and the cwd rule,
/// read at the click), or `None`.
pub(crate) fn card_blocked(ws: &str, cwd: &str) -> Option<String> {
    let (folder, fenced) = crate::agent_isolation::workspace_and_fence(ws);
    if folder.is_none() && !fenced {
        return Some("the agent's workspace is gone".into());
    }
    if fenced && !FENCED_ONE_OFF_CARD {
        return Some("the agent is fenced now: root is off for it".into());
    }
    if !sudo::abs_path_ok(cwd) {
        return Some(format!("cwd {cwd:?} is not an absolute folder"));
    }
    if fenced_workspace_holding(cwd).is_some() {
        return Some("that folder belongs to a fenced agent; root never runs there".into());
    }
    None
}

/// The confirm prompt's words for a `sudo.run` request (its display id):
/// the agent and the exact command.
pub(crate) fn confirm_text(request: Option<&str>) -> Option<String> {
    let req = crate::permission::store::get_by_display_id(request?).ok()??;
    if req.action != crate::permission::actions::sudo_run::ACTION {
        return None;
    }
    let argv = req.params.get("argv").and_then(Value::as_str)?;
    let cwd = req.params.get("cwd").and_then(Value::as_str).unwrap_or("/");
    Some(format!("run as root for {}: {argv} (in {cwd})", handle_of(&req.workspace_id)))
}

/// Run the card's exact argv once, as the person allowed it (approval
/// `card`, ref = the request). Audited.
pub(crate) fn run_approved(ws: &str, argv: Vec<String>, cwd: &str, request: &str, by: &str) -> Result<RunResult, String> {
    let h = host();
    let line = rootexec::argv_line(&argv);
    let row = |outcome: &str, extra: Value| {
        let mut d = json!({ "workspace": ws, "argv": line, "cwd": cwd, "approval": "card", "ref": request, "allowedBy": by });
        if let (Some(o), Some(e)) = (d.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        audit(&format!("agent:{}", handle_of(ws)), outcome, "card", d);
    };
    if let Some(why) = card_blocked(ws, cwd) {
        row("refused", json!({ "why": why }));
        return Err(why);
    }
    if let Err(why) = h.gate("exec") {
        row("refused", json!({ "code": NO_ROOT_HELPER }));
        return Err(format!("root isn't available on this server ({why})"));
    }
    let spec = RunSpec {
        workspace: ws,
        argv,
        cwd: cwd.to_string(),
        env: Vec::new(),
        stdin: String::new(),
        timeout_secs: sudo::DEFAULT_TIMEOUT_SECS,
        approval: Approval::Card,
        approval_ref: request.to_string(),
    };
    match exec(h.as_ref(), spec) {
        Ok(r) => {
            row("done", json!({ "kind": "card", "id": r.id, "exit": r.exit, "timedOut": r.timed_out, "stopped": r.stopped }));
            Ok(r)
        }
        Err(e) => {
            let (code, why) = helper_failure(&e);
            row("failed", json!({ "kind": "card", "code": code }));
            Err(why.to_string())
        }
    }
}

#[cfg(test)]
#[path = "agent_sudo_tests.rs"]
pub(crate) mod tests;
