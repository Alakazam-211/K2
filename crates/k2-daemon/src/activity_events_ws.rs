//! `WS /cli/activity/events?workspace=` — agent working for one room.
//!
//! Agent frames (prd-daemon-activity-and-thread-working-v1 AP2, A37) are
//! the guest projection of the daemon's activity rows: each
//! `activity_changed` on the session-event bus whose row belongs to the
//! room becomes
//! `{"kind":"session_activity_changed","workspace":"<handle>","agentName",
//! "paneGroupId","status","since","counts","serverNow"}`, and only when
//! `status`, `since` or `counts` changed for that session. `counts`
//! (0.45.2) is `{subagents, tools, commands}`: live subagents, and this
//! turn's lead tool calls and shell commands. Numbers only: tool names,
//! arguments, text and reasons never reach an app. A counts-only change
//! goes out at most once per second per session ([`COUNTS_THROTTLE_MS`],
//! the last value always delivered); a status change goes out at once
//! with the latest counts. `status` is
//! `working` (working or monitoring) | `permission` (waiting) | `idle` |
//! `unknown` (unverifiable: no evidence for 30 min, Q9); `since` is the
//! turn start while the lead works a turn, else null. A removed row the
//! socket last called anything but idle goes out once as `idle`. A row
//! belongs to the room when its project is the room, or (a session
//! outside every registered project) when its path is the room root, a
//! worktree root from `tree_roots`, or under one of those, on a path
//! boundary. No path, id, reason or tool name is on the wire. The
//! old title-only `session_activity_changed` bus event no longer feeds
//! this socket (RL5 compat stays for older clients of the bus only).
//! `GET /cli/activity/snapshot?workspace=` is the same projection for the
//! whole room (AP3, `activity_routes`).
//!
//! Skin: pass `Some(SkinPass)`. Room, then `activity:read` OR
//! `heartbeats:read` (AH20/AH29), both before `accept_async`. Each frame
//! then needs its own cap: `session_activity_changed` → `activity:read`,
//! `heartbeat_changed` → `heartbeats:read`. Owner/Connect: `None` (both
//! kinds; still requires `workspace=`).
//!
//! Heartbeat frames (prd-app-heartbeats-surface-v1 AH21): one guest kind,
//! `{"kind":"heartbeat_changed","workspace":"<handle>"}` from
//! `heartbeat_roster_changed` (no row data — refetch), plus `name` and
//! `live` from `heartbeat_state_changed`. A frame belongs to the room when
//! its project id is the room's; a roster event with an empty project id
//! falls back to its path equal to the room root. No path on the wire.
//! Roster frames are coalesced to one per room per 250 ms (AH31), with a
//! trailing frame so the last change is never lost.
//!
//! Ticket frames (prd-app-tickets-websocket-v1, 0.43.3): `tickets:read`
//! also opens the socket, and each `ticket_changed` session event whose
//! `projectId` is the room's becomes
//! `{"kind":"ticket_changed","workspace":"<handle>","id","change","status",
//! "via","hasBrief"}`. Ids and metadata only: no title, body, comment
//! text, assignee names or brief HTML (refetch `show`; the brief stays
//! `show?brief=1`). Not coalesced: one stored mutation, one frame.
//!
//! Roster nudge (0.45.5 app identity surface; room-scope surfaces R27):
//! `{"kind":"rooms_changed"}` with no other key, sent on every open socket
//! whose pass holds a room whose agent's name, color, picture or handle
//! just changed (`agent_identity_changed` on the bus). Any socket cap is
//! enough: the pass can already read that agent in `GET /cli/skin/agents`.
//! The app refetches `skin/agents` (or `GET /cli/agent/identity`). An
//! owner/Connect socket gets it for its own room only.
//!
//! Read frames (app-read-state-v1, 0.46.3): a pass holding `thread:read`
//! in the room gets `{"kind":"read","workspace",…}` ([`read_frame_json`])
//! when its OWN reader's cursor or mute moves in the room's Thread on any
//! surface (another session, device, App or door of the same guest).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use k2_core::activity::Display;
use k2_core::log_debug;
use k2_core::skin::SkinPass;

use crate::activity_events::{ActivityCounts, RowView};
use crate::fs_routes::{resolve_owner_workspace, resolve_skin_workspace, SkinWorkspace};
use crate::session_events::{self, SessionEvent};

/// Wire path. Not `/cli/sessions/events`.
pub const ACTIVITY_EVENTS_WS_PATH: &str = "/cli/activity/events";

/// RL6 / A30: sent to a guest socket that fell behind the bus, just
/// before it is closed with 4008. The app re-opens and re-reads.
pub const RESYNC_FRAME: &str = r#"{"kind":"resync"}"#;

/// AH29 — the caps that open this socket (any one, in the room).
/// `tickets:read` joined in 0.43.3 (prd-app-tickets-websocket-v1).
pub const SOCKET_CAPS: [&str; 4] = [
    crate::skin_routes::ACTIVITY_READ,
    k2_core::skin::CAP_HEARTBEATS_READ,
    crate::skin_routes::TICKETS_READ,
    k2_core::skin::CAP_ROOM_MEMBERS,
];

/// AH20/AH29 refusal cap text: names every socket cap, so the 403 says
/// `missing capability activity:read, heartbeats:read, tickets:read or room:members`.
pub const SOCKET_CAPS_TEXT: &str = "activity:read, heartbeats:read, tickets:read or room:members";

/// 0.45.2 — at most one counts-only `session_activity_changed` per session
/// per this (ms); the last value always goes out (a trailing frame).
pub const COUNTS_THROTTLE_MS: i64 = 1_000;

/// R27 — the pass-level roster nudge. No room, name or handle on the wire.
pub const ROOMS_CHANGED_FRAME: &str = r#"{"kind":"rooms_changed"}"#;

/// R27 — does an `agent_identity_changed` for `changed` reach this socket?
/// An App pass: when it holds that room. Owner/Connect: its own room only.
pub fn rooms_changed_reaches(skin_pass: Option<&SkinPass>, socket_room: &str, changed: &str) -> bool {
    let changed = changed.trim();
    if changed.is_empty() {
        return false;
    }
    match skin_pass {
        Some(pass) => pass.has_room(changed),
        None => changed == socket_room,
    }
}

/// app-read-state-v1 (0.46.3) — a pass's own read cursor or mute moved in
/// this room's Thread (on any surface): `{"kind":"read","workspace":
/// "<handle>", id, addr, lastReadSeq, lastSeq, unread, waiting, muted,
/// mutedUntil?, total, waitingTotal}`. Totals are over the pass's own
/// rooms only (R3). Only a socket whose pass holds `thread:read` in the
/// room gets it; owner/Connect sockets read `thread_read` on
/// `/cli/sessions/events` instead.
pub fn read_frame_json(wire_workspace: &str, mut body: serde_json::Map<String, serde_json::Value>) -> String {
    body.insert("kind".into(), serde_json::json!("read"));
    body.insert("workspace".into(), serde_json::json!(wire_workspace));
    serde_json::Value::Object(body).to_string()
}

/// Room-scope R9 (0.46.1) — the room's access list may have changed: a
/// pass holding `room:members` in this room (or the owner) refetches
/// `room.members`. A bus event for another room never reaches it; one for
/// "any room" (`None`) reaches every room.
pub fn members_changed_frame(socket_room: &str, wire_workspace: &str, event: &SessionEvent) -> Option<String> {
    let SessionEvent::RoomMembersChanged { room } = event else { return None };
    if room.as_deref().is_some_and(|r| r != socket_room) {
        return None;
    }
    Some(serde_json::json!({ "kind": "room_members_changed", "workspace": wire_workspace }).to_string())
}

/// Room-scope R16 (0.46.1) — an App went live in this room: the frame for
/// the App's own pass, its guests and the owner (never another App's), or
/// `None`.
pub fn app_deployed_frame(
    socket_room: &str,
    wire_workspace: &str,
    skin_pass: Option<&SkinPass>,
    link_app: Option<&str>,
    event: &SessionEvent,
) -> Option<String> {
    let SessionEvent::AppDeployed { app_id, service_id, project_id, .. } = event else { return None };
    if project_id != socket_room || !crate::apps::surfaces::deployed_reaches(skin_pass, link_app, app_id, service_id) {
        return None;
    }
    Some(serde_json::json!({ "kind": "app_deployed", "workspace": wire_workspace, "app": app_id }).to_string())
}

/// AH31 — at most one roster-derived `heartbeat_changed` per room per this.
pub const HEARTBEAT_COALESCE: std::time::Duration = std::time::Duration::from_millis(250);

/// What a heartbeat event means for one room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeartbeatFrame {
    /// `heartbeat_roster_changed` → refetch (coalesced).
    Roster,
    /// `heartbeat_state_changed` → sent as-is.
    State(String),
}

/// AH21 — map a heartbeat event to a guest frame for the room
/// (`project_id`, `room_root`), or `None` (other room / other kind).
pub fn heartbeat_frame(
    project_id: &str,
    room_root: &str,
    wire_workspace: &str,
    event: &SessionEvent,
) -> Option<HeartbeatFrame> {
    match event {
        SessionEvent::HeartbeatRosterChanged {
            workspace_path,
            project_id: pid,
        } => {
            let ours = if pid.trim().is_empty() {
                same_path(workspace_path, room_root)
            } else {
                pid == project_id
            };
            ours.then_some(HeartbeatFrame::Roster)
        }
        SessionEvent::HeartbeatStateChanged {
            project,
            agent,
            live,
            ..
        } => (project == project_id).then(|| {
            HeartbeatFrame::State(
                serde_json::json!({
                    "kind": "heartbeat_changed",
                    "workspace": wire_workspace,
                    "name": agent,
                    "live": live,
                })
                .to_string(),
            )
        }),
        _ => None,
    }
}

/// prd-app-tickets-websocket-v1 — the guest frame for a ticket event in
/// this room (`project_id`), or `None` (other room / other kind). Matches
/// on the project id only: a ticket belongs to exactly one room.
pub fn ticket_frame(project_id: &str, wire_workspace: &str, event: &SessionEvent) -> Option<String> {
    let SessionEvent::TicketChanged {
        project_id: pid,
        id,
        change,
        status,
        via,
        has_brief,
    } = event
    else {
        return None;
    };
    if project_id.trim().is_empty() || pid != project_id {
        return None;
    }
    Some(
        serde_json::json!({
            "kind": "ticket_changed",
            "workspace": wire_workspace,
            "id": id,
            "change": change,
            "status": status,
            "via": via,
            "hasBrief": has_brief,
        })
        .to_string(),
    )
}

/// The roster frame text (no row data).
pub fn heartbeat_roster_json(wire_workspace: &str) -> String {
    serde_json::json!({ "kind": "heartbeat_changed", "workspace": wire_workspace }).to_string()
}

/// Canonical path equality (`/tmp` vs `/private/tmp`).
fn same_path(a: &str, b: &str) -> bool {
    if slash(a).is_empty() || slash(b).is_empty() {
        return false;
    }
    if slash(a) == slash(b) {
        return true;
    }
    match (dunce::canonicalize(&a.trim()), dunce::canonicalize(&b.trim())) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn slash(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_string()
}

/// `/sales` matches `/sales` and `/sales/app`. It does not match `/sales-other`.
fn boundary(path: &str, root: &str) -> bool {
    let path = slash(path);
    let root = slash(root);
    !root.is_empty() && k2_core::paths::is_under(&path, &root)
}

/// True when `cwd` is a root or a directory under one, on a path boundary.
/// Canonicalize when the path exists so `/tmp` and `/private/tmp` agree.
pub fn cwd_under_any_root(cwd: &str, roots: &[PathBuf]) -> bool {
    if slash(cwd).is_empty() {
        return false;
    }
    let cwd_canon = dunce::canonicalize(&Path::new(cwd.trim()))
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    for root in roots {
        let root_s = root.to_string_lossy().into_owned();
        if boundary(cwd, &root_s) {
            return true;
        }
        if let Some(ref cc) = cwd_canon {
            if boundary(cc, &root_s) {
                return true;
            }
        }
        if let Ok(rc) = dunce::canonicalize(&root) {
            let rs = rc.to_string_lossy().into_owned();
            if boundary(cwd, &rs) {
                return true;
            }
            if let Some(ref cc) = cwd_canon {
                if boundary(cc, &rs) {
                    return true;
                }
            }
        }
    }
    false
}

/// AP2: a display in the app vocabulary. `permission` (Q17) and
/// `unknown` (Q9) are new for apps in 0.45; `monitoring` stays `working`.
pub fn guest_status(d: Display) -> &'static str {
    match d {
        Display::Working | Display::Monitoring => "working",
        Display::Waiting => "permission",
        Display::Idle => "idle",
        Display::Unverifiable => "unknown",
    }
}

/// AP2: the turn start while the lead is working a turn, else `None`
/// (the RL1 rollup `since` rule, per session).
pub fn guest_since(view: &RowView) -> Option<i64> {
    if view.display == Display::Working {
        view.turn_started_at
    } else {
        None
    }
}

/// One session as an app sees it (AP2 / AP3). Everything else on the row
/// stays in the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestSession {
    pub agent_name: String,
    pub pane_group_id: Option<String>,
    pub status: &'static str,
    pub since: Option<i64>,
    /// `counts` (0.45.2): live subagents, this turn's lead tool calls and
    /// shell commands. Numbers only.
    pub counts: ActivityCounts,
}

impl GuestSession {
    pub fn of(view: &RowView) -> Self {
        Self {
            agent_name: view.agent_name.clone(),
            pane_group_id: session_events::pane_group_id_from_agent(&view.agent_name),
            status: guest_status(view.display),
            since: guest_since(view),
            counts: view.counts,
        }
    }

    /// The session went away.
    fn gone(prev: &GuestSession) -> Self {
        Self { status: "idle", since: None, counts: ActivityCounts::default(), ..prev.clone() }
    }

    /// Same app-visible state apart from `counts` (a counts-only change
    /// is throttled; anything else goes out at once).
    fn same_but_counts(&self, other: &GuestSession) -> bool {
        self.agent_name == other.agent_name
            && self.pane_group_id == other.pane_group_id
            && self.status == other.status
            && self.since == other.since
    }

    /// AP2 frame (§7.7).
    pub fn frame_json(&self, wire_workspace: &str, server_now: i64) -> String {
        serde_json::json!({
            "kind": "session_activity_changed",
            "workspace": wire_workspace,
            "agentName": self.agent_name,
            "paneGroupId": self.pane_group_id,
            "status": self.status,
            "since": self.since,
            "counts": self.counts.to_json(),
            "serverNow": server_now,
        })
        .to_string()
    }

    /// AP3 `sessions[]` entry (§7.7).
    pub fn snapshot_json(&self) -> serde_json::Value {
        serde_json::json!({
            "agentName": self.agent_name,
            "paneGroupId": self.pane_group_id,
            "status": self.status,
            "since": self.since,
            "counts": self.counts.to_json(),
        })
    }
}

/// The room's roots for path-keyed rows: its root and worktree roots.
/// A DB error is no roots (the row is dropped, fail closed).
pub fn room_roots(project_id: &str) -> Vec<PathBuf> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_resources::tree_roots(&conn, project_id).unwrap_or_default()
}

/// Whether a row belongs to the room `project_id`: its project is the
/// room, or it has no project and its path is under one of `roots()`
/// (read only for those rows).
pub fn row_in_room(view: &RowView, project_id: &str, roots: impl FnOnce() -> Vec<PathBuf>) -> bool {
    match view.project_id.as_deref() {
        Some(pid) => !project_id.trim().is_empty() && pid == project_id,
        None => view
            .workspace_path
            .as_deref()
            .is_some_and(|p| cwd_under_any_root(p, &roots())),
    }
}

/// The room's live rows, from the store.
pub fn room_rows(project_id: &str) -> Vec<RowView> {
    let views: Vec<RowView> = crate::activity_store::rows_json()
        .iter()
        .filter_map(RowView::from_json)
        .collect();
    let mut roots: Option<Vec<PathBuf>> = None;
    views
        .into_iter()
        .filter(|v| {
            row_in_room(v, project_id, || roots.get_or_insert_with(|| room_roots(project_id)).clone())
        })
        .collect()
}

/// What one socket last told its app, per session id, so a frame goes out
/// only when the app-visible state changed (AP2).
///
/// Counts throttle (0.45.2): a change to `counts` alone goes out at most
/// once per [`COUNTS_THROTTLE_MS`] per session; inside the window the
/// newest state is held ([`GuestActivity::next_flush_at`]) and sent when
/// the window ends ([`GuestActivity::flush_due`]), so the last value is
/// never lost. Any other change (status, `since`) goes out at once and
/// carries the latest counts. The clock is the caller's (`now`, unix ms).
#[derive(Debug, Default)]
pub struct GuestActivity {
    sent: HashMap<String, GuestSession>,
    /// When this socket last sent a frame for each session.
    sent_at: HashMap<String, i64>,
    /// A counts-only change the throttle is holding: the newest state.
    owed: HashMap<String, GuestSession>,
}

impl GuestActivity {
    /// Start from the room's live rows, so a session the app already has
    /// from its snapshot is not re-sent unchanged and its removal is known.
    pub fn seed(project_id: &str) -> Self {
        let sent = room_rows(project_id)
            .iter()
            .map(|v| (v.session_id.clone(), GuestSession::of(v)))
            .collect();
        Self { sent, ..Self::default() }
    }

    fn send(&mut self, sid: String, next: GuestSession, wire_workspace: &str, now: i64) -> String {
        let frame = next.frame_json(wire_workspace, now);
        self.owed.remove(&sid);
        self.sent_at.insert(sid.clone(), now);
        self.sent.insert(sid, next);
        frame
    }

    /// When a held counts change is due, if one is held.
    pub fn next_flush_at(&self) -> Option<i64> {
        self.owed
            .keys()
            .map(|sid| self.sent_at.get(sid).copied().unwrap_or(i64::MIN / 2) + COUNTS_THROTTLE_MS)
            .min()
    }

    /// The held counts changes whose window has ended by `now`, as frames
    /// (oldest session id first).
    pub fn flush_due(&mut self, wire_workspace: &str, now: i64) -> Vec<String> {
        let mut due: Vec<String> = self
            .owed
            .keys()
            .filter(|sid| self.sent_at.get(*sid).map_or(true, |t| now - t >= COUNTS_THROTTLE_MS))
            .cloned()
            .collect();
        due.sort();
        due.into_iter()
            .filter_map(|sid| {
                let next = self.owed.remove(&sid)?;
                Some(self.send(sid, next, wire_workspace, now))
            })
            .collect()
    }

    /// The frame for one bus event, or `None` (other kind, other room, or
    /// nothing the app can see changed).
    pub fn on_event(
        &mut self,
        project_id: &str,
        wire_workspace: &str,
        event: &SessionEvent,
        server_now: i64,
    ) -> Option<String> {
        let SessionEvent::ActivityChanged { row, removed, .. } = event else {
            return None;
        };
        if let Some(row) = row {
            let view = RowView::from_json(row)?;
            if !self.sent.contains_key(&view.session_id)
                && !row_in_room(&view, project_id, || room_roots(project_id))
            {
                return None;
            }
            let next = GuestSession::of(&view);
            let sid = view.session_id;
            match self.sent.get(&sid) {
                Some(prev) if *prev == next => {
                    // Back to what the app already has: nothing is owed.
                    self.owed.remove(&sid);
                    return None;
                }
                Some(prev) if prev.same_but_counts(&next) => {
                    let recent = self.sent_at.get(&sid).is_some_and(|t| server_now - t < COUNTS_THROTTLE_MS);
                    if recent {
                        self.owed.insert(sid, next);
                        return None;
                    }
                }
                _ => {}
            }
            return Some(self.send(sid, next, wire_workspace, server_now));
        }
        let sid = removed.as_deref()?;
        self.owed.remove(sid);
        self.sent_at.remove(sid);
        let prev = self.sent.remove(sid)?;
        (prev.status != "idle").then(|| GuestSession::gone(&prev).frame_json(wire_workspace, server_now))
    }
}

async fn write_http(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{frame}Connection: close\r\n\r\n{body}",
        body.len(),
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    );
    crate::routes::http::refuse_upgrade(stream, &resp).await;
    let _ = stream.flush().await;
}

/// WS handler. Dispatcher already token-authed. Requires `workspace=`.
/// Skin: room, then `activity:read`, both before upgrade.
pub async fn serve_activity_events_connection(
    stream: &mut TcpStream,
    params: HashMap<String, String>,
    mut skin_pass: Option<SkinPass>,
    skin_raw: Option<String>,
    mut login: Option<crate::socket_access::LoginCheck>,
) {
    let workspace_q = params
        .get("workspace")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(workspace_q) = workspace_q else {
        log_debug!("[daemon/activity_events_ws] missing workspace=");
        write_http(
            stream,
            "400 Bad Request",
            r#"{"error":"missing workspace query parameter"}"#,
        )
        .await;
        return;
    };

    let resolved: SkinWorkspace = if let Some(ref pass) = skin_pass {
        match resolve_skin_workspace(pass, &workspace_q) {
            Ok(ws) => {
                // AH29: any one of the socket caps opens it; each frame
                // checks its own below.
                if !pass.has_any_cap_in_room(&ws.project_id, &SOCKET_CAPS) {
                    let r = crate::skin_routes::missing_cap_response(SOCKET_CAPS_TEXT);
                    write_http(stream, r.status, &r.body).await;
                    return;
                }
                ws
            }
            Err(r) => {
                write_http(stream, r.status, &r.body).await;
                return;
            }
        }
    } else {
        match resolve_owner_workspace(&workspace_q) {
            Ok(ws) => ws,
            Err(r) => {
                write_http(stream, r.status, &r.body).await;
                return;
            }
        }
    };

    let wire_workspace = if resolved.handle.is_empty() {
        workspace_q.clone()
    } else {
        resolved.handle.clone()
    };
    let project_id = resolved.project_id.clone();
    let room_root = resolved.path.clone();
    let (mut want_activity, mut want_heartbeats, mut want_tickets) = match skin_pass {
        Some(ref pass) => (
            pass.has_cap_in_room(&project_id, crate::skin_routes::ACTIVITY_READ),
            pass.has_cap_in_room(&project_id, k2_core::skin::CAP_HEARTBEATS_READ),
            pass.has_cap_in_room(&project_id, crate::skin_routes::TICKETS_READ),
        ),
        None => (true, true, true),
    };
    // Room-scope R9/R16 (0.46.1).
    let mut want_members = skin_pass.as_ref().is_none_or(|p| p.has_cap_in_room(&project_id, k2_core::skin::CAP_ROOM_MEMBERS));
    let link = crate::apps::gateway::current();
    let link_app = link.as_ref().map(|l| l.app_id.clone());
    crate::apps::surfaces::install_listener();
    // app-read-state-v1 (0.46.3): a pass with `thread:read` in this room
    // hears its own reader's cursor or mute moving in the room's Thread.
    let mut read_key = skin_pass
        .as_ref()
        .filter(|p| p.has_cap_in_room(&project_id, k2_core::skin::CAP_THREAD_READ))
        .map(crate::read_routes::guest_person_key);
    let mut read_rx = crate::read_live::subscribe_guest();

    let ws = match tokio_tungstenite::accept_async(&mut *stream).await {
        Ok(ws) => ws,
        Err(e) => {
            log_debug!("[daemon/activity_events_ws] handshake failed: {e}");
            return;
        }
    };
    let (mut write, mut read) = ws.split();
    let mut rx = session_events::subscribe();
    // AP2: seeded after subscribing, so no change falls between the two.
    let mut guest = GuestActivity::seed(&project_id);
    // AH31: last roster frame sent, and a trailing frame owed.
    let mut last_roster: Option<tokio::time::Instant> = None;
    let mut roster_owed = false;
    let mut recheck = crate::socket_access::tick();

    let mut skin_gate = crate::socket_access::SkinGate::default();
    let mut access = match skin_raw.clone() {
        Some(raw) => crate::access_live::PassWatch::open(link.clone(), raw).await,
        None => crate::access_live::PassWatch::off(),
    };
    // An App pass, as it is now: its flags follow, a lost cap stops that kind
    // of frame, and a socket with none of its caps left ends.
    macro_rules! guest_apply_or_close {
        ($now:expr, $generation:expr) => {
            match $now {
                crate::socket_access::RoomAccess::Still(fresh) => {
                    let had_activity = want_activity;
                    want_activity = fresh.has_cap_in_room(&project_id, crate::skin_routes::ACTIVITY_READ);
                    // `activity:read` just arrived: what this socket last
                    // sent is from before the gap, so start over from the
                    // room's rows, as a new socket does (AP2: already
                    // subscribed). Without it a session that ended in the
                    // gap never gets its removal. Off the async worker: it
                    // reads the store.
                    if want_activity && !had_activity {
                        let room = project_id.clone();
                        match tokio::task::spawn_blocking(move || GuestActivity::seed(&room)).await {
                            Ok(seeded) => guest = seeded,
                            Err(e) => {
                                // Never skip it silently: the client
                                // reconnects and reads the snapshot.
                                log_debug!("[daemon/activity_events_ws] re-seed failed: {e}; closing for resync");
                                let _ = write.send(Message::Close(None)).await;
                                break;
                            }
                        }
                    }
                    want_heartbeats = fresh.has_cap_in_room(&project_id, k2_core::skin::CAP_HEARTBEATS_READ);
                    want_tickets = fresh.has_cap_in_room(&project_id, crate::skin_routes::TICKETS_READ);
                    want_members = fresh.has_cap_in_room(&project_id, k2_core::skin::CAP_ROOM_MEMBERS);
                    read_key = fresh
                        .has_cap_in_room(&project_id, k2_core::skin::CAP_THREAD_READ)
                        .then(|| crate::read_routes::guest_person_key(&fresh));
                    skin_pass = Some(fresh);
                    skin_gate.settled($generation);
                }
                other => {
                    let _ = write.send(other.close_message()).await;
                    break;
                }
            }
        };
    }
    macro_rules! guest_recheck_or_close {
        () => {
            if let Some(raw) = skin_raw.as_ref() {
                let generation = skin_gate.generation();
                let now = crate::socket_access::room_access_now(link.clone(), raw.clone(), project_id.clone(), &SOCKET_CAPS).await;
                guest_apply_or_close!(now, generation);
            }
        };
    }
    // Before a frame leaves: this socket's caller, as it is now. Only when a
    // frame would go out (the bus is box-wide), and for a pass only once skin.db
    // has been written (counts frames are the busy ones).
    macro_rules! may_send_or_close {
        () => {
            if login.as_mut().is_some_and(|l| !l.frame_ok()) {
                let _ = write.send(crate::presence::session_revoked_close_message()).await;
                break;
            }
            if skin_gate.due() {
                guest_recheck_or_close!();
            }
        };
    }

    loop {
        let flush_at = if roster_owed {
            last_roster.map(|t| t + HEARTBEAT_COALESCE)
        } else {
            None
        };
        // A counts change the throttle is holding: wake when it is due.
        let counts_in = guest.next_flush_at().map(|at| {
            let wait = at - chrono::Utc::now().timestamp_millis();
            std::time::Duration::from_millis(wait.clamp(0, COUNTS_THROTTLE_MS) as u64)
        });
        tokio::select! {
            _ = access.changed() => {
                let (now, generation) = access.answer().room_access(&project_id, &SOCKET_CAPS);
                guest_apply_or_close!(now, generation);
            }
            _ = recheck.tick() => {
                if login.as_ref().is_some_and(|l| !l.valid_now()) {
                    let _ = write.send(crate::presence::session_revoked_close_message()).await;
                    break;
                }
                guest_recheck_or_close!();
            }
            _ = async {
                match counts_in {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                may_send_or_close!();
                let now = chrono::Utc::now().timestamp_millis();
                let mut closed = false;
                // Taken either way: what's held must not wake this loop again.
                let due = guest.flush_due(&wire_workspace, now);
                if !want_activity {
                    continue;
                }
                for frame in due {
                    if write.send(Message::Text(frame)).await.is_err() {
                        closed = true;
                        break;
                    }
                }
                if closed {
                    break;
                }
            }
            _ = async {
                match flush_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                roster_owed = false;
                may_send_or_close!();
                if !want_heartbeats {
                    continue;
                }
                last_roster = Some(tokio::time::Instant::now());
                if write.send(Message::Text(heartbeat_roster_json(&wire_workspace))).await.is_err() {
                    break;
                }
            }
            incoming = read.next() => {
                match incoming {
                    Some(Ok(Message::Ping(p))) => {
                        if write.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Text(_)))
                    | Some(Ok(Message::Binary(_))) | Some(Ok(Message::Frame(_))) => {}
                }
            }
            moved = crate::read_live::next_guest_move(&mut read_rx, read_key.as_deref()) => {
                may_send_or_close!();
                if read_key.is_none() {
                    continue;
                }
                let Some(pass) = skin_pass.clone() else { continue };
                let room = project_id.clone();
                let frame = tokio::task::spawn_blocking(move || {
                    // Only this room's Thread (its pinned Chat), R3.
                    if crate::overlay_routes::pinned_chat_of(&room).as_deref() != Some(moved.conversation_id.as_str()) {
                        return None;
                    }
                    crate::read_routes::guest_read_frame(&pass, &moved.conversation_id)
                })
                .await
                .ok()
                .flatten();
                if let Some(body) = frame {
                    if write.send(Message::Text(read_frame_json(&wire_workspace, body))).await.is_err() {
                        break;
                    }
                }
            }
            event = rx.recv() => {
                match event {
                    Ok(event) => {
                        if let SessionEvent::AgentIdentityChanged { project_id: ref changed, .. } = event {
                            if !rooms_changed_reaches(skin_pass.as_ref(), &project_id, changed) {
                                continue;
                            }
                            may_send_or_close!();
                            if !rooms_changed_reaches(skin_pass.as_ref(), &project_id, changed) {
                                continue;
                            }
                            if write.send(Message::Text(ROOMS_CHANGED_FRAME.to_string())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let SessionEvent::RoomMembersChanged { .. } = event {
                            // Fail closed: no room:members in this room, no frame.
                            if !want_members {
                                continue;
                            }
                            let Some(frame) = members_changed_frame(&project_id, &wire_workspace, &event) else {
                                continue;
                            };
                            may_send_or_close!();
                            if !want_members {
                                continue;
                            }
                            if write.send(Message::Text(frame)).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let SessionEvent::AppDeployed { .. } = event {
                            if app_deployed_frame(&project_id, &wire_workspace, skin_pass.as_ref(), link_app.as_deref(), &event).is_none() {
                                continue;
                            }
                            may_send_or_close!();
                            let Some(frame) =
                                app_deployed_frame(&project_id, &wire_workspace, skin_pass.as_ref(), link_app.as_deref(), &event)
                            else {
                                continue;
                            };
                            if write.send(Message::Text(frame)).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if let SessionEvent::TicketChanged { .. } = event {
                            // Fail closed: no tickets:read in this room, no frame.
                            if !want_tickets {
                                continue;
                            }
                            let Some(frame) = ticket_frame(&project_id, &wire_workspace, &event) else {
                                continue;
                            };
                            may_send_or_close!();
                            if !want_tickets {
                                continue;
                            }
                            if write.send(Message::Text(frame)).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if want_heartbeats {
                            let beat = heartbeat_frame(&project_id, &room_root, &wire_workspace, &event);
                            if beat.is_some() {
                                may_send_or_close!();
                                if !want_heartbeats {
                                    continue;
                                }
                            }
                            match beat {
                                Some(HeartbeatFrame::Roster) => {
                                    let now = tokio::time::Instant::now();
                                    let recent = last_roster
                                        .is_some_and(|t| now.duration_since(t) < HEARTBEAT_COALESCE);
                                    if recent {
                                        roster_owed = true;
                                    } else {
                                        last_roster = Some(now);
                                        if write
                                            .send(Message::Text(heartbeat_roster_json(&wire_workspace)))
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                    continue;
                                }
                                Some(HeartbeatFrame::State(text)) => {
                                    if write.send(Message::Text(text)).await.is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                None => {}
                            }
                        }
                        if !want_activity {
                            continue;
                        }
                        let now = chrono::Utc::now().timestamp_millis();
                        let Some(frame) = guest.on_event(&project_id, &wire_workspace, &event, now) else {
                            continue;
                        };
                        may_send_or_close!();
                        if !want_activity {
                            continue;
                        }
                        if write.send(Message::Text(frame)).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        // RL6 / A30: frames were lost. Tell the app to
                        // re-pull its state, then close 4008 (never 4001,
                        // which means kicked).
                        let _ = write.send(Message::Text(RESYNC_FRAME.to_string().into())).await;
                        let _ = write.send(crate::session_events_ws::lagged_close_message()).await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::Duration;

    use futures_util::StreamExt;
    use k2_core::skin::{
        RoomPolicy, SkinPass, CAP_ACTIVITY_READ, CAP_FILES_READ, CAP_FILES_WRITE,
        CAP_HEARTBEATS_READ, CAP_HEARTBEATS_WRITE, CAP_THREAD_POST, CAP_THREAD_READ,
        CAP_TICKETS_POST, CAP_TICKETS_READ,
    };
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    fn session_pass(project_id: &str, caps: &[&str]) -> SkinPass {
        let mut room_policy = RoomPolicy::new();
        room_policy.insert(
            project_id.to_string(),
            caps.iter().map(|c| (*c).to_string()).collect(),
        );
        SkinPass {
            id: uuid::Uuid::new_v4().to_string(),
            principal_id: Some(uuid::Uuid::new_v4().to_string()),
            username: "guest".to_string(),
            caps: caps.iter().map(|c| (*c).to_string()).collect(),
            rooms: vec![project_id.to_string()],
            session: true,
            room_policy,
            app: "host".to_string(),
            room_paths: Default::default(),
            expires_at: None,
            chat: false,
        }
    }

    fn insert_project(path: &str, handle: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, handle, path, handle],
        )
        .expect("insert project");
        id
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "k2-activity-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dunce::canonicalize(&dir).expect("canon temp")
    }

    #[test]
    fn cwd_boundary_matches_root_subdir_and_worktree_not_sibling() {
        let roots = vec![PathBuf::from("/sales"), PathBuf::from("/wt/feat")];
        assert!(cwd_under_any_root("/sales", &roots));
        assert!(cwd_under_any_root("/sales/app", &roots));
        assert!(!cwd_under_any_root("/sales-other", &roots));
        assert!(!cwd_under_any_root("/sales-other/app", &roots));
        assert!(cwd_under_any_root("/wt/feat", &roots));
        assert!(cwd_under_any_root("/wt/feat/src", &roots));
        assert!(!cwd_under_any_root("/wt/feature", &roots));
        assert!(!cwd_under_any_root("", &roots));
    }

    async fn pre_upgrade(pass: Option<SkinPass>, workspace: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let workspace = workspace.to_string();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut params = HashMap::new();
            if !workspace.is_empty() {
                params.insert("workspace".to_string(), workspace);
            }
            serve_activity_events_connection(&mut stream, params, pass, None, None).await;
        });
        let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .expect("timed out — handler may have upgraded")
            .expect("read");
        assert!(n > 0, "empty pre-upgrade response");
        String::from_utf8(buf[..n].to_vec()).expect("utf8 response")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn thread_files_caps_do_not_open_activity_socket() {
        let dir = temp_dir("cap");
        let handle = format!("act{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id = insert_project(&dir.to_string_lossy(), &handle);
        for caps in [
            vec![CAP_THREAD_READ, CAP_THREAD_POST],
            vec![CAP_THREAD_READ, CAP_THREAD_POST, CAP_FILES_READ],
            vec![CAP_THREAD_READ, CAP_THREAD_POST, CAP_FILES_WRITE],
        ] {
            let raw = pre_upgrade(Some(session_pass(&id, &caps)), &handle).await;
            assert!(
                raw.starts_with("HTTP/1.1 403"),
                "caps {caps:?} must 403 before upgrade: {raw}"
            );
            assert!(
                raw.contains("missing capability activity:read"),
                "caps {caps:?}: {raw}"
            );
            assert!(!raw.contains("101"), "must not upgrade: {raw}");
            assert!(!raw.contains("skin_room"), "room is on the pass: {raw}");
        }
        let other = session_pass(&uuid::Uuid::new_v4().to_string(), &[CAP_ACTIVITY_READ]);
        let raw = pre_upgrade(Some(other), &handle).await;
        assert!(raw.starts_with("HTTP/1.1 403"), "{raw}");
        assert!(raw.contains("skin_room"), "{raw}");
        assert!(
            !raw.contains("missing capability"),
            "unknown room is skin_room, not a cap miss: {raw}"
        );
        assert!(!raw.contains("101"), "{raw}");
        let raw = pre_upgrade(Some(session_pass(&id, &[CAP_ACTIVITY_READ])), "").await;
        assert!(raw.starts_with("HTTP/1.1 400"), "{raw}");
        assert!(raw.contains("missing workspace"), "{raw}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn connect_room(
        pass: Option<SkinPass>,
        workspace: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let workspace = workspace.to_string();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut params = HashMap::new();
            params.insert("workspace".to_string(), workspace);
            serve_activity_events_connection(&mut stream, params, pass, None, None).await;
        });
        let (ws, resp) =
            tokio_tungstenite::connect_async(format!("ws://{addr}{ACTIVITY_EVENTS_WS_PATH}"))
                .await
                .expect("activity handshake");
        assert_eq!(resp.status(), 101, "upgrade status");
        ws
    }

    /// One `activity_changed` frame for a synthetic row (§7.2 subset the
    /// projection reads, plus fields an app must never see).
    fn row_event(sid: &str, agent: &str, project: Option<&str>, path: &str, display: &str, started: Option<i64>) -> SessionEvent {
        row_event_counts(sid, agent, project, path, display, started, (0, 0, 0))
    }

    /// `counts` = (subagents, tools, commands).
    fn row_event_counts(
        sid: &str,
        agent: &str,
        project: Option<&str>,
        path: &str,
        display: &str,
        started: Option<i64>,
        counts: (u64, u64, u64),
    ) -> SessionEvent {
        SessionEvent::ActivityChanged {
            seq: 1,
            instance_id: "test-instance".into(),
            row: Some(serde_json::json!({
                "sessionId": sid,
                "agentName": agent,
                "projectId": project,
                "workspacePath": path,
                "harness": "claude",
                "display": display,
                "lead": {"state": "working", "outcome": "none", "since": 1, "promptId": "p-secret"},
                "children": {"subagents": 2, "shells": 1, "monitors": 0, "crons": 0, "owed": 0, "waiting": 0},
                "counts": {"subagents": counts.0, "tools": counts.1, "commands": counts.2},
                "turnStartedAt": started,
                "evidenceAt": 5, "evidenceSource": "hook",
                "reason": "tool_running",
                "staleSince": null,
                "confirmed": true,
                "rev": 9,
            })),
            removed: None,
            turn_ended: None,
            workspace: Some(serde_json::json!({"projectId": project, "workspacePath": path, "display": display})),
            workspaces: None,
        }
    }

    fn removed_event(sid: &str) -> SessionEvent {
        SessionEvent::ActivityChanged {
            seq: 2,
            instance_id: "test-instance".into(),
            row: None,
            removed: Some(sid.to_string()),
            turn_ended: None,
            workspace: None,
            workspaces: None,
        }
    }

    fn emit_row(sid: &str, agent: &str, project: Option<&str>, path: &str, display: &str, started: Option<i64>) {
        session_events::emit(row_event(sid, agent, project, path, display, started))
            .expect("activity subscriber is connected");
    }

    async fn take_text(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        wait: Duration,
    ) -> Option<String> {
        match tokio::time::timeout(wait, ws.next()).await {
            Err(_) => None,
            Ok(Some(Ok(Message::Text(t)))) => Some(t.to_string()),
            Ok(Some(Ok(Message::Ping(_)))) => match tokio::time::timeout(wait, ws.next()).await {
                Err(_) => None,
                Ok(Some(Ok(Message::Text(t)))) => Some(t.to_string()),
                Ok(other) => panic!("unexpected after ping: {other:?}"),
            },
            Ok(other) => panic!("unexpected frame: {other:?}"),
        }
    }

    /// T-S8b (frame): exactly the documented keys, so a field added later
    /// fails here first.
    fn assert_guest_frame_keys(v: &serde_json::Value) {
        let mut keys: Vec<&str> = v.as_object().expect("object").keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["agentName", "counts", "kind", "paneGroupId", "serverNow", "since", "status", "workspace"],
            "guest frame keys: {v}"
        );
        let mut counts: Vec<&str> = v["counts"].as_object().expect("counts object").keys().map(String::as_str).collect();
        counts.sort_unstable();
        assert_eq!(counts, vec!["commands", "subagents", "tools"], "guest counts keys: {v}");
        for k in counts {
            assert!(v["counts"][k].is_u64(), "counts are numbers only: {v}");
        }
    }

    fn counts_of(v: &serde_json::Value) -> (u64, u64, u64) {
        let n = |k: &str| v["counts"][k].as_u64().unwrap_or_else(|| panic!("counts.{k}: {v}"));
        (n("subagents"), n("tools"), n("commands"))
    }

    /// 0.45.2 throttle, with an injected clock: a burst of counts-only
    /// changes is one frame now and one trailing frame with the last
    /// value; a status change goes out at once with the latest counts.
    #[test]
    fn counts_only_changes_are_throttled_with_a_trailing_frame() {
        let pid = "proj-throttle";
        let path = "/w/throttle";
        let mut g = GuestActivity::default();
        let ev = |display: &str, c: (u64, u64, u64)| row_event_counts("s1", "tab-t", Some(pid), path, display, Some(100), c);
        let parse = |t: String| -> serde_json::Value { serde_json::from_str(&t).expect("json") };

        // A new session goes out at once.
        let f = parse(g.on_event(pid, "room", &ev("working", (0, 1, 1)), 1_000).expect("first"));
        assert_guest_frame_keys(&f);
        assert_eq!(counts_of(&f), (0, 1, 1));
        assert_eq!(g.next_flush_at(), None);

        // A burst inside the window: nothing now, the newest is held.
        for (t, c) in [(1_100, (0, 2, 1)), (1_200, (1, 3, 2)), (1_300, (1, 4, 2))] {
            assert!(g.on_event(pid, "room", &ev("working", c), t).is_none(), "throttled at {t}");
        }
        assert_eq!(g.next_flush_at(), Some(2_000));
        assert!(g.flush_due("room", 1_999).is_empty(), "not before the window ends");
        let trailing = g.flush_due("room", 2_000);
        assert_eq!(trailing.len(), 1, "one trailing frame");
        let f = parse(trailing.into_iter().next().expect("trailing"));
        assert_guest_frame_keys(&f);
        assert_eq!(counts_of(&f), (1, 4, 2), "the last value is delivered");
        assert_eq!(f["serverNow"], 2_000);
        assert_eq!(g.next_flush_at(), None);
        assert!(g.flush_due("room", 9_000).is_empty(), "sent once");

        // Held again, then a status change: at once, with the latest counts.
        assert!(g.on_event(pid, "room", &ev("working", (1, 5, 3)), 2_100).is_none());
        let f = parse(g.on_event(pid, "room", &ev("waiting", (1, 6, 3)), 2_200).expect("status is immediate"));
        assert_eq!((f["status"].as_str(), counts_of(&f)), (Some("permission"), (1, 6, 3)));
        assert_eq!(g.next_flush_at(), None, "the status frame carried the held counts");

        // Outside the window a counts change goes out at once.
        assert!(g.on_event(pid, "room", &ev("waiting", (1, 7, 3)), 2_300).is_none());
        let f = parse(g.on_event(pid, "room", &ev("waiting", (1, 8, 4)), 3_250).expect("window over"));
        assert_eq!(counts_of(&f), (1, 8, 4));
        assert_eq!(g.next_flush_at(), None);

        // A held change that goes back to what the app has owes nothing.
        assert!(g.on_event(pid, "room", &ev("waiting", (1, 9, 4)), 3_300).is_none());
        assert!(g.on_event(pid, "room", &ev("waiting", (1, 8, 4)), 3_400).is_none());
        assert_eq!(g.next_flush_at(), None);

        // A removal drops anything held; the idle frame has zero counts.
        assert!(g.on_event(pid, "room", &ev("waiting", (2, 9, 5)), 3_500).is_none());
        let gone = parse(g.on_event(pid, "room", &removed_event("s1"), 3_600).expect("removal of a waiting row"));
        assert_guest_frame_keys(&gone);
        assert_eq!((gone["status"].as_str(), counts_of(&gone)), (Some("idle"), (0, 0, 0)));
        assert_eq!(g.next_flush_at(), None);
        assert!(g.flush_due("room", 10_000).is_empty());
    }

    /// Two sessions keep their own windows.
    #[test]
    fn counts_throttle_is_per_session() {
        let pid = "proj-throttle-2";
        let mut g = GuestActivity::default();
        let ev = |sid: &str, c: (u64, u64, u64)| row_event_counts(sid, &format!("tab-{sid}"), Some(pid), "/w/t2", "working", Some(1), c);
        assert!(g.on_event(pid, "room", &ev("a", (0, 1, 0)), 1_000).is_some());
        assert!(g.on_event(pid, "room", &ev("b", (0, 1, 0)), 1_500).is_some());
        assert!(g.on_event(pid, "room", &ev("a", (0, 2, 0)), 1_600).is_none());
        assert!(g.on_event(pid, "room", &ev("b", (0, 2, 0)), 1_700).is_none());
        assert_eq!(g.next_flush_at(), Some(2_000));
        let first = g.flush_due("room", 2_000);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains("\"tab-a\""), "{first:?}");
        assert_eq!(g.next_flush_at(), Some(2_500));
        let second = g.flush_due("room", 2_500);
        assert_eq!(second.len(), 1);
        assert!(second[0].contains("\"tab-b\""), "{second:?}");
    }

    /// The snapshot's `sessions[]` entry is the frame minus its envelope
    /// (`kind`, `workspace`, `serverNow`): same keys, same values.
    #[test]
    fn snapshot_entry_matches_the_frame() {
        let ev = row_event_counts("s1", "tab-par", Some("p"), "/w/p", "working", Some(42), (2, 14, 5));
        let SessionEvent::ActivityChanged { row: Some(row), .. } = &ev else { panic!("row event") };
        let session = GuestSession::of(&RowView::from_json(row).expect("view"));
        let mut frame: serde_json::Value = serde_json::from_str(&session.frame_json("room", 7)).expect("json");
        assert_guest_frame_keys(&frame);
        let obj = frame.as_object_mut().expect("object");
        for envelope in ["kind", "workspace", "serverNow"] {
            obj.remove(envelope).expect(envelope);
        }
        assert_eq!(frame, session.snapshot_json());
        assert_eq!(
            session.snapshot_json(),
            serde_json::json!({"agentName": "tab-par", "paneGroupId": "par", "status": "working", "since": 42,
                               "counts": {"subagents": 2, "tools": 14, "commands": 5}})
        );
    }

    /// AP2: the state words, `since`, change-only sends, removals, and
    /// nothing from other kinds (the compat title event included) or
    /// other rooms.
    #[test]
    fn guest_projection_maps_states_and_sends_only_app_visible_changes() {
        let root = temp_dir("proj");
        let wt = temp_dir("proj-wt");
        let handle = format!("gp{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id = insert_project(&root.to_string_lossy(), &handle);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES (?1, ?2, 'wt', ?3)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), id, wt.to_string_lossy().to_string()],
            )
            .expect("insert worktree");
        }
        let path = root.to_string_lossy().to_string();
        let mut g = GuestActivity::default();
        let mut send = |ev: &SessionEvent| -> Option<serde_json::Value> {
            g.on_event(&id, &handle, ev, 777).map(|t| serde_json::from_str(&t).expect("json"))
        };

        let f = send(&row_event("s1", "tab-p1", Some(&id), &path, "working", Some(100))).expect("working");
        assert_guest_frame_keys(&f);
        assert_eq!(
            f,
            serde_json::json!({"kind": "session_activity_changed", "workspace": handle, "agentName": "tab-p1",
                               "paneGroupId": "p1", "status": "working", "since": 100, "serverNow": 777,
                               "counts": {"subagents": 0, "tools": 0, "commands": 0}})
        );
        // A reason or roster-only change (same app-visible state): nothing.
        assert!(send(&row_event("s1", "tab-p1", Some(&id), &path, "working", Some(100))).is_none());
        // A new turn while still working: `since` moves.
        assert_eq!(send(&row_event("s1", "tab-p1", Some(&id), &path, "working", Some(200))).expect("new turn")["since"], 200);
        for (display, status) in [("waiting", "permission"), ("unverifiable", "unknown"), ("monitoring", "working"), ("idle", "idle")] {
            let f = send(&row_event("s1", "tab-p1", Some(&id), &path, display, Some(200))).expect(display);
            assert_guest_frame_keys(&f);
            assert_eq!(f["status"], status, "{display}: {f}");
            assert!(f["since"].is_null(), "since only while the lead works a turn ({display}): {f}");
        }
        // Idle → removal sends nothing more; working → removal sends idle once.
        assert!(send(&removed_event("s1")).is_none(), "already idle");
        send(&row_event("s2", "agent-chat", Some(&id), &path, "working", Some(300))).expect("pinned chat working");
        let gone = send(&removed_event("s2")).expect("removal of a working row");
        assert_guest_frame_keys(&gone);
        assert_eq!((gone["status"].as_str(), gone["since"].is_null(), gone["paneGroupId"].is_null()), (Some("idle"), true, true));
        assert!(send(&removed_event("s2")).is_none(), "once");
        assert!(send(&removed_event("never-seen")).is_none());

        // A session outside every project, under the room's worktree root.
        let f = send(&row_event("s3", "tab-w", None, &wt.join("src").to_string_lossy(), "working", Some(5))).expect("worktree");
        assert_eq!(f["status"], "working");
        // Other rooms, sibling paths, other kinds: nothing.
        let sibling = format!("{}-other", root.display());
        assert!(send(&row_event("s4", "tab-x", Some("another-project"), &path, "working", Some(1))).is_none());
        assert!(send(&row_event("s5", "tab-y", None, &sibling, "working", Some(1))).is_none());
        assert!(send(&SessionEvent::SessionActivityChanged {
            workspace_path: path.clone(),
            agent_name: "tab-compat".into(),
            pane_group_id: Some("compat".into()),
            status: "working".into(),
        })
        .is_none(), "the compat title event never reaches apps (A37)");
        assert!(send(&SessionEvent::MailChanged { reason: "x".into() }).is_none());
        assert!(
            send(&SessionEvent::JobsChanged { workspace_path: path.clone(), project_id: String::new() }).is_none(),
            "jobs_changed is not forwarded to App sockets in v1 (prd-heartbeat-when-v1 §4.5)"
        );
        assert!(
            send(&SessionEvent::DomainsChanged { reason: "status_changed".into(), apex: Some("x.example".into()) })
                .is_none(),
            "custom domains never reach app guests"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn guest_status_covers_every_display() {
        use Display::*;
        let pairs = [(Working, "working"), (Monitoring, "working"), (Waiting, "permission"), (Idle, "idle"), (Unverifiable, "unknown")];
        for (d, word) in pairs {
            assert_eq!(guest_status(d), word, "{d:?}");
        }
    }

    /// T-S8c (socket) + AP2 on the wire: room A hears only its rows, room B
    /// only its own; no path, id, reason or count is ever on a frame.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn room_sockets_hear_only_their_rows_from_the_store_events() {
        let root_a = temp_dir("room-a");
        let root_b = temp_dir("room-b");
        let handle_a = format!("aa{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let handle_b = format!("bb{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id_a = insert_project(&root_a.to_string_lossy(), &handle_a);
        let id_b = insert_project(&root_b.to_string_lossy(), &handle_b);
        let path_a = root_a.to_string_lossy().to_string();
        let path_b = root_b.to_string_lossy().to_string();

        let mut sock_a = connect_room(Some(session_pass(&id_a, &[CAP_ACTIVITY_READ])), &handle_a).await;
        let mut sock_b = connect_room(Some(session_pass(&id_b, &[CAP_ACTIVITY_READ])), &handle_b).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        let sid_a = uuid::Uuid::new_v4().to_string();
        let sid_b = uuid::Uuid::new_v4().to_string();
        emit_row(&sid_b, "tab-bob", Some(&id_b), &path_b, "waiting", Some(10));
        session_events::emit(SessionEvent::SessionActivityChanged {
            workspace_path: path_a.clone(),
            agent_name: "tab-compat".into(),
            pane_group_id: None,
            status: "working".into(),
        })
        .expect("compat emit");
        emit_row(&sid_a, "tab-ada", Some(&id_a), &path_a, "working", Some(42));

        let text = take_text(&mut sock_a, Duration::from_secs(2)).await.expect("room A frame");
        let v: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_guest_frame_keys(&v);
        assert_eq!((v["workspace"].as_str(), v["agentName"].as_str(), v["status"].as_str(), v["since"].as_i64()),
                   (Some(handle_a.as_str()), Some("tab-ada"), Some("working"), Some(42)), "{v}");
        assert_eq!(v["paneGroupId"], "ada");
        assert!(v["serverNow"].as_i64().is_some_and(|t| t > 0), "{v}");
        for secret in [path_a.as_str(), id_a.as_str(), sid_a.as_str(), "tool_running", "p-secret", "children", "shells", "hook"] {
            assert!(!text.contains(secret), "{secret} must not reach an app: {text}");
        }
        assert!(take_text(&mut sock_a, Duration::from_millis(300)).await.is_none(), "room A never hears room B or compat");

        let text_b = take_text(&mut sock_b, Duration::from_secs(2)).await.expect("room B frame");
        let vb: serde_json::Value = serde_json::from_str(&text_b).expect("json");
        assert_guest_frame_keys(&vb);
        assert_eq!((vb["agentName"].as_str(), vb["status"].as_str()), (Some("tab-bob"), Some("permission")), "{vb}");
        assert!(vb["since"].is_null(), "{vb}");
        assert!(take_text(&mut sock_b, Duration::from_millis(300)).await.is_none(), "room B never hears room A");

        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    fn identity_event(project_id: &str) -> SessionEvent {
        SessionEvent::AgentIdentityChanged {
            project_id: project_id.to_string(),
            workspace_path: "/somewhere/secret".into(),
            fields: vec!["displayName".into(), "name".into()],
            name: "Secret Name".into(),
            display_name: "Secret Name".into(),
            handle: "secret-handle".into(),
            color: "#123456".into(),
        }
    }

    /// 0.45.5 app identity surface (R27): `agent_identity_changed` becomes
    /// the bare `rooms_changed` nudge on every socket whose pass holds the
    /// changed room, whichever room the socket is on; an owner socket hears
    /// only its own room.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rooms_changed_reaches_every_socket_whose_pass_holds_the_room() {
        let root_a = temp_dir("rc-a");
        let root_b = temp_dir("rc-b");
        let handle_a = format!("ra{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let handle_b = format!("rb{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id_a = insert_project(&root_a.to_string_lossy(), &handle_a);
        let id_b = insert_project(&root_b.to_string_lossy(), &handle_b);

        let mut both_rooms = session_pass(&id_a, &[CAP_ACTIVITY_READ]);
        both_rooms.room_policy.insert(id_b.clone(), vec![CAP_THREAD_READ.to_string()]);
        both_rooms.rooms.push(id_b.clone());
        assert!(rooms_changed_reaches(Some(&both_rooms), &id_a, &id_b));
        assert!(!rooms_changed_reaches(Some(&session_pass(&id_a, &[CAP_ACTIVITY_READ])), &id_a, &id_b));
        assert!(rooms_changed_reaches(None, &id_a, &id_a));
        assert!(!rooms_changed_reaches(None, &id_a, &id_b));
        assert!(!rooms_changed_reaches(Some(&both_rooms), &id_a, "  "));

        let mut a_only = connect_room(Some(session_pass(&id_a, &[CAP_HEARTBEATS_READ])), &handle_a).await;
        let mut a_and_b = connect_room(Some(both_rooms), &handle_a).await;
        let mut owner_a = connect_room(None, &handle_a).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        // Other tests in this binary share the session bus: their frames
        // (members, deploys) may reach these sockets too. Only the
        // rooms_changed nudge is under test, so the others are skipped.
        session_events::emit(identity_event(&id_b)).expect("subscribers are connected");
        let text = next_rooms_changed(&mut a_and_b, Duration::from_secs(2)).await.expect("B is on this pass");
        assert_eq!(text, ROOMS_CHANGED_FRAME);
        assert!(next_rooms_changed(&mut a_only, Duration::from_millis(300)).await.is_none(), "B is not on this pass");
        assert!(next_rooms_changed(&mut owner_a, Duration::from_millis(300)).await.is_none(), "owner socket: own room only");

        session_events::emit(identity_event(&id_a)).expect("subscribers are connected");
        for sock in [&mut a_only, &mut a_and_b, &mut owner_a] {
            let text = next_rooms_changed(sock, Duration::from_secs(2)).await.expect("room A changed");
            let v: serde_json::Value = serde_json::from_str(&text).expect("json");
            assert_eq!(v, serde_json::json!({"kind": "rooms_changed"}), "no room, name or handle: {text}");
            for secret in ["Secret Name", "secret-handle", "/somewhere/secret", "#123456"] {
                assert!(!text.contains(secret), "{secret} never reaches an app socket: {text}");
            }
        }
        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    /// The next `rooms_changed` frame within `wait`, skipping any other
    /// frame (`kind` other than `rooms_changed`); `None` when none came.
    async fn next_rooms_changed(
        ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        wait: Duration,
    ) -> Option<String> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return None;
            }
            let text = take_text(ws, left).await?;
            let kind = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["kind"].as_str().map(str::to_string));
            if kind.as_deref() == Some("rooms_changed") {
                return Some(text);
            }
        }
    }

    fn emit_roster(path: &str, project_id: &str) {
        session_events::emit(SessionEvent::HeartbeatRosterChanged {
            workspace_path: path.to_string(),
            project_id: project_id.to_string(),
        })
        .expect("heartbeat subscriber is connected");
    }

    /// T11 (prd-app-heartbeats-surface-v1 AH20/AH21/AH29/AH31).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn heartbeat_frames_follow_their_own_cap_and_room() {
        let root_a = temp_dir("hb-a");
        let root_b = temp_dir("hb-b");
        let handle_a = format!("ha{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let handle_b = format!("hb{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id_a = insert_project(&root_a.to_string_lossy(), &handle_a);
        let id_b = insert_project(&root_b.to_string_lossy(), &handle_b);

        // Neither socket cap → 403 before upgrade, naming heartbeats:read.
        for caps in [
            vec![CAP_THREAD_READ, CAP_THREAD_POST],
            vec![CAP_FILES_READ, CAP_HEARTBEATS_WRITE],
        ] {
            let raw = pre_upgrade(Some(session_pass(&id_a, &caps)), &handle_a).await;
            assert!(raw.starts_with("HTTP/1.1 403"), "{caps:?}: {raw}");
            assert!(raw.contains("heartbeats:read"), "{caps:?}: {raw}");
            assert!(raw.contains("activity:read"), "{caps:?}: {raw}");
        }

        let mut hb_only = connect_room(Some(session_pass(&id_a, &[CAP_HEARTBEATS_READ])), &handle_a).await;
        let mut act_only = connect_room(Some(session_pass(&id_a, &[CAP_ACTIVITY_READ])), &handle_a).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        // Room B and agent activity never reach the heartbeats-only pass.
        emit_roster(&root_b.to_string_lossy(), &id_b);
        emit_row(&uuid::Uuid::new_v4().to_string(), "tab-ada", Some(&id_a), &root_a.to_string_lossy(), "working", Some(1));
        // A burst of five roster changes for room A: one frame now, one
        // trailing frame after the 250 ms window (AH31).
        for _ in 0..5 {
            emit_roster(&root_a.to_string_lossy(), &id_a);
        }
        let first = take_text(&mut hb_only, Duration::from_secs(2)).await.expect("first roster frame");
        let v: serde_json::Value = serde_json::from_str(&first).expect("json");
        assert_eq!(v, serde_json::json!({"kind": "heartbeat_changed", "workspace": handle_a}));
        let trailing = take_text(&mut hb_only, Duration::from_secs(2)).await.expect("trailing frame");
        let v: serde_json::Value = serde_json::from_str(&trailing).expect("json");
        assert_eq!(v, serde_json::json!({"kind": "heartbeat_changed", "workspace": handle_a}));
        assert!(
            take_text(&mut hb_only, Duration::from_millis(500)).await.is_none(),
            "a burst coalesces to two frames; no activity, no room B"
        );

        // Empty projectId falls back to the room root path.
        emit_roster(&root_a.to_string_lossy(), "");
        let fallback = take_text(&mut hb_only, Duration::from_secs(2)).await.expect("path fallback frame");
        assert!(fallback.contains("heartbeat_changed"), "{fallback}");
        assert!(!fallback.contains(&*root_a.to_string_lossy()), "no path on the wire: {fallback}");

        // State frames carry name + live, matched on the project id.
        session_events::emit(SessionEvent::HeartbeatStateChanged {
            workspace_path: "/somewhere/else".into(),
            project: id_a.clone(),
            agent: "inbox-sweep".into(),
            live: true,
        })
        .expect("emit state");
        let state = take_text(&mut hb_only, Duration::from_secs(2)).await.expect("state frame");
        let v: serde_json::Value = serde_json::from_str(&state).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"kind": "heartbeat_changed", "workspace": handle_a, "name": "inbox-sweep", "live": true})
        );

        // activity:read only: the agent frame, never a heartbeat frame.
        let act = take_text(&mut act_only, Duration::from_secs(2)).await.expect("activity frame");
        assert!(act.contains("session_activity_changed"), "{act}");
        assert!(
            take_text(&mut act_only, Duration::from_millis(500)).await.is_none(),
            "activity-only pass must not get heartbeat frames"
        );

        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    fn emit_ticket(project_id: &str, id: &str, change: &str, status: &str, via: Option<&str>) {
        session_events::emit(SessionEvent::TicketChanged {
            project_id: project_id.to_string(),
            id: id.to_string(),
            change: change.to_string(),
            status: status.to_string(),
            via: via.map(str::to_string),
            has_brief: true,
        })
        .expect("ticket subscriber is connected");
    }

    #[test]
    fn ticket_frame_matches_room_by_project_id_only() {
        let ev = SessionEvent::TicketChanged {
            project_id: "p1".into(),
            id: "t1".into(),
            change: "answered".into(),
            status: "answered".into(),
            via: Some("option_pick".into()),
            has_brief: false,
        };
        let frame = ticket_frame("p1", "sales", &ev).expect("same room");
        let v: serde_json::Value = serde_json::from_str(&frame).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"kind": "ticket_changed", "workspace": "sales", "id": "t1",
                               "change": "answered", "status": "answered",
                               "via": "option_pick", "hasBrief": false})
        );
        assert!(ticket_frame("p2", "sales", &ev).is_none(), "other room");
        assert!(ticket_frame("", "sales", &ev).is_none(), "empty room id never matches");
        let other_kind = SessionEvent::FeedbackChanged { reason: "created".into() };
        assert!(ticket_frame("p1", "sales", &other_kind).is_none());
    }

    /// prd-app-tickets-websocket-v1 T1/T4: tickets:read opens the room
    /// socket; each frame goes only to its own room; a pass without
    /// tickets:read in the room never gets a ticket frame (fail closed).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ticket_frames_follow_tickets_read_and_room() {
        let root_a = temp_dir("tk-a");
        let root_b = temp_dir("tk-b");
        let handle_a = format!("ta{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let handle_b = format!("tb{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id_a = insert_project(&root_a.to_string_lossy(), &handle_a);
        let id_b = insert_project(&root_b.to_string_lossy(), &handle_b);

        // tickets:post alone, or thread only → 403 before upgrade, naming tickets:read.
        for caps in [vec![CAP_TICKETS_POST], vec![CAP_THREAD_READ, CAP_THREAD_POST]] {
            let raw = pre_upgrade(Some(session_pass(&id_a, &caps)), &handle_a).await;
            assert!(raw.starts_with("HTTP/1.1 403"), "{caps:?}: {raw}");
            assert!(raw.contains("tickets:read"), "{caps:?}: {raw}");
            assert!(!raw.contains("101"), "{caps:?}: {raw}");
        }
        // tickets:read in room B does not open room A.
        let raw = pre_upgrade(Some(session_pass(&id_b, &[CAP_TICKETS_READ])), &handle_a).await;
        assert!(raw.starts_with("HTTP/1.1 403"), "{raw}");
        assert!(raw.contains("skin_room"), "{raw}");

        let mut tk_a = connect_room(Some(session_pass(&id_a, &[CAP_TICKETS_READ])), &handle_a).await;
        let mut tk_b = connect_room(Some(session_pass(&id_b, &[CAP_TICKETS_READ])), &handle_b).await;
        let mut act_a = connect_room(Some(session_pass(&id_a, &[CAP_ACTIVITY_READ])), &handle_a).await;
        let mut hb_a = connect_room(Some(session_pass(&id_a, &[CAP_HEARTBEATS_READ])), &handle_a).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        emit_ticket(&id_b, "ticket-b", "created", "waiting", None);
        emit_ticket(&uuid::Uuid::new_v4().to_string(), "ticket-x", "created", "waiting", None);
        emit_ticket(&id_a, "ticket-a", "commented", "needs_discussion", Some("free_text"));

        let a = take_text(&mut tk_a, Duration::from_secs(2)).await.expect("room A frame");
        let v: serde_json::Value = serde_json::from_str(&a).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"kind": "ticket_changed", "workspace": handle_a, "id": "ticket-a",
                               "change": "commented", "status": "needs_discussion",
                               "via": "free_text", "hasBrief": true})
        );
        assert!(!a.contains(&*root_a.to_string_lossy()), "no path on the wire: {a}");
        assert!(!a.contains(&id_a), "the room is the handle, not the id: {a}");
        assert!(
            take_text(&mut tk_a, Duration::from_millis(400)).await.is_none(),
            "room A hears only its own ticket, once"
        );

        let b = take_text(&mut tk_b, Duration::from_secs(2)).await.expect("room B frame");
        let vb: serde_json::Value = serde_json::from_str(&b).expect("json");
        assert_eq!(vb["id"], "ticket-b", "{vb}");
        assert_eq!(vb["workspace"], handle_b.as_str(), "{vb}");
        assert_eq!(vb["via"], serde_json::Value::Null, "{vb}");
        assert!(
            take_text(&mut tk_b, Duration::from_millis(400)).await.is_none(),
            "room B never hears room A"
        );

        assert!(
            take_text(&mut act_a, Duration::from_millis(400)).await.is_none(),
            "activity:read alone gets no ticket frame"
        );
        assert!(
            take_text(&mut hb_a, Duration::from_millis(400)).await.is_none(),
            "heartbeats:read alone gets no ticket frame"
        );

        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }
}
