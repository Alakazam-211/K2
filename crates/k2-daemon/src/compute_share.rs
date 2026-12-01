//! Share a compute node by assigning it (prd-compute-share-by-assign-v1,
//! 0.46.20; vs-live V1–V5). Store and card words: `k2_core::compute::
//! share_assign`; the node's checks: `k2_node_proto::assign`.
//!
//! **Owner side** (this server owns the node):
//! - `nodes/share` files an offer: the partner must be a paired, trusted
//!   peer; its compute key comes from `hello/1` (read only on its side);
//!   the offer is held as a node-admin request of kind `share`, which only
//!   the owner approves, in person (`compute_admin::approve` →
//!   [`approve_share`]). The approval signs the offer statement with the
//!   node-admin approval key (domain `k2-node-assign-v1`) and sends
//!   `offer/1`.
//! - On `accept/1` (only from the peer the offer went to, naming the same
//!   compute key `hello/1` gave), the ticker waits for the node, asks the
//!   partner for a fresh code (`code/1`) and sends `servers.assign`
//!   (controller-signed; the statement is the approval), then watches the
//!   node's servers list until the line is active.
//! - Changes (limits, pause, resume, revoke, expiry) go to the partner as
//!   `change/1` notices; a `leave/1` revokes the line.
//!
//! **Partner side** (this server is offered a node): `offer/1` lands in
//! the inbox (offers switch on, at most 5 open per peer, fields only);
//! a person (or an agent with "Allow managing compute nodes", for its own
//! workspace) accepts or declines; `code/1` mints a one-time enrol code for
//! an accepted offer only; the node that enrols with it is confirmed only
//! when its key is the offered one (no SAS).
//!
//! **Nothing another server sends puts a card in front of a node's owner**
//! (§7.1): the owner side takes only `accept`, `decline`, `code` and
//! `leave`, and only for an offer it sent to that same peer (else `404
//! no_open_offer`); such a message never creates a card, an inbox note, a
//! notification or an offer row there. The one message that does reach
//! people is an offer to a partner, and only when that server turned
//! offers on: capped open and per day, its card built from fields. At most 10 messages a
//! minute per peer. Secrets never cross: no message carries a vault
//! secret, token or key; the enrol code is single-use and bound to the
//! partner's key.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::compute::proto::admin::ApprovalKey;
use k2_core::compute::proto::assign::{self as pa, AssignArgs, AssignServer, AssignStatement};
use k2_core::compute::proto::share::{self as pshare, ShareLimits, ShareOverrides, Trust};
use k2_core::compute::proto::{crypto, pairing};
use k2_core::compute::share_assign::{self as sa, codes as scodes, InboxRow, NodeFacts, OfferRow};
use k2_core::compute::{self as compute, admin, store};
use k2_core::federation::{self, ingress, PeerStore, PeerTrust};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::compute_manage::Manager;
use crate::compute_routes::{json_body, n, no, node_or_404, s, Who, R};
use k2_core::brand::CLI_NAME;

pub const SHARE: &str = "/cli/compute/nodes/share";
pub const SHARES: &str = "/cli/compute/nodes/shares";
pub const SHARE_WITHDRAW: &str = "/cli/compute/nodes/share/withdraw";
pub const SERVERS_MAX: &str = "/cli/compute/nodes/servers/max";
pub const SHARED: &str = "/cli/compute/shared";
pub const SHARED_ACCEPT: &str = "/cli/compute/shared/accept";
pub const SHARED_DECLINE: &str = "/cli/compute/shared/decline";
pub const SHARED_LEAVE: &str = "/cli/compute/shared/leave";
pub const SHARE_SETTINGS: &str = "/cli/compute/share/settings";
pub const SHARE_SETTINGS_SET: &str = "/cli/compute/share/settings/set";

pub const ROUTES: &[&str] = &[SHARE, SHARES, SHARE_WITHDRAW, SERVERS_MAX, SHARED, SHARED_ACCEPT, SHARED_DECLINE, SHARED_LEAVE, SHARE_SETTINGS, SHARE_SETTINGS_SET];
pub const POST_ROUTES: &[&str] = &[SHARE, SHARE_WITHDRAW, SERVERS_MAX, SHARED_ACCEPT, SHARED_DECLINE, SHARED_LEAVE, SHARE_SETTINGS_SET];
/// Passport-reachable (also in `session_token::is_agent_verb`); the
/// handlers decide (the operate or manage switch).
pub const AGENT_VERBS: &[&str] = &[SHARE, SHARES, SHARE_WITHDRAW, SHARED, SHARED_ACCEPT, SHARED_DECLINE, SHARED_LEAVE];

/// The federation leg (envelope-authenticated, Public in the route table).
pub const FEDERATION_ROUTE: &str = "/cli/federation/compute-share";
pub const MAX_FED_BODY: usize = 64 * 1024;

pub const KIND_HELLO: &str = "compute-share-hello/1";
pub const KIND_OFFER: &str = "compute-share-offer/1";
pub const KIND_ACCEPT: &str = "compute-share-accept/1";
pub const KIND_DECLINE: &str = "compute-share-decline/1";
pub const KIND_CODE: &str = "compute-share-code/1";
pub const KIND_WITHDRAW: &str = "compute-share-withdraw/1";
pub const KIND_CHANGE: &str = "compute-share-change/1";
pub const KIND_LEAVE: &str = "compute-share-leave/1";

/// Messages one peer may send a minute.
pub const PEER_PER_MINUTE: usize = 10;

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub(crate) fn handle(p: &str, who: &Who, body: &[u8], params: &HashMap<String, String>, mgr: Option<&Manager>) -> R<Value> {
    match p {
        SHARE => share_file(who, body, mgr),
        SHARES => shares_list(who, params, mgr),
        SHARE_WITHDRAW => share_withdraw(who, body, mgr),
        SERVERS_MAX => servers_max(who, body, mgr),
        SHARED => shared_list(who, mgr),
        SHARED_ACCEPT => shared_accept(who, body, mgr),
        SHARED_DECLINE => shared_decline(who, body, mgr),
        SHARED_LEAVE => shared_leave(who, body, mgr),
        SHARE_SETTINGS => settings_show(who),
        SHARE_SETTINGS_SET => settings_set(who, body),
        _ => Err(no("not_found", 404, "no such compute share route")),
    }
}

fn now() -> i64 {
    compute::now()
}

fn db_err(e: impl std::fmt::Display) -> crate::compute_routes::Refusal {
    no("internal", 500, e.to_string())
}

fn by_assign_on() -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    sa::by_assign_on(&conn)
}

fn share_off() -> crate::compute_routes::Refusal {
    no(
        scodes::SHARE_OFF,
        409,
        concat!("sharing machines by offering them is off on this server: Settings → Cores → Compute → \"Share machines by offering them (Beta)\", or ", k2_core::cli_name!(), " compute share settings --by-assign on"),
    )
}

fn audit(by: &str, kind: &str, node: Option<&str>, detail: Value) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::record_event(&conn, by, kind, node, None, None, detail);
}

/// A note to this server's people: the "alerts go to" workspace (as other
/// sharing notes) and a settings refresh. Text built from fields only.
fn tell_people(key: &str, text: &str) {
    let to = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::record_event(&conn, "controller", "share_assign_note", None, None, None, json!({"key": key, "text": text}));
        admin::setting(&conn, admin::ALERTS_TO)
    };
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "share_assign", "text": text}));
    if let Some(ws) = to {
        crate::compute_admin::deliver_note(Some(&ws), None, "compute node sharing", &format!("[compute] {text}"));
    }
}

/// Workspaces whose agent has "Allow managing compute nodes".
fn manager_workspaces() -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Ok(mut st) = conn.prepare("SELECT id FROM projects WHERE agents_can_manage_compute = 1") else { return Vec::new() };
    st.query_map([], |r| r.get::<_, String>(0)).map(|it| it.filter_map(Result::ok).collect()).unwrap_or_default()
}

// ── who ──────────────────────────────────────────────────────────────

/// Owner side: the owner, an Admin, or an agent with the operate switch or
/// "Allow managing compute nodes" (files are held; only the owner approves).
fn owner_side_operator(who: &Who, mgr: Option<&Manager>) -> R<(String, Option<String>)> {
    if let Some(m) = mgr {
        return Ok((m.label.clone(), Some(m.project_id.clone())));
    }
    crate::compute_admin::operator_check(who)?;
    Ok((who.label(), who.passport().map(|(ws, _)| ws.to_string())))
}

/// Partner side: the owner, an Admin login, or an agent with "Allow
/// managing compute nodes" (`Some(workspace)` for the agent).
fn partner_decider(who: &Who, mgr: Option<&Manager>) -> R<(String, Option<String>)> {
    if let Some(m) = mgr {
        return Ok((m.label.clone(), Some(m.project_id.clone())));
    }
    crate::compute_routes::need_credential(who)?;
    if who.passport().is_some() {
        return Err(no(
            "manage_off",
            403,
            "only this server's owner, an Admin, or an agent with \"Allow managing compute nodes\" decides on shared machines",
        ));
    }
    if !who.is_admin() {
        return Err(crate::compute_routes::owner_only());
    }
    Ok((who.label(), None))
}

// ── federation send ──────────────────────────────────────────────────

/// Seal `payload` as `kind` to a pinned, trusted peer (by its federation
/// fingerprint or host) and post it to its compute-share route.
pub(crate) fn fed_send(peer: &str, kind: &str, payload: Value) -> R<Value> {
    #[cfg(test)]
    if let Some(r) = test_seams::fed_send(peer, kind, &payload) {
        return r;
    }
    let peer = crate::compute_trust::trusted_peer(peer)?;
    let base = crate::federation_routes::gated_peer_base_url(&peer).map_err(|e| no("not_connected", 403, e))?;
    let me = federation::local_fingerprint().unwrap_or_default();
    let signal = k2_core::awareness::AgentSignal {
        delivery: k2_core::awareness::Delivery::Inbox,
        ..k2_core::awareness::AgentSignal::new(
            k2_core::awareness::AgentAddress::Agent { workspace: k2_core::awareness::WorkspaceId(format!("peer:{me}")), name: "compute".into() },
            k2_core::awareness::AgentAddress::Agent { workspace: k2_core::awareness::WorkspaceId(format!("peer:{}", peer.fingerprint)), name: "compute".into() },
            k2_core::awareness::SignalKind::Custom { kind: kind.to_string(), payload },
        )
    };
    let key = federation::identity::load_or_create().map_err(|e| no("federation_key", 500, e))?;
    let bytes = federation::seal(&signal, &key, &peer.subdomain, 8).map_err(|e| no("seal", 500, e.to_string()))?;
    let url = format!("{base}{FEDERATION_ROUTE}");
    let (status, text) = crate::compute_trust::post_seat(&url, bytes, &peer.label)?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status == 200 {
        return Ok(v);
    }
    let code = v.pointer("/error/code").and_then(Value::as_str).unwrap_or("");
    let hint = v.pointer("/error/hint").and_then(Value::as_str).unwrap_or("").to_string();
    match peer_answer(status, code, &text) {
        PeerAnswer::Refused => {}
        PeerAnswer::Unreachable => {
            // The server didn't answer (it is down, or its tunnel is): the
            // offer waits and is sent again (drill finding F-2).
            return Err(no("peer_unreachable", 502, format!("{} didn't answer ({status}); it is tried again", peer.label)));
        }
        PeerAnswer::TooOld => {
        let host = crate::compute_trust::verified_host(&peer);
        return Err(no(
            scodes::PEER_TOO_OLD,
            502,
            format!("{host} runs an older {}. It needs 0.46.20 to accept shared machines. Until then, use the join-code way ({CLI_NAME} study compute-shared)", k2_core::brand::PRODUCT_NAME),
        ));
        }
    }
    Err(no("peer_refused", 502, format!("{} answered {status} {code}: {hint}", peer.label)))
}

/// What a peer's non-200 answer means. `TooOld`: the peer's own daemon
/// said it has no such route (an older server). `Unreachable`: anything
/// that isn't the peer's daemon answering (a relay or tunnel 404 while the
/// server is down, any 5xx): the message is sent again later. `Refused`:
/// the peer's daemon refused it (final).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PeerAnswer {
    TooOld,
    Unreachable,
    Refused,
}

pub(crate) fn peer_answer(status: u16, code: &str, body: &str) -> PeerAnswer {
    if status >= 500 {
        return PeerAnswer::Unreachable;
    }
    if status == 404 && code != scodes::NO_OPEN_OFFER {
        // The daemon's own answer for a route it doesn't have.
        let daemon_no_route = code == "not_found" || body.contains("route not found");
        return if daemon_no_route { PeerAnswer::TooOld } else { PeerAnswer::Unreachable };
    }
    PeerAnswer::Refused
}

fn my_compute_fp() -> R<String> {
    #[cfg(test)]
    if let Some(fp) = test_seams::my_fp() {
        return Ok(fp);
    }
    Ok(crate::compute_admin::trust_controller_key()?.fingerprint())
}

// ── owner side: file an offer ────────────────────────────────────────

/// What the node is, for the partner's card (checked fields only).
fn node_facts(node: &store::NodeRow) -> NodeFacts {
    let offer = node.last_offer.as_ref();
    let host = offer.and_then(|o| o.host.as_ref());
    let os = match node.os.as_deref().or_else(|| node.labels.get("os").map(String::as_str)) {
        Some("macos") | Some("darwin") => "macos",
        _ => "linux",
    };
    let arch = match node.arch.as_deref().or_else(|| node.labels.get("arch").map(String::as_str)).unwrap_or("x86_64") {
        "aarch64" => "aarch64",
        "arm64" => "arm64",
        _ => "x86_64",
    };
    let distro = host.map(|h| h.distro.clone()).filter(|d| sa::DISTROS.iter().any(|(id, _)| id == d));
    let version = host.map(|h| h.distro_version.clone()).filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    let cpus = offer.map(|o| o.caps.cpu_millis.div_ceil(1000)).unwrap_or(1).clamp(1, 4096) as u32;
    let mem_gb = offer.map(|o| o.caps.mem_bytes >> 30).unwrap_or(1).clamp(1, 65536) as u32;
    NodeFacts {
        name: node.name.clone(),
        fp: node.fingerprint.clone(),
        os: os.into(),
        arch: arch.into(),
        distro,
        distro_version: version,
        cpus,
        mem_gb,
        gpu: host.is_some_and(|h| h.gpu.is_some()),
    }
}

/// Every reason a node can't be shared this way now (§5.4's greyed-out
/// reasons), or Ok.
pub(crate) fn node_shareable(node: &store::NodeRow, trust: Trust) -> R<()> {
    crate::compute_admin::servers_ready_pub(node)?;
    let f = crate::compute_admin::node_features(&node.id);
    let has = |x: &str| f.iter().any(|y| y == x);
    if !has(k2_core::compute::proto::frames::FEATURE_JOB_WALL) {
        return Err(no(pshare::codes::TENANT_NEEDS_JOB_WALL, 409, format!("{} has no job wall: turn it on first ({CLI_NAME} compute node wall {})", node.name, node.name)));
    }
    let level = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        admin::admin_cols(&conn, &node.id).remote_admin
    };
    if !matches!(level.as_deref(), Some("policy") | Some("full")) {
        return Err(no(
            admin::codes::REMOTE_ADMIN_OFF,
            409,
            format!("Sharing needs this machine to allow {} to manage it (remote admin 'policy' or 'full'). Change it at the machine.", k2_core::brand::PRODUCT_NAME),
        ));
    }
    if !has(pa::FEATURE_SERVERS_ASSIGN) {
        return Err(no(pshare::codes::NODE_TOO_OLD, 409, format!("Update this machine's {} node first: {CLI_NAME} compute node update {}", k2_core::brand::PRODUCT_NAME, node.name)));
    }
    // The wall between servers: the node's own feature, never the OS name
    // (§10). A Mac doesn't offer it until its per-server users exist.
    if trust == Trust::Team && !has(pshare::FEATURE_TENANT_WALL) {
        let mac = matches!(node.os.as_deref(), Some("macos") | Some("darwin"));
        return Err(no(
            pshare::codes::TEAM_NEEDS_TENANT_WALL,
            409,
            if mac { "This Mac can only be shared with your own servers for now (--own)." } else { "This machine's per-server wall isn't on." },
        ));
    }
    Ok(())
}

/// `POST /cli/compute/nodes/share {node, with, own?, forSecs?, set{…}?,
/// priority?, offerDays?, reason?}`: file an offer, held for the owner's
/// in-person approval (Touch ID or the vault password).
fn share_file(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    let (by, ws) = owner_side_operator(who, mgr)?;
    if !by_assign_on() {
        return Err(share_off());
    }
    let v = json_body(body)?;
    let node = node_or_404(s(&v, "node"))?;
    let host_in = s(&v, "with").map(|h| h.trim().trim_end_matches('/').trim_start_matches("https://").to_ascii_lowercase()).unwrap_or_default();
    if host_in.is_empty() {
        return Err(no(admin::codes::BAD_ARGS, 400, "--with is the paired server to share with (its host)"));
    }
    let trust = if v.get("own").and_then(Value::as_bool) == Some(true) { Trust::Own } else { Trust::Team };
    node_shareable(&node, trust)?;
    let peer = crate::compute_trust::trusted_peer(&host_in).map_err(|e| {
        if e.code == "not_paired" || e.code == "not_connected" || e.code == "federation_off" {
            no(
                scodes::NOT_PAIRED,
                409,
                format!("{host_in} isn't connected to this server yet. Pair first in Settings → Network → Connected Servers, or {CLI_NAME} fed pair-start"),
            )
        } else {
            e
        }
    })?;
    let host = crate::compute_trust::verified_host(&peer);
    if !pa::valid_host(&host) {
        return Err(no(admin::codes::BAD_ARGS, 400, format!("{host} isn't a plain host name")));
    }
    // hello/1: the partner's compute key (no card, no state there).
    let hello = fed_send(&peer.fingerprint, KIND_HELLO, json!({}))?;
    let partner_fp = s(&hello, "controllerFp").unwrap_or("").to_string();
    if !pshare::valid_fp(&partner_fp) {
        return Err(no("peer_answer", 502, format!("{host} didn't answer with its compute key")));
    }
    if partner_fp == my_compute_fp()? {
        return Err(no(admin::codes::BAD_ARGS, 400, "that's this server"));
    }
    let macos = matches!(node.os.as_deref(), Some("macos") | Some("darwin"));
    let set: ShareOverrides = match v.get("set") {
        None | Some(Value::Null) => ShareOverrides::default(),
        Some(x) => serde_json::from_value(x.clone()).map_err(|e| no(admin::codes::BAD_ARGS, 400, format!("limits: {e}")))?,
    };
    set.check_ranges().map_err(|e| no(admin::codes::BAD_ARGS, 400, e))?;
    let limits = set.apply(&ShareLimits::new_server(trust, macos));
    limits.validate().map_err(|e| no(admin::codes::BAD_ARGS, 400, e))?;
    // The owner's Priority stays the owner's (§7.6): the partner's counts
    // only when the owner says so here, on the signed offer.
    let priority = v.get("priority").and_then(Value::as_bool).unwrap_or(false);
    let for_secs = match n(&v, "forSecs") {
        Some(x) if x != 0 && !(3600..=pa::MAX_FOR_SECS).contains(&x) => return Err(no(admin::codes::BAD_ARGS, 400, "--for is 1 h to 366 days, or none")),
        Some(x) => x,
        None if trust == Trust::Team => 7 * 86_400,
        None => 0,
    };
    let offer_secs = n(&v, "offerDays").map(|d| d * 86_400).unwrap_or(pa::DEFAULT_VALID_SECS);
    if !(86_400..=pa::MAX_VALID_SECS).contains(&offer_secs) {
        return Err(no(admin::codes::BAD_ARGS, 400, "an offer stays open 1 to 30 days"));
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if sa::open_offers_to(&conn, &peer.fingerprint).iter().any(|o| o.node_id == node.id) {
            return Err(no(pshare::codes::SERVER_EXISTS, 409, format!("{} is already offered to {host}: withdraw that offer first ({CLI_NAME} compute node shares {})", node.name, node.name)));
        }
    }
    let id = crypto::random_id().map_err(db_err)?;
    let t = now();
    let (title, card) = sa::approval_card(&node.name, &host, trust, macos, &limits, for_secs, priority, t);
    let body_v = json!({
        "offer": id, "node": node.name, "nodeFp": node.fingerprint, "host": host, "peerFp": peer.fingerprint,
        "partnerControllerFp": partner_fp, "trust": trust.as_str(), "limits": limits, "forSecs": for_secs,
        "priority": priority, "offerSecs": offer_secs,
    });
    let summary = format!("{title} {}", card.replace('\n', " "));
    let out = crate::compute_admin::file_share_request(who, mgr, &node, &body_v, &summary, s(&v, "reason"))?;
    let request_id = out["request"]["id"].as_str().unwrap_or("").to_string();
    let offer = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::insert_offer(
            &conn,
            &sa::NewOffer {
                id: &id,
                node_id: &node.id,
                peer_fp: &peer.fingerprint,
                peer_host: &host,
                trust,
                limits: &limits,
                for_secs,
                priority,
                partner_controller_fp: &partner_fp,
                request_id: &request_id,
                created_by: &by,
                now: t,
                expires_at: t + admin::REQUEST_TTL_SECS + offer_secs,
            },
        )
        .map_err(db_err)?
    };
    audit(&by, "share_offer_filed", Some(&node.id), json!({"offer": id, "host": host, "trust": trust.as_str(), "request": request_id, "workspace": ws}));
    Ok(json!({"held": true, "offer": offer_json(&offer, Some(&node.name)), "request": out["request"], "card": {"title": title, "body": card}, "hint": out["hint"]}))
}

fn offer_json(o: &OfferRow, node_name: Option<&str>) -> Value {
    let mut v = serde_json::to_value(o).unwrap_or_default();
    v["node"] = node_name.map(str::to_string).or_else(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, &o.node_id).map(|n| n.name)
    })
    .into();
    v["stateText"] = state_text(o).into();
    v
}

/// The Servers list's words for an offer (§5.2, §5.4).
fn state_text(o: &OfferRow) -> String {
    match o.state.as_str() {
        "waiting_approval" => "waiting for your approval".into(),
        "signed" => format!("waiting for {} to come online", o.peer_host),
        "sent" => format!("waiting to accept · offered {}", sa::day(o.created_at)),
        "accepted" if o.tries > 0 => format!("waiting for {} to come online", o.peer_host),
        "accepted" => "accepted".into(),
        "connecting" => "connecting".into(),
        "active" => "active".into(),
        "failed" => format!("failed: {}", o.last_error.as_deref().unwrap_or("the node refused")),
        other => other.into(),
    }
}

fn shares_list(who: &Who, params: &HashMap<String, String>, mgr: Option<&Manager>) -> R<Value> {
    owner_side_operator(who, mgr)?;
    let node = match params.get("node").map(String::as_str).filter(|x| !x.is_empty()) {
        Some(t) => Some(node_or_404(Some(t))?),
        None => None,
    };
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offers(&conn, node.as_ref().map(|n| n.id.as_str()))
    };
    Ok(json!({"offers": rows.iter().map(|o| offer_json(o, None)).collect::<Vec<_>>(), "byAssign": by_assign_on()}))
}

/// `POST /cli/compute/nodes/share/withdraw {offer}`: until the node has the server (accepted included).
fn share_withdraw(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    let (by, _) = owner_side_operator(who, mgr)?;
    let v = json_body(body)?;
    let id = s(&v, "offer").ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "name the offer"))?.to_string();
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offer(&conn, &id)
    }
    .ok_or_else(|| no(scodes::OFFER_NOT_FOUND, 404, format!("no offer {id}")))?;
    // S1: an accepted offer can still be stopped before it lands (the assign
    // checks the state again just before it is sent).
    if !matches!(o.state.as_str(), "waiting_approval" | "signed" | "sent" | "accepted") {
        return Err(no(admin::codes::NOT_PENDING, 409, format!("the offer is {} (withdraw works until the node has the server; then revoke it)", o.state)));
    }
    let sent = matches!(o.state.as_str(), "signed" | "sent" | "accepted");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_state(&conn, &id, "withdrawn", now()).map_err(db_err)?;
        if let Some(r) = o.request_id.as_deref() {
            let _ = admin::decide(&conn, r, "withdrawn", &by, None, None, now());
        }
    }
    if sent {
        // Best effort: an offer the partner never hears about expires there.
        let _ = fed_send(&o.peer_fp, KIND_WITHDRAW, json!({"offerId": id}));
    }
    audit(&by, "share_offer_withdrawn", Some(&o.node_id), json!({"offer": id}));
    Ok(json!({"ok": true, "offer": id, "state": "withdrawn"}))
}

/// `POST /cli/compute/nodes/servers/max {node, max: N|null}`: lowering the
/// cap goes at once; raising or clearing it is held for the owner.
fn servers_max(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    owner_side_operator(who, mgr)?;
    let v = json_body(body)?;
    let node = node_or_404(s(&v, "node"))?;
    crate::compute_admin::servers_ready_pub(&node)?;
    if !crate::compute_admin::node_features(&node.id).iter().any(|f| f == pa::FEATURE_SERVERS_ASSIGN) {
        return Err(no(pshare::codes::NODE_TOO_OLD, 409, format!("Update this machine's {} node first: {CLI_NAME} compute node update {}", k2_core::brand::PRODUCT_NAME, node.name)));
    }
    let max = match v.get("max") {
        None | Some(Value::Null) => None,
        Some(x) => Some(x.as_u64().filter(|m| (1..=pshare::MAX_SLOTS as u64).contains(m)).ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "max is 1-8, or none"))? as u8),
    };
    let args = json!({"max": max});
    // The cap the node last listed (none known = no cap: a raise from an
    // unknown cap is held, which the node checks again).
    let cur = crate::compute_admin::cached_cap(&node.id);
    if !pa::max_widens(cur, max.filter(|m| *m < pshare::MAX_SLOTS)) {
        let r = crate::compute_admin::send_and_wait_mgr(who, mgr, &node, pa::VERB_MAX, &args)?;
        crate::compute_admin::refresh_servers_soon(&node.id);
        return Ok(json!({"ok": true, "sent": true, "result": r.map(|r| json!({"state": r.state, "code": r.code}))}));
    }
    let summary = admin::summarize(&node.name, pa::VERB_MAX, &args);
    crate::compute_admin::file_command_request(who, mgr, &node, pa::VERB_MAX, &args, &summary, s(&v, "reason"))
}

// ── owner side: the approval signs the offer ─────────────────────────

/// `compute_admin::approve` for a request of kind `share`, after it took
/// the owner's in-person confirm for this request id. Build the statement
/// from the request body (what the owner saw), sign it with the approval
/// key, check the signature, store it and send `offer/1`.
/// Signs bytes with the node-admin approval key (only `approve` makes one,
/// after the owner's in-person confirm).
pub(crate) type OwnerSign<'a> = &'a dyn Fn(&[u8]) -> Result<[u8; 64], String>;

pub(crate) fn approve_share(req: &admin::RequestRow, approved_by: &str, via: &str, owner_sign: OwnerSign<'_>) -> R<Value> {
    // M2: the switch is a kill switch: off, nothing is signed.
    if !by_assign_on() {
        return Err(share_off());
    }
    let b = req.body.get("args").cloned().unwrap_or(Value::Null);
    let b = &b;
    let id = s(b, "offer").unwrap_or("").to_string();
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offer(&conn, &id)
    }
    .filter(|o| o.request_id.as_deref() == Some(req.id.as_str()) && o.state == "waiting_approval")
    .ok_or_else(|| no(admin::codes::NOT_PENDING, 409, "this offer was already decided or withdrawn"))?;
    let node = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, &o.node_id)
    }
    .filter(|n| n.state == "active" && n.fingerprint == s(b, "nodeFp").unwrap_or(""))
    .ok_or_else(|| no(compute::codes::NODE_NOT_FOUND, 404, "the node was removed or re-keyed: file the share again"))?;
    let trust = Trust::parse(s(b, "trust").unwrap_or("")).ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "bad trust"))?;
    let limits: ShareLimits = serde_json::from_value(b.get("limits").cloned().unwrap_or_default()).map_err(|e| no(admin::codes::BAD_ARGS, 400, e.to_string()))?;
    let t = now();
    let st = AssignStatement {
        domain: pa::DOMAIN_ASSIGN.into(),
        v: pa::ASSIGN_V,
        assign_id: o.id.clone(),
        node_fp: node.fingerprint.clone(),
        owner_fp: my_compute_fp()?,
        server: AssignServer { host: s(b, "host").unwrap_or("").to_string(), controller_fp: s(b, "partnerControllerFp").unwrap_or("").to_string() },
        trust,
        limits,
        for_secs: n(b, "forSecs").unwrap_or(0),
        priority: b.get("priority").and_then(Value::as_bool).unwrap_or(false),
        valid_until: t + n(b, "offerSecs").unwrap_or(pa::DEFAULT_VALID_SECS),
        approved_at: t,
    };
    st.check_shape().map_err(|e| no(admin::codes::BAD_ARGS, 400, e))?;
    let msg = st.message().map_err(db_err)?;
    let sig = owner_sign(&msg).map_err(|e| no("seal_failed", 500, e))?;
    let pk = ApprovalKey(crate::compute_admin::approval_public_key()?);
    if !pk.verify(&msg, &sig) {
        return Err(no("seal_failed", 500, "the offer's signature doesn't verify with this server's approval key"));
    }
    let st_v = serde_json::to_value(&st).map_err(db_err)?;
    let sig_b64 = crypto::b64(&sig);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        admin::decide(&conn, &req.id, "approved", approved_by, Some(via), None, t).map_err(|c| no(c, 409, "this request was already decided"))?;
        let _ = admin::set_result(&conn, &req.id, "done", &json!({"offer": o.id, "signed": true}));
        sa::set_offer_signed(&conn, &o.id, &st_v, &sig_b64, t).map_err(db_err)?;
        sa::set_offer_state(&conn, &o.id, "signed", t).map_err(db_err)?;
        // The offer now lives until the statement's own expiry.
        conn.execute("UPDATE compute_share_offers SET expires_at = ?2 WHERE id = ?1", rusqlite::params![o.id, st.valid_until]).map_err(db_err)?;
        store::record_event(&conn, approved_by, "share_offer_signed", Some(&node.id), None, None, json!({"offer": o.id, "via": via, "host": st.server.host, "approvalKey": pk.fingerprint()}));
    }
    let sent = send_offer(&o.id).is_ok();
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "admin_request", "id": req.id}));
    Ok(json!({"ok": true, "offer": o.id, "sent": sent, "note": if sent { format!("offered to {}", st.server.host) } else { format!("signed; it goes to {} when it answers", st.server.host) }}))
}

/// Send (or resend) a signed offer.
fn send_offer(id: &str) -> R<()> {
    // M2: off, no offer leaves (it waits, and expires on its own).
    if !by_assign_on() {
        return Err(share_off());
    }
    let (o, node) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let o = sa::offer(&conn, id).ok_or_else(|| no(scodes::OFFER_NOT_FOUND, 404, "no such offer"))?;
        let node = store::node_by_id(&conn, &o.node_id).ok_or_else(|| no(compute::codes::NODE_NOT_FOUND, 404, "the node was removed"))?;
        (o, node)
    };
    let (Some(st), Some(sig)) = (o.statement.clone(), o.sig.clone()) else {
        return Err(no(admin::codes::NOT_PENDING, 409, "the offer isn't signed"));
    };
    let payload = json!({
        "offerId": o.id, "node": node_facts(&node), "trust": o.trust, "limits": o.limits, "forSecs": o.for_secs,
        "offerExpiresAt": o.expires_at, "statement": st, "sig": sig,
    });
    match fed_send(&o.peer_fp, KIND_OFFER, payload) {
        Ok(_) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            sa::set_offer_state(&conn, &o.id, "sent", now()).map_err(db_err)?;
            Ok(())
        }
        Err(e) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute(
                "UPDATE compute_share_offers SET last_error = ?2, next_try_at = ?3, updated_at = ?4 WHERE id = ?1",
                rusqlite::params![o.id, format!("{}: {}", e.code, e.hint), now() + 300, now()],
            );
            if e.code == scodes::PEER_TOO_OLD || e.code == "peer_refused" {
                let _ = sa::set_offer_state(&conn, &o.id, "failed", now());
            }
            Err(e)
        }
    }
}

// ── the federation route ─────────────────────────────────────────────

static RATE: Mutex<Option<HashMap<String, Vec<i64>>>> = Mutex::new(None);
static REFUSED: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// At most [`PEER_PER_MINUTE`] messages a minute per peer.
fn rate_ok(peer_fp: &str, t: i64) -> bool {
    let mut g = RATE.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    let v = m.entry(peer_fp.to_string()).or_default();
    v.retain(|x| t - *x < 60);
    if v.len() >= PEER_PER_MINUTE {
        return false;
    }
    v.push(t);
    true
}

/// Refusals are counted, never shown (§5.5).
fn count_refusal(peer_fp: &str) {
    let mut g = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
    *g.get_or_insert_with(HashMap::new).entry(peer_fp.to_string()).or_default() += 1;
}

#[cfg(test)]
pub(crate) fn refusals_from(peer_fp: &str) -> u64 {
    REFUSED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(peer_fp).copied()).unwrap_or(0)
}

/// `POST /cli/federation/compute-share`: a pinned, trusted peer's signed
/// envelope. Not behind the CI preview gate; behind the share switch.
pub fn handle_federation(body: &[u8]) -> CliResponse {
    if body.len() > MAX_FED_BODY {
        return crate::compute_routes::refusal_response(&no("too_large", 413, "body too large"));
    }
    if !compute::enabled() {
        return crate::compute_routes::dark();
    }
    if !by_assign_on() {
        return crate::compute_routes::refusal_response(&share_off());
    }
    let store = match PeerStore::load() {
        Ok(s) => s,
        Err(e) => return crate::compute_routes::refusal_response(&db_err(e)),
    };
    let me = federation::local_fingerprint().unwrap_or_default();
    let ingested = match ingress::ingest(body, &store, ingress::global_nonce_cache(), &me, ingress::DEFAULT_SKEW_SECS) {
        Ok(v) => v,
        Err(e) => return crate::federation_routes::ingress_reject(e),
    };
    let Some(peer) = store.get(&ingested.peer_fingerprint) else {
        return crate::compute_routes::refusal_response(&no(scodes::NOT_PAIRED, 403, "this server isn't paired with that peer"));
    };
    if peer.trust != PeerTrust::Trusted {
        return crate::compute_routes::refusal_response(&no("not_connected", 403, "this server doesn't trust that peer yet"));
    }
    // Who the peer is: the host it was paired as (M2), never one it sends.
    let host = crate::compute_trust::verified_host(peer);
    if host.is_empty() {
        return crate::compute_routes::refusal_response(&no(scodes::NOT_PAIRED, 403, "this server has no host for that peer"));
    }
    let k2_core::awareness::SignalKind::Custom { kind, payload } = &ingested.signal.kind else {
        return crate::compute_routes::refusal_response(&no("wrong_kind", 400, "this route takes compute share kinds only"));
    };
    match receive(&ingested.peer_fingerprint, &host, kind, payload) {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => crate::compute_routes::refusal_response(&e),
    }
}

/// What a peer's verified envelope says (testable without envelopes).
/// `peer_fp` is its federation key, `peer_host` the host it was paired as.
pub(crate) fn receive(peer_fp: &str, peer_host: &str, kind: &str, p: &Value) -> R<Value> {
    if !rate_ok(peer_fp, now()) {
        count_refusal(peer_fp);
        return Err(no(scodes::RATE_LIMITED, 429, "too many messages; try again in a minute"));
    }
    let r = match kind {
        // Partner side.
        KIND_HELLO => Ok(json!({"controllerFp": my_compute_fp()?})),
        KIND_OFFER => receive_offer(peer_fp, peer_host, p),
        KIND_CODE => receive_code(peer_fp, p),
        KIND_WITHDRAW => receive_withdraw(peer_fp, p),
        KIND_CHANGE => receive_change(peer_fp, p),
        // Owner side: answers to this server's own offers only.
        KIND_ACCEPT => receive_accept(peer_fp, p),
        KIND_DECLINE => receive_decline(peer_fp, p),
        KIND_LEAVE => receive_leave(peer_fp, p),
        _ => Err(no("wrong_kind", 400, "unknown kind")),
    };
    if r.is_err() {
        count_refusal(peer_fp);
    }
    r
}

fn no_open_offer() -> crate::compute_routes::Refusal {
    no(scodes::NO_OPEN_OFFER, 404, "no open offer between these servers")
}

fn id_arg(p: &Value, k: &str) -> R<String> {
    let id = s(p, k).unwrap_or("");
    if pa::valid_assign_id(id) {
        Ok(id.to_string())
    } else {
        Err(no_open_offer())
    }
}

/// Partner: an offer lands in the inbox (fields only; capped per peer).
fn receive_offer(peer_fp: &str, peer_host: &str, p: &Value) -> R<Value> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if !sa::offers_in_on(&conn) {
            return Err(no(scodes::OFFERS_OFF, 409, "this server doesn't take offered machines"));
        }
        // The same offer again (a resend): already here, nothing new.
        if s(p, "offerId").and_then(|id| sa::inbox_from_owner(&conn, id, peer_fp)).is_some() {
            return Ok(json!({"ok": true}));
        }
        over_cap(&conn, peer_fp)?;
    }
    let bad = |m: &str| no(admin::codes::BAD_ARGS, 400, m.to_string());
    let id = s(p, "offerId").filter(|x| pa::valid_assign_id(x)).ok_or_else(|| bad("offerId is 32 hex"))?.to_string();
    let facts: NodeFacts = serde_json::from_value(p.get("node").cloned().unwrap_or_default()).map_err(|_| bad("node facts don't parse"))?;
    facts.check().map_err(|e| bad(&e))?;
    let trust = Trust::parse(s(p, "trust").unwrap_or("")).ok_or_else(|| bad("trust is team or own"))?;
    let limits: ShareLimits = serde_json::from_value(p.get("limits").cloned().unwrap_or_default()).map_err(|_| bad("limits don't parse"))?;
    limits.validate().map_err(|e| bad(&e))?;
    let for_secs = n(p, "forSecs").unwrap_or(-1);
    if for_secs != 0 && !(3600..=pa::MAX_FOR_SECS).contains(&for_secs) {
        return Err(bad("forSecs is out of range"));
    }
    let t = now();
    let exp = n(p, "offerExpiresAt").unwrap_or(0);
    if exp <= t || exp > t + pa::MAX_VALID_SECS + 600 {
        return Err(bad("offerExpiresAt is in the next 30 days"));
    }
    // The owner's statement, as sent: the same facts the offer carries,
    // naming this server's own compute key. (The partner can't check the
    // owner's approval key; the node does.)
    let st: AssignStatement = serde_json::from_value(p.get("statement").cloned().unwrap_or_default()).map_err(|_| bad("statement doesn't parse"))?;
    st.check_shape().map_err(|e| bad(&e))?;
    if st.assign_id != id || st.node_fp != facts.fp || st.server.controller_fp != my_compute_fp()? || st.trust != trust || st.limits != limits || st.for_secs != for_secs {
        return Err(bad("the statement doesn't match the offer"));
    }
    let row = {
        // The caps again, under the same lock as the insert (R2-S1): offers
        // arriving together can't all pass a count taken before any landed.
        let db = k2_core::db::shared();
        let conn = db.lock();
        if !sa::offers_in_on(&conn) {
            return Err(no(scodes::OFFERS_OFF, 409, "this server doesn't take offered machines"));
        }
        over_cap(&conn, peer_fp)?;
        sa::insert_inbox(
            &conn,
            &sa::NewInbox { id: &id, owner_peer_fp: peer_fp, owner_host: peer_host, node: &facts, trust, limits: &limits, for_secs, offer_expires_at: exp.min(st.valid_until), now: t },
        )
        .map_err(|e| no(admin::codes::BAD_ARGS, 409, e))?
    };
    if row.created_at == t {
        announce_offer(&row);
    }
    Ok(json!({"ok": true}))
}

/// The per-peer caps on offers here: open at once, and new in any 24 hours
/// whatever became of them (M3, a stored count).
fn over_cap(conn: &rusqlite::Connection, peer_fp: &str) -> R<()> {
    if sa::open_inbox_count(conn, peer_fp) >= sa::MAX_OPEN_OFFERS_PER_PEER {
        return Err(no(scodes::TOO_MANY_OFFERS, 429, "too many open offers from that server"));
    }
    if sa::new_offers_since(conn, peer_fp, now() - 86_400) >= sa::MAX_NEW_OFFERS_PER_DAY {
        return Err(no(scodes::TOO_MANY_OFFERS, 429, "that server made too many offers today"));
    }
    Ok(())
}

/// The offer card goes to this server's people (Settings → Cores → Compute
/// → Waiting for you, a notification) and a `[compute]` line to each agent
/// with "Allow managing compute nodes". Words from fields only.
fn announce_offer(r: &InboxRow) {
    let (title, body) = sa::offer_card(&r.owner_host, &r.node, &r.limits, r.for_secs, now());
    tell_people(&format!("offer:{}", r.id), &format!("{title}. {}", body.replace('\n', " ")));
    for ws in manager_workspaces() {
        crate::compute_admin::deliver_note(
            Some(&ws),
            None,
            "compute node offered",
            &format!(
                "[compute] {title}: {}. Only this server's owner accepts, in person. To ask them for this workspace: {CLI_NAME} compute shared accept {} (it puts a card in front of them). \
                 If they accept, this workspace's jobs run on that machine, and {}'s admins (its root) can see everything those jobs do: their files, commands and output.",
                r.node.name, r.id, r.owner_host
            ),
        );
    }
}

/// Partner: a fresh enrol code for an offer this server accepted from that
/// owner, and nothing for any other (§5.5 `code/1`).
fn receive_code(peer_fp: &str, p: &Value) -> R<Value> {
    let id = id_arg(p, "offerId")?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Offers off: nothing accepted enrols any more (R2-M2).
        sa::inbox_from_owner(&conn, &id, peer_fp).filter(|_| sa::offers_in_on(&conn))
    }
    .filter(|r| r.state == "accepted")
    .ok_or_else(no_open_offer)?;
    let code = pairing::new_code().map_err(db_err)?;
    let norm = pairing::normalize_code(&code).ok_or_else(|| db_err("code"))?;
    let binding = pairing::code_binding(&norm);
    let t = now();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_inbox_code(&conn, &row.id, &binding, t + sa::CODE_SECS, t).map_err(db_err)?;
    }
    let me = my_compute_fp()?;
    Ok(json!({"code": format!("{code}.{}", &me[..16])}))
}

fn receive_withdraw(peer_fp: &str, p: &Value) -> R<Value> {
    let id = id_arg(p, "offerId")?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::inbox_from_owner(&conn, &id, peer_fp)
    }
    .filter(|r| matches!(r.state.as_str(), "offered" | "accepted"))
    .ok_or_else(no_open_offer)?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_inbox_state(&conn, &row.id, "withdrawn", now()).map_err(db_err)?;
    }
    // M3: an offer nobody here answered closes quietly (its card goes);
    // only an accepted one tells people.
    if row.state == "accepted" {
        tell_people(&format!("withdrawn:{}", row.id), &format!("{} withdrew this offer ({}).", row.owner_host, row.node.name));
    }
    Ok(json!({"ok": true}))
}

/// Partner: a notice that the owner changed the share (the node is the
/// truth; this only tells people).
fn receive_change(peer_fp: &str, p: &Value) -> R<Value> {
    let node_fp = s(p, "nodeFp").filter(|f| pshare::valid_fp(f)).ok_or_else(no_open_offer)?;
    let what = s(p, "what").unwrap_or("");
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::inbox_for_node(&conn, node_fp, peer_fp)
    }
    .ok_or_else(no_open_offer)?;
    let limits: Option<ShareLimits> = p.get("limits").cloned().and_then(|l| serde_json::from_value(l).ok()).filter(|l: &ShareLimits| l.validate().is_ok());
    let text = sa::change_words(&row.owner_host, &row.node.name, what, limits.as_ref()).ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "unknown change"))?;
    if matches!(what, "revoked" | "expired") {
        let node = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            sa::set_inbox_state(&conn, &row.id, "ended", now()).map_err(db_err)?;
            row.node_id.as_deref().and_then(|id| store::node_by_id(&conn, id)).filter(|n| n.state != "revoked")
        };
        // The machine is no longer this server's (drill finding F-1): no new
        // job goes there from now on, queued ones are cancelled, running ones
        // end as the owner's revoke says (they finish), and then its node row
        // goes, so the same machine shared again can enroll again.
        if let Some(n) = node {
            retire_shared_node(&format!("share:{}", row.id), &n)?;
        }
    }
    tell_people(&format!("change:{}:{what}:{}", row.id, now()), &text);
    Ok(json!({"ok": true}))
}

/// A shared machine the owner took back: out of scheduling at once (paused
/// as draining), its queued jobs cancelled; with nothing running its row
/// goes now, else the retiring sweep removes it once the running jobs end
/// (as "Use compute from this machine" off does).
fn retire_shared_node(by: &str, n: &store::NodeRow) -> R<()> {
    let t = now();
    let (cancelled, running) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut cancelled = Vec::new();
        for j in store::jobs_in_states(&conn, &n.id, &["queued"]) {
            let _ = store::set_job_state(&conn, &j.id, k2_core::compute::proto::frames::JobState::Cancelled, Some("share_revoked"), None, t);
            cancelled.push(j.id);
        }
        (cancelled, store::jobs_in_states(&conn, &n.id, store::ACTIVE_STATES).len())
    };
    for id in &cancelled {
        crate::compute_ws::finalize(id);
    }
    if running == 0 {
        crate::compute_routes::remove_now(by, n)?;
        return Ok(());
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::set_controller_pause(&conn, &n.id, Some("draining"), by, t).map_err(db_err)?;
    store::record_event(&conn, by, "retire", Some(&n.id), None, None, json!({"name": n.name, "running": running, "queuedCancelled": cancelled.len(), "why": "share_revoked"}));
    compute::access::mark_retiring_at(&compute::access::retiring_path(), &n.id, by, t).map_err(db_err)?;
    Ok(())
}

/// Owner: the partner accepted. Only an offer this server sent to that
/// same peer, naming the compute key `hello/1` gave.
fn receive_accept(peer_fp: &str, p: &Value) -> R<Value> {
    let id = id_arg(p, "offerId")?;
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offer_to_peer(&conn, &id, peer_fp)
    }
    .filter(|o| o.state == "sent")
    .ok_or_else(no_open_offer)?;
    let ctl = s(p, "controllerFp").unwrap_or("");
    if !crypto::ct_eq(ctl.as_bytes(), o.partner_controller_fp.as_bytes()) {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = sa::set_offer_state(&conn, &o.id, "failed", now());
            let _ = conn.execute("UPDATE compute_share_offers SET last_error = 'key_changed' WHERE id = ?1", rusqlite::params![o.id]);
        }
        tell_people(
            &format!("key_changed:{}", o.id),
            &format!("{} answered your offer with another key than before; the offer was stopped. Share again to make a new offer.", o.peer_host),
        );
        return Err(no(scodes::KEY_CHANGED, 409, "the key in the accept isn't the key this offer names: it needs a new approval"));
    }
    let by = if s(p, "by") == Some("agent") { "agent" } else { "person" };
    let node_name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_accepted(&conn, &o.id, &format!("{}:{by}", o.peer_host), now()).map_err(db_err)?;
        store::node_by_id(&conn, &o.node_id).map(|n| n.name).unwrap_or_default()
    };
    tell_people(&format!("accepted:{}", o.id), &format!("{} accepted {node_name}. It's connecting now.", o.peer_host));
    // Try at once on a worker thread (the federation answer doesn't wait).
    // Tests drive `try_assign` themselves, on their own DB.
    if cfg!(test) {
        return Ok(json!({"ok": true, "state": "accepted"}));
    }
    let oid = o.id.clone();
    std::thread::spawn(move || {
        if let Err(e) = try_assign(&oid) {
            log_debug(&format!("share {oid}: {} {}", e.code, e.hint));
        }
    });
    Ok(json!({"ok": true, "state": "accepted"}))
}

fn receive_decline(peer_fp: &str, p: &Value) -> R<Value> {
    let id = id_arg(p, "offerId")?;
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offer_to_peer(&conn, &id, peer_fp)
    }
    .filter(|o| o.state == "sent")
    .ok_or_else(no_open_offer)?;
    let node_name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_state(&conn, &o.id, "declined", now()).map_err(db_err)?;
        store::node_by_id(&conn, &o.node_id).map(|n| n.name).unwrap_or_default()
    };
    tell_people(&format!("declined:{}", o.id), &format!("{} declined {node_name}.", o.peer_host));
    Ok(json!({"ok": true}))
}

/// Owner: the partner left a shared node. Revoke its line (Operate: it only
/// narrows) and tell the owner.
fn receive_leave(peer_fp: &str, p: &Value) -> R<Value> {
    let node_fp = s(p, "nodeFp").filter(|f| pshare::valid_fp(f)).ok_or_else(no_open_offer)?;
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::live_offer_for_node(&conn, node_fp, peer_fp)
    }
    .ok_or_else(no_open_offer)?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_state(&conn, &o.id, "leaving", now()).map_err(db_err)?;
    }
    let _ = revoke_left(&o.id);
    Ok(json!({"ok": true}))
}

/// Revoke a line its partner left (now, or on a later tick when the node is
/// offline).
fn revoke_left(id: &str) -> R<()> {
    let (o, node) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let o = sa::offer(&conn, id).ok_or_else(no_open_offer)?;
        let node = store::node_by_id(&conn, &o.node_id).ok_or_else(|| no(compute::codes::NODE_NOT_FOUND, 404, "the node was removed"))?;
        (o, node)
    };
    let label = crate::compute_admin::server_label_of(&o.peer_host);
    crate::compute_admin::send_operate_system_any(&format!("share:{}", o.id), &node, pshare::VERB_REVOKE, &json!({"server": label}))?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_state(&conn, &o.id, "left", now()).map_err(db_err)?;
    }
    crate::compute_admin::refresh_servers_soon(&node.id);
    tell_people(&format!("left:{}", o.id), &format!("{} left {}. Its queued jobs were cancelled and its files go in 24 hours.", o.peer_host, node.name));
    Ok(())
}

fn log_debug(s: &str) {
    k2_core::log_debug!("[compute share] {s}");
}

// ── owner side: send the assign when the node is ready ───────────────

/// Commands in flight: cmd id → offer id.
static ASSIGNS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// Offers with an attempt running now.
static IN_FLIGHT: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Backoff after try `n` (1-based): 1 min, 5, 15, 30, then an hour.
fn backoff(tries: i64) -> i64 {
    match tries {
        ..=1 => 60,
        2 => 300,
        3 => 900,
        4 => 1800,
        _ => 3600,
    }
}

/// One attempt for an accepted offer: the node online with the feature and
/// no other add pending → a fresh code from the partner → `servers.assign`.
pub(crate) fn try_assign(id: &str) -> R<()> {
    // One attempt per offer at a time (the accept's thread and the ticker
    // may both reach here): a second would mint a second code and send a
    // second assign the node refuses.
    {
        let mut g = IN_FLIGHT.lock().unwrap_or_else(|p| p.into_inner());
        if !g.get_or_insert_with(Default::default).insert(id.to_string()) {
            return Ok(());
        }
    }
    struct Release<'a>(&'a str);
    impl Drop for Release<'_> {
        fn drop(&mut self) {
            if let Some(s) = IN_FLIGHT.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                s.remove(self.0);
            }
        }
    }
    let _release = Release(id);
    // M2: off, no node gets a new server line from here.
    if !by_assign_on() {
        return Ok(());
    }
    let (o, node) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let o = sa::offer(&conn, id).ok_or_else(no_open_offer)?;
        let node = store::node_by_id(&conn, &o.node_id).ok_or_else(|| no(compute::codes::NODE_NOT_FOUND, 404, "the node was removed"))?;
        (o, node)
    };
    if o.state != "accepted" {
        return Ok(());
    }
    let t = now();
    let later = |why: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "UPDATE compute_share_offers SET next_try_at = ?2, last_error = ?3, updated_at = ?4 WHERE id = ?1",
            rusqlite::params![o.id, t + 60, why, t],
        );
    };
    if !crate::compute_admin::online(&node.id) {
        later("the node is offline");
        return Ok(());
    }
    if let Err(e) = node_shareable(&node, Trust::parse(&o.trust).unwrap_or(Trust::Team)) {
        fail(&o, &node.name, &format!("{}: {}", e.code, e.hint));
        return Err(e);
    }
    let pending = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_servers(&conn, &node.id).iter().any(|r| r.state == "pending")
    };
    if pending {
        later("another server is being added to the node");
        return Ok(());
    }
    let (Some(st), Some(sig)) = (o.statement.clone(), o.sig.clone()) else {
        return Err(no(admin::codes::NOT_PENDING, 409, "the offer isn't signed"));
    };
    let st: AssignStatement = serde_json::from_value(st).map_err(db_err)?;
    // A fresh code each try, so a long wait never sends a stale one.
    let code = match fed_send(&o.peer_fp, KIND_CODE, json!({"offerId": o.id})) {
        Ok(v) => s(&v, "code").unwrap_or("").to_string(),
        Err(e) => {
            next_try(&o, &format!("waiting for {} to come online ({})", o.peer_host, e.code));
            return Ok(());
        }
    };
    let (binding, prefix) = k2_core::compute::share::split_add_code(&code).map_err(|e| no("peer_answer", 502, e))?;
    if !st.server.controller_fp.starts_with(&prefix) {
        fail(&o, &node.name, "the partner's code names another key than the offer");
        return Err(no(scodes::KEY_CHANGED, 409, "the code names another key"));
    }
    let args = AssignArgs { url: AssignArgs::url_for(&st.server.host), statement: st, sig, code_binding: binding, code_prefix: prefix };
    let args_v = serde_json::to_value(&args).map_err(db_err)?;
    // Both ends check the same: never send what the node would refuse.
    pa::check_args(&args_v).map_err(|r| no(admin::codes::BAD_ARGS, 400, r.message))?;
    // The offer may have been withdrawn, or the switch turned off, while we
    // fetched the code: look again just before the node is told (S1, M2).
    let still = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offer(&conn, &o.id).is_some_and(|x| x.state == "accepted") && sa::by_assign_on(&conn)
    };
    if !still {
        return Ok(());
    }
    let cmd_id = crate::compute_admin::send_assign(&format!("share:{}", o.id), &node, &args_v)?;
    ASSIGNS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(cmd_id.clone(), o.id.clone());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // One way (R2-S2): a withdraw that landed meanwhile stays; the
        // node's pending line then never confirms (the partner refuses the
        // enrol) and drops after its 10 minutes.
        let moved = sa::set_offer_try(&conn, &o.id, "connecting", None, None, t).map_err(db_err)?;
        let kind = if moved { "share_assign_sent" } else { "share_assign_sent_after_withdraw" };
        store::record_event(&conn, "controller", kind, Some(&node.id), None, None, json!({"offer": o.id, "cmdId": cmd_id}));
    }
    quick_watch(&node.id);
    Ok(())
}

fn next_try(o: &OfferRow, why: &str) {
    let t = now();
    if o.tries + 1 >= sa::MAX_TRIES {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let name = store::node_by_id(&conn, &o.node_id).map(|n| n.name).unwrap_or_default();
        drop(conn);
        fail(o, &name, why);
        return;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = sa::set_offer_try(&conn, &o.id, "accepted", Some(t + backoff(o.tries + 1)), Some(why), t);
}

fn fail(o: &OfferRow, node: &str, why: &str) {
    let moved = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_offer_try(&conn, &o.id, "failed", None, Some(why), now()).unwrap_or(false)
    };
    // A withdrawn offer isn't "failed": no note (R2-S2).
    if !moved {
        return;
    }
    tell_people(&format!("failed:{}", o.id), &format!("Sharing {node} with {} failed: {why}", o.peer_host));
}

/// Results of `servers.assign` commands this module sent. True when it was
/// one of them.
pub(crate) fn on_admin_result(node_id: &str, r: &k2_core::compute::proto::admin::AdminResult) -> bool {
    let Some(id) = ASSIGNS.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|m| m.remove(&r.cmd_id)) else { return false };
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::record_event(&conn, "node", "share_assign_result", Some(node_id), None, None, json!({"offer": id, "state": r.state, "code": r.code}));
        sa::offer(&conn, &id)
    };
    let Some(o) = o else { return true };
    if r.state == "done" {
        crate::compute_admin::refresh_servers_soon(node_id);
        return true;
    }
    let code = r.code.as_deref().unwrap_or("failed");
    // Replayed: if this offer's line is already on the node (an earlier
    // attempt landed) it is still connecting; if it isn't, the offer was
    // used up there and ends. The node's servers list decides (on_mirror;
    // drill finding F-4).
    if code == k2_core::compute::proto::admin::code::REPLAYED && o.state == "connecting" {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("UPDATE compute_share_offers SET last_error = 'replayed' WHERE id = ?1 AND state = 'connecting'", rusqlite::params![o.id]);
        }
        crate::compute_admin::refresh_servers_soon(node_id);
        return true;
    }
    let retry = matches!(code, "server_add_pending" | "busy" | "executor_unreachable");
    if retry {
        next_try(&o, code);
    } else {
        let name = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::node_by_id(&conn, node_id).map(|n| n.name).unwrap_or_default()
        };
        fail(&o, &name, &format!("the machine refused it ({code})"));
    }
    true
}

/// F7 (§5.12): after an assign, watch the node's servers list every 5 s for
/// 2 minutes instead of the usual mirror interval.
fn quick_watch(node_id: &str) {
    #[cfg(test)]
    if test_seams::no_watch() {
        return;
    }
    let id = node_id.to_string();
    std::thread::spawn(move || {
        for _ in 0..24 {
            std::thread::sleep(std::time::Duration::from_secs(5));
            crate::compute_admin::refresh_servers_soon(&id);
            let done = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                !sa::offers(&conn, Some(&id)).iter().any(|o| o.state == "connecting")
            };
            if done {
                return;
            }
        }
    });
}

/// The owner's mirror of a node's servers list changed: an assigned line
/// that went active, or one whose pending add dropped (the partner was
/// offline at the dial: try again with a new code).
pub(crate) fn on_mirror(node: &store::NodeRow, rows: &[k2_core::compute::share::ServerRow]) {
    let offers: Vec<OfferRow> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offers(&conn, Some(&node.id)).into_iter().filter(|o| matches!(o.state.as_str(), "connecting" | "active")).collect()
    };
    let t = now();
    for o in offers {
        let label = crate::compute_admin::server_label_of(&o.peer_host);
        let row = rows.iter().find(|r| r.label == label && r.slot != pshare::OWNER_SLOT);
        match (o.state.as_str(), row.map(|r| r.state.as_str())) {
            ("connecting", Some("active")) => {
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    let _ = sa::set_offer_state(&conn, &o.id, "active", t);
                }
                tell_people(&format!("active:{}", o.id), &format!("{} is now shared with {}.", node.name, o.peer_host));
            }
            // The node said replayed and has no line of this offer: used up.
            ("connecting", r) if o.last_error.as_deref() == Some("replayed") && !matches!(r, Some("pending")) => {
                fail(&o, &node.name, "the machine refused it (replayed: that offer was already used there)");
            }
            // The pending line dropped after its 10 minutes (or never came).
            ("connecting", None | Some("expired")) if o.assigned_at.is_some_and(|a| t - a > pshare::PENDING_SECS + 60) => {
                next_try(&o, &format!("waiting for {} to come online", o.peer_host));
            }
            ("active", Some("expired")) => {
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    let _ = sa::set_offer_state(&conn, &o.id, "ended", t);
                }
                queue_notice(&o, json!({"nodeFp": node.fingerprint, "what": "expired"}));
            }
            ("active", Some("revoked") | None) => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = sa::set_offer_state(&conn, &o.id, "ended", t);
            }
            _ => {}
        }
    }
}

/// A servers.* change the owner made on `node` for `server_label`: tell the
/// partner (best effort; kept and retried by the ticker while it's away).
pub(crate) fn notify_change(node: &store::NodeRow, server_label: &str, what: &str, limits: Option<&ShareLimits>) {
    let o = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::offers(&conn, Some(&node.id)).into_iter().find(|o| matches!(o.state.as_str(), "active" | "connecting") && crate::compute_admin::server_label_of(&o.peer_host) == server_label)
    };
    let Some(o) = o else { return };
    let mut notice = json!({"nodeFp": node.fingerprint, "what": what});
    if let Some(l) = limits {
        notice["limits"] = serde_json::to_value(l).unwrap_or_default();
    }
    if what == "revoked" {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = sa::set_offer_state(&conn, &o.id, "ended", now());
    }
    // The owner's route never waits on the partner (tests: in line, where
    // the federation seam lives).
    if cfg!(test) {
        queue_notice(&o, notice);
    } else {
        std::thread::spawn(move || queue_notice(&o, notice));
    }
}

fn queue_notice(o: &OfferRow, notice: Value) {
    // M2: off, the notice is kept (sent when sharing is back on).
    let delivered = by_assign_on() && fed_send(&o.peer_fp, KIND_CHANGE, notice.clone()).is_ok();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = sa::set_offer_notice(&conn, &o.id, if delivered { None } else { Some(&notice) }, now());
}

// ── the ticker (headless, from the compute watch) ────────────────────

/// Once a minute: expire offers on both sides; resend signed offers; send
/// accepted offers' assigns when due; retry notices and leaves.
pub fn tick() {
    let t = now();
    let (expired_out, expired_in, due, signed, notices, leaving, inbox_notices) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let eo = sa::expire_offers(&conn, t);
        let ei = sa::expire_inbox(&conn, t);
        let all = sa::offers(&conn, None);
        let due: Vec<String> = all.iter().filter(|o| o.state == "accepted" && o.next_try_at.is_none_or(|n| n <= t)).map(|o| o.id.clone()).collect();
        let signed: Vec<String> = all.iter().filter(|o| o.state == "signed" && o.next_try_at.is_none_or(|n| n <= t)).map(|o| o.id.clone()).collect();
        let notices: Vec<OfferRow> = all.iter().filter(|o| o.notice.is_some()).cloned().collect();
        let leaving: Vec<String> = all.iter().filter(|o| o.state == "leaving").map(|o| o.id.clone()).collect();
        let inbox_notices: Vec<InboxRow> = sa::inbox_list(&conn).into_iter().filter(|r| r.notice.is_some()).collect();
        (eo, ei, due, signed, notices, leaving, inbox_notices)
    };
    // An offer whose approval request was denied, withdrawn or expired
    // (24 h) goes with it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for o in sa::offers(&conn, None).into_iter().filter(|o| o.state == "waiting_approval") {
            let Some(r) = o.request_id.as_deref().and_then(|r| admin::request_by_id(&conn, r)) else { continue };
            let to = match r.state.as_str() {
                "denied" => "denied",
                "withdrawn" => "withdrawn",
                "expired" => "expired",
                _ => continue,
            };
            let _ = sa::set_offer_state(&conn, &o.id, to, t);
        }
    }
    for o in expired_out {
        let name = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::node_by_id(&conn, &o.node_id).map(|n| n.name).unwrap_or_default()
        };
        tell_people(&format!("expired:{}", o.id), &format!("Your offer of {name} to {} expired without an answer.", o.peer_host));
    }
    let _ = expired_in;
    // Leaves only narrow: they run with the switch off too.
    for id in leaving {
        let _ = revoke_left(&id);
    }
    for r in inbox_notices {
        if let Some(n) = r.notice.clone() {
            if fed_send(&r.owner_peer_fp, KIND_LEAVE, n).is_ok() {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = sa::set_inbox_notice(&conn, &r.id, None, now());
            }
        }
    }
    // M2: off, the sweeps above still run; nothing else is sent: no offer,
    // no assign, no notice (send_offer, try_assign and queue_notice each
    // check again).
    if !by_assign_on() {
        return;
    }
    for id in signed {
        let _ = send_offer(&id);
    }
    for id in due {
        if let Err(e) = try_assign(&id) {
            log_debug(&format!("{id}: {} {}", e.code, e.hint));
        }
    }
    for o in notices {
        if let Some(n) = o.notice.clone() {
            queue_notice(&o, n);
        }
    }
}

// ── partner side ─────────────────────────────────────────────────────

fn inbox_json(r: &InboxRow) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_default();
    let (title, body) = sa::offer_card(&r.owner_host, &r.node, &r.limits, r.for_secs, now());
    v["card"] = json!({"title": title, "body": body});
    v
}

fn shared_list(who: &Who, mgr: Option<&Manager>) -> R<Value> {
    partner_decider(who, mgr)?;
    let (rows, offers_in) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (sa::inbox_list(&conn), sa::offers_in_on(&conn))
    };
    // Offers off: stored offers are closed (R2-M2): not listed, not
    // accepted, no code, no enrol. Joined machines stay until left.
    Ok(json!({"offers": rows.iter().filter(|r| offers_in && r.state == "offered").map(inbox_json).collect::<Vec<_>>(),
        "shared": rows.iter().filter(|r| matches!(r.state.as_str(), "accepted" | "joined")).map(inbox_json).collect::<Vec<_>>(),
        "offersIn": offers_in, "byAssign": by_assign_on()}))
}

fn open_inbox(id: &str) -> R<InboxRow> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    sa::inbox(&conn, id).filter(|r| r.state == "offered").ok_or_else(|| no(scodes::OFFER_NOT_FOUND, 404, format!("no open offer {id} ({CLI_NAME} compute shared)")))
}

/// `POST /cli/compute/shared/accept {offer, workspaces: this|all|none, workspace?}`.
/// The confirm a person gives to accept an offer: compute-trust, bound to
/// `share-accept:<offer id>` (the sheet names the offer from its row).
pub(crate) const ACCEPT_BOUND_PREFIX: &str = "share-accept:";

/// `POST /cli/compute/shared/accept {offer, workspaces?, workspace?, confirmToken?}`.
/// Only this server's owner accepts, in person, with a fresh confirm
/// (Rosson 12-01, card #733): the machine's owner and its admins can see
/// every job that runs there. An agent with "Allow managing compute nodes"
/// never accepts: its accept puts the named offer on a card for the owner
/// and answers `needs_person`. An Admin login: `owner_only`.
fn shared_accept(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    let (by, agent_ws) = partner_decider(who, mgr)?;
    if !by_assign_on() {
        return Err(share_off());
    }
    if !sa::offers_in_on(&k2_core::db::shared().lock()) {
        return Err(no(scodes::OFFERS_OFF, 409, "offers to this server are off: turn them on to accept one"));
    }
    let v = json_body(body)?;
    let id = s(&v, "offer").ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "name the offer"))?.to_string();
    let row = open_inbox(&id)?;
    if let Some(ws) = agent_ws {
        ask_owner_to_accept(&row, &ws, &by)?;
        return Err(no(
            scodes::NEEDS_PERSON,
            403,
            "only this server's owner accepts a shared machine, in person: your request is on a card for them (Settings → Cores → Compute → Shared with you)",
        ));
    }
    if !who.is_owner() {
        return Err(crate::compute_routes::owner_only());
    }
    let via = crate::compute_trust::take_confirm(who, &v, k2_core::compute::trust::CONFIRM_TRUST, &format!("{ACCEPT_BOUND_PREFIX}{id}"))?;
    // A card an agent raised names its workspace: the owner's accept gives
    // that workspace the machine unless it says otherwise.
    let asked = (row.workspaces.as_deref() == Some(sa::ASKED)).then(|| row.workspace_id.clone()).flatten();
    let choice = s(&v, "workspaces").unwrap_or(if asked.is_some() { "this" } else { "none" }).to_string();
    let ws = match choice.as_str() {
        "this" => Some(
            s(&v, "workspace")
                .map(str::to_string)
                .or(asked)
                .ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "name the workspace (--workspace), or use --workspaces all|none"))?,
        ),
        "all" | "none" => None,
        _ => return Err(no(admin::codes::BAD_ARGS, 400, "--workspaces is this, all or none")),
    };
    fed_send(&row.owner_peer_fp, KIND_ACCEPT, json!({"offerId": row.id, "controllerFp": my_compute_fp()?, "by": "person"}))?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_inbox_decided(&conn, &row.id, "accepted", &by, Some(&choice), ws.as_deref(), now()).map_err(db_err)?;
        store::record_event(&conn, &by, "shared_accept", None, ws.as_deref(), None, json!({"offer": row.id, "owner": row.owner_host, "node": row.node.name, "workspaces": choice, "via": via}));
    }
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "share_assign"}));
    let name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::local_name(&conn, &row.node.name, &row.owner_host)
    };
    Ok(json!({"ok": true, "offer": row.id, "state": "accepted",
        "note": format!("{name} is connecting. It's ready in about a minute: {CLI_NAME} compute run {name} -- <command>, or let {} pick a machine.", k2_core::brand::PRODUCT_NAME)}))
}

/// An agent asks the owner to accept `row` for its workspace: the request
/// is kept on the offer (its workspace) and a card goes to this server's
/// people, naming the server, the machine, the share, and who sees the
/// jobs there. Asking again is harmless (the same card).
fn ask_owner_to_accept(row: &InboxRow, ws: &str, by: &str) -> R<()> {
    let (title, body) = sa::offer_card(&row.owner_host, &row.node, &row.limits, row.for_secs, now());
    let project = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_inbox_asked(&conn, &row.id, ws, now()).map_err(db_err)?;
        store::record_event(&conn, by, "shared_accept_asked", None, Some(ws), None, json!({"offer": row.id, "owner": row.owner_host, "node": row.node.name}));
        k2_core::db::schema::Project::get(&conn, ws).map(|p| p.name).unwrap_or_else(|_| ws.to_string())
    };
    tell_people(
        &format!("accept-ask:{}", row.id),
        &format!(
            "The agent of {project} asks you to accept: {title}. {} If you accept, {project}'s jobs run on that machine, and {}'s admins (its root) can see everything they do. Only you accept, in person: Settings → Cores → Compute → Shared with you, or {CLI_NAME} compute shared accept {} --workspaces this --workspace {ws}",
            body.replace('\n', " "),
            row.owner_host,
            row.id
        ),
    );
    Ok(())
}

/// The confirm sheet's words for accepting offer `id` (from its row, never
/// the caller's label). `Err`: no open offer by that id, so no token.
pub(crate) fn accept_reason(id: &str) -> Result<String, &'static str> {
    let db = k2_core::db::try_shared().ok_or("the store isn't open")?;
    let conn = db.lock();
    let r = sa::inbox(&conn, id).filter(|r| r.state == "offered").ok_or("no offer waits under that id")?;
    Ok(format!(
        "accept {} from {}: its jobs here are seen by {}'s admins (their root); share: {}",
        r.node.name,
        r.owner_host,
        r.owner_host,
        sa::offer_card(&r.owner_host, &r.node, &r.limits, r.for_secs, now()).1.replace('\n', " ")
    ))
}

fn shared_decline(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    let (by, ws) = partner_decider(who, mgr)?;
    let v = json_body(body)?;
    let id = s(&v, "offer").ok_or_else(|| no(admin::codes::BAD_ARGS, 400, "name the offer"))?.to_string();
    let row = open_inbox(&id)?;
    // Best effort: a decline the owner never hears expires there.
    let _ = fed_send(&row.owner_peer_fp, KIND_DECLINE, json!({"offerId": row.id}));
    let db = k2_core::db::shared();
    let conn = db.lock();
    sa::set_inbox_decided(&conn, &row.id, "declined", &by, None, None, now()).map_err(db_err)?;
    store::record_event(&conn, &by, "shared_decline", None, ws.as_deref(), None, json!({"offer": row.id, "owner": row.owner_host}));
    Ok(json!({"ok": true, "offer": row.id, "state": "declined"}))
}

/// `POST /cli/compute/shared/leave {node}`: stop using a shared node here
/// at once and tell its owner (`leave/1`, retried while it's away).
fn shared_leave(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    let (by, _) = partner_decider(who, mgr)?;
    let v = json_body(body)?;
    let node = node_or_404(s(&v, "node"))?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::inbox_list(&conn).into_iter().find(|r| r.state == "joined" && r.node_id.as_deref() == Some(node.id.as_str()))
    }
    .ok_or_else(|| no(scodes::OFFER_NOT_FOUND, 404, format!("{} wasn't shared with this server by offer", node.name)))?;
    crate::compute_routes::remove_now(&by, &node)?;
    let notice = json!({"nodeFp": row.node_fp});
    let delivered = fed_send(&row.owner_peer_fp, KIND_LEAVE, notice.clone()).is_ok();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sa::set_inbox_state(&conn, &row.id, "left", now()).map_err(db_err)?;
        if !delivered {
            sa::set_inbox_notice(&conn, &row.id, Some(&notice), now()).map_err(db_err)?;
        }
        store::record_event(&conn, &by, "shared_leave", Some(&node.id), None, None, json!({"offer": row.id, "owner": row.owner_host, "told": delivered}));
    }
    Ok(json!({"ok": true, "node": node.name, "state": "left", "ownerTold": delivered}))
}

/// A node enrolling with the code of an accepted offer (`compute_ws`): the
/// offer and its enrol entry (the name it gets here), when the binding is
/// that offer's live code AND the node's key is the offered one (§5.10).
pub fn share_enrol(binding: &str, node_fp: &str) -> Option<(InboxRow, compute::enroll::CodeEntry)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if !sa::by_assign_on(&conn) || !sa::offers_in_on(&conn) {
        return None;
    }
    let row = sa::inbox_by_code(&conn, binding, node_fp, now())?;
    let name = sa::local_name(&conn, &row.node.name, &row.owner_host);
    let entry = compute::enroll::CodeEntry { binding: binding.to_string(), name, minted_by: format!("share:{}", row.id), expires_at: now() + 600 };
    Some((row, entry))
}

/// After a shared node's pending row exists: confirm it (the offer is the
/// anchor; no SAS), mark it the owner's, and give the workspaces chosen at
/// the accept a grant with today's defaults.
pub fn share_enrolled(node_id: &str, row: &InboxRow) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let by = format!("share:{}", row.id);
    let t = now();
    if let Err(e) = store::confirm_node(&conn, node_id, &by, t) {
        store::record_event(&conn, &by, "share_confirm_failed", Some(node_id), None, None, json!({"why": e}));
        return;
    }
    let _ = store::set_tenant_of(&conn, node_id, &row.owner_host);
    let _ = sa::set_inbox_joined(&conn, &row.id, node_id, t);
    let targets: Vec<String> = match row.workspaces.as_deref() {
        Some("this") => row.workspace_id.iter().cloned().collect(),
        Some("all") => conn
            .prepare("SELECT id FROM projects WHERE agents_can_use_compute = 1")
            .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0)).map(|it| it.filter_map(Result::ok).collect()))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    for ws in &targets {
        let _ = store::set_grant(&conn, node_id, ws, &store::GrantLimits::default(), &by, t);
    }
    store::record_event(&conn, &by, "share_node_confirmed", Some(node_id), None, None, json!({"offer": row.id, "owner": row.owner_host, "grants": targets}));
    crate::compute_allow::follow_new_node(&conn, node_id, &by);
}

// ── settings ─────────────────────────────────────────────────────────

fn settings_show(who: &Who) -> R<Value> {
    crate::compute_routes::need_admin(who)?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    Ok(json!({"byAssign": sa::by_assign_on(&conn), "offersIn": sa::offers_in_on(&conn), "seatRequestsIn": sa::seat_requests_in_on(&conn)}))
}

/// The confirm a person gives to turn sharing switches ON: the
/// compute-trust action, bound to `share-switch:<keys>` (the keys turned on
/// in this call, comma-joined in this order: byAssign, offersIn).
pub(crate) const SWITCH_BOUND_PREFIX: &str = "share-switch:";

/// The switches whose ON is the owner's, in person (the Steward's R2-M1).
pub(crate) const PERSON_SWITCHES: [&str; 2] = ["byAssign", "offersIn"];

/// `POST /cli/compute/share/settings/set {byAssign?, offersIn?, seatRequestsIn?, confirmToken?}`.
/// Turning sharing by offer or offers to this server ON is the owner's, in
/// person: the owner token or login plus a fresh confirm (Touch ID, the
/// login or the vault password). Turning either OFF is a plain tap by the
/// owner or an Admin. Never a passport or an app pass.
fn settings_set(who: &Who, body: &[u8]) -> R<Value> {
    crate::compute_routes::need_admin(who)?;
    if who.passport().is_some() {
        return Err(crate::compute_routes::owner_only());
    }
    let v = json_body(body)?;
    // Every check before any write (and before a confirm is spent): a
    // refused call changes nothing.
    if v.get("seatRequestsIn").and_then(Value::as_bool).is_some() && !who.is_owner() {
        return Err(crate::compute_routes::owner_only());
    }
    let turning_on: Vec<&str> = PERSON_SWITCHES.iter().copied().filter(|k| v.get(*k).and_then(Value::as_bool) == Some(true)).collect();
    let via = if turning_on.is_empty() {
        None
    } else {
        if !who.is_owner() {
            return Err(crate::compute_routes::owner_only());
        }
        let bound = format!("{SWITCH_BOUND_PREFIX}{}", turning_on.join(","));
        Some(crate::compute_trust::take_confirm(who, &v, k2_core::compute::trust::CONFIRM_TRUST, &bound)?)
    };
    let t = now();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let onoff = |b: bool| if b { "on" } else { "off" };
    if let Some(b) = v.get("byAssign").and_then(Value::as_bool) {
        admin::set_setting(&conn, sa::SETTING_BY_ASSIGN, Some(onoff(b)), &who.label(), t).map_err(db_err)?;
    }
    if let Some(b) = v.get("offersIn").and_then(Value::as_bool) {
        admin::set_setting(&conn, sa::SETTING_OFFERS_IN, Some(onoff(b)), &who.label(), t).map_err(db_err)?;
    }
    if let Some(b) = v.get("seatRequestsIn").and_then(Value::as_bool) {
        admin::set_setting(&conn, sa::SETTING_SEAT_REQUESTS_IN, Some(onoff(b)), &who.label(), t).map_err(db_err)?;
    }
    let mut ev = v.clone();
    if let Some(o) = ev.as_object_mut() {
        o.remove("confirmToken");
        if let Some(m) = &via {
            o.insert("via".into(), json!(m));
        }
    }
    store::record_event(&conn, &who.label(), "share_settings", None, None, None, ev);
    drop(conn);
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "share_assign"}));
    settings_show(who)
}

#[cfg(test)]
pub(crate) mod test_seams {
    use super::*;

    thread_local! {
        #[allow(clippy::type_complexity)]
        static FED: std::cell::RefCell<Option<Box<dyn FnMut(&str, &str, &Value) -> R<Value>>>> = const { std::cell::RefCell::new(None) };
        static SENT: std::cell::RefCell<Vec<(String, String, Value)>> = const { std::cell::RefCell::new(Vec::new()) };
        static MY_FP: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    /// This server's compute key fingerprint (two servers in one test).
    pub fn set_my_fp(fp: Option<&str>) {
        MY_FP.with(|x| *x.borrow_mut() = fp.map(str::to_string));
    }

    pub(super) fn my_fp() -> Option<String> {
        MY_FP.with(|x| x.borrow().clone())
    }

    /// Route sends through `f` (the other server, in process).
    #[allow(clippy::type_complexity)]
    pub fn set_fed(f: Option<Box<dyn FnMut(&str, &str, &Value) -> R<Value>>>) {
        FED.with(|x| *x.borrow_mut() = f);
    }

    pub fn take_sent() -> Vec<(String, String, Value)> {
        SENT.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    pub(super) fn fed_send(peer: &str, kind: &str, p: &Value) -> Option<R<Value>> {
        SENT.with(|s| s.borrow_mut().push((peer.to_string(), kind.to_string(), p.clone())));
        FED.with(|x| x.borrow_mut().as_mut().map(|f| f(peer, kind, p)))
    }

    pub(super) fn no_watch() -> bool {
        true
    }

    /// Forget the per-peer rate window (tests run many messages).
    pub fn reset_rate() {
        *RATE.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests;
