//! Compute join links (prd-compute-join-links-v1, 0.47.1): one reusable
//! link, one pasted line per machine, one approval card.
//!
//! Routes (listed in `compute_routes`, floors in `routes/policy/compute.rs`):
//! - `GET  /cli/compute/join-links`: the links (never a code) and the
//!   machines waiting for approval with what they reported. The owner, an
//!   Admin, or a manager agent ("Allow managing compute nodes").
//! - `POST /cli/compute/join-links/create`: the owner only. Every passport
//!   (a manager too) gets `owner_only`; an agent asks on the
//!   `compute.join-link.create` card ([`create_card`]). The code is in this
//!   answer only.
//! - `POST /cli/compute/join-links/revoke`: the owner, an Admin or a
//!   manager (it only tightens).
//! - `POST /cli/compute/nodes/approve`: the owner only; an agent asks on
//!   `compute.join.approve` ([`approve_card`]).
//! - `POST /cli/compute/nodes/reject`: the owner, an Admin or a manager
//!   (it only removes a machine that is still waiting).
//! - `GET  /cli/compute/join.sh` (Public): the installer script, this
//!   server's address filled in. No secret in it.
//! - `GET  /cli/compute/join/node?os=&arch=` (Public): the k2-node build
//!   for that platform, its release URL and the SHA-256 this server
//!   checked (`compute_admin::load_build`: the release signature with the
//!   root-helper key). Answers only while a live link exists, and checks a
//!   build once per (version, OS, CPU) (Steward S3).
//!
//! The enroll socket's side is [`take_for_enroll`] and [`joined`], called
//! from `compute_ws::serve_enroll`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use k2_core::compute::join_links::{self as jl, LinkRow, NewLink};
use k2_core::compute::proto::pairing;
use k2_core::compute::{self as compute, codes, store};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::compute_manage::Manager;
use crate::caller_who::{no, ws_handle, Who, R};
use crate::compute_routes::{admin_or_manager, json_body, need_owner, s};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

pub const LIST: &str = "/cli/compute/join-links";
pub const CREATE: &str = "/cli/compute/join-links/create";
pub const REVOKE: &str = "/cli/compute/join-links/revoke";
pub const APPROVE: &str = "/cli/compute/nodes/approve";
pub const REJECT: &str = "/cli/compute/nodes/reject";
pub const SCRIPT: &str = "/cli/compute/join.sh";
pub const NODE_BUILD: &str = "/cli/compute/join/node";

pub const ROUTES: &[&str] = &[LIST, CREATE, REVOKE, APPROVE, REJECT, SCRIPT, NODE_BUILD];
/// POST-only (the dispatcher's 405 guard, via `compute_routes::is_post_route`).
pub const POST_ROUTES: &[&str] = &[CREATE, REVOKE, APPROVE, REJECT];

/// The card an agent asks for a link with (and the one for approving).
pub const CREATE_CARD: &str = "compute.join-link.create";
pub const APPROVE_CARD: &str = "compute.join.approve";

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

/// The installer script (`scripts/node/join.sh`), served with this
/// server's address and names filled in.
const SCRIPT_TEXT: &str = include_str!("../../../scripts/node/join.sh");

pub(crate) fn handle(path: &str, who: &Who, body: &[u8], params: &HashMap<String, String>, mgr: Option<&Manager>) -> R<Value> {
    match path {
        LIST => list(who, mgr),
        CREATE => create(who, body),
        REVOKE => revoke(who, body, mgr),
        APPROVE => approve(who, body),
        REJECT => reject(who, body, mgr),
        NODE_BUILD => node_build(params),
        _ => Err(no("not_found", 404, "no such compute join route")),
    }
}

// ── the script and the build ─────────────────────────────────────────

/// The script with `server` filled in.
pub(crate) fn script_for(server: &str) -> String {
    SCRIPT_TEXT.replace("@@SERVER@@", server).replace("@@PRODUCT@@", PRODUCT_NAME).replace("@@CLI@@", CLI_NAME)
}

/// `GET /cli/compute/join.sh`.
pub(crate) fn script_response() -> CliResponse {
    CliResponse { status: "200 OK", content_type: "text/x-shellscript; charset=utf-8", body: script_for(&crate::compute_routes::controller_url(None)) }
}

/// The line a person pastes on a machine. It holds no code (Steward M1):
/// the script asks for it on the terminal with echo off, so the code is
/// never in a URL, an argv (`/proc/<pid>/cmdline`), sudo's log or the
/// shell's history. https only (`--proto '=https'`).
pub(crate) fn line_for(server: &str, home: jl::Home) -> String {
    let leave = if home == jl::Home::Leave { " -s -- --leave-homes" } else { "" };
    format!("curl -fsSL --proto '=https' '{server}{SCRIPT}' | sudo sh{leave}")
}

fn node_build(params: &HashMap<String, String>) -> R<Value> {
    let os = match params.get("os").map(|s| s.trim()) {
        Some("linux") => "linux",
        Some("macos") => "macos",
        other => return Err(no(codes::BAD_REQUEST, 400, format!("os is linux or macos (got {other:?})"))),
    };
    let arch = match params.get("arch").map(|s| s.trim()) {
        Some("x86_64") | Some("amd64") => "x86_64",
        Some("aarch64") | Some("arm64") => "aarch64",
        other => return Err(no(codes::BAD_REQUEST, 400, format!("arch is x86_64 or aarch64 (got {other:?})"))),
    };
    if os == "macos" && arch == "x86_64" {
        return Err(no("join_no_build", 409, "no k2-node build for Intel Macs; Macs with Apple silicon can join"));
    }
    // Public, so only while a link can be used (Steward S3).
    if !any_live_link() {
        return Err(no("join_no_link", 409, "this server has no live join link; ask the owner for a new one"));
    }
    let (version, sha256) = checked_build(os, arch)?;
    let asset = k2_root_proto::node_build::asset_name(os, arch);
    Ok(json!({"os": os, "arch": arch, "asset": asset, "version": version, "sha256": sha256, "url": crate::compute_admin::release_url(&asset, &version)}))
}

/// A live join link exists (not revoked, not expired, uses left).
fn any_live_link() -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    jl::live_count(&conn, compute::now()) > 0
}

/// The build checked for (OS, CPU) at this server's version, once: the
/// public lookup never re-reads, re-verifies or re-fetches the whole
/// binary per request (Steward S3). `(version, sha256)`.
static CHECKED: Mutex<Option<HashMap<(String, String, String), (String, String)>>> = Mutex::new(None);

pub(crate) fn checked_build(os: &str, arch: &str) -> R<(String, String)> {
    let key = (crate::compute_admin::server_version(), os.to_string(), arch.to_string());
    if let Some(hit) = CHECKED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&key).cloned()) {
        return Ok(hit);
    }
    let b = crate::compute_admin::load_build(os, arch).map_err(|r| no("join_no_build", 503, format!("this server can't offer a checked k2-node for {os}-{arch} right now: {}", r.hint)))?;
    let v = (b.version, b.sha256);
    CHECKED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, v.clone());
    Ok(v)
}

/// Tests: forget every checked build.
#[cfg(test)]
pub(crate) fn forget_checked_builds() {
    *CHECKED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

#[cfg(test)]
pub(crate) fn remember_checked_build(os: &str, arch: &str, version: &str, sha: &str) {
    let key = (crate::compute_admin::server_version(), os.to_string(), arch.to_string());
    CHECKED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, (version.to_string(), sha.to_string()));
}

// ── list ─────────────────────────────────────────────────────────────

/// One machine waiting for approval, with what it said about itself
/// (`says`: unverified) beside what this server saw.
pub(crate) fn pending_json(conn: &rusqlite::Connection, n: &store::NodeRow, show_sas: bool) -> Value {
    let u = jl::use_for_node(conn, &n.id);
    let link = jl::link_of(n.enrolled_by.as_deref()).and_then(|id| jl::get(conn, id));
    let now = compute::now();
    let asked = u.as_ref().and_then(|u| u.facts.get(ASKED_NAME).cloned());
    let mut v = json!({
        "id": n.id,
        "name": n.name,
        // The name the machine asked for, when the server changed it.
        "askedName": asked.filter(|a| a != &n.name),
        "fingerprint": n.fingerprint,
        "joinedAt": n.enrolled_at,
        "linkId": jl::link_of(n.enrolled_by.as_deref()),
        "linkLabel": link.as_ref().and_then(|l| l.label.clone()),
        "link": link.as_ref().map(|l| l.view(now)),
        "route": u.as_ref().map(|u| u.route.clone()),
        "nodeVersion": u.as_ref().and_then(|u| u.node_version.clone()),
        "says": u.as_ref().map(|u| { let mut f = u.facts.clone(); f.remove(ASKED_NAME); f }).unwrap_or_default(),
        // `name` is the server's rule applied to the machine's own claim
        // (its hostname): never verified.
        "verified": ["fingerprint", "joinedAt", "linkId", "route"],
        "unverified": ["name", "askedName", "says", "nodeVersion"],
    });
    if show_sas {
        v["sas"] = n.sas.as_deref().map(pairing::display_sas).into();
    }
    v
}

/// Machines that joined by a link and still wait.
fn pending_nodes(conn: &rusqlite::Connection) -> Vec<store::NodeRow> {
    store::list_nodes(conn, false).into_iter().filter(|n| n.state == "pending" && jl::link_of(n.enrolled_by.as_deref()).is_some()).collect()
}

/// Machines a pre-approved link approved that the owner hasn't confirmed
/// (Steward S4: limited until then).
fn unconfirmed_nodes(conn: &rusqlite::Connection) -> Vec<store::NodeRow> {
    store::list_nodes(conn, false).into_iter().filter(store::NodeRow::awaits_owner_confirm).collect()
}

fn list(who: &Who, mgr: Option<&Manager>) -> R<Value> {
    admin_or_manager(who, mgr)?;
    let now = compute::now();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let refused = refusals_since(&conn, now - 86_400);
    let links: Vec<Value> = jl::list(&conn)
        .iter()
        .filter_map(|l| {
            let uses = jl::uses_of_link(&conn, &l.id);
            let ended = l.ended_at(now, uses.iter().map(|u| u.joined_at).max());
            if ended.is_some_and(|e| now - e > jl::ENDED_SHOWN_SECS) {
                return None;
            }
            let mut v = l.view(now);
            v["endedAt"] = ended.into();
            v["refused"] = refused.get(&l.id).cloned().unwrap_or_default().into();
            Some(v)
        })
        .collect();
    let pending: Vec<Value> = pending_nodes(&conn).iter().map(|n| pending_json(&conn, n, who.is_owner())).collect();
    let unconfirmed: Vec<Value> = unconfirmed_nodes(&conn).iter().map(|n| pending_json(&conn, n, false)).collect();
    Ok(json!({
        "links": links,
        "pending": pending,
        // Taking jobs sent to them by name only, until the owner confirms.
        "unconfirmed": unconfirmed,
        "unconfirmedNote": UNCONFIRMED_WORDS,
        "throttledUntil": jl::throttled_until(),
        // Who is asking, as `revokedBy` / `createdBy` name people.
        "viewer": who.label(),
        "canCreate": who.is_owner(),
        "canApprove": who.is_owner(),
        "limits": {"liveLinks": jl::MAX_LIVE_LINKS, "pendingByLink": jl::MAX_PENDING_BY_LINK, "maxUses": jl::MAX_USES, "maxExpiresSecs": jl::MAX_TTL_SECS},
        "note": "what a machine says about itself (says) is unverified until you approve it and it attaches",
    }))
}

/// A join's own words about the name it asked for (kept beside the facts).
pub(crate) const ASKED_NAME: &str = "asked_name";

/// What a machine a pre-approved link approved may do until the owner
/// confirms it (Steward S4), in the words every surface uses.
pub(crate) const UNCONFIRMED_WORDS: &str =
    "Added by a pre-approved link: it runs jobs sent to it by name, but gets no secrets or git access meant for every machine, and no automatically placed jobs, until you confirm it.";

/// Per link, the joins it turned away since `since`, by reason:
/// `[{code, count, lastAt}]`, newest reason first.
fn refusals_since(conn: &rusqlite::Connection, since: i64) -> HashMap<String, Vec<Value>> {
    let mut by: HashMap<String, BTreeMap<String, (u64, i64)>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT at, detail_json FROM compute_events WHERE kind = 'join_refused' AND at >= ?1") else {
        return HashMap::new();
    };
    let rows = stmt.query_map(rusqlite::params![since], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
    for (at, d) in rows.into_iter().flatten().flatten() {
        let Ok(d) = serde_json::from_str::<Value>(&d) else { continue };
        let (Some(link), Some(code)) = (d["link"].as_str(), d["reason"].as_str()) else { continue };
        let e = by.entry(link.to_string()).or_default().entry(code.to_string()).or_insert((0, 0));
        e.0 += 1;
        e.1 = e.1.max(at);
    }
    by.into_iter()
        .map(|(link, codes)| {
            let mut v: Vec<(String, u64, i64)> = codes.into_iter().map(|(c, (n, at))| (c, n, at)).collect();
            v.sort_by(|a, b| b.2.cmp(&a.2));
            (link, v.into_iter().map(|(code, count, last)| json!({"code": code, "count": count, "lastAt": last})).collect())
        })
        .collect()
}

// ── create / revoke ──────────────────────────────────────────────────

fn new_link_from(v: &Value, allow_pre_approve: bool) -> R<NewLink> {
    let mut n = NewLink::default();
    if let Some(u) = v.get("uses") {
        let u = u.as_u64().ok_or_else(|| no(codes::BAD_REQUEST, 400, "uses is a number"))?;
        n.uses = u32::try_from(u).map_err(|_| no(codes::BAD_REQUEST, 400, format!("uses is 1 to {}", jl::MAX_USES)))?;
    }
    if let Some(e) = v.get("expires") {
        n.ttl_secs = match e {
            Value::Number(x) => x.as_i64().ok_or_else(|| no(codes::BAD_REQUEST, 400, "expires is seconds or 30m/24h/7d"))?,
            Value::String(t) => jl::parse_ttl(t).map_err(|m| no(codes::BAD_REQUEST, 400, m))?,
            _ => return Err(no(codes::BAD_REQUEST, 400, "expires is seconds or 30m/24h/7d")),
        };
    }
    n.label = s(v, "label").map(str::to_string);
    n.os = s(v, "os").map(str::to_string);
    if let Some(h) = s(v, "home") {
        n.home = jl::Home::parse(h).ok_or_else(|| no(codes::BAD_REQUEST, 400, "home is private or leave"))?;
    }
    if v.get("preApprove").and_then(Value::as_bool) == Some(true) {
        if !allow_pre_approve {
            return Err(no(codes::BAD_REQUEST, 400, "a pre-approved link is the owner's own choice, never on a card"));
        }
        n.pre_approve = true;
    }
    match v.get("autoApproveMax") {
        None | Some(Value::Null) => {}
        Some(m) => {
            let m = m.as_u64().ok_or_else(|| no(codes::BAD_REQUEST, 400, "autoApproveMax is a number"))?;
            n.auto_approve_max = Some(u32::try_from(m).unwrap_or(u32::MAX));
        }
    }
    jl::validate(&n).map_err(|m| no(codes::BAD_REQUEST, 400, m))?;
    Ok(n)
}

/// `owner_only`, in this verb's words.
fn owner_only_for(r: crate::caller_who::Refusal, what: &str) -> crate::caller_who::Refusal {
    if r.code != codes::OWNER_ONLY {
        return r;
    }
    crate::caller_who::Refusal { hint: format!("only the server's owner can {what}."), ..r }
}

fn create(who: &Who, body: &[u8]) -> R<Value> {
    // Never under "Allow managing compute nodes": a link lets machines
    // ask to receive this server's jobs. An agent asks on a card.
    need_owner(who).map_err(|r| owner_only_for(r, "make a join link"))?;
    let v = json_body(body)?;
    let n = new_link_from(&v, true)?;
    create_as(who, &n, s(&v, "via").unwrap_or("cli"), None)
}

/// The `compute.join-link.create` card's Allow: the same create as the
/// owner who tapped (never pre-approved), with the agent that asked
/// recorded beside it.
pub(crate) fn create_card(who: &Who, body: &[u8], asked_by: &str) -> R<Value> {
    need_owner(who)?;
    let v = json_body(body)?;
    let n = new_link_from(&v, false)?;
    create_as(who, &n, "permission-card", Some(asked_by))
}

fn create_as(who: &Who, n: &NewLink, via: &str, asked_by: Option<&str>) -> R<Value> {
    let key = compute::controller_key().map_err(|e| no("controller_key", 500, e))?;
    let pepper = jl::pepper().map_err(|e| no("controller_key", 500, e))?;
    let now = compute::now();
    let (code, row) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (code, row) = jl::create(&conn, &pepper, n, &who.label(), now).map_err(|m| {
            if m.contains("live already") {
                no("join_links_full", 409, m)
            } else {
                no(codes::BAD_REQUEST, 400, m)
            }
        })?;
        store::record_event(
            &conn,
            &who.label(),
            "join_link_create",
            None,
            None,
            None,
            json!({"id": row.id, "uses": row.uses, "expiresAt": row.expires_at, "label": row.label, "os": row.os,
                "preApprove": row.pre_approve, "autoApproveMax": row.auto_approve_max, "home": row.home, "via": if via == "settings" { "settings" } else if asked_by.is_some() { "permission-card" } else { "cli" }, "askedBy": asked_by}),
        );
        (code, row)
    };
    if let Some(a) = asked_by {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "compute-join-link-create",
            &who.label(),
            format!("link={} uses={} askedBy={a} via=permission-card", row.id, row.uses),
            "-",
            "-",
            "cli",
        ));
    }
    let enroll = pairing::EnrollString::new(&code, &key.fingerprint()).ok_or_else(|| no("internal", 500, "enroll string"))?.render();
    let server = crate::compute_routes::controller_url(None);
    let home = jl::Home::parse(&row.home).unwrap_or(jl::Home::Private);
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "join_links"}));
    Ok(json!({
        "link": row.view(now),
        "code": enroll,
        "line": line_for(&server, home),
        "codeNote": "The line holds no code: each machine asks for it (hidden as you paste). Headless: put it in a file only root can read and run the line with sudo K2_JOIN_CODE_FILE=<file> sh.",
        "server": server,
        "windows": "Windows machines and Intel Macs can’t join yet.",
        "shownOnce": true,
        "note": format!(
            "Shown once. Anyone with this line can ask to join until {} ({} use{}). {}",
            jl::fmt_day(row.expires_at),
            row.uses,
            if row.uses == 1 { "" } else { "s" },
            if let (true, Some(max)) = (row.pre_approve, row.auto_approve_max) {
                format!("This link is PRE-APPROVED for the first {max} machine{}: they take jobs sent to them by name at once (secrets for every machine and automatically placed jobs wait until you confirm them); the rest wait for your approval.", if max == 1 { "" } else { "s" })
            } else if row.pre_approve {
                "This link is PRE-APPROVED: machines that join take jobs sent to them by name at once; secrets for every machine and automatically placed jobs wait until you confirm them.".to_string()
            } else {
                format!("Machines wait for your approval: {CLI_NAME} compute node approve --all")
            }
        ),
    }))
}

fn revoke(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    admin_or_manager(who, mgr)?;
    let v = json_body(body)?;
    let id = s(&v, "id").ok_or_else(|| no(codes::BAD_REQUEST, 400, concat!("name the link: ", k2_core::cli_name!(), " compute join-link revoke <id>")))?;
    let by = mgr.map(|m| m.label.clone()).unwrap_or_else(|| who.label());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = jl::revoke(&conn, id, &by, compute::now()).map_err(|m| {
        if m.starts_with("no join link") {
            no("join_link_not_found", 404, m)
        } else {
            no("join_link_revoked", 409, m)
        }
    })?;
    store::record_event(&conn, &by, "join_link_revoke", None, None, None, json!({"id": row.id, "used": row.used, "uses": row.uses}));
    drop(conn);
    if let Some(m) = mgr {
        crate::compute_manage::audit(m, "join-link-revoke", &row.id, &[]);
    }
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "join_links"}));
    Ok(json!({"ok": true, "link": row.view(compute::now())}))
}

// ── approve / reject ─────────────────────────────────────────────────

/// The asked machines: `{nodes:[name|id…]}` or `{all:true, joinedBefore:
/// <unix secs>}`: every machine waiting (or waiting for the owner's
/// confirm) that joined at or before that time, so a machine that joins
/// after the person looked at the list is never approved with it
/// (Steward S5). `joinedBefore` is required with `all`.
fn asked_nodes(v: &Value) -> R<Vec<store::NodeRow>> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if v.get("all").and_then(Value::as_bool) == Some(true) {
        let before = v.get("joinedBefore").and_then(Value::as_i64).ok_or_else(|| {
            no(codes::BAD_REQUEST, 400, format!("all: true needs joinedBefore (the newest join you saw, unix seconds); {CLI_NAME} compute node approve --all lists them first"))
        })?;
        return Ok(pending_nodes(&conn).into_iter().chain(unconfirmed_nodes(&conn)).filter(|n| n.enrolled_at <= before).collect());
    }
    let list = v.get("nodes").and_then(Value::as_array).ok_or_else(|| no(codes::BAD_REQUEST, 400, "name the machines (nodes: [...]) or all: true"))?;
    if list.is_empty() {
        return Err(no(codes::BAD_REQUEST, 400, "name at least one machine"));
    }
    let mut out: Vec<store::NodeRow> = Vec::new();
    for t in list {
        let t = t.as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| no(codes::BAD_REQUEST, 400, "nodes is a list of names or ids"))?;
        let n = store::find_node(&conn, t)
            .filter(|n| n.state != "revoked")
            .ok_or_else(|| no(codes::NODE_NOT_FOUND, 404, format!("no compute machine '{t}' ({CLI_NAME} compute join-link list)")))?;
        if !out.iter().any(|x| x.id == n.id) {
            out.push(n);
        }
    }
    Ok(out)
}

fn approve(who: &Who, body: &[u8]) -> R<Value> {
    if let Err(r) = need_owner(who).map_err(|r| owner_only_for(r, "approve machines")) {
        // The machines it asked for, by name, so the refusal's card
        // (`compute.join.approve nodes=`) names exactly them.
        if r.code == codes::OWNER_ONLY {
            let names: Vec<String> = json_body(body).ok().and_then(|v| asked_nodes(&v).ok()).unwrap_or_default().into_iter().map(|n| n.name).collect();
            if !names.is_empty() {
                return Err(r.with("nodes", names.join(",")));
            }
        }
        return Err(r);
    }
    let v = json_body(body)?;
    let nodes = asked_nodes(&v)?;
    approve_as(who, &nodes, None)
}

/// The `compute.join.approve` card's Allow: the asked machines (pinned by
/// id), approved as the owner who tapped.
pub(crate) fn approve_card(who: &Who, node_ids: &[String], asked_by: &str) -> R<Value> {
    need_owner(who)?;
    let nodes = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        node_ids.iter().filter_map(|id| store::node_by_id(&conn, id)).collect::<Vec<_>>()
    };
    approve_as(who, &nodes, Some(asked_by))
}

/// [`not_approvable`]'s reason as a code for clients:
/// `approved` | `removed` | `one_time_code`.
pub(crate) fn skip_reason(n: &store::NodeRow) -> &'static str {
    match n.state.as_str() {
        _ if n.awaits_owner_confirm() => "unconfirmed",
        "revoked" => "removed",
        "pending" => "one_time_code",
        _ => "approved",
    }
}

/// Why a machine can't be approved by link approval, or `None`.
pub(crate) fn not_approvable(n: &store::NodeRow) -> Option<String> {
    // A pre-approved link's machine: approving it is the owner's confirm.
    if n.awaits_owner_confirm() {
        return None;
    }
    if n.state != "pending" {
        return Some(format!("{} is {} already", n.name, if n.state == "revoked" { "removed" } else { "approved" }));
    }
    if jl::link_of(n.enrolled_by.as_deref()).is_none() {
        return Some(format!(
            "{} was added with a one-time code: confirm it with the 6 digits it shows ({CLI_NAME} compute node confirm {} <code>)",
            n.name, n.name
        ));
    }
    None
}

fn approve_as(who: &Who, nodes: &[store::NodeRow], asked_by: Option<&str>) -> R<Value> {
    let by = who.label();
    let mut approved: Vec<String> = Vec::new();
    let mut approved_ids: Vec<String> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    let mut granted_all: Vec<String> = Vec::new();
    for n in nodes {
        // As it is now (approved or removed since the card drew).
        let n = &{
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::node_by_id(&conn, &n.id).unwrap_or_else(|| n.clone())
        };
        if let Some(why) = not_approvable(n) {
            skipped.push(json!({"id": n.id, "name": n.name, "node": n.name, "reason": skip_reason(n), "why": why}));
            continue;
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        if n.awaits_owner_confirm() {
            // Already active (a pre-approved link): the owner's confirm
            // lifts its limits; its grants are in place already.
            if let Err(e) = store::owner_confirm_node(&conn, &n.id, &by, compute::now()) {
                skipped.push(json!({"id": n.id, "name": n.name, "node": n.name, "reason": "error", "why": e}));
                continue;
            }
            store::record_event(&conn, &by, "join_confirm", Some(&n.id), None, None, json!({"name": n.name, "link": jl::link_of(n.enrolled_by.as_deref()), "via": if asked_by.is_some() { "permission-card" } else { "cli" }, "askedBy": asked_by}));
            approved.push(n.name.clone());
            approved_ids.push(n.id.clone());
            continue;
        }
        if let Err(e) = store::confirm_node(&conn, &n.id, &by, compute::now()) {
            skipped.push(json!({"id": n.id, "name": n.name, "node": n.name, "reason": "error", "why": e}));
            continue;
        }
        let link = jl::link_of(n.enrolled_by.as_deref()).map(str::to_string);
        store::record_event(&conn, &by, "confirm", Some(&n.id), None, None, json!({"name": n.name, "via": "join-link"}));
        store::record_event(
            &conn,
            &by,
            "join_approve",
            Some(&n.id),
            None,
            None,
            json!({"name": n.name, "link": link, "via": if asked_by.is_some() { "permission-card" } else { "cli" }, "askedBy": asked_by}),
        );
        jl::decide_use(&conn, &n.id, "approved", &by, compute::now());
        // Exactly what `node confirm` does after a good code: every agent
        // with compute on gets the machine, and every list that follows.
        let granted = compute::access::grant_new_node(&conn, &n.id, &by, compute::now()).map_err(|e| no("internal", 500, e))?;
        for ws in &granted {
            store::record_event(&conn, &by, "grant", Some(&n.id), Some(ws), None, json!({"auto": true}));
        }
        crate::compute_allow::follow_new_node(&conn, &n.id, &by);
        for g in granted {
            if !granted_all.contains(&g) {
                granted_all.push(g);
            }
        }
        approved.push(n.name.clone());
        approved_ids.push(n.id.clone());
    }
    if let Some(a) = asked_by {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "compute-join-approve",
            &by,
            format!("nodes={} askedBy={a} via=permission-card", approved.join(",")),
            "-",
            "-",
            "cli",
        ));
    }
    if !approved.is_empty() {
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "node_confirmed"}));
    }
    let handles: Vec<String> = granted_all.iter().map(|w| ws_handle(w)).collect();
    Ok(json!({"ok": true, "approved": approved, "approvedIds": approved_ids, "skipped": skipped, "autoGranted": handles}))
}

fn reject(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<Value> {
    admin_or_manager(who, mgr)?;
    let v = json_body(body)?;
    let nodes = asked_nodes(&v)?;
    // A reject usually means the line got out: optionally turn off the
    // links the rejected machines joined with, in the same call.
    let revoke_links = v.get("revokeLink").and_then(Value::as_bool) == Some(true);
    let by = mgr.map(|m| m.label.clone()).unwrap_or_else(|| who.label());
    let mut rejected = Vec::new();
    let mut rejected_ids: Vec<String> = Vec::new();
    let mut skipped = Vec::new();
    for n in &nodes {
        if let Some(why) = not_approvable(n) {
            skipped.push(json!({"id": n.id, "name": n.name, "node": n.name, "reason": skip_reason(n), "why": why}));
            continue;
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = store::revoke_node(&conn, &n.id, &by, compute::now()) {
            skipped.push(json!({"id": n.id, "name": n.name, "node": n.name, "reason": "error", "why": e}));
            continue;
        }
        jl::decide_use(&conn, &n.id, "rejected", &by, compute::now());
        store::record_event(&conn, &by, "join_reject", Some(&n.id), None, None, json!({"name": n.name, "link": jl::link_of(n.enrolled_by.as_deref())}));
        rejected.push(n.name.clone());
        rejected_ids.push(n.id.clone());
        drop(conn);
        if let Some(m) = mgr {
            crate::compute_manage::audit(m, "join-reject", &n.name, &[]);
        }
    }
    let mut revoked_links: Vec<String> = Vec::new();
    if revoke_links {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for n in nodes.iter().filter(|n| rejected_ids.contains(&n.id)) {
            let Some(id) = jl::link_of(n.enrolled_by.as_deref()) else { continue };
            if revoked_links.iter().any(|x| x == id) {
                continue;
            }
            if let Ok(row) = jl::revoke(&conn, id, &by, compute::now()) {
                store::record_event(&conn, &by, "join_link_revoke", None, None, None, json!({"id": row.id, "used": row.used, "uses": row.uses, "via": "reject"}));
                revoked_links.push(row.id);
            }
        }
    }
    if !rejected.is_empty() {
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "node_removed"}));
    }
    Ok(json!({"ok": true, "rejected": rejected, "rejectedIds": rejected_ids, "skipped": skipped, "revokedLinks": revoked_links}))
}

// ── the enroll socket ────────────────────────────────────────────────

/// A join by link, at the enroll socket.
pub(crate) enum LinkJoin {
    /// No link has this code: the caller tries the one-time code book.
    NotALink,
    /// The link matched but can't take this machine: `(code, message,
    /// the link's id)`.
    Refused(&'static str, String, String),
    /// One use taken: the name this machine gets, the link and the facts.
    /// `slot` holds this join's place under the waiting cap until dropped.
    Taken { name: String, link: LinkRow, facts: BTreeMap<String, String>, slot: InFlight },
}

/// Joins past their use but not yet a row: counted with the waiting
/// machines under [`jl::MAX_PENDING_BY_LINK`], so the cap holds while
/// several joins race (checked and taken under the database lock).
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// One join's place under the waiting cap, given up when dropped (after
/// its row is in, or when it fails).
pub(crate) struct InFlight(());

impl InFlight {
    fn take() -> InFlight {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        InFlight(())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Too many wrong codes recently from this source, or from everyone
/// (links and one-time codes together).
pub(crate) fn throttled(source: &str) -> bool {
    jl::throttled(source)
}

pub(crate) fn note_miss(source: &str) {
    jl::note_miss(source)
}

/// The throttle's key for one enroll connection: the client the K2 edge
/// reported for the tunnel, the socket's own peer otherwise. Never a
/// forwarded header (anyone can type one).
pub(crate) fn join_source(tunnel: bool, peer: Option<std::net::SocketAddr>) -> String {
    match (tunnel, peer) {
        (true, Some(p)) => match crate::client_ip::hop_client_ip(p) {
            Some(ip) => format!("relay:{ip}"),
            None => "relay:unknown".into(),
        },
        (true, None) => "relay:unknown".into(),
        (false, Some(p)) => format!("peer:{}", p.ip().to_canonical()),
        (false, None) => "peer:unknown".into(),
    }
}

/// A manager agent confirming a machine that joined by a link: refused
/// (it is the owner's to approve, digits or not; prd §5.2).
pub(crate) fn confirm_refusal(n: &store::NodeRow, mgr: Option<&Manager>) -> Option<crate::caller_who::Refusal> {
    (mgr.is_some() && jl::link_of(n.enrolled_by.as_deref()).is_some()).then(crate::compute_routes::owner_only)
}

/// Take one use of the link whose code this binding is, if any, and pick
/// the machine's name. Every refusal after the use was taken gives it
/// back.
pub(crate) fn take_for_enroll(binding: &str, proposed: &str, node_fp: &str, labels: &BTreeMap<String, String>) -> LinkJoin {
    let now = compute::now();
    let Ok(pepper) = jl::pepper() else {
        // No controller key, so no link can have been made.
        return LinkJoin::NotALink;
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let link = match jl::take_use(&conn, &pepper, binding, now) {
        None => return LinkJoin::NotALink,
        Some(Err(r)) => {
            // Which link turned it away (K2 Design G1): the same lookup.
            let id = jl::lookup(&conn, &pepper, binding).map(|l| l.id).unwrap_or_default();
            return LinkJoin::Refused(r.code(), r.message(), id);
        }
        Some(Ok(l)) => l,
    };
    let (_, mut facts) = jl::split_facts(labels);
    facts.insert(ASKED_NAME.to_string(), jl::asked_name(proposed));
    let give_back = |code: &'static str, msg: String| {
        jl::give_back(&conn, &link.id);
        LinkJoin::Refused(code, msg, link.id.clone())
    };
    if let (Some(want), Some(got)) = (link.os.as_deref(), facts.get("os")) {
        if want != got {
            return give_back("join_link_os", format!("this join link is for {} machines", jl::os_word(want)));
        }
    }
    // Every link, pre-approved too (past its cap a machine waits), and
    // joins in flight: checked and taken under this lock, so racing joins
    // can't pass the cap together.
    if jl::pending_by_link_count(&conn) + IN_FLIGHT.load(Ordering::SeqCst) >= jl::MAX_PENDING_BY_LINK {
        return give_back(
            "join_pending_full",
            format!("{} machines are waiting for approval; ask the owner to approve or remove some first", jl::MAX_PENDING_BY_LINK),
        );
    }
    let Some(name) = jl::pick_name(proposed, node_fp, |n| store::live_node_by_name(&conn, n).is_some()) else {
        return give_back("name_taken", "no free name for this machine; rename it or remove old machines".into());
    };
    LinkJoin::Taken { name, link, facts, slot: InFlight::take() }
}

/// The `compute::enroll::CodeEntry` a link join stands in for.
pub(crate) fn entry_for(binding: &str, name: &str, link: &LinkRow) -> compute::enroll::CodeEntry {
    compute::enroll::CodeEntry { binding: binding.to_string(), name: name.to_string(), minted_by: format!("{}{}", jl::ENROLLED_BY_PREFIX, link.id), expires_at: link.expires_at }
}

/// A join that couldn't finish after its use was taken.
pub(crate) fn give_back(link: &LinkRow) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    jl::give_back(&conn, &link.id);
}

/// After the pending row is in: the use row, the audit line, a
/// pre-approved link's approval, and the owner's notice. Returns the
/// node's state (`pending` or `active`).
pub(crate) fn joined(link: &LinkRow, node_id: &str, name: &str, facts: &BTreeMap<String, String>, route: &str, node_version: &str) -> &'static str {
    let by = format!("{}{}", jl::ENROLLED_BY_PREFIX, link.id);
    let now = compute::now();
    let state = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = jl::record_use(&conn, &link.id, node_id, name, facts, route, node_version, now) {
            k2_core::log_debug!("[compute] join use for {name}: {e}");
        }
        store::record_event(&conn, &by, "join_link_use", Some(node_id), None, None, json!({"name": name, "link": link.id, "route": route, "version": node_version, "facts": facts}));
        // A pre-approved link approves at once, up to its optional cap;
        // past the cap the machine waits like any other.
        if link.pre_approve && jl::take_auto_approve(&conn, &link.id) && store::confirm_node(&conn, node_id, &format!("{by} (pre-approved)"), now).is_ok() {
            let who = format!("{by} (pre-approved)");
            store::record_event(&conn, &who, "join_approve", Some(node_id), None, None, json!({"name": name, "link": link.id, "via": "pre-approved"}));
            jl::decide_use(&conn, node_id, "approved", &who, now);
            if let Ok(granted) = compute::access::grant_new_node(&conn, node_id, &who, now) {
                for ws in &granted {
                    store::record_event(&conn, &who, "grant", Some(node_id), Some(ws), None, json!({"auto": true}));
                }
            }
            crate::compute_allow::follow_new_node(&conn, node_id, &who);
            "active"
        } else {
            "pending"
        }
    };
    owner_notice(link, state);
    state
}

/// When each link last told the owner (one note per link per 10 minutes).
static NOTICED: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);
const NOTICE_EVERY_SECS: i64 = 600;

fn owner_notice(link: &LinkRow, state: &str) {
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "join_pending", "link": link.id}));
    let now = compute::now();
    {
        let mut g = NOTICED.lock().unwrap_or_else(|p| p.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        if m.get(&link.id).is_some_and(|t| now - t < NOTICE_EVERY_SECS) {
            return;
        }
        m.insert(link.id.clone(), now);
    }
    let (to, waiting) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (k2_core::compute::admin::setting(&conn, k2_core::compute::admin::ALERTS_TO), pending_nodes(&conn).len())
    };
    let Some(path) = to.and_then(|id| crate::caller_who::ws_by_id(&id)).map(|w| w.path) else { return };
    let label = link.label.as_deref().map(|l| format!(" '{l}'")).unwrap_or_default();
    let (title, text) = if state == "active" {
        (
            format!("A machine joined compute with the pre-approved link{label}"),
            format!("It takes jobs sent to it by name now. Secrets for every machine and automatically placed jobs wait until you confirm it: {CLI_NAME} compute node approve <name>. To remove it: {CLI_NAME} compute node remove <name>."),
        )
    } else {
        (
            format!("{waiting} machine{} want{} to join compute (link{label})", if waiting == 1 { "" } else { "s" }, if waiting == 1 { "s" } else { "" }),
            format!("Approve them on the Compute page, or: {CLI_NAME} compute node approve --all (or name them). Reject: {CLI_NAME} compute node reject <name>."),
        )
    };
    if let Err(e) = k2_core::inbox::compose(std::path::Path::new(&path), &title, &text, Some("normal"), Some("compute"), Some("compute")) {
        k2_core::log_debug!("[compute] join notice: {e}");
    }
}

#[cfg(test)]
#[path = "compute_join_links_tests.rs"]
mod tests;
