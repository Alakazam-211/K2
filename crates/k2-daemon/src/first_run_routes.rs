//! `/cli/first-run/*`: the setup checklist (prd-setup-checklist-v1 C1;
//! the daemon–app contract is `setup-checklist-contract.md`).
//! `k2_core::first_run` holds the rows and the store.
//!
//! | Method | Path | Body | Answer |
//! |---|---|---|---|
//! | GET  | `/cli/first-run/status` | | `{enabled, hidden, finished, rows[{id, state, opens, note?}]}` |
//! | POST | `/cli/first-run/hide` | | the same body |
//! | POST | `/cli/first-run/show` | | the same body (hidden, finished and skips cleared) |
//! | POST | `/cli/first-run/skip` | `{"row": "<id>"}` | the same body |
//! | POST | `/cli/first-run/offer/dismiss` | `{offer?}` | the same body ("Not now" on Meet Kessel, per person; `{"offer": "agent_reports"}`: "Ask me later" on the agent-reports card, the row's skip) |
//! | POST | `/cli/first-run/kessel` | `{tool?, name?, handle?, focusGroup?, bypassConsent?}` | `{workspaceId, name, path, focusGroupId, bypassConsent?, …}` |
//! | POST | `/cli/first-run/chief-of-staff/start` | | `{workspaceId}` |
//! | POST | `/cli/first-run/chief-of-staff` | `{name, about, tool, focusGroup?}` | `{workspaceId, name, path, focusGroupId, …}` |
//! | POST | `/cli/first-run/restart` | `{kessel?: bool}` | the status body (Settings → Getting started's "Start setup again") |
//! | POST | `/cli/first-run/kessel/welcome` | | `{workspaceId, sent: true}` |
//! | POST | `/cli/first-run/tour` | `{tour, step}` | the status body (a guided tour started, or at `step`) |
//! | POST | `/cli/first-run/tour/stop` | `{tour, step}` | the status body ("Stop tour" at `step`) |
//! | POST | `/cli/first-run/tour/finish` | `{tour}` | the status body (the tour taken to the end) |
//!
//! **Guided tours** (plan-guided-tours-v1, 0.47.1). The status's `tours`
//! are `k2_core::first_run`'s: not rows, never part of `finished`. The
//! three tour routes are a person's at the Member floor, like `skip`: the
//! person is the credential's, never the body's. `tour` is one of
//! `tour_hello`, `tour_app`, `tour_workspace`, `tour_make_agent`, and
//! `step` a whole number from 0 to 64 (the step's own number in the app);
//! anything else is 400 `unknown_tour` or `usage`. Tours are open whatever
//! the setup list's switch (they replay from Settings → Getting started).
//! `tour_workspace` waits for a workspace, and so does `tour_hello` once an
//! AI tool is signed in: until then they are 400 `tour_not_available`,
//! though one the person started can still be stopped and finished. Each sends
//! `first_run_changed` to that person only. Agents can't start or finish
//! a tour (the passport denylist), and `k2 setup` says nothing about them.
//!
//! **Settings → Getting started** (plan-getting-started-settings-v1). The
//! status also carries `kesselFirstRun` and `kesselSeat` whatever the switch.
//! `restart` is a person's at the Member floor:
//! - the owner token, an Owner or an Admin: turns the owner's
//!   `setupChecklist` on (and `kesselFirstRun` with `kessel: true`) through
//!   the settings write, so `first_run_changed` and the settings frame go out
//!   as for any write, with one Access Audit line per switch naming who
//!   (an Admin may turn these two on here, though the settings write keeps
//!   them the Owner's); then their own list starts again
//!   ([`first_run::Action::Restart`]: `show`, and the "Not now" on Meet
//!   Kessel cleared);
//! - a Member: the same for their own list while the setup list is on.
//!   While it's off they can't turn it on, so the owner is asked: a ticket
//!   assigned to the owner on the owner notices' workspace (Owners and
//!   Admins see it), "<member> asks to turn on the setup list", with one
//!   option, "Start setup again"; one open ticket per Member (a second press
//!   says so). The answer is 403 `role_required` with `asked: {ticketId,
//!   already}`. When the owner token, an Owner or an Admin picks that option
//!   or marks the ticket Resolved ([`after_ticket_write`]), the list goes on,
//!   that Member's setup starts again and the ticket closes with a note.
//!
//! `kessel/welcome` is Admin's: Kessel's template hello again, re-rendered
//! from its template lock (`lock::replay_hello`), sent the way a first start
//! sends it (Kessel is started if it isn't running), `hello_sent_at` moved.
//! It never makes, re-hires or changes Kessel: its notes, chats, permissions
//! and Chief of Staff stay. 404 `no_kessel` when the server has none. It
//! isn't behind `kesselFirstRun`: it replays a Kessel that exists.
//!
//! **Agent reports** (plan-agent-reports-opt-in-app-v1). The status's
//! `agent_reports` row and `offers` are `k2_core::first_run`'s. "Ask me
//! later" on its card is `offer/dismiss` with `{"offer": "agent_reports"}`,
//! stored as the row's skip (so a Member, who has no such row, gets 400
//! `unknown_row`), and it works whatever `kesselFirstRun` says. A person's
//! answer goes to `/cli/product-feedback/settings`, which tells every
//! socket to re-read the list.
//!
//! **Kessel at first run** (prd-setup-checklist-v1 §10, `kessel-first-run-contract.md`):
//! the last four answer 404 `kessel_first_run_off` while the owner's
//! `kesselFirstRun` switch is off (`offer/dismiss` only for Meet Kessel). `kessel` and `chief-of-staff/start` are a
//! person's at the Admin floor (the owner token, an Owner or an Admin);
//! `chief-of-staff` is the one agent-callable route here, honoured only for
//! **Kessel's own pinned chat**: its passport's workspace is the seat's and its
//! map key is the canonical one (the same check as `k2 agent refresh`), so
//! another agent, Kessel's sidecar, a shell tab, a login, an API key and the
//! owner token are refused ([`handle_chief_of_staff`]). The rest of the
//! family stays on the passport denylist.
//!
//! **Who.** A person only: the owner token or a Connect login at the
//! Member floor (`route_policy`), resolved to the person key from the
//! credential, never the body (`homes_routes::resolve_person`: the owner
//! token and the logins the owner linked are `owner`; a reserved-name
//! login is nobody). Agent passports are on the denylist
//! (`session_token`, `/cli/first-run/`), app passes and API keys fail
//! `validate_session`, and a Voice & Chat only login is refused by the
//! Member floor. The GET chain (an agent's cell socket) refuses as a belt.
//!
//! **Focus groups.** `focusGroup` (a group's id, or its name) puts the new
//! agent in that group, the way `k2 agent hire --focus-group` and Add
//! Workspace do (`db_ops::focus_groups_assign_project`). It is checked
//! before anything is made: no such group is 400 `unknown_focus_group` and
//! nothing is made. The Chief of Staff joins Kessel's group when it's left out.
//!
//! **Text.** `?format=text` on any of them: on a 200, the plain lines
//! `k2 setup` prints (`k2_core::first_run_text`), so the CLI needs no
//! python3; refusals stay JSON either way.
//!
//! **Frames.** `first_run_changed` to that person's sockets on hide, show,
//! skip, dismiss and finish; to everyone when Kessel or the Chief of Staff is
//! made (with `projects_changed`).

use k2_core::{cli_name, product_name};
use k2_core::first_run::{self, Action, Viewer};
use k2_core::notify_prefs::People;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::homes_routes::PersonRefusal;
use crate::notify_routes::Actor;
use crate::session_events::SessionEvent;
use k2_core::brand::CLI_NAME;
/// The server's own agent as this brand names it in what a person reads
/// (`agent.server_name`, `kesselDefaults.name`): Kessel in ours. Its verbs
/// and codes (`setup kessel`, `kessel_exists`) are names and stay.
use k2_core::orchestrator::DEFAULT_NAME as AGENT;

pub const STATUS_PATH: &str = "/cli/first-run/status";
pub const HIDE_PATH: &str = "/cli/first-run/hide";
pub const SHOW_PATH: &str = "/cli/first-run/show";
pub const SKIP_PATH: &str = "/cli/first-run/skip";
pub const OFFER_DISMISS_PATH: &str = "/cli/first-run/offer/dismiss";
pub const KESSEL_PATH: &str = "/cli/first-run/kessel";
pub const COS_START_PATH: &str = "/cli/first-run/chief-of-staff/start";
pub const COS_PATH: &str = "/cli/first-run/chief-of-staff";
pub const RESTART_PATH: &str = "/cli/first-run/restart";
pub const KESSEL_WELCOME_PATH: &str = "/cli/first-run/kessel/welcome";
pub const TOUR_PATH: &str = "/cli/first-run/tour";
pub const TOUR_STOP_PATH: &str = "/cli/first-run/tour/stop";
pub const TOUR_FINISH_PATH: &str = "/cli/first-run/tour/finish";

/// The one option on a Member's ask, and what saying yes to it picks.
pub const START_AGAIN: &str = "Start setup again";

/// A Member's ask's title, after their name.
pub const ASK_TITLE_TAIL: &str = " asks to turn on the setup list";

/// What `chief-of-staff/start` posts into Kessel's Thread, as the person.
pub const COS_START_TEXT: &str = "Let's hire my Chief of Staff.";

/// The longest name a Kessel or Chief of Staff may get.
pub const MAX_NAME: usize = 64;

/// Body cap for the POSTs (`{"row": "<id>"}` or a tour's `{tour, step}`).
pub const MAX_BODY: usize = 4 * 1024;

pub fn is_route(path: &str) -> bool {
    matches!(
        path,
        STATUS_PATH
            | HIDE_PATH
            | SHOW_PATH
            | SKIP_PATH
            | OFFER_DISMISS_PATH
            | KESSEL_PATH
            | COS_START_PATH
            | COS_PATH
            | RESTART_PATH
            | KESSEL_WELCOME_PATH
            | TOUR_PATH
            | TOUR_STOP_PATH
            | TOUR_FINISH_PATH
    )
}

pub fn is_post_only(path: &str) -> bool {
    matches!(
        path,
        HIDE_PATH
            | SHOW_PATH
            | SKIP_PATH
            | OFFER_DISMISS_PATH
            | KESSEL_PATH
            | COS_START_PATH
            | COS_PATH
            | RESTART_PATH
            | KESSEL_WELCOME_PATH
            | TOUR_PATH
            | TOUR_STOP_PATH
            | TOUR_FINISH_PATH
    )
}

/// The Kessel routes, which answer 404 while `kesselFirstRun` is off.
pub fn is_kessel_route(path: &str) -> bool {
    matches!(path, OFFER_DISMISS_PATH | KESSEL_PATH | COS_START_PATH | COS_PATH)
}

fn error(status: &'static str, code: &str, hint: impl std::fmt::Display) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint.to_string() } }).to_string(),
    }
}

/// 403 for anything that is not a person.
pub fn not_a_person() -> CliResponse {
    error(
        "403 Forbidden",
        "first_run_person_only",
        "the setup list belongs to a person: sign in with your own login (agents, app passes and API keys have none)",
    )
}

/// GET chain door (`cli::dispatch`): never served there.
pub fn refuse_outside_person_arm(path: &str, is_post: bool) -> Option<CliResponse> {
    if !is_route(path) {
        return None;
    }
    if is_post_only(path) && !is_post {
        return Some(CliResponse::method_not_allowed());
    }
    Some(not_a_person())
}

/// Tell `person`'s sockets (every socket when `None`) to re-read
/// `GET /cli/first-run/status`.
pub fn emit_changed(person: Option<String>) {
    let _ = crate::session_events::emit(SessionEvent::FirstRunChanged { person });
}

fn person_for(actor: &Actor) -> Result<String, CliResponse> {
    crate::homes_routes::resolve_person(actor).map_err(|r| match r {
        PersonRefusal::NoLogin => not_a_person(),
        PersonRefusal::Store(e) => error("500 Internal Server Error", "store", e),
        PersonRefusal::Reserved => error(
            "403 Forbidden",
            "first_run_person_only",
            concat!("this login's name is one ", product_name!(), " uses for the server's owner and its agents, so it has no setup list; the owner can remove it in Settings → Admin Access and add the person under another name"),
        ),
    })
}

fn viewer_for(actor: &Actor) -> Result<Viewer, CliResponse> {
    if actor.owner_token {
        return Ok(Viewer::OwnerToken);
    }
    match k2_core::connect_users::role_for_user(&actor.login) {
        // The Member floor already refused it; a belt for any other door.
        Some(k2_core::connect_users::Role::VoiceChat) => {
            Err(error("403 Forbidden", "role_required", "the setup list needs a Member, Admin or Owner login"))
        }
        Some(role) => Ok(Viewer::Login(role)),
        None => Err(not_a_person()),
    }
}

/// Which offer `offer/dismiss` names: none (an empty body, `{}`, or
/// `meet_kessel`) is Meet Kessel's, as before the agent-reports card.
fn dismissed_offer(body: &[u8]) -> Result<&'static str, CliResponse> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(first_run::OFFER_MEET_KESSEL);
    }
    let usage = || {
        error(
            "400 Bad Request",
            "usage",
            format!("send {{}} or {{\"offer\": \"{}\" or \"{}\"}}", first_run::OFFER_MEET_KESSEL, first_run::AGENT_REPORTS),
        )
    };
    let v: Value = serde_json::from_slice(body).map_err(|_| usage())?;
    match v.get("offer") {
        None | Some(Value::Null) => Ok(first_run::OFFER_MEET_KESSEL),
        Some(Value::String(o)) if o.trim() == first_run::OFFER_MEET_KESSEL => Ok(first_run::OFFER_MEET_KESSEL),
        Some(Value::String(o)) if o.trim() == first_run::AGENT_REPORTS => Ok(first_run::AGENT_REPORTS),
        Some(_) => Err(usage()),
    }
}

/// A tour route's body: `{tour, step}` (`{tour}` for finish), checked
/// before anything is read or written.
fn tour_action(path: &str, body: &[u8]) -> Result<Action, CliResponse> {
    let shape = if path == TOUR_FINISH_PATH { "{\"tour\": \"<id>\"}" } else { "{\"tour\": \"<id>\", \"step\": <0 to 64>}" };
    let usage = |why: &str| error("400 Bad Request", "usage", format!("send {shape}: {why}"));
    let v: Value = serde_json::from_slice(body).map_err(|_| usage("the body is not JSON"))?;
    let tour = v.get("tour").and_then(Value::as_str).ok_or_else(|| usage("tour is missing or not a string"))?;
    let tour = first_run::tour_id(tour).map_err(|e| error("400 Bad Request", "unknown_tour", e))?.to_string();
    if path == TOUR_FINISH_PATH {
        return Ok(Action::TourFinish { tour });
    }
    let step = v
        .get("step")
        .and_then(Value::as_u64)
        .filter(|n| *n <= u64::from(first_run::MAX_TOUR_STEP))
        .ok_or_else(|| usage(&format!("step is a whole number from 0 to {}", first_run::MAX_TOUR_STEP)))?;
    let step = u32::try_from(step).map_err(|_| usage("step is too large"))?;
    Ok(if path == TOUR_STOP_PATH { Action::TourStop { tour, step } } else { Action::TourStep { tour, step } })
}

fn action_for(path: &str, body: &[u8]) -> Result<Option<Action>, CliResponse> {
    Ok(match path {
        STATUS_PATH => None,
        HIDE_PATH => Some(Action::Hide),
        SHOW_PATH => Some(Action::Show),
        // "Ask me later" on the agent-reports card is that row's skip.
        OFFER_DISMISS_PATH => match dismissed_offer(body)? {
            first_run::AGENT_REPORTS => Some(Action::Skip(first_run::AGENT_REPORTS.to_string())),
            _ => Some(Action::DismissOffer),
        },
        SKIP_PATH => {
            let v: Value = serde_json::from_slice(body)
                .map_err(|e| error("400 Bad Request", "usage", format!("send {{\"row\": \"<id>\"}}: {e}")))?;
            let row = v
                .get("row")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .ok_or_else(|| error("400 Bad Request", "usage", "send {\"row\": \"<id>\"}"))?;
            Some(Action::Skip(row.to_string()))
        }
        TOUR_PATH | TOUR_STOP_PATH | TOUR_FINISH_PATH => Some(tour_action(path, body)?),
        _ => return Err(CliResponse::not_found()),
    })
}

/// `format=text` in a request's query: answer `k2 setup`'s plain lines.
pub fn wants_text(query: &str) -> bool {
    query.split('&').any(|kv| kv == "format=text")
}

/// Handle one `/cli/first-run/*` request for `actor` (the dispatcher's
/// person arm already resolved the credential), as JSON.
pub fn handle(is_post: bool, path: &str, body: &[u8], actor: &Actor) -> CliResponse {
    handle_as(is_post, path, body, actor, false)
}

/// [`handle`], answering a 200 as `k2 setup`'s plain lines when `text`.
pub fn handle_as(is_post: bool, path: &str, body: &[u8], actor: &Actor, text: bool) -> CliResponse {
    if !is_route(path) {
        return CliResponse::not_found();
    }
    if is_post_only(path) != is_post {
        return CliResponse::method_not_allowed();
    }
    // offer/dismiss: which offer first. A body that names none we know is
    // 400 usage whatever the switches; agent_reports isn't Kessel's.
    let mut agent_reports_dismiss = false;
    if path == OFFER_DISMISS_PATH {
        match dismissed_offer(body) {
            Ok(o) => agent_reports_dismiss = o == first_run::AGENT_REPORTS,
            Err(r) => return r,
        }
    }
    if is_kessel_route(path) && !agent_reports_dismiss && !k2_core::app_settings::load().kessel_first_run {
        return kessel_off();
    }
    if path == COS_PATH {
        // A person (or the owner token) on the seat-only route.
        return kessel_session_only(&format!("this step is {AGENT}'s: ask {AGENT} on its Thread to hire your Chief of Staff (the setup list's row starts it)"));
    }
    let person = match person_for(actor) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let viewer = match viewer_for(actor) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if path == KESSEL_PATH || path == COS_START_PATH {
        if !manages(viewer) {
            return error("403 Forbidden", "role_required", format!("making {AGENT} needs the owner, an Owner or an Admin login"));
        }
        return if path == KESSEL_PATH { handle_kessel(body, actor, text) } else { handle_cos_start(actor) };
    }
    if path == KESSEL_WELCOME_PATH {
        if !manages(viewer) {
            return error("403 Forbidden", "role_required", format!("starting {AGENT}'s welcome again needs the owner, an Owner or an Admin login"));
        }
        return handle_kessel_welcome(actor, text);
    }
    if path == RESTART_PATH {
        return handle_restart(body, actor, person, viewer, text);
    }
    let action = match action_for(path, body) {
        Ok(a) => a,
        Err(r) => return r,
    };
    status_answer(person, viewer, actor, action, text)
}

/// The owner token, an Owner or an Admin login.
fn manages(viewer: Viewer) -> bool {
    matches!(viewer, Viewer::OwnerToken | Viewer::Login(k2_core::connect_users::Role::Admin | k2_core::connect_users::Role::Owner))
}

/// The status for `person` after `action` (none: a read), as JSON or
/// `k2 setup`'s lines; `first_run_changed` to them when it changed.
fn status_answer(person: String, viewer: Viewer, actor: &Actor, action: Option<Action>, text: bool) -> CliResponse {
    let people = match People::load() {
        Ok(p) => p,
        Err(e) => return error("500 Internal Server Error", "store", e),
    };
    let settings = k2_core::app_settings::load();
    let now = chrono::Utc::now().timestamp();
    let result = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let facts = match first_run::load_facts(&conn, &people, &settings, &person) {
            Ok(f) => f,
            Err(e) => return error("500 Internal Server Error", "store", e),
        };
        match &action {
            None => first_run::status_on(&conn, &people, &person, viewer, &facts, settings.setup_checklist, now),
            Some(a) => {
                first_run::apply_on(&conn, &people, &person, viewer, &facts, settings.setup_checklist, a, now)
            }
        }
    };
    let status = match result {
        Ok(s) => s,
        Err(first_run::Error::UnknownRow(row)) => {
            return error(
                "400 Bad Request",
                "unknown_row",
                format!("{row:?} is not a row on your setup list ({CLI_NAME} setup shows them)"),
            )
        }
        Err(e @ (first_run::Error::UnknownTour(_) | first_run::Error::BadTourStep(_))) => {
            return error("400 Bad Request", if matches!(e, first_run::Error::UnknownTour(_)) { "unknown_tour" } else { "usage" }, e)
        }
        Err(e @ first_run::Error::TourNotAvailable(_)) => {
            return error(
                "400 Bad Request",
                "tour_not_available",
                format!("{e}: it opens once there is a workspace"),
            )
        }
        Err(first_run::Error::Store(e)) => return error("500 Internal Server Error", "store", e),
    };
    if action.is_some() || status.newly_finished {
        emit_changed(Some(person));
    }
    if text {
        return CliResponse::ok_text(k2_core::first_run_text::render_text(&status));
    }
    // 0.47.5: whether the Kessel sheet's "manage your other agents'
    // permissions" line can be confirmed by this person here, so the sheet
    // says so up front instead of asking for a check nobody can give.
    let admin_confirm = if status.kessel.is_some() { kessel_admin_confirm(actor) } else { None };
    let Some(available) = admin_confirm else {
        return match serde_json::to_string(&status) {
            Ok(body) => CliResponse::ok_json(body),
            Err(e) => error("500 Internal Server Error", "serialize", e),
        };
    };
    match serde_json::to_value(&status) {
        Ok(Value::Object(mut o)) => {
            o.insert("kesselAdminConfirm".into(), json!(if available { "available" } else { "none" }));
            CliResponse::ok_json(Value::Object(o).to_string())
        }
        Ok(_) => error("500 Internal Server Error", "serialize", "the status isn't an object"),
        Err(e) => error("500 Internal Server Error", "serialize", e),
    }
}

/// [`crate::admin_agent::routes::kessel_confirm_available`] for `actor`:
/// `None` when the line isn't theirs (or the build doesn't take it).
fn kessel_admin_confirm(actor: &Actor) -> Option<bool> {
    let caller = if actor.owner_token {
        crate::sidecar_routes::Caller::Owner
    } else {
        crate::sidecar_routes::Caller::Login { username: actor.login.clone() }
    };
    crate::admin_agent::routes::kessel_confirm_available(&caller)
}

// ── Settings → Getting started (plan-getting-started-settings-v1) ──────

/// One Member's ask filed at a time, so "one open ticket per Member" holds.
static ASK_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Who did it, as the Access Audit and the settings write name them.
fn by_label(actor: &Actor) -> String {
    if actor.owner_token {
        "owner-token".to_string()
    } else {
        format!("user:{}", actor.login)
    }
}

/// `POST /cli/first-run/restart {kessel?}` (module docs).
fn handle_restart(body: &[u8], actor: &Actor, person: String, viewer: Viewer, text: bool) -> CliResponse {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let kessel = match v.get("kessel") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return error("400 Bad Request", "usage", "kessel is true or false"),
    };
    let settings = k2_core::app_settings::load();
    if manages(viewer) {
        let mut keys: Vec<&'static str> = Vec::new();
        if !settings.setup_checklist {
            keys.push("setupChecklist");
        }
        if kessel && !settings.kessel_first_run {
            keys.push("kesselFirstRun");
        }
        if let Err(r) = turn_on(&keys, actor) {
            return r;
        }
    } else {
        if kessel && !settings.kessel_first_run {
            return error("403 Forbidden", "role_required", format!("turning {AGENT} on needs the owner, an Owner or an Admin login"));
        }
        if !settings.setup_checklist {
            return ask_the_owner(actor);
        }
    }
    status_answer(person, viewer, actor, Some(Action::Restart), text)
}

/// Turn the owner's setup switches on through the settings write as the
/// caller (the same path as any write: `first_run_changed`, the settings
/// frame, and the `first-run-switch` audit line naming who). Only these
/// keys, only `true`: an Admin passes the settings write's narrow
/// allowance for exactly that, and nothing else of the body reaches it.
fn turn_on(keys: &[&'static str], actor: &Actor) -> Result<(), CliResponse> {
    if keys.is_empty() {
        return Ok(());
    }
    use crate::settings_routes::SettingsActor;
    let who = if actor.owner_token {
        SettingsActor::Owner
    } else {
        match k2_core::connect_users::role_for_user(&actor.login) {
            Some(k2_core::connect_users::Role::Owner) => SettingsActor::Owner,
            Some(k2_core::connect_users::Role::Admin) => SettingsActor::Admin,
            _ => return Err(error("403 Forbidden", "role_required", "turning the setup list on needs the owner, an Owner or an Admin login")),
        }
    };
    let partial: serde_json::Map<String, Value> = keys.iter().map(|k| ((*k).to_string(), Value::Bool(true))).collect();
    let r = crate::settings_routes::handle_settings_update_as(Value::Object(partial).to_string().as_bytes(), who, &by_label(actor));
    if !r.status.starts_with('2') {
        return Err(r);
    }
    Ok(())
}

/// Who may pick each option of a ticket on the owner notices' workspace,
/// for the Tickets UI (`optionRoles` on `feedback/show`): a Member's ask's
/// "Start setup again" is the owner's and an Admin's. `None` for every
/// other ticket, whose options stay hidden there as before.
pub fn option_roles(item: &k2_core::feedback::FeedbackItem) -> Option<Value> {
    is_setup_ask(item).then(|| json!({ START_AGAIN: ["owner", "admin"] }))
}

/// The audit sentinel the owner's notices are filed on: Owners and Admins
/// see its tickets, a Member never does.
fn ask_workspace() -> &'static str {
    k2_core::db::AUDIT_SENTINEL_IDS[0]
}

/// A Member's ask (module docs): the ticket's place, kind, title and option.
pub fn is_setup_ask(item: &k2_core::feedback::FeedbackItem) -> bool {
    item.project_id == ask_workspace()
        && item.kind == "question"
        && item.title.ends_with(ASK_TITLE_TAIL)
        && item.options.as_deref() == Some(&[START_AGAIN.to_string()][..])
}

/// `login`'s ask still open (waiting, answered or under discussion).
fn open_ask(login: &str) -> Result<Option<k2_core::feedback::FeedbackItem>, String> {
    let items = k2_core::feedback::list_for_project(ask_workspace(), &k2_core::feedback::ListFilter::Open)?;
    Ok(items.into_iter().find(|i| is_setup_ask(i) && i.agent_name == login))
}

/// What the ticket says, for the owner or an admin.
fn ask_body(name: &str) -> String {
    format!(
        "{name} pressed Start setup again in Settings → Getting started, but the setup list is off on this server, \
         and only the owner or an admin can turn it on.\n\n\
         Start setup again turns the setup list on for everyone here and starts {name}'s setup again. \
         Marking this ticket Resolved does the same; Dismissed leaves the list off."
    )
}

/// A Member pressed Start setup again while the list is off: ask the owner
/// on a ticket, once while it's open. 403 `role_required` either way.
fn ask_the_owner(actor: &Actor) -> CliResponse {
    let login = actor.login.clone();
    let _one = ASK_LOCK.lock();
    let (ticket, already) = match open_ask(&login) {
        Ok(Some(t)) => (t, true),
        Ok(None) => {
            let people = People::load().unwrap_or(People { users: Vec::new(), linked: Vec::new() });
            let name = k2_core::person_name::effective(&login, &people).display_name;
            let filed = crate::feedback_routes::file_person_ask(
                ask_workspace(),
                &login,
                &format!("{name}{ASK_TITLE_TAIL}"),
                &ask_body(&name),
                &[START_AGAIN.to_string()],
                &[k2_core::notify_prefs::OWNER.to_string()],
            );
            match filed {
                Ok(t) => {
                    audit("first-run-ask", &by_label(actor), format!("ticket {}", t.id));
                    (t, false)
                }
                Err(e) => return error("500 Internal Server Error", "store", e),
            }
        }
        Err(e) => return error("500 Internal Server Error", "store", e),
    };
    let hint = if already {
        "only the owner or an admin can turn the setup list on. You asked already: the ticket is still open, and your setup starts again here when they say yes"
    } else {
        "only the owner or an admin can turn the setup list on, so they were asked on a ticket. Your setup starts again here when they say yes"
    };
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": { "code": "role_required", "hint": hint },
            "asked": { "ticketId": ticket.id, "already": already },
        })
        .to_string(),
    }
}

/// The ticket routes' person arm ran `path` (`/cli/feedback/answer`,
/// `comment` or `resolve`) with `body` for `actor` and answered `resp`
/// (`actor` comes from the credential, never the body; the app's one click
/// on the ticket is a `comment` with `optionPick`).
/// When that said yes to a Member's ask (its option picked, or the ticket
/// Resolved) and `actor` is the owner token, an Owner or an Admin: the
/// setup list goes on, that Member's setup starts again, and the ticket
/// closes with a note. Anything else: nothing.
/// Settings → Getting started: who answers a Member's ask through a
/// ticket write: the owner token or a login, read from the credential as
/// the first-run arm reads it; an App pass never. (Moved out of the
/// dispatcher as it was, 0.46.18 queue, ratchet.)
pub(crate) fn ticket_actor(query: &str, owner_token: &str, app_pass: bool) -> Option<Actor> {
    if app_pass {
        None
    } else if crate::routes::http::token_is_owner(query, owner_token) {
        Some(Actor::owner_token())
    } else {
        crate::routes::http::extract_token(query)
            .filter(|t| !t.is_empty())
            .and_then(k2_core::connect_users::validate_session)
            .map(|u| Actor::login(&u))
    }
}

/// A ticket write (`/cli/feedback/*`), then [`after_ticket_write`] when a
/// person made it (the dispatcher's blocking call, moved here as it was).
pub(crate) fn feedback_post(
    path: &str,
    body: &[u8],
    session_author: &str,
    skin: Option<k2_core::skin::SkinPass>,
    door: crate::feedback_routes::CreateDoor,
    actor: Option<&Actor>,
) -> CliResponse {
    let r = crate::feedback_routes::dispatch_post_as_gated(path, body, session_author, skin, door);
    if let Some(actor) = actor {
        after_ticket_write(path, body, &r, actor);
    }
    r
}

pub fn after_ticket_write(path: &str, body: &[u8], resp: &CliResponse, actor: &Actor) {
    if !resp.status.starts_with('2')
        || !matches!(path, "/cli/feedback/answer" | "/cli/feedback/comment" | "/cli/feedback/resolve")
    {
        return;
    }
    let Some(id) = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_string)) else {
        return;
    };
    let Ok(full) = k2_core::feedback::resolve_id_prefix(&id) else { return };
    let Some(item) = k2_core::feedback::get_item(&full) else { return };
    if !is_setup_ask(&item) {
        return;
    }
    let yes = item.status == "resolved" || (item.status == "answered" && item.answer.as_deref().map(str::trim) == Some(START_AGAIN));
    if !yes {
        return;
    }
    let viewer = match viewer_for(actor) {
        Ok(v) => v,
        Err(_) => return,
    };
    if !manages(viewer) {
        k2_core::log_debug!("[first-run] {} said yes to {} but can't turn the list on", by_label(actor), item.id);
        return;
    }
    if let Err(e) = grant_ask(&item, actor) {
        k2_core::log_debug!("[first-run] ask {}: {e}", item.id);
    }
}

/// Yes to `item` (a Member's ask) from `actor`, who may turn the list on.
fn grant_ask(item: &k2_core::feedback::FeedbackItem, actor: &Actor) -> Result<(), String> {
    if !k2_core::app_settings::load().setup_checklist {
        turn_on(&["setupChecklist"], actor).map_err(|r| format!("{} {}", r.status, r.body))?;
    }
    let login = item.agent_name.clone();
    let people = People::load()?;
    // A login removed since it asked has no list to start again.
    let person = people.user(&login).and_then(|_| people.login_person_key(&login));
    let name = k2_core::person_name::effective(&login, &people).display_name;
    if let Some(person) = &person {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            first_run::restart_on(&conn, &people, person, chrono::Utc::now().timestamp()).map_err(|e| e.to_string())?;
        }
        emit_changed(Some(person.clone()));
    }
    audit("first-run-ask-yes", &by_label(actor), format!("{login} ticket {}", item.id));
    let author = if actor.owner_token {
        k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken)
    } else {
        actor.login.clone()
    };
    let note = match person {
        Some(_) => format!("The setup list is on, and {name}'s setup starts again."),
        None => format!("The setup list is on. {name} is no longer a login here, so there was no list to start again."),
    };
    crate::feedback_routes::close_notice(&item.id, &author, &note).map(|_| ())
}

/// 404 when the server has no Kessel.
fn no_kessel() -> CliResponse {
    error(
        "404 Not Found",
        "no_kessel",
        format!(concat!("this server has no {}, so there is no welcome to send again (", cli_name!(), " setup restart --kessel, then ", cli_name!(), " setup kessel)"), AGENT),
    )
}

/// `POST /cli/first-run/kessel/welcome` (module docs): Kessel's hello
/// again, from its lock only. Nothing is made, re-hired or changed.
fn handle_kessel_welcome(actor: &Actor, text: bool) -> CliResponse {
    let kessel = match seat_kessel() {
        Ok(Some(k)) => k,
        Ok(None) => return no_kessel(),
        Err(r) => return r,
    };
    let hello = match k2_core::hire::template::lock::replay_hello(&kessel.path) {
        Ok(Some(h)) => h,
        Ok(None) => {
            return error(
                "409 Conflict",
                "no_welcome",
                format!("{}'s folder has no template lock with a hello to send again ({}); nothing was changed", kessel.name, kessel.path),
            )
        }
        Err(e) => return hire_error(&e),
    };
    let handle = handle_of(&kessel.workspace_id);
    let (caller, from) = if actor.owner_token {
        (k2_core::hire::HireCaller::Owner, k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken))
    } else {
        (k2_core::hire::HireCaller::Login { username: actor.login.clone() }, actor.login.clone())
    };
    crate::template_hello::send(&kessel.path, &handle, hello, None, from, crate::hire_routes::Sender::from_hire_caller(&caller, None));
    audit("first-run-kessel-welcome", &by_label(actor), format!("ok {handle}"));
    if text {
        return CliResponse::ok_text(format!(
            concat!("{} is starting its welcome again on its Thread: ", cli_name!(), " thread {}\n"),
            kessel.name, handle
        ));
    }
    CliResponse::ok_json(json!({ "ok": true, "workspaceId": kessel.workspace_id, "sent": true }).to_string())
}

// ── Kessel at first run (prd-setup-checklist-v1 §10) ─────────────────────

/// 404 while the owner's `kesselFirstRun` switch is off.
pub fn kessel_off() -> CliResponse {
    error("404 Not Found", "kessel_first_run_off", format!("{AGENT} at first run is off on this server (the owner turns on kesselFirstRun)"))
}

/// 403 on the seat-only route for anything but Kessel's own pinned chat.
fn kessel_session_only(hint: &str) -> CliResponse {
    error("403 Forbidden", "kessel_session_only", hint)
}

/// One Kessel or Chief of Staff made at a time, so the 409s hold.
static MAKE_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn hire_error(e: &k2_core::hire::HireError) -> CliResponse {
    crate::hire_routes::hire_error_response(e)
}

/// `hire::template::apply`'s refusals, as this route's bodies: the folder
/// is taken (`folder_exists`, with `taken` as the hint), or holds another
/// template's agent (`template_conflict`), both 409; a system template an
/// API key can't hire (`system_template`), 403. Anything else as the hire
/// routes answer it.
fn apply_error(e: &k2_core::hire::HireError, taken: String) -> CliResponse {
    match e.code {
        "folder_exists" => error("409 Conflict", "folder_exists", taken),
        "template_conflict" => error("409 Conflict", "template_conflict", &e.hint),
        "system_template" => error("403 Forbidden", "system_template", &e.hint),
        _ => hire_error(e),
    }
}

fn json_body(body: &[u8]) -> Result<Value, CliResponse> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(body).map_err(|e| error("400 Bad Request", "usage", format!("send a JSON object: {e}")))?;
    if !v.is_object() {
        return Err(error("400 Bad Request", "usage", "send a JSON object"));
    }
    Ok(v)
}

/// A string field, trimmed; `Err` when it is there but not a string or too long.
fn str_field(v: &Value, key: &str, max: usize) -> Result<Option<String>, CliResponse> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.chars().count() > max {
                return Err(error("400 Bad Request", "usage", format!("{key} is at most {max} characters")));
            }
            Ok((!t.is_empty()).then(|| t.to_string()))
        }
        Some(_) => Err(error("400 Bad Request", "usage", format!("{key} must be a string"))),
    }
}

/// The tool, which must be one of claude, codex or grok and signed in.
/// `None` asked: the server default (`defaultAgent`).
fn signed_in_tool(asked: Option<String>) -> Result<String, CliResponse> {
    let entries = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::llm_accounts::list(&conn).map_err(|e| error("500 Internal Server Error", "store", e.to_string()))?
    };
    let signed = first_run::signed_in_tools(&entries);
    let tool = match asked {
        Some(t) => t.to_ascii_lowercase(),
        None => {
            let d = k2_core::app_settings::load().default_agent.trim().to_ascii_lowercase();
            if signed.contains(&d.as_str()) {
                d
            } else if let Some(first) = signed.first() {
                first.to_string()
            } else {
                d
            }
        }
    };
    if !matches!(tool.as_str(), "claude" | "codex" | "grok") {
        return Err(error("400 Bad Request", "usage", format!("tool must be claude, codex or grok (got {tool:?})")));
    }
    if !signed.contains(&tool.as_str()) {
        return Err(error(
            "400 Bad Request",
            "tool_not_signed_in",
            format!("{tool} isn't signed in on this server: sign in first (Settings → Language Models → Subs / Tokens → Add a token, or {CLI_NAME} llm tokens add {tool} <label>)"),
        ));
    }
    Ok(tool)
}

/// 409 when `path` is already some workspace's folder (a new agent needs
/// its own).
fn folder_free(path: &str) -> Result<(), CliResponse> {
    let expanded = k2_core::hire::converge::expand_hire_path(path).map_err(|e| hire_error(&e))?;
    if let Some((p, row)) = k2_core::hire::converge::lookup_project_row(&expanded) {
        return Err(error(
            "409 Conflict",
            "folder_in_use",
            format!("{p} is already the workspace {}; pick another name or handle", row.handle.unwrap_or(row.name)),
        ));
    }
    Ok(())
}

/// The focus group `asked` names (its id, or its name in any case), as an
/// id; checked before anything is made. 400 `unknown_focus_group` when no
/// group is that, `ambiguous_focus_group` when two share the name.
fn focus_group_for(asked: Option<String>) -> Result<Option<String>, CliResponse> {
    let Some(asked) = asked else { return Ok(None) };
    let groups = k2_core::db_ops::focus_groups_list().map_err(|e| error("500 Internal Server Error", "store", e))?;
    if let Some(g) = groups.iter().find(|g| g.id == asked) {
        return Ok(Some(g.id.clone()));
    }
    let named: Vec<_> = groups.iter().filter(|g| g.name.eq_ignore_ascii_case(&asked)).collect();
    match named.as_slice() {
        [g] => Ok(Some(g.id.clone())),
        [] => Err(error(
            "400 Bad Request",
            "unknown_focus_group",
            format!("no focus group is {asked:?}: nothing was made (Settings → Workspaces / Agents → Workspace settings → Focus Groups lists them)"),
        )),
        _ => Err(error("400 Bad Request", "ambiguous_focus_group", format!("more than one focus group is named {asked:?}: send its id"))),
    }
}

/// Kessel's focus group, if it's in one: where its Chief of Staff goes by default.
fn focus_group_of(workspace_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::get(&conn, workspace_id).ok().and_then(|p| p.focus_group_id)
}

/// Put the new agent in `group`, as Add Workspace and `k2 agent hire
/// --focus-group` do. The agent stands whether or not this works.
fn join_focus_group(report: &k2_core::hire::template::ApplyReport, group: Option<&str>) -> Option<String> {
    let group = group?;
    match k2_core::db_ops::focus_groups_assign_project(&report.workspace_id, Some(group)) {
        Ok(p) => p.focus_group_id,
        Err(e) => {
            k2_core::log_debug!("[first-run] focus group {group} for {}: {e}", report.handle);
            None
        }
    }
}

/// The handle seed for a new Kessel. One the person chose (anything but
/// the default) is theirs as it is. Left out, `kessel` or the prefilled
/// default: `kessel`, else `kessel5` while another workspace holds
/// `kessel`; 409 `kessel_handle_taken` when both are held (nothing made).
fn kessel_handle(asked: Option<String>) -> Result<String, CliResponse> {
    use k2_core::orchestrator::{default_handle, is_default_handle, DEFAULT_HANDLE, FALLBACK_HANDLE};
    let db = k2_core::db::shared();
    let conn = db.lock();
    if !is_default_handle(&conn, asked.as_deref()) {
        return Ok(asked.unwrap_or_default());
    }
    match default_handle(&conn) {
        Some(h) => Ok(h.to_string()),
        None => Err(error(
            "409 Conflict",
            "kessel_handle_taken",
            format!(
                "the handles {DEFAULT_HANDLE} and {FALLBACK_HANDLE} are both taken by other agents: \
                 pass another with --handle ({CLI_NAME} setup kessel --handle <h>), or free one of them"
            ),
        )),
    }
}

fn seat_kessel() -> Result<Option<k2_core::orchestrator::Live>, CliResponse> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::orchestrator::live_kessel(&conn).map_err(|e| error("500 Internal Server Error", "store", e.to_string()))
}

fn handle_of(id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(id).unwrap_or_else(|_| id.to_string())
}

/// The person Kessel works for, by the seat's `created_by` (`owner` or
/// `login:<name>`): their display name, for `{{person}}`.
fn seat_person() -> String {
    let created_by = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::orchestrator::load(&conn).ok().flatten().and_then(|s| s.created_by)
    };
    let login = created_by.as_deref().and_then(|c| c.strip_prefix("login:")).unwrap_or(k2_core::notify_prefs::OWNER);
    let people = People::load().unwrap_or(People { users: Vec::new(), linked: Vec::new() });
    k2_core::person_name::effective(login, &people).display_name
}

/// The launches this test binary asked for: `(handle, hello)`.
#[cfg(test)]
pub(crate) static TEST_LAUNCHES: parking_lot::Mutex<Vec<(String, Option<String>)>> = parking_lot::Mutex::new(Vec::new());

/// Start the new agent's pinned chat on `tool` the way the Chat tab's
/// first-chat picker does: `ensure-pinned-chat` with `harness`. The pick is
/// saved as its default agent and the chat starts on it, so a server that
/// has never had a pinned chat doesn't answer `409 harness_choice_needed`
/// (`pinned_chat_choice`) and the person isn't asked again. Ok: the chat's
/// PTY session id (empty when the answer names none).
fn start_chat(path: &str, tool: &str) -> Result<String, String> {
    let body = json!({ "project": path, "harness": tool }).to_string();
    let r = crate::pinned_chat::handle_ensure_pinned_chat(body.as_bytes());
    if r.status.starts_with('2') {
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        Ok(v["sessionId"].as_str().unwrap_or_default().to_string())
    } else {
        Err(format!("{}: {}", r.status, r.body))
    }
}

/// Start the new agent's pinned chat on the chosen tool ([`start_chat`]),
/// then deliver its first-start hello off the request thread
/// (`hire_routes`' launch pattern), once its prompt is ready
/// (`workspace_msg::hello_may_go`): a fresh Claude opens on its Bypass
/// Permissions menu, whose default is "No, exit", and the hello's Enter
/// must never answer it. The agent stands whether or not this works.
///
/// The hello stays in the template lock until it is typed in, and the
/// launch holds it ([`crate::template_hello::Claim`]) from before the chat
/// starts: the chat's start reaches `template_hello::on_session_registered`,
/// which sends whatever hello the lock holds unless a launch holds it.
/// (Delivering `report.hello` and leaving it pending there sent the first
/// words twice.) A start that fails, a prompt that never comes, a delivery
/// that fails or a restart leaves it pending, so the next start sends it; a
/// folder the trust gate holds keeps it pending the same way.
fn launch(report: &k2_core::hire::template::ApplyReport, tool: &str, from: String, sender: crate::hire_routes::Sender) {
    let (path, handle) = (report.path.clone(), report.handle.clone());
    let claim = report.hello.as_ref().map(|_| crate::template_hello::Claim::new(&report.workspace_id, &report.path));
    let started = start_chat(&path, tool);
    if let Err(e) = &started {
        k2_core::log_debug!("[first-run] chat {handle} on {tool}: {e}");
    }
    #[cfg(test)]
    {
        let _ = (path, from, sender, started);
        let fail = TEST_FAIL.with(|f| f.get());
        let mut hello = None;
        if fail != Some(TestFail::Start) {
            if let Some(c) = claim {
                c.send(|text| {
                    hello = Some(text.to_string());
                    fail != Some(TestFail::Delivery)
                });
            }
        }
        TEST_LAUNCHES.lock().push((handle, hello));
    }
    #[cfg(not(test))]
    {
        let Ok(session_id) = started else {
            return;
        };
        let Some(claim) = claim else { return };
        let spawned = crate::rt::spawn("first-run-launch", move || {
            if !crate::workspace_msg::hello_may_go(&session_id) {
                k2_core::log_debug!("[first-run] hello {handle}: not sent yet (the agent exited, or its prompt never came); it goes at the next start");
                return;
            }
            claim.send(|brief| {
                let (r, _) = crate::hire_routes::deliver_recorded(
                    &handle,
                    brief,
                    &from,
                    "",
                    true,
                    crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
                    "first-run",
                    &sender,
                );
                if !r.success {
                    k2_core::log_debug!("[first-run] hello {handle}: {}; it goes at the next start", r.reason.unwrap_or_default());
                }
                r.success
            });
        });
        if let Err(e) = spawned {
            k2_core::log_debug!("[first-run] launch not started: {e}");
        }
    }
}

/// Tests: make a launch fail at its start or at its delivery (this thread).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestFail {
    Start,
    Delivery,
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_FAIL: std::cell::Cell<Option<TestFail>> = const { std::cell::Cell::new(None) };
}

fn audit(event: &str, actor: &str, outcome: String) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, actor, outcome, "first-run", "-", "cli"));
}

/// The answer both making routes send: JSON, or `k2 setup`'s lines when
/// `text` names which agent was made.
fn made(
    report: &k2_core::hire::template::ApplyReport,
    focus_group: Option<String>,
    granted: &crate::first_run_grants::Granted,
    cards: &Result<(), String>,
    text: Option<k2_core::first_run_text::Made>,
) -> CliResponse {
    if let Some(kind) = text {
        let left: Vec<(String, String)> = granted
            .left
            .iter()
            .map(|l| {
                let field = |k: &str| l.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                (field("action"), field("reason"))
            })
            .collect();
        return CliResponse::ok_text(k2_core::first_run_text::render_made_text(
            kind,
            &report.name,
            &report.handle,
            &report.path,
            &granted.granted,
            &left,
        ));
    }
    let body = json!({
        "ok": true,
        "workspaceId": report.workspace_id,
        "name": report.name,
        "path": report.path,
        "handle": report.handle,
        "focusGroupId": focus_group,
        "permissions": {
            "granted": granted.granted,
            "left": granted.left,
            "cards": cards.is_ok(),
        },
    });
    CliResponse::ok_json(body.to_string())
}

/// `POST /cli/first-run/kessel {tool?, name?, handle?, focusGroup?, bypassConsent?}`: make Kessel
/// from the `kessel` template, seat it, put it in the focus group, set the
/// harness, pinned chat and cards switch, grant the starter set the creator
/// can give, record the sheet's accept of Claude's bypass-permissions
/// question (`bypassConsent: true`, Claude only), then launch it with its hello.
fn handle_kessel(body: &[u8], actor: &Actor, text: bool) -> CliResponse {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (tool, name, handle) = match (str_field(&v, "tool", 32), str_field(&v, "name", MAX_NAME), str_field(&v, "handle", MAX_NAME)) {
        (Ok(t), Ok(n), Ok(h)) => (t, n, h),
        (Err(r), _, _) | (_, Err(r), _) | (_, _, Err(r)) => return r,
    };
    let asked_group = match str_field(&v, "focusGroup", 128) {
        Ok(g) => g,
        Err(r) => return r,
    };
    // The sheet's "Let Kessel manage your other agents' permissions" line
    // (prd-k5-admin-agent-v3 C-16): the Owner's own ticked step, never a
    // default here (absent is off).
    let admin_agent = match v.get("adminAgent") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return error("400 Bad Request", "usage", "adminAgent is true or false"),
    };
    // The line is the Owner's (the role), checked before
    // anything is made: an Admin making Kessel never sends it.
    let admin_person = if actor.owner_token {
        crate::sidecar_routes::Caller::Owner
    } else {
        crate::sidecar_routes::Caller::Login { username: actor.login.clone() }
    };
    if admin_agent && !crate::admin_agent::routes::is_owner(&admin_person) {
        return error("403 Forbidden", "owner_only", format!("letting {AGENT} manage your other agents' permissions is the Owner's: make {AGENT} without it, or sign in as an Owner"));
    }
    // Turning it on asks for the Owner's own password, here,
    // before anything is made: a cancel leaves no half-made Kessel.
    if admin_agent {
        let token = v.get("adminAgentConfirmToken").and_then(Value::as_str);
        if let Err((status, step)) = crate::admin_agent::routes::kessel_confirm(&admin_person, token) {
            // 409: no check exists for this person here (no `confirm`):
            // the sheet says so and offers Kessel without the line.
            return CliResponse {
                status: crate::admin_agent::status_line(status),
                content_type: "application/json",
                body: json!({ "ok": false, "error": step["error"], "confirm": step["confirm"], "adminAgent": step }).to_string(),
            };
        }
    }
    // Plan 4b v6: the sheet's "Accept for Kessel" (step 2, Claude only).
    let bypass_consent = match v.get("bypassConsent") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return error("400 Bad Request", "usage", "bypassConsent is true or false"),
    };
    let _made = MAKE_LOCK.lock();
    match seat_kessel() {
        Ok(Some(kessel)) => {
            return error("409 Conflict", "kessel_exists", format!("{AGENT} is already here: {} ({})", kessel.name, handle_of(&kessel.workspace_id)))
        }
        Ok(None) => {}
        Err(r) => return r,
    }
    let tool = match signed_in_tool(tool) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let name = name.unwrap_or_else(|| k2_core::orchestrator::DEFAULT_NAME.to_string());
    let handle_seed = match kessel_handle(handle) {
        Ok(h) => h,
        Err(r) => return r,
    };
    let handle = match k2_core::workspace_session_handles::slugify_address_token(&handle_seed) {
        Ok(h) => h,
        Err(e) => return error("400 Bad Request", "usage", format!("handle: {e}")),
    };
    let root = match k2_core::hire::root::hire_root() {
        Ok(r) => r,
        Err(e) => return hire_error(&e),
    };
    let path = root.join(&handle).to_string_lossy().into_owned();
    if let Err(r) = folder_free(&path) {
        return r;
    }
    let group = match focus_group_for(asked_group) {
        Ok(g) => g,
        Err(r) => return r,
    };
    let (caller, grantor, created_by, from) = if actor.owner_token {
        (
            k2_core::hire::HireCaller::Owner,
            crate::first_run_grants::Grantor::Person(crate::permission::actions::Answerer::OwnerToken),
            "owner".to_string(),
            k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
        )
    } else {
        let role = k2_core::connect_users::role_for_user(&actor.login).map(|r| r.as_wire().to_string()).unwrap_or_default();
        (
            k2_core::hire::HireCaller::Login { username: actor.login.clone() },
            crate::first_run_grants::Grantor::Person(crate::permission::actions::Answerer::Login { user: actor.login.clone(), role }),
            format!("login:{}", actor.login),
            actor.login.clone(),
        )
    };
    let mut req = k2_core::hire::template::ApplyRequest::new("kessel");
    req.name = Some(name.clone());
    req.handle = Some(handle);
    req.tool = Some(tool.clone());
    // This route grants Kessel's starter set itself (first_run_grants).
    req.permissions_by_door = true;
    // A folder the `kessel` template made before (its lock names `kessel`) is
    // Kessel's again: a Kessel whose workspace was deleted is made in place.
    let report = match k2_core::hire::template::apply(&req, &caller) {
        Ok(r) => r,
        // `<hire root>/<handle>` is already there and isn't a Kessel the
        // template made: Kessel's folder is taken, so another handle.
        Err(e) => {
            return apply_error(&e, format!("{path} is already there and isn't {AGENT}'s: pick another handle ({CLI_NAME} setup kessel --handle <h>)"))
        }
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = k2_core::orchestrator::record_kessel(&conn, &report.workspace_id, &name, &created_by, chrono::Utc::now().timestamp()) {
            return error("500 Internal Server Error", "store", e.to_string());
        }
    }
    let target = crate::first_run_grants::Target { id: report.workspace_id.clone(), path: report.path.clone(), handle: report.handle.clone() };
    let group = join_focus_group(&report, group.as_deref());
    after_make(&report);
    // Kessel's starter switches are made off (`agent_access::hire_gate`):
    // the answer names them and the one confirm that turns them on.
    let ((cards, granted), left) = crate::agent_access::hire_gate::with_switches_off(|| {
        let cards = crate::first_run_grants::cards_on(&target, &grantor);
        let set = crate::first_run_grants::with_extras(k2_core::hire::starter_permissions::KESSEL_STARTER_PERMISSIONS);
        (cards, crate::first_run_grants::grant_set(&set, &target, &grantor))
    });
    audit("first-run-kessel", &created_by, format!("ok {} {tool} granted={}", report.handle, granted.granted.join(",")));
    // C-16: the admin step runs before Kessel's session starts, so where
    // this box can fence, its first session starts fenced (C-16.6).
    let admin_step = admin_agent.then(|| crate::admin_agent::routes::kessel_step(&admin_person));
    // Before the launch, so Kessel's first spawn reads it.
    let consent = kessel_bypass_consent(bypass_consent, &tool, &report, &created_by, &from);
    emit_changed(None);
    crate::v1_hire::emit_hire_watches();
    launch(&report, &tool, from, crate::hire_routes::Sender::from_hire_caller(&caller, None));
    let mut r = crate::agent_access::hire_gate::with_notice(made(&report, group, &granted, &cards, text.then_some(k2_core::first_run_text::Made::Kessel)), &left);
    if let (Some(c), Ok(mut body)) = (consent, serde_json::from_str::<Value>(&r.body)) {
        body["bypassConsent"] = json!(c);
        r.body = body.to_string();
    }
    match admin_step {
        Some(step) => with_admin_step(r, step, text),
        None => r,
    }
}

/// The Kessel answer with what the admin step did (`adminAgent`), or, for
/// `k2 setup`'s plain lines, one line more.
fn with_admin_step(r: CliResponse, step: Value, text: bool) -> CliResponse {
    if !r.status.starts_with("200") {
        return r;
    }
    if text {
        let line = if step["on"].as_bool() == Some(true) {
            format!("{AGENT} manages your other agents' permissions now. You can turn this off any time.")
        } else {
            format!("{AGENT} wasn't given your other agents' permissions: {}", step["error"]["hint"].as_str().unwrap_or("the owner check didn't pass"))
        };
        return CliResponse { body: format!("{}{line}\n", r.body), ..r };
    }
    match serde_json::from_str::<Value>(&r.body) {
        Ok(Value::Object(mut o)) => {
            o.insert("adminAgent".into(), step);
            CliResponse { body: Value::Object(o).to_string(), ..r }
        }
        _ => r,
    }
}

/// Plan 4b v6: the sheet's "Accept for Kessel", recorded for Kessel's
/// workspace before its first spawn, by the person making Kessel (this
/// route's floor is the Agent tab's: the owner token, an Owner or Admin).
/// Claude only. `None` when not asked; else `accepted`, `not_claude` or
/// `failed` (Kessel is made either way; without the record Claude asks in
/// its terminal).
fn kessel_bypass_consent(asked: bool, tool: &str, report: &k2_core::hire::template::ApplyReport, created_by: &str, who: &str) -> Option<&'static str> {
    use k2_core::cli_folder_trust::bypass_consent;
    if !asked {
        return None;
    }
    if tool != bypass_consent::TOOL_CLAUDE {
        return Some("not_claude");
    }
    match bypass_consent::accept(&report.workspace_id, who) {
        Ok(_) => {
            crate::bypass_consent_routes::audit_change(created_by, true, &report.handle, "first-run");
            Some("accepted")
        }
        Err(e) => {
            k2_core::log_debug!("[first-run] bypass consent for {}: {e}", report.handle);
            Some("failed")
        }
    }
}

/// Pinned chat on, for any new agent the first-run routes make (the
/// template already set the harness: `default_agent`, on create).
fn after_make(report: &k2_core::hire::template::ApplyReport) {
    // Pinned chat on: the workspace is an agent with a pinned Chat
    // (agent_mode custom keeps agent_enabled on).
    if let Err(e) = k2_core::workspace::settings::update_project_setting(&report.path, "agent_mode", "custom") {
        k2_core::log_debug!("[first-run] pinned chat for {}: {e}", report.handle);
    }
}

/// `POST /cli/first-run/chief-of-staff/start`: "Let's hire my Chief of
/// Staff." into Kessel's Thread as the caller (a compose post, so it reaches
/// Kessel like the person typed it), after making sure Kessel's chat is up.
fn handle_cos_start(actor: &Actor) -> CliResponse {
    let kessel = match seat_kessel() {
        Ok(Some(k)) => k,
        Ok(None) => return error("409 Conflict", "needs_kessel", format!(concat!("there's no {0} yet: make {0} first (", cli_name!(), " setup kessel)"), AGENT)),
        Err(r) => return r,
    };
    #[cfg(not(test))]
    if let Err(e) = crate::canonical_session::ensure_canonical_session(&kessel.path) {
        return error("500 Internal Server Error", "kessel_not_started", format!("{AGENT}'s chat didn't start: {e}"));
    }
    let addr = handle_of(&kessel.workspace_id);
    let params: std::collections::HashMap<String, String> =
        [("addr", addr.as_str()), ("text", COS_START_TEXT), ("via", "compose")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let author = if actor.owner_token { "owner" } else { actor.login.as_str() };
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/post", &params, b"", author);
    if !r.status.starts_with('2') {
        return r;
    }
    if let Ok(person) = person_for(actor) {
        emit_changed(Some(person));
    }
    CliResponse::ok_json(json!({ "ok": true, "workspaceId": kessel.workspace_id }).to_string())
}

/// `POST /cli/first-run/chief-of-staff {name, about, tool, focusGroup?}`:
/// the one agent-callable route here. **Only Kessel's own pinned chat** may call it:
/// the passport's workspace is the seat's Kessel and its map key is the
/// canonical one (`map_key == project_id`, as `k2 agent refresh` checks;
/// `K2_SESSION_ID` is never trusted). Then: the `chief-of-staff` template,
/// the seat, pinned chat, cards, the starter set Kessel holds, the connection
/// to Kessel, the events and the launch with its hello. It joins `focusGroup`,
/// or Kessel's own focus group when that's left out.
pub fn handle_chief_of_staff(body: &[u8], caller: &crate::sidecar_routes::Caller) -> CliResponse {
    handle_chief_of_staff_as(body, caller, false)
}

/// [`handle_chief_of_staff`], answering a 200 as `k2 setup`'s plain lines
/// when `text`.
pub fn handle_chief_of_staff_as(body: &[u8], caller: &crate::sidecar_routes::Caller, text: bool) -> CliResponse {
    use crate::sidecar_routes::Caller;
    if !k2_core::app_settings::load().kessel_first_run {
        return kessel_off();
    }
    let kessel = match seat_kessel() {
        Ok(k) => k,
        Err(r) => return r,
    };
    let only = &format!(concat!("only {0}'s own Primary can hire the Chief of Staff (", cli_name!(), " setup chief-of-staff); ask {0} on its Thread"), AGENT);
    let kessel = match (caller, kessel) {
        (Caller::Agent(a), Some(kessel)) if a.project_id == kessel.workspace_id => {
            if a.map_key.as_deref() != Some(kessel.workspace_id.as_str()) || a.sandboxed {
                return kessel_session_only(&format!(
                    concat!("a sidecar can't hire the Chief of Staff: ask {0}'s Primary (", cli_name!(), " msg <{0}'s handle>) to run ", cli_name!(), " setup chief-of-staff"),
                    AGENT
                ));
            }
            kessel
        }
        (Caller::Agent(_), Some(_)) => return kessel_session_only(only),
        (Caller::Agent(_), None) => return kessel_session_only(&format!("there's no {AGENT} on this server, so no agent can hire the Chief of Staff")),
        (Caller::Shell { .. }, _) => {
            return kessel_session_only(&format!("a shell tab is a person: ask {AGENT} on its Thread to hire your Chief of Staff"))
        }
        (Caller::Owner | Caller::Login { .. }, _) => return kessel_session_only(only),
        (Caller::WrongCredential | Caller::Invalid | Caller::AdminAgent(_), _) => return kessel_session_only(only),
    };
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (name, about, tool) = match (str_field(&v, "name", MAX_NAME), str_field(&v, "about", 500), str_field(&v, "tool", 32)) {
        (Ok(n), Ok(a), Ok(t)) => (n, a, t),
        (Err(r), _, _) | (_, Err(r), _) | (_, _, Err(r)) => return r,
    };
    let (Some(name), Some(about), Some(tool)) = (name, about, tool) else {
        return error("400 Bad Request", "usage", "send {\"name\", \"about\", \"tool\"}: ask your person all three first");
    };
    let asked_group = match str_field(&v, "focusGroup", 128) {
        Ok(g) => g,
        Err(r) => return r,
    };
    let _made = MAKE_LOCK.lock();
    let existing = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::orchestrator::live_chief_of_staff(&conn) {
            Ok(c) => c,
            Err(e) => return error("500 Internal Server Error", "store", e.to_string()),
        }
    };
    if let Some(c) = existing {
        return error("409 Conflict", "chief_of_staff_exists", format!("the Chief of Staff is already here: {} ({})", c.name, handle_of(&c.workspace_id)));
    }
    let tool = match signed_in_tool(Some(tool)) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let handle = match k2_core::workspace_session_handles::slugify_address_token(&name) {
        Ok(h) => h,
        Err(e) => return error("400 Bad Request", "usage", format!("name: {e}")),
    };
    let root = match k2_core::hire::root::hire_root() {
        Ok(r) => r,
        Err(e) => return hire_error(&e),
    };
    let path = root.join(&handle).to_string_lossy().into_owned();
    if let Err(r) = folder_free(&path) {
        return r;
    }
    let group = match asked_group {
        Some(g) => match focus_group_for(Some(g)) {
            Ok(g) => g,
            Err(r) => return r,
        },
        None => focus_group_of(&kessel.workspace_id),
    };
    let kessel_handle = handle_of(&kessel.workspace_id);
    let caller = k2_core::hire::HireCaller::Agent { workspace_id: kessel.workspace_id.clone() };
    let mut req = k2_core::hire::template::ApplyRequest::new("chief-of-staff");
    req.name = Some(name);
    req.handle = Some(handle);
    req.tool = Some(tool.clone());
    req.params.insert("about".into(), about);
    req.params.insert("kessel".into(), kessel_handle.clone());
    req.params.insert("person".into(), seat_person());
    // This route passes on the starter set Kessel holds (first_run_grants).
    req.permissions_by_door = true;
    let report = match k2_core::hire::template::apply(&req, &caller) {
        Ok(r) => r,
        Err(e) => return apply_error(&e, format!("{path} is already there: ask your person for another name")),
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = k2_core::orchestrator::record_chief_of_staff(&conn, &report.workspace_id) {
            return error("500 Internal Server Error", "store", e.to_string());
        }
    }
    let group = join_focus_group(&report, group.as_deref());
    after_make(&report);
    let target = crate::first_run_grants::Target { id: report.workspace_id.clone(), path: report.path.clone(), handle: report.handle.clone() };
    let grantor = crate::first_run_grants::Grantor::Agent { workspace_id: kessel.workspace_id.clone() };
    let cards = crate::first_run_grants::cards_on(&target, &grantor);
    let granted = crate::first_run_grants::grant_set(
        &crate::first_run_grants::with_extras(k2_core::hire::starter_permissions::CHIEF_OF_STAFF_STARTER_PERMISSIONS),
        &target,
        &grantor,
    );
    // Kessel and its hire can message each other: the seat route is the
    // authority for this one connection (as a person's add would be).
    let connected = k2_core::connections::connections_for_actor(&kessel.path, "add", Some(&report.handle), None, true);
    if let Err(e) = &connected {
        k2_core::log_debug!("[first-run] connect {kessel_handle} → {}: {e}", report.handle);
    }
    audit(
        "first-run-chief-of-staff",
        &format!("agent:{kessel_handle}"),
        format!("ok {} {tool} granted={} connected={}", report.handle, granted.granted.join(","), connected.is_ok()),
    );
    emit_changed(None);
    crate::v1_hire::emit_hire_watches();
    launch(&report, &tool, kessel_handle, crate::hire_routes::Sender::from_hire_caller(&caller, None));
    made(&report, group, &granted, &cards, text.then_some(k2_core::first_run_text::Made::ChiefOfStaff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_shape_and_doors() {
        for p in [STATUS_PATH, HIDE_PATH, SHOW_PATH, SKIP_PATH] {
            assert!(is_route(p), "{p}");
        }
        assert!(!is_route("/cli/first-run/statusx") && !is_route("/cli/first-run/"));
        for p in [HIDE_PATH, SHOW_PATH, SKIP_PATH] {
            assert_eq!(refuse_outside_person_arm(p, false).expect("door").status, "405 Method Not Allowed", "{p}");
            let r = refuse_outside_person_arm(p, true).expect("door");
            assert_eq!(r.status, "403 Forbidden", "{p}");
            assert!(r.body.contains("first_run_person_only"), "{}", r.body);
        }
        let r = refuse_outside_person_arm(STATUS_PATH, false).expect("door");
        assert_eq!(r.status, "403 Forbidden");
        assert!(refuse_outside_person_arm("/cli/thread", false).is_none());
        // The handler's own guards: a GET to a POST route, a POST to status.
        let h = handle(false, HIDE_PATH, b"", &Actor::owner_token());
        assert_eq!(h.status, "405 Method Not Allowed");
        let h = handle(true, STATUS_PATH, b"{}", &Actor::owner_token());
        assert_eq!(h.status, "405 Method Not Allowed");
    }

    #[test]
    fn a_login_that_is_not_a_person_is_refused() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::test_add_legacy_reserved_user("owner", "password123").expect("user named owner");
        let r = handle(false, STATUS_PATH, b"", &Actor::login("ghost"));
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains("first_run_person_only"), "{}", r.body);
        let r = handle(false, STATUS_PATH, b"", &Actor::login("owner"));
        assert_eq!(r.status, "403 Forbidden", "a reserved name is nobody: {}", r.body);
    }

    #[test]
    fn skip_needs_a_row() {
        for body in [&b""[..], b"{}", br#"{"row": "  "}"#, br#"{"row": 3}"#] {
            let r = action_for(SKIP_PATH, body).expect_err("usage");
            assert_eq!(r.status, "400 Bad Request");
        }
        let ok = |path: &str, body: &[u8]| match action_for(path, body) {
            Ok(a) => a,
            Err(r) => panic!("{path}: {} {}", r.status, r.body),
        };
        assert_eq!(ok(SKIP_PATH, br#"{"row":"phone"}"#), Some(Action::Skip("phone".into())));
        assert_eq!(ok(STATUS_PATH, b""), None);
    }

    /// End to end through the handler on a temp home: the owner token's
    /// list, a skip, the frame, and a Member's narrower list.
    #[test]
    fn the_owner_token_and_a_member_get_their_own_lists() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        // Git runs (whatever this machine has): no dev_tools row.
        let _git = first_run::dev_tools_for_test(first_run::DevTools::NoRow);
        let mut rx = crate::session_events::sender().subscribe();
        let r = handle(false, STATUS_PATH, b"", &Actor::owner_token());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["enabled"], json!(false), "the switch is off by default");
        let ids: Vec<&str> = v["rows"].as_array().expect("rows").iter().map(|r| r["id"].as_str().expect("id")).collect();
        assert_eq!(ids, vec!["llm_sign_in", "agent_reports", "first_agent", "tunnel", "phone", "own_sign_in"]);

        let r = handle(true, SKIP_PATH, br#"{"row":"tunnel"}"#, &Actor::owner_token());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["rows"][3], json!({ "id": "tunnel", "state": "skipped", "opens": "tunnel" }));
        let mut saw = false;
        while let Ok(ev) = rx.try_recv() {
            // Other tests in this process may send their own frames.
            if let SessionEvent::FirstRunChanged { person } = ev {
                saw |= person.as_deref() == Some("owner");
            }
        }
        assert!(saw, "skip sends first_run_changed to the owner");

        // show clears the skip: the row is to do again.
        let r = handle(true, SHOW_PATH, b"", &Actor::owner_token());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["rows"][3], json!({ "id": "tunnel", "state": "todo", "opens": "tunnel" }));
        assert_eq!(v["finished"], json!(false));

        let r = handle(true, SKIP_PATH, br#"{"row":"nope"}"#, &Actor::owner_token());
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("unknown_row"), "{}", r.body);

        k2_core::connect_users::add_user("anna", "password123").expect("add");
        let r = handle(false, STATUS_PATH, b"", &Actor::login("anna"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        let ids: Vec<&str> = v["rows"].as_array().expect("rows").iter().map(|r| r["id"].as_str().expect("id")).collect();
        assert_eq!(ids, vec!["first_agent", "phone"], "a Member's rows");
        let r = handle(true, SKIP_PATH, br#"{"row":"tunnel"}"#, &Actor::login("anna"));
        assert_eq!(r.status, "400 Bad Request", "a Member can't skip a row it doesn't see");

        let r = handle(true, HIDE_PATH, b"", &Actor::login("anna"));
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["hidden"], json!(true));
        let r = handle(false, STATUS_PATH, b"", &Actor::owner_token());
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["hidden"], json!(false), "anna's hide is anna's");
    }

    /// `?format=text`: `k2 setup`'s plain lines on a 200, a skip's too;
    /// refusals stay JSON.
    #[test]
    fn first_run_format_text_answers_plain_lines() {
        assert!(wants_text("token=t&format=text") && wants_text("format=text"));
        assert!(!wants_text("token=t&format=json") && !wants_text("token=format=text") && !wants_text(""));
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let _git = first_run::dev_tools_for_test(first_run::DevTools::AppleMissing { installing: false });
        let r = handle_as(false, STATUS_PATH, b"", &Actor::owner_token(), true);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(r.content_type, "text/plain; charset=utf-8");
        assert_eq!(
            r.body,
            concat!(
                "Setup: 0 of 7 done\n  [ ] Install developer tools (The Apple tools include git, which workspaces need: ",
                k2_core::cli_name!(),
                " git-tools install)\n  [ ] Sign in to an AI tool\n  [ ] Agent reports: not answered, so agents send none. Answer: ",
                k2_core::cli_name!(),
                " setup agent-reports --agents off|cli|all\n  [ ] Make your first agent\n  [ ] Choose your server handle\n  [ ] Connect your phone (Away from home, your phone needs your server handle first.)\n  [ ] Make your own sign-in\nThe app does not show setup lists on this server yet.\n"
            )
        );
        let r = handle_as(true, SKIP_PATH, br#"{"row": "dev_tools"}"#, &Actor::owner_token(), true);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert!(r.body.contains("\n  [-] Install developer tools ("), "{}", r.body);
        let r = handle_as(true, SKIP_PATH, br#"{"row":"nope"}"#, &Actor::owner_token(), true);
        assert_eq!((r.status, r.content_type), ("400 Bad Request", "application/json"));
        assert!(r.body.contains("unknown_row"), "{}", r.body);
        let r = handle_as(false, STATUS_PATH, b"", &Actor::login("ghost"), true);
        assert_eq!((r.status, r.content_type), ("403 Forbidden", "application/json"));
        assert!(r.body.contains("first_run_person_only"), "{}", r.body);
    }

    fn rows_of(r: &CliResponse) -> Vec<Value> {
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        v["rows"].as_array().expect("rows").clone()
    }

    fn dev_row(rows: &[Value]) -> Option<Value> {
        rows.iter().find(|r| r["id"] == json!("dev_tools")).cloned()
    }

    /// The developer-tools step through the route, with git's state
    /// injected (never this machine's): absent while git runs; on a Mac
    /// first, to do, the owner token's only, with `installing` while Apple's
    /// installer is open, then done; on Linux the command, no opener, for
    /// the owner token, Owner and Admin.
    #[test]
    fn the_dev_tools_row_through_the_route() {
        use first_run::DevTools;
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        k2_core::connect_users::add_user("olga", "password123").expect("add");
        k2_core::connect_users::set_role("olga", k2_core::connect_users::Role::Owner).expect("role");
        k2_core::connect_users::add_user("adam", "password123").expect("add");
        k2_core::connect_users::set_role("adam", k2_core::connect_users::Role::Admin).expect("role");
        k2_core::connect_users::add_user("mia", "password123").expect("add");
        let status = |actor: &Actor| rows_of(&handle(false, STATUS_PATH, b"", actor));

        {
            let _git = first_run::dev_tools_for_test(DevTools::NoRow);
            assert_eq!(dev_row(&status(&Actor::owner_token())), None, "git runs: no row");
        }
        {
            let _git = first_run::dev_tools_for_test(DevTools::AppleMissing { installing: false });
            let rows = status(&Actor::owner_token());
            assert_eq!(rows[0], json!({ "id": "dev_tools", "state": "todo", "opens": "dev_tools" }), "first, before llm_sign_in");
            assert_eq!(rows[1]["id"], json!("llm_sign_in"));
            for who in ["olga", "adam", "mia"] {
                assert_eq!(dev_row(&status(&Actor::login(who))), None, "{who}: Apple's installer opens on the server's screen");
            }
            let r = handle(true, SKIP_PATH, br#"{"row":"dev_tools"}"#, &Actor::login("adam"));
            assert_eq!(r.status, "400 Bad Request", "a login can't skip a row it doesn't see");
        }
        {
            let _git = first_run::dev_tools_for_test(DevTools::AppleMissing { installing: true });
            let row = dev_row(&status(&Actor::owner_token())).expect("row");
            assert_eq!(row, json!({ "id": "dev_tools", "state": "todo", "opens": "dev_tools", "note": "installing" }));
        }
        {
            let _git = first_run::dev_tools_for_test(DevTools::AppleDone);
            let row = dev_row(&status(&Actor::owner_token())).expect("row");
            assert_eq!(row, json!({ "id": "dev_tools", "state": "done", "opens": "dev_tools" }));
        }
        {
            let _git = first_run::dev_tools_for_test(DevTools::LinuxMissing { command: "sudo apt install git" });
            let want = json!({ "id": "dev_tools", "state": "todo", "opens": null, "note": "sudo apt install git" });
            assert_eq!(status(&Actor::owner_token())[0], want);
            assert_eq!(dev_row(&status(&Actor::login("olga"))), Some(want.clone()), "an Owner login");
            assert_eq!(dev_row(&status(&Actor::login("adam"))), Some(want), "an Admin login");
            assert_eq!(dev_row(&status(&Actor::login("mia"))), None, "a Member");
            // Skippable like the others.
            let r = handle(true, SKIP_PATH, br#"{"row":"dev_tools"}"#, &Actor::owner_token());
            assert_eq!(dev_row(&rows_of(&r)).expect("row")["state"], json!("skipped"));
        }
    }

    /// An install starting and git starting to run tell every client to
    /// re-read the list (the row turns done without a reload).
    #[test]
    fn git_changes_send_first_run_changed_to_everyone() {
        let mut rx = crate::session_events::sender().subscribe();
        crate::git_tools_routes::setup_list_changed();
        let mut saw = false;
        while let Ok(ev) = rx.try_recv() {
            saw |= matches!(ev, SessionEvent::FirstRunChanged { person: None });
        }
        assert!(saw, "first_run_changed to every socket");
    }
}

#[cfg(test)]
#[path = "first_run_kessel_tests.rs"]
mod kessel_tests;

#[cfg(test)]
#[path = "first_run_getting_started_tests.rs"]
mod getting_started_tests;

#[cfg(test)]
#[path = "first_run_agent_reports_tests.rs"]
mod agent_reports_tests;

#[cfg(test)]
#[path = "first_run_tours_tests.rs"]
mod tours_tests;

#[cfg(test)]
#[path = "first_run_tours_e2e_tests.rs"]
mod tours_e2e_tests;
