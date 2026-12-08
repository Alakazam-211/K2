//! `sudo.run` (0.47.1, agent sudo): the owner runs one exact root command
//! for an unfenced agent, once.
//!
//! An agent's `sudo <command>` that isn't a package install, with "Agents
//! can use sudo without a password" off, is refused at once
//! (`crate::agent_sudo::NEEDS_PERSON`) and the wall below ends it with
//! `Ask with: k5 permission request sudo.run argv=<exact argv> cwd=<dir>`.
//! `argv` is the command as one word in `rootexec::argv_line`'s quoting,
//! read back with the strict `rootexec::parse_argv_line`.
//!
//! - **Who answers:** the owner (the owner token or an Owner login).
//! - **Proof:** a fresh owner confirm like Settings (`sudo-run`, bound to
//!   the request), once; never batched, never "always".
//! - **Apply:** the fence and the cwd rule are read again at the click;
//!   then the root helper runs exactly that argv once (`exec run`, approval
//!   `card`, ref = the request id). The output and the exit code go back
//!   to the agent in the request's result (capped).
//! - **Undo:** none: a command that ran has run.

use k2_core::permission::catalog::{
    ActionSpec, Area, ConfirmAction, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof,
    SettingsRef, Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::{cli_name, product_name};
use k2_root_proto::rootexec::{self, Captured, RunResult};
use k2_vault::HumanProof;
use serde_json::{json, Value};

use super::{Answerer, Applied, Check, Ctx, Registered};

pub(crate) const ACTION: &str = "sudo.run";
pub(crate) const CONFIRM: &str = crate::agent_sudo::CONFIRM_ACTION;

/// The most of each stream the agent's result carries.
pub(crate) const RESULT_STREAM_MAX: usize = 1500;

pub(crate) static SUDO_RUN: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Box,
    params: &[
        ParamSpec { key: "argv", kind: ParamKind::Text, required: true, list: false, choices: &[] },
        ParamSpec { key: "cwd", kind: ParamKind::Text, required: false, list: false, choices: &[] },
    ],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::SettingsConfirm { action: ConfirmAction::SudoRun },
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "A root command",
        what_changes: "Run this command as root on this server, once: {argv}",
        consequences: concat!(
            "In {cwd}, for {ws}. Root can change anything on this server. ",
            product_name!(),
            " runs exactly this command once and gives {ws} its output and exit code; nothing else runs as root. ",
            "To let {ws} use sudo by itself, turn on \"Agents can use sudo without a password\" in Settings → General."
        ),
        scope: "this server",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "general", path: concat!(cli_name!(), " server-login agents-nopasswd on (Settings → General)") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: crate::agent_sudo::NEEDS_PERSON },
        route_prefix: crate::agent_sudo::RUN,
        method: WallMethod::Post,
        params: &[("argv", ParamFrom::Response("/argv")), ("cwd", ParamFrom::Response("/cwd"))],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

fn text<'a>(ctx: &'a Ctx, key: &str) -> Option<&'a str> {
    ctx.params.get(key).and_then(Value::as_str)
}

/// The card's argv and cwd, read strictly.
pub(crate) fn ask_of(ctx: &Ctx) -> Result<(Vec<String>, String), String> {
    let line = text(ctx, "argv").ok_or("argv= is the command, quoted as the refusal printed it")?;
    // A card shows printable ASCII only (12-08): what the person reads is
    // byte for byte what runs (no look-alike, invisible or reordering
    // character). The ask runs this check too, so it refuses at both.
    if !k2_root_proto::sudo::card_text_ok(line) {
        return Err("argv= holds a character outside plain ASCII, so it can't go on a card".into());
    }
    let argv = rootexec::parse_argv_line(line).ok_or("argv= is not a command as the refusal printed it: copy the Ask-with line exactly")?;
    k2_root_proto::sudo::check_argv(&argv).map_err(|r| r.message)?;
    let cwd = text(ctx, "cwd").unwrap_or("/").to_string();
    if !k2_root_proto::sudo::abs_path_ok(&cwd) || !k2_root_proto::sudo::card_text_ok(&cwd) {
        return Err(format!("cwd={cwd} is not an absolute folder in plain ASCII"));
    }
    Ok((argv, cwd))
}

/// At the ask (after its check passed): the folder's device and inode, kept
/// for the click ([`crate::agent_sudo::remember_asked_folder`]). A folder
/// that isn't there can't be asked in.
pub(crate) fn ask_folder(ctx: &Ctx) -> Result<(u64, u64), String> {
    let (_, cwd) = ask_of(ctx)?;
    crate::agent_sudo::real_path(&cwd)
        .and_then(|real| crate::agent_sudo::folder_ident(&real))
        .ok_or_else(|| format!("cwd={cwd} is not a folder on this server"))
}

/// The card's words: the cwd shown as `/` when the ask named none.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ACTION {
        return None;
    }
    let mut out = ctx.clone();
    if text(ctx, "cwd").is_none() {
        out.params.insert("cwd".into(), json!("/"));
    }
    Some(out)
}

/// The Tickets / inbox notice for a `sudo.run` card: who asks, and that the
/// exact command is on the card. Never the argv or the folder (agent words;
/// a ticket draws markdown). `None` for any other action.
pub(crate) fn notice_text(req: &k2_core::permission::request::PermissionRequest, agent: &str, addr: &str) -> Option<(String, String)> {
    if req.action != ACTION {
        return None;
    }
    let ws = crate::permission::present::workspace_handle(&req.workspace_id);
    let title = format!("{agent} asks to run a root command");
    let body = format!(
        "{agent} (workspace {ws}) asks to run one command as root on this server. Request {} waits for the owner: \
         read the exact command and Allow or Deny it on the card in {addr}'s Thread (or under Waiting on you).",
        req.display_id()
    );
    Some((title, body))
}

fn check(ctx: &Ctx) -> Check {
    let (argv, cwd) = match ask_of(ctx) {
        Ok(a) => a,
        Err(e) => return Check::Moved(e),
    };
    if let Some(why) = crate::agent_sudo::card_blocked(&ctx.workspace_id, &argv, &cwd) {
        return Check::Unavailable { code: "not_available", why };
    }
    if let Err(why) = crate::agent_sudo::host().gate("exec") {
        return Check::Unavailable { code: "not_available", why: format!("root isn't available on this server ({why})") };
    }
    Check::Needed
}

fn stream(name: &str, c: &Captured) -> String {
    let mut s = c.head.clone();
    if c.dropped > 0 || !c.tail.is_empty() {
        s.push_str(&format!("\n[… {} bytes left out …]\n{}", c.dropped, c.tail));
    }
    let t = s.trim_end();
    if t.is_empty() {
        return String::new();
    }
    let n = t.chars().count();
    let kept: String = if n > RESULT_STREAM_MAX {
        let skip = n - RESULT_STREAM_MAX;
        format!("[… first {skip} characters left out …]{}", t.chars().skip(skip).collect::<String>())
    } else {
        t.to_string()
    };
    format!("\n{name}:\n{kept}")
}

/// What the agent reads: the exit, then the end of each stream.
pub(crate) fn result_text(line: &str, r: &RunResult) -> String {
    let how = match (r.exit, r.timed_out, r.stopped) {
        (_, true, _) => "it hit its time limit and was stopped".to_string(),
        (_, _, true) => "it was stopped".to_string(),
        (Some(c), _, _) => format!("exit code {c}"),
        (None, _, _) => "it was killed".to_string(),
    };
    format!("Ran as root once: {line} ({how}).{}{}", stream("stdout", &r.stdout), stream("stderr", &r.stderr))
}

fn apply(ctx: &Ctx, who: &Answerer, token: Option<&str>) -> Applied {
    let (argv, cwd) = match ask_of(ctx) {
        Ok(a) => a,
        Err(e) => return Applied::Refused { code: "bad_params".into(), message: e },
    };
    let owner = match who {
        // A K5 Admin Agent never runs a root command (C-4.3): a person answers.
        Answerer::AdminAgent(_) => return crate::admin_agent::person_only_applied(),
        Answerer::OwnerToken => true,
        Answerer::Login { role, .. } => matches!(k2_core::connect_users::Role::parse_wire(role), Ok(k2_core::connect_users::Role::Owner)),
    };
    if !owner {
        return Applied::Refused { code: super::chat_cards::OWNER_IN_PERSON.into(), message: "only the server's owner runs a root command for an agent".into() };
    }
    let Some(token) = token else {
        return Applied::Refused { code: "vault_confirm_required".into(), message: "confirm it's you first".into() };
    };
    let Some(request) = super::super::answer::current_request() else {
        return Applied::Refused { code: "failed".into(), message: "no request is being answered".into() };
    };
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => return Applied::Refused { code: e.code.into(), message: e.hint },
    };
    match vault.confirm.take(token, CONFIRM, Some(&request), &who.stamp()) {
        Ok(HumanProof::Confirmed { .. }) => {}
        Ok(HumanProof::None) => return Applied::Refused { code: "vault_confirm_required".into(), message: "confirm again".into() },
        Err(e) => return Applied::Refused { code: e.code.into(), message: e.hint },
    }
    let line = rootexec::argv_line(&argv);
    match crate::agent_sudo::run_approved(&ctx.workspace_id, argv, &cwd, &request, &who.stamp()) {
        Ok(r) => Applied::Done { message: result_text(&line, &r) },
        Err(why) => Applied::Refused { code: "not_run".into(), message: format!("Nothing ran: {why}.") },
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &SUDO_RUN, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "sudo_run_tests.rs"]
mod tests;
