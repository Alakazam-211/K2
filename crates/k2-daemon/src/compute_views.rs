//! The compute views (prd-compute-easy-mode-0467 §9, Lane B): what
//! `nodes`, `status`, `info`, `queue`, `jobs`, `get` and `cancel` return.
//! Moved out of [`crate::compute_routes`] unchanged, so the submit and
//! placement work there and the record and view work here touch different
//! files. The route table, `Who` and the refusal helpers stay in
//! `compute_routes`.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use k2_core::compute::proto::frames::{Control, JobState};
use k2_core::compute::proto::pairing;
use k2_core::compute::proto::share as pshare;
use k2_core::compute::proto::tiers::Tier;
use k2_core::compute::share::{self, pending};
use k2_core::compute::{self as compute, codes, scheduler, store};

use crate::compute_manage::Manager;
use crate::caller_who::{no, ws_handle, Who, R};
use crate::compute_routes::{job_for, json_body, need_credential, no_workspace, passport_gate, resolve_node_for, s, sweep_retiring, ws_by_token_or_worktree};
use crate::compute_ws;
use k2_core::brand::CLI_NAME;
use k2_core::cli_name;

// ── nodes ────────────────────────────────────────────────────────────

fn node_json(n: &store::NodeRow, show_sas: bool) -> serde_json::Value {
    let (online, route, live_offer) = compute_ws::live_view(&n.id);
    let offer = live_offer.or_else(|| n.last_offer.clone());
    let (queued, held, running, pinned_only, health) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Node-queued jobs (a shared node's queue) count as queued, not
        // running: their rows stay `assigned` until the node starts them.
        let (node_queued, running): (Vec<_>, Vec<_>) = store::jobs_in_states(&conn, &n.id, store::ACTIVE_STATES).into_iter().partition(|r| r.node_queued);
        let here = store::jobs_in_states(&conn, &n.id, &["queued"]);
        (
            here.len() + node_queued.len(),
            here.iter().filter(|j| planned(j)).count(),
            running,
            k2_core::compute::pinned_only::is_on(&conn, &n.id),
            compute::admin::health(&conn, &n.id),
        )
    };
    let active = running.len();
    let mut v = serde_json::to_value(n).unwrap_or_default();
    // Only when on: the node takes only jobs that name it.
    if pinned_only {
        v["pinnedOnly"] = true.into();
    }
    v["online"] = online.into();
    v["liveRoute"] = route.into();
    // Whose each count is (CE-7): `running`/`queued` = this server's jobs
    // there (every workspace); `mine` (set by the caller that knows the
    // workspace) = that workspace's; `nodeRunning` = node-wide, from the
    // offer (other servers included); `nodeQueued` = node-wide queued, null
    // until a node reports it in its offer.
    v["queued"] = queued.into();
    // Of those, auto jobs held on this server that would go here now
    // (planned, not bound: they start on whichever fitting node frees).
    v["heldPlanned"] = held.into();
    v["running"] = active.into();
    v["nodeRunning"] = offer.as_ref().map(|o| o.running).into();
    v["nodeQueued"] = serde_json::Value::Null;
    // The node's room for every server (live offer only): its running
    // jobs, this server's and other servers' counts, and whether it is
    // full, so "running 0/3" in this server's share never reads as an idle
    // node. Counts only: other servers' jobs are never named.
    v["room"] = match offer.as_ref().filter(|_| online) {
        Some(o) => {
            let r = share::node_room(o, active as u32);
            serde_json::json!({"running": r.running, "parallelMax": o.parallel_max, "thisServer": r.this_server, "otherServers": r.other_servers, "full": r.full, "busy": r.busy()})
        }
        None => serde_json::Value::Null,
    };
    // 0.46.16: which of this server's jobs hold the node's reservation, so
    // a node with no free CPU and a live job never reads as stuck (other
    // servers' jobs are counted in `room`, never named).
    v["reservedBy"] = reserved_by_json(&running);
    // 0.46.16: processes of the job user that no live job owns, from the
    // node's last health report (≤ 15 min old). A report, never a kill.
    v["leftovers"] = leftovers_json(health.as_ref(), compute::now());
    // CE-8: idle CPU beside unreserved CPU ("8 idle, 0 unreserved").
    v["idleCpuMillis"] = idle_cpu_millis(&n.id, offer.as_ref()).into();
    // Protocol 7 (§4.3): what the node is, and its short column
    // (`ubuntu24.04-x86_64`; an older node: `linux-x86_64`).
    if let Some(h) = offer.as_ref().and_then(|o| o.host.as_ref()) {
        v["host"] = crate::compute_pkg::host_json(h);
        v["platform"] = h.short().into();
        v["rebootPending"] = h.reboot_required.into();
    } else {
        v["host"] = serde_json::Value::Null;
        v["platform"] = format!("{}-{}", n.os.as_deref().unwrap_or("?"), n.arch.as_deref().unwrap_or("?")).into();
    }
    if let Some(p) = offer.as_ref().and_then(|o| o.pkg.as_ref()) {
        v["packages"] = serde_json::json!({"manager": p.manager, "policy": p.policy().summary(), "openRequests": p.open_requests, "indexAgeSecs": p.index_age_secs});
    }
    if let Some(o) = offer {
        v["offer"] = serde_json::json!({
            "control": o.control.as_str(),
            "controlBy": o.control_by,
            "available": o.availability.ok,
            "unavailable": o.availability.reasons,
            "refusal": o.refusal,
            "caps": o.caps,
            "free": o.free,
            "parallelMax": o.parallel_max,
            "tools": o.tools,
            "slots": o.slots,
            "protocol": o.protocol,
            "features": o.features,
        });
    }
    if show_sas && n.state == "pending" {
        v["sas"] = n.sas.as_deref().map(pairing::display_sas).into();
    }
    // A machine that joined by a link and waits for approval: what it said
    // about itself (unverified) and what this server saw
    // (prd-compute-join-links-v1 §4.2).
    if n.state == "pending" && k2_core::compute::join_links::link_of(n.enrolled_by.as_deref()).is_some() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        v["join"] = crate::compute_join_links::pending_json(&conn, n, show_sas);
    }
    v["retiring"] = compute::access::retiring_at(&compute::access::retiring_path()).contains_key(&n.id).into();
    // 0.47.6: whether this server labels it `release` (its release builds
    // run there): the release's vitest shards avoid it. null when the
    // label couldn't be read (the shards avoid it then too).
    v["releaseNode"] = match k2_core::db::read(|conn| compute::server_labels::get(conn, &n.id)) {
        Ok(l) => l.contains(crate::compute_displace::RELEASE_LABEL).into(),
        Err(_) => serde_json::Value::Null,
    };
    if let Some(u) = crate::compute_place::set_aside_until(&n.id, compute::now()) {
        // Infra failures in a row: `--any` skips it until then.
        v["setAsideUntil"] = u.into();
        // GH#88: why (`node_selfcheck`: its job sandbox fails its own check).
        v["setAsideWhy"] = crate::compute_place::set_aside_why(&n.id, compute::now()).into();
    }
    // Node sharing (protocol 3): only for shared nodes and tenants, so a
    // solo node's JSON is unchanged.
    if let Some(s) = share_json(n) {
        v["share"] = s;
        v["role"] = n.role.clone().into();
    }
    v
}

/// This server's jobs holding a node's reservation (assigned, preparing,
/// running, finishing; not one the node still queues): id, state, when it
/// started and what it reserved.
pub(crate) fn reserved_by_json(running: &[store::JobRow]) -> serde_json::Value {
    let mut rows: Vec<&store::JobRow> = running.iter().filter(|r| !r.node_queued).collect();
    rows.sort_by_key(|r| (r.started_at.or(r.assigned_at).unwrap_or(r.created_at), r.id.clone()));
    rows.iter()
        .map(|r| {
            // The plan's own limits (what the node reserved), read as JSON so
            // a plan this build can't fully parse still says them.
            let limits = serde_json::from_str::<serde_json::Value>(&r.plan_json).ok().map(|v| v["limits"].clone()).unwrap_or_default();
            serde_json::json!({
                "job": r.id,
                "short": compute::message::short(&r.id),
                "state": r.state,
                "startedAt": r.started_at,
                "createdAt": r.created_at,
                "cpuMillis": limits["cpu_millis"].as_u64(),
                "memBytes": limits["mem_bytes"].as_u64(),
            })
        })
        .collect::<Vec<_>>()
        .into()
}

/// The leftover check of a node's last health report, when it is fresh
/// (≤ 15 min) and the node runs the check: `{count, procs, at}`, else null.
pub(crate) fn leftovers_json(health: Option<&(i64, k2_core::compute::proto::health::Health)>, now: i64) -> serde_json::Value {
    match health {
        Some((at, h)) if now - at <= 900 => match &h.leftovers {
            Some(l) => serde_json::json!({"count": l.count, "procs": l.procs, "at": at}),
            None => serde_json::Value::Null,
        },
        _ => serde_json::Value::Null,
    }
}

/// CE-8: CPU the OS sees idle on a node: its cores minus the 1-minute load
/// from the last health frame (no older than 15 min), within K2's CPU cap.
/// `None` when unknown.
pub(crate) fn idle_cpu_millis(node_id: &str, offer: Option<&k2_core::compute::proto::frames::Offer>) -> Option<u64> {
    let health = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        compute::admin::health(&conn, node_id)
    };
    let (at, h) = health?;
    if compute::now() - at > 900 {
        return None;
    }
    let load1 = h.load_milli?[0];
    let idle = (h.cores * 1000).saturating_sub(load1);
    Some(match offer.map(|o| o.caps.cpu_millis).filter(|c| *c > 0) {
        Some(cap) => idle.min(cap),
        None => idle,
    })
}

/// This workspace's jobs on a node (CE-7 `mine`): started, and waiting
/// (here or in the node's queue).
fn mine_counts(node_id: &str, ws: &str) -> serde_json::Value {
    let (active, queued) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (store::jobs_in_states(&conn, node_id, store::ACTIVE_STATES), store::jobs_in_states(&conn, node_id, &["queued"]))
    };
    let running = active.iter().filter(|r| r.workspace_id == ws && !r.node_queued).count();
    let waiting = active.iter().filter(|r| r.workspace_id == ws && r.node_queued).count() + queued.iter().filter(|r| r.workspace_id == ws).count();
    serde_json::json!({"running": running, "queued": waiting})
}

/// What `nodes`/`info` show about a shared node (§4.2, §9): who shares it,
/// how many servers, the end date and this server's share.
fn share_json(n: &store::NodeRow) -> Option<serde_json::Value> {
    if !n.shared && !n.is_tenant() {
        return None;
    }
    let v = n.share.as_ref();
    let now = compute::now();
    let expires_at = v.and_then(|v| v.expires_in_secs).zip(n.share_at).map(|(left, at)| at + left);
    Some(serde_json::json!({
        "shared": n.shared,
        "role": n.role,
        "ownerLabel": n.owner_label,
        // The node says this server owns it now; only the owner's
        // take-over makes it so (MT36, `k2 compute node take-owner`).
        "ownerClaim": n.owner_claim(),
        "servers": v.map(|v| v.servers),
        "state": v.map(|v| v.state.as_str()),
        "expiresAt": expires_at,
        "expiresInSecs": expires_at.map(|e| (e - now).max(0)),
        "limits": v.map(|v| &v.limits),
        "running": v.map(|v| v.running),
        "queued": v.map(|v| v.queued),
        "cpuSecsToday": v.map(|v| v.cpu_secs_today),
        "line": v.map(|v| share::share_line_on(v, n.os.as_deref() == Some("macos"), share::no_lan_proxy(n.last_offer.as_ref()))),
        // §14: the node's clock against this server's, only when worth
        // showing (order and ETAs never use it).
        "skewSecs": v.and_then(|v| v.skew_secs).filter(|s| s.abs() > pshare::SKEW_SHOW_SECS),
        // Job tiers (T7): does this server's Priority count there? null =
        // a node older than 0.46.5 doesn't say.
        "priority": v.and_then(|v| v.priority),
        "at": n.share_at,
    }))
}

/// `{ci, priority, normal}` counts, every tier present (0 when none).
fn tier_counts(m: &BTreeMap<String, i64>) -> serde_json::Value {
    serde_json::json!({
        "ci": m.get("ci").copied().unwrap_or(0),
        "priority": m.get("priority").copied().unwrap_or(0),
        "normal": m.get("normal").copied().unwrap_or(0),
        "batch": m.get("batch").copied().unwrap_or(0),
    })
}

/// The Priority holders on this server: `[{submitter, workspace, jobs}]`.
fn critical_path_json() -> serde_json::Value {
    let holders = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::priority_holders(&conn)
    };
    holders
        .into_iter()
        .map(|h| serde_json::json!({"submitter": h.submitter, "workspace": ws_handle(&h.workspace_id), "jobs": h.jobs}))
        .collect::<Vec<_>>()
        .into()
}

pub(crate) fn granted_node_ids(ws: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::grants(&conn, None, Some(ws)).into_iter().map(|g| g.node_id).collect()
}

/// 0.47.6: `nodes --workspace WS` (the CLI sends `strict=1` with a
/// workspace the caller named, never with its checkout's): an empty one is
/// 400; for an agent, any workspace but its own is 403 (one that doesn't
/// exist too, and no folder is looked at: as `target_ws`); for a person,
/// one that doesn't resolve is 404 `workspace_not_found`. Without `strict` a
/// workspace that doesn't resolve is ignored, as before, so `nodes` works
/// from any folder. The named workspace's id, or `None`.
fn strict_workspace(params: &HashMap<String, String>, gate: Option<&str>) -> R<Option<String>> {
    if !params.get("strict").is_some_and(|s| s == "1" || s == "true") {
        return Ok(None);
    }
    let t = params.get("workspace").map(|s| s.trim()).filter(|s| !s.is_empty());
    let t = t.ok_or_else(|| no(codes::BAD_REQUEST, 400, "--workspace is empty: name a workspace"))?;
    if let Some(own) = gate {
        return match crate::caller_who::ws_by_token(t) {
            Some(w) if w.id == own => Ok(Some(w.id)),
            _ => Err(no("forbidden", 403, "an agent sees only its own workspace's grants; name none, or your own")),
        };
    }
    Ok(Some(ws_by_token_or_worktree(t).ok_or_else(|| no_workspace(t))?.id))
}

pub(crate) fn nodes_list(who: &Who, params: &HashMap<String, String>, mgr: Option<&Manager>) -> R<serde_json::Value> {
    need_credential(who)?;
    // A manager sees every node (it adds, confirms and retires them).
    let gate = if mgr.is_some() { None } else { passport_gate(who)? };
    let named = strict_workspace(params, gate.as_deref())?;
    sweep_retiring();
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_nodes(&conn, false)
    };
    let (rows, ws): (Vec<_>, Option<String>) = match gate {
        Some(ws) => {
            let ids = granted_node_ids(&ws);
            (rows.into_iter().filter(|n| n.state == "active" && ids.contains(&n.id)).collect(), Some(ws))
        }
        // The owner may name a workspace (the CLI sends its checkout) to see
        // that workspace's grant on each node. One that doesn't resolve is
        // ignored, never a 404, so `nodes` works from anywhere.
        None => {
            let ws = named.or_else(|| {
                params
                    .get("workspace")
                    .map(String::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .and_then(ws_by_token_or_worktree)
                    .map(|w| w.id)
            });
            (rows, ws)
        }
    };
    let show_sas = who.is_owner();
    // `k2 compute status`: per node what the controller already knows.
    let detail = params.get("detail").is_some_and(|d| d == "1" || d == "true");
    // The workspace's node list (0.46.8): `allowed` on each node only
    // when it has one.
    let permit = ws.as_deref().map(|w| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::compute::allow::permit(&conn, w)
    });
    let nodes: Vec<_> = rows
        .iter()
        .map(|n| {
            let mut v = node_json(n, show_sas);
            if let Some(ws) = &ws {
                v["mine"] = mine_counts(&n.id, ws);
                let db = k2_core::db::shared();
                let conn = db.lock();
                v["grant"] = serde_json::to_value(store::grant(&conn, &n.id, ws)).unwrap_or_default();
            }
            if let Some(p) = permit.as_ref().filter(|p| !p.is_any()) {
                v["allowed"] = p.allows(&n.id).into();
            }
            // This server's jobs waiting there, by tier (counts only).
            v["queueTiers"] = tier_counts(&{
                let db = k2_core::db::shared();
                let conn = db.lock();
                store::queued_tiers(&conn, &n.id)
            });
            if detail {
                v["status"] = node_status(who, n);
            }
            // §5.13: the node's update and its place in a rollout (this
            // server's own nodes; a tenant node updates from its owner).
            if !n.is_tenant() {
                let u = crate::compute_rollout::node_view(&n.id);
                v["update"] = u["update"].clone();
                v["rollout"] = u["rollout"].clone();
            }
            v
        })
        .collect();
    let codes: Vec<serde_json::Value> = if who.is_owner() || mgr.is_some() {
        compute::enroll::pending().into_iter().map(|(name, exp)| serde_json::json!({"name": name, "expiresAt": exp})).collect()
    } else {
        Vec::new()
    };
    // `ticketSupported`: this server trusts a one-click ticket key, so a
    // machine on the same Connect account can join it without a code.
    let mut out = serde_json::json!({
        "nodes": nodes,
        "waitingCodes": codes,
        "controller": compute_ws::controller_label(),
        // This server's full controller key: what the person checks before
        // approving a node's move to this server (servers.owner, review F5).
        "controllerFp": compute::controller_key().ok().map(|k| k.fingerprint()),
        "ticketSupported": compute::ticket::supported(),
        // Who is on the critical path on this server (§3.5): a coordinator
        // sees it before choosing. Empty when nobody uses Priority.
        "criticalPath": critical_path_json(),
    });
    // The named workspace's node list: names, or null (no list).
    if let Some(w) = &ws {
        out["allowNodes"] = crate::compute_allow::names_of(w).map(serde_json::Value::from).unwrap_or_default();
        out["allowNodesWorkspace"] = crate::caller_who::ws_handle(w).into();
        // 0.46.18: whether a node newly added to this server joins it.
        if out["allowNodes"].is_array() {
            let db = k2_core::db::shared();
            let conn = db.lock();
            out["allowNodesFixed"] = k2_core::compute::allow::is_fixed(&conn, w).into();
        }
    }
    if detail {
        // 0.46.18: runs ended for CI jobs in the last 24 h, and the minutes lost.
        out["displacement"] = crate::compute_displace::counter(compute::now());
        out["controllerMachine"] = controller_machine();
        out["notYet"] = "hand-run lock files (sew-ci, k2-release, runner) with holder and age, build-cache size against its cap, \
            and pinned long-runners need node reporting, which nodes don't send yet. Locks a node already refuses \
            on show as waiting: foreign_lock."
            .into();
    }
    Ok(out)
}

/// What `status` shows for one node, from what the controller already has:
/// the live offer (control, the node-wide refusal such as a foreign lock,
/// free CPU/memory under the caps, free disk), the last health frame (load,
/// disks), the cached policy (disk floor) and the job table.
fn node_status(who: &Who, n: &store::NodeRow) -> serde_json::Value {
    let now = compute::now();
    let (online, route, live) = compute_ws::live_view(&n.id);
    let offer = live.or_else(|| n.last_offer.clone());
    let decision = compute_ws::decision_for(&n.id);
    let (active, queued, health, cols) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (
            store::jobs_in_states(&conn, &n.id, store::ACTIVE_STATES),
            store::jobs_in_states(&conn, &n.id, &["queued"]),
            compute::admin::health(&conn, &n.id),
            compute::admin::admin_cols(&conn, &n.id),
        )
    };
    let viewer = who.passport();
    // A shared node's queued jobs stay `assigned` here (reason
    // `node_queued`): they wait in the node's own queue, so they're
    // queued, not running (0.46.6: `status` showed "run 6/3" on a node
    // running 2). The node's queue first, in its order, then this server's.
    let (node_queued, active): (Vec<_>, Vec<_>) = active.into_iter().partition(|r| r.node_queued);
    let running: Vec<serde_json::Value> = active.iter().map(|r| job_entry(viewer, r, &decision, now)).collect();
    let mut waiting_jobs: Vec<((u8, usize), serde_json::Value)> = node_queued
        .iter()
        .map(|r| ((0, r.node_pos.map(|p| p.max(0) as usize).unwrap_or(usize::MAX)), job_entry(viewer, r, &decision, now)))
        .chain(queued.iter().map(|r| ((1, decision.waiting.get(&r.id).map(|(p, _)| *p).unwrap_or(usize::MAX)), job_entry(viewer, r, &decision, now))))
        .collect();
    waiting_jobs.sort_by_key(|(p, _)| *p);
    let state = if n.state == "pending" {
        "pending".to_string()
    } else if !online {
        "offline".to_string()
    } else {
        match offer.as_ref().map(|o| o.control) {
            Some(c) if c != Control::Active => c.as_str().to_string(),
            _ => format!("online/{}", route.unwrap_or("?")),
        }
    };
    let gib = 1u64 << 30;
    let home_disk = health.as_ref().and_then(|(_, h)| h.disks.iter().find(|d| d.name == "node_home").or_else(|| h.disks.first()).cloned());
    let policy_floor = cols.policy.as_ref().and_then(|p| p.get("disk_floor_gb")).and_then(|g| g.as_u64()).map(|g| g * gib);
    let (floor, floor_from) = match (policy_floor, &home_disk) {
        (Some(f), _) => (Some(f), Some("policy")),
        // The node's own default: max(10% of its disk, 30 GB).
        (None, Some(d)) if d.total_bytes > 0 => (Some((d.total_bytes / 10 / gib).max(30) * gib), Some("default")),
        _ => (None, None),
    };
    let disk_free = offer.as_ref().map(|o| o.free.disk_free_bytes).or(home_disk.as_ref().map(|d| d.free_bytes));
    serde_json::json!({
        "state": state,
        "controllerPause": n.controller_pause,
        "waiting": offer.as_ref().and_then(|o| o.refusal.as_ref()).map(|r| serde_json::json!({"code": r.code, "message": r.message})),
        "unavailable": offer.as_ref().filter(|o| !o.availability.ok).map(|o| o.availability.reasons.clone()),
        "disk": {
            "freeBytes": disk_free,
            "floorBytes": floor,
            "floorFrom": floor_from,
            "belowFloor": match (disk_free, floor) { (Some(f), Some(fl)) => Some(f < fl), _ => None },
        },
        "free": offer.as_ref().map(|o| serde_json::json!({"cpuMillis": o.free.cpu_millis, "memBytes": o.free.mem_bytes})),
        "caps": offer.as_ref().map(|o| serde_json::json!({"cpuMillis": o.caps.cpu_millis, "memBytes": o.caps.mem_bytes, "hard": o.caps.hard})),
        "parallelMax": offer.as_ref().map(|o| o.parallel_max),
        "load": health.as_ref().and_then(|(_, h)| h.load_milli).map(|l| l.map(|x| x as f64 / 1000.0)),
        // CE-8: idle CPU (cores minus load) beside `free` (unreserved).
        "idleCpuMillis": idle_cpu_millis(&n.id, offer.as_ref()),
        "memAvailableBytes": health.as_ref().and_then(|(_, h)| h.mem_available_bytes),
        "healthAt": health.as_ref().map(|(at, _)| *at),
        "running": running,
        "queued": waiting_jobs.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    })
}

/// The controller machine's own row for `status`: free disk on the home
/// volume and, on macOS, how many Time Machine local snapshots hold space
/// (`tmutil listlocalsnapshots /`).
fn controller_machine() -> serde_json::Value {
    let home = k2_core::paths::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"));
    let hw = compute::advertise::probe(&home);
    let mut v = serde_json::json!({
        "name": compute_ws::controller_label(),
        "diskFreeBytes": hw.disk_free_bytes,
        "diskTotalBytes": hw.disk_total_bytes,
        // 0.46.17: fetched artifacts and job blobs here, and the rule.
        "store": crate::compute_retention::summary(),
    });
    if cfg!(target_os = "macos") {
        match k2_core::bg_proc::command("tmutil").args(["listlocalsnapshots", "/"]).stdin(std::process::Stdio::null()).output() {
            Ok(o) if o.status.success() => {
                let n = String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.contains("com.apple.TimeMachine")).count();
                v["tmLocalSnapshots"] = n.into();
            }
            Ok(o) => v["tmLocalSnapshotsError"] = String::from_utf8_lossy(&o.stderr).trim().chars().take(200).collect::<String>().into(),
            Err(e) => v["tmLocalSnapshotsError"] = e.to_string().into(),
        }
    }
    v
}

pub(crate) fn node_visible(who: &Who, n: &store::NodeRow) -> R<()> {
    if let Some(ws) = passport_gate(who)? {
        if n.state != "active" || !granted_node_ids(&ws).contains(&n.id) {
            return Err(no(codes::NODE_NOT_FOUND, 404, format!("no compute node '{}' is granted to this workspace", n.name)));
        }
    }
    Ok(())
}

pub(crate) fn node_info(who: &Who, params: &HashMap<String, String>, mgr: Option<&Manager>) -> R<serde_json::Value> {
    need_credential(who)?;
    let n = resolve_node_for(who, params.get("node").map(String::as_str), who.passport().map(|(ws, _)| ws))?;
    if mgr.is_none() {
        node_visible(who, &n)?;
    }
    let mut v = node_json(&n, who.is_owner());
    if let Some((ws, _)) = who.passport() {
        v["mine"] = mine_counts(&n.id, ws);
    }
    let (grants, jobs) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let ws = who.passport().map(|(w, _)| w.to_string());
        // A manager sees every grant on the node; jobs stay its own.
        let grants = store::grants(&conn, Some(&n.id), if mgr.is_some() { None } else { ws.as_deref() });
        let jobs = store::list_jobs(&conn, &store::JobFilter { node_id: Some(&n.id), workspace_id: ws.as_deref(), limit: 10, ..Default::default() });
        (grants, jobs)
    };
    v["grants"] = serde_json::to_value(grants).unwrap_or_default();
    v["recentJobs"] = jobs.iter().map(job_summary).collect::<Vec<_>>().into();
    Ok(v)
}

// ── jobs ─────────────────────────────────────────────────────────────

/// An auto job queued on this server (not in a node's own queue): its
/// node is planned, not bound.
pub(crate) fn planned(j: &store::JobRow) -> bool {
    j.ctl.any.is_some() && j.state == "queued" && !j.node_queued && j.ctl.shards.is_empty()
}

pub(crate) fn job_summary(j: &store::JobRow) -> serde_json::Value {
    let node = k2_core::db::read(|conn| store::node_by_id(conn, &j.node_id).map(|n| n.name));
    let mut v = serde_json::to_value(j).unwrap_or_default();
    v["short"] = compute::message::short(&j.id).into();
    v["workspace"] = ws_handle(&j.workspace_id).into();
    // One state everywhere (CE-A7): `result.state` uses the same helper.
    v["state"] = compute::result::shown_state(j).into();
    if j.node_queued {
        // In a shared node's queue: shown as queued, at the node's place.
        v["nodeQueued"] = true.into();
        v["class"] = j.class.clone().into();
        v["queue"] = node_queue_json(j, node.as_deref());
    }
    // CE-9: the job's own tag, who sent it, and an owner-token mark.
    v["tag"] = j.ctl.tag.clone().into();
    // 0.47.6: who cancelled it and why (every view of the job: get, logs,
    // jobs, wait), only once it is cancelled or being cancelled.
    if let Some(c) = compute::cancel_info::view(j) {
        v["cancelledBy"] = c;
    }
    // `--for <version>` (0.46.18), only when the job says one.
    if let Some(f) = &j.ctl.for_version {
        v["forVersion"] = f.clone().into();
    }
    // 0.46.8: pinned (a node named: it never moves on its own; k2 compute
    // move <id> --auto releases it) or auto (K2 may move it while queued).
    v["pinned"] = (j.ctl.any.is_none() && j.ctl.shards.is_empty()).into();
    // An auto job: the nodes it `--avoid`s, as its workspace may see them.
    // The raw filter (`ctl.any.avoid`) keeps nodes the workspace isn't
    // granted, silently: only its own nodes' ids are shown there.
    if let Some(f) = j.ctl.any.as_ref() {
        v["avoid"] = crate::compute_move::avoid_shown(f, &j.workspace_id).into();
        let mine = granted_node_ids(&j.workspace_id);
        if let Some(raw) = v.pointer_mut("/ctl/any/avoid") {
            *raw = f.avoid.iter().filter(|id| mine.contains(id)).cloned().collect::<Vec<_>>().into();
        }
    }
    // A waiting job explains whether K2 may move it, and how its last
    // tries went (bounces, next try).
    if let Some(m) = crate::compute_place::move_state_json(j, compute::now()) {
        v["move"] = m;
    }
    v["submittedBy"] = compute::result::submitted_by(j).into();
    v["via"] = compute::result::via(j).into();
    // 0.46.18: each time a CI job displaced it, and its line now (queued
    // again, being ended, or a CI job's displacement).
    if !j.ctl.displaced.is_empty() {
        v["displaced"] = crate::compute_displace::shown(j);
    }
    if let Some(w) = crate::compute_displace::line(j, compute::now()) {
        v["displacement"] = w.into();
    }
    // CE-9: the commit chosen at submit, so a sourced job never shows a
    // null commit before the node reports what ran (`srcCommit`).
    v["submitCommit"] = j.plan().and_then(|p| p.src.map(|s| s.commit)).or_else(|| j.src_commit.clone()).into();
    // CE-7: the stable wait (a server-queued job's is completed by
    // [`with_queue`], which knows the scheduler's place).
    v["wait"] = wait_json(j, v.get("queue"), node.as_deref());
    v["node"] = node.into();
    // Where it was placed and why (prd-compute-auto-placement-v1 §7).
    if let Some(p) = j.ctl.placement.as_ref() {
        v["placement"] = serde_json::to_value(p).unwrap_or_default();
    }
    // Secret-env (SE8): the env names the job gets from the vault. Names
    // only; absent for every other job, so their JSON is unchanged.
    let secrets = crate::compute_secrets::job_secret_names(j);
    if !secrets.is_empty() {
        v["secrets"] = secrets.into();
    }
    // An auto job waiting on this server: `node` is only where it would go
    // now (it starts on whichever fitting node frees first), never a
    // binding. The CLIs say "planned: <node>" (the Gardener 11-24).
    if planned(j) {
        v["planned"] = true.into();
    }
    // Its expected run time and where it came from (design-compute-
    // duration-aware-queue-v1); a finished run: the time it took and the
    // `--expect` to pass next time. Absent on jobs stored before.
    let expected = compute::estimate::shown(j.est_secs.filter(|e| *e > 0), &j.ctl, scheduler::AVG_EST_SECS);
    if !expected.is_null() {
        v["expected"] = expected;
    }
    if j.state == "done" {
        if let Some(secs) = j.started_at.zip(j.ended_at).map(|(s, e)| e - s) {
            v["took"] = compute::estimate::took_words(secs).into();
            v["nextExpect"] = format!("--expect {}", compute::estimate::expect_flag(secs)).into();
        }
    }
    v
}

/// The queue line of a job waiting in a shared node's queue (§4.2):
/// `queued on rig2-mac, position 2, ETA ~6m (fair share: …)`.
fn node_queue_json(j: &store::JobRow, node: Option<&str>) -> serde_json::Value {
    let node = node.unwrap_or("the node");
    // "2 of 5" (prd-compute-job-tiers-v2 L6, T26): the node's place; a node
    // older than 0.46.6 sends no total.
    let place = match (j.node_pos, j.node_of) {
        (Some(p), Some(m)) => format!(": {p} of {m}"),
        (Some(p), None) => format!(", position {p}"),
        _ => String::new(),
    };
    let eta = j.node_eta_secs.map(|e| format!(", ETA {}", share::human_eta(e.max(0) as u64))).unwrap_or_default();
    let words = j.node_blocked_by.as_deref().map(|b| share::wait_words(b, &node_wait_facts(j)));
    let passes = j.node_blocked_by.as_deref().is_some_and(pshare::blocked::lets_others_pass);
    let why = words.as_deref().map(|w| format!(" — {w}{}", if passes { "; jobs behind it may start first" } else { "" })).unwrap_or_default();
    let reason = match j.reason.as_deref() {
        Some(r) if pending::any(Some(r)) || r == "cancel_requested" => r.to_string(),
        _ => pshare::codes::NODE_QUEUED.to_string(),
    };
    let line = format!("queued on {node}{place}{eta}{why}");
    let mut q = serde_json::json!({
        "onNode": true,
        "where": "node",
        "position": j.node_pos,
        "of": j.node_of,
        "etaSecs": j.node_eta_secs,
        "etaP90Secs": j.node_eta_p90_secs,
        "blockedBy": j.node_blocked_by,
        "waitReason": j.node_blocked_by,
        "waitWords": words,
        "holdsQueue": !passes,
        "reason": reason,
        "message": line,
        "line": line,
        "seenAt": j.node_seen_at,
    });
    // 0.46.18: displaced and queued again, or a CI job's displacement.
    crate::compute_displace::decorate(j, &mut q);
    q
}

/// The numbers behind a node-queued job's wait (L6): its ask, the node's
/// free room from its live offer, this workspace's and this server's
/// running jobs there and their caps.
fn node_wait_facts(j: &store::JobRow) -> share::WaitFacts {
    let plan = j.plan();
    let offer = compute_ws::live_view(&j.node_id).2;
    let active = k2_core::db::read(|conn| store::jobs_in_states(conn, &j.node_id, store::ACTIVE_STATES));
    let started: Vec<&store::JobRow> = active.iter().filter(|r| !r.node_queued).collect();
    share::WaitFacts {
        asks_cpu_millis: plan.as_ref().and_then(|p| p.limits.cpu_millis),
        asks_mem_bytes: plan.as_ref().and_then(|p| p.limits.mem_bytes),
        free_cpu_millis: offer.as_ref().map(|o| o.free.cpu_millis),
        free_mem_bytes: offer.as_ref().map(|o| o.free.mem_bytes),
        cap_cpu_millis: offer.as_ref().map(|o| o.caps.cpu_millis),
        cap_mem_bytes: offer.as_ref().map(|o| o.caps.mem_bytes),
        running: offer.as_ref().map(|o| o.running),
        parallel: offer.as_ref().map(|o| o.parallel_max),
        ws_running: Some(started.iter().filter(|r| r.workspace_id == j.workspace_id).count() as u32),
        ws_cap: plan.as_ref().and_then(|p| p.ws_max_running),
        server_running: Some(started.len() as u32),
        server_cap: offer.as_ref().and_then(|o| o.share.as_ref()).map(|v| v.limits.max_running),
        submitter_running: None,
        submitter_cap: None,
        idle_cpu_millis: idle_cpu_millis(&j.node_id, offer.as_ref()),
    }
}

/// CE-7 (CE-A19): the one machine-readable wait of a job, built here for
/// `get`, `jobs` and `wait` alike. Every key is always present (null when
/// unknown): `where` (`server` | `node`), `position`, `of`, `reason` (a
/// code), `words`, `etaSecs`, `etaBasis` (`quote` = the node's own quote,
/// `estimate` = earlier runs' durations, `unknown`), `holdsQueue`, `since`
/// (unix seconds it has waited or run since). Null for an ended job.
pub(crate) fn wait_json(j: &store::JobRow, queue: Option<&serde_json::Value>, node: Option<&str>) -> serde_json::Value {
    if j.is_terminal() {
        return serde_json::Value::Null;
    }
    let now = compute::now();
    let node = node.unwrap_or("the node");
    let queued_since = if j.ctl.queued_at > 0 { j.ctl.queued_at } else { j.created_at };
    #[allow(clippy::too_many_arguments)]
    fn w(
        at: &str,
        position: serde_json::Value,
        of: serde_json::Value,
        reason: &str,
        words: String,
        eta: Option<i64>,
        basis: &str,
        holds: bool,
        since: Option<i64>,
    ) -> serde_json::Value {
        let basis = if eta.is_some() { basis } else { "unknown" };
        serde_json::json!({"where": at, "position": position, "of": of, "reason": reason, "words": words,
            "etaSecs": eta, "etaBasis": basis, "holdsQueue": holds, "since": since})
    }
    let state = compute::result::shown_state(j);
    // A pinned job that waited long: the advice rides its wait words.
    let pinned = |s: String| match j.ctl.pinned_wait_words.as_deref() {
        Some(p) => format!("{s} · {p}"),
        None => s,
    };
    if let Some(q) = queue.filter(|_| state == "queued") {
        let reason = q.get("waitReason").and_then(|r| r.as_str()).or_else(|| q.get("reason").and_then(|r| r.as_str())).unwrap_or("queued");
        let words = q.get("waitWords").and_then(|r| r.as_str()).map(str::to_string).unwrap_or_else(|| {
            if j.node_queued {
                format!("in {node}'s queue")
            } else {
                share::blocked_words(reason)
            }
        });
        let eta = q.get("etaSecs").and_then(|e| e.as_i64());
        let basis = if j.node_queued { "quote" } else { q.get("etaBasis").and_then(|b| b.as_str()).unwrap_or("estimate") };
        return w(
            q.get("where").and_then(|x| x.as_str()).unwrap_or(if j.node_queued { "node" } else { "server" }),
            q.get("position").cloned().unwrap_or_default(),
            q.get("of").cloned().unwrap_or_default(),
            reason,
            pinned(words),
            eta,
            basis,
            q.get("holdsQueue").and_then(|h| h.as_bool()).unwrap_or(true),
            Some(queued_since),
        );
    }
    match state {
        "queued" => {
            // Not placed in a node's line yet: a retry's backoff, or the
            // next placement pass.
            let (reason, words) = match j.ctl.not_before.filter(|t| *t > now) {
                Some(t) => ("retry_backoff", format!("retry backoff: placed again in about {}", compute::message::duration(t - now))),
                None => match j.reason.as_deref() {
                    Some(r) => (r, share::blocked_words(r)),
                    None => ("placing", "waiting for the next placement pass (seconds)".to_string()),
                },
            };
            w("server", serde_json::Value::Null, serde_json::Value::Null, reason, pinned(words), None, "unknown", true, Some(queued_since))
        }
        "assigned" | "preparing" => w(
            "node",
            serde_json::Value::Null,
            serde_json::Value::Null,
            state,
            format!("sent to {node}; {}", if state == "assigned" { "starting" } else { "preparing (source, tools)" }),
            None,
            "unknown",
            false,
            j.assigned_at,
        ),
        _ => {
            // Running (or finishing): the time left by earlier runs.
            let left = j.est_secs.zip(j.started_at).map(|(e, s)| (e - (now - s)).max(0));
            w("node", serde_json::Value::Null, serde_json::Value::Null, state, format!("{state} on {node}"), left, "estimate", false, j.started_at.or(j.assigned_at))
        }
    }
}

/// Put a server-queued job's queue view (its place in this server's line)
/// and the matching `wait` on its JSON (`get`, `jobs`).
pub(crate) fn with_queue(who: &Who, j: &store::JobRow, v: &mut serde_json::Value, decision: &scheduler::Decision) {
    if j.state != "queued" {
        return;
    }
    if let Some(q) = queue_view(who, j, decision) {
        v["queue"] = q;
    }
    let node = v.get("node").and_then(|n| n.as_str()).map(str::to_string);
    v["wait"] = wait_json(j, v.get("queue"), node.as_deref());
}

/// How long a job has run (from its real start; `None` before it started)
/// and how long it waited first (to its start, or to now while it waits).
/// Never counted from submit or from entering a node's queue: a job that
/// waited 10 min there would look as if it ran beside the job before it.
pub(crate) fn run_and_queue_secs(r: &store::JobRow, now: i64) -> (Option<i64>, i64) {
    let started = r.started_at.filter(|_| !r.node_queued && r.state != "queued");
    let running = started.map(|t| (now - t).max(0));
    let queued = (started.unwrap_or(now) - r.created_at).max(0);
    (running, queued)
}

/// One job as another job's queue view (or `status`) shows it. `viewer` =
/// the caller's passport: it sees ids and commands only for its own
/// workspace; other workspaces' jobs carry state and age only.
fn job_entry(viewer: Option<(&str, &str)>, r: &store::JobRow, decision: &scheduler::Decision, now: i64) -> serde_json::Value {
    let mut e = serde_json::json!({"state": if r.node_queued { "queued" } else { r.state.as_str() }, "ageSecs": (now - r.created_at).max(0), "tier": r.tier().as_str()});
    if viewer.is_none_or(|(ws, _)| ws == r.workspace_id) {
        let mut argv = r.argv.join(" ");
        if argv.chars().count() > 80 {
            argv = argv.chars().take(79).collect::<String>() + "…";
        }
        e["short"] = compute::message::short(&r.id).into();
        e["workspace"] = ws_handle(&r.workspace_id).into();
        e["mine"] = viewer.is_some_and(|(_, sid)| r.session_id.as_deref() == Some(sid)).into();
        e["argv"] = argv.into();
        e["pinned"] = r.ctl.any.is_none().into();
    } else {
        e["workspace"] = serde_json::Value::Null;
        e["mine"] = false.into();
    }
    let (running, queued) = run_and_queue_secs(r, now);
    if let Some(s) = running {
        e["elapsedSecs"] = s.into();
    }
    e["queuedSecs"] = queued.into();
    // 0.46.8: its CPU ask (size only, like the node's queue shows): none
    // = it reserves the node's CPUs ÷ its slots (`status` says so).
    if let Some(p) = r.plan() {
        e["cpuMillis"] = p.limits.cpu_millis.into();
    }
    // Its expected run time (what orders it in its tier).
    if let Some(s) = r.est_secs.filter(|e| *e > 0) {
        e["estSecs"] = s.into();
    }
    if let Some((p, w)) = decision.waiting.get(&r.id) {
        e["reason"] = w.code.clone().into();
        e["position"] = (*p).into();
    }
    priority_who(r, &mut e);
    // 0.46.18: displaced (queued again, being ended) or displacing; only
    // on a row the caller may read.
    if viewer.is_none_or(|(ws, _)| ws == r.workspace_id) {
        crate::compute_displace::entry(r, now, &mut e);
    }
    e
}

/// A Priority job's one-line `--why` and its submitter:
/// shown in the queue and `k2 compute status` to everyone on this server,
/// so builders see who holds the critical path and why.
fn priority_who(r: &store::JobRow, e: &mut serde_json::Value) {
    if r.tier() == Tier::Priority {
        if let Some(w) = &r.ctl.why {
            e["tierWhy"] = w.clone().into();
        }
        if let Some(s) = &r.submitter {
            e["submitter"] = s.clone().into();
        }
    }
}

/// The queue view of a queued job (prd-k2-compute-dx-v1 C21, without ETAs
/// in 0.46.1): its position of how many, why it waits, and what is ahead
/// of it — the node's active jobs plus the queued jobs in front (FIFO by
/// age, the scheduler's positions). A passport sees ids and commands only
/// for its own workspace; other workspaces' entries carry state and age.
pub(crate) fn queue_view(who: &Who, j: &store::JobRow, decision: &scheduler::Decision) -> Option<serde_json::Value> {
    let (pos, why) = decision.waiting.get(&j.id)?;
    let now = compute::now();
    let viewer = who.passport();
    let (active, queued, grant, node_offer) = k2_core::db::read(|conn| {
        (
            store::jobs_in_states(conn, &j.node_id, store::ACTIVE_STATES),
            store::jobs_in_states(conn, &j.node_id, &["queued"]),
            store::grant(conn, &j.node_id, &j.workspace_id),
            store::node_by_id(conn, &j.node_id).and_then(|n| n.last_offer),
        )
    });
    let offer = compute_ws::live_view(&j.node_id).2.or(node_offer);
    let entry = |r: &store::JobRow| job_entry(viewer, r, decision, now);
    let mut ahead: Vec<serde_json::Value> = active.iter().map(&entry).collect();
    let mut before: Vec<(usize, &store::JobRow)> = queued
        .iter()
        .filter_map(|q| decision.waiting.get(&q.id).map(|(p, _)| (*p, q)))
        .filter(|(p, _)| p < pos)
        .collect();
    before.sort_by_key(|(p, _)| *p);
    ahead.extend(before.iter().map(|(_, q)| entry(q)));
    let grant_parallel = grant.map(|g| g.max_parallel.max(1) as u32).unwrap_or(1);
    let parallel = offer.as_ref().map(|o| o.parallel_max.min(grant_parallel)).unwrap_or(grant_parallel);
    // "behind 1 CI" (prd §4.1): the queued jobs ahead of it, by tier.
    let ahead_ci = before.iter().filter(|(_, q)| q.tier() == Tier::Ci).count();
    let ahead_p = before.iter().filter(|(_, q)| q.tier() == Tier::Priority).count();
    // L6 (prd-compute-job-tiers-v2, T26): two kinds of place. On a shared
    // node a job here waits on THIS server (its share is full, a feature
    // or `--any` wait) before it joins the node's queue; on a solo node
    // this server orders the node's queue itself.
    let on_shared = offer.as_ref().is_some_and(share::is_shared);
    let node_name = node_name_of(&j.node_id);
    let ws_running = active.iter().filter(|r| r.workspace_id == j.workspace_id && !r.node_queued).count() as u32;
    let plan = j.plan();
    let facts = share::WaitFacts {
        asks_cpu_millis: plan.as_ref().and_then(|p| p.limits.cpu_millis),
        asks_mem_bytes: plan.as_ref().and_then(|p| p.limits.mem_bytes),
        free_cpu_millis: offer.as_ref().map(|o| o.free.cpu_millis),
        free_mem_bytes: offer.as_ref().map(|o| o.free.mem_bytes),
        cap_cpu_millis: offer.as_ref().map(|o| o.caps.cpu_millis),
        cap_mem_bytes: offer.as_ref().map(|o| o.caps.mem_bytes),
        running: Some(active.iter().filter(|r| !r.node_queued).count() as u32),
        parallel: offer.as_ref().map(|o| o.parallel_max),
        ws_running: Some(ws_running),
        ws_cap: Some(grant_parallel),
        idle_cpu_millis: idle_cpu_millis(&j.node_id, offer.as_ref()),
        ..Default::default()
    };
    // The scheduler's own message already carries its numbers; the grant
    // cap and a wait for room (CE-8: the slot limit, the default CPU
    // reservation, idle beside unreserved) get the PRD's words.
    let room = [
        k2_core::compute::proto::refusal::PARALLEL_FULL,
        k2_core::compute::proto::refusal::LOCAL_RESOURCE_LIMIT,
        pshare::blocked::WAITING_FOR_ROOM,
    ];
    let numbered = why.code == scheduler::GRANT_PARALLEL_FULL || why.code == pshare::blocked::BATCH_WINDOW || room.contains(&why.code.as_str());
    let words = if numbered { share::wait_words(&why.code, &facts) } else { why.message.clone() };
    // CE-7: a solo node's ETA, estimated from earlier runs' durations (the
    // time left of the running jobs and the queued ones ahead, over the
    // node's slots). Unknown when any of them has no earlier run.
    let eta = if on_shared {
        None
    } else {
        // One rule with placement (P2): the estimates ahead ÷ the slots,
        // plus the least time left on a running job; an unknown estimate
        // counts 15 min.
        let est = |r: &store::JobRow| r.est_secs.filter(|e| *e > 0).map(|e| e as u64);
        let ahead: Vec<Option<u64>> = before.iter().map(|(_, q)| est(q)).collect();
        let left: Vec<Option<u64>> = active
            .iter()
            .filter(|r| !r.node_queued)
            .map(|r| est(r).map(|e| e.saturating_sub((now - r.started_at.or(r.assigned_at).unwrap_or(now)).max(0) as u64)))
            .collect();
        let slots = offer.as_ref().map(|o| o.parallel_max).unwrap_or(1);
        Some(crate::compute_place::solo_eta(&ahead, &left, slots) as i64)
    };
    let passes = why.code == scheduler::GRANT_PARALLEL_FULL || pshare::blocked::lets_others_pass(&why.code);
    let tail = if passes { "; jobs behind it may start first" } else { "" };
    // 0.46.17: an auto job here only because no node that fits has a free
    // slot is held on this server, whichever node it was first placed on:
    // it goes to the first of them that frees (`held`, the nodes it fits).
    let held = crate::compute_hold::is_held(j, &why.code);
    let fits = if held { crate::compute_hold::fits(j, now) } else { Vec::new() };
    let (mut line, node_words, words) = if held {
        let h = crate::compute_hold::held_words(&fits);
        (h.clone(), Some(words), h)
    } else if on_shared {
        (format!("waits on this server for {node_name} ({pos} of {}) — {words}{tail}", queued.len()), None, words)
    } else {
        (format!("queued on {node_name}: {pos} of {} — {words}{tail}", queued.len()), None, words)
    };
    // Its expected run time, and the rule its place follows when run times
    // are known (design-compute-duration-aware-queue-v1).
    let expected = compute::estimate::shown(j.est_secs.filter(|e| *e > 0), &j.ctl, scheduler::AVG_EST_SECS);
    if let Some(w) = expected.get("words").and_then(|w| w.as_str()).filter(|_| j.est_secs.is_some_and(|e| e > 0)) {
        line.push_str(&format!(" · expected {w}"));
    }
    let timed = j.est_secs.is_some_and(|e| e > 0) || before.iter().any(|(_, q)| q.est_secs.is_some_and(|e| e > 0));
    let order_words = timed.then_some(ORDER_WORDS);
    let mut q = serde_json::json!({
        "where": if on_shared || held { "server" } else { "node" },
        "position": pos,
        "of": queued.len(),
        "reason": why.code,
        "message": why.message,
        "waitReason": if held { crate::compute_hold::HELD } else { why.code.as_str() },
        "waitWords": words,
        "held": held,
        "fits": fits,
        "nodeWaitWords": node_words,
        "holdsQueue": !passes,
        "etaSecs": eta,
        "etaBasis": if eta.is_some() { "estimate" } else { "unknown" },
        "line": line,
        "ahead": ahead,
        "parallel": parallel,
        "tier": j.tier().as_str(),
        "aheadTiers": {"ci": ahead_ci, "priority": ahead_p},
        "expected": expected,
        "order": order_words,
    });
    // 0.46.18: displaced and queued again, or a CI job's displacement.
    crate::compute_displace::decorate(j, &mut q);
    Some(q)
}

/// How a queue's order reads once run times are known.
pub(crate) const ORDER_WORDS: &str = "in its tier, the job expected to end sooner goes first (no run time known counts as 10m); \
     a job's place rises as it waits, and after 1h it goes first and holds the next free slot; \
     a newer job starts ahead of a waiting one only if it should end before that one could start";

/// A follower's wait line (an attached `run`, `logs --follow`): a waiting
/// auto job's line also says why no other node can start it now, in
/// node-wide numbers (`queue.elsewhere`; the sweeper moves it as soon as
/// one can). A pinned job's line stays as it is.
pub(crate) fn with_elsewhere(j: &store::JobRow, q: &mut serde_json::Value) {
    if j.ctl.any.is_none() || !q.is_object() {
        return;
    }
    let Some(e) = crate::compute_place::why_not::not_now(j, compute::now()).line else { return };
    if let Some(l) = q.get("line").and_then(|l| l.as_str()).map(str::to_string) {
        q["line"] = format!("{l} · {e}").into();
    }
    q["elsewhere"] = e.into();
}

/// A node's name for a line (its id when it's gone).
fn node_name_of(node_id: &str) -> String {
    k2_core::db::read(|conn| store::node_by_id(conn, node_id)).map(|n| n.name).unwrap_or_else(|| node_id.to_string())
}

/// How long `queue` waits for a node's `queue_view`.
const QUEUE_WAIT: Duration = Duration::from_secs(10);

/// `GET /cli/compute/queue?node=N` (`k2 compute queue <node>`, §7, §9):
/// a shared node's whole queue as this server may see it. Other servers'
/// entries carry only class, state, size and ETA (the node redacts them;
/// the owner server also sees their labels and totals). This server's own
/// entries get their short id and command, and a passport sees those only
/// for its own workspace. A solo node (unshared, or without a queue): this
/// server's own running and queued jobs there, as today.
pub(crate) fn queue(who: &Who, params: &HashMap<String, String>) -> R<serde_json::Value> {
    need_credential(who)?;
    let n = resolve_node_for(who, params.get("node").map(String::as_str), who.passport().map(|(ws, _)| ws))?;
    node_visible(who, &n)?;
    let viewer = who.passport();
    let now = compute::now();
    let (online, _, live) = compute_ws::live_view(&n.id);
    let own_entry = |r: &store::JobRow, e: &mut serde_json::Value| {
        if viewer.is_none_or(|(ws, _)| ws == r.workspace_id) {
            let mut argv = r.argv.join(" ");
            if argv.chars().count() > 80 {
                argv = argv.chars().take(79).collect::<String>() + "…";
            }
            e["short"] = compute::message::short(&r.id).into();
            e["workspace"] = ws_handle(&r.workspace_id).into();
            e["argv"] = argv.into();
            e["mySession"] = viewer.is_some_and(|(_, sid)| r.session_id.as_deref() == Some(sid)).into();
            e["pinned"] = r.ctl.any.is_none().into();
            if let Some(m) = crate::compute_place::move_state_json(r, compute::now()) {
                e["move"] = m;
            }
        } else {
            // Another workspace on this server: state and size only.
            e["otherWorkspace"] = true.into();
        }
        priority_who(r, e);
    };
    if online && live.as_ref().is_some_and(share::is_shared) {
        let view = compute_ws::queue_get(&n.id, QUEUE_WAIT).map_err(|(code, hint)| match code {
            c if c == codes::NODE_OFFLINE => no(codes::NODE_OFFLINE, 409, format!("{} is offline: {hint}", n.name)),
            _ => no("queue_timeout", 504, format!("{}: {hint}", n.name)),
        })?;
        let entries: Vec<serde_json::Value> = view
            .entries
            .iter()
            .map(|q| {
                let mut e = serde_json::json!({
                    "pos": q.pos,
                    "mine": q.mine,
                    "class": q.class.as_str(),
                    // A node older than 0.46.5 sends no tier: its class says.
                    "tier": q.tier.unwrap_or_else(|| Tier::from_class(q.class)).as_str(),
                    "state": q.state.as_str(),
                    "cpuMillis": q.cpu_millis,
                    "memBytes": q.mem_bytes,
                    "etaSecs": q.eta_secs,
                    "etaP90Secs": q.eta_p90_secs,
                    "blockedBy": q.blocked_by,
                    // The WHY column (L6): the code in words.
                    "why": q.blocked_by.as_deref().map(share::blocked_words),
                    "server": if q.mine { None } else { q.server_label.clone() },
                });
                if let Some(id) = q.job_id.as_deref().filter(|_| q.mine) {
                    let row = {
                        let db = k2_core::db::shared();
                        let conn = db.lock();
                        store::job_by_id(&conn, id)
                    };
                    match row.filter(|r| r.node_id == n.id) {
                        Some(r) => own_entry(&r, &mut e),
                        None => e["otherWorkspace"] = true.into(),
                    }
                }
                e
            })
            .collect();
        let totals: Vec<serde_json::Value> = view
            .totals
            .iter()
            .map(|t| serde_json::json!({"slot": t.slot, "label": t.label, "running": t.running, "queued": t.queued, "cpuSecsToday": t.cpu_secs_today}))
            .collect();
        let counts = queued_tier_counts(entries.iter().filter(|e| e["state"] == "queued").map(|e| e["tier"].as_str().unwrap_or("normal")));
        return Ok(serde_json::json!({"node": n.name, "shared": n.shared, "from": "node", "at": view.at, "entries": entries, "totals": totals, "tiers": counts}));
    }
    // This server's own view of the node.
    let decision = compute_ws::decision_for(&n.id);
    let (active, queued) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (store::jobs_in_states(&conn, &n.id, store::ACTIVE_STATES), store::jobs_in_states(&conn, &n.id, &["queued"]))
    };
    let mut entries = Vec::new();
    for r in &active {
        let mut e = serde_json::json!({"mine": true, "class": r.class, "tier": r.tier().as_str(), "state": r.state, "elapsedSecs": r.started_at.or(r.assigned_at).map(|t| (now - t).max(0))});
        own_entry(r, &mut e);
        entries.push(e);
    }
    let mut waiting: Vec<(usize, &store::JobRow)> = queued.iter().map(|r| (decision.waiting.get(&r.id).map(|(p, _)| *p).unwrap_or(usize::MAX), r)).collect();
    waiting.sort_by_key(|(p, _)| *p);
    for (_, r) in waiting {
        let mut e = serde_json::json!({"mine": true, "class": r.class, "tier": r.tier().as_str(), "state": "queued", "ageSecs": (now - r.created_at).max(0)});
        if let Some((_, w)) = decision.waiting.get(&r.id) {
            e["blockedBy"] = w.code.clone().into();
            e["why"] = w.message.clone().into();
        }
        own_entry(r, &mut e);
        entries.push(e);
    }
    for (i, e) in entries.iter_mut().enumerate() {
        e["pos"] = (i + 1).into();
    }
    let counts = queued_tier_counts(queued.iter().map(|r| r.tier().as_str()));
    Ok(serde_json::json!({"node": n.name, "shared": false, "from": "server", "online": online, "entries": entries, "tiers": counts}))
}

/// `{ci, priority, normal}` counts of queued entries' tiers.
fn queued_tier_counts<'a>(tiers_of: impl Iterator<Item = &'a str>) -> serde_json::Value {
    let mut m: BTreeMap<String, i64> = BTreeMap::new();
    for t in tiers_of {
        *m.entry(t.to_string()).or_default() += 1;
    }
    tier_counts(&m)
}

pub(crate) fn jobs_list(who: &Who, params: &HashMap<String, String>) -> R<serde_json::Value> {
    if params.get("events").is_some_and(|v| v == "1" || v == "true") {
        return job_events(who, params);
    }
    need_credential(who)?;
    let gate = passport_gate(who)?;
    let node = match params.get("node").map(String::as_str).filter(|s| !s.is_empty()) {
        Some(t) => Some(resolve_node_for(who, Some(t), gate.as_deref())?.id),
        None => None,
    };
    let ws = match gate {
        Some(own) => Some(own),
        None => match params.get("workspace").map(String::as_str).filter(|s| !s.is_empty()) {
            Some(t) => Some(ws_by_token_or_worktree(t).ok_or_else(|| no_workspace(t))?.id),
            None => None,
        },
    };
    let mine = params.get("mine").is_some_and(|v| v == "1" || v == "true");
    let session = if mine { who.passport().map(|(_, s)| s.to_string()) } else { None };
    let limit = params.get("limit").and_then(|l| l.parse().ok()).unwrap_or(30);
    let state = params.get("state").map(String::as_str).filter(|s| JobState::parse(s).is_some());
    let tier = match params.get("tier").map(String::as_str).filter(|t| !t.is_empty()) {
        None => None,
        Some(t) => Some(Tier::parse(t).ok_or_else(|| no(codes::BAD_REQUEST, 400, "--tier is ci, priority or normal"))?.as_str()),
    };
    // CE-9: `jobs --tag NAME` (in SQL, so --limit counts matching jobs).
    let tag = tag_param(params.get("tag").map(String::as_str))?;
    // A pooled read: listing never holds the writer's lock.
    let rows = k2_core::db::read(|conn| {
        store::list_jobs(
            conn,
            &store::JobFilter { node_id: node.as_deref(), workspace_id: ws.as_deref(), state, session_id: session.as_deref(), limit, tier, tag },
        )
    });
    // Queued rows carry the queue view (one scheduler pass per node).
    let mut decisions: HashMap<String, scheduler::Decision> = HashMap::new();
    let jobs: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut v = job_summary(r);
            if r.state == "queued" {
                let d = decisions.entry(r.node_id.clone()).or_insert_with(|| compute_ws::decision_for(&r.node_id));
                with_queue(who, r, &mut v, d);
            }
            v
        })
        .collect();
    Ok(serde_json::json!({ "jobs": jobs }))
}

/// How long `jobs?events=1&wait=N` may block (the same cap as `get?wait`).
const EVENTS_WAIT_MAX: u64 = 25;

/// One stream event in agent words: `queued`, `started`, `finished` (with
/// state, exit and reason), `requeued`, `moved`.
fn job_event_json(e: &store::EventRow) -> Option<serde_json::Value> {
    let d = &e.detail;
    let s = |k: &str| d.get(k).and_then(|x| x.as_str());
    let (event, state, reason): (&str, Option<&str>, Option<&str>) = match e.kind.as_str() {
        "job_submit" => ("queued", Some("queued"), None),
        "job_start" => ("started", Some("running"), None),
        "job_end" => ("finished", s("state"), s("reason")),
        "job_queue_timeout" => ("finished", Some("failed"), Some("queue_timeout")),
        "job_unknown" => ("finished", Some("unknown"), Some("not_on_node")),
        "job_lost" => ("finished", Some("interrupted"), Some("node_lost")),
        // A queued job's cancel ends it at once; a started one's end comes
        // as job_end.
        "job_cancel" if s("state") == Some("queued") && d.get("onNode").is_none() => ("finished", Some("cancelled"), Some("cancelled")),
        "job_retry" | "job_requeue" => ("requeued", Some("queued"), s("why").or(s("reason"))),
        // Its node never answered a request to give it back: K2 took it
        // back itself (no retry used).
        "withdraw_unanswered" => ("requeued", Some("queued"), Some("withdraw_unanswered")),
        "job_move" => ("moved", Some("queued"), s("why")),
        _ => return None,
    };
    let job = e.job_id.as_deref()?;
    let node = e.node_id.as_deref().map(node_name_of);
    let mut v = serde_json::json!({
        "cursor": e.id,
        "at": e.at,
        "event": event,
        "job": job,
        "short": compute::message::short(job),
        "node": node,
        "state": state,
        "exit": d.get("exit").cloned().unwrap_or_default(),
        "reason": reason,
    });
    // A move says where from and why: "moved from rig7-vps to rig12-vps:
    // rig12-vps can start it now".
    if event == "moved" {
        if let (Some(from), Some(to)) = (s("from").map(node_name_of), node.as_deref()) {
            let why = match reason {
                Some("withdrawn") | Some("node_busy") => format!("{to} can start it now"),
                Some(r) => r.to_string(),
                None => "moved".to_string(),
            };
            v["from"] = from.clone().into();
            v["detail"] = format!("moved from {from} to {to}: {why}").into();
        }
    }
    Some(v)
}

/// `GET /cli/compute/jobs?events=1[&after=N|&last=N][&wait=S][&mine=1][&tag=T]`
/// (`k2 compute events [--follow] [--json]`, compute feedback part 2,
/// item 4): the caller's jobs' events after cursor `after` (an event id;
/// absent = from now, nothing old), oldest first, so an agent follows its
/// jobs without polling logs. A passport sees only its workspace's jobs
/// (`mine`: only this session's). `wait=S` (≤ 25 s) blocks until an event
/// arrives. Returns `{events, cursor}`: pass `cursor` as the next `after`.
fn job_events(who: &Who, params: &HashMap<String, String>) -> R<serde_json::Value> {
    need_credential(who)?;
    let gate = passport_gate(who)?;
    let ws = match gate {
        Some(own) => Some(own),
        None => match params.get("workspace").map(String::as_str).filter(|s| !s.is_empty()) {
            Some(t) => Some(ws_by_token_or_worktree(t).ok_or_else(|| no_workspace(t))?.id),
            None => None,
        },
    };
    let mine = params.get("mine").is_some_and(|v| v == "1" || v == "true");
    let session = if mine { who.passport().map(|(_, s)| s.to_string()) } else { None };
    let tag = tag_param(params.get("tag").map(String::as_str))?;
    let last = params.get("last").and_then(|l| l.parse::<i64>().ok()).filter(|l| *l > 0);
    let after = match params.get("after").map(String::as_str).filter(|s| !s.is_empty()) {
        // `last=N`: the newest N events, no waiting.
        None if last.is_some() => -1,
        None => k2_core::db::read(store::last_event_id),
        Some(a) => a.parse::<i64>().map_err(|_| no(codes::BAD_REQUEST, 400, "after is the cursor a previous answer gave (a number)"))?,
    };
    let wait = params.get("wait").and_then(|w| w.parse::<u64>().ok()).unwrap_or(0).min(EVENTS_WAIT_MAX);
    let deadline = Instant::now() + Duration::from_secs(wait);
    loop {
        let seen = compute_ws::change_counter();
        // Pooled reads: a waiting stream never takes the main lock.
        let rows = k2_core::db::read(|conn| store::job_events_after(conn, ws.as_deref(), session.as_deref(), tag, after, last.unwrap_or(200)));
        if after < 0 {
            // Continue from the newest event of all (none of these again).
            let cursor = k2_core::db::read(store::last_event_id);
            let events: Vec<serde_json::Value> = rows.iter().filter_map(job_event_json).collect();
            return Ok(serde_json::json!({"events": events, "cursor": cursor}));
        }
        let cursor = rows.last().map(|r| r.id).unwrap_or(after);
        let events: Vec<serde_json::Value> = rows.iter().filter_map(job_event_json).collect();
        let now = Instant::now();
        if !events.is_empty() || cursor > after || now >= deadline {
            return Ok(serde_json::json!({"events": events, "cursor": cursor}));
        }
        compute_ws::wait_change(seen, (deadline - now).min(Duration::from_secs(2)));
    }
}

/// A `tag` parameter (CE-9): absent, or a valid tag (else 400, never
/// silently ignored).
pub(crate) fn tag_param(t: Option<&str>) -> R<Option<&str>> {
    match t.map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok(None),
        Some(t) if store::valid_tag(t) => Ok(Some(t)),
        Some(t) => Err(no(
            crate::compute_routes::TAG_INVALID,
            400,
            format!("{t:?} isn't a tag: 1–{} of A-Z a-z 0-9 . _ : / -", store::TAG_MAX),
        )),
    }
}

/// `24G` / `1.5G` for a byte count.
fn gib_shown(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if (g - g.round()).abs() < 0.05 {
        format!("{}G", g.round() as u64)
    } else {
        format!("{g:.1}G")
    }
}

/// A job the node killed at its memory cap (`failed`/`mem_cap`, no exit
/// code): what to try next. CE-14: with the peak the node reported, "used
/// 25.3G of --mem 24G".
fn mem_cap_hint(j: &store::JobRow) -> Option<String> {
    if j.state != "failed" || j.reason.as_deref() != Some("mem_cap") {
        return None;
    }
    let peak = compute::result::peak_mem_bytes(j);
    Some(match j.plan().and_then(|p| p.limits.mem_bytes) {
        Some(m) => {
            let shown = gib_shown(m);
            let used = peak.map(|p| format!(" (used {} of {})", gib_shown(p), if j.ctl.mem_defaulted { format!("the default {shown}") } else { format!("--mem {shown}") })).unwrap_or_default();
            if j.ctl.mem_defaulted {
                format!("stopped: it used more than the default {shown} memory reservation (no --mem was given){used}. Pass --mem with what it needs (e.g. --mem 24G for a cargo build), or CARGO_BUILD_JOBS=2")
            } else {
                format!("stopped: it used more than its --mem {shown}{used}. Try a bigger --mem or CARGO_BUILD_JOBS=2")
            }
        }
        None => match peak {
            Some(p) => format!("killed at the node's memory cap (used {}): pass a bigger --mem ({CLI_NAME} compute nodes shows each node's cap) or CARGO_BUILD_JOBS=2", gib_shown(p)),
            None => concat!("killed at the node's memory cap: pass a bigger --mem (", cli_name!(), " compute nodes shows each node's cap) or CARGO_BUILD_JOBS=2").into(),
        },
    })
}

/// GPU jobs S6: a job the node stopped over its GPU memory budget
/// (`failed`/`gpu_mem_cap`): the numbers and what to try next.
fn gpu_mem_cap_hint(j: &store::JobRow) -> Option<String> {
    if j.state != "failed" || j.reason.as_deref() != Some(k2_core::compute::proto::gpu::codes::GPU_MEM_CAP) {
        return None;
    }
    let budget = match j.plan().and_then(|p| p.gpu_mem) {
        Some(b) => format!("its --gpu-mem {}", gib_shown(b)),
        None => format!("the default --gpu-mem {} (a unified GPU)", gib_shown(k2_core::compute::proto::gpu::DEFAULT_GPU_MEM_UNIFIED)),
    };
    Some(format!(
        "stopped: its own GPU memory went over {budget} by more than {}%. On an APU (an iGPU), GPU buffers come out of system RAM beside --mem: pass a bigger --gpu-mem ({CLI_NAME} study compute: GPU JOBS)",
        k2_core::compute::proto::gpu::GPU_MEM_SLACK_PCT
    ))
}

/// A job the stall guard ended (`timeout`/`stalled`): which rule fired, in
/// this server's words, and how to set the limit.
pub(crate) fn stall_hint(j: &store::JobRow) -> Option<String> {
    use k2_core::compute::proto::stall;
    (j.state == "timeout" && j.reason.as_deref() == Some("stalled"))
        .then(|| format!("stopped by the stall guard: {}; {}", stall::words_for(j.detail.as_deref()), stall::HOW_TO_SET))
}

/// CE-10: a running job's stall watch, as `get` shows it: the limit the
/// node enforces (`stallSecs`, null = off) and when the warning went out.
fn stall_json(j: &store::JobRow) -> serde_json::Value {
    let secs = j.plan().and_then(|p| p.stall_secs);
    serde_json::json!({
        "stallSecs": secs,
        "warned": j.ctl.stall_warned_gen == Some(j.generation),
        "lastOutputAt": crate::compute_ws::last_output_at(j),
    })
}

/// What a `get?wait=N` waiter watches: a change in any of these ends the wait.
type WaitPrint = (String, Option<String>, i64, Option<usize>);

/// A job's wait fingerprint; a split run's (compute B) also changes when
/// any of its shards' does, so its CLI can print one line per shard change.
fn wait_fingerprint(j: &store::JobRow) -> (WaitPrint, Vec<WaitPrint>) {
    let one = |j: &store::JobRow| -> WaitPrint {
        let position = if j.node_queued {
            j.node_pos.map(|p| p.max(0) as usize)
        } else {
            (j.state == "queued").then(|| compute_ws::decision_for(&j.node_id).waiting.get(&j.id).map(|(p, _)| *p)).flatten()
        };
        // A node-queued job's wait reason (L6) changes the print too, so a
        // waiter prints the new "why" at once.
        let reason = match (&j.reason, &j.node_blocked_by) {
            (Some(r), Some(b)) if j.node_queued => Some(format!("{r}:{b}")),
            (r, _) => r.clone(),
        };
        (j.state.clone(), reason, j.generation, position)
    };
    let kids = if j.ctl.shards.is_empty() {
        Vec::new()
    } else {
        crate::compute_shards::children(j).iter().map(|(k, _)| one(k)).collect()
    };
    (one(j), kids)
}

/// The jobs a waiter on `j` watches: `j` and its shards (a split run's
/// answer changes with any of theirs).
fn watched_jobs(j: &store::JobRow) -> Vec<String> {
    std::iter::once(j.id.clone()).chain(j.ctl.shards.iter().cloned()).collect()
}

/// The nodes whose queue changes a waiter on `j` must see: the node of
/// `j` (or of a shard) while it is queued on this server, where its
/// position comes from that node's queue ([`compute_ws::decision_for`]).
/// A shard's node is known only once it is read: a split run re-reads on
/// every change of a shard anyway.
fn watched_nodes(j: &store::JobRow) -> Vec<String> {
    let mut nodes = Vec::new();
    if j.state == "queued" && !j.node_queued && !j.node_id.is_empty() {
        nodes.push(j.node_id.clone());
    }
    if !j.ctl.shards.is_empty() {
        for (k, _) in crate::compute_shards::children(j) {
            if k.state == "queued" && !k.node_queued && !k.node_id.is_empty() && !nodes.contains(&k.node_id) {
                nodes.push(k.node_id);
            }
        }
    }
    nodes
}

/// Re-checks of a waiting `get` happen at most this often: the change
/// counter moves on every log chunk, and a job that prints a lot must not
/// turn a waiter into a hot loop.
const WAIT_RECHECK: Duration = Duration::from_millis(500);

/// `get?wait=N` (N ≤ 25 s; the same parameter compute B uses): block until
/// the job's state, reason, attempt or queue position changes, it ends, or
/// N seconds pass. Counts as following the job, so an attached run
/// (`run --wait`) gets no duplicate `[compute]` message while it waits.
fn wait_for_change(j: store::JobRow, wait: u64) -> R<store::JobRow> {
    if wait == 0 || j.is_terminal() {
        return Ok(j);
    }
    compute_ws::touch_follower(&j.id);
    let deadline = Instant::now() + Duration::from_secs(wait);
    let start = wait_fingerprint(&j);
    // Woken by this job's (and its shards') changes and its node's queue,
    // never by every compute change; each re-read is a pooled read, never
    // the main lock (0.46.17: 50 waiters re-took it on every log chunk).
    let watch = compute_ws::JobWatch::new();
    watch.watch(watched_jobs(&j), watched_nodes(&j));
    let mut row = j;
    loop {
        let seen = watch.seen();
        let checked = Instant::now();
        row = k2_core::db::read(|conn| store::job_by_id(conn, &row.id)).ok_or_else(|| no(codes::JOB_NOT_FOUND, 404, "the job vanished"))?;
        let now = Instant::now();
        if row.is_terminal() || now >= deadline || wait_fingerprint(&row) != start {
            break;
        }
        // It moved, was queued or started: watch what it depends on now,
        // and check again before waiting.
        if watch.watch(watched_jobs(&row), watched_nodes(&row)) {
            continue;
        }
        watch.wait(seen, deadline - now);
        let pause = WAIT_RECHECK.saturating_sub(checked.elapsed()).min(deadline.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    compute_ws::touch_follower(&row.id);
    Ok(row)
}

/// 0.46.14: a job's own network ask as `get`, `--plan` and the result
/// show it: `{"mode": "none", "dummies": [{"name", "addr"}], "line"}`.
pub(crate) fn network_json(n: &k2_core::compute::proto::jobnet::JobNet) -> serde_json::Value {
    serde_json::json!({
        "mode": n.mode.as_str(),
        "dummies": n.dummies.iter().map(|d| serde_json::json!({"name": d.name, "addr": d.addr})).collect::<Vec<_>>(),
        "line": n.line(),
    })
}

pub(crate) fn job_get(who: &Who, params: &HashMap<String, String>) -> R<serde_json::Value> {
    let j = job_for(who, params.get("job").map(String::as_str))?;
    let wait = params.get("wait").and_then(|w| w.parse::<u64>().ok()).unwrap_or(0).min(25);
    let j = wait_for_change(j, wait)?;
    let mut v = job_summary(&j);
    // `commit` is srcCommit; `dirty` says whether --dirty changes rode along.
    v["dirty"] = j.dirty_sha256.is_some().into();
    if let Some(h) = mem_cap_hint(&j).or_else(|| gpu_mem_cap_hint(&j)).or_else(|| stall_hint(&j)) {
        v["hint"] = h.into();
    }
    // Who cancelled it, when, from where and why (0.47.6: the job's own
    // record; `job_summary` put it there). A job cancelled before 0.47.6
    // has only the audit line: a pooled read, as the lookup walks the
    // events table (no index on the job), up to seconds on a big one, and
    // must never hold the main lock.
    if v.get("cancelledBy").is_none() && compute::cancel_info::shows(&j) {
        if let Some((by, at)) = k2_core::db::read(|conn| store::last_job_event(conn, &j.id, "job_cancel")) {
            v["cancelledBy"] = compute::cancel_info::legacy_view(&by, at);
        }
    }
    if j.state == "queued" {
        with_queue(who, &j, &mut v, &compute_ws::decision_for(&j.node_id));
    }
    // A waiting auto job: why each other node of its workspace can't start
    // it now (node full, its grant, room, …), in its move note, and the
    // one-line summary on its wait (`wait.elsewhere`).
    let elsewhere = v.get_mut("move").and_then(|mv| crate::compute_place::why_not::annotate(&j, mv, compute::now()));
    if let Some(wait) = v.get_mut("wait").filter(|w| w.is_object()) {
        wait["elsewhere"] = elsewhere.into();
    }
    if matches!(j.state.as_str(), "running" | "finishing") {
        v["stall"] = stall_json(&j);
    }
    // CE-5: the end came late (this server was asleep, or the node cut off).
    if let (Some(late), Some(heard)) = (j.ctl.reported_late_secs, j.ctl.heard_at) {
        v["reportedLate"] = serde_json::json!({"secs": late, "nodeEndedAt": j.ended_at, "heardAt": heard});
    }
    v["nodeOnline"] = compute_ws::is_online(&j.node_id).into();
    let node = v["node"].as_str().map(str::to_string);
    v["result"] = if j.ctl.shards.is_empty() {
        compute::result::envelope(&j, node.as_deref())
    } else {
        compute::result::envelope_with_shards(&j, &crate::compute_shards::children(&j))
    };
    if let Some(s) = v.get("secrets").cloned() {
        v["result"]["secrets"] = s;
    }
    // `get --json` prints the result: who cancelled it rides there too.
    if let Some(c) = v.get("cancelledBy").cloned() {
        v["result"]["cancelledBy"] = c;
    }
    // 0.46.14: the network the job asked for (`--network none`, its dummy
    // interfaces); absent = the node's own setting.
    if let Some(net) = j.plan().and_then(|p| p.network) {
        let nv = network_json(&net);
        v["network"] = nv.clone();
        v["result"]["network"] = nv;
    }
    // 0.46.18: the job may make user namespaces (`--userns`, granted by
    // the node's owner); absent = the job wall's default denial.
    if j.plan().is_some_and(|p| p.userns) {
        v["userns"] = true.into();
        v["result"]["userns"] = true.into();
    }
    // 0.46.18: and no per-job address filter (`--no-addr-filter`).
    if j.plan().is_some_and(|p| p.no_addr_filter) {
        v["noAddrFilter"] = true.into();
        v["result"]["noAddrFilter"] = true.into();
    }
    // Protocol 12: the job asked for a clean target (`--cold-slot`).
    if j.plan().is_some_and(|p| k2_core::compute::proto::coldslot::asks(&p)) {
        v["coldSlot"] = true.into();
    }
    // prd-compute-blacksmith-class-v1 T1: a CI check job's failing tests
    // carry their history mark (`new`, `flaky`, `quarantined`, `known`) for
    // `--failures`, and the record's counts. Only once the CI engine
    // recorded the job (CI on compute on); nothing changes otherwise.
    if compute::ci_enabled() {
        let recorded = k2_core::db::read(|conn| k2_core::ci_tests::recorded(conn, &j.id).map(|rec| (rec, k2_core::ci_tests::marks_of_job(conn, &j.id))));
        if let Some((rec, marks)) = recorded {
            if let Some(result) = v.get_mut("result") {
                with_test_history(result, &rec, &marks);
            }
        }
    }
    // CE-7: `get --json` prints the result object: the wait rides there too
    // (null once the job ended), and a running job's stall watch.
    v["result"]["wait"] = v.get("wait").cloned().unwrap_or_default();
    // Every attempt (a retry or a move K2 made on its own included): where
    // it ran, how it ended and why, its log and files.
    if j.ctl.shards.is_empty() {
        v["attempts"] = crate::compute_attempts::list(&j);
        v["result"]["attempts"] = v["attempts"].clone();
    }
    if let Some(s) = v.get("stall").cloned() {
        v["result"]["stall"] = s;
    }
    Ok(v)
}

/// T1: mark each failing test of a job's result with its history mark and
/// add the record's counts (`testHistory`). `get_mut` on the way down,
/// never `v[..]`: indexing a null `tests` mutably would turn it into an
/// object the CLI then misreads.
pub(crate) fn with_test_history(result: &mut serde_json::Value, rec: &k2_core::ci_tests::Recorded, marks: &std::collections::BTreeMap<String, String>) {
    let failing = result.get_mut("tests").and_then(|t| t.get_mut("failing")).and_then(|f| f.as_array_mut());
    if let Some(failing) = failing {
        for f in failing.iter_mut() {
            let name = f.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
            let id = match f.get("classname").and_then(|c| c.as_str()) {
                Some(c) => format!("{c}::{name}"),
                None => name,
            };
            if let (Some(m), Some(obj)) = (marks.get(&id), f.as_object_mut()) {
                obj.insert("mark".into(), m.clone().into());
            }
        }
    }
    if let Some(obj) = result.as_object_mut() {
        obj.insert(
            "testHistory".into(),
            serde_json::json!({
                "state": rec.state,
                "flaky": rec.flaky,
                "quarantined": rec.quarantined,
                "new": rec.new_failures,
                "retried": rec.retried,
                "note": rec.note,
            }),
        );
    }
}

/// The job has left the queue; a queued-only cancel (`ifState: queued`,
/// what the CLI sends without `--force`) refuses it.
pub(crate) const JOB_STARTED: &str = "job_started";

pub(crate) fn job_cancel(who: &Who, body: &[u8]) -> R<serde_json::Value> {
    let v = json_body(body)?;
    if let Some(f) = v.get("filter") {
        return cancel_matching(who, &v, f);
    }
    let why = cancel_why(&v)?;
    let queued_only = match s(&v, "ifState") {
        None => false,
        Some("queued") => true,
        Some(_) => return Err(no(codes::BAD_REQUEST, 400, "ifState is \"queued\" (or leave it out to cancel in any state)")),
    };
    // Visibility (a passport sees only its workspace's jobs).
    let seen = job_for(who, s(&v, "job"))?;
    if !seen.ctl.shards.is_empty() {
        // A split run (compute B): cancel every shard that hasn't ended.
        // Without --force (slice A's `ifState: queued`), a run with a
        // started shard is refused as a whole, before anything is cancelled.
        let short = compute::message::short(&seen.id).to_string();
        if seen.is_terminal() {
            return Err(no("already_ended", 409, format!("job {short} already ended ({})", seen.state)));
        }
        let kids: Vec<store::JobRow> = crate::compute_shards::children(&seen).into_iter().map(|(k, _)| k).filter(|k| !k.is_terminal()).collect();
        let started = kids.iter().filter(|k| k.state != "queued").count();
        if queued_only && started > 0 {
            return Err(no(
                JOB_STARTED,
                409,
                format!("split run {short} has {started} shard(s) already started; {CLI_NAME} compute cancel {short} --force stops them"),
            ));
        }
        let mut n = 0;
        for k in &kids {
            if cancel_one_why(who, k, false, why.as_deref()).is_ok() {
                n += 1;
            }
        }
        return Ok(serde_json::json!({"ok": true, "state": seen.state, "cancel": format!("sent to {n} shard(s)")}));
    }
    cancel_one_why(who, &seen, queued_only, why.as_deref())
}

/// 0.47.6: the cancel's `why` (`--why`): a string, kept as one clean
/// line ([`compute::cancel_info::clean_why`]); none when absent or blank.
fn cancel_why(v: &serde_json::Value) -> R<Option<String>> {
    match v.get("why") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(w)) => Ok(compute::cancel_info::clean_why(w)),
        Some(_) => Err(no(codes::BAD_REQUEST, 400, "why is a string (--why \"…\")")),
    }
}

/// CE-20: `k2 compute cancel --all-mine [--tag T] [--state queued|running|any]
/// [--node N] [--force] [--workspace-all]`: cancel this session's matching
/// jobs (`scope: "workspace"`: every job of the workspace). Body:
/// `{filter: {scope, tag, state, node}, force}`. Each goes through
/// [`cancel_one`] (same audit and node messages as one cancel). Queued only
/// by default; a started job is stopped only with `force`, else listed as
/// skipped. A split run's parent is never touched: its shards are.
fn cancel_matching(who: &Who, v: &serde_json::Value, f: &serde_json::Value) -> R<serde_json::Value> {
    need_credential(who)?;
    let gate = passport_gate(who)?;
    let fs = |k: &str| f.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty());
    let force = v.get("force").and_then(|x| x.as_bool()) == Some(true);
    let why = cancel_why(v)?;
    let scope = fs("scope").unwrap_or("session");
    let (ws, session) = match (scope, gate) {
        ("session", Some(ws)) => (ws, who.passport().map(|(_, s)| s.to_string())),
        ("workspace", Some(ws)) => (ws, None),
        ("session", None) => {
            return Err(no(
                codes::BAD_REQUEST,
                400,
                "--all-mine means this agent session's jobs, and this caller has no session (the owner token): pass --workspace-all from the workspace's folder",
            ))
        }
        ("workspace", None) => {
            let t = fs("workspace").ok_or_else(|| no("workspace_not_found", 404, "pass --workspace <workspace>"))?;
            (ws_by_token_or_worktree(t).ok_or_else(|| no_workspace(t))?.id, None)
        }
        _ => return Err(no(codes::BAD_REQUEST, 400, "filter.scope is \"session\" (--all-mine) or \"workspace\" (--workspace-all)")),
    };
    let states: &[&str] = match fs("state").unwrap_or("queued") {
        "queued" => &["queued"],
        "running" => &["assigned", "preparing", "running", "finishing"],
        "any" => &["queued", "assigned", "preparing", "running", "finishing"],
        _ => return Err(no(codes::BAD_REQUEST, 400, "--state is queued, running or any")),
    };
    let tag = tag_param(fs("tag"))?;
    let node = match fs("node") {
        Some(t) => Some(resolve_node_for(who, Some(t), Some(&ws))?.id),
        None => None,
    };
    let mut rows: Vec<store::JobRow> = Vec::new();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for st in ["queued", "assigned", "preparing", "running", "finishing"] {
            let list = store::list_jobs(
                &conn,
                &store::JobFilter { node_id: node.as_deref(), workspace_id: Some(&ws), state: Some(st), session_id: session.as_deref(), limit: 500, tier: None, tag },
            );
            for r in list {
                // A node-queued row is `assigned` in the table but queued in
                // every view (and in the `queued` listing above).
                let shown = compute::result::shown_state(&r).to_string();
                if states.contains(&shown.as_str()) && r.ctl.shards.is_empty() && !rows.iter().any(|x| x.id == r.id) {
                    rows.push(r);
                }
            }
        }
    }
    rows.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    let mut cancelled = Vec::new();
    let mut skipped = Vec::new();
    for r in &rows {
        let short = compute::message::short(&r.id).to_string();
        match cancel_one_why(who, r, !force, why.as_deref()) {
            Ok(out) => cancelled.push(serde_json::json!({"job": short, "state": out.get("state").cloned().unwrap_or_default(), "node": out.get("node").cloned().unwrap_or_default()})),
            Err(e) => skipped.push(serde_json::json!({"job": short, "code": e.code, "hint": e.hint})),
        }
    }
    if !cancelled.is_empty() {
        compute_ws::notify_change();
    }
    Ok(serde_json::json!({
        "ok": true,
        "matched": rows.len(),
        "count": cancelled.len(),
        "cancelled": cancelled,
        "skipped": skipped,
        "scope": scope,
        "force": force,
    }))
}

/// Cancel one job: queued, at once (compare-and-set); on a node, the node
/// is told, unless `queued_only` (no --force), which refuses it.
pub(crate) fn cancel_one(who: &Who, seen: &store::JobRow, queued_only: bool) -> R<serde_json::Value> {
    cancel_one_why(who, seen, queued_only, None)
}

/// [`cancel_one`] with the caller's `--why`: the job's cancel record
/// ([`compute::cancel_info`]) names who asked and why, and so does the
/// audit event.
pub(crate) fn cancel_one_why(who: &Who, seen: &store::JobRow, queued_only: bool, why: Option<&str>) -> R<serde_json::Value> {
    let by = who.label();
    let record = compute::cancel_info::CancelInfo::new(&by, compute::now(), compute::cancel_info::source::API, why);
    let short = compute::message::short(&seen.id).to_string();
    let node_name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, &seen.node_id).map(|n| n.name).unwrap_or_else(|| seen.node_id.clone())
    };
    // Decide under the placement lock on a fresh read: `kick` can't assign
    // between the read and the write, and the queued path is a
    // compare-and-set, so `cancelled` never lands on a job that runs.
    enum Done {
        Queued,
        Sent(store::JobRow, bool),
        /// A shared node holds it in its queue: asked to cancel it only if
        /// it hasn't started (V57); it ends `cancelled` or `job_started`.
        Asked(bool),
    }
    let done = compute_ws::with_kick_lock(|| -> R<Done> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let j = store::job_by_id(&conn, &seen.id).ok_or_else(|| no(codes::JOB_NOT_FOUND, 404, format!("no job '{short}'")))?;
        if j.is_terminal() {
            return Err(no("already_ended", 409, format!("job {short} already ended ({})", j.state)));
        }
        // Where the cancel takes (below): who asked and why, unless an
        // earlier cancel did, and the requester's own cancel (its
        // `cancelled` end then needs no completion message: they just did
        // it). A refused one (job_started) leaves no mark.
        let mine = by == j.requested_by;
        if j.state == "queued" && store::cancel_if_queued(&conn, &j.id, compute::now()).map_err(|e| no("internal", 500, e))? {
            compute::cancel_info::take(&conn, &j.id, record.clone(), mine);
            store::record_event(
                &conn,
                &by,
                "job_cancel",
                Some(&j.node_id),
                Some(&j.workspace_id),
                Some(&j.id),
                serde_json::json!({"state": "queued", "by": by, "force": !queued_only, "why": why}),
            );
            return Ok(Done::Queued);
        }
        let j = store::job_by_id(&conn, &seen.id).ok_or_else(|| no(codes::JOB_NOT_FOUND, 404, format!("no job '{short}'")))?;
        if queued_only && j.node_queued && j.reason.as_deref() != Some("cancel_requested") {
            // V57: the node answers its real state; a started job is never
            // touched without --force.
            let again = j.reason.as_deref() == Some(pending::CANCEL);
            let sent = again || compute_ws::send_cancel_if_not_started(&j.node_id, &j.id, j.generation, k2_core::compute::proto::frames::CANCEL_IF_QUEUED);
            compute::cancel_info::take(&conn, &j.id, record.clone(), mine);
            if again {
                store::set_job_reason(&conn, &j.id, Some(pending::CANCEL), None);
            } else {
                store::set_pending_ask(&conn, &j.id, j.generation, pending::CANCEL, None, compute::now());
            }
            store::record_event(
                &conn,
                &by,
                "job_cancel",
                Some(&j.node_id),
                Some(&j.workspace_id),
                Some(&j.id),
                serde_json::json!({"state": "queued", "onNode": true, "sent": sent, "by": by, "force": false, "why": why}),
            );
            return Ok(Done::Asked(sent));
        }
        if queued_only {
            let since = j.started_at.or(j.assigned_at).map(|t| compute::message::duration(compute::now() - t));
            return Err(no(
                JOB_STARTED,
                409,
                format!(
                    "job {short} {} on {node_name}{}; {CLI_NAME} compute cancel {short} --force stops it",
                    if j.state == "assigned" { "was just assigned" } else { "started" },
                    since.map(|d| format!(" {d} ago")).unwrap_or_default(),
                ),
            ));
        }
        let sent = compute_ws::send_cancel(&j.node_id, &j.id, j.generation);
        compute::cancel_info::take(&conn, &j.id, record.clone(), mine);
        store::set_job_reason(&conn, &j.id, Some("cancel_requested"), None);
        store::record_event(
            &conn,
            &by,
            "job_cancel",
            Some(&j.node_id),
            Some(&j.workspace_id),
            Some(&j.id),
            serde_json::json!({"state": j.state, "sent": sent, "by": by, "force": true, "why": why}),
        );
        Ok(Done::Sent(j, sent))
    })?;
    match done {
        Done::Queued => {
            compute_ws::finalize(&seen.id);
            compute_ws::notify_change();
            Ok(serde_json::json!({"ok": true, "state": "cancelled", "was": "queued", "node": node_name, "by": by}))
        }
        Done::Sent(j, sent) => {
            compute_ws::notify_change();
            let ran = j.started_at.or(j.assigned_at).map(|t| compute::now() - t);
            Ok(serde_json::json!({"ok": true, "state": j.state, "was": j.state, "node": node_name, "by": by,
                "ranSecs": ran, "cancel": if sent { "sent" } else { "delivered when the node reconnects" }}))
        }
        Done::Asked(sent) => {
            compute_ws::notify_change();
            Ok(serde_json::json!({"ok": true, "state": "cancel_requested", "was": "queued", "onNode": true, "node": node_name, "by": by,
                "cancel": if sent { "asked the node (only if it hasn't started)" } else { "asked when the node reconnects" },
                "note": format!("it ends cancelled, or keeps running if it just started (job_started); {CLI_NAME} compute get {short}")}))
        }
    }
}

#[cfg(test)]
#[path = "compute_cancel_tests.rs"]
mod cancel_tests;

#[cfg(test)]
mod test_history_tests {
    use super::with_test_history;
    use k2_core::ci_tests::Recorded;
    use serde_json::json;

    /// T1: marks land on the failing tests by `classname::name`; a result
    /// with no tests keeps `tests: null` (never turned into an object).
    #[test]
    fn marks_and_counts_ride_the_result_and_null_tests_stay_null() {
        let rec = Recorded { state: "done".into(), failed: 2, flaky: 1, new_failures: 1, ..Default::default() };
        let marks = [("k2-core::a".to_string(), "flaky".to_string()), ("b".to_string(), "new".to_string())].into_iter().collect();
        let mut r = json!({"tests": {"failing": [
            {"name": "a", "classname": "k2-core", "kind": "failure"},
            {"name": "b", "kind": "failure"},
            {"name": "c", "classname": "k2-core", "kind": "failure"}]}});
        with_test_history(&mut r, &rec, &marks);
        assert_eq!(r["tests"]["failing"][0]["mark"], "flaky");
        assert_eq!(r["tests"]["failing"][1]["mark"], "new");
        assert!(r["tests"]["failing"][2].get("mark").is_none(), "no record, no mark");
        assert_eq!(r["testHistory"]["flaky"], 1);
        assert_eq!(r["testHistory"]["new"], 1);
        let mut none = json!({"tests": null});
        with_test_history(&mut none, &Recorded { state: "none".into(), ..Default::default() }, &Default::default());
        assert!(none["tests"].is_null(), "{none}");
        assert_eq!(none["testHistory"]["state"], "none");
    }
}

#[cfg(test)]
mod reserved_and_leftover_tests {
    use super::{leftovers_json, reserved_by_json};
    use k2_core::compute::proto::health::{Health, LeftoverProc, Leftovers};
    use k2_core::compute::store::JobRow;

    fn row(id: &str, state: &str, started: Option<i64>, node_queued: bool) -> JobRow {
        JobRow {
            id: id.into(),
            state: state.into(),
            created_at: 100,
            started_at: started,
            node_queued,
            plan_json: r#"{"limits":{"max_secs":60,"cpu_millis":8000,"mem_bytes":17179869184,"disk_bytes":0,"log_cap_bytes":1}}"#.into(),
            ..Default::default()
        }
    }

    /// 0.46.16: the jobs holding a node's reservation, oldest start first,
    /// with what each reserved; a job the node still queues holds nothing.
    #[test]
    fn reserved_by_names_the_holding_jobs_and_skips_node_queued_ones() {
        let rows = vec![row("bbbbbbbb22222222", "running", Some(300), false), row("aaaaaaaa11111111", "running", Some(200), false), row("cccccccc33333333", "assigned", None, true)];
        let v = reserved_by_json(&rows);
        let list = v.as_array().unwrap();
        assert_eq!(list.len(), 2, "{v}");
        assert_eq!(list[0]["short"], "aaaaaaaa");
        assert_eq!(list[0]["startedAt"], 200);
        assert_eq!(list[0]["createdAt"], 100);
        assert_eq!(list[0]["cpuMillis"], 8000);
        assert_eq!(list[0]["memBytes"], 16u64 << 30);
        assert_eq!(list[1]["short"], "bbbbbbbb");
        let mut bad = row("dddddddd44444444", "running", Some(1), false);
        bad.plan_json = "not json".into();
        let v = reserved_by_json(&[bad]);
        assert!(v[0]["cpuMillis"].is_null() && v[0]["memBytes"].is_null(), "unknown limits stay null: {v}");
    }

    /// The node's leftover check reaches `nodes` only from a fresh report.
    #[test]
    fn leftovers_come_from_a_fresh_health_report_only() {
        let h = Health {
            leftovers: Some(Leftovers { count: 1, procs: vec![LeftoverProc { pid: 42, age_secs: Some(9000), cmd: "sleep 3600".into(), job_id: Some("j".into()) }] }),
            ..Default::default()
        };
        let v = leftovers_json(Some(&(1000, h.clone())), 1000 + 60);
        assert_eq!(v["count"], 1);
        assert_eq!(v["procs"][0]["pid"], 42);
        assert_eq!(v["procs"][0]["job_id"], "j");
        assert!(leftovers_json(Some(&(1000, h)), 1000 + 901).is_null(), "a stale report says nothing");
        assert!(leftovers_json(Some(&(1000, Health::default())), 1000).is_null(), "an older node runs no check");
        assert!(leftovers_json(None, 1000).is_null());
    }
}

#[cfg(test)]
mod run_time_tests {
    use super::run_and_queue_secs;
    use k2_core::compute::store::JobRow;

    fn row(state: &str, assigned: Option<i64>, started: Option<i64>, node_queued: bool) -> JobRow {
        JobRow { id: "j".into(), state: state.into(), created_at: 1000, assigned_at: assigned, started_at: started, node_queued, ..Default::default() }
    }

    /// `k2 compute status`: a running job's time is from its real start,
    /// never from submit or from entering a node's queue (a job queued 10
    /// min on a one-job node looked as if it ran beside the job before it);
    /// the wait before it is its own number.
    #[test]
    fn running_time_counts_from_the_start_and_the_wait_is_separate() {
        // Submitted at 1000, sent at 1010, started at 1600; now 1700.
        assert_eq!(run_and_queue_secs(&row("running", Some(1010), Some(1600), false), 1700), (Some(100), 600));
        // Still waiting in a shared node's queue (assigned, node_queued).
        assert_eq!(run_and_queue_secs(&row("assigned", Some(1010), None, true), 1700), (None, 700));
        // Sent to a solo node, not started yet (preparing its source).
        assert_eq!(run_and_queue_secs(&row("preparing", Some(1010), None, false), 1700), (None, 700));
        // Queued on this server.
        assert_eq!(run_and_queue_secs(&row("queued", None, None, false), 1300), (None, 300));
    }
}

#[cfg(test)]
mod stall_hint_tests {
    use super::stall_hint;
    use k2_core::compute::proto::stall::{detail, StallRule, HOW_TO_SET};
    use k2_core::compute::store::JobRow;

    /// `get`'s hint for a stall end names the rule that fired and how to
    /// set the limit; any other end has none from here.
    #[test]
    fn a_stall_end_hints_its_rule_and_the_flag() {
        let row = |state: &str, reason: &str, d: Option<String>| JobRow { id: "j".into(), state: state.into(), reason: Some(reason.into()), detail: d, ..Default::default() };
        let h = stall_hint(&row("timeout", "stalled", Some(detail(StallRule::CpuUnreadable, 1800, 0)))).expect("a hint");
        assert_eq!(h, format!("stopped by the stall guard: no output for its whole --stall-timeout, and the node couldn't read its CPU (silence alone ends a job there); {HOW_TO_SET}"));
        let old = stall_hint(&row("timeout", "stalled", Some("no output for 1800s".into()))).expect("a hint");
        assert!(old.contains("no output for its whole --stall-timeout; set it with --stall-timeout"), "{old}");
        assert_eq!(stall_hint(&row("timeout", "timeout", None)), None);
        assert_eq!(stall_hint(&row("failed", "mem_cap", None)), None);
    }
}
