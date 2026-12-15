//! `/cli/publish/*` — daemon-owned published services.
//!
//! GET: list, logs, leftovers. POST: run/start/stop/rm + subdomain
//! claim/unclaim (self-only 0074 stamp). Mutating routes are POST-only
//! (GET twins 405). Not under `/cli/tunnel/` (owner-only deny).

use std::collections::HashMap;
use std::path::PathBuf;

use k2_core::db::schema::{SelfUnclaim, SubdomainWorkspace};
use k2_core::tunnel::own_names::OwnNames;

use crate::cli::{need_project, opt_param, str_param};
use crate::cli_response::CliResponse;
use crate::label_owner;
use crate::publish_runtime::{self, ProbeTimeout, PublishError, RunSpec};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

const FOREIGN_STICKER: &str =
    "label_owned_by_other_workspace: not yours; ask the server owner to transfer it";

fn resolve_project_id(project: &str) -> Result<String, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT id FROM projects WHERE path = ?1 OR id = ?1",
        rusqlite::params![project],
        |r| r.get(0),
    )
    .map_err(|_| format!("no registered workspace matches {project:?}"))
}

fn resolve_project_path(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT path FROM projects WHERE id = ?1",
        rusqlite::params![project_id],
        |r| r.get(0),
    )
    .ok()
}

fn err_to_resp(e: PublishError) -> CliResponse {
    let body = match e.body {
        Some(b) => b.to_string(),
        None => serde_json::json!({ "error": e.message }).to_string(),
    };
    CliResponse {
        status: e.status,
        content_type: "application/json",
        body,
    }
}

fn boolish(params: &HashMap<String, String>, keys: &[&str]) -> bool {
    for k in keys {
        if let Some(v) = params.get(*k) {
            if matches!(v.as_str(), "1" | "true" | "on" | "yes") {
                return true;
            }
        }
    }
    false
}

fn parse_port(params: &HashMap<String, String>) -> Result<u16, CliResponse> {
    let raw = str_param(params, "port");
    if raw.trim().is_empty() {
        return Err(CliResponse::bad_request("Missing port"));
    }
    raw.parse::<u16>()
        .map_err(|_| CliResponse::bad_request("port must be an integer 1–65535"))
        .and_then(|p| {
            if p == 0 {
                Err(CliResponse::bad_request("Missing port"))
            } else {
                Ok(p)
            }
        })
}

/// `--probe-timeout` on `/cli/publish/run`: `probeTimeout` is a duration
/// (`90s`, `10m`, `1500ms`, bare seconds) or `default`; `probeTimeoutMs`
/// is whole milliseconds. Absent = keep the stored grace (new rows get the
/// default). Capped at 15 min.
fn parse_probe_timeout_param(params: &HashMap<String, String>) -> Result<ProbeTimeout, CliResponse> {
    if let Some(raw) = opt_param(params, "probeTimeoutMs").or_else(|| opt_param(params, "probe_timeout_ms")) {
        let ms: u64 = raw.trim().parse().map_err(|_| {
            CliResponse::bad_request("probeTimeoutMs must be a whole number of milliseconds (at most 900000 = 15m)")
        })?;
        if ms == 0 || ms > k2_core::published_services::PROBE_TIMEOUT_MAX_MS {
            return Err(CliResponse::bad_request(
                "--probe-timeout must be more than 0 and at most 15m (probeTimeoutMs 1..=900000)",
            ));
        }
        return Ok(ProbeTimeout::Ms(ms));
    }
    if let Some(raw) = opt_param(params, "probeTimeout").or_else(|| opt_param(params, "probe_timeout")) {
        if raw.trim().eq_ignore_ascii_case("default") {
            return Ok(ProbeTimeout::Default);
        }
        return k2_core::published_services::parse_probe_timeout(&raw)
            .map(ProbeTimeout::Ms)
            .map_err(CliResponse::bad_request);
    }
    Ok(ProbeTimeout::Keep)
}

/// The held-request form of a run's `--probe-timeout` (`"<ms>ms"`,
/// `"default"`, or null).
fn probe_timeout_body(p: ProbeTimeout) -> serde_json::Value {
    match p {
        ProbeTimeout::Keep => serde_json::Value::Null,
        ProbeTimeout::Default => serde_json::json!("default"),
        ProbeTimeout::Ms(ms) => serde_json::json!(format!("{ms}ms")),
    }
}

/// GET dispatcher: list + logs + leftovers + 405 twins for POST-only paths.
pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    if !path.starts_with("/cli/publish/") {
        return None;
    }
    Some(match path {
        "/cli/publish/list" => handle_list(params),
        "/cli/publish/logs" => handle_logs(params),
        "/cli/publish/leftovers" => handle_leftovers(params),
        "/cli/publish/validate" => handle_validate(params),
        "/cli/publish/client-ip/list" => handle_client_ip_list(),
        "/cli/publish/visibility" => crate::publish_site_routes::handle_show(params),
        "/cli/publish/sessions" => crate::publish_site_routes::handle_sessions(params),
        "/cli/publish/client-ip"
        | "/cli/publish/run"
        | "/cli/publish/start"
        | "/cli/publish/stop"
        | "/cli/publish/rm"
        | "/cli/publish/subdomain/claim"
        | "/cli/publish/subdomain/unclaim"
        | "/cli/publish/open"
        | "/cli/publish/sessions/revoke"
        | "/cli/publish/frame"
        | "/cli/publish/expose" => CliResponse::method_not_allowed(),
        _ => CliResponse::not_found(),
    })
}

thread_local! {
    /// The classified caller of the current POST (set by
    /// [`dispatch_post_as`]); `None` = not classified (unit tests, old
    /// call sites), treated as a human.
    static CALLER: std::cell::RefCell<Option<crate::caller_who::Who>> = const { std::cell::RefCell::new(None) };
}

/// [`dispatch_post`] with the classified caller, so `run` can apply the
/// App runtime's `--cmd` mapping (prd-k2-app-runtime-v1 §8.2, S13).
pub fn dispatch_post_as(path: &str, params: &HashMap<String, String>, who: crate::caller_who::Who) -> CliResponse {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            CALLER.with(|c| *c.borrow_mut() = None);
        }
    }
    let _clear = Clear;
    CALLER.with(|c| *c.borrow_mut() = Some(who.clone()));
    // 0.46.6 (client papercut 12): a held `k2 publish run` (a `publish_run`
    // request) says where the owner sees it and raises the agent's
    // `apps.approve` card, as every `/cli/app/*` hold does; `--assign
    // <login>` (0.46.17) names who it goes to, checked before it runs.
    let assign = match crate::apps::held_cards::assign_param(params) {
        Ok(a) => a,
        Err(e) => return crate::apps::routes::respond(Err(e)),
    };
    crate::apps::held_cards::with_assign(assign, || crate::apps::approvals::enrich_held(&who, dispatch_post(path, params)))
}

/// The classified caller of this POST. Nothing classified: refused by the
/// routes that ask.
fn caller() -> crate::caller_who::Who {
    CALLER.with(|c| c.borrow().clone()).unwrap_or(crate::caller_who::Who::Invalid)
}

fn caller_agent_ws() -> Option<String> {
    CALLER.with(|c| match c.borrow().as_ref() {
        Some(crate::caller_who::Who::Agent { project_id, .. }) => Some(project_id.clone()),
        _ => None,
    })
}

/// The release the `--cmd` mapping is enforced from (§8.2: "before
/// 0.46.1: unchanged"). Its own release, not the cut-over's: a NEW agent
/// `--cmd` service is gated from 0.46.1, while existing services keep
/// their environment (no cut-over is set: [`k2_core::app_grace::CUTOVER_RELEASE`]).
pub const PUBLISH_RUN_GATE_FROM: &str = "0.46.1";

/// 0.46.1 (lane 1, K5): the gate holds an agent's open-path run for the
/// owner wherever the box has the open path. The daemon's own
/// environment (the owner's, never an agent's) can change that:
/// `K2_OPEN_APPS_GATE=warn` puts back 0.46.0's warn-only answer
/// everywhere; `=enforce` holds an agent's new `--cmd` run even where the
/// open path isn't ready (it then runs as before once approved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateMode {
    Warn,
    OpenPath,
    Always,
}

fn gate_mode() -> GateMode {
    gate_mode_by(std::env::var("K2_OPEN_APPS_GATE").ok().as_deref())
}

fn gate_mode_by(v: Option<&str>) -> GateMode {
    match v.map(str::trim) {
        Some("warn") => GateMode::Warn,
        Some("enforce") => GateMode::Always,
        _ => GateMode::OpenPath,
    }
}

/// Does the gate hold this run (given where it would go)? A re-run of an
/// existing legacy service by an agent without "Build and run Apps"
/// (`switch_off`) is held wherever it goes.
fn gate_holds(mode: GateMode, route: &CmdRoute, switch_off: bool) -> bool {
    match mode {
        GateMode::Warn => false,
        GateMode::Always => true,
        // DM-5: a dev server has no wall at all, on every box.
        GateMode::OpenPath => switch_off || matches!(route, CmdRoute::Open | CmdRoute::Dev),
    }
}

/// Why an agent's run is gated (`publish_run_gate`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Gate {
    why: String,
    /// A re-run of an existing legacy service by an agent whose switch 1
    /// is off (held on every route, not only the open path).
    switch_off: bool,
}

/// The warn-only answer a gated run carries where the gate doesn't hold
/// (the open path isn't ready on this box, or the owner set
/// `K2_OPEN_APPS_GATE=warn`): the run went through (`held: false`);
/// `message` says so, then what the gate asks for.
fn crossover_notice(name: &str, why: &str) -> serde_json::Value {
    let mut c = why.chars();
    let why_sentence: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    serde_json::json!({
        "from": PUBLISH_RUN_GATE_FROM,
        "mode": "warn",
        "held": false,
        "wouldHold": true,
        "hint": why,
        "message": format!("{name} ran unwalled, without the open-path gate (this box has no open path, or the owner set the gate to warn). {why_sentence}"),
    })
}

/// §8.2 / §5.11.5, prd-agent-app-permissions-v1 N1: a
/// **new** `--cmd` service from an agent is an open-path App, and the open
/// path loosens the wall: every new service waits for the owner's
/// in-person confirm (one held request per service; the "…and publish
/// open Apps" standing approval is retired). A re-run or restart of an
/// existing legacy service stays free under switch 1 "Build and run Apps";
/// without it the re-run is held too. `None` = no gate applies (a human,
/// `--skin`, another workspace's call, or a legacy re-run with switch 1).
///
/// DM-5: `--dev` is gated the same way. An agent's first `--dev` run of a label
/// (new, or an existing service turning into a dev server) waits for the
/// person; re-running a dev service it already has follows the legacy rule.
fn publish_run_gate(project_id: &str, name: &str, skin: bool, dev: bool) -> Option<Gate> {
    let ws = caller_agent_ws()?;
    if skin || ws != project_id {
        return None;
    }
    let legacy = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::get_by_project_name(&conn, project_id, name)
            .ok()
            .flatten()
            .is_some_and(|r| r.cmd != k2_core::published_services::CMD_APP_SENTINEL && (!dev || r.dev_mem_mb.is_some()))
    };
    let level = crate::apps::access::level(project_id);
    if dev && !legacy {
        return Some(dev_gate());
    }
    gate_for(legacy, level)
}

/// Why an agent's first `--dev` run of a label waits.
fn dev_gate() -> Gate {
    Gate {
        why: concat!("a --dev service runs from your live folder with no wall around it, so each new one waits for the owner's in-person approval \
              (", cli_name!(), " app approve <id> from a terminal outside ", product_name!(), ", or Settings → Cores → App Approvals)")
            .into(),
        switch_off: false,
    }
}

/// What an approved `publish_run` request is bound to: the App (workspace
/// and name), the exact command, the folder, the port and the tunnel.
/// `probeTimeout` and `cwdExplicit` change nothing the owner approved.
const APPROVED_RUN_KEYS: &[&str] = &["projectId", "name", "cmd", "cwd", "port", "noTunnel"];

/// A service or App made within this long after an approval was made by
/// that approval (`run_approved` creates it right after the decision);
/// one made later is a new one, which the old approval never covered.
const MADE_BY_APPROVAL_SECS: i64 = 600;

/// The owner's approval this re-run repeats exactly (client papercut 13):
/// `(request id, when it lapses)`. It stands while
/// - the service or App is still this workspace's under the name, and was
///   not removed and made again after the approval;
/// - it is the name's latest approved `publish_run`, not revoked
///   (`k2 app approvals revoke`), with this run's fingerprint
///   ([`APPROVED_RUN_KEYS`]);
/// - it was decided within [`k2_core::app_grace::requests::STANDING_RUN_SECS`].
///
/// `None`: ask (a new App, anything changed, revoked, or lapsed).
fn approved_run(project_id: &str, name: &str, body: &serde_json::Value) -> Option<(String, i64)> {
    use k2_core::app_grace::requests as reqs;
    let db = k2_core::db::shared();
    let conn = db.lock();
    let service = k2_core::published_services::get_by_project_name(&conn, project_id, name).ok().flatten().map(|s| s.created_at);
    let app = k2_core::deploy::store::get_app(&conn, &name.to_ascii_lowercase())
        .ok()
        .flatten()
        .filter(|a| a.owner_workspace == project_id && a.source == "folder" && a.path == "open")
        .map(|a| a.created_at);
    let made_at = service.into_iter().chain(app).max()?;
    let r = reqs::approved_same(&conn, reqs::KIND_PUBLISH_RUN, project_id, name, body, APPROVED_RUN_KEYS).ok().flatten()?;
    // `dev` is only on a --dev run's body, so approvals from before it still
    // match their own runs, and an approval never crosses between the two.
    if r.body.get("dev") != body.get("dev") {
        return None;
    }
    let decided = r.decided_at.unwrap_or(r.requested_at);
    let lapses = decided + reqs::STANDING_RUN_SECS;
    let now = k2_core::deploy::now();
    (now < lapses && made_at <= decided + MADE_BY_APPROVAL_SECS).then_some((r.id, lapses))
}

/// The gate for an agent's run: `legacy` = an existing `--cmd` service.
fn gate_for(legacy: bool, level: crate::apps::access::Level) -> Option<Gate> {
    if legacy {
        if level >= crate::apps::access::Level::Build {
            return None;
        }
        return Some(Gate {
            why: concat!("re-running this service needs \"Build and run Apps\" on this workspace (the owner turns it on: \
                  ", cli_name!(), " app access <workspace> --build on), or the owner approves this run")
                .into(),
            switch_off: true,
        });
    }
    Some(Gate {
        why: format!(
            "from {PRODUCT_NAME} {PUBLISH_RUN_GATE_FROM} a new --cmd service from an agent is an open-path App, which loosens its wall: \
             each new service waits for the owner's in-person approval ({CLI_NAME} app approve <id> from a terminal outside {PRODUCT_NAME}, or \
             Settings → Cores → App Approvals)"
        ),
        switch_off: false,
    })
}

/// Run a publish request the owner approved (a held `publish_run`): on
/// the open path when this box has it (K5), else as in 0.46.0.
pub(crate) fn run_approved(body: &serde_json::Value) -> Result<serde_json::Value, crate::apps::routes::Refusal> {
    let g = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let dev = dev_from_body(body);
    if dev.is_none() && cmd_route(&g("projectId"), &g("name")) == CmdRoute::Open {
        let run = crate::apps::open::Run {
            project_id: g("projectId"),
            name: g("name"),
            cmd: g("cmd"),
            cwd: PathBuf::from(g("cwd")),
            port: body.get("port").and_then(|v| v.as_u64()).and_then(|p| u16::try_from(p).ok()).unwrap_or(0),
            no_tunnel: body.get("noTunnel").and_then(|v| v.as_bool()).unwrap_or(false),
        };
        // The owner approved it in person: the run is theirs.
        return crate::apps::open::publish_run(&crate::caller_who::Who::Owner, &run);
    }
    let probe_timeout = match body.get("probeTimeout").and_then(|v| v.as_str()) {
        None => ProbeTimeout::Keep,
        Some(v) if v.trim().eq_ignore_ascii_case("default") => ProbeTimeout::Default,
        Some(v) => k2_core::published_services::parse_probe_timeout(v)
            .map(ProbeTimeout::Ms)
            .map_err(|e| crate::apps::routes::no("publish_failed", 409, e))?,
    };
    let spec = RunSpec {
        project_id: g("projectId"),
        name: g("name"),
        cmd: g("cmd"),
        cwd: PathBuf::from(g("cwd")),
        port: body.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16,
        no_tunnel: body.get("noTunnel").and_then(|v| v.as_bool()).unwrap_or(false),
        replace_spec: true,
        skin: false,
        skin_root: String::new(),
        cwd_explicit: body.get("cwdExplicit").and_then(|v| v.as_bool()).unwrap_or(false),
        transfer: false,
        probe_timeout,
        dev,
    };
    publish_runtime::run(spec)
        .map(|svc| serde_json::to_value(svc).unwrap_or(serde_json::Value::Null))
        .map_err(|e| crate::apps::routes::no("publish_failed", 409, e.message))
}

/// A held `--dev` run's settings: what the person approved.
fn dev_from_body(body: &serde_json::Value) -> Option<crate::publish_dev::DevSpec> {
    let d = body.get("dev")?;
    let defaults = crate::publish_dev::DevSpec::default();
    Some(crate::publish_dev::DevSpec {
        idle_secs: d.get("idleSecs").and_then(|v| v.as_i64()),
        mem_mb: d.get("memMb").and_then(|v| v.as_i64()).unwrap_or(defaults.mem_mb),
        cpus: d.get("cpus").and_then(|v| v.as_f64()).unwrap_or(defaults.cpus),
    })
}

/// A `--dev` run's flags (`dev`, `idle`, `mem`, `cpus`). `Ok(None)`: not a dev
/// run. `--idle off` keeps a dev server up with nobody using it, so it's a
/// person's call (DM-6).
fn parse_dev_params(params: &HashMap<String, String>, who: &crate::caller_who::Who) -> Result<Option<crate::publish_dev::DevSpec>, CliResponse> {
    use crate::publish_dev as dev;
    let idle = opt_param(params, "idle");
    let mem = opt_param(params, "mem");
    let cpus = opt_param(params, "cpus");
    if !boolish(params, &["dev"]) {
        if idle.is_some() || mem.is_some() || cpus.is_some() {
            return Err(coded_refusal("400 Bad Request", "usage", "--idle, --mem and --cpus go with --dev".into()));
        }
        return Ok(None);
    }
    let bad = |e: String| coded_refusal("400 Bad Request", "usage", e);
    let mut spec = dev::DevSpec::default();
    if let Some(raw) = idle {
        spec.idle_secs = dev::parse_idle(&raw).map_err(bad)?;
        if spec.idle_secs.is_none() && !who.is_admin() {
            return Err(coded_refusal(
                "403 Forbidden",
                "idle_off_person_only",
                "only the owner or an admin can keep a dev server up with --idle off; pick a limit up to 24h".into(),
            ));
        }
    }
    if let Some(raw) = mem {
        spec.mem_mb = dev::parse_mem(&raw).map_err(bad)?;
    }
    if let Some(raw) = cpus {
        spec.cpus = dev::parse_cpus(&raw).map_err(bad)?;
    }
    Ok(Some(spec))
}

/// A refusal with its own code (`{error, code}`).
fn coded_refusal(status: &'static str, code: &str, message: String) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "error": message, "code": code }).to_string(),
    }
}

/// Retired: `--skin` makes no new sites. Sites already on
/// it keep working and keep re-running until each moves to an App.
///
/// Tests of the old gateway still need new ones: `K2_PUBLISH_NEW_SKIN=allow`
/// works only in a debug build. A release daemon ignores it.
const NEW_SKIN_SWITCH: &str = "K2_PUBLISH_NEW_SKIN";

/// Debug builds only, like the repo's other test overrides.
fn new_skin_allowed(switch: Option<&str>, debug_build: bool) -> bool {
    debug_build && switch.map(str::trim) == Some("allow")
}

/// `--skin` on a name with no `--skin` site under it.
fn refuse_new_skin(project_id: &str, name: &str) -> Option<CliResponse> {
    if new_skin_allowed(std::env::var(NEW_SKIN_SWITCH).ok().as_deref(), cfg!(debug_assertions)) {
        return None;
    }
    let normalized = name.trim().to_ascii_lowercase();
    let existing = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::get_by_project_name(&conn, project_id, &normalized).ok().flatten()
    };
    if existing.is_some_and(|r| r.kind == k2_core::published_services::KIND_SKIN) {
        return None;
    }
    Some(coded_refusal(
        "410 Gone",
        "skin_retired",
        format!(
            "--skin no longer makes new sites, because Apps replaced it. '{normalized}' wasn't created. \
             For a folder of files: {CLI_NAME} app init --template static, then {CLI_NAME} app deploy ({CLI_NAME} study app-deploys). \
             For a server of your own: {CLI_NAME} publish run {normalized} --cmd \"<your server>\" --port <n>. Sites already on --skin keep working."
        ),
    ))
}

/// POST dispatcher.
pub fn dispatch_post(path: &str, params: &HashMap<String, String>) -> CliResponse {
    match path {
        "/cli/publish/run" => handle_run(params),
        "/cli/publish/start" => handle_start(params),
        "/cli/publish/stop" => handle_stop(params),
        "/cli/publish/rm" => handle_rm(params),
        "/cli/publish/subdomain/claim" => handle_subdomain_claim(params),
        "/cli/publish/subdomain/unclaim" => handle_subdomain_unclaim(params),
        "/cli/publish/frame" => handle_frame(params),
        "/cli/publish/expose" => handle_expose(params),
        "/cli/publish/client-ip" => handle_client_ip_set(params),
        "/cli/publish/visibility" => crate::publish_site_routes::handle_set(params, &caller()),
        "/cli/publish/open" => crate::publish_site_routes::handle_open(params, &caller()),
        "/cli/publish/sessions/revoke" => crate::publish_site_routes::handle_revoke(params, &caller()),
        _ => CliResponse::not_found(),
    }
}

/// `GET /cli/publish/client-ip/list`: the nested labels that opted in to K2's
/// client-IP rewrite (0.46.3). Every other nested label is a raw splice.
fn handle_client_ip_list() -> CliResponse {
    let labels: Vec<String> = k2_core::tunnel::client_ip_labels::load().into_iter().collect();
    CliResponse::ok_json(serde_json::json!({ "labels": labels }).to_string())
}

/// Does this box know a nested service called `label` (lowercase)? The
/// control plane's routing map (tunnel cache), the 0074 label stamps, the
/// published services and the Apps (their id is their label). The cache
/// alone isn't enough: it is empty until the first refresh and on an
/// air-gapped box.
fn nested_label_known(label: &str) -> bool {
    if k2_core::tunnel::subdomains::current().targets.contains_key(label) {
        return true;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    if SubdomainWorkspace::map(&conn).is_ok_and(|m| m.contains_key(label)) {
        return true;
    }
    if k2_core::published_services::list_all(&conn)
        .is_ok_and(|rows| rows.iter().any(|r| r.name.eq_ignore_ascii_case(label)))
    {
        return true;
    }
    k2_core::deploy::store::get_app(&conn, label).is_ok_and(|a| a.is_some())
}

/// `POST /cli/publish/client-ip` `{label, on}`: opt a nested service in or
/// out of the client-IP rewrite. `on` = its HTTP/1.1 requests get
/// `X-K2-Client-IP` (client copies of the forwarding headers dropped;
/// non-HTTP/1.x answered 400). `off` = the raw splice (the default).
/// Applies to the next connection. Apps use their manifest
/// (`host.clientIp`), not this list.
fn handle_client_ip_set(params: &HashMap<String, String>) -> CliResponse {
    let label = str_param(params, "label");
    let on = match opt_param(params, "on").as_deref().map(str::trim) {
        Some("true" | "1" | "on") => true,
        Some("false" | "0" | "off") => false,
        _ => return CliResponse::bad_request(concat!("pass on=true|false (", cli_name!(), " publish client-ip <label> on|off)")),
    };
    let norm = match k2_core::tunnel::client_ip_labels::normalize_label(&label) {
        Ok(l) => l,
        Err(e) => return CliResponse::bad_request(e),
    };
    // Smoke r6: an unknown label used to be stored and reported "on".
    // `off` still clears a listed label whose service is gone.
    let listed = k2_core::tunnel::client_ip_labels::load().contains(&norm);
    if !(nested_label_known(&norm) || (!on && listed)) {
        return CliResponse {
            status: "404 Not Found",
            content_type: "application/json",
            body: serde_json::json!({
                "error": format!(
                    "no nested service {norm:?} on this box ({CLI_NAME} publish subdomain list, {CLI_NAME} app list): nothing changed"
                ),
                "code": "label_not_found",
            })
            .to_string(),
        };
    }
    match k2_core::tunnel::client_ip_labels::set(&label, on) {
        Ok(labels) => CliResponse::ok_json(
            serde_json::json!({
                "label": label.trim().to_ascii_lowercase(),
                "clientIp": on,
                "labels": labels.into_iter().collect::<Vec<_>>(),
            })
            .to_string(),
        ),
        Err(e) => CliResponse::bad_request(e),
    }
}

fn forbidden_sticker() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": FOREIGN_STICKER }).to_string(),
    }
}

/// Same rules as renderer `nestedPublicUrl`: https public_url host prefix,
/// else `https://<label>.<box name>` under the box's primary name (`own`:
/// the zone it is served in, `<primary>.k2.dev` on a K5 box that kept it),
/// else null. Never fabricates.
pub(crate) fn nested_public_url(label: &str, own: &OwnNames, public_url: Option<&str>) -> Option<String> {
    let clean_label = label.trim();
    if clean_label.is_empty() {
        return None;
    }
    let url = public_url.unwrap_or("").trim().trim_end_matches('/');
    if let Some(host) = url.strip_prefix("https://") {
        if !host.is_empty() {
            return Some(format!("https://{clean_label}.{host}"));
        }
    }
    own.primary().map(|p| format!("https://{clean_label}.{p}"))
}

/// GET /cli/publish/leftovers?project= — this workspace's 0074 labels
/// unioned with the in-memory tunnel cache. Never calls Connect /
/// `refresh_once`. Empty cache still returns stickers.
fn handle_leftovers(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let stored = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match SubdomainWorkspace::list_for_project(&conn, &project_id) {
            Ok(rows) => rows,
            Err(e) => return CliResponse::internal_error(e.to_string()),
        }
    };
    let cache = k2_core::tunnel::subdomains::current();
    let public_url = k2_core::tunnel::tunnel_status().public_url;
    let own = OwnNames::of(&cache.primary);
    let leftovers: Vec<serde_json::Value> = stored
        .into_iter()
        .map(|(label, stored_target)| {
            let target = match cache.targets.get(&label) {
                Some(t) if !t.is_empty() => t.clone(),
                _ => stored_target,
            };
            let url = nested_public_url(&label, &own, public_url.as_deref());
            serde_json::json!({
                "label": label,
                "target": target,
                "url": url,
            })
        })
        .collect();
    CliResponse::ok_json(serde_json::json!({ "leftovers": leftovers }).to_string())
}

/// POST /cli/publish/subdomain/claim — self-only 0074 stamp. INSERT if
/// unattributed or already this workspace; a label another workspace
/// holds → 409 `label_owned_by_other_workspace`, no rewrite.
///
/// - `check=1`: decide only, write nothing. The CLI asks this BEFORE any
///   control-plane create/point/rm so a foreign label is never touched.
/// - `transfer=1`: owner/admin only — move the label to this workspace
///   (audited). Agents and members get 403 `transfer_owner_only`.
/// - `check=1&release=1`: the same ownership answer for a remove; skips the
///   `meet`/`chat` reservation (nothing is claimed). `skin` stays refused.
pub(crate) fn handle_subdomain_claim(params: &HashMap<String, String>) -> CliResponse {
    let label = str_param(params, "label");
    if label.trim().is_empty() {
        return CliResponse::bad_request("Missing label");
    }
    // `skin` first so its 400 is unchanged; `meet`/`chat` after the
    // project resolves (an old same-workspace row may re-stamp).
    if k2_core::skin::is_reserved_nested_label(&label)
        && !k2_core::skin::is_grandfathered_reserved_label(&label)
    {
        return CliResponse::bad_request(k2_core::skin::reserved_nested_label_error(&label));
    }
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    // `check=1&release=1` is the ownership question before a REMOVE
    // (`k2 publish subdomain rm`): it writes nothing, so an old `meet` /
    // `chat` label can still be deleted by the workspace that may own it.
    let release_check = boolish(params, &["check"]) && boolish(params, &["release"]);
    if !release_check {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(resp) = label_owner::refuse_reserved_claim(&conn, &label, &project_id) {
            return resp;
        }
    }
    let target = opt_param(params, "target");
    let transfer = boolish(params, &["transfer"]);
    let label_lc = label.trim().to_ascii_lowercase();
    // audit-app-agent-access-0464 fix 3: an agent never claims a hostname
    // that already serves something on this box while no workspace holds
    // it and nothing of its own names it: that is a held `label_transfer`
    // with a card for the owner (`apps::agent_grants`).
    if !release_check && !transfer && agent_claim_needs_owner(&label_lc, &project_id) {
        if boolish(params, &["check"]) {
            return CliResponse {
                status: "409 Conflict",
                content_type: "application/json",
                body: serde_json::json!({
                    "code": "label_needs_owner",
                    "error": format!("label_needs_owner: '{label_lc}' already serves something on this box and no workspace holds it."),
                    "hint": format!("{CLI_NAME} publish subdomain claim {label_lc} files a request for the owner (a card on your Thread)."),
                    "label": label_lc,
                })
                .to_string(),
            };
        }
        let who = crate::apps::routes::Who::Agent {
            project_id: project_id.clone(),
            session_id: String::new(),
        };
        return crate::apps::routes::respond(crate::apps::agent_grants::label_transfer_held(
            &who,
            &project_id,
            None,
            &label_lc,
            "claim",
            None,
            opt_param(params, "reason").as_deref(),
        ));
    }
    if boolish(params, &["check"]) {
        return match label_owner::check(&label, &project_id, transfer) {
            Ok(decision) => CliResponse::ok_json(
                serde_json::json!({
                    "success": true,
                    "check": true,
                    "label": label_lc,
                    "projectId": project_id,
                    "transfer": matches!(decision, label_owner::Decision::Transfer { .. }),
                })
                .to_string(),
            ),
            Err(r) => r.into_response(),
        };
    }
    match label_owner::claim_checked(&label, &project_id, target.as_deref(), transfer) {
        Ok(decision) => {
            crate::session_events::emit_tunnel_subdomains_changed();
            CliResponse::ok_json(
                serde_json::json!({
                    "success": true,
                    "label": label_lc,
                    "projectId": project_id,
                    "transferred": matches!(decision, label_owner::Decision::Transfer { .. }),
                })
                .to_string(),
            )
        }
        Err(r) => r.into_response(),
    }
}

/// An agent's claim the owner decides (audit fix 3): the caller is an
/// agent passport, no workspace holds `label`, the hostname already
/// serves something on this box (the control plane's map), and no
/// published service of `project_id` has that name.
fn agent_claim_needs_owner(label: &str, project_id: &str) -> bool {
    if label_owner::current() != label_owner::Caller::Agent {
        return false;
    }
    if !k2_core::tunnel::subdomains::current().targets.contains_key(label) {
        return false;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let held = k2_core::db::schema::SubdomainWorkspace::owner_of(&conn, label).ok().flatten().is_some();
    let ours = k2_core::published_services::get_by_project_name(&conn, project_id, label).ok().flatten().is_some();
    !held && !ours
}

/// POST /cli/publish/subdomain/unclaim — drop THIS workspace's sticker.
/// Foreign 0074 → 403, no rewrite.
fn handle_subdomain_unclaim(params: &HashMap<String, String>) -> CliResponse {
    let label = str_param(params, "label");
    if label.trim().is_empty() {
        return CliResponse::bad_request("Missing label");
    }
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let outcome = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match SubdomainWorkspace::self_unclaim(&conn, &label, &project_id) {
            Ok(o) => o,
            Err(e) => return CliResponse::bad_request(e.to_string()),
        }
    };
    match outcome {
        SelfUnclaim::Foreign { .. } => forbidden_sticker(),
        SelfUnclaim::Removed => {
            crate::session_events::emit_tunnel_subdomains_changed();
            CliResponse::ok_json(
                serde_json::json!({
                    "success": true,
                    "label": label.trim().to_ascii_lowercase(),
                    "removed": true,
                })
                .to_string(),
            )
        }
        SelfUnclaim::Absent => CliResponse::ok_json(
            serde_json::json!({
                "success": true,
                "label": label.trim().to_ascii_lowercase(),
                "removed": false,
            })
            .to_string(),
        ),
    }
}

fn handle_list(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    match publish_runtime::list(&project_id) {
        Ok(services) => {
            CliResponse::ok_json(serde_json::json!({ "services": services }).to_string())
        }
        Err(e) => err_to_resp(e),
    }
}

fn handle_logs(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let mut n: usize = 200;
    if let Some(lines) = opt_param(params, "lines") {
        if let Ok(v) = lines.parse::<usize>() {
            n = v.max(1);
        }
    }
    if let Some(tail) = opt_param(params, "tail") {
        if let Ok(v) = tail.parse::<usize>() {
            n = v.max(1);
        }
    }
    let text = publish_runtime::read_log_tail(&project_id, &name, n);
    CliResponse::ok_json(
        serde_json::json!({
            "name": name,
            "text": text,
        })
        .to_string(),
    )
}

/// GET `/cli/publish/validate?name=` or `?dir=` (`k2 app validate`,
/// decision-k2-runtime-v1 stage 0): parse every JS/TS file and inline
/// script of an App's folder and run the leak lints. `name` checks a
/// published App's own folder (its `--skin` dir, else its `--cwd`); `dir`
/// a workspace-relative folder (default: the workspace). Read-only.
/// `status` is `ok` or `failed` (`k2 app validate` exits 0 or 1).
fn handle_validate(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let Some(ws) = resolve_project_path(&project_id) else {
        return CliResponse::bad_request("workspace has no path");
    };
    let name = str_param(params, "name");
    let dir_param = str_param(params, "dir");
    let (dir, shown) = if !name.trim().is_empty() {
        let row = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::get_by_project_name(&conn, &project_id, &name)
        };
        let row = match row {
            Ok(Some(r)) => r,
            Ok(None) => {
                return CliResponse {
                    status: "404 Not Found",
                    content_type: "application/json",
                    body: serde_json::json!({
                        "error": "not_found",
                        "message": format!("no published App named '{}' in this workspace", name.trim()),
                        "suggestion": concat!("list them with ", cli_name!(), " publish ps, or check a folder with ", cli_name!(), " app validate --dir <path>"),
                    })
                    .to_string(),
                }
            }
            Err(e) => return CliResponse::internal_error(format!("published_services: {e}")),
        };
        let base = PathBuf::from(&row.cwd);
        let dir = if row.kind == k2_core::published_services::KIND_SKIN && row.skin_root.trim().is_empty() {
            return CliResponse::bad_request(format!(
                "'{}' serves {PRODUCT_NAME}'s bundled app pages, not code of its own; nothing to validate",
                row.name
            ));
        } else if row.kind == k2_core::published_services::KIND_SKIN {
            base.join(row.skin_root.trim())
        } else {
            base
        };
        (dir, row.name.clone())
    } else {
        let rel = if dir_param.trim().is_empty() { "." } else { dir_param.trim() };
        let checked = if rel == "." {
            Ok(String::new())
        } else {
            publish_runtime::validate_skin_root(std::path::Path::new(&ws), rel)
        };
        match checked {
            Ok(r) => (PathBuf::from(&ws).join(&r), if r.is_empty() { ".".to_string() } else { r }),
            Err(e) => return CliResponse::bad_request(e.replace("skinRoot", "dir")),
        }
    };
    if !dir.is_dir() {
        return CliResponse::bad_request(format!("{} is not a folder", dir.display()));
    }
    let r = k2_core::jscheck::app::check_dir(&dir);
    let ok = r.errors.is_empty();
    CliResponse::ok_json(
        serde_json::json!({
            "ok": ok,
            "status": if ok { "ok" } else { "failed" },
            "target": shown,
            "dir": dir.display().to_string(),
            "files": r.files,
            "errors": r.errors,
            "warnings": r.warnings,
            "skipped": r.skipped,
        })
        .to_string(),
    )
}

fn handle_run(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let cmd = str_param(params, "cmd");
    let skin = boolish(params, &["skin"]);
    let skin_root = opt_param(params, "skinRoot")
        .or_else(|| opt_param(params, "skin_root"))
        .unwrap_or_default();
    let cwd_explicit = opt_param(params, "cwd").is_some();
    if skin && cwd_explicit {
        return CliResponse::bad_request("--cwd and --skin are mutually exclusive");
    }
    if skin && !cmd.trim().is_empty() {
        return CliResponse::bad_request("--cmd and --skin are mutually exclusive");
    }
    let port = match parse_port(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if skin {
        if let Some(refusal) = refuse_new_skin(&project_id, &name) {
            return refusal;
        }
    }
    let who = CALLER.with(|c| c.borrow().clone()).unwrap_or(crate::caller_who::Who::Invalid);
    // 0.46.20: a command line runs as the server's own user, like a shell,
    // so a login's `cmd` needs an Admin or Owner login.
    if matches!(who, crate::caller_who::Who::Login { .. }) && !who.is_admin() && !cmd.trim().is_empty() {
        return crate::v2_spawn::shell_tab_needs_admin_response();
    }
    let dev = match parse_dev_params(params, &who) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let no_tunnel = boolish(params, &["noTunnel", "no_tunnel"]);
    let probe_timeout = match parse_probe_timeout_param(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let cwd = opt_param(params, "cwd")
        .map(PathBuf::from)
        .or_else(|| resolve_project_path(&project_id).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(&project));
    // M2 (S0): the daemon runs, copies and serves this folder for the
    // caller, so an agent's (a session passport's) folder is one it may read
    // itself: never K2's home or a credential folder, and inside its
    // workspace when its folder fence is on.
    // Review F5: a caller that didn't classify (an API session, nothing)
    // can't publish at all; the reach check keys on the request's principal
    // when it has one, else the passport's workspace. The folder is stored
    // as it resolved when checked, and checked again at every start
    // (`publish_runtime::start_inner`).
    if matches!(who, crate::caller_who::Who::Wrong | crate::caller_who::Who::Invalid) {
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({ "ok": false, "error": { "code": "forbidden", "hint": "this credential can't publish a service" } }).to_string(),
        };
    }
    let reach_ws = crate::caller_workspace::principal_from_params(params)
        .map(|p| p.workspace_uuid)
        .or_else(|| who.passport().map(|(ws, _)| ws.to_string()));
    let cwd = match reach_ws {
        Some(ws) => {
            let mut folders = vec![cwd.clone()];
            if !skin_root.trim().is_empty() {
                folders.push(cwd.join(skin_root.trim()));
            }
            if let Some(refusal) = crate::agent_isolation::reach_refusal(&ws, &folders, "publish") {
                return refusal;
            }
            std::fs::canonicalize(&cwd).unwrap_or(cwd)
        }
        None => cwd,
    };
    // K5 (§8.2): a NEW --cmd label, or a re-run of an open-path folder App,
    // runs on the open path when this box has it; an existing --cmd
    // service is untouched in 0.46.1.
    // PA-7: `--dev` never takes the open path: its copy of the folder would
    // never see an edit.
    let route = if skin {
        CmdRoute::Legacy
    } else if dev.is_some() {
        CmdRoute::Dev
    } else {
        cmd_route(&project_id, &name)
    };
    // S13 / §5.11.5: an agent's open-path run needs both switches, or it
    // is held for the owner. Where the open path isn't ready (macOS, an
    // unprepared box) the run stays as in 0.46.0, with the notice.
    let gate = publish_run_gate(&project_id, &name, skin, dev.is_some());
    let mut run_body = serde_json::json!({
        "projectId": project_id, "name": name, "cmd": cmd, "cwd": cwd.display().to_string(),
        "port": port, "noTunnel": no_tunnel, "cwdExplicit": cwd_explicit,
        "probeTimeout": probe_timeout_body(probe_timeout),
    });
    if let Some(d) = &dev {
        run_body["dev"] = serde_json::json!({ "idleSecs": d.idle_secs, "memMb": d.mem_mb, "cpus": d.cpus });
    }
    // 0.46.6 (client papercut 13): the owner already approved this exact run
    // (same App, command, folder, port and tunnel) and it is still the
    // App's latest approved run: the identical re-run goes through. Any
    // change asks again.
    let approved_run = gate.as_ref().and_then(|_| approved_run(&project_id, &name, &run_body));
    let gate = if approved_run.is_some() { None } else { gate };
    let approved_note = approved_run.as_ref().map(|(id, lapses)| {
        serde_json::json!({
            "request": id,
            "expiresAt": lapses,
            "note": format!(
                "the owner approved this exact run of {name} ({id}): the same command, folder, port and tunnel run again \
                 without asking until it lapses (30 days after the approval, or when {name} is removed) or the owner \
                 revokes it ({CLI_NAME} app approvals revoke {id}); any change asks the owner again"
            ),
        })
    });
    let hold_run = |reasons: Vec<String>| {
        let body = run_body.clone();
        let diff = if dev.is_some() {
            serde_json::json!([format!("new dev server {name}: {cmd} (port {port}), from your live folder with no wall")])
        } else {
            serde_json::json!([format!("new open-path App {name}: {cmd} (port {port})")])
        };
        crate::apps::routes::respond(crate::apps::grace::hold(
            &who,
            k2_core::app_grace::requests::KIND_PUBLISH_RUN,
            None,
            &name,
            &project_id,
            body,
            diff,
            reasons,
        ))
    };
    // C4 (disk guard, prd-app-resources-disk-guard-v1 §6.1): a NEW --cmd
    // service, or an open-path run that takes a new snapshot, before the
    // gate (an agent without --disk-override gets disk_low instead of a
    // request the owner would approve into a full disk). A re-run of an
    // existing legacy service is never checked.
    let disk = match publish_disk_check(&who, &project_id, &name, &cwd, &route, skin, opt_param(params, "diskOverride").as_deref()) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let disk_extra = match disk {
        DiskStep::Go(x) => x,
        DiskStep::Hold(reasons) => {
            let mut all: Vec<String> = gate.as_ref().map(|g| vec![g.why.clone()]).unwrap_or_default();
            all.extend(reasons);
            return hold_run(all);
        }
    };
    if let Some(g) = gate.as_ref() {
        let why = g.why.as_str();
        if gate_holds(gate_mode(), &route, g.switch_off) {
            let mut reasons = vec![why.to_string()];
            if let Some(o) = disk_extra.get("diskOverride") {
                reasons.push(format!("past the disk guard: {}", o["reason"].as_str().unwrap_or("")));
            }
            return hold_run(reasons);
        }
    }
    if matches!(route, CmdRoute::Open) {
        let run = crate::apps::open::Run { project_id, name, cmd, cwd, port, no_tunnel };
        return crate::apps::routes::respond(crate::apps::open::publish_run(&who, &run).map(|mut v| {
            crate::apps::resources::decorate(&mut v, disk_extra);
            if let (Some(n), Some(o)) = (approved_note, v.as_object_mut()) {
                o.insert("approvedRun".into(), n);
            }
            v
        }));
    }
    let not_ready = match &route {
        CmdRoute::NotReady(why) => Some(why.clone()),
        _ => None,
    };
    // G8: a public site that turns into a dev server doesn't stay public by
    // accident. The run says so.
    let was_public = dev.is_some() && {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::site_visibility::effective(&conn, &name).is_ok_and(|v| v.mode == k2_core::site_visibility::Mode::Public && !v.dev)
    };
    match publish_runtime::run(RunSpec {
        project_id,
        name,
        cmd,
        cwd,
        port,
        no_tunnel,
        replace_spec: true,
        skin,
        skin_root,
        cwd_explicit,
        transfer: boolish(params, &["transfer"]),
        probe_timeout,
        dev,
    }) {
        Ok(svc) => {
            let mut v = serde_json::to_value(&svc).unwrap_or(serde_json::Value::Null);
            if let Some(o) = v.as_object_mut() {
                if dev.is_some() {
                    o.insert("devWarning".into(), serde_json::json!(crate::publish_dev::DEV_WARNING));
                }
                if was_public {
                    o.insert(
                        "visibilityNote".into(),
                        serde_json::json!(concat!("it was public, and a dev server isn't public by accident: it is private now (", cli_name!(), " publish visibility <name> public --dev-is-public to choose otherwise)")),
                    );
                }
                if let Some(g) = gate {
                    // Where the open path isn't ready (or the owner set
                    // K2_OPEN_APPS_GATE=warn) the run goes through, with
                    // the notice of what the gate would do.
                    let name = o.get("name").and_then(|n| n.as_str()).unwrap_or("this service").to_string();
                    o.insert("crossover".into(), crossover_notice(&name, &g.why));
                }
                if let serde_json::Value::Object(m) = disk_extra {
                    o.extend(m);
                }
                if let Some(n) = approved_note {
                    o.insert("approvedRun".into(), n);
                }
                if let Some(why) = not_ready {
                    o.insert(
                        "wall".into(),
                        serde_json::json!({
                            "path": "legacy",
                            "label": "Unwalled (the open path isn't ready on this box)",
                            "why": why,
                        }),
                    );
                }
            }
            CliResponse::ok_json(v.to_string())
        }
        Err(e) => err_to_resp(e),
    }
}

/// What the disk guard decided for a `k2 publish run`.
pub(crate) enum DiskStep {
    /// Go ahead; merge these fields into the answer.
    Go(serde_json::Value),
    /// An override that waits for the owner: file the `publish_run` hold
    /// with these reasons.
    Hold(Vec<String>),
}

/// C4: the disk check for a run that creates a service or a snapshot.
pub(crate) fn publish_disk_check(
    who: &crate::caller_who::Who,
    project_id: &str,
    name: &str,
    cwd: &std::path::Path,
    route: &CmdRoute,
    skin: bool,
    disk_override: Option<&str>,
) -> Result<DiskStep, CliResponse> {
    use crate::apps::resources as res;
    if skin {
        return Ok(DiskStep::Go(serde_json::json!({})));
    }
    let need = match route {
        // An open-path run snapshots the whole folder, stored twice.
        CmdRoute::Open => crate::apps::open::folder_app(project_id, name)
            .and_then(|a| res::seed_size(a.live_seed.as_deref()))
            .unwrap_or(0)
            .saturating_mul(2),
        _ => {
            let exists = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::published_services::get_by_project_name(&conn, project_id, name).ok().flatten().is_some()
            };
            if exists {
                // A re-run of an existing legacy service: never checked.
                return Ok(DiskStep::Go(serde_json::json!({})));
            }
            0
        }
    };
    let paths = vec![cwd.to_path_buf(), k2_core::paths::k2_home()];
    match res::decide(who, "publish run", name, &paths, need, disk_override, None, false) {
        Ok(res::Decision::Go(x)) => Ok(DiskStep::Go(x)),
        Ok(res::Decision::Refuse(r)) => Err(crate::apps::routes::refusal_response(&r)),
        Ok(res::Decision::Hold { finding, reason }) => Ok(DiskStep::Hold(res::hold_reasons(&finding, "publish run", &reason))),
        Err(r) => Err(crate::apps::routes::refusal_response(&r)),
    }
}

/// `k2 publish stop|start|rm` on an open-path folder App: the App's own
/// routes (§8.2), with the caller's rights there. `None` = not one.
fn open_path_verb(verb: &str, project_id: &str, name: &str, keep_hostname: bool) -> Option<CliResponse> {
    let app = crate::apps::open::folder_app(project_id, name)?;
    let who = CALLER.with(|c| c.borrow().clone()).unwrap_or(crate::caller_who::Who::Invalid);
    Some(crate::apps::routes::respond(crate::apps::open::publish_verb(&who, verb, &app, keep_hostname)))
}

/// Where a `--cmd` run goes (K5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CmdRoute {
    /// An existing `--cmd` service: unchanged in 0.46.1.
    Legacy,
    /// A new label (or an open-path folder App's re-run) on a box with the
    /// open path.
    Open,
    /// A new label where the open path isn't ready: 0.46.0's behaviour.
    NotReady(String),
    /// `--dev`: the process lane, whatever the box has (PA-7).
    Dev,
}

fn cmd_route(project_id: &str, name: &str) -> CmdRoute {
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::published_services::get_by_project_name(&conn, project_id, name).ok().flatten()
    };
    let open_app = crate::apps::open::folder_app(project_id, name).is_some();
    route_for(row.map(|r| r.cmd != k2_core::published_services::CMD_APP_SENTINEL), open_app, crate::apps::open::ready())
}

/// The pure part of [`cmd_route`]: `legacy_row` = this workspace has a row
/// under the name (`Some(true)` a `--cmd` service, `Some(false)` an App's).
fn route_for(legacy_row: Option<bool>, open_app: bool, ready: Result<(), String>) -> CmdRoute {
    match (legacy_row, open_app) {
        (Some(true), _) => CmdRoute::Legacy,
        (_, true) => match ready {
            Ok(()) => CmdRoute::Open,
            Err(why) => CmdRoute::NotReady(why),
        },
        // Another kind of App under the name: publish_runtime refuses it
        // (`is_an_app`), as in 0.46.0.
        (Some(false), false) => CmdRoute::Legacy,
        (None, false) => match ready {
            Ok(()) => CmdRoute::Open,
            Err(why) => CmdRoute::NotReady(why),
        },
    }
}

fn handle_start(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    if let Some(resp) = open_path_verb("start", &project_id, &name, false) {
        return resp;
    }
    match publish_runtime::start(&project_id, &name) {
        Ok(svc) => {
            CliResponse::ok_json(serde_json::to_string(&svc).unwrap_or_else(|_| "{}".into()))
        }
        Err(e) => err_to_resp(e),
    }
}

fn handle_stop(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    if let Some(resp) = open_path_verb("stop", &project_id, &name, false) {
        return resp;
    }
    match publish_runtime::stop(&project_id, &name) {
        Ok(svc) => {
            CliResponse::ok_json(serde_json::to_string(&svc).unwrap_or_else(|_| "{}".into()))
        }
        Err(e) => err_to_resp(e),
    }
}

fn handle_rm(params: &HashMap<String, String>) -> CliResponse {
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let keep = boolish(params, &["keepHostname", "keep_hostname"]);
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    if let Some(resp) = open_path_verb("rm", &project_id, &name, keep) {
        return resp;
    }
    match publish_runtime::rm(&project_id, &name, keep) {
        Ok(()) => CliResponse::ok_json(serde_json::json!({ "ok": true, "name": name }).to_string()),
        Err(e) => err_to_resp(e),
    }
}

fn frame_error(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint } })
            .to_string(),
    }
}

/// POST /cli/publish/frame — owner only (FA3). Exactly one of
/// `allow` (space-separated origins, added to the default), `none: true`
/// (refuse every frame) or `reset: true` (back to the default). Restarts
/// the App's helper when it is running so the new headers apply at once.
///
/// The route-policy floor (Owner) already refuses Admin/Member logins with
/// `role_required`. An agent passport (TCP hook or cell socket) reaches
/// here stamped and gets `owner_only`: widening who may frame an App is
/// the owner's call, never an agent's.
fn handle_frame(params: &HashMap<String, String>) -> CliResponse {
    if crate::caller_workspace::request_principal().is_some()
        || params.contains_key(crate::caller_workspace::PRINCIPAL_BOUND_KEY)
    {
        return frame_error(
            "403 Forbidden",
            "owner_only",
            concat!(cli_name!(), " publish frame is owner-only: it decides which other sites may frame this App. \
             Ask your human to run it from a shell outside ", product_name!(), " (or the owner's terminal)."),
        );
    }
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    let allow = opt_param(params, "allow");
    let none = boolish(params, &["none"]);
    let reset = boolish(params, &["reset"]);
    let picked = [allow.is_some(), none, reset].iter().filter(|b| **b).count();
    if picked != 1 {
        return frame_error(
            "400 Bad Request",
            "usage",
            concat!("pass exactly one of allow, none or reset (", cli_name!(), " publish frame <name> --allow <origin> | --none | --reset)"),
        );
    }
    let change = if none {
        publish_runtime::FrameChange::None
    } else if reset {
        publish_runtime::FrameChange::Reset
    } else {
        let list: Vec<String> = allow
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(str::to_string)
            .collect();
        if list.is_empty() {
            return frame_error("400 Bad Request", "usage", "--allow needs an origin, e.g. https://partner.example");
        }
        publish_runtime::FrameChange::Allow(list)
    };
    match publish_runtime::set_frame(&project_id, &name, change) {
        Ok((svc, restarted)) => CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "service": svc,
                "restarted": restarted,
            })
            .to_string(),
        ),
        Err(publish_runtime::FrameSetError::Policy(e)) => {
            frame_error("400 Bad Request", e.code(), &e.to_string())
        }
        Err(publish_runtime::FrameSetError::Publish(e)) => err_to_resp(e),
    }
}

/// POST /cli/publish/expose — owner only (0.46.18): `expose: public` says a
/// `--cmd` service listens beyond this server on purpose (no bind warning, no
/// HOST=127.0.0.1 at its next start); `expose: server` undoes it. The route
/// policy (Owner) refuses Admin and Member logins with `role_required`; an
/// agent passport reaches here stamped and gets `owner_only`, before any
/// lookup: opening a port around the front door is never an agent's call.
fn handle_expose(params: &HashMap<String, String>) -> CliResponse {
    if crate::caller_workspace::request_principal().is_some()
        || params.contains_key(crate::caller_workspace::PRINCIPAL_BOUND_KEY)
    {
        return frame_error(
            "403 Forbidden",
            "owner_only",
            &format!(
                "{CLI_NAME} publish expose is the owner's: a service that listens beyond this server skips its front door (:443) and any sign-in. \
                 Ask your human to run it from a terminal outside {PRODUCT_NAME}. To listen on this server only, use HOST and PORT ({PRODUCT_NAME} sets them).",
            ),
        );
    }
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let name = str_param(params, "name");
    if name.trim().is_empty() {
        return CliResponse::bad_request("Missing name");
    }
    let public = match str_param(params, "expose").trim() {
        crate::publish_expose::PUBLIC => true,
        crate::publish_expose::SERVER => false,
        _ => {
            return frame_error(
                "400 Bad Request",
                "usage",
                &format!("expose is public or server ({} publish expose <name> public|server)", k2_core::brand::CLI_NAME),
            )
        }
    };
    let project_id = match resolve_project_id(&project) {
        Ok(id) => id,
        Err(e) => return CliResponse::bad_request(e),
    };
    match publish_runtime::set_expose(&project_id, &name, public, "owner") {
        Ok(svc) => CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "service": svc,
                "expose": if public { crate::publish_expose::PUBLIC } else { crate::publish_expose::SERVER },
            })
            .to_string(),
        ),
        Err(e) => err_to_resp(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M2 (S0): an agent's `publish run --cwd` is a folder it may read
    /// itself: K2's own folder is refused for any agent, a folder outside
    /// the workspace once its fence is on. Refused before anything runs.
    #[cfg(unix)]
    #[test]
    fn an_agents_publish_folder_is_one_it_may_read() {
        let home = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let ws = home.path().join("DevProjects/A");
        let elsewhere = home.path().join("sites/blog");
        let k2 = k2_core::paths::k2_home();
        for d in [&ws, &elsewhere, &k2] {
            std::fs::create_dir_all(d).unwrap();
        }
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, "publish-a", ws.to_string_lossy().as_ref()]).unwrap();
        }
        let agent = crate::caller_who::Who::Agent { project_id: id.clone(), session_id: "s-1".into() };
        let run = |cwd: &std::path::Path| {
            let params: HashMap<String, String> = [
                ("project", ws.display().to_string()),
                ("name", "m2probe".to_string()),
                ("cmd", "true".to_string()),
                ("cwd", cwd.display().to_string()),
                ("port", "45999".to_string()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            dispatch_post_as("/cli/publish/run", &params, agent.clone())
        };
        let out_of_reach = |r: &CliResponse| r.status == "403 Forbidden" && r.body.contains("path_out_of_reach");
        // (Only refusals here: an allowed run would start the service. What an
        // agent may read is `agent_fence::reach_refusal`'s own test.)
        let r = run(&k2);
        assert!(out_of_reach(&r), "K2's own folder: {} {}", r.status, r.body);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = ?1", [&id]).unwrap();
        }
        let r = run(&elsewhere);
        assert!(out_of_reach(&r), "fenced: outside the workspace: {} {}", r.status, r.body);
        // Review F5: a caller that didn't classify can't publish at all.
        for who in [crate::caller_who::Who::Wrong, crate::caller_who::Who::Invalid] {
            let params: HashMap<String, String> = [("project", ws.display().to_string()), ("name", "m2probe".into()), ("cmd", "true".into()), ("port", "45999".into())]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            let r = dispatch_post_as("/cli/publish/run", &params, who);
            assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        }
        // Review F5: a start re-checks the stored folder. A service published
        // from the workspace whose folder is now a link out is not started.
        let site = ws.join("site");
        std::os::unix::fs::symlink(&k2, &site).unwrap();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::insert(&conn, &id, "m2start", "true", &site.display().to_string(), 45998, k2_core::published_services::EXPOSE_LOCAL, k2_core::published_services::DESIRED_STOPPED, k2_core::published_services::KIND_CMD, "").unwrap();
        }
        let e = publish_runtime::start(&id, "m2start").expect_err("a folder that links out isn't started");
        assert!(format!("{e:?}").contains(&format!("{}'s own folder", k2_core::brand::PRODUCT_NAME)), "{e:?}");
    }

    /// DM-5: a dev server has no wall, so an agent's first one is held on
    /// every box, whether or not the open path is ready there. Only the owner's
    /// own warn mode lets it through.
    #[test]
    fn an_agents_first_dev_server_is_held_on_every_box() {
        assert!(gate_holds(GateMode::OpenPath, &CmdRoute::Dev, false), "held even where no open path exists");
        assert!(gate_holds(GateMode::Always, &CmdRoute::Dev, false));
        assert!(!gate_holds(GateMode::Warn, &CmdRoute::Dev, false), "the owner's warn mode never holds");
        let g = dev_gate();
        assert!(!g.switch_off);
        assert!(g.why.contains("no wall") && g.why.contains("in-person approval"), "{}", g.why);
    }

    /// DM-6: a person may run a dev server with no idle limit; an agent may
    /// not. The other flags need --dev.
    #[test]
    fn dev_flags_parse_and_idle_off_is_a_persons_call() {
        use crate::caller_who::Who;
        let params = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<HashMap<_, _>>();
        let agent = Who::Agent { project_id: "w".into(), session_id: "s".into() };
        assert_eq!(parse_dev_params(&params(&[]), &agent).ok().flatten(), None);
        let d = parse_dev_params(&params(&[("dev", "true")]), &agent).ok().flatten().expect("defaults");
        assert_eq!(d, crate::publish_dev::DevSpec::default());
        assert_eq!((d.idle_secs, d.mem_mb, d.cpus), (Some(3600), 4096, 2.0));
        let d = parse_dev_params(&params(&[("dev", "1"), ("idle", "2h"), ("mem", "2G"), ("cpus", "1.5")]), &agent).ok().flatten().expect("set");
        assert_eq!((d.idle_secs, d.mem_mb, d.cpus), (Some(7200), 2048, 1.5));

        let refused = parse_dev_params(&params(&[("dev", "1"), ("idle", "off")]), &agent).err().expect("an agent can't");
        assert_eq!(refused.status, "403 Forbidden", "{}", refused.body);
        assert!(refused.body.contains("idle_off_person_only"), "{}", refused.body);
        let d = parse_dev_params(&params(&[("dev", "1"), ("idle", "off")]), &Who::Owner).ok().flatten().expect("the owner can");
        assert_eq!(d.idle_secs, None);

        for bad in [&[("idle", "2h")][..], &[("mem", "2G")][..], &[("cpus", "2")][..]] {
            let r = parse_dev_params(&params(bad), &Who::Owner).err().expect("needs --dev");
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
            assert!(r.body.contains("go with --dev"), "{}", r.body);
        }
        for bad in [&[("dev", "1"), ("idle", "1m")][..], &[("dev", "1"), ("mem", "1M")][..], &[("dev", "1"), ("cpus", "0")][..]] {
            assert_eq!(parse_dev_params(&params(bad), &Who::Owner).err().expect("out of range").status, "400 Bad Request");
        }
    }

    /// `--dev` never reaches the open path (PA-7), and a held body keeps what
    /// the person approves. A non-dev body stays exactly as before 0.46.7, so
    /// approvals from before it still match.
    #[test]
    fn a_held_dev_run_keeps_its_settings_and_a_plain_one_has_none() {
        let d = dev_from_body(&serde_json::json!({ "dev": { "idleSecs": 600, "memMb": 1024, "cpus": 0.5 } })).expect("dev");
        assert_eq!((d.idle_secs, d.mem_mb, d.cpus), (Some(600), 1024, 0.5));
        let off = dev_from_body(&serde_json::json!({ "dev": { "idleSecs": null, "memMb": 1024, "cpus": 1.0 } })).expect("dev");
        assert_eq!(off.idle_secs, None);
        assert!(dev_from_body(&serde_json::json!({ "cmd": "npm start" })).is_none());
    }

    /// The old gateway's test switch never works on a release daemon.
    #[test]
    fn the_new_skin_switch_works_only_in_a_debug_build() {
        assert!(new_skin_allowed(Some("allow"), true));
        assert!(new_skin_allowed(Some(" allow "), true));
        assert!(!new_skin_allowed(Some("allow"), false), "a release daemon ignores it");
        assert!(!new_skin_allowed(Some("1"), true));
        assert!(!new_skin_allowed(None, true));
    }

    /// No new `--skin` sites. An existing one still
    /// re-runs. A `--cmd` service of that name is not a `--skin` site.
    #[test]
    fn skin_refuses_new_sites_and_keeps_existing_ones() {
        crate::test_support::with_temp_home(|| {
            let ws = format!("skin-retired-{}", uuid::Uuid::new_v4().simple());
            let path = format!("/tmp/{ws}");
            seed_ws(&ws, &path, "SkinRetired");
            let r = refuse_new_skin(&ws, "Fresh").expect("a new --skin site is refused");
            assert_eq!(r.status, "410 Gone", "{}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["code"], "skin_retired", "{v}");
            let msg = v["error"].as_str().expect("error");
            assert!(msg.contains("'fresh' wasn't created"), "{msg}");
            assert!(msg.contains(&format!("{} app init --template static", k2_core::brand::CLI_NAME)) && msg.contains("--cmd"), "says what to do instead: {msg}");
            assert!(msg.contains("keep working"), "{msg}");
            assert!(!msg.contains("adopt-skin"), "never offers a command that doesn't exist: {msg}");

            let db = k2_core::db::shared();
            {
                let conn = db.lock();
                k2_core::published_services::insert(&conn, &ws, "oldskin", k2_core::published_services::CMD_SKIN_SENTINEL, &path, 41011, "local", "stopped", "skin", "").expect("skin row");
                k2_core::published_services::insert(&conn, &ws, "plain", "true", &path, 41012, "local", "stopped", "cmd", "").expect("cmd row");
            }
            assert!(refuse_new_skin(&ws, "oldskin").is_none(), "an existing --skin site keeps working");
            assert!(refuse_new_skin(&ws, "plain").is_some(), "a --cmd service isn't a --skin site");
            let conn = db.lock();
            k2_core::published_services::delete(&conn, &ws, "oldskin").expect("cleanup");
            k2_core::published_services::delete(&conn, &ws, "plain").expect("cleanup");
        });
    }

    /// 0.46.1 (lane 1, K5): the gate holds by default; only the owner's
    /// own daemon environment can put back 0.46.0's warn-only answer.
    #[test]
    fn the_publish_run_gate_holds_unless_the_owner_set_warn() {
        let open = CmdRoute::Open;
        let not = CmdRoute::NotReady("no engine".into());
        assert_eq!(gate_mode_by(None), GateMode::OpenPath, "0.46.1's default");
        assert_eq!(gate_mode_by(Some("")), GateMode::OpenPath);
        assert_eq!(gate_mode_by(Some(" warn ")), GateMode::Warn);
        assert_eq!(gate_mode_by(Some("enforce")), GateMode::Always);
        assert!(gate_holds(GateMode::OpenPath, &open, false), "held where the run would be an open-path App");
        assert!(!gate_holds(GateMode::OpenPath, &not, false), "not held where the box has no open path (macOS, unprepared)");
        assert!(!gate_holds(GateMode::OpenPath, &CmdRoute::Legacy, false));
        assert!(gate_holds(GateMode::OpenPath, &CmdRoute::Legacy, true), "a legacy re-run without switch 1 is held anywhere");
        assert!(!gate_holds(GateMode::Warn, &open, false));
        assert!(!gate_holds(GateMode::Warn, &CmdRoute::Legacy, true), "the owner's warn mode never holds");
        assert!(gate_holds(GateMode::Always, &not, false));
        assert_eq!(PUBLISH_RUN_GATE_FROM, "0.46.1");
        let n = crossover_notice("shop", "from K2 0.46.1 a new --cmd service from an agent is an open-path App: …");
        assert_eq!((n["mode"].as_str(), n["held"].as_bool(), n["wouldHold"].as_bool()), (Some("warn"), Some(false), Some(true)));
        assert!(n["message"].as_str().unwrap().starts_with("shop ran unwalled, without the open-path gate"), "{n}");
    }

    /// N1 (prd-agent-app-permissions-v1): an agent's
    /// new `--cmd` service waits for the person at every switch level (no
    /// standing approval); a re-run of an existing legacy service is free
    /// under switch 1 and gated without it.
    #[test]
    fn a_new_agent_cmd_service_always_waits_and_legacy_reruns_need_switch_1() {
        use crate::apps::access::Level;
        for level in [Level::Off, Level::Build, Level::Full] {
            let g = gate_for(false, level).unwrap_or_else(|| panic!("{level:?}: a new service must be gated"));
            assert!(!g.switch_off, "{level:?}");
            assert!(g.why.contains("in-person approval"), "{}", g.why);
            assert!(!g.why.contains("publish open Apps"), "the retired switch is never offered: {}", g.why);
        }
        assert_eq!(gate_for(true, Level::Build), None, "a legacy re-run is free under switch 1");
        assert_eq!(gate_for(true, Level::Full), None);
        let g = gate_for(true, Level::Off).expect("gated without switch 1");
        assert!(g.switch_off && g.why.contains("Build and run Apps"), "{g:?}");
    }

    /// K5: where a `--cmd` run goes. An existing `--cmd` service stays as
    /// it is in 0.46.1 (a client's Jobs keeps working untouched); a new label
    /// goes on the open path only where the box has it.
    #[test]
    fn cmd_runs_route_to_the_open_path_only_for_new_labels_on_a_ready_box() {
        let ready = || Ok(());
        let not = || Err("the App runtime is off on this box".to_string());
        assert_eq!(route_for(Some(true), false, ready()), CmdRoute::Legacy, "an existing --cmd service: untouched");
        assert_eq!(route_for(Some(true), false, not()), CmdRoute::Legacy);
        assert_eq!(route_for(None, false, ready()), CmdRoute::Open, "a new label on a ready box");
        assert_eq!(route_for(None, false, not()), CmdRoute::NotReady("the App runtime is off on this box".into()));
        assert_eq!(route_for(Some(false), true, ready()), CmdRoute::Open, "a re-run of an open-path folder App redeploys it");
        assert!(matches!(route_for(Some(false), true, not()), CmdRoute::NotReady(_)));
        assert_eq!(route_for(Some(false), false, ready()), CmdRoute::Legacy, "another kind of App: publish refuses it as before");
    }

    #[test]
    fn get_chain_405s_mutating_publish_routes() {
        let p = HashMap::new();
        for path in [
            "/cli/publish/run",
            "/cli/publish/start",
            "/cli/publish/stop",
            "/cli/publish/rm",
            "/cli/publish/subdomain/claim",
            "/cli/publish/subdomain/unclaim",
            "/cli/publish/frame",
            "/cli/publish/expose",
        ] {
            let resp = dispatch(path, &p).expect("GET twin must exist");
            assert_eq!(resp.status, "405 Method Not Allowed", "path={path}");
        }
    }

    /// FA3: an agent passport (stamped params) never changes who may
    /// frame an App, even its own workspace's. Checked before any lookup.
    #[test]
    fn frame_refuses_agent_passports_with_owner_only() {
        let mut p = HashMap::new();
        p.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
        p.insert("name".to_string(), "agents".to_string());
        p.insert("project".to_string(), "/tmp/k2-frame-no-such-ws".to_string());
        p.insert("allow".to_string(), "https://partner.example".to_string());
        let r = dispatch_post("/cli/publish/frame", &p);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], "owner_only", "{}", r.body);
        assert!(v["error"]["hint"].as_str().expect("hint").contains("owner"), "{}", r.body);
    }

    /// 0.46.18: an agent passport never marks a service public, even its
    /// own; checked before any lookup. A value other than public|server is
    /// a usage error.
    #[test]
    fn expose_refuses_agent_passports_and_bad_values() {
        let mut p = HashMap::new();
        p.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
        p.insert("name".to_string(), "shop".to_string());
        p.insert("project".to_string(), "/tmp/k2-expose-no-such-ws".to_string());
        p.insert("expose".to_string(), "public".to_string());
        let r = dispatch_post("/cli/publish/expose", &p);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], "owner_only", "{}", r.body);
        assert!(v["error"]["hint"].as_str().expect("hint").contains("front door"), "{}", r.body);

        p.remove(crate::caller_workspace::PRINCIPAL_BOUND_KEY);
        p.insert("expose".to_string(), "everyone".to_string());
        let r = dispatch_post("/cli/publish/expose", &p);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], "usage", "{}", r.body);
        assert_eq!(
            crate::routes::route_policy::lookup("/cli/publish/expose").and_then(|x| x.post).map(|f| f.as_wire()),
            Some("owner"),
            "the owner's, like frame"
        );
    }

    #[test]
    fn get_list_requires_project() {
        let resp = dispatch("/cli/publish/list", &HashMap::new()).unwrap();
        assert_eq!(resp.status, "400 Bad Request");
    }

    /// 0.45.4: the list route says which services still inherit the
    /// daemon's environment (`envMode: legacy`, ends in 0.46.0) and which
    /// run clean, so `k2 publish ps` can warn agents.
    #[test]
    fn list_reports_env_mode_and_the_046_end_for_legacy_services() {
        crate::test_support::with_temp_home(|| {
            let ws = format!("envmode-ws-{}", uuid::Uuid::new_v4().simple());
            let path = format!("/tmp/{ws}");
            seed_ws(&ws, &path, "EnvMode");
            let (old, new) = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let old = k2_core::published_services::insert(&conn, &ws, "oldshop", "true", &path, 41001, "local", "stopped", "cmd", "")
                    .expect("insert legacy");
                let new = k2_core::published_services::insert(&conn, &ws, "newshop", "true", &path, 41002, "local", "stopped", "cmd", "")
                    .expect("insert clean");
                (old.id, new.id)
            };
            crate::vault::publish_env::set(&old, Some("legacy"), None).expect("legacy");
            crate::vault::publish_env::set(&new, Some("clean"), None).expect("clean");

            let mut p = HashMap::new();
            p.insert("project".to_string(), path.clone());
            let resp = dispatch("/cli/publish/list", &p).expect("list route");
            assert_eq!(resp.status, "200 OK", "{}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
            let rows = v["services"].as_array().expect("services[]");
            let row = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap_or_else(|| panic!("{n} missing: {v}")).clone();
            let o = row("oldshop");
            assert_eq!(o["envMode"], "legacy", "{o}");
            assert!(o["envRemovedIn"].is_null(), "no end is set: {o}");
            assert!(o["envDeprecation"].as_str().expect("notice").contains(&format!("{} publish env oldshop clean", k2_core::brand::CLI_NAME)), "{o}");
            let n = row("newshop");
            assert_eq!(n["envMode"], "clean", "{n}");
            assert!(n["envRemovedIn"].is_null(), "{n}");
            assert!(n["envDeprecation"].is_null(), "{n}");

            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::delete(&conn, &ws, "oldshop").expect("cleanup");
            k2_core::published_services::delete(&conn, &ws, "newshop").expect("cleanup");
        });
    }

    #[test]
    fn unknown_publish_path_is_404() {
        let resp = dispatch("/cli/publish/nope", &HashMap::new()).unwrap();
        assert_eq!(resp.status, "404 Not Found");
    }

    /// The subdomain-cache lock, taken AFTER a temp `$HOME` (env lock
    /// first, the module lock second; see `k2_core::test_env::serial`).
    /// The leftovers route reads `tunnel_status()`, which resolves the
    /// private runtime dir; the `TempHome` points `K2_RUNTIME_DIR` under
    /// itself so the test never resolves the REAL `/run/user/<uid>/k2`
    /// (refused by `k2_core::runtime_dir` when this process looks like a
    /// test, which depends on what sibling tests are doing).
    fn cache_lock() -> (std::sync::MutexGuard<'static, ()>, crate::test_support::TempHome) {
        static M: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let home = crate::test_support::TempHome::new();
        (M.lock().unwrap_or_else(|e| e.into_inner()), home)
    }

    fn seed_ws(id: &str, path: &str, name: &str) {
        let _ = k2_core::db::init_for_tests();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, path, name],
        )
        .expect("seed workspace");
    }

    /// `k2 app validate --dir`: parse errors fail it with file:line and a
    /// suggestion; leak lints are warnings; `..` and absolute dirs are refused.
    #[test]
    fn validate_checks_a_workspace_folder_and_refuses_escapes() {
        let pid = std::process::id();
        let ws = std::env::temp_dir().join(format!("k2-validate-ws-{pid}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ws.join("app/src")).expect("mkdir");
        std::fs::write(ws.join("app/server.js"), "const seen = new Map()\nserver.on('request', (req) => { seen.set(req.url, 1) })\n")
            .expect("write server.js");
        std::fs::write(ws.join("app/src/page.ts"), "export const n: number = \n").expect("write page.ts");
        let ws_path = dunce::canonicalize(&ws).expect("canon").display().to_string();
        let id = format!("validate-ws-{pid}");
        seed_ws(&id, &ws_path, "Validate");
        let call = |dir: &str| {
            let mut p = HashMap::new();
            p.insert("project".to_string(), ws_path.clone());
            p.insert("dir".to_string(), dir.to_string());
            dispatch("/cli/publish/validate", &p).expect("GET row")
        };
        let r = call("app");
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["status"], "failed", "{v}");
        assert_eq!(v["files"], 2, "{v}");
        assert_eq!(v["errors"][0]["file"], "src/page.ts", "{v}");
        assert_eq!(v["errors"][0]["line"], 2, "unexpected end of input: {v}");
        assert!(v["errors"][0]["suggestion"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
        assert_eq!(v["warnings"][0]["file"], "server.js", "{v}");
        assert_eq!(v["warnings"][0]["line"], 2, "{v}");
        for bad in ["../", "/etc", "app/../.."] {
            let r = call(bad);
            assert_eq!(r.status, "400 Bad Request", "{bad}: {}", r.body);
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    fn leftovers_json(project: &str) -> serde_json::Value {
        let mut p = HashMap::new();
        p.insert("project".into(), project.into());
        let resp = dispatch("/cli/publish/leftovers", &p).unwrap();
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        serde_json::from_str(&resp.body).expect("leftovers json")
    }

    #[test]
    fn leftovers_get_returns_0074_when_cache_empty_and_is_workspace_scoped() {
        let _g = cache_lock();
        let pid = std::process::id();
        let docs = format!("docs-left-{pid}");
        let sales = format!("sales-left-{pid}");
        let portal = format!("portal-left-{pid}");
        seed_ws(&docs, "/tmp/docs-left", "Documents");
        seed_ws(&sales, "/tmp/sales-left", "Sales");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            SubdomainWorkspace::self_stamp(&conn, &portal, &docs, None).unwrap();
        }
        k2_core::tunnel::subdomains::store(Default::default());

        let docs_body = leftovers_json(&docs);
        let rows = docs_body["leftovers"].as_array().expect("leftovers[]");
        assert!(
            rows.iter()
                .any(|r| r["label"] == portal && r["target"] == ""),
            "Documents leftover must list {portal} with unknown target; body={docs_body}"
        );
        assert!(docs_body["leftovers"][0].get("url").is_some());

        let sales_body = leftovers_json(&sales);
        let sales_rows = sales_body["leftovers"].as_array().expect("leftovers[]");
        assert!(
            !sales_rows.iter().any(|r| r["label"] == portal),
            "Sales must not inherit Documents leftover; body={sales_body}"
        );

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = SubdomainWorkspace::unclaim(&conn, &portal);
        }
    }

    #[test]
    fn leftovers_get_overlays_cache_target_and_url_when_primary_known() {
        let _g = cache_lock();
        let pid = std::process::id();
        let docs = format!("docs-ovl-{pid}");
        let portal = format!("portal-ovl-{pid}");
        let primary = format!("prim-ovl-{pid}");
        seed_ws(&docs, "/tmp/docs-ovl", "Documents");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            SubdomainWorkspace::self_stamp(&conn, &portal, &docs, None).unwrap();
        }
        let mut targets = std::collections::HashMap::new();
        targets.insert(portal.clone(), "localhost:3000".to_string());
        k2_core::tunnel::subdomains::store(k2_core::tunnel::subdomains::SubdomainMap {
            primary: primary.clone(),
            targets,
        });

        let body = leftovers_json(&docs);
        let row = body["leftovers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["label"] == portal)
            .expect("portal row");
        assert_eq!(row["target"], "localhost:3000");
        let url = row["url"].as_str().expect("url when primary known");
        assert!(
            url.contains(&portal),
            "public URL must include the leftover label; url={url} primary={primary}"
        );
        assert!(
            url.starts_with("https://"),
            "public URL must be https; url={url}"
        );

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = SubdomainWorkspace::unclaim(&conn, &portal);
        }
        k2_core::tunnel::subdomains::store(Default::default());
    }

    #[test]
    fn leftovers_get_keeps_last_target_when_cache_empty() {
        let _g = cache_lock();
        let pid = std::process::id();
        let docs = format!("docs-lt-{pid}");
        let portal = format!("portal-lt-{pid}");
        seed_ws(&docs, "/tmp/docs-lt", "Documents");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            SubdomainWorkspace::self_stamp(&conn, &portal, &docs, Some("localhost:3000")).unwrap();
        }
        k2_core::tunnel::subdomains::store(Default::default());
        let body = leftovers_json(&docs);
        let row = body["leftovers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["label"] == portal)
            .expect("portal row");
        assert_eq!(row["target"], "localhost:3000");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = SubdomainWorkspace::unclaim(&conn, &portal);
        }
    }

    #[test]
    fn nested_public_url_matches_renderer_rules() {
        let own = |sub: &str| OwnNames::in_zones(sub, &[k2_core::hosts::ZONE]);
        assert_eq!(
            nested_public_url("staging", &own("rosita"), Some("https://rosita.k2.dev")),
            Some("https://staging.rosita.k2.dev".into())
        );
        // No public URL: built under this build's box zone.
        assert_eq!(
            nested_public_url("staging", &own("rosita"), None),
            Some(format!("https://{}", k2_core::hosts::box_host("staging.rosita")))
        );
        assert_eq!(nested_public_url("staging", &own(""), None), None);
        assert_eq!(
            nested_public_url("", &own("rosita"), Some("https://x.k2.dev")),
            None
        );
        // A K5 box that kept `<label>.k2.dev` (blocker 3): under the zone
        // it is served in, whichever brand built it.
        for z in &k2_core::hosts::ZONES[..2] {
            let kept = OwnNames::in_zones("rosita", &[z]);
            assert_eq!(nested_public_url("staging", &kept, None), Some(format!("https://staging.rosita.{z}")), "{z}");
        }
    }

    fn claim_params(project: &str, label: &str, target: Option<&str>) -> HashMap<String, String> {
        let mut p = HashMap::new();
        p.insert("project".into(), project.into());
        p.insert("label".into(), label.into());
        if let Some(t) = target {
            p.insert("target".into(), t.into());
        }
        p
    }

    #[test]
    fn subdomain_claim_is_self_only_and_persists_target() {
        let pid = std::process::id();
        let docs = format!("docs-claim-{pid}");
        let sales = format!("sales-claim-{pid}");
        let label = format!("claim-{pid}");
        seed_ws(&docs, "/tmp/docs-claim", "Documents");
        seed_ws(&sales, "/tmp/sales-claim", "Sales");

        let resp = dispatch_post(
            "/cli/publish/subdomain/claim",
            &claim_params(&docs, &label, Some("localhost:3000")),
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(body["success"], true);
        assert_eq!(body["projectId"], docs);

        let steal = dispatch_post(
            "/cli/publish/subdomain/claim",
            &claim_params(&sales, &label, Some("localhost:9")),
        );
        assert_eq!(steal.status, "409 Conflict", "body={}", steal.body);
        let sv: serde_json::Value = serde_json::from_str(&steal.body).unwrap();
        assert_eq!(sv["code"], "label_owned_by_other_workspace");
        // N6: the holder's agent by name and address; never its id or path.
        assert_eq!(sv["owner"]["agent"], "Documents", "{}", steal.body);
        assert!(!steal.body.contains("/tmp/docs-claim") && !steal.body.contains(&format!("\"{docs}\"")), "no path or id leak: {}", steal.body);

        // check=1 (CLI preflight) refuses the same way and writes nothing.
        let mut check = claim_params(&sales, &label, None);
        check.insert("check".into(), "1".into());
        let pre = dispatch_post("/cli/publish/subdomain/claim", &check);
        assert_eq!(pre.status, "409 Conflict", "body={}", pre.body);
        let mut own_check = claim_params(&docs, &label, None);
        own_check.insert("check".into(), "1".into());
        let pre = dispatch_post("/cli/publish/subdomain/claim", &own_check);
        assert_eq!(pre.status, "200 OK", "owner re-check; body={}", pre.body);

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let map = SubdomainWorkspace::map(&conn).unwrap();
            assert_eq!(map.get(&label).map(String::as_str), Some(docs.as_str()));
            let rows = SubdomainWorkspace::list_for_project(&conn, &docs).unwrap();
            assert_eq!(
                rows.iter()
                    .find(|(l, _)| l == &label)
                    .map(|(_, t)| t.as_str()),
                Some("localhost:3000")
            );
            let _ = SubdomainWorkspace::unclaim(&conn, &label);
        }
    }

    /// AR6: the owner/admin sees who holds a label and can move it with
    /// an explicit transfer; the move is audited. The same workspace
    /// re-pointing its own label keeps working.
    #[test]
    fn subdomain_claim_owner_transfer_is_explicit_and_audited() {
        let _home = crate::test_support::TempHome::new();
        let pid = std::process::id();
        let docs = format!("docs-xfer-{pid}");
        let sales = format!("sales-xfer-{pid}");
        let label = format!("xfer-{pid}");
        seed_ws(&docs, "/tmp/docs-xfer", "Documents");
        seed_ws(&sales, "/tmp/sales-xfer", "Sales");
        let resp = dispatch_post(
            "/cli/publish/subdomain/claim",
            &claim_params(&docs, &label, Some("localhost:1")),
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let resp = dispatch_post(
            "/cli/publish/subdomain/claim",
            &claim_params(&docs, &label, Some("localhost:2")),
        );
        assert_eq!(resp.status, "200 OK", "self re-point; body={}", resp.body);

        let mgr = || label_owner::Caller::Manager { actor: "owner-token".into() };
        let resp = label_owner::with_caller(mgr(), || {
            dispatch_post("/cli/publish/subdomain/claim", &claim_params(&sales, &label, None))
        });
        assert_eq!(resp.status, "409 Conflict", "no flag, no move; body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["owner"]["projectId"], docs.as_str(), "owner sees the holder");
        assert_eq!(v["owner"]["name"], "Documents");

        let mut xfer = claim_params(&sales, &label, Some("localhost:3"));
        xfer.insert("transfer".into(), "1".into());
        let resp = label_owner::with_caller(mgr(), || {
            dispatch_post("/cli/publish/subdomain/claim", &xfer)
        });
        assert_eq!(resp.status, "200 OK", "owner transfer; body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["transferred"], true);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            assert_eq!(
                SubdomainWorkspace::owner_of(&conn, &label).unwrap().as_deref(),
                Some(sales.as_str())
            );
            let _ = SubdomainWorkspace::unclaim(&conn, &label);
        }
        let events = k2_core::auth_audit::tail(50).expect("audit tail");
        assert!(
            events.iter().any(|e| e["event"] == "label-transfer"
                && e["outcome"].as_str().is_some_and(|o| o.contains(&label)
                    && o.contains(&format!("from={docs}"))
                    && o.contains(&format!("to={sales}")))),
            "transfer must be audited: {events:?}"
        );
    }

    #[test]
    fn subdomain_unclaim_drops_own_sticker_not_foreign() {
        // leftovers_json → tunnel_status() → private runtime dir: keep it
        // under a temp HOME (K2_RUNTIME_DIR), never the real one.
        let _home = crate::test_support::TempHome::new();
        let pid = std::process::id();
        let docs = format!("docs-unclaim-{pid}");
        let sales = format!("sales-unclaim-{pid}");
        let label = format!("unclaim-{pid}");
        seed_ws(&docs, "/tmp/docs-unclaim", "Documents");
        seed_ws(&sales, "/tmp/sales-unclaim", "Sales");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            SubdomainWorkspace::self_stamp(&conn, &label, &docs, Some("localhost:3000")).unwrap();
        }
        let steal = dispatch_post(
            "/cli/publish/subdomain/unclaim",
            &claim_params(&sales, &label, None),
        );
        assert_eq!(steal.status, "403 Forbidden", "body={}", steal.body);
        let ok = dispatch_post(
            "/cli/publish/subdomain/unclaim",
            &claim_params(&docs, &label, None),
        );
        assert_eq!(ok.status, "200 OK", "body={}", ok.body);
        let body: serde_json::Value = serde_json::from_str(&ok.body).unwrap();
        assert_eq!(body["removed"], true);
        let gone = leftovers_json(&docs);
        assert!(
            !gone["leftovers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["label"] == label),
            "successful unclaim must drop the leftover; body={gone}"
        );
    }

    #[test]
    fn leftovers_get_requires_project() {
        let resp = dispatch("/cli/publish/leftovers", &HashMap::new()).unwrap();
        assert_eq!(resp.status, "400 Bad Request");
    }

    /// `--probe-timeout` on the run route: a duration (or ms) is stored on
    /// the row and comes back in the Service JSON; over 15 min, zero and
    /// junk are 400 before any row; the GET twin stays 405 with it.
    #[test]
    fn run_route_round_trips_probe_timeout_and_enforces_the_cap() {
        let home = crate::test_support::TempHome::new();
        let _probe_ms = k2_core::test_env::EnvVar::set("K2_PUBLISH_PROBE_MS", "3000");
        let pid = std::process::id();
        let ws = format!("grace-route-{pid}");
        let dir = home.path().join("ws-grace-route");
        std::fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_string_lossy().to_string();
        seed_ws(&ws, &dir_s, "Grace");
        // Not bind(:0)-then-drop: another test can be handed that port first.
        let port = k2_core::test_env::loopback_test_port();
        let name = format!("graceroute{pid}");
        let params = |extra: &[(&str, &str)]| {
            let mut p = HashMap::new();
            p.insert("project".to_string(), ws.clone());
            p.insert("name".to_string(), name.clone());
            p.insert(
                "cmd".to_string(),
                format!(
                    "{py} -c \"import socket,itertools; s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(('127.0.0.1',{port})); s.listen(8); [s.accept()[0].close() for _ in itertools.count()]\"",
                    py = k2_core::test_env::PYTHON
                ),
            );
            p.insert("port".to_string(), port.to_string());
            p.insert("noTunnel".to_string(), "1".to_string());
            for (k, v) in extra {
                p.insert(k.to_string(), v.to_string());
            }
            p
        };

        for (k, v, want) in [
            ("probeTimeout", "16m", "at most 15m"),
            ("probeTimeout", "0s", "--probe-timeout"),
            ("probeTimeout", "soon", "--probe-timeout"),
            ("probeTimeoutMs", "900001", "at most 15m"),
            ("probeTimeoutMs", "0", "at most 15m"),
        ] {
            let r = dispatch_post_as("/cli/publish/run", &params(&[(k, v)]), crate::caller_who::Who::Owner);
            assert_eq!(r.status, "400 Bad Request", "{k}={v}: {}", r.body);
            assert!(r.body.contains(want), "{k}={v}: {}", r.body);
            let db = k2_core::db::shared();
            let conn = db.lock();
            assert!(
                k2_core::published_services::get_by_project_name(&conn, &ws, &name).unwrap().is_none(),
                "{k}={v} must not write a row"
            );
        }

        let get = dispatch("/cli/publish/run", &params(&[("probeTimeout", "2m")])).expect("GET twin");
        assert_eq!(get.status, "405 Method Not Allowed", "POST-only guard: {}", get.body);

        let r = dispatch_post_as("/cli/publish/run", &params(&[("probeTimeout", "2m")]), crate::caller_who::Who::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["probeTimeoutMs"], 120_000, "{v}");
        assert_eq!(v["probeTimeoutEffectiveMs"], 120_000, "{v}");
        assert_eq!(v["status"], "running", "{v}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let row = k2_core::published_services::get_by_project_name(&conn, &ws, &name).unwrap().expect("row");
            assert_eq!(row.probe_timeout_ms, Some(120_000), "stored on the row");
        }
        let list = dispatch("/cli/publish/list", &{
            let mut p = HashMap::new();
            p.insert("project".to_string(), ws.clone());
            p
        })
        .expect("list");
        let lv: serde_json::Value = serde_json::from_str(&list.body).unwrap();
        let svc = lv["services"]
            .as_array()
            .expect("services")
            .iter()
            .find(|s| s["name"] == name.as_str())
            .expect("listed")
            .clone();
        assert_eq!(svc["probeTimeoutMs"], 120_000, "list JSON carries it: {svc}");
        publish_runtime::stop(&ws, &name).expect("stop");
        std::thread::sleep(std::time::Duration::from_millis(300));

        // probeTimeoutMs wins; then `default` clears it.
        let r = dispatch_post_as("/cli/publish/run", &params(&[("probeTimeoutMs", "90000")]), crate::caller_who::Who::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["probeTimeoutMs"], 90_000, "{v}");
        publish_runtime::stop(&ws, &name).expect("stop");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let r = dispatch_post_as("/cli/publish/run", &params(&[("probeTimeout", "default")]), crate::caller_who::Who::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert!(v["probeTimeoutMs"].is_null(), "{v}");
        assert_eq!(v["probeTimeoutEffectiveMs"], 3000, "{v}");

        let _ = publish_runtime::rm(&ws, &name, true);
    }

    /// Smoke r6: `k2 publish client-ip <label> on` stored any label and
    /// said "on". An unknown label is refused (404, nothing written); a
    /// published service, a stamped nested label and an App are known;
    /// `off` still clears a listed label whose service is gone.
    #[test]
    fn client_ip_refuses_an_unknown_label_and_writes_nothing() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT INTO projects (id, path, name) VALUES ('cipws', '/tmp/cipws', 'cipws')", []).unwrap();
            k2_core::published_services::insert(&conn, "cipws", "cipsvc", "node s.js", "/tmp", 4311, "tunnel", "running", "cmd", "").unwrap();
            SubdomainWorkspace::claim(&conn, "cipstage", "cipws").unwrap();
            conn.execute(
                "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) \
                 VALUES ('cipapp', 'svc-cipapp', 'cipws', 'running', 'test', 1, 1)",
                [],
            )
            .unwrap();
        }
        let set = |label: &str, on: &str| {
            let p: HashMap<String, String> = [("label".to_string(), label.to_string()), ("on".to_string(), on.to_string())].into();
            let r = dispatch_post("/cli/publish/client-ip", &p);
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
            (r.status, v)
        };
        let (st, v) = set("nosuch-zz", "true");
        assert_eq!(st, "404 Not Found", "{v}");
        assert_eq!(v["code"], "label_not_found", "{v}");
        assert!(v["error"].as_str().unwrap().contains("nosuch-zz"), "{v}");
        assert!(k2_core::tunnel::client_ip_labels::load().is_empty(), "nothing stored for an unknown label");
        let (st, v) = set("nosuch-zz", "false");
        assert_eq!(st, "404 Not Found", "off for an unknown, unlisted label: {v}");
        for known in ["cipsvc", "CIPStage", "cipapp"] {
            let (st, v) = set(known, "true");
            assert_eq!(st, "200 OK", "{known}: {v}");
            assert_eq!(v["clientIp"], true, "{v}");
        }
        assert_eq!(
            k2_core::tunnel::client_ip_labels::load().into_iter().collect::<Vec<_>>(),
            vec!["cipapp".to_string(), "cipstage".to_string(), "cipsvc".to_string()]
        );
        // A listed label whose service is gone can still be turned off.
        k2_core::tunnel::client_ip_labels::set("gone-svc", true).unwrap();
        let (st, v) = set("gone-svc", "true");
        assert_eq!(st, "404 Not Found", "not re-confirmed on: {v}");
        let (st, v) = set("gone-svc", "false");
        assert_eq!(st, "200 OK", "{v}");
        assert!(!k2_core::tunnel::client_ip_labels::enabled("gone-svc"));
        let (st, _) = set("bad label", "true");
        assert_eq!(st, "400 Bad Request");
    }
}
