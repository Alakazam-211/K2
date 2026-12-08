//! `/cli/app/*` runtime routes (`prd-k2-app-runtime-v1` §8.5, stage 1).
//!
//! Who may do what:
//! - Route floors (`route_policy.rs`) stop Connect logins below the role.
//! - Passports (agents) act only on their own workspace's Apps and
//!   folders. Changing anything (build, deploy, …) also needs switch 1
//!   "Build and run Apps" (`agents_can_manage_skin`); raises need switch 2
//!   "…and manage them end to end"; loosening the wall waits for the
//!   person from every caller (`super::access`, prd-agent-app-permissions
//!   -v1). Without switch 1 the change becomes a held `manage` request for
//!   the owner (S42, `approvals::hold_without_switch`); `apps_manage_off`
//!   is left only for changes outside that list. Deploys adding caps past
//!   the App's approved set, and first installs, are held for every caller
//!   (S20, `grants`).
//! - Members are read-only (`member_read_only`, Q7).
//! - A plain K2 shell tab is a human: treated as the owner (NT5), but it
//!   can't pass a person-present confirm.
//! - App passes, API keys and API sessions are refused (`wrong_credential`).
//!
//! The TCP dispatcher and the per-cell socket both classify the caller as
//! a [`Who`] (the compute classifier) and call [`handle`] (blocking).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use k2_core::connect_users::Role;
use k2_core::deploy::store::{self, AppRow};
use k2_core::deploy::{self, codes};
use serde_json::{json, Value as J};

use crate::cli_response::CliResponse;
pub use crate::compute_routes::Who;

/// Largest request body.
pub const MAX_BODY: usize = 256 * 1024;

/// Every runtime route.
pub const ROUTES: &[&str] = &[
    "/cli/app/data/put",
    "/cli/app/label/return",
    "/cli/app/label/take",
    "/cli/app/box",
    "/cli/app/box/auto-prepare",
    "/cli/app/box/auto-prepare/retry",
    "/cli/app/box/podman/uninstall",
    "/cli/app/box/prepare",
    "/cli/app/box/unprep",
    "/cli/app/build",
    "/cli/app/config",
    "/cli/app/deploy",
    "/cli/app/deployment",
    "/cli/app/engine/install",
    "/cli/app/engine/status",
    "/cli/app/errors",
    "/cli/app/exception",
    "/cli/app/exec",
    "/cli/app/history",
    "/cli/app/inspect",
    "/cli/app/install",
    "/cli/app/link",
    "/cli/app/link/rotate",
    "/cli/app/list",
    "/cli/app/logs",
    "/cli/app/restart",
    "/cli/app/rollback",
    "/cli/app/shell",
    "/cli/app/start",
    "/cli/app/stop",
    "/cli/app/uninstall",
    "/cli/app/validate",
];

/// POST-only rows (`require_post` → 405 on GET).
pub const POST_ROUTES: &[&str] = &[
    "/cli/app/data/put",
    "/cli/app/label/return",
    "/cli/app/label/take",
    "/cli/app/box/auto-prepare",
    "/cli/app/box/auto-prepare/retry",
    "/cli/app/box/podman/uninstall",
    "/cli/app/box/prepare",
    "/cli/app/box/unprep",
    "/cli/app/build",
    "/cli/app/config",
    "/cli/app/deploy",
    "/cli/app/engine/install",
    "/cli/app/exception",
    "/cli/app/exec",
    "/cli/app/install",
    "/cli/app/link/rotate",
    "/cli/app/restart",
    "/cli/app/rollback",
    "/cli/app/start",
    "/cli/app/stop",
    "/cli/app/uninstall",
    "/cli/app/validate",
];

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
        || super::egress_routes::ROUTES.contains(&p)
        || super::box_service_routes::ROUTES.contains(&p)
        || door_route(p)
        || super::ownership::ROUTES.contains(&p)
        || super::seal::ROUTES.contains(&p)
        || super::resources::ROUTES.contains(&p)
        || super::data_files::ROUTES.contains(&p)
        || super::rehost::ROUTES.contains(&p)
        || super::domains::ROUTES.contains(&p)
        || super::move_plan::ROUTES.contains(&p)
        || super::test_guests::ROUTES.contains(&p)
        || super::handover::ROUTES.contains(&p)
        || super::sdk::ROUTES.contains(&p)
        || super::expose::ROUTES.contains(&p)
        || super::link_files::ROUTES.contains(&p)
        // 0.46.9: k2 app auth, the sign-in door's switches (auth_routes.rs).
        || super::auth_routes::ROUTES.contains(&p)
        || super::init::ROUTES.contains(&p)
        || super::updates_routes::ROUTES.contains(&p)
        // 0.46.7 (prd-tauri-core-0467-v1 TC-15): k2 app status.
        || super::status::ROUTES.contains(&p)
        // 0.46.11: k2 app db connect|status|check|disconnect (db_connect.rs).
        || super::db_connect::ROUTES.contains(&p)
        // Supabase-compatible layer (lane A): k2 app compat|identity|user meta.
        || super::compat::routes::ROUTES.contains(&p)
        || super::user_import::ROUTES.contains(&p)
        // App cron: k2 app cron add|list|rm|run-now|logs (cron.rs).
        || super::cron::ROUTES.contains(&p)
        // 0.46.9: the suite App catalog and the one-click install.
        || super::catalog_routes::ROUTES.contains(&p)
        // 0.46.16: "Get this server ready for Apps" and the live sessions read.
        || super::ready_offer::ROUTES.contains(&p)
        // Supabase-compat lane D: k2 app storage (compat/storage_routes.rs).
        || super::compat::storage_routes::ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
        || super::egress_routes::POST_ROUTES.contains(&p)
        || super::box_service_routes::POST_ROUTES.contains(&p)
        || door_post_route(p)
        // Hand over, park, unpark, release (slice D): all POST.
        || super::ownership::ROUTES.contains(&p)
        || super::seal::POST_ROUTES.contains(&p)
        || super::resources::POST_ROUTES.contains(&p)
        // 0.46.4: rm and mv change an App's data; ls and get read it.
        || super::data_files::POST_ROUTES.contains(&p)
        // 0.46.4 (update continuity S2): run one App now, its settings.
        || super::rehost::POST_ROUTES.contains(&p)
        // 0.46.4: extra hostnames for an App (domains.rs).
        || super::domains::POST_ROUTES.contains(&p)
        || super::move_plan::POST_ROUTES.contains(&p)
        || super::test_guests::POST_ROUTES.contains(&p)
        // 0.46.5: App handover (handover.rs).
        || super::handover::POST_ROUTES.contains(&p)
        // 0.46.6: k2 app sdk add|kit (sdk.rs).
        || super::sdk::POST_ROUTES.contains(&p)
        // 0.46.7: a public URL for an installed App (expose.rs).
        || super::expose::POST_ROUTES.contains(&p)
        // 0.46.7: link files as an App setting (link_files.rs).
        || super::link_files::POST_ROUTES.contains(&p)
        || super::auth_routes::POST_ROUTES.contains(&p)
        // 0.46.7: k2 app init --template (init.rs).
        || super::init::POST_ROUTES.contains(&p)
        // 0.46.7: k2 app updates key|token set, push, promote, rollback, pull.
        || super::updates_routes::POST_ROUTES.contains(&p)
        // 0.46.11: k2 app db connect|check|disconnect (db_connect.rs).
        || super::db_connect::POST_ROUTES.contains(&p)
        || super::compat::routes::POST_ROUTES.contains(&p)
        || super::user_import::ROUTES.contains(&p)
        // App cron: k2 app cron add|rm|run-now (cron.rs).
        || super::cron::POST_ROUTES.contains(&p)
        // 0.46.9: k2 app install --catalog, k2 app catalog retry.
        || super::catalog_routes::POST_ROUTES.contains(&p)
        || super::ready_offer::POST_ROUTES.contains(&p)
        || super::compat::storage_routes::POST_ROUTES.contains(&p)
}

/// The 0.46.1 door's routes (lane 2): audit, quotas, suspend/resume and
/// remote passes, each in its own module.
fn door_route(p: &str) -> bool {
    super::audit::ROUTES.contains(&p)
        || super::requests::ROUTES.contains(&p)
        || super::quotas::ROUTES.contains(&p)
        || super::suspend::ROUTES.contains(&p)
}

fn door_post_route(p: &str) -> bool {
    super::quotas::POST_ROUTES.contains(&p) || super::suspend::POST_ROUTES.contains(&p)
}

// ── refusals ─────────────────────────────────────────────────────────

#[derive(Debug)]
pub(crate) struct Refusal {
    pub code: &'static str,
    pub status: u16,
    pub hint: String,
    pub extra: Option<J>,
}

pub(crate) type R<T> = Result<T, Refusal>;

pub(crate) fn no(code: &'static str, status: u16, hint: impl Into<String>) -> Refusal {
    Refusal { code, status, hint: hint.into(), extra: None }
}

impl From<super::supervisor::Fail> for Refusal {
    fn from(f: super::supervisor::Fail) -> Self {
        no(f.code, f.status, f.message)
    }
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        202 => "202 Accepted",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

/// The route answer: `200` with the JSON, `202` when the JSON says the
/// change is held for the owner (`status: held`, exit 2 in the CLI), or
/// the refusal.
pub(crate) fn respond(r: R<J>) -> CliResponse {
    match r {
        Ok(v) if v.get("status").and_then(J::as_str) == Some("held") => {
            CliResponse { status: "202 Accepted", content_type: "application/json", body: v.to_string() }
        }
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => refusal_response(&e),
    }
}

pub(crate) fn refusal_response(r: &Refusal) -> CliResponse {
    let mut err = json!({ "code": r.code, "hint": r.hint });
    if let Some(J::Object(m)) = &r.extra {
        for (k, v) in m {
            err[k] = v.clone();
        }
    }
    CliResponse { status: status_line(r.status), content_type: "application/json", body: json!({ "error": err }).to_string() }
}

pub fn too_large() -> CliResponse {
    refusal_response(&no(codes::BAD_REQUEST, 413, format!("request bodies here are at most {} KiB", MAX_BODY / 1024)))
}

/// A runtime route's request body cap: [`MAX_BODY`], except `k2 app exec`,
/// whose body carries the command's stdin (0.46.11, 64 MiB as base64).
pub fn max_body(path: &str) -> usize {
    if path == "/cli/app/exec" {
        super::exec::EXEC_MAX_BODY
    } else if path == super::user_import::IMPORT {
        super::user_import::MAX_BODY
    } else {
        MAX_BODY
    }
}

/// [`too_large`] for `path`'s own cap.
pub fn too_large_for(path: &str) -> CliResponse {
    if path == "/cli/app/exec" {
        return refusal_response(&no(
            codes::BAD_REQUEST,
            413,
            format!("{CLI_NAME} app exec carries {} MiB of stdin at most", k2_root_proto::engine::MAX_EXEC_STDIN >> 20),
        ));
    }
    too_large()
}

/// 404 for every runtime route while Apps (beta) are off on this server.
pub fn dark() -> CliResponse {
    refusal_response(&no(codes::APPS_OFF, 404, APPS_OFF_HINT))
}

/// Where the owner turns Apps (beta) back on.
pub const APPS_OFF_HINT: &str = "Apps are off on this server: the owner turns them on in Settings → Cores → Apps → \
     This server (or K2_APPS=1)";

pub(crate) fn db_err(e: impl std::fmt::Display) -> Refusal {
    no("db_error", 500, e.to_string())
}

// ── who ──────────────────────────────────────────────────────────────

pub(crate) fn ws_handle(project_id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(project_id).unwrap_or_else(|_| project_id.to_string())
}

/// The audit actor for a caller (`agent:<ws>` | `owner` | `user:<name>`).
pub(crate) fn actor(who: &Who) -> String {
    match who {
        Who::Owner => "owner".into(),
        Who::Login { username, role: Role::Owner } => format!("owner:{username}"),
        Who::Login { username, .. } => format!("user:{username}"),
        Who::Agent { project_id, .. } => format!("agent:{}", ws_handle(project_id)),
        Who::Shell { project_id, .. } => format!("shell:{}", ws_handle(project_id)),
        Who::Wrong => "wrong-credential".into(),
        Who::Invalid => "-".into(),
    }
}

pub(crate) fn need_credential(who: &Who) -> R<()> {
    match who {
        Who::Invalid => Err(no(codes::FORBIDDEN, 403, "invalid or missing token")),
        Who::Wrong => Err(no(codes::WRONG_CREDENTIAL, 403, "App passes, API keys and API sessions can't manage Apps")),
        _ => Ok(()),
    }
}

/// The agent's workspace when the caller is a passport: an agent's, or a
/// K2 shell tab's. A shell tab is agent-level, the vault's rule (KV15):
/// every process started in the tab (an LLM CLI included) carries the
/// tab's passport, so it gets what that workspace's agent gets, never the
/// owner's or an Admin's rights. A person uses their own login for those.
pub(crate) fn agent_ws(who: &Who) -> Option<&str> {
    match who {
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => Some(project_id.as_str()),
        _ => None,
    }
}

/// Appended to a refusal a shell tab can get on a person's App action:
/// what to do instead.
pub(crate) const SHELL_TAB_NOTE: &str = concat!(
    "A ",
    k2_core::product_name!(),
    " shell tab counts as its workspace's agent (anything started in it carries the tab's passport): ask your person, \
     or a person does it from their own login (",
    k2_core::product_name!(),
    " Settings, or ",
    k2_core::cli_name!(),
    " from a terminal outside ",
    k2_core::product_name!(),
    ")"
);

/// A refusal's hint, plus [`SHELL_TAB_NOTE`] when the caller is a shell tab.
pub(crate) fn for_caller(who: &Who, hint: impl Into<String>) -> String {
    let hint = hint.into();
    if matches!(who, Who::Shell { .. }) {
        format!("{hint}. {SHELL_TAB_NOTE}")
    } else {
        hint
    }
}

/// Agents need switch 1 "Build and run Apps" to change anything; humans
/// pass; Members are read-only (`super::access::need_build`).
pub(crate) fn need_build(who: &Who) -> R<()> {
    super::access::need_build(who)
}

/// The pre-0.46.3 name of [`need_build`] (kept for lanes built on it).
#[allow(dead_code)]
pub(crate) fn need_manage(who: &Who) -> R<()> {
    super::access::need_build(who)
}

#[derive(Debug, Clone)]
pub(crate) struct Ws {
    pub id: String,
    pub path: String,
}

pub(crate) fn ws_by_id(id: &str) -> Option<Ws> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let p = k2_core::db::schema::Project::get(&conn, id).ok()?;
    Some(Ws { id: p.id, path: p.path })
}

pub(crate) fn ws_by_token(token: &str) -> Option<Ws> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(w) = ws_by_id(t) {
        return Some(w);
    }
    let path = crate::workspace_msg::resolve_workspace(t).or_else(|| {
        t.starts_with('/')
            .then(|| dunce::canonicalize(&t).ok())
            .flatten()
            .and_then(|c| crate::workspace_msg::resolve_workspace(&c.to_string_lossy()))
    })?;
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)?
    };
    ws_by_id(&id)
}

/// The workspace a call acts for: a passport's own (naming another is
/// `forbidden`); others name one with `workspace`.
pub(crate) fn target_ws(who: &Who, requested: Option<&str>) -> R<Ws> {
    let requested = requested.map(str::trim).filter(|s| !s.is_empty());
    let own = match who {
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => Some(project_id.as_str()),
        _ => None,
    };
    if let Some(own) = own {
        let ws = ws_by_id(own).ok_or_else(|| no(codes::FORBIDDEN, 404, "your workspace is not registered"))?;
        if let Some(req) = requested {
            if ws_by_token(req).is_none_or(|o| o.id != ws.id) {
                return Err(no(codes::FORBIDDEN, 403, "an agent acts only for its own workspace"));
            }
        }
        return Ok(ws);
    }
    let req = requested.ok_or_else(|| no(codes::BAD_REQUEST, 400, "name the workspace (--workspace)"))?;
    ws_by_token(req).ok_or_else(|| no(codes::BAD_REQUEST, 404, format!("no workspace '{req}'")))
}

/// A folder an agent names must be inside its own workspace.
pub(crate) fn resolve_folder(who: &Who, raw: &str) -> R<PathBuf> {
    let p = Path::new(raw.trim());
    if !p.is_absolute() {
        return Err(no(codes::BAD_REQUEST, 400, "give the folder as an absolute path"));
    }
    let canon = dunce::canonicalize(&p).map_err(|e| no(codes::BAD_REQUEST, 400, format!("{}: {e}", p.display())))?;
    if let Some(ws) = agent_ws(who) {
        let w = ws_by_id(ws).ok_or_else(|| no(codes::FORBIDDEN, 404, "your workspace is not registered"))?;
        let root = dunce::canonicalize(&w.path).unwrap_or_else(|_| PathBuf::from(&w.path));
        if !canon.starts_with(&root) {
            return Err(no(
                codes::FOLDER_OUTSIDE_WORKSPACE,
                403,
                format!("an agent builds Apps only from folders inside its workspace ({})", root.display()),
            ));
        }
    }
    Ok(canon)
}

/// The signer recorded on a Seed (§9.1 `seeds.signer`).
pub(crate) fn signer(who: &Who) -> String {
    match who {
        Who::Agent { project_id, .. } => format!("agent:{}", ws_handle(project_id)),
        Who::Login { username, role: Role::Owner } => format!("owner:{username}"),
        Who::Login { username, .. } => format!("user:{username}"),
        _ => "owner".into(),
    }
}

// ── body helpers ─────────────────────────────────────────────────────

pub(crate) fn json_body(body: &[u8]) -> R<J> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    let v: J = serde_json::from_slice(body).map_err(|e| no(codes::BAD_REQUEST, 400, format!("invalid JSON body: {e}")))?;
    if !v.is_object() {
        return Err(no(codes::BAD_REQUEST, 400, "expected a JSON object"));
    }
    Ok(v)
}

pub(crate) fn s<'a>(v: &'a J, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty())
}

pub(crate) fn b(v: &J, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn validate_opts(v: &J) -> deploy::validate::Options {
    deploy::validate::Options { types: b(v, "types"), checker: None }
}

// ── entry ────────────────────────────────────────────────────────────

/// Route a runtime request. Blocking.
pub fn handle(path: &str, who: Who, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    // Every held answer says where the owner sees it, whether it reused an
    // earlier request, and raises the permission card when cards are on
    // (0.46.4, `approvals::enrich_held`).
    let caller = who.clone();
    // 0.46.17: `--assign <login>` names who a held request's card goes to;
    // checked before anything runs.
    let assign = match super::held_cards::assign_param(params) {
        Ok(a) => a,
        Err(e) => return respond(Err(e)),
    };
    super::held_cards::with_assign(assign, || {
        // An agent passport is the label caller for everything below, so the
        // hostname step (`attach_hostname`) knows it's an agent's call
        // (security review D); other callers keep the fail-closed default.
        let resp = if matches!(who, Who::Agent { .. }) {
            crate::label_owner::with_caller(crate::label_owner::Caller::Agent, || handle_inner(path, who, body, params))
        } else {
            handle_inner(path, who, body, params)
        };
        super::approvals::enrich_held(&caller, resp)
    })
}

fn handle_inner(path: &str, who: Who, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    if !deploy::enabled() {
        return dark();
    }
    super::supervisor::ensure_started();
    // Q7: a Member login sees Apps and changes nothing (the route floors
    // say so for the TCP door; this holds on every door).
    if is_post_route(path) {
        if let Err(e) = super::access::member_read_only(&who) {
            return respond(Err(e));
        }
        // 0.46.5: an App whose handover is applying takes no write.
        if let Some(busy) = super::handover::refuse_if_busy(path, body) {
            return respond(Err(busy));
        }
    }
    // S42: an agent without "Build and run Apps" gets a held request for
    // the owner instead of a refusal.
    if let Some(held) = super::approvals::hold_without_switch(path, &who, body) {
        return respond(held);
    }
    // 0.46.5 (handover §4.9): B reads an App it accepted until the card
    // is answered.
    let _shadow = (!is_post_route(path) && super::handover::SHADOW_READS.contains(&path)).then(ShadowRead::enter);
    let r = match path {
        // Box prep (S10): the doctor for anyone with a credential, prepare
        // for the owner only.
        "/cli/app/box" => super::box_prep::box_route(&who),
        // 0.46.7 (TC-15): how is my App, in one answer.
        "/cli/app/status" => super::status::route(&who, params),
        "/cli/app/box/prepare" => json_body(body).and_then(|v| super::box_prep::prepare_route(&who, &v)),
        // Lane P: the owner removes K2's Podman bundle.
        "/cli/app/box/podman/uninstall" => json_body(body).and_then(|v| super::podman_install::uninstall_route(&who, &v)),
        // 0.46.3 F8: the owner undoes box prep; F6: the owner's Retry of a
        // blocked (or undone) automatic prep.
        "/cli/app/box/unprep" => json_body(body).and_then(|v| super::box_unprep::route(&who, &v)),
        "/cli/app/box/auto-prepare/retry" => json_body(body).and_then(|_| super::auto_prepare::retry_route(&who)),
        // 0.46.16: the owner turns automatic prep on or off from a terminal.
        "/cli/app/box/auto-prepare" => json_body(body).and_then(|v| super::auto_prepare::set_route(&who, &v)),
        // 0.46.16: the owner's "Get this server ready for Apps" card.
        "/cli/app/box/ready-offer" => super::ready_offer::status_route(&who),
        "/cli/app/box/ready-offer/trigger" => json_body(body).and_then(|v| super::ready_offer::trigger_route(&who, &v)),
        "/cli/app/box/ready-offer/dismiss" => json_body(body).and_then(|v| super::ready_offer::dismiss_route(&who, &v)),
        "/cli/app/box/ready-offer/run" => json_body(body).and_then(|_| super::ready_offer::run_route(&who)),
        "/cli/app/box/ready-offer/restart" => json_body(body).and_then(|v| super::ready_offer::restart_route(&who, &v)),
        "/cli/app/sessions/live" => super::ready_offer::sessions_live_route(&who),
        // The guarded engine (S11): the owner installs or updates it.
        "/cli/app/engine/install" => json_body(body).and_then(|v| super::engine_install::install_route(&who, &v)),
        // 0.46.4 (update continuity R9): installed vs running vs this K2,
        // linger, the heal; read-only.
        "/cli/app/engine/status" => super::engine_heal::status_route(),
        // 0.46.4 (update continuity S2): the re-host wave, one App now, and
        // its per-App update settings.
        "/cli/app/rehost" => super::rehost::status_route(&who, params),
        "/cli/app/rehost/run" => super::rehost::run_route(&who, body),
        "/cli/app/rehost/policy" => super::rehost::policy_route(&who, body),
        "/cli/app/build" => build(&who, body),
        // 0.46.3: an agent moves its own --cmd service in: its data, then
        // its public label (legacy.rs, data_put.rs, labels.rs).
        "/cli/app/data/put" => super::data_put::route(&who, body),
        // 0.46.4: read it back, list it, tidy it (data_files.rs).
        p if super::data_files::ROUTES.contains(&p) => super::data_files::handle(p, &who, body, params),
        // 0.46.4: any subdomain of its workspace on the App (domains.rs).
        p if super::domains::ROUTES.contains(&p) => super::domains::handle(p, &who, body, params),
        // 0.46.4: every step of a move, one owner approval (move_plan.rs).
        p if super::move_plan::ROUTES.contains(&p) => super::move_plan::handle(p, &who, body, params),
        // 0.46.4: test guests of one App, a person's (test_guests.rs).
        p if super::test_guests::ROUTES.contains(&p) => super::test_guests::handle(p, &who, body, params),
        // 0.46.5: App handover, one App from one agent to another (handover.rs).
        p if super::handover::ROUTES.contains(&p) => super::handover::handle(p, &who, body, params),
        p if super::labels::ROUTES.contains(&p) => super::labels::handle(p, &who, body),
        // 0.46.6: @k2/server and Sew's App kit into an App folder (sdk.rs).
        p if super::sdk::ROUTES.contains(&p) => super::sdk::handle(p, &who, body, params),
        // 0.46.7: k2 app links (link_files.rs).
        p if super::link_files::ROUTES.contains(&p) => super::link_files::handle(p, &who, body, params),
        // 0.46.9: k2 app auth (auth_routes.rs).
        p if super::auth_routes::ROUTES.contains(&p) => super::auth_routes::handle(p, &who, body, params),
        // 0.46.7: k2 app init --template tauri|static|node-api (init.rs).
        super::init::ROUTE => super::init::route(&who, body),
        // 0.46.9: k2 app doctor --store, a Tauri repo's store checklist.
        super::init::STORE_ROUTE => super::init::store_route(&who, body),
        // 0.46.7: the update feed, k2 app updates … (updates_routes.rs).
        p if super::updates_routes::ROUTES.contains(&p) => super::updates_routes::handle(p, &who, body, params),
        // 0.46.11: an App's database, connected and checked (db_connect.rs).
        p if super::db_connect::ROUTES.contains(&p) => super::db_connect::handle(p, &who, body, params),
        // The Supabase-compatible layer (compat/routes.rs).
        p if super::compat::routes::ROUTES.contains(&p) => super::compat::routes::handle(p, &who, body, params),
        super::user_import::IMPORT => return super::user_import::handle(&who, body),
        // Supabase-compat lane D: buckets, ls, import, verify, the signing key.
        p if super::compat::storage_routes::ROUTES.contains(&p) => super::compat::storage_routes::handle(p, &who, body, params),
        // App cron: the daemon calls the App's route on a schedule (cron.rs).
        p if super::cron::ROUTES.contains(&p) => super::cron::handle(p, &who, body, params),
        // 0.46.9: the suite App catalog and the one-click install job
        // (catalog_routes.rs, catalog_job.rs).
        p if super::catalog_routes::ROUTES.contains(&p) => super::catalog_routes::handle(p, &who, body, params),
        "/cli/app/validate" => validate(&who, body),
        "/cli/app/install" => install(&who, body),
        "/cli/app/deploy" => deploy_route(&who, body),
        "/cli/app/rollback" => rollback(&who, body),
        "/cli/app/stop" => stop(&who, body),
        "/cli/app/start" => start(&who, body, store::KIND_START),
        "/cli/app/restart" => start(&who, body, store::KIND_RESTART),
        "/cli/app/deployment" => deployment(&who, params),
        "/cli/app/config" => config(&who, body),
        "/cli/app/list" => list(&who, params),
        "/cli/app/inspect" => inspect(&who, params),
        "/cli/app/history" => history(&who, params),
        "/cli/app/logs" => logs(&who, params),
        "/cli/app/errors" => errors(&who, params),
        "/cli/app/uninstall" => uninstall(&who, body),
        // 0.46.7: a public URL on (or off) with no re-create (expose.rs).
        "/cli/app/expose" => super::expose::route(&who, body),
        "/cli/app/link" => link(&who, params),
        "/cli/app/link/rotate" => link_rotate(&who, body),
        // The door (0.46.1 lane 2): audit, quotas, suspend, remote passes.
        p if super::audit::ROUTES.contains(&p) => super::audit::handle(&who, params),
        // `k2 app requests`: visitor requests to the App, one row each.
        p if super::requests::ROUTES.contains(&p) => super::requests::handle(&who, params),
        p if super::quotas::ROUTES.contains(&p) => super::quotas::handle(p, &who, body, params),
        p if super::suspend::ROUTES.contains(&p) => super::suspend::handle(p, &who, body, params),
        // Egress (S15) and held widenings.
        p if super::egress_routes::ROUTES.contains(&p) => super::egress_routes::handle(p, &who, body, params),
        // Box services (0.46.0): forwards into the wall, held for the owner.
        p if super::box_service_routes::ROUTES.contains(&p) => super::box_service_routes::handle(p, &who, body, params),
        // Q8 / slice D: who maintains an App when its workspace goes.
        p if super::ownership::ROUTES.contains(&p) => super::ownership::handle(p, &who, body),
        // K-M3 (0.46.3): the App's seal key (status; rotate: owner/switch 2).
        p if super::seal::ROUTES.contains(&p) => super::seal::handle(p, &who, body, params),
        // 0.46.3: box usage and the disk guard's settings (resources.rs).
        p if super::resources::ROUTES.contains(&p) => super::resources::handle(p, &who, body, params),
        // S28 and the process exception.
        "/cli/app/exec" => super::exec::exec_route(&who, body),
        "/cli/app/exception" => super::exception::route(&who, body),
        // A WebSocket: the TCP dispatcher serves it; anything else (the
        // cell socket) is told so.
        "/cli/app/shell" => return super::exec::shell_on_cell(),
        _ => Err(no("not_found", 404, "no such App route")),
    };
    respond(r)
}

/// POST `/cli/app/build {folder, types?}` → the Seed (S6). Deploys nothing.
/// A manifest `build` runs inside the wall where the box has one (S16,
/// guarded: install scripts off), in the reserved `build` slot.
fn build(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let folder = resolve_folder(who, s(&v, "folder").ok_or_else(|| no(codes::BAD_REQUEST, 400, "folder is required"))?)?;
    // C1 (disk guard): a new Seed on ~/.k2 (and the wall's tree).
    let label = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "(folder)".into());
    let ws = folder_ws(who, &folder);
    let paths = super::resources::app_paths(true);
    let need = super::resources::build_need(&folder);
    let extra = match super::resources::app_gate(who, "/cli/app/build", "build", &label, &ws, None, &paths, need, &v, false)? {
        super::resources::Gate::Go(x) => x,
        super::resources::Gate::Held(h) => return Ok(h),
    };
    let (built, wall) = build_seed_with_manifest(who, &folder, &v, super::wall_build::BUILD_SLOT, false)?;
    let size = seed_size(&built.seed.hash);
    let mut out = json!({ "ok": true, "seed": built.seed, "reused": built.reused, "entries": built.entries, "build": wall, "seedSize": size });
    super::resources::decorate(&mut out, extra);
    Ok(out)
}

/// The workspace a folder belongs to (a held build names it): the
/// passport's own, else the registered workspace holding the folder.
fn folder_ws(who: &Who, folder: &Path) -> String {
    if let Some((ws, _)) = who.passport() {
        return ws.to_string();
    }
    crate::workspace_msg::resolve_workspace(&folder.to_string_lossy())
        .and_then(|p| ws_by_token(&p))
        .map(|w| w.id)
        .unwrap_or_default()
}

/// Largest `--manifest` file read.
const MANIFEST_FILE_CAP: u64 = 256 * 1024;

/// A folder staged with an outside manifest (removed on drop).
pub(crate) struct Staged(PathBuf);

impl Staged {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        deploy::seed::unstage(&self.0);
    }
}

/// TC-3 (0.46.7): `manifest` in the body is a file in the caller's
/// workspace (the folder's jail) packed into `folder`'s Seed as its
/// `manifest.json` (TA-7: in the staged copy, so the Seed hash covers it).
/// A folder whose own `manifest.json` differs is refused
/// (`manifest_conflict`). `None` without `manifest`.
fn stage_manifest(who: &Who, folder: &Path, v: &J) -> R<Option<Staged>> {
    let Some(raw) = s(v, "manifest") else { return Ok(None) };
    let file = resolve_folder(who, raw)?;
    let meta = std::fs::metadata(&file).map_err(|e| no(codes::BAD_REQUEST, 400, format!("--manifest {}: {e}", file.display())))?;
    if !meta.is_file() || meta.len() > MANIFEST_FILE_CAP {
        return Err(no(codes::BAD_REQUEST, 400, format!("--manifest {}: a manifest file up to 256 KiB", file.display())));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| no(codes::BAD_REQUEST, 400, format!("--manifest {}: {e}", file.display())))?;
    let m = deploy::manifest::parse(&text).map_err(|e| {
        let at = format!("{}:{}:{}", file.display(), e.line, e.column);
        let mut r = no(codes::MANIFEST_INVALID, 422, format!("--manifest {at}: {}", e.message));
        // The validate report's shape, so the CLI prints the line.
        r.extra = Some(json!({ "report": {
            "ok": false,
            "errors": [{ "code": codes::MANIFEST_INVALID, "message": e.message, "at": at }],
            "warnings": [],
            "checks": ["manifest"],
        }}));
        r
    })?;
    let own = folder.join(deploy::manifest::MANIFEST_FILE);
    if own.is_file() {
        let same = std::fs::read_to_string(&own)
            .ok()
            .and_then(|t| serde_json::from_str::<J>(&t).ok())
            .zip(serde_json::from_str::<J>(&text).ok())
            .is_some_and(|(a, b)| a == b);
        if !same {
            return Err(no(
                codes::MANIFEST_CONFLICT,
                409,
                format!(
                    "{} has its own manifest.json that differs from --manifest {}: {PRODUCT_NAME} reads manifest.json at the Seed's top as the App's \
                     manifest. Remove or rename the folder's copy (a web app manifest belongs in manifest.webmanifest), or deploy without --manifest",
                    folder.display(),
                    file.display()
                ),
            ));
        }
    }
    let staged = deploy::seed::stage_with_manifest(folder, &deploy::seed::build_excludes(&m.exclude), &text).map_err(|e| no(e.code, 422, e.message))?;
    Ok(Some(Staged(staged)))
}

/// A Seed built from a staged copy records the original folder's commit.
fn keep_source_ref(built: &mut deploy::build::Built, folder: &Path) {
    if built.seed.source_ref.is_some() {
        return;
    }
    let Some(head) = deploy::build::git_head(folder) else { return };
    let db = k2_core::db::shared();
    let conn = db.lock();
    if conn
        .execute("UPDATE seeds SET source_ref = COALESCE(source_ref, ?2) WHERE hash = ?1", rusqlite::params![built.seed.hash, head])
        .is_ok()
    {
        built.seed.source_ref = Some(head);
    }
}

/// [`build_seed`] for `folder`, packed with the body's `manifest` when it
/// names one (TC-3).
fn build_seed_with_manifest(who: &Who, folder: &Path, v: &J, slot: &str, scripts: bool) -> R<(deploy::build::Built, J)> {
    match stage_manifest(who, folder, v)? {
        None => build_seed(who, folder, v, slot, scripts),
        Some(staged) => {
            let (mut b, wall) = build_seed(who, staged.path(), v, slot, scripts)?;
            keep_source_ref(&mut b, folder);
            Ok((b, wall))
        }
    }
}

/// The Seed for a folder: built in the wall when the manifest declares a
/// build and the box has the wall (S16), else the folder as it is (stage
/// 1; `build.inWall: false` says why).
fn build_seed(who: &Who, folder: &Path, v: &J, slot: &str, scripts: bool) -> R<(deploy::build::Built, J)> {
    match super::wall_build::build_and_store(slot, folder, &signer(who), &validate_opts(v), scripts)? {
        Ok(done) => Ok(done),
        Err(why) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            match deploy::build::build_folder(&conn, folder, &signer(who), &validate_opts(v)) {
                Ok(b) => {
                    let declared = !b.seed.manifest["build"].as_array().map(Vec::is_empty).unwrap_or(true);
                    let wall = if declared {
                        json!({ "inWall": false, "why": why, "note": "the manifest's build did not run here: the Seed is the folder as it was built outside the wall" })
                    } else {
                        json!({ "inWall": false, "why": why })
                    };
                    Ok((b, wall))
                }
                Err(f) => {
                    let mut r = no(f.code, 422, f.message);
                    r.extra = f.report.map(|rep| json!({ "report": rep }));
                    Err(r)
                }
            }
        }
    }
}

/// POST `/cli/app/validate {folder | seed, types?}` → the report. Changes
/// nothing (POST only for the body).
fn validate(who: &Who, body: &[u8]) -> R<J> {
    need_credential(who)?;
    let v = json_body(body)?;
    let opts = validate_opts(&v);
    // TC-3: `manifest` with a folder validates the folder as it would be
    // packed (the staged copy, removed when this returns).
    let (root, hash, _staged) = if let Some(f) = s(&v, "folder") {
        let folder = resolve_folder(who, f)?;
        let staged = stage_manifest(who, &folder, &v)?;
        (staged.as_ref().map(|st| st.path().to_path_buf()).unwrap_or(folder), None, staged)
    } else if let Some(t) = s(&v, "seed") {
        let row = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            deploy::store::find_seed(&conn, t).map_err(db_err)?
        }
        .ok_or_else(|| no(codes::SEED_NOT_FOUND, 404, format!("no Seed '{t}' ({CLI_NAME} app build prints the hash)")))?;
        deploy::seed::verify(&row.hash).map_err(|e| no(e.code, 409, e.message))?;
        (deploy::seed::seed_path(&row.hash), Some(row.hash), None)
    } else {
        return Err(no(codes::BAD_REQUEST, 400, "give a folder or a seed"));
    };
    let (report, manifest) = deploy::validate::validate_tree(&root, &opts);
    Ok(json!({
        "ok": report.ok,
        "report": report,
        "seed": hash,
        "id": manifest.as_ref().map(|m| m.id.clone()),
        "version": manifest.as_ref().map(|m| m.version.clone()),
    }))
}

// ── S7: install, deploy, rollback, stop/start/restart, config ────────

thread_local! {
    static SHADOW_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While alive, [`app_for`] lets an agent read an App it accepted in a
/// handover (§4.9 shadowing). Reads only.
pub(crate) struct ShadowRead;

impl ShadowRead {
    pub(crate) fn enter() -> ShadowRead {
        SHADOW_READ.with(|c| c.set(true));
        ShadowRead
    }
}

impl Drop for ShadowRead {
    fn drop(&mut self) {
        SHADOW_READ.with(|c| c.set(false));
    }
}

/// The App a call names. A passport sees only its own workspace's Apps (a
/// foreign App is `app_not_found`, never "forbidden": no existence leak).
pub(crate) fn app_for(who: &Who, app_id: Option<&str>) -> R<AppRow> {
    let raw = app_id.ok_or_else(|| no(codes::BAD_REQUEST, 400, "name the App (its App id)"))?.trim().to_ascii_lowercase();
    // 0.46.4 (field report #4): `<workspace>/<app id>`, the form the guest and grant
    // verbs print, names the same App here (its workspace must match).
    let (ws_part, id) = match raw.split_once('/') {
        Some((w, i)) if !w.is_empty() && !i.is_empty() && !i.contains('/') => (Some(w.to_string()), i.to_string()),
        _ => (None, raw.clone()),
    };
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_app(&conn, &id).map_err(db_err)?
    };
    let row = row
        .filter(|r| ws_part.as_deref().is_none_or(|w| ws_by_token(w).is_some_and(|ws| ws.id == r.owner_workspace)))
        .ok_or_else(|| no(codes::APP_NOT_FOUND, 404, format!("no App '{raw}' on this box ({CLI_NAME} app list)")))?;
    let id = raw;
    if let Some(ws) = agent_ws(who) {
        if row.owner_workspace != ws && !(SHADOW_READ.with(|c| c.get()) && super::handover::shadows(ws, &row.app_id)) {
            return Err(no(codes::APP_NOT_FOUND, 404, format!("no App '{id}' in your workspace ({CLI_NAME} app list)")));
        }
    }
    Ok(row)
}

/// `~/.k2/apps/<id>/app.json`: a read-only mirror of the row (§4.4).
/// Editing it does nothing.
pub(crate) fn mirror(app_id: &str) {
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_app(&conn, app_id).ok().flatten()
    };
    if let Some(r) = row {
        let p = deploy::app_dir(app_id).join("app.json");
        let mut v = serde_json::to_value(&r).unwrap_or(J::Null);
        v["_note"] = json!(concat!("Read-only mirror of the App's row. Change it with `", cli_name!(), " app config`; editing this file does nothing."));
        let _ = std::fs::create_dir_all(deploy::app_dir(app_id));
        let _ = k2_core::fs_atomic::atomic_write_str(&p, &(serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"));
    }
}

pub(crate) fn audit_human(app_id: &str, event: &str, who: &Who, payload: J) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = deploy::audit::append(&conn, deploy::audit::SUBJECT_APP, app_id, event, &actor(who), None, &payload) {
        k2_core::log_debug!("[apps] audit {app_id} {event}: {e}");
    }
}

/// POST `/cli/app/install {app, workspace?, tunnel?, memory?, seed?|folder?}`.
/// Creates the App (its `published_services` row with the `(app)`
/// sentinel, AR5), its folder and its front listener; with `tunnel` the
/// URL `<app>.<sub>.k2.dev` points at the front port (one control-plane
/// write, here, never per deploy). With a Seed or folder it deploys too.
/// No `memory` = 512 MiB (F2). The box's pool admits it (`admission`,
/// every caller); an agent past its default limits is held (`limits`).
/// A label another workspace holds is refused naming its agent (N6).
pub(crate) fn install(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app_id = s(&v, "app").ok_or_else(|| no(codes::BAD_REQUEST, 400, "app is required (the App id)"))?.to_ascii_lowercase();
    if let Some((code, msg)) = deploy::app_id_problem(&app_id) {
        return Err(no(code, 400, msg));
    }
    let ws = target_ws(who, s(&v, "workspace"))?;
    // F2: an install with no memory given gets the default 512 MiB (every
    // caller); `none` is an explicit choice (agents: held, limits.rs).
    let memory = match s(&v, "memory") {
        None => Some(super::limits::DEFAULT_MEMORY),
        Some(m) => deploy::parse_memory(m).map_err(|e| no(codes::BAD_REQUEST, 400, e))?,
    };
    let tunnel = b(&v, "tunnel");
    // 0.46.3: the Seed's requires.sew / requires.voice, before anything exists.
    let requires = super::requires::install_precheck(who, &app_id, &v)?;
    // 0.46.4 (prd-app-pg-choice-dualrun-v1 PA7): the App's database, from
    // the Seed's requires.postgres and `pgMajor`. Decided now (a refusal
    // leaves nothing behind), created after the holds below.
    let pg_pick = match v.get("pgMajor") {
        None | Some(J::Null) => None,
        Some(x) => Some(
            x.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| no(codes::BAD_REQUEST, 400, "pgMajor must be a Postgres major number, like 17"))?,
        ),
    };
    let pg_req = requires.as_ref().and_then(|r| r.postgres.as_ref());
    let db_plan = match pg_req.and_then(|p| p.cluster()) {
        // 0.46.11: a named cluster (prd-named-pg-clusters-v1 §9); --pg-major
        // doesn't apply (the cluster's major is fixed).
        Some(c) if pg_pick.is_some() => Err(super::pg_choice::Unmet {
            code: codes::BAD_REQUEST,
            status: 400,
            hint: format!("{app_id} requires the named cluster {}: leave out --pg-major", c.cluster),
            extra: json!({}),
        }),
        Some(c) => super::pg_choice::install_plan_cluster_live(&app_id, &ws.id, c),
        None => super::pg_choice::install_plan_live(&app_id, &ws.id, pg_req.and_then(|p| p.range()), pg_pick),
    }
    .map_err(|u| {
            let mut r = no(u.code, u.status, u.hint);
            r.extra = Some(u.extra);
            r
        })?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if store::get_app(&conn, &app_id).map_err(db_err)?.is_some() {
            return Err(no(codes::APP_EXISTS, 409, format!("App '{app_id}' already exists on this box ({CLI_NAME} app deploy {app_id} …)")));
        }
        let holders: Vec<String> = {
            let mut st = conn.prepare("SELECT project_id FROM published_services WHERE name = ?1").map_err(db_err)?;
            let rows = st.query_map(rusqlite::params![app_id], |r| r.get::<_, String>(0)).map_err(db_err)?;
            rows.collect::<Result<_, _>>().map_err(db_err)?
        };
        if holders.iter().any(|h| h == &ws.id) {
            return Err(no(
                codes::APP_EXISTS,
                409,
                format!("this workspace already publishes a service named '{app_id}'; pick another App id, then move its public label over once the App is live ({CLI_NAME} app label take <app-id> {app_id}; {CLI_NAME} study app-move)"),
            ));
        }
        if let Some(holder) = holders.first() {
            // N6: name the agent that holds it (never its folder).
            let m = super::coordination::maintainer_with(&conn, holder);
            let mut r = no(
                codes::LABEL_TAKEN,
                409,
                format!("'{app_id}' is already a published label on this box, {}; App ids are unique box-wide. Pick another id, or talk to that agent{}", m.phrase(), m.address.as_ref().map(|a| format!(": {CLI_NAME} msg {a} \"…\"")).unwrap_or_default()),
            );
            r.extra = Some(json!({ "owner": m.json() }));
            return Err(r);
        }
    }
    crate::label_owner::check(&app_id, &ws.id, false).map_err(|r| {
        let mut out = no(codes::LABEL_TAKEN, 409, r.message());
        if let Some(o) = r.body.get("owner") {
            out.extra = Some(json!({ "owner": o }));
        }
        out
    })?;
    // Its public label: an existing hostname nobody holds is never an
    // agent's to repoint; a person only with transfer (domain add's rule).
    let transfer = tunnel && super::labels::may_repoint(who, &ws.id, &app_id, b(&v, "transfer"))?;
    // §4.3 admission-lite: the box's App memory pool (every caller).
    super::admission::check_memory(&app_id, memory)?;
    // C2 (disk guard), before the limits hold and before any folder: a
    // walled App's first start copies its image.
    let walled = s(&v, "engine") != Some("process");
    let disk_extra = match super::resources::app_gate(
        who,
        "/cli/app/install",
        "install",
        &app_id,
        &ws.id,
        None,
        &super::resources::app_paths(walled),
        if walled { super::resources::WALLED_FIRST_START } else { 0 },
        &v,
        true,
    )? {
        super::resources::Gate::Go(x) => x,
        super::resources::Gate::Held(h) => return Ok(h),
    };
    // Switch-1 default limits: past them the install waits for the owner.
    if let Some(bound) = super::limits::bound(who) {
        let over = super::limits::install_overages(&bound, memory, tunnel)?;
        if !over.is_empty() {
            return super::limits::hold(who, "/cli/app/install", &v, &bound, over);
        }
    }
    let tunnel_cfg = if tunnel {
        Some(crate::publish_runtime::nested_preflight().map_err(|e| no(codes::ENGINE_UNAVAILABLE, 503, e.message))?)
    } else {
        None
    };
    // 0.46.3: a new App starts walled (the guarded container), even on a
    // box whose owner opted into the unwalled process engine; that engine
    // only when the install asks for it (`engine: process`) and the box
    // allows it (`install_isolation`).
    let isolation = match install_isolation(who, &v)? {
        Ok(iso) => iso,
        Err(held) => return Ok(held),
    };
    if isolation == "container" && k2_root_proto::apps::AppId::parse(&app_id).is_none() {
        return Err(no(
            codes::APP_ID_INVALID,
            400,
            format!("App id '{app_id}' doesn't fit the guarded engine (at most 32 characters, no '--'): pick a shorter id"),
        ));
    }
    // PA7/PA8: create the workspace's database (and its DATABASE_URL
    // reference) now that every hold has passed; the same gates as
    // `k2 db create --major` for an agent.
    let database = match &db_plan {
        super::pg_choice::InstallDb::Nothing => None,
        super::pg_choice::InstallDb::Fits(name, major) => Some(json!({ "name": name, "major": major, "created": false })),
        super::pg_choice::InstallDb::Create(m) => Some(
            crate::sql::routes::create_for_app_install(&ws.id, &ws.path, *m, agent_ws(who).is_some())
                .map_err(|(st, code, hint)| no(code, st, hint))?,
        ),
    };
    let dir = deploy::app_dir(&app_id);
    std::fs::create_dir_all(dir.join("logs")).map_err(|e| no("io_error", 500, e.to_string()))?;
    let actor_s = actor(who);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let svc = k2_core::published_services::insert(
            &conn,
            &ws.id,
            &app_id,
            k2_core::published_services::CMD_APP_SENTINEL,
            &dir.to_string_lossy(),
            0,
            if tunnel { k2_core::published_services::EXPOSE_TUNNEL } else { k2_core::published_services::EXPOSE_LOCAL },
            k2_core::published_services::DESIRED_STOPPED,
            k2_core::published_services::KIND_CMD,
            "",
        )
        .map_err(db_err)?;
        store::insert_app(
            &conn,
            &store::NewApp {
                app_id: &app_id,
                service_id: &svc.id,
                seed_id: None,
                owner_workspace: &ws.id,
                isolation,
                memory_limit_bytes: memory,
                front_port: 0,
                created_by: &actor_s,
            },
        )
        .map_err(db_err)?;
        store::set_state(&conn, &app_id, store::STATE_STOPPED, Some("installed; no Seed deployed yet")).map_err(db_err)?;
    }
    let undo = |why: String| -> Refusal {
        super::supervisor::forget(&app_id);
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = store::delete_app(&conn, &app_id);
        let _ = k2_core::published_services::delete(&conn, &ws.id, &app_id);
        no(codes::ENGINE_UNAVAILABLE, 503, why)
    };
    let row = app_for(&Who::Owner, Some(&app_id))?;
    let port = match super::supervisor::ensure_front(&row) {
        Ok(p) => p,
        Err(f) => return Err(undo(f.message)),
    };
    if let Some((cfg, _)) = tunnel_cfg {
        if let Err(e) = crate::publish_runtime::attach_hostname(&ws.id, &app_id, port, &cfg.token, &cfg.subdomain, false) {
            return Err(undo(format!("the URL step failed: {e}")));
        }
    }
    // 0.46.11 (prd-app-database-integrations-v1 §4.8): a Seed's
    // requires.postgres (or --pg-major) goes through `k2 app db connect`'s
    // code: the App gets its own login and its DATABASE_URL (and
    // DATABASE_MIGRATE_URL) before its first start, never the agent's DSN.
    // The install's gates above are the connect's (one hold, not two).
    let mut database = database;
    if let Some(name) = database.as_ref().and_then(|d| d["name"].as_str()).map(str::to_string) {
        match super::db_connect::connect_for_install(&actor(who), &app_id, &name) {
            Ok(c) => {
                if let Some(d) = database.as_mut() {
                    d["connect"] = json!({ "as": c["as"], "roles": c["roles"], "secrets": c["secrets"], "doorOpen": c["doorOpen"] });
                }
            }
            Err(e) => {
                let _ = undo(String::new());
                return Err(no(e.code, e.status, format!("{app_id} needs Postgres and connecting it to {name} failed, so it wasn't installed: {}", e.hint)));
            }
        }
    }
    audit_human(&app_id, "install", who, json!({ "workspace": ws.id, "tunnel": tunnel, "frontPort": port, "memoryLimitBytes": memory, "transfer": transfer }));
    mirror(&app_id);
    let _ = crate::session_events::emit(crate::session_events::SessionEvent::PublishServicesChanged { project_id: ws.id.clone() });
    let mut out = json!({ "ok": true, "app": app_for(&Who::Owner, Some(&app_id))?, "frontPort": port });
    if let Some(d) = database {
        out["database"] = d;
    }
    if s(&v, "seed").is_some() || s(&v, "folder").is_some() {
        let mut dv = v.clone();
        dv["app"] = json!(app_id);
        // The install passed the disk guard: its first deploy isn't
        // checked again.
        let d = super::resources::with_guard_done(|| deploy_inner(who, &dv))?;
        // A first install held for the owner (S20): the App exists, its
        // deploy waits (exit 2 in the CLI).
        if d.get("status").and_then(J::as_str) == Some("held") {
            out["status"] = json!("held");
            out["request"] = d["request"].clone();
            out["hint"] = d["hint"].clone();
        }
        out["deploy"] = d;
    }
    super::resources::decorate(&mut out, disk_extra);
    Ok(out)
}

/// A new App's isolation when the install names none: always `container`
/// (the guarded engine). Before 0.46.3's fix a box whose owner opted into
/// the unwalled process engine (the preview carry-over) gave every new App
/// `process`; now that engine is only ever an explicit ask.
pub(crate) fn default_isolation() -> &'static str {
    "container"
}

/// The isolation an install asks for (`engine`: `guarded`|`container`,
/// default, or `process`). `process` needs the owner's opt-in on this box
/// (`K2_APPS_PROCESS` / `appsProcessEngine`, else `409
/// engine_unavailable`); the owner, an Admin or a shell tab picks it at
/// once (the opt-in is the owner's standing choice for that dev box); an
/// agent's ask lowers the wall, so it is a held request the owner approves
/// in person (`Err(held answer)`), replayed as the agent.
fn install_isolation(who: &Who, v: &J) -> R<Result<&'static str, J>> {
    match s(v, "engine") {
        None | Some("guarded") | Some("container") => Ok(Ok(default_isolation())),
        Some("process") => {
            if !deploy::process_engine_enabled() {
                return Err(no(codes::ENGINE_UNAVAILABLE, 409, deploy::PROCESS_ENGINE_OFF_HINT));
            }
            let Some(ws) = agent_ws(who) else { return Ok(Ok("process")) };
            if super::approvals::manage_approved_now() {
                return Ok(Ok("process"));
            }
            let label = s(v, "app").unwrap_or("(new App)").to_ascii_lowercase();
            let r = super::approvals::file(&super::approvals::Filing {
                who,
                kind: k2_core::app_grace::requests::KIND_MANAGE,
                app: None,
                label: &label,
                workspace: ws,
                body: json!({ "route": "/cli/app/install", "body": v }),
                diff: json!({ "lines": [format!("{CLI_NAME} app install {label} --engine process")], "route": "/cli/app/install" }),
                summary: format!("install {label} on the unwalled process engine"),
                reasons: vec![super::access::WHY_LOOSEN.to_string()],
                reason: s(v, "reason"),
            })?;
            Ok(Err(super::approvals::held_answer(&r)))
        }
        Some(other) => Err(no(codes::BAD_REQUEST, 400, format!("engine is guarded or process, not '{other}'"))),
    }
}

/// The Seed a deploy names: a stored one, or a folder built now (in the
/// App's own wall when its manifest declares a build, S16; install
/// scripts only on the open path).
fn seed_for_deploy(who: &Who, app: &AppRow, v: &J) -> R<String> {
    if let Some(f) = s(v, "folder") {
        let folder = resolve_folder(who, f)?;
        let scripts = app.path == "open";
        let slot = if k2_root_proto::apps::AppId::parse(&app.app_id).is_some() { app.app_id.as_str() } else { super::wall_build::BUILD_SLOT };
        return build_seed_with_manifest(who, &folder, v, slot, scripts).map(|(b, _)| b.seed.hash).map_err(|r| {
            // The failure history, and the App's agent hears (0.46.3).
            let extra = r.extra.as_ref();
            super::failures::build_failed(&super::failures::BuildFail {
                app_id: &app.app_id,
                actor: &actor(who),
                code: r.code,
                reason: &r.hint,
                step: extra.and_then(|e| e["buildStep"].as_str()),
                log: extra.and_then(|e| e["buildLog"].as_str()),
            });
            r
        });
    }
    let t = s(v, "seed").ok_or_else(|| no(codes::BAD_REQUEST, 400, "give a seed (hash) or a folder"))?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::find_seed(&conn, t).map_err(db_err)?
    }
    .ok_or_else(|| no(codes::SEED_NOT_FOUND, 404, format!("no Seed '{t}' ({CLI_NAME} app build prints the hash)")))?;
    if row.report.get("ok").and_then(|x| x.as_bool()) != Some(true) {
        return Err(no(codes::SEED_INVALID, 422, "this Seed's validate report has errors; it can't be deployed"));
    }
    Ok(row.hash)
}

/// A Seed's size, file count and heaviest paths (`seed::measure`), for the
/// build and deploy answers; `null` when it can't be read.
fn seed_size(hash: &str) -> J {
    match deploy::seed::measure(hash) {
        Ok(m) => json!(m),
        Err(e) => {
            k2_core::log_debug!("[apps] measure Seed {hash}: {e}");
            J::Null
        }
    }
}

/// `{deployment, done}`; waits up to `wait` seconds (max 900).
pub(crate) fn deployment_answer(id: &str, wait: u64) -> R<J> {
    let row = if wait > 0 {
        super::supervisor::wait_done(id, wait.min(900))
    } else {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_deployment(&conn, id).map_err(db_err)?
    }
    .ok_or_else(|| no("not_found", 404, format!("no deployment '{id}'")))?;
    let done = !matches!(row.result.as_str(), store::RESULT_PENDING | store::RESULT_STARTING);
    Ok(json!({ "ok": true, "deployment": row, "done": done }))
}

fn wait_secs(v: &J) -> u64 {
    v.get("wait").and_then(|x| x.as_u64()).unwrap_or(0)
}

/// `engine`: `guarded` (the container floor, S12) or `process` (stage 1).
/// Absent: the App's current engine. A change is recorded and audited.
fn apply_engine(who: &Who, app: AppRow, v: &J) -> R<AppRow> {
    let Some(e) = s(v, "engine") else { return Ok(app) };
    if app.is_process_exception() {
        return Err(no(
            codes::ENGINE_UNAVAILABLE,
            409,
            format!("{} runs as the process exception; turn that off first ({CLI_NAME} app exception {} off), then pick an engine", app.app_id, app.app_id),
        ));
    }
    let iso = match e {
        "guarded" | "container" => "container",
        "process" => "process",
        other => return Err(no(codes::BAD_REQUEST, 400, format!("engine is guarded or process, not '{other}'"))),
    };
    if iso == app.isolation {
        return Ok(app);
    }
    if iso == "process" && !deploy::process_engine_enabled() {
        return Err(no(codes::ENGINE_UNAVAILABLE, 409, format!("{}: {}", app.app_id, deploy::PROCESS_ENGINE_OFF_HINT)));
    }
    // S13: lowering the wall (guarded → process) is on the always-per-event
    // list (§5.6): it goes through `k2 app config --isolation process`,
    // held for the owner's confirm, never through a deploy flag.
    let state = config_state(&app)?;
    if k2_core::app_grace::config::classify(&k2_core::app_grace::config::Op::Isolation(iso.into()), &state)
        != k2_core::app_grace::config::Class::Narrow
    {
        return Err(no(
            codes::WIDENING_HELD,
            409,
            format!(
                "moving {} from {} to {iso} lowers its wall: ask for it with {CLI_NAME} app config {} --isolation {iso} \
                 (held for the owner's approval)",
                app.app_id, app.isolation, app.app_id
            ),
        ));
    }
    if iso == "container" {
        if !cfg!(target_os = "linux") {
            return Err(no(codes::ENGINE_UNAVAILABLE, 409, "the guarded engine runs on Linux boxes only"));
        }
        if k2_root_proto::apps::AppId::parse(&app.app_id).is_none() {
            return Err(no(
                codes::APP_ID_INVALID,
                409,
                format!("App id '{}' doesn't fit the guarded engine (at most 32 characters, no '--')", app.app_id),
            ));
        }
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::set_isolation(&conn, &app.app_id, iso).map_err(db_err)?;
    }
    audit_human(&app.app_id, "engine", who, json!({ "isolation": iso, "was": app.isolation }));
    mirror(&app.app_id);
    app_for(who, Some(&app.app_id))
}

pub(crate) fn deploy_inner(who: &Who, v: &J) -> R<J> {
    let app = app_for(who, s(v, "app"))?;
    super::suspend::refuse_if_suspended(&app.app_id)?;
    super::ownership::refuse_if_parked(&app)?;
    // C3 (disk guard): before any Seed is built or copied.
    let disk_extra = match super::resources::app_gate(
        who,
        "/cli/app/deploy",
        "deploy",
        &app.app_id,
        &app.owner_workspace,
        Some(&app),
        &super::resources::app_paths(app.isolation == "container"),
        super::resources::deploy_need(&app),
        v,
        true,
    )? {
        super::resources::Gate::Go(x) => x,
        super::resources::Gate::Held(h) => return Ok(h),
    };
    let app = apply_engine(who, app, v)?;
    let seed = seed_for_deploy(who, &app, v)?;
    // S20: caps past the App's approved set (or a first install) are held
    // for the owner, whoever deploys; the live Seed keeps serving.
    if let Some(mut held) = hold_new_caps(who, &app, &seed, v)? {
        super::resources::decorate(&mut held, disk_extra);
        return Ok(held);
    }
    // Box services the Seed asks for are filed before the start renders
    // its forwards, so approving one later opens it without a restart.
    let box_services = super::box_service_routes::request_manifest(who, &app, &seed, None);
    let dep = super::supervisor::begin(&app, &seed, store::KIND_DEPLOY, &actor(who), s(v, "reason"))?;
    // S15: hosts the Seed asks for that aren't allowed yet become a held
    // request; the deploy goes on, and the App can't reach them until the
    // owner approves.
    let egress = super::egress_routes::request_manifest_hosts(who, &app.app_id, &seed, &dep);
    let mut out = deployment_answer(&dep, wait_secs(v))?;
    // 0.46.4 (field report #3): what was packed, and its heaviest paths.
    out["seedSize"] = seed_size(&seed);
    // DM-8: shipping from a folder doesn't stop the dev site running in it.
    if let Some(site) = s(v, "folder").and_then(|f| crate::publish_runtime::dev_site_in_folder(f)) {
        out["devSite"] = J::String(site);
    }
    if let Some(e) = egress {
        out["egress"] = e;
    }
    if let Some(b) = box_services {
        out["boxServices"] = b;
    }
    super::resources::decorate(&mut out, disk_extra);
    Ok(out)
}

/// S20: hold a deploy whose Seed asks for caps past the App's approved set
/// (`deploy`), or an App's first install (`install`), for every caller
/// (§5.6 always per event, AR14). A first install that asks for nothing,
/// or fits a set the owner approved before for the same Seed id, records
/// its set and goes on.
fn hold_new_caps(who: &Who, app: &AppRow, seed: &str, v: &J) -> R<Option<J>> {
    use super::grants::{self, DeployCheck};
    let check = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let c = grants::check_deploy(&conn, app, seed).map_err(db_err)?;
        if let DeployCheck::FirstFits(set) = &c {
            grants::record(&conn, &app.app_id, set).map_err(db_err)?;
        }
        c
    };
    let DeployCheck::Held { kind, add, set } = check else { return Ok(None) };
    let first = kind == k2_core::app_grace::requests::KIND_INSTALL;
    // Slice B: the cores ticked for the App's agent are the owner's
    // pre-approval. New caps that all sit in them (switch 1 on) are
    // recorded and the deploy goes on, with no Approvals hold.
    if super::cores::pre_approves(&app.owner_workspace, &add) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        grants::record(&conn, &app.app_id, &set).map_err(db_err)?;
        if let Err(e) = deploy::audit::append(
            &conn,
            deploy::audit::SUBJECT_APP,
            &app.app_id,
            "caps_preapproved",
            &actor(who),
            None,
            &json!({ "add": add, "approvedAfter": set, "first": first, "cores": super::cores::ticked(&app.owner_workspace) }),
        ) {
            k2_core::log_debug!("[apps] audit {} caps_preapproved: {e}", app.app_id);
        }
        // A request held earlier for this same Seed (before the tick) is
        // moot now: withdraw it, so a later approval can't redeploy an old
        // Seed over whatever runs by then.
        let pending = k2_core::app_grace::requests::list(
            &conn,
            &k2_core::app_grace::requests::Filter {
                app_id: Some(&app.app_id),
                status: Some(k2_core::app_grace::requests::STATUS_PENDING),
                ..Default::default()
            },
            100,
        )
        .map_err(db_err)?;
        for r in pending.iter().filter(|r| {
            (r.kind == k2_core::app_grace::requests::KIND_INSTALL || r.kind == k2_core::app_grace::requests::KIND_DEPLOY)
                && r.body.get("seed").and_then(J::as_str) == Some(seed)
        }) {
            let _ = k2_core::app_grace::requests::decide(
                &conn,
                &r.id,
                k2_core::app_grace::requests::STATUS_WITHDRAWN,
                &actor(who),
                Some("cores"),
                Some("the ticked cores cover these caps now"),
                deploy::now(),
            );
        }
        let withdrew = pending.iter().any(|r| {
            (r.kind == k2_core::app_grace::requests::KIND_INSTALL || r.kind == k2_core::app_grace::requests::KIND_DEPLOY)
                && r.body.get("seed").and_then(J::as_str) == Some(seed)
        });
        drop(conn);
        if withdrew {
            super::approvals::changed(None);
        }
        return Ok(None);
    }
    let (core_reasons, core_diff) = super::cores::hold_detail(&app.owner_workspace, &add);
    let mut diff = grants::diff_json(kind, &add, &set);
    diff["cores"] = core_diff;
    let summary = if first {
        format!("first install of {}: approve caps {}", app.app_id, add.join(", "))
    } else {
        format!("deploy {} with new caps {}", app.app_id, add.join(", "))
    };
    // Box services the Seed asks for: on this card, so approving it covers
    // them and the App starts with them (no second card, no second restart).
    let box_wants = super::box_service_routes::manifest_wants(&app.app_id, seed);
    let box_list: Vec<String> = box_wants.iter().map(k2_core::deploy::box_service::Want::display).collect();
    let summary = if box_wants.is_empty() { summary } else { format!("{summary}; and let it reach {} on this box", box_list.join(", ")) };
    if !box_wants.is_empty() {
        diff["boxServices"] = json!({ "add": box_wants });
        if let Some(lines) = diff["lines"].as_array_mut() {
            lines.extend(box_list.iter().map(|b| json!(format!("+ box service {b}"))));
        }
    }
    let r = super::approvals::file(&super::approvals::Filing {
        who,
        kind,
        app: Some(app),
        label: &app.app_id,
        workspace: &app.owner_workspace,
        body: json!({ "app": app.app_id, "seed": seed, "reason": s(v, "reason") }),
        diff,
        summary,
        reasons: std::iter::once(if first {
            "an App's first install sets the caps it may use: the owner approves them".to_string()
        } else {
            "new caps beyond the App's approved set wait for the owner (every caller)".to_string()
        })
        .chain(core_reasons)
        .chain((!box_wants.is_empty()).then(|| "it opens a door from the App's wall to a service on this box".to_string()))
        .collect(),
        reason: s(v, "reason"),
    })?;
    let mut out = super::approvals::held_answer(&r);
    if let Some(tick) = super::cores::tick_hint(&app.owner_workspace, &add) {
        let rest = out["hint"].as_str().unwrap_or("").to_string();
        out["hint"] = json!(format!("{tick} {rest}"));
    }
    out["seed"] = json!(seed);
    out["note"] = json!(if app.live_seed.is_some() { "the live Seed keeps serving until the owner approves" } else { "nothing runs until the owner approves" });
    Ok(Some(out))
}

/// POST `/cli/app/deploy {app, seed|folder, reason?, wait?, types?}`.
fn deploy_route(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    deploy_inner(who, &v)
}

/// POST `/cli/app/rollback {app, to?, wait?}` (§7.3): instant when the
/// previous instance is still warm; otherwise through the health gate.
fn rollback(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    super::suspend::refuse_if_suspended(&app.app_id)?;
    super::ownership::refuse_if_parked(&app)?;
    // A7 (update continuity): after a re-host or a relaunch the warm
    // instance runs the live Seed: no `--to` goes back to it by deployment
    // id, and a re-host with no warm instance left refuses instead of
    // falling through to an older Seed (for Hearth: a pre-TPL1 one).
    if s(&v, "to").is_none() {
        // 0.46.4 (prd-app-pg-choice-dualrun-v1 PA11): the live instance is a
        // database switch's re-host. Its predecessor held the old major's
        // DSN, which is closed: the way back is the database's own rollback.
        if let Some(epoch) = super::supervisor::live_db_switch(&app) {
            let db = match super::pg_choice::db_of(&app) {
                super::pg_choice::DbOf::Known(r) => r.name,
                _ => "<db>".into(),
            };
            let mut r = no(
                super::supervisor::DB_SWITCHED,
                409,
                format!(
                    "db_switched: {} was re-hosted onto its database's new Postgres major (move {epoch}); the previous instance \
                     used the old copy, which is closed. Roll the database back instead: {CLI_NAME} db upgrade {db} --rollback --yes \
                     (it re-hosts the App again). To run an older Seed on the current database: {CLI_NAME} app rollback {} --to <seed>",
                    app.app_id, app.app_id
                ),
            );
            r.extra = Some(json!({ "move": epoch, "db": db }));
            return Err(r);
        }
        if let Some(id) = super::supervisor::rollback_to_same_seed_warm(&app, &actor(who))? {
            let mut out = deployment_answer(&id, 0)?;
            out["instant"] = json!(true);
            out["warm"] = json!(true);
            return Ok(out);
        }
        if super::supervisor::live_kind(&app).as_deref() == Some(store::KIND_REHOST) {
            let on = super::supervisor::live_fingerprint(&app).map(|f| f.k2_version).unwrap_or_else(|| concat!("this ", product_name!()).into());
            return Err(no(
                codes::NOTHING_TO_ROLL_BACK,
                409,
                format!(
                    "nothing_to_roll_back: {} was re-hosted on {PRODUCT_NAME} {on} and its previous instance is gone (the watch window \
                     passed); roll {PRODUCT_NAME} back, or deploy the Seed you want ({CLI_NAME} app deploy {} <seed>)",
                    app.app_id, app.app_id
                ),
            ));
        }
    }
    let target = super::supervisor::rollback_target(&app, s(&v, "to"))?;
    super::supervisor::check_data_revision(&app, &target)?;
    if let Some(id) = super::supervisor::rollback_to_warm(&app, &target, &actor(who))? {
        let mut out = deployment_answer(&id, 0)?;
        out["instant"] = json!(true);
        return Ok(out);
    }
    let dep = super::supervisor::begin(&app, &target, store::KIND_ROLLBACK, &actor(who), s(&v, "reason"))?;
    deployment_answer(&dep, wait_secs(&v))
}

/// POST `/cli/app/stop {app}`: drain, stop, no restarts.
fn stop(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    if app.state == store::STATE_PARKED {
        return Ok(json!({ "ok": true, "app": app.app_id, "state": store::STATE_PARKED, "already": "parked (stopped)" }));
    }
    super::supervisor::stop_app(&app, &actor(who))?;
    mirror(&app.app_id);
    Ok(json!({ "ok": true, "app": app.app_id, "state": store::STATE_STOPPED }))
}

/// POST `/cli/app/start|restart {app, wait?}`: start the live Seed again
/// (restart is zero-downtime: the new instance passes the gate first).
fn start(who: &Who, body: &[u8], kind: &'static str) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    super::suspend::refuse_if_suspended(&app.app_id)?;
    super::ownership::refuse_if_parked(&app)?;
    let seed = app
        .live_seed
        .clone()
        .ok_or_else(|| no(codes::NOTHING_TO_ROLL_BACK, 409, format!("{} has no Seed deployed yet ({CLI_NAME} app deploy {} <folder|seed>)", app.app_id, app.app_id)))?;
    if kind == store::KIND_START && super::supervisor::live_instance(&app.app_id).is_some() {
        return Ok(json!({ "ok": true, "app": app.app_id, "already": "running" }));
    }
    super::supervisor::reset_backoff(&app.app_id);
    let dep = super::supervisor::begin(&app, &seed, kind, &actor(who), s(&v, "reason"))?;
    deployment_answer(&dep, wait_secs(&v))
}

/// GET `/cli/app/deployment?app=&id=` (litmus L3): who, commit, state
/// (live / failed / stalled / …) of one deployment, or the newest.
fn deployment(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match params.get("id").map(|x| x.trim()).filter(|x| !x.is_empty()) {
            Some(id) => store::get_deployment(&conn, id).map_err(db_err)?.filter(|d| d.app_id == app.app_id),
            None => store::list_deployments(&conn, &app.app_id, 1).map_err(db_err)?.into_iter().next(),
        }
    }
    .ok_or_else(|| no("not_found", 404, format!("no such deployment of {}", app.app_id)))?;
    Ok(json!({
        "ok": true,
        "app": app.app_id,
        "deployment": row,
        "who": row.actor,
        "commit": row.commit_ref,
        "state": row.result,
    }))
}

// ── S13: App config (§4.4) — narrowing applies now, widening is held ─
//
// One call, one classifier: every field is classified on its own; what
// the caller may make at once applies now and the rest is one held
// request for the owner. Two families have their own truth and rules:
// - egress (`egressAdd`, `egressRm`, `egressMode`) is the guarded App's
//   enforced host list (S15, `super::egress_routes`): a new host is its
//   own held `egress` request (the owner token included), except that an
//   agent with switch 2 adds it itself; broad mode is the open path, held
//   for the person from every caller; removing a host or going back to
//   allowlist applies at once;
// - disk ceilings (`io`, runtime lane D): tightening applies at once; a
//   raise is the owner's or switch 2's (anyone else's is held).
// The process exception (path open + isolation process) has its own
// owner-only switch (`k2 app exception`); config never enters or leaves it.

use k2_core::app_grace::config::{self as appcfg, Class, Op};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// The App's config as one state (columns + `config_json`).
pub(crate) fn config_state(app: &AppRow) -> R<appcfg::State> {
    let config = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        appcfg::load(&conn, &app.app_id).map_err(db_err)?
    };
    Ok(appcfg::State {
        memory_limit_bytes: app.memory_limit_bytes,
        isolation: app.isolation.clone(),
        path: app.path.clone(),
        config,
        io_max_json: app.io_max_json.clone(),
    })
}

fn str_list(v: &J, k: &str) -> Vec<String> {
    match v.get(k) {
        Some(J::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(J::String(x)) => x.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect(),
        _ => vec![],
    }
}

fn opt_size(v: &J, k: &str) -> R<Option<Option<i64>>> {
    let Some(raw) = v.get(k) else { return Ok(None) };
    let raw = match raw {
        J::Null => "none".to_string(),
        J::String(x) => x.clone(),
        other => other.to_string(),
    };
    Ok(Some(deploy::parse_memory(&raw).map_err(|e| no(codes::BAD_REQUEST, 400, format!("{k}: {e}")))?))
}

fn opt_u32(v: &J, k: &str) -> R<Option<Option<u32>>> {
    match v.get(k) {
        None => Ok(None),
        Some(J::Null) => Ok(Some(None)),
        Some(J::String(x)) if x == "none" => Ok(Some(None)),
        Some(x) => {
            let n = x.as_u64().or_else(|| x.as_str().and_then(|t| t.parse().ok())).filter(|n| *n > 0 && *n <= u32::MAX as u64);
            n.map(|n| Some(Some(n as u32))).ok_or_else(|| no(codes::BAD_REQUEST, 400, format!("{k}: a positive number or none")))
        }
    }
}

fn opt_bool(v: &J, k: &str) -> R<Option<bool>> {
    match v.get(k) {
        None => Ok(None),
        Some(J::Bool(b)) => Ok(Some(*b)),
        Some(J::String(x)) if x == "on" || x == "true" => Ok(Some(true)),
        Some(J::String(x)) if x == "off" || x == "false" => Ok(Some(false)),
        Some(_) => Err(no(codes::BAD_REQUEST, 400, format!("{k}: on or off"))),
    }
}

fn one_of(v: &J, k: &str, allowed: &[&str]) -> R<Option<String>> {
    match s(v, k) {
        None => Ok(None),
        Some(x) if allowed.contains(&x) => Ok(Some(x.to_string())),
        Some(x) => Err(no(codes::BAD_REQUEST, 400, format!("{k} is {}, not '{x}'", allowed.join(" | ")))),
    }
}

/// The ops one config body asks for (§4.4 names, camelCase). Egress and
/// disk ceilings are read separately ([`egress_asks`], [`io_after`]).
pub(crate) fn config_ops(v: &J) -> R<Vec<Op>> {
    let mut ops = Vec::new();
    if let Some(m) = opt_size(v, "memory")? {
        ops.push(Op::Memory(m));
    }
    if let Some(n) = opt_u32(v, "cpuWeight")? {
        ops.push(Op::CpuWeight(n));
    }
    if let Some(n) = opt_u32(v, "tasks")? {
        ops.push(Op::Tasks(n));
    }
    if let Some(d) = opt_size(v, "disk")? {
        ops.push(Op::Disk(d));
    }
    for p in str_list(v, "portAdd") {
        ops.push(Op::PortAdd(appcfg::parse_port(&p).map_err(|e| no(codes::BAD_REQUEST, 400, e))?));
    }
    for p in str_list(v, "portRm") {
        ops.push(Op::PortRm(appcfg::parse_port(&p).map_err(|e| no(codes::BAD_REQUEST, 400, e))?));
    }
    if v.get("recycleEvery").is_some() {
        let secs = match s(v, "recycleEvery") {
            None | Some("none") => None,
            Some(x) => Some(parse_secs(x).ok_or_else(|| no(codes::BAD_REQUEST, 400, "recycleEvery: 24h, 90m or none"))?),
        };
        ops.push(Op::RecycleEvery(secs));
    }
    if v.get("recycleAt").is_some() {
        let pct = match s(v, "recycleAt") {
            None | Some("none") => None,
            Some(x) => Some(
                x.trim_end_matches('%').parse::<u8>().ok().filter(|p| (10..=99).contains(p)).ok_or_else(|| no(codes::BAD_REQUEST, 400, "recycleAt: 50%–99% or none"))?,
            ),
        };
        ops.push(Op::RecycleAt(pct));
    }
    if let Some(i) = one_of(v, "isolation", &["container", "vm", "process", "none"])? {
        if i == "vm" {
            return Err(no(codes::ENGINE_UNAVAILABLE, 409, "the VM switch isn't offered yet (stage V); container is the strongest wall today"));
        }
        if i == "none" && cfg!(target_os = "linux") {
            return Err(no(codes::BAD_REQUEST, 400, "isolation none is for dev machines only"));
        }
        ops.push(Op::Isolation(i));
    }
    if let Some(p) = one_of(v, "path", &["guarded", "open"])? {
        ops.push(Op::Path(p));
    }
    if let Some(r) = one_of(v, "risk", &["normal", "high"])? {
        ops.push(Op::Risk(r));
    }
    if let Some(b) = opt_bool(v, "dbPrivate")? {
        ops.push(Op::DbPrivate(b));
    }
    if let Some(b) = opt_bool(v, "dbRaw")? {
        ops.push(Op::DbRaw(b));
    }
    Ok(ops)
}

/// The egress part of a config body, checked before anything changes.
#[derive(Default)]
pub(crate) struct EgressAsks {
    add: Vec<String>,
    rm: Vec<String>,
    mode: Option<String>,
}

impl EgressAsks {
    fn is_empty(&self) -> bool {
        self.add.is_empty() && self.rm.is_empty() && self.mode.is_none()
    }
}

fn egress_asks(v: &J) -> R<EgressAsks> {
    let a = EgressAsks { add: str_list(v, "egressAdd"), rm: str_list(v, "egressRm"), mode: one_of(v, "egressMode", &["allowlist", "broad"])? };
    if !a.add.is_empty() {
        super::egress_routes::check_specs(&a.add)?;
    }
    for h in &a.rm {
        k2_core::deploy::egress::parse_spec(h).map_err(|e| no(super::egress_routes::codes::EGRESS_HOST_INVALID, 400, e))?;
    }
    Ok(a)
}

/// The App's disk ceilings after `v`'s `io` (an object with `rbps`,
/// `wbps`, `riops`, `wiops`: a rate like `40M`, a number, or `none`; or
/// the string `default` / `none` for all of them). `None` = no `io` asked.
pub(crate) fn io_after(app: &AppRow, v: &J) -> R<Option<k2_root_proto::apps::IoMax>> {
    use k2_root_proto::apps::{parse_rate, IoMax};
    let Some(io) = v.get("io") else { return Ok(None) };
    let cur = IoMax::from_column(app.io_max_json.as_deref());
    let out = match io {
        J::String(x) if x == "default" => IoMax::k2_default(),
        J::String(x) if x == "none" => IoMax::unlimited(),
        J::Object(m) => {
            let mut n = cur;
            for (k, val) in m {
                let txt = match val {
                    J::String(t) => t.clone(),
                    J::Number(x) => x.to_string(),
                    J::Null => "none".into(),
                    _ => return Err(no(codes::BAD_REQUEST, 400, format!("io.{k}: a rate (40M), a number or none"))),
                };
                let iops = matches!(k.as_str(), "riops" | "wiops");
                let r = parse_rate(&txt, iops).map_err(|e| no(codes::BAD_REQUEST, 400, format!("io.{k}: {e}")))?;
                match k.as_str() {
                    "rbps" => n.rbps = r,
                    "wbps" => n.wbps = r,
                    "riops" => n.riops = r,
                    "wiops" => n.wiops = r,
                    other => return Err(no(codes::BAD_REQUEST, 400, format!("io.{other}: the knobs are rbps, wbps, riops, wiops"))),
                }
            }
            n
        }
        _ => return Err(no(codes::BAD_REQUEST, 400, "io is default, none, or {rbps, wbps, riops, wiops}")),
    };
    out.check().map_err(|e| no(codes::BAD_REQUEST, 400, e))?;
    Ok(Some(out))
}

fn parse_secs(x: &str) -> Option<i64> {
    let x = x.trim();
    let (n, mul) = match x.chars().last()? {
        'h' => (&x[..x.len() - 1], 3600),
        'm' => (&x[..x.len() - 1], 60),
        's' => (&x[..x.len() - 1], 1),
        'd' => (&x[..x.len() - 1], 86400),
        _ => (x, 1),
    };
    n.parse::<i64>().ok().filter(|v| *v > 0).map(|v| v * mul)
}

/// The process exception (path `open` + isolation `process`) is its own
/// owner-only switch with its own setup (devices, the `k2appx` unit):
/// config never enters it or leaves it, now or on approve.
/// 0.46.11 field report: `--db-raw on` for an App that will run in a
/// container is refused up front, in the call and again when a held one
/// is approved: it is the raw connection to a private App database, which
/// K2 doesn't make yet, so approving it would change nothing. Since
/// 0.46.12 (S21) the answer points at the database door instead, which
/// needs no widening.
fn db_door_guard(app: &AppRow, ops: &[Op], after: &appcfg::State) -> R<()> {
    if ops.iter().any(|o| matches!(o, Op::DbRaw(true))) && super::reach::container_isolation(&after.isolation) {
        return Err(no(super::reach::codes::DB_DOOR_MISSING, 409, super::reach::db_raw_refusal(&app.app_id)));
    }
    Ok(())
}

fn exception_guard(app: &AppRow, after: &appcfg::State) -> R<()> {
    let enters = after.path == "open" && after.isolation == "process";
    if app.is_process_exception() && !enters {
        return Err(no(
            codes::ENGINE_UNAVAILABLE,
            409,
            format!("{} runs as the process exception; turn that off first ({CLI_NAME} app exception {} off)", app.app_id, app.app_id),
        ));
    }
    if !app.is_process_exception() && enters {
        return Err(no(
            codes::ENGINE_UNAVAILABLE,
            409,
            format!(
                "path open with isolation process is the process exception: the owner turns it on in person with \
                 {CLI_NAME} app exception {} on (it is never a config change)",
                app.app_id
            ),
        ));
    }
    // 0.46.3: moving an App onto the unwalled process engine while the
    // owner has it off would only file a request no deploy can honour.
    let unwalled_after = after.path != "open" && after.isolation == "process";
    if unwalled_after && !super::supervisor::runs_unwalled(app) && !deploy::process_engine_enabled() {
        return Err(no(codes::ENGINE_UNAVAILABLE, 409, format!("{}: {}", app.app_id, deploy::PROCESS_ENGINE_OFF_HINT)));
    }
    Ok(())
}

/// The box-level checks on config ops (every caller, now and on approve):
/// a port another App opens (`409 port_owned`, naming its agent) and a
/// memory raise past the box's pool (`409 box_budget_full`, §4.3).
fn check_box_fit(app: &AppRow, ops: &[Op], state: &appcfg::State) -> R<()> {
    super::coordination::port_clashes(&app.app_id, ops)?;
    for op in ops {
        if let Op::Memory(new) = op {
            if appcfg::classify(op, state) == Class::Budget {
                super::admission::check_memory(&app.app_id, *new)?;
            }
        }
    }
    Ok(())
}

/// Apply ops to an App now (callers decided they may). Audited, mirrored.
pub(crate) fn apply_config_ops(app_id: &str, ops: &[Op], by: &str) -> R<J> {
    let app = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_app(&conn, app_id).map_err(db_err)?
    }
    .ok_or_else(|| no(codes::APP_NOT_FOUND, 404, format!("no App '{app_id}'")))?;
    let mut state = config_state(&app)?;
    // Re-checked at apply time too (a held request approved later meets
    // today's box): admission-lite on a memory raise, port clashes.
    check_box_fit(&app, ops, &state)?;
    let lines: Vec<String> = ops.iter().map(|op| appcfg::describe(op, &state)).collect();
    for op in ops {
        appcfg::apply(op, &mut state);
    }
    // Re-checked here too: a held request approved later meets today's App.
    exception_guard(&app, &state)?;
    db_door_guard(&app, ops, &state)?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        appcfg::store(&conn, &app.app_id, &state, deploy::now()).map_err(db_err)?;
        if let Err(e) = deploy::audit::append(&conn, deploy::audit::SUBJECT_APP, &app.app_id, "config", by, None, &json!({ "changes": lines, "ops": ops })) {
            k2_core::log_debug!("[apps] audit {} config: {e}", app.app_id);
        }
    }
    mirror(&app.app_id);
    Ok(json!({ "applied": lines, "config": state }))
}

/// POST `/cli/app/config {app, memory?, cpuWeight?, tasks?, disk?,
/// egressAdd?, egressRm?, egressMode?, portAdd?, portRm?, recycleEvery?,
/// recycleAt?, isolation?, path?, risk?, dbPrivate?, dbRaw?, io?}` (S13,
/// §4.4, §6.2). Every value is checked before anything changes; then each
/// change is classified on its own: what the caller may make at once
/// applies now; the rest becomes one held request for the owner (egress
/// widenings are their own `egress` request).
fn config(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let mut ops = config_ops(&v)?;
    let egress = egress_asks(&v)?;
    let io = io_after(&app, &v)?;
    if ops.is_empty() && egress.is_empty() && io.is_none() {
        return Err(no(
            codes::BAD_REQUEST,
            400,
            "nothing to change (memory, cpuWeight, tasks, disk, egressAdd/Rm, egressMode, portAdd/Rm, recycleEvery/At, isolation, path, \
             risk, dbPrivate, dbRaw, io)",
        ));
    }
    let state = config_state(&app)?;
    // Disk ceilings: tightening narrows; a raise is the owner's.
    let mut io_raise = false;
    if let Some(new) = io {
        use k2_root_proto::apps::IoMax;
        let cur = IoMax::from_column(app.io_max_json.as_deref());
        let col = if new == IoMax::k2_default() { None } else { Some(new.to_column()) };
        if col != app.io_max_json {
            io_raise = !cur.loosened_by(&new).is_empty();
            ops.push(Op::Io(col));
        }
    }
    // The whole call, as if every change applied: never into or out of
    // the process exception.
    let mut after = state.clone();
    for op in &ops {
        appcfg::apply(op, &mut after);
    }
    exception_guard(&app, &after)?;
    db_door_guard(&app, &ops, &after)?;
    // A port another App holds, or memory the box doesn't have, is refused
    // now (naming who holds it), whether the change would apply or wait.
    check_box_fit(&app, &ops, &state)?;
    if egress.mode.as_deref() == Some("broad") && after.path != "open" {
        return Err(no(
            super::egress_routes::codes::OPEN_PATH_ONLY,
            409,
            format!("broad egress is the open path's; App {} is guarded. Ask for the hosts it needs (egressAdd)", app.app_id),
        ));
    }
    // prd-agent-app-permissions-v1 §2: narrowing applies; a raise applies
    // for humans and agents with switch 2, and for a switch-1 agent while
    // it stays inside its default limits (past them it is held for the
    // owner); loosening the wall is held for the person from every caller
    // (`super::access::config_rule`). A memory budget that grows met box
    // admission above (`check_box_fit`), and meets it again in
    // `apply_config_ops` (now, or when a held request is approved).
    let mut now_ops: Vec<Op> = Vec::new();
    let mut held: Vec<(Op, String)> = Vec::new();
    // Switch-1 default limits (limits.rs): a budget past them is held.
    let bound = super::limits::bound(who);
    let mut limit_reasons: Vec<String> = Vec::new();
    for op in ops {
        let class = match op {
            Op::Io(_) if io_raise => Class::Owner,
            Op::Io(_) => Class::Narrow,
            _ => appcfg::classify(&op, &state),
        };
        // A CPU weight is a share, not a cap: setting one where there was
        // none (the classifier's "narrow") still raises past the default.
        let raises = class == Class::Budget
            || matches!(op, Op::CpuWeight(Some(w)) if w > state.config.resources.cpu_weight.unwrap_or(super::limits::CPU_WEIGHT_MAX));
        let mut within_limits = false;
        if let (true, Some(ws)) = (raises, bound.as_deref()) {
            if let Some(why) = super::limits::config_overage(ws, &app, &op, &state)? {
                let line = format!("{}: past this agent's default App limits ({why})", appcfg::describe(&op, &state));
                limit_reasons.push(line.clone());
                held.push((op, line));
                continue;
            }
            within_limits = super::limits::covers(&op);
        }
        // Slice B: the App's own private database is the Database core's
        // Use layer. An agent turns it on with Database ticked (switch 1 is
        // enough); without the tick it waits for the owner, switch 2
        // included. The replay of a `manage` request the owner approved
        // for this exact call keeps that approval.
        let private_db_on = matches!(op, Op::DbPrivate(true));
        if let (true, Some(ws)) = (private_db_on, agent_ws(who)) {
            if class != Class::Narrow && !super::approvals::manage_approved_now() {
                if super::cores::ticked(ws).iter().any(|c| c == "db") {
                    now_ops.push(op);
                } else {
                    let h = ws_handle(ws);
                    let line = format!(
                        "{}: the Database core isn't ticked for {h}: the owner ticks it ({CLI_NAME} app access {h} --core db=on) \
                         or approves this",
                        appcfg::describe(&op, &state)
                    );
                    held.push((op, line));
                }
                continue;
            }
        }
        match super::access::config_rule(who, &op, class, within_limits) {
            Ok(()) => now_ops.push(op),
            Err(why) => {
                let line = format!("{}: {why}", appcfg::describe(&op, &state));
                held.push((op, line));
            }
        }
    }
    let io_changed = now_ops.iter().any(|o| matches!(o, Op::Io(_)));
    let applied = if now_ops.is_empty() { None } else { Some(apply_config_ops(&app.app_id, &now_ops, &actor(who))?) };
    let mut applied_lines: Vec<J> = applied.as_ref().and_then(|a| a["applied"].as_array().cloned()).unwrap_or_default();
    let after_app = app_for(who, Some(&app.app_id))?;
    // Egress: narrowing at once, widening held (its own request).
    let mut egress_out: Vec<J> = Vec::new();
    let mut egress_held = None;
    for h in &egress.rm {
        let r = super::egress_routes::remove_host(who, &after_app, h)?;
        if r["removed"] == json!(true) {
            applied_lines.push(json!(format!("stop outbound calls to {}", r["host"].as_str().unwrap_or(h))));
        }
        egress_out.push(r);
    }
    if let Some(m) = egress.mode.as_deref() {
        let r = super::egress_routes::change_mode(who, &after_app, m, s(&v, "reason"))?;
        if r["status"] == json!("held") {
            egress_held = Some(r.clone());
        } else {
            applied_lines.push(json!(format!("egress mode → {m}")));
        }
        egress_out.push(r);
    }
    if !egress.add.is_empty() {
        let r = super::egress_routes::ask_hosts(who, &after_app, &egress.add, s(&v, "reason"), None)?;
        if r["status"] == json!("held") {
            egress_held = Some(r.clone());
        }
        egress_out.push(r);
    }
    let mut note = String::from(
        "Stored now. Egress is enforced for guarded Apps (their own proxy). The unwalled process engine (owner opt-in, dev \
         machines) doesn't enforce memory limits; the walled engines do.",
    );
    if io_changed {
        note.push_str(concat!(" Walled engines apply disk ceilings at the App's next deploy or restart (", cli_name!(), " app restart)."));
    }
    let mut out = json!({
        "ok": true,
        "app": after_app,
        "applied": applied_lines,
        "io": k2_root_proto::apps::IoMax::from_column(after_app.io_max_json.as_deref()),
        "note": note,
    });
    if !egress_out.is_empty() {
        out["egress"] = json!(egress_out);
    }
    if !held.is_empty() {
        let t = super::grace::target(&Who::Owner, Some(&app.service_id))?;
        let diff: Vec<String> = held.iter().map(|(op, _)| appcfg::describe(op, &state)).collect();
        let mut reasons: Vec<String> = held.iter().map(|(_, why)| why.clone()).collect();
        reasons.dedup();
        if !limit_reasons.is_empty() {
            out["limits"] = json!(limit_reasons);
        }
        let ops: Vec<&Op> = held.iter().map(|(op, _)| op).collect();
        let h = super::grace::hold(
            who,
            k2_core::app_grace::requests::KIND_CONFIG,
            Some(&t),
            &app.app_id,
            &app.owner_workspace,
            json!({ "app": app.app_id, "ops": ops }),
            json!(diff),
            reasons,
        )?;
        out["status"] = json!("held");
        out["held"] = h;
    }
    if let Some(e) = egress_held {
        out["status"] = json!("held");
        out["egressHeld"] = e;
    }
    Ok(out)
}

// ── S8: list, inspect, history, logs, errors, uninstall ──────────────

/// Largest framed log or error text returned (the tail is kept).
const LOG_CAP: usize = 256 * 1024;

/// The App's wall label (§4.5, S13): computed by `open::label`, never set.
pub(crate) fn label(app: &AppRow) -> String {
    super::open::label_of(app).text
}

pub(crate) fn url_for(app: &AppRow) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = k2_core::published_services::get_by_id(&conn, &app.service_id).ok().flatten()?;
    let svc = crate::publish_runtime::to_json(&row);
    svc.url
}

/// The names an App answers on, for one-call lists (the drawer's Apps
/// section): its own URL's host, then the custom domains K2 serves for it
/// now (`live` on an attached apex; primary first, then by name). A name
/// still waiting for DNS, verifying, issuing or failing isn't listed, nor
/// an `external` one (K2 never checks it); `GET /cli/app/domains?app=` has
/// every name with its state.
pub(crate) fn hosts_for(app: &AppRow, url: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(h) = url.and_then(url_host) {
        out.push(h);
    }
    let mut custom = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::domains::app_domains_for(&conn, &app.app_id).unwrap_or_default()
    };
    custom.retain(k2_core::domains::AppDomain::is_live);
    custom.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then_with(|| a.hostname.cmp(&b.hostname)));
    for d in custom {
        let h = d.hostname.trim().trim_end_matches('.').to_ascii_lowercase();
        if !h.is_empty() && !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// `https://jobs.box.k2.dev:8443/x` → `jobs.box.k2.dev`.
fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let host = host.split(':').next()?.trim().to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn app_summary(app: &AppRow) -> J {
    let lab = super::open::label_of(app);
    let url = url_for(app);
    // 0.46.7 (TC-2, TA-5): a static App runs no App code; its wall reads
    // `none (static: no App code)`, never a weaker wall.
    let is_static = super::supervisor::is_static_app(app);
    json!({
        "mode": if is_static { "static" } else { "server" },
        "isolationShown": if is_static { super::static_engine::ISOLATION_NOTE.to_string() } else { app.isolation.clone() },
        "appId": app.app_id,
        "serviceId": app.service_id,
        "workspace": app.owner_workspace,
        "workspaceHandle": ws_handle(&app.owner_workspace),
        "state": app.state,
        "stateReason": app.state_reason,
        "liveSeed": app.live_seed,
        "liveDeployment": app.live_deployment,
        "frontPort": app.front_port,
        "memoryLimitBytes": app.memory_limit_bytes,
        "isolation": app.isolation,
        "path": app.path,
        "source": app.source,
        "folder": app.folder_path,
        "label": if is_static { concat!("static: ", product_name!(), " serves the files (no App code runs)").to_string() } else { lab.text },
        "labelReason": lab.reason,
        "labelBack": lab.back,
        "io": k2_root_proto::apps::IoMax::from_column(app.io_max_json.as_deref()),
        "devices": app.devices(),
        "exception": app.exception_json.as_deref().and_then(|e| serde_json::from_str::<J>(e).ok()),
        "hosts": hosts_for(app, url.as_deref()),
        "url": url,
        "livePort": super::supervisor::live_port(&app.app_id),
        "link": super::gateway::status_json(&app.app_id),
    })
}

/// GET `/cli/app/link?app=` (S14): the App's gateway link — its port, the
/// in-wall URL, the pass's caps, rooms, expiry and rotation, counters.
/// Never the pass itself.
fn link(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let app = app_for(who, params.get("app").map(String::as_str))?;
    Ok(json!({ "ok": true, "app": app.app_id, "link": super::gateway::status_json(&app.app_id) }))
}

/// POST `/cli/app/link/rotate {app}` (S14): hand the App a new pass now
/// (the old one keeps working until its own expiry). It only refreshes,
/// so the manage-Apps switch is enough for an agent's own App.
fn link_rotate(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let expires = super::gateway::rotate(&app.app_id).map_err(|e| no("link_unavailable", 409, e))?;
    audit_human(&app.app_id, "link_rotate", who, json!({ "expiresAt": expires }));
    Ok(json!({ "ok": true, "app": app.app_id, "passExpiresAt": expires, "link": super::gateway::status_json(&app.app_id) }))
}

/// Published labels an App id could collide with (§8.4, AR7): reserved
/// words, and labels used by more than one workspace. Checked at daemon
/// boot (logged) and shown by `k2 app list`.
pub fn upgrade_notices() -> Vec<J> {
    let rows: Vec<(String, String)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Ok(mut st) = conn.prepare("SELECT name, project_id FROM published_services WHERE cmd != '(app)' ORDER BY name") else {
            return vec![];
        };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    };
    let mut by_name: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (n, p) in rows {
        by_name.entry(n).or_default().push(p);
    }
    let mut out = Vec::new();
    for (name, owners) in by_name {
        if let Some((code, _)) = deploy::app_id_problem(&name) {
            if code == codes::APP_ID_RESERVED {
                out.push(json!({
                    "label": name,
                    "issue": "reserved",
                    "hint": format!("'{name}' is a {CLI_NAME} app subcommand or {CLI_NAME} noun, so it can't become an App id; its App takes another id; the label can still move over ({CLI_NAME} app label take <app-id> {name}; {CLI_NAME} study app-move)"),
                }));
            }
        }
        if owners.len() > 1 {
            out.push(json!({
                "label": name,
                "issue": "duplicate",
                "workspaces": owners.iter().map(|o| ws_handle(o)).collect::<Vec<_>>(),
                "hint": format!("'{name}' is published by {} workspaces; App ids are unique on the box, so each workspace's App takes its own id and moves its own label over ({CLI_NAME} study app-move)", owners.len()),
            }));
        }
    }
    out
}

/// Log the upgrade notices once (daemon boot).
pub fn log_upgrade_notices() {
    for n in upgrade_notices() {
        k2_core::log_debug!("[apps] upgrade check: {}", n["hint"].as_str().unwrap_or(""));
    }
}

/// GET `/cli/app/list[?workspace=]`: a passport sees its own workspace's
/// Apps; others see every App (or one workspace's). `?box=1` is the box
/// view for every caller (§4.1): all Apps with their maintaining agent and
/// footprint, nothing inside them (`coordination.rs`).
fn list(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    if params.get("box").is_some_and(|b| matches!(b.trim(), "1" | "true" | "yes")) {
        return super::coordination::box_view(who);
    }
    let filter = match agent_ws(who) {
        Some(ws) => Some(ws.to_string()),
        None => match params.get("workspace").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(w) => Some(ws_by_token(w).ok_or_else(|| no(codes::BAD_REQUEST, 404, format!("no workspace '{w}'")))?.id),
            None => None,
        },
    };
    let apps = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_apps(&conn, filter.as_deref()).map_err(db_err)?
    };
    // 0.46.3: the legacy --cmd services next to the Apps, labelled, with
    // where to read how to move them (a passport: its own workspace's).
    let legacy: Vec<J> = super::legacy::services(who)
        .into_iter()
        .filter(|l| filter.as_deref().is_none_or(|w| l["workspace"] == w))
        .collect();
    let mut out = json!({
        "ok": true,
        // 0.46.4 (update continuity R16): each App's engine column.
        "apps": apps
            .iter()
            .map(|a| {
                let mut v = app_summary(a);
                v["engine"] = super::rehost::engine_json(a);
                // 0.46.4 (PA17): the App's database and its major.
                v["database"] = super::pg_choice::database_json(a);
                v
            })
            .collect::<Vec<_>>(),
        "legacy": legacy,
        "notices": if agent_ws(who).is_some() { vec![] } else { upgrade_notices() },
    });
    // The workspace's switches and cores (prd-agent-app-permissions-v1 §2,
    // §3): the agent's own, or the one a person asked for
    // (`k2 app access <ws>` reads it here).
    if let Some(ws) = filter.as_deref() {
        out["access"] = super::cores::access_json(ws);
    }
    if agent_ws(who).is_none() {
        // Q4: the agents 0197 kept on "Build and run Apps" (Settings → Apps).
        out["accessReview"] = super::access::review_json();
    }
    Ok(out)
}

/// GET `/cli/app/inspect?app=`: the row, the runtime, the live Seed
/// (manifest, `createdWith`, report), the last deployment, and whether the
/// deploy audit chain verifies.
fn inspect(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let box_services = super::box_service_routes::summary_json(&app);
    // 0.46.4 (PA17): before the lock below (it reads K2's records too).
    let database = super::pg_choice::database_json(&app);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let seed = match app.live_seed.as_deref() {
        Some(h) => store::get_seed(&conn, h).map_err(db_err)?,
        None => None,
    };
    let last = store::list_deployments(&conn, &app.app_id, 1).map_err(db_err)?.into_iter().next();
    let chain = deploy::audit::verify(&conn).map_err(db_err)?;
    Ok(json!({
        "ok": true,
        "app": app_summary(&app),
        "database": database,
        "row": app,
        "runtime": super::supervisor::runtime_json(&app.app_id),
        // 0.46.4 (update continuity R16): fingerprint, policy, the "can't run
        // two copies" setting, sessions, the wave's word on this App.
        "rehost": super::rehost::app_json(&app),
        "liveSeed": seed,
        "lastDeployment": last,
        "boxServices": box_services,
        "audit": match chain {
            Ok(n) => json!({ "verified": true, "rows": n }),
            Err(b) => json!({ "verified": false, "brokenAt": b.seq, "reason": b.reason }),
        },
    }))
}

/// GET `/cli/app/history?app=[&limit=]` (who / from / to / why / result),
/// or `?widget=<name>` for a Garden widget's deploy-audit rows (S9).
fn history(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let limit = params.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(20).clamp(1, 200);
    if let Some(w) = params.get("widget").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        // 0.47.2 (C-216): an agent reads a widget's deploy history when it
        // may edit that widget (on the list of every Garden that places it).
        if let Some((ws, _)) = who.passport() {
            if !crate::zen_access_routes::agent_reads_widget(w, ws) {
                return Err(no(codes::OWNER_ONLY, 403, concat!("a Garden widget's history is read by the person and by an agent on the list of every Garden that places it (", cli_name!(), " zen history --widget)")));
            }
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        let rows = deploy::audit::list_for(&conn, deploy::audit::SUBJECT_GARDEN_WIDGET, w, limit).map_err(db_err)?;
        return Ok(json!({ "ok": true, "widget": w, "audit": rows }));
    }
    // `users=1`: what happened to the App's people, not its deploys. Any App with
    // people, a `--cmd` one too; an agent only its own workspace's.
    if params.get("users").is_some_and(|u| u == "1") {
        let t = super::grace::target(who, params.get("app").map(String::as_str))?;
        let subject = k2_core::skin::guest_rooms::audit_subject(&t.service_id);
        let db = k2_core::db::shared();
        let conn = db.lock();
        let rows = deploy::audit::list_people_for(&conn, deploy::audit::SUBJECT_APP, &subject, limit).map_err(db_err)?;
        return Ok(json!({ "ok": true, "app": t.name, "audit": rows, "users": true }));
    }
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    let deps = store::list_deployments(&conn, &app.app_id, limit).map_err(db_err)?;
    let audit = deploy::audit::list_without_people_for(&conn, deploy::audit::SUBJECT_APP, &app.app_id, limit).map_err(db_err)?;
    let chain = deploy::audit::verify(&conn).map_err(db_err)?;
    // 0.46.8: which of these `k2 app rollback --to` can still reach.
    let stored = store::seed_hashes(&conn).map_err(db_err)?;
    let targets = store::rollback_targets(&conn, &app.app_id, app.live_seed.as_deref(), store::SWEEP_KEEP_DEPLOYMENTS).map_err(db_err)?;
    let deployments = deps
        .iter()
        .map(|d| {
            // A row that crashed is no way back, even when an earlier run
            // of its Seed is.
            let target = targets.iter().find(|t| Some(&t.seed) == d.to_seed.as_ref()).filter(|_| store::stayed_live(d));
            let mut row = serde_json::to_value(d).map_err(db_err)?;
            row["seedStored"] = json!(d.to_seed.as_ref().is_some_and(|h| stored.contains(h)));
            row["rollbackable"] = json!(target.is_some_and(|t| !t.crosses_migration));
            row["crossesMigration"] = json!(target.is_some_and(|t| t.crosses_migration));
            row["freedSoon"] = json!(target.is_some_and(|t| !t.kept));
            Ok(row)
        })
        .collect::<R<Vec<J>>>()?;
    let rollback_to: Vec<&store::RollbackTarget> = targets.iter().filter(|t| t.usable()).collect();
    Ok(json!({
        "ok": true,
        "app": app.app_id,
        "liveSeed": app.live_seed,
        "rollbackTo": rollback_to,
        "keepDeployments": store::SWEEP_KEEP_DEPLOYMENTS,
        "keepUnusedDays": store::SWEEP_MAX_AGE_SECS / 86_400,
        "deployments": deployments,
        "audit": audit,
        "auditVerified": chain.is_ok(),
    }))
}

pub(crate) fn read_log(app_id: &str, deployment: &str) -> String {
    let p = deploy::deployment_log_path(app_id, deployment);
    let mut text = std::fs::read_to_string(p.with_extension("log.1")).unwrap_or_default();
    text.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
    // A walled instance's own output is its capped log file, read through
    // the engine (protocol 3, S17; the journal for a deployment an older
    // engine started); the file here holds K2's lines about it.
    let guarded = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_app(&conn, app_id).ok().flatten().is_some_and(|a| a.isolation == "container")
    };
    if guarded && k2_root_proto::apps::AppId::parse(app_id).is_some() {
        match super::guarded::logs(app_id, deployment, 5000) {
            Ok(j) => text.push_str(&j),
            Err(e) => text.push_str(&format!("[k2] the engine's journal for this deployment isn't readable: {}\n", e.message)),
        }
    }
    text
}

/// GET `/cli/app/logs?app=[&deployment=][&tail=N]`: one deployment's log
/// (default: the live one, else the newest), framed as untrusted (§5.9).
fn logs(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let dep = match params.get("deployment").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => match app.live_deployment.clone() {
            Some(d) => d,
            None => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                store::list_deployments(&conn, &app.app_id, 1)
                    .map_err(db_err)?
                    .into_iter()
                    .next()
                    .map(|d| d.id)
                    .ok_or_else(|| no("not_found", 404, format!("{} has no deployments yet", app.app_id)))?
            }
        },
    };
    // A failed build's log (`b-…`, named in k2 app errors): the App's own
    // log folder, so only its owner can name it.
    if super::wall_build::is_build_log_id(&dep) {
        let p = deploy::deployment_log_path(&app.app_id, &dep);
        let text = std::fs::read_to_string(&p).map_err(|_| no("not_found", 404, format!("no build log {dep} of {}", app.app_id)))?;
        let tail = params.get("tail").and_then(|t| t.parse::<usize>().ok()).unwrap_or(200).clamp(1, 5000);
        let lines: Vec<&str> = text.lines().collect();
        let body = lines[lines.len().saturating_sub(tail)..].join("\n");
        return Ok(json!({
            "ok": true,
            "app": app.app_id,
            "deployment": dep,
            "framed": deploy::framing::frame(&app.app_id, "build", &body, LOG_CAP),
        }));
    }
    if !dep.starts_with("d-") || !dep[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(no(codes::BAD_REQUEST, 400, "not a deployment id"));
    }
    let owned = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_deployment(&conn, &dep).map_err(db_err)?.is_some_and(|d| d.app_id == app.app_id)
    };
    if !owned {
        return Err(no("not_found", 404, format!("no deployment {dep} of {}", app.app_id)));
    }
    let tail = params.get("tail").and_then(|t| t.parse::<usize>().ok()).unwrap_or(200).clamp(1, 5000);
    let text = read_log(&app.app_id, &dep);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(tail);
    let body = lines[start..].join("\n");
    Ok(json!({
        "ok": true,
        "app": app.app_id,
        "deployment": dep,
        "framed": deploy::framing::frame(&app.app_id, "logs", &body, LOG_CAP),
    }))
}

/// Lines that read like errors (a cheap first cut; stage 0's runtime error
/// pipe, S4, gives structured errors).
fn is_error_line(l: &str) -> bool {
    let x = l.to_ascii_lowercase();
    ["error", "exception", "traceback", "panic", "fatal", "unhandled", "uncaught", "segmentation fault", "killed"]
        .iter()
        .any(|k| x.contains(k))
}

/// `since` for `k2 app errors`: seconds (`3600`) or `30m`, `1h`, `2d`,
/// `45s`; default an hour.
pub(crate) fn errors_since_secs(raw: Option<&str>) -> R<i64> {
    let Some(t) = raw.map(str::trim).filter(|t| !t.is_empty()) else { return Ok(3600) };
    let secs = if t.bytes().all(|b| b.is_ascii_digit()) {
        t.parse::<i64>().ok()
    } else {
        super::audit::parse_since(t, 0).map(|ms| -ms / 1000).filter(|s| *s > 0)
    };
    secs.map(|s| s.max(1)).ok_or_else(|| no(codes::BAD_REQUEST, 400, format!("since is seconds or 30m, 1h, 2d, not '{t}'")))
}

/// GET `/cli/app/errors?app=[&since=<secs|1h>][&kind=crash|health|build|deploy]`:
/// the App's failure history (crashes, failed health gates, deploys that
/// couldn't start, failed builds; newest first, `kind` filters it), then
/// failed/rolled-back/stalled deployments with their reason, and
/// error-looking lines from recent deployment logs, framed as untrusted
/// (§5.9). An agent reads only its own workspace's Apps.
fn errors(who: &Who, params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let since = errors_since_secs(params.get("since").map(String::as_str))?;
    let kind = match params.get("kind").map(|k| k.trim()).filter(|k| !k.is_empty()) {
        None => None,
        Some(k) => Some(
            *k2_core::app_audit::FAILURE_KINDS
                .iter()
                .find(|x| **x == k)
                .ok_or_else(|| no(codes::BAD_REQUEST, 400, format!("kind is crash, health, build or deploy, not '{k}'")))?,
        ),
    };
    let cutoff = deploy::now() - since;
    let failures = {
        let conn = k2_core::app_audit::open(&k2_core::app_audit::db_path()).map_err(|e| no("audit_unavailable", 503, format!("app-audit.db: {e}")))?;
        let q = k2_core::app_audit::FailureQuery { app_id: &app.app_id, since_ms: Some(cutoff * 1000), kind, limit: 200 };
        k2_core::app_audit::list_failures(&conn, &q).map_err(|e| no("audit_unavailable", 503, e.to_string()))?
    };
    let deps = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_deployments(&conn, &app.app_id, 50).map_err(db_err)?
    };
    let recent: Vec<_> = deps.into_iter().filter(|d| d.started_at >= cutoff || d.finished_at.is_some_and(|f| f >= cutoff)).collect();
    let events: Vec<J> = recent
        .iter()
        .filter(|d| d.error.is_some())
        .map(|d| {
            json!({
                "deployment": d.id, "kind": d.kind, "result": d.result, "at": d.finished_at.unwrap_or(d.started_at),
                "error": d.error.as_deref().map(deploy::framing::strip_controls),
            })
        })
        .collect();
    let mut lines = String::new();
    for d in recent.iter().take(5) {
        for l in read_log(&app.app_id, &d.id).lines().filter(|l| is_error_line(l)) {
            lines.push_str(&format!("[{}] {l}\n", d.id));
        }
    }
    Ok(json!({
        "ok": true,
        "app": app.app_id,
        "sinceSecs": since,
        "kind": kind,
        "failures": failures,
        "events": events,
        "framed": deploy::framing::frame(&app.app_id, "errors", &lines, LOG_CAP),
    }))
}

/// `409 uninstall_drops_access`: what the uninstall would leave behind.
pub(crate) const UNINSTALL_DROPS_ACCESS: &str = "uninstall_drops_access";

/// What uninstalling `app` drops: its skin-side access
/// (`skin::app_chat::AppAccess`) and the vault secrets people shared with
/// its service (`None`: the vault couldn't be read, so they weren't
/// counted). K2's own per-App files (the seal key, the App key) aren't
/// shares: K2 makes them and uninstall cleans them up.
pub(crate) fn access_counts(app: &AppRow) -> R<J> {
    let a = k2_core::skin::app_chat::app_access(&app.service_id).map_err(|e| no("db_error", 500, e))?;
    let k2_own = [super::seal::SEAL_FILE, super::grace::KEY_FILE];
    let shares: Option<usize> = crate::vault::get()
        .ok()
        .and_then(|v| v.grants_to(&k2_vault::Consumer::published_service(app.service_id.clone())).ok())
        .map(|g| g.iter().filter(|(g, _)| !g.file_name.as_deref().is_some_and(|f| k2_own.contains(&f))).count());
    let mut out = serde_json::to_value(&a).unwrap_or(J::Null);
    out["secretShares"] = json!(shares);
    out["total"] = json!(a.total() as usize + shares.unwrap_or(0));
    Ok(out)
}

/// What [`access_counts`] found, in words: `["3 App logins", "1 chat Space
/// bound to it"]` (only the counts above zero).
pub(crate) fn loss_parts(c: &J) -> Vec<String> {
    let n = |k: &str| c[k].as_u64().unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    for (k, one, many) in [
        ("logins", "App login", "App logins"),
        ("chatGrants", "chat grant the App gave", "chat grants the App gave"),
        ("otherGrants", "other grant on the App", "other grants on the App"),
        ("ownerGrants", "owner grant to the App", "owner grants to the App"),
        ("secretShares", "secret shared with it", "secrets shared with it"),
        ("spaces", "chat Space bound to it", "chat Spaces bound to it"),
    ] {
        match n(k) {
            0 => {}
            1 => parts.push(format!("1 {one}")),
            x => parts.push(format!("{x} {many}")),
        }
    }
    parts
}

fn refuse_if_access_would_drop(app: &AppRow) -> R<()> {
    let c = access_counts(app)?;
    if c["total"].as_u64().unwrap_or(0) == 0 {
        return Ok(());
    }
    let parts = loss_parts(&c);
    let mut r = no(
        UNINSTALL_DROPS_ACCESS,
        409,
        format!(
            "uninstalling {a} would drop {}. A reinstall is a new App and gets none of it back. \
             To add a public URL, use {CLI_NAME} app expose {a} --tunnel (no reinstall). \
             To uninstall anyway: {CLI_NAME} app uninstall {a} --drop-access",
            parts.join(", "),
            a = app.app_id
        ),
    );
    r.extra = Some(json!({ "wouldDrop": c }));
    Err(r)
}

/// POST `/cli/app/uninstall {app, purge?, dropAccess?}`: stop, release the URL label,
/// drop the App and its service row. Seeds stay (the sweep removes them);
/// the deploy audit stays. Uninstalling its own App is switch 1's (N2).
/// `purge` also removes the App folder (its data): the owner in person,
/// with a fresh vault confirm bound to the App, every time, the owner
/// token included (slice E, F3); passports and shell tabs refused.
pub(crate) fn uninstall(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let purge = b(&v, "purge");
    // App-governed Spaces S7 (PRD §9.2, Q4): never drop people's access
    // silently. Without --purge (the owner's in-person delete), an App that
    // still has logins, grants, secret shares or chat Spaces is refused
    // with the counts unless the caller says `dropAccess`.
    if !purge && !b(&v, "dropAccess") {
        refuse_if_access_would_drop(&app)?;
    }
    if purge {
        super::access::purge_confirm(who, &app.app_id, s(&v, "confirmToken"))?;
    }
    super::supervisor::stop_app(&app, &actor(who))?;
    // Its guests' sign-ins end with it: `dropAccess` means what it says, and
    // an App that's gone has no one left to be signed in to. Before the row
    // goes, so a failure here leaves an uninstall the caller can run again.
    k2_core::skin::revoke_sessions_for_app(&app.service_id).map_err(db_err)?;
    super::supervisor::forget(&app.app_id);
    super::egress_proxy::stop(&app.app_id);
    if cfg!(target_os = "linux") && k2_root_proto::apps::AppId::parse(&app.app_id).is_some() && std::path::Path::new(k2_root_proto::engine::SOCKET).exists() {
        // Guarded leftovers (stopped units, the id slot on purge, the
        // gateway rule). Best effort: a process-only App has none.
        if let Err(e) = super::guarded::remove_app(&app.app_id, purge) {
            k2_core::log_debug!("[apps] uninstall {}: engine: {}", app.app_id, e.message);
        }
        // The process exception's own state belongs to k2appx: the root
        // helper deletes it.
        if purge && app.is_process_exception() {
            if let Err(e) = super::process_exception::purge(&app.app_id) {
                k2_core::log_debug!("[apps] uninstall {}: process state: {}", app.app_id, e.message);
            }
        }
    }
    let svc = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::get_by_id(&conn, &app.service_id).map_err(db_err)?
    };
    let tunnel = svc.as_ref().is_some_and(|r| r.expose == k2_core::published_services::EXPOSE_TUNNEL);
    // 0.46.3: labels it took over from its workspace's legacy services go
    // back to them (or their hostnames go, when the service is gone).
    super::labels::give_back_all(&app);
    // 0.46.9 (vs-live A7): a catalog App's suite labels (chat, meet) and
    // its lineage go with it; its Meetings Space is unbound in Sew below
    // (`app_removed`), because the install recorded it.
    let released = super::catalog_job::forget_app(&app.app_id);
    let label_is_ours = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let ours = !matches!(
            k2_core::db::schema::SubdomainWorkspace::self_unclaim(&conn, &app.app_id, &app.owner_workspace),
            Ok(k2_core::db::schema::SelfUnclaim::Foreign { .. })
        );
        store::delete_app(&conn, &app.app_id).map_err(db_err)?;
        let _ = k2_core::published_services::delete(&conn, &app.owner_workspace, &app.app_id);
        ours
    };
    if tunnel && label_is_ours {
        if let Ok(cfg) = k2_core::tunnel::config::load() {
            if !cfg.token.trim().is_empty() {
                let _ = k2_core::tunnel::subdomains::delete_subdomain(&cfg.token, &app.app_id);
            }
        }
        crate::session_events::emit_tunnel_subdomains_changed();
    }
    // K-M3: the seal key's grant goes; --purge destroys the key too.
    super::seal::forget(&app.app_id, &app.service_id, purge);
    // 0.46.11: uninstalling disconnects its databases (its logins stop,
    // its database secrets go; the databases stay).
    super::db_connect::forget_for_uninstall(&app);
    // The Supabase-compatible layer goes with it (its door login stops;
    // auth.users stays in the database).
    super::compat::routes::forget_for_uninstall(&app.app_id);
    // prd-custom-app-push-v1 CP17: its push devices, settings and keys go.
    crate::app_push::forget_app(&app.service_id);
    // prd-app-phone-pairing-v1: its pairing config, codes and link files go.
    crate::app_pairing::forget_app(&app.service_id, Some(&app.app_id));
    // 0.46.7: its update feed (key, releases, counts, token, staging).
    super::updates_routes::forget_app(&app.app_id, &app.service_id);
    // 0.46.16: its request log (`k2 app requests`): a reinstall under the
    // same id starts with none. It stopped above, so nothing new arrives.
    let requests_cleared = super::requests::forget_app(&app.app_id, std::time::Duration::from_secs(10));
    if requests_cleared.is_none() {
        k2_core::log_debug!("[apps] uninstall {}: its request log could not be cleared", app.app_id);
    }
    crate::email_notify::forget_app(&app.service_id);
    // Sew for Apps A6 (Q12): people whose only App this was lose chat
    // (deactivated, never deleted); its guests-chat grant goes.
    if let Err(e) = k2_core::skin::app_chat::app_removed(&app.service_id, "system:app-removed") {
        k2_core::log_debug!("[apps] {}: WARN chat users of a removed App: {e}", app.app_id);
    }
    audit_human(&app.app_id, "uninstall", who, json!({ "purge": purge, "suiteLabels": released }));
    if purge {
        let _ = std::fs::remove_dir_all(deploy::app_dir(&app.app_id));
    } else {
        let _ = std::fs::remove_file(deploy::app_dir(&app.app_id).join("app.json"));
    }
    let _ = crate::session_events::emit(crate::session_events::SessionEvent::PublishServicesChanged { project_id: app.owner_workspace.clone() });
    let mut out = json!({ "ok": true, "app": app.app_id, "purged": purge });
    if requests_cleared.is_none() {
        out["warnings"] = json!([concat!("its request log (", cli_name!(), " app requests) could not be cleared: a reinstall under this id would show the old rows")]);
    }
    Ok(out)
}
