//! 0.38.0 Commit 4 — daemon-owned session lifecycle broadcast.
//!
//! Push-driven counterpart to `/cli/sessions/list-for-workspace`.
//! Every `v2_session_map::register` / `unregister` call publishes a
//! `SessionEvent` onto a process-wide `tokio::sync::broadcast` channel.
//! `session_events_ws::serve_session_events_connection` fans those
//! events out to each `/cli/sessions/events?path=<workspace>` WS
//! subscriber. Session cwd events use [`cwd_matches_workspace`], the
//! same rule as `GET /cli/sessions/list-for-workspace`.
//!
//! Why a broadcast bus instead of per-subscriber polling: the
//! renderer used to discover new daemon-owned PTYs only on workspace
//! switch (`loadLayoutForWorkspace` triggers `reconcileWithDaemon`).
//! That left every other connected window stale until the user
//! manually re-opened the workspace. Push-driven adoption + drop
//! means Cmd+T in window A surfaces the new tab in window B + the
//! mobile companion within one network hop.
//!
//! Initialization: a `OnceLock<Sender<SessionEvent>>` lazily creates
//! the channel on first `sender()` call. Test environments that
//! never call into `register`/`unregister` won't initialize it;
//! emit sites use `let _ = ` to ignore the case where the bus has
//! no live subscribers (broadcast::send returns an Err in that
//! case but we treat it as a no-op).

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;
use tokio::sync::broadcast;

/// Capacity for the broadcast channel. Small enough that a stalled
/// subscriber doesn't bloat memory, large enough that bursts (e.g.
/// opening 10 tabs back-to-back) don't drop events under realistic
/// network jitter. A lagged `/cli/sessions/events` subscriber is
/// closed with 4008 (`session_events_ws`, RL6): the client reconnects
/// and re-pulls its snapshots (`GET /cli/activity/snapshot` among
/// them). In-process subscribers re-read their source instead.
pub const EVENT_CHANNEL_CAP: usize = 256;

/// One lifecycle event for a daemon-owned PTY session. Serialized
/// as JSON and pushed to every matching WS subscriber. Discriminated
/// by `kind` so callers can switch on the variant cheaply.
///
/// **Wire stability:** the renderer + mobile companion both consume
/// this shape. Field renames are breaking. Adding new variants is
/// safe — clients should ignore unknown `kind` values.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionEvent {
    /// A daemon-owned PTY session has been registered in the v2 map.
    /// Emitted from `v2_session_map::register`. `agent_name` is the
    /// canonical key under which the session was registered (e.g.
    /// `tab-<paneGroupId>` for Cmd+T tabs, bare project UUID for
    /// pinned chat, ad-hoc shapes for heartbeats).
    SessionAdded {
        /// Absolute cwd of the spawned PTY. Subscribers filter on
        /// `cwd starts_with subscriber's workspace_path` before
        /// forwarding to their socket.
        workspace_path: String,
        /// `tab-<paneGroupId>` extracted from `agent_name` when the
        /// prefix matches; absent otherwise (pinned chat, heartbeat).
        /// The renderer uses this as the canonical paneGroup id when
        /// adopting the session as a new tab.
        pane_group_id: Option<String>,
        /// Canonical `v2_session_map` key. The renderer filters on
        /// the `tab-` prefix to decide whether to surface the event
        /// as a tab; non-tab agent_names are forwarded so the mobile
        /// companion sees the full session inventory.
        agent_name: String,
        /// Spawn command. May be `null` when the daemon spawned the
        /// user's default login shell.
        command: Option<String>,
        /// Spawn args. Empty when none.
        args: Vec<String>,
        /// Daemon-side session UUID. Mirrors
        /// `list-for-workspace`'s `sessionId` field.
        session_id: String,
        /// Always `true` for v2 sessions today. Reserved for the
        /// post-cleanup phase that may add legacy events.
        #[serde(rename = "isV2")]
        is_v2: bool,
        /// P3c (D1) — the resolved sandbox backend name, present ONLY when
        /// this session runs under a REAL sandbox (e.g. `"microvm"`); `None`
        /// for the default passthrough / bare-PTY path. This mirrors the
        /// `v2/spawn` echo rule (only-surface-a-real-backend) so a non-sandbox
        /// `SessionAdded` is byte-identical to pre-P3c (the renderer's generic
        /// tab-adoption consumer reads it to light the D9 orange marker
        /// immediately on an externally / API-spawned cell).
        ///
        /// **Additive + serde-optional.** Skipped from the wire when `None`
        /// so older clients ignore it and the default path emits no new key.
        #[serde(skip_serializing_if = "Option::is_none")]
        sandbox_backend: Option<String>,
        /// k2 sidecar SC33 — the session's display label when the daemon
        /// seeded one (a sidecar's Chats name, the workspace agent name).
        /// The renderer titles an adopted tab with it. Absent = no seed
        /// (renderers fall back to the command), so an unseeded
        /// `SessionAdded` is byte-identical to before.
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// SC33 — `true` when `label` is locked (PTY titles must not
        /// replace it). Omitted when false.
        #[serde(rename = "labelLocked", skip_serializing_if = "std::ops::Not::not", default)]
        label_locked: bool,
    },
    /// A session has been removed from the v2 map. Emitted from
    /// `v2_session_map::unregister` (which is the single chokepoint
    /// for "session goes away" — child exit observer + explicit
    /// close route + watchdog escalation all funnel through it).
    SessionRemoved {
        workspace_path: String,
        pane_group_id: Option<String>,
        agent_name: String,
    },
    /// Canonical Active-set changed (task #672 — daemon-owned Active).
    /// Carries the FULL set (not a diff) so client convergence is
    /// trivial + race-free (last-write-wins on a monotonic snapshot).
    /// Emitted after every recompute that can change membership:
    /// activate / pin / dismiss / window-tick / reaper close.
    ///
    /// **App-level, not workspace-scoped.** Unlike `SessionAdded`/
    /// `SessionRemoved` (filtered by `cwd starts_with path`), this
    /// event has no single workspace — `session_events_ws` forwards it
    /// to EVERY subscriber regardless of their `?path=` so each client
    /// mirrors the global union (see `event_matches_workspace`).
    ///
    /// **Wire shape (frozen — the renderer codes against these EXACT
    /// names):** `{ "kind": "active_changed", "activeProjectIds":
    /// string[], "activeWindowHours": number }`. The `#[serde(tag =
    /// "kind", rename_all = "snake_case")]` on the enum yields the
    /// `active_changed` tag; the per-field `rename` yields the camelCase
    /// field names.
    ActiveChanged {
        #[serde(rename = "activeProjectIds")]
        active_project_ids: Vec<String>,
        #[serde(rename = "activeWindowHours")]
        active_window_hours: u32,
    },
    /// Session label/title changed. Reserved variant — currently
    /// unused on the emit side because the daemon's existing label
    /// broadcast (`sessions_grid_ws::Outbound::LabelChanged`) is
    /// already wired into the per-session WS. Kept in the schema
    /// so a future caller (mobile companion: "what's the current
    /// title?") doesn't break wire compat.
    #[allow(dead_code)]
    SessionRenamed {
        workspace_path: String,
        pane_group_id: Option<String>,
        title: String,
    },

    // ─── 0.39.39 daemon-canonical broadcast spine (#675/#676/#677) ───
    //
    // These variants let the renderer DROP its polling intervals and
    // subscribe to the daemon's source-of-truth instead. Each is emitted
    // at the daemon's canonical mutation point. Wire-frozen: the renderer
    // Wave-C consumers code against the EXACT `kind` tag + field names
    // below. Adding fields later is breaking — append a new variant
    // instead. Field names are camelCase on the wire (per-field
    // `rename`), matching the existing SessionEvent convention.
    //
    // **Routing classes** (see `session_events_ws::event_matches_workspace`):
    //   - APP-LEVEL  (forwarded to EVERY subscriber regardless of `?path=`):
    //     `TunnelStatusChanged`, `AgentStatusChanged`,
    //     `SessionActivityChanged`, `ActivityChanged`.
    //   - WORKSPACE-SCOPED (forwarded only when the carried path matches
    //     the subscriber's `?path=` via the cwd-prefix rule):
    //     `ReviewQueueChanged`, `ReviewChanged`, `TabTitleChanged`,
    //     `TabOrderChanged`, `HeartbeatStateChanged`,
    //     `HeartbeatRosterChanged` — each carries a `workspacePath` used
    //     by the prefix filter.

    /// #675.2 — an agent's working/idle status flipped. APP-LEVEL.
    /// Replaces the renderer's terminal/list-running + agent-status poll
    /// (active-agents.ts) so spinners are push-driven. Since
    /// prd-daemon-activity-and-thread-working-v1 S2 (RL5) it is a compat
    /// event derived from the activity store's row display (`working` /
    /// `monitoring` → `start`, `waiting` → `permission`, `idle` /
    /// `unverifiable` → `stop`, plus `stop` on row removal), never from a
    /// raw hook. Deprecated: `activity_changed` (S4) replaces it.
    ///
    /// Wire: `{ "kind": "agent_status_changed", "paneId": string,
    /// "tabId": string, "status": "start"|"stop"|"permission",
    /// "workspacePath"?: string }`.
    ///
    /// `paneId` is the `K2_PANE_ID` the PTY was spawned with — the same
    /// key `agent:lifecycle` carries. For a v2 session that is the v2
    /// **session id** (`v2_spawn.rs`, `pane_id = session_id_for_response`),
    /// not the renderer's terminal id: a client maps it to a pane through
    /// the tab's `sessionId`.
    /// `workspacePath` is the daemon-authoritative project path for
    /// Active-bar / toast attribution (remote-safe; optional for older
    /// emitters).
    AgentStatusChanged {
        #[serde(rename = "paneId")]
        pane_id: String,
        #[serde(rename = "tabId")]
        tab_id: String,
        /// Canonical bucket: `start` (working) | `stop` (idle) |
        /// `permission` (awaiting approval).
        status: String,
        #[serde(rename = "workspacePath", default, skip_serializing_if = "Option::is_none")]
        workspace_path: Option<String>,
    },

    /// 0.40.39 — daemon-side per-session activity, working|idle|
    /// permission, emitted on TRANSITIONS only, for EVERY live session
    /// regardless of any client's pane visibility. APP-LEVEL routing.
    /// Since prd-daemon-activity-and-thread-working-v1 S4 (RL5) it is a
    /// compat event derived from the activity store's row display
    /// (`working` / `monitoring` → `working`, `waiting` → `permission`,
    /// `idle` / `unverifiable` → `idle`, plus `idle` on row removal), no
    /// longer from the title observer. Deprecated: `activity_changed`
    /// replaces it. The app activity socket still reads it until S8.
    /// Wire: `{ "kind": "session_activity_changed", "workspacePath":
    /// string, "agentName": string, "paneGroupId": string|null,
    /// "status": "working"|"idle"|"permission" }`.
    SessionActivityChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        #[serde(rename = "agentName")]
        agent_name: String,
        #[serde(rename = "paneGroupId")]
        pane_group_id: Option<String>,
        status: String,
    },

    /// #675.3 — the per-workspace review queue changed (a review was
    /// approved / rejected / had changes requested, or a checklist
    /// mutation altered queue membership). WORKSPACE-SCOPED. Replaces
    /// the renderer's `/cli/agents/review-queue` poll (review-queue.ts).
    ///
    /// Wire: `{ "kind": "review_queue_changed", "workspacePath":
    /// string }`. The renderer re-fetches the queue for the matching
    /// workspace on receipt.
    ReviewQueueChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
    },

    /// #675.4 + #677.2 — a specific review (or its checklist) changed.
    /// WORKSPACE-SCOPED. Replaces the renderer's reviews+chats poll
    /// (ReviewPanel.tsx) AND the review-checklist poll — ONE event
    /// covers both. Emitted on review approve/reject/request-changes
    /// and on every review-checklist write/toggle/init.
    ///
    /// Wire: `{ "kind": "review_changed", "workspacePath": string,
    /// "agent": string|null }`. `agent` is the agent/branch the review
    /// belongs to when the mutation point knows it (checklist + queue
    /// mutations carry it); `null` for queue-wide changes. The renderer
    /// re-fetches the review detail + checklist for the matching
    /// workspace on receipt.
    ReviewChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        agent: Option<String>,
    },

    /// #675.5 — K2 Connect tunnel connector state transitioned.
    /// APP-LEVEL. Replaces the renderer's `/cli/tunnel/status` poll
    /// (CompanionSection.tsx). Emitted on start / stop. Carries the
    /// new `running` flag + predicted public URL so the renderer can
    /// render without an immediate follow-up GET.
    ///
    /// Wire: `{ "kind": "tunnel_status_changed", "running": bool,
    /// "publicUrl": string|null }`.
    TunnelStatusChanged {
        running: bool,
        #[serde(rename = "publicUrl")]
        public_url: Option<String>,
    },

    /// 0.45.2 — the K2 Connect tunnel IDENTITY changed (subdomain switch,
    /// release / forget, a config write with a new subdomain or token). The
    /// daemon has already moved the E2E listener, cert renewer, nested
    /// routes and frpc to the new name. APP-LEVEL; clients reload the
    /// tunnel config (Settings card, URLs drawer, server switcher labels).
    ///
    /// Wire: `{ "kind": "tunnel_identity_changed", "previousSubdomain":
    /// string|null, "subdomain": string|null, "publicUrl": string|null,
    /// "running": bool, "ok": bool }`.
    TunnelIdentityChanged {
        #[serde(rename = "previousSubdomain")]
        previous_subdomain: Option<String>,
        subdomain: Option<String>,
        #[serde(rename = "publicUrl")]
        public_url: Option<String>,
        running: bool,
        ok: bool,
    },

    /// URLs drawer / K2 Connect settings — the K2 Connect tunnel's cached
    /// NESTED-subdomain routing map changed (the daemon-owned refresh loop
    /// landed a map that differs from the cached one; see
    /// `k2_core::tunnel::subdomains::store`), OR a label's WORKSPACE
    /// attribution changed (0074 claim/unclaim — same event so both UIs
    /// refresh from one signal). APP-LEVEL — one tunnel per daemon, the
    /// `TunnelStatusChanged` routing class. Carries the WHOLE map (not a
    /// diff) so the renderer converges without a follow-up GET; the
    /// snapshot twin is `GET /cli/tunnel/subdomains`, which returns the
    /// identical `{primary, targets}` payload
    /// ([`tunnel_subdomains_snapshot`] builds both).
    ///
    /// Wire: `{ "kind": "tunnel_subdomains_changed", "primary": string,
    /// "targets": { "<label>": { "target": "<host:port>",
    /// "projectId": string|null }, ... } }`. `primary` is the tunnel's
    /// primary subdomain label (may be empty when unknown); each target
    /// carries the internal endpoint plus the attributed workspace's
    /// `projects.id` (null = unattributed). Pre-0074 daemons sent bare
    /// `"<host:port>"` strings — consumers normalize both shapes.
    TunnelSubdomainsChanged {
        primary: String,
        targets: HashMap<String, SubdomainTargetWire>,
    },

    /// Published-service inventory changed for a workspace (spawn, stop,
    /// exit, hostname fail, rm), or one of its Apps changed state on the
    /// daemon's own (crash, restart, breaker, waiting for the engine, stop,
    /// suspend, park; coalesced per App, `apps/state_events.rs`).
    /// APP-LEVEL — one daemon, many workspaces;
    /// the drawer filters by `projectId`. Wire: `{ "kind":
    /// "publish_services_changed", "projectId": "<uuid>" }`.
    PublishServicesChanged {
        #[serde(rename = "projectId")]
        project_id: String,
    },

    /// Workspace resource list changed (add / remove). APP-LEVEL so the
    /// Projects page sees it (do not workspace-scope-filter). Wire:
    /// `{ "kind": "workspace_resources_changed", "workspaceId":
    /// "<projects.id>" }`.
    WorkspaceResourcesChanged {
        #[serde(rename = "workspaceId")]
        workspace_id: String,
    },

    /// An agent's identity changed: its name (sidebar `projects.name` or
    /// the AGENT.md display name), its handle, its color or its image.
    /// APP-LEVEL (the `workspace_resources_changed` convention) so every
    /// connected client — other windows, Connect users on web/desktop,
    /// Home rooms on another server — repaints without a reconnect.
    /// Before this, panes listened to the loopback-only Tauri
    /// `sync:projects` and a remote viewer kept the old name until it
    /// left and re-entered the server.
    ///
    /// Wire: `{ "kind": "agent_identity_changed", "projectId",
    /// "workspacePath", "fields": ["displayName"|"name"|"handle"|"color"|
    /// "image"], "name", "displayName", "handle", "color" }`. `fields`
    /// says what changed; the four strings are the CURRENT canonical
    /// values read back from the daemon after the write (never the
    /// request), so a client can patch without a refetch. The image is
    /// never on the wire (it can be a large data URL): on `image`,
    /// refetch. Generic on purpose: a new identity field adds a `fields`
    /// word (and optionally a value), never a new event. No secrets.
    /// App (guest) sockets never see this event; their nudge is the
    /// payload-free pass-level `rooms_changed` (room-scope surfaces R27),
    /// derived from this event on the app activity socket.
    AgentIdentityChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        fields: Vec<String>,
        name: String,
        #[serde(rename = "displayName")]
        display_name: String,
        handle: String,
        color: String,
    },

    /// #676 — a tab title was set daemon-side. WORKSPACE-SCOPED.
    /// Push counterpart to the new `POST /cli/workspace/set-tab-title`
    /// route + the daemon-canonical `tab_titles` store. Replaces the
    /// renderer-local-only `setTabTitle` so a rename in window A shows
    /// up in window B + the mobile companion.
    ///
    /// Wire: `{ "kind": "tab_title_changed", "workspacePath": string,
    /// "project": string, "tabId": string, "title": string,
    /// "locked": bool }`. `locked` distinguishes a USER rename (sticky —
    /// receivers must not let PTY/OSC titles clobber it) from an auto
    /// title; it was missing pre-0.40.38, so remote receivers applied
    /// renames unlocked and the next PTY title overwrote them.
    /// `workspacePath` is the project path used by the prefix filter;
    /// `project` is the same value echoed under the contract name the
    /// route request uses (kept distinct so the filter field can't
    /// drift from the addressing field).
    TabTitleChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        project: String,
        #[serde(rename = "tabId")]
        tab_id: String,
        title: String,
        locked: bool,
    },

    /// Thread survives a tab rename (S3/TR12): a chat's address changed
    /// because it was renamed (or its name cleared). WORKSPACE-SCOPED.
    /// The old address keeps working; clients swap the address they send
    /// to and show. Never reuse the wire-frozen `SessionRenamed`.
    ///
    /// Wire: `{ "kind": "session_address_changed", "workspacePath":
    /// string, "paneGroupId": string|null, "conversationId": string,
    /// "address": string, "previousAddress": string }`.
    SessionAddressChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        #[serde(rename = "paneGroupId")]
        pane_group_id: Option<String>,
        #[serde(rename = "conversationId")]
        conversation_id: String,
        address: String,
        #[serde(rename = "previousAddress")]
        previous_address: String,
    },

    /// #677.3 — workspace tab-order persistence advanced. WORKSPACE-
    /// SCOPED. Carries the monotonic `revision` the daemon stamped on
    /// the write so concurrent clients resolve last-write-wins
    /// deterministically: a renderer drops a stale local write whose
    /// base revision is behind this one.
    ///
    /// Wire: `{ "kind": "tab_order_changed", "workspacePath": string,
    /// "project": string, "workspace": string, "revision": number }`.
    /// `project` + `workspace` are the `(project_id, workspace_id)` key
    /// of the `workspace_layouts` row; `workspacePath` is the project
    /// path used by the prefix filter.
    TabOrderChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        project: String,
        workspace: String,
        revision: i64,
    },

    /// #677.1 — a heartbeat session's live (PTY-attached) state flipped.
    /// WORKSPACE-SCOPED. The daemon owns the PTY lifecycle; this fires
    /// when a heartbeat's `active_terminal_id` is stamped (live=true on
    /// wake/spawn) or nulled (live=false on PTY exit). Lets every client
    /// converge the heartbeat live-dot without polling.
    ///
    /// Wire: `{ "kind": "heartbeat_state_changed", "workspacePath":
    /// string, "project": string, "agent": string, "live": bool }`.
    /// `project` is the project_id; `agent` is the heartbeat name;
    /// `workspacePath` is the project path used by the prefix filter.
    /// An empty string is not delivered to a `?path=` subscriber —
    /// `event_matches_workspace` does not special-case an empty cwd.
    HeartbeatStateChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        project: String,
        agent: String,
        live: bool,
    },

    /// "Re-fetch your heartbeat list" for one workspace. WORKSPACE-SCOPED.
    /// Emitted after every SUCCESSFUL heartbeat CRUD mutation in
    /// `heartbeat_routes::dispatch_get`, AND (heartbeat S3, HB23) after
    /// any write that changes a row's `last_fired`, `next_fire_at`,
    /// `wait_reason` or `enabled`: every fire outcome including the
    /// pinned-chat `deliver_live` success, every failure / backoff, every
    /// auto-disable, the tick, and the daemon's wait pass
    /// (`heartbeat_wait`). A list rendered in another client (sidebar
    /// drawer, Settings) converges without a revisit. Deliberately carries NO row data (the ProjectsChanged
    /// convention): it's a "re-fetch your list" nudge that stays honest
    /// for any mutation source. Live (PTY) flips are NOT roster changes —
    /// those keep riding [`SessionEvent::HeartbeatStateChanged`].
    ///
    /// Wire: `{ "kind": "heartbeat_roster_changed", "workspacePath":
    /// string, "projectId": string }`. `workspacePath` is the project
    /// path used by the prefix filter; `projectId` may be empty when the
    /// emit site couldn't resolve it (consumers then rely on the path
    /// filter alone).
    HeartbeatRosterChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        #[serde(rename = "projectId")]
        project_id: String,
    },

    /// 0.39.45 (GH #18/#26) — the registered project set changed (a
    /// project was added, removed, or re-registered). APP-LEVEL. The
    /// renderer re-fetches the project list on receipt, so a workspace
    /// added in another window, by the CLI (`k2 workspace create`),
    /// or by an onboarding flow appears in the nav/Settings WITHOUT a
    /// manual window reload. Pre-0.39.45 the only signal was the local
    /// Tauri `sync:projects` event, which never fires for CLI/remote
    /// mutations (and doesn't reach K2 Connect clients at all).
    ///
    /// Wire: `{ "kind": "projects_changed" }`. Deliberately payload-
    /// free — consumers re-fetch the canonical list rather than
    /// patching from a diff.
    ProjectsChanged {},

    /// prd-thread-push-notifications-v1 §5.5 (TP21): someone's Thread push
    /// prefs (or a workspace default, or the owner-linked accounts)
    /// changed. APP-LEVEL refetch signal, deliberately payload-free so it
    /// never reveals who changed what; clients refetch their own
    /// `GET /cli/notify/prefs` (the admin page `GET /cli/notify/admin`).
    /// Wire: `{ "kind": "notify_prefs_changed" }`.
    NotifyPrefsChanged {},

    /// 0.46.8 — a person's profile picture on THIS server was set,
    /// replaced or removed (`POST /cli/people/picture[/clear]`).
    /// APP-LEVEL: every client shows every person. `person` is the person
    /// key (`owner`, or a Connect username); `imageHash` the new picture's
    /// hash, `null` when it was removed. Clients re-read
    /// `GET /cli/people/picture` (which logins show it, and the bytes).
    /// Wire: `{ "kind": "person_picture_changed", "person": "anna",
    /// "imageHash": "…" | null }`.
    PersonPictureChanged {
        person: String,
        #[serde(rename = "imageHash")]
        image_hash: Option<String>,
    },

    /// 0.40.38 — chat-history list mutated (session rename/pin/refresh).
    /// APP-LEVEL refetch signal (no payload — ProjectsChanged convention).
    /// Mirrored from HookEvent::SyncChatHistory / ChatRefreshed in
    /// events.rs so remote clients see chat-list changes live (they
    /// previously rode only the loopback /events bus).
    /// Wire: `{ "kind": "chat_history_changed" }`.
    ChatHistoryChanged {},

    /// 0.40.150 — the token-usage ledger gained rows (a background scan
    /// wrote new turns). APP-LEVEL refetch signal (no payload — the
    /// ProjectsChanged convention). The Settings → Token usage live log
    /// re-fetches its newest page and prepends genuinely-new turns.
    /// Deliberately payload-free: the ledger is a separate sqlite file
    /// and consumers re-query it rather than trust a diff on the bus.
    /// Wire: `{ "kind": "token_usage_changed" }`.
    TokenUsageChanged {},

    /// LLM login wallet (`k2 llm accounts`, Settings → LLMs): a login was
    /// added, signed in, switched, renamed, removed or refreshed.
    /// APP-LEVEL refetch signal; `tool` names the tool when known. Never
    /// carries a token, a sign-in URL or a code.
    /// Wire: `{ "kind": "llm_accounts_changed", "tool": "claude" }`.
    LlmAccountsChanged {
        tool: Option<String>,
    },

    /// Out of usage (0.46.17): an agent's LLM login ran out (a subscription
    /// limit, an API key's credit) and K2 posted its notice on the agent's
    /// Thread (`noticeId`). APP-LEVEL: Home and the Threads list show every
    /// agent. Never a token: the login by its label.
    /// Wire: `{ "kind": "llm_out_of_usage", "address": "sales",
    /// "workspaceId": "…", "tool": "claude", "login": "Work Max",
    /// "resetsAt": 1795…|null, "switchedTo": "Home Pro"|null,
    /// "noticeId": "<doc id>" }`.
    LlmOutOfUsage {
        address: String,
        #[serde(rename = "workspaceId")]
        workspace_id: String,
        tool: String,
        login: String,
        #[serde(rename = "resetsAt")]
        resets_at: Option<i64>,
        #[serde(rename = "switchedTo")]
        switched_to: Option<String>,
        #[serde(rename = "noticeId")]
        notice_id: String,
    },

    /// 0.46.17: the daemon turned a heartbeat off after repeated failures
    /// (`state: disabled`), or paused it on the LLM usage limit (`state:
    /// paused`, `pausedUntil` when it fires again), and posted its notice
    /// on the agent's Thread (`noticeId`, null when the post failed).
    /// APP-LEVEL: Home, the agent's manager and connected workspaces' views
    /// see every agent. One per disable or pause.
    /// Wire: `{ "kind": "heartbeat_turned_off", "workspaceId": "…",
    /// "address": "sales", "name": "morning", "state": "disabled",
    /// "reason": "resume spawn failed: …", "failures": 5,
    /// "pausedUntil": 1795…|null, "noticeId": "<doc id>"|null }`.
    HeartbeatTurnedOff {
        #[serde(rename = "workspaceId")]
        workspace_id: String,
        address: String,
        name: String,
        state: String,
        reason: String,
        failures: i64,
        #[serde(rename = "pausedUntil")]
        paused_until: Option<i64>,
        #[serde(rename = "noticeId")]
        notice_id: Option<String>,
    },

    /// Usage v2 (P9, B20) — subscription limits were written: the shared
    /// cache (a probe) or one login's reading (a probe of an idle login, or
    /// a live feed from a running session). APP-LEVEL refetch signal; never
    /// carries a token. `source`: `probe` · `live_statusline` ·
    /// `live_rollout`.
    /// Wire: `{ "kind": "subscription_usage_changed", "tool": "claude",
    /// "account_id": "acc_x", "source": "probe" }`.
    SubscriptionUsageChanged {
        tool: Option<String>,
        account_id: Option<String>,
        source: String,
        /// When the reading was measured (single-record path only; the old
        /// path leaves it off the wire).
        #[serde(skip_serializing_if = "Option::is_none")]
        observed_at: Option<String>,
    },

    /// prd-daemon-activity-and-thread-working-v1 A11 — the daemon's hook
    /// installer found an agent CLI config it could not update (it did not
    /// parse, so it was left untouched) or hit a write error. APP-LEVEL,
    /// emitted at most once per boot. Replaces the Tauri-only
    /// `hook-injection-failed` event now that the daemon installs hooks.
    /// Wire: `{ "kind": "hooks_install_failed", "failures": [ { "cli":
    /// string, "error": string, "path"?: string } ] }`.
    HooksInstallFailed { failures: Vec<serde_json::Value> },

    /// prd-daemon-activity-and-thread-working-v1 S4 (RL2, §7.3) — one
    /// activity row changed or went away (`activity_events`). APP-LEVEL.
    /// Carries the row (§7.2) or the removed session id, the row's
    /// workspace rollup (RL1), a turn end when the lead just went idle,
    /// a store-wide `seq` (gap-free on this bus; a gap means a missed
    /// frame, so the client re-pulls `GET /cli/activity/snapshot`, RL4)
    /// and the daemon `instanceId`. Each row sends at most one frame per
    /// 100 ms; the last state always goes out.
    /// Wire: `{ "kind": "activity_changed", "seq": number, "instanceId":
    /// string, "row": Row|null, "removed": string|null, "turnEnded":
    /// { "outcome", "reason", "at" }|null, "workspace": Rollup|null }`.
    /// Since 0.46.0 (plan-agent-status-unify-v1 D1) the `Rollup` also
    /// carries `live` (live PTYs under the workspace: session rows whose
    /// PTY runs plus legacy shells) and `busy` (sessions mid-turn or with
    /// subagents running), and a frame may carry ONLY `workspace` (`row`
    /// and `removed` null) when a legacy shell came or went. Older clients
    /// ignore the extra keys and apply the rollup as usual.
    /// hub-viewing-v1 (0.46.8): a removal whose row had no workspace
    /// (`workspace: null`) also carries `workspaces`, every workspace's
    /// rollup as the snapshot lists them, so a client replaces its rollups
    /// instead of re-reading the snapshot. Absent on every other frame.
    ActivityChanged {
        seq: u64,
        #[serde(rename = "instanceId")]
        instance_id: String,
        row: Option<serde_json::Value>,
        removed: Option<String>,
        #[serde(rename = "turnEnded")]
        turn_ended: Option<serde_json::Value>,
        workspace: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        workspaces: Option<Vec<serde_json::Value>>,
    },

    /// Zen Mode v1 (prd-zen-mode-v1 Z12) — this computer's `~/.k2/zen/`
    /// changed effectively (a theme or page now resolves differently, or
    /// its errors changed). APP-LEVEL refetch signal, deliberately
    /// payload-free so nothing about the user's files reaches other
    /// connected clients: a desktop re-reads `GET /cli/zen/get` from its
    /// LOCAL daemon. Emitted once per effective change (`zen_routes`).
    /// Wire: `{ "kind": "zen_changed" }`.
    ZenChanged {},

    /// 0.46.4: the person's order or pins in a Garden's Agents widget
    /// changed on this computer (`agents-order.json`,
    /// `zen_agents_order_routes`). APP-LEVEL, payload-free: a desktop
    /// re-reads `GET /cli/zen/agents/order` from its LOCAL daemon. Never a
    /// `zen_changed` (that remounts the page).
    /// Wire: `{ "kind": "zen_agents_order_changed" }`.
    ZenAgentsOrderChanged {},

    /// Garden v3: a source's definition or state changed on this server.
    /// Wire: `{ "kind": "sources_changed", "rev": 4182 }`. App-level: reaches
    /// every subscriber, so it carries nothing but the counter
    /// (contract-sources-v1 §5, GV12).
    SourcesChanged { rev: i64 },

    /// Garden data: a widget keyspace changed on this computer.
    /// Wire: `{ "kind": "garden_data_changed", "space": "data:board", "rev": 57 }`.
    /// App-level: reaches every subscriber, so it carries the space name and
    /// the counter only, never keys or values. Never emitted for `save:`
    /// spaces (contract-garden-data-v1 §6).
    GardenDataChanged { space: String, rev: i64 },

    /// Local Grok Bots (0.45.7): the roster or status changed, or some
    /// agents' chats grew. Wire: `{ "kind": "grokbots_changed", "rev": 9,
    /// "roster": true, "agents": ["<uuid>", …] }`. App-level refetch signal:
    /// ids only, never names, text or the gateway token. Only emitted while
    /// Settings → 3rd Party Bots → Grok Bot → Show is on.
    GrokbotsChanged { rev: i64, roster: bool, agents: Vec<String> },

    /// S1 (presence/multiplayer arc) — the connected-users roster
    /// changed (a `/cli/sessions/events` socket registered or
    /// deregistered). `grantedEdit` is retired and always false.
    /// APP-LEVEL: forwarded to EVERY subscriber regardless of `?path=`
    /// (see `event_matches_workspace`). Carries the WHOLE aggregated
    /// per-user set, not a diff, so client convergence is last-write-
    /// wins on a snapshot (the ActiveChanged convention). The snapshot
    /// twin is `GET /cli/presence/roster` (fetched on `hello`), which
    /// returns the identical `{ "roster": [...] }` payload.
    ///
    /// Wire: `{ "kind": "presence_changed", "roster": [ { "user":
    /// "owner"|username, "role": "owner"|"admin"|"member",
    /// "windowCount": number, "workspaces": string[], "grantedEdit":
    /// bool, "connectedAt": number } ] }` — row shape frozen in
    /// `presence::RosterUser`.
    PresenceChanged {
        roster: Vec<crate::presence::RosterUser>,
        /// 0.46.0: name → effective person colour for everyone a client
        /// may paint (`owner`, every Connect login, the owner's display
        /// name), so ticket assignees and other non-roster names match.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        colors: std::collections::BTreeMap<String, String>,
        /// 0.46.0: login → `{firstName, lastName, displayName}` for the
        /// same people as `colors` (`owner`, every Connect login, the
        /// owner's display name). Display only; logins stay the identity.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        names: std::collections::BTreeMap<String, k2_core::person_name::NameEntry>,
    },

    /// 0.40.34 — a process on the daemon's machine asked to open a URL
    /// (the `~/.k2/bin/k2-open` shim intercepting `xdg-open`/`$BROWSER`,
    /// or the `/cli/fs/open-external` route for an http(s) target).
    /// APP-LEVEL: forwarded to EVERY `/cli/sessions/events` subscriber
    /// regardless of `?path=` (see `event_matches_workspace`) so the
    /// CONNECTED app — local or across the K2 Connect tunnel — can open
    /// the URL in a browser tab instead of the daemon's (possibly
    /// headless) machine launching anything.
    ///
    /// Wire: `{ "kind": "open_url", "url": string, "source": string }`.
    /// `url` is validated at the emit sites (http/https only, ≤2048
    /// chars). `source` says who asked: `"shim"` (the staged k2-open
    /// shim via `POST /cli/browser/open-url`) or `"terminal-link"`
    /// (the `/cli/fs/open-external` route). Clients may ignore it.
    OpenUrl { url: String, source: String },

    /// Remote live-update fix — SOMETHING about the project-group set
    /// changed (membership, PoC, structure, layout, or a chat message).
    /// APP-LEVEL twin of the legacy `project-group:*` HookEvents, which
    /// ride the loopback-only `/events` WS → Tauri bus and therefore
    /// never reach a K2 Connect client. Emitted ADDITIVELY alongside
    /// every project-group HookEvent (see `project_group_routes.rs::emit`)
    /// so a remote renderer's Projects page/badge refetches live.
    ///
    /// Wire: `{ "kind": "project_groups_changed", "reason": string }`.
    /// `reason` is the legacy hook name minus its `project-group:`
    /// prefix — one of `groups-changed` | `members-changed` |
    /// `poc-changed` | `layout-changed` | `message-created` — so the
    /// consumer can keep per-event behavior. Deliberately payload-lean
    /// otherwise: it's a refetch signal, consumers re-fetch canonical
    /// truth rather than patching from a diff (the ProjectsChanged
    /// convention).
    ///
    /// 0.46.1: `groupId` names the project the change is about, so an
    /// open view refetches only when it's ITS project (Settings →
    /// Projects used to refetch show + resources + the icon on every
    /// chat line in any project). Omitted when the hook payload carried
    /// none; consumers then treat it as "any project may have changed".
    ProjectGroupsChanged {
        reason: String,
        #[serde(rename = "groupId", skip_serializing_if = "Option::is_none")]
        group_id: Option<String>,
    },

    /// Remote live-update fix — the feedback set changed (item created /
    /// answered / status flipped / comment stored). APP-LEVEL twin of the
    /// legacy `feedback:*` HookEvents (loopback-only bus, same story as
    /// [`SessionEvent::ProjectGroupsChanged`]). Emitted ADDITIVELY
    /// alongside every feedback HookEvent (see `feedback_routes.rs::emit`).
    ///
    /// Wire: `{ "kind": "feedback_changed", "reason": string }` with
    /// `reason` = the legacy hook name minus its `feedback:` prefix —
    /// one of `created` | `answered` | `status-changed` | `commented`.
    /// Refetch signal only, no item payload.
    FeedbackChanged { reason: String },

    /// Send feedback to K2 (prd-k2-product-feedback-v1 PF18, 0.46.11): one
    /// outbox row changed state (not the tickets above). APP-LEVEL.
    ///
    /// Wire: `{ "kind": "product_feedback_status", "id": "pf_…", "state":
    /// "queued" | "sending" | "sent" | "failed" | "refused" | "cancelled",
    /// "error": string | null }`. The id and state only, never the text:
    /// the Sent tab refetches `GET /cli/product-feedback/list`, which shows
    /// each caller only the rows it may see. `error` is the stored reason
    /// (`service_unreachable: …` while the service isn't reachable yet).
    ProductFeedbackStatus { id: String, state: String, error: Option<String> },

    /// 0.46.4 (field report: a held `k2 app install` was in `k2 app
    /// approvals` but the owner's App Approvals showed nothing) — the held
    /// App requests changed: filed (or re-asked), approved, denied,
    /// withdrawn or expired. `pending` is how many wait on this box (what
    /// the owner's `k2 app approvals` lists): the Settings badge count.
    /// APP-LEVEL so a client connected over K2 Connect gets it too.
    ///
    /// Wire: `{ "kind": "app_approvals_changed", "pending": number }`.
    AppApprovalsChanged { pending: u64 },

    /// Settings → Cores → Multiplayer (prd-multiplayer-cores-settings-v1
    /// §3, MC-8): a multiplayer core was turned on or off on this box, after
    /// its live sessions closed. `cores` is every core's state now, `core`
    /// and `on` the one that changed, `by` the person's display name.
    /// APP-LEVEL: `sync:settings` reaches only local windows, so this is how
    /// a client over K2 Connect (and the web client) learns of the flip.
    ///
    /// Wire: `{ "kind": "doc_cores_changed", "cores": {id: bool}, "core":
    /// string, "on": bool, "by": string }`.
    DocCoresChanged { cores: std::collections::BTreeMap<String, bool>, core: String, on: bool, by: String },
    /// A board file changed through K2 (a tab or an agent's `k2 board --file`).
    /// Wire: `{ "kind": "board_file_changed", "workspace": "<absolute root>",
    /// "rel": "<path in it>", "hash": "sha256-…", "by": "<pid>" }`. A client
    /// with that file open re-reads with `ifHash`.
    BoardFileChanged { workspace: String, rel: String, hash: String, by: String },
    /// A blob doc's structure or comments changed (`docs/indexer.rs`): an
    /// index was recorded (or refused past a cap), a comment op, an
    /// anchor's new state, a node claim taken or ended. Metadata only. A
    /// client with the file open refreshes its layer panel, pins or roster;
    /// comments catch up with `comments --since <seq>`.
    /// Wire: `{ "kind": "doc_structure_changed", "projectId": "<workspace
    /// id>", "workspace": "<absolute root>"|null, "rel": "<path in it>",
    /// "change": "index_ready" | "index_not_indexed" | "annotation" |
    /// "anchor_state" | "claim_taken" | "claim_ended", "version": n|null,
    /// "seq": n|null, "thread": "ann-N"|null }`. `workspace` is the
    /// workspace's folder, as `doc_version_changed` names it (a tab matches
    /// `workspace` + `rel` to its file); null only for a workspace no doc
    /// in it has opened since the daemon started.
    DocStructureChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: Option<String>,
        rel: String,
        change: String,
        version: Option<u64>,
        seq: Option<u64>,
        thread: Option<String>,
    },
    /// Tier 0 (kit v0.14.0): another program's save replaced a version
    /// (an agent's write, or one saved under someone's lease); both are
    /// kept, the replaced one as a conflict copy (`docs/conflicts.rs`).
    /// Since kit v0.15.0 also a live keyed doc (a deck, a board) saved over
    /// the kit's write; `current` and `kept` are then its live versions.
    /// Sent once per copy. A client with that file open (`workspace` +
    /// `rel`) shows `text` once as a notice; the same line goes to the
    /// workspace's Thread. File names and version numbers only.
    /// Wire: `{ "kind": "doc_conflict_copy", "projectId": "<workspace id>",
    /// "workspace": "<absolute root>", "rel": "<path in it>", "current": n,
    /// "kept": n, "copy": "<path in the workspace>"|null, "text": string }`.
    DocConflictCopy {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        current: u64,
        kept: u64,
        copy: Option<String>,
        text: String,
    },
    /// Tier 0: an any-file doc has a new version (`docs/versions.rs`): a
    /// write or restore through `/cli/docs/*`, or another program's save
    /// that became a version. Sent once per version, whoever wrote it. A
    /// client with that file open (`workspace` + `rel`) re-reads its bytes
    /// (3D model, image, PDF and the other any-file previews). File name
    /// and version number only.
    /// Wire: `{ "kind": "doc_version_changed", "projectId": "<workspace
    /// id>", "workspace": "<absolute root>", "rel": "<path in it>",
    /// "version": n, "by"?: "<pid>" }` (`by` only for a verb edit or an undo).
    DocVersionChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        version: u64,
        /// Who made the version, when it came from a verb edit or an undo
        /// (their pid, as `docs/who` names them); absent when unknown.
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },

    /// prd-app-tickets-websocket-v1 (0.43.3) — one ticket changed. Emitted
    /// once per stored ticket mutation from `feedback_routes.rs`, next to
    /// the legacy hook (which keeps driving [`SessionEvent::FeedbackChanged`]
    /// for the desktop board). The app activity socket
    /// (`activity_events_ws.rs`) maps it to the room-scoped guest frame
    /// `ticket_changed`; it matches the room on `project_id`.
    ///
    /// Ids and metadata only: no title, body, comment text, assignee names
    /// or brief HTML. Consumers refetch `show`.
    ///
    /// Wire: `{ "kind": "ticket_changed", "projectId": string, "id":
    /// string, "change": string, "status": string, "via": string|null,
    /// "hasBrief": bool }`. `change` is one of `created` | `status_changed`
    /// | `assigned` | `answered` | `commented` | `resolved` | `dismissed`
    /// (`brief_attached` is reserved: briefs attach only at create today,
    /// so `created` carries `hasBrief`). `via` is set on `answered`
    /// (`option_pick` | `answer` | `settled`) and `commented`
    /// (`free_text` | `agent`), null otherwise. `status` is the status
    /// after the change. APP-LEVEL routing class.
    TicketChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        id: String,
        change: String,
        status: String,
        via: Option<String>,
        #[serde(rename = "hasBrief")]
        has_brief: bool,
    },

    /// Remote live-update fix — mail state changed (server state /
    /// domain verification / an outbound approval requested or
    /// decided). APP-LEVEL twin of the legacy `mail:*` HookEvents
    /// (loopback-only bus, same story as
    /// [`SessionEvent::ProjectGroupsChanged`]). Emitted ADDITIVELY
    /// alongside every mail HookEvent (see `events.rs::
    /// DaemonBroadcastSink`) so a remote renderer's Settings→Email
    /// page refetches live — its module header flagged exactly this
    /// seam.
    ///
    /// Wire: `{ "kind": "mail_changed", "reason": string }` with
    /// `reason` = the legacy hook name minus its `mail:` prefix —
    /// one of `server-state-changed` | `domain-status-changed` |
    /// `send-approval-requested` | `send-decided`, plus
    /// `inboxes-changed` (a linked inbox added or removed; emitted
    /// directly by `mail::reader_presence::inboxes_changed`, no hook).
    /// Refetch signal only, no payload (never message content on the
    /// bus). Consumers: `EmailHostingSection.tsx` through
    /// `onMailChanged` (0.43.2; before that no client listened) and the
    /// Mail tab (`mail-tab.ts`, re-reads `/cli/mail/reader/presence`).
    MailChanged { reason: String },

    /// prd-heartbeat-when-v1 §4.5 (0.46.19) — a workspace's jobs changed:
    /// a job added, edited, switched on or off, removed, paused or resumed
    /// (`--all`: empty path and id = every workspace), or a run started or
    /// ended. APP-LEVEL (Settings → Jobs lists every workspace; the drawer
    /// matches on `projectId`). Refetch signal only, no row data (the
    /// `heartbeat_roster_changed` convention), coalesced to one per
    /// workspace per 250 ms with a trailing frame (`jobs::events`). Not
    /// forwarded to App sockets in v1.
    ///
    /// Wire: `{ "kind": "jobs_changed", "workspacePath": string,
    /// "projectId": string }`.
    JobsChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        #[serde(rename = "projectId")]
        project_id: String,
    },

    /// Sew on K2 (S29 K14) — the Sew server on this box or its voice
    /// changed. APP-LEVEL twin of the `sew:changed` HookEvent. Wire:
    /// `{ "kind": "sew_changed", "reason": string }` (`state`, `enabled`,
    /// `enable-failed`, `disabled`, `uninstalled`, `purged`, `config`,
    /// `voice-installed`, `voice-failed`, `voice-url`, `voice-cert-renewed`,
    /// `voice-probe`, `voice-removed`). Refetch signal only.
    SewChanged { reason: String },

    /// The Org Chart changed (prd-org-chart-v1 §6.2): an org, member, head,
    /// line, bulletin or position. Wire: `{ "kind": "org_chart_changed",
    /// "revision": number }`. APP-LEVEL refetch signal: the Org Chart tab
    /// reloads `GET /cli/organization/chart` when `revision` is newer.
    OrgChartChanged { revision: i64 },

    /// prd-dns-pending-and-cutover-safety-v1 P1 (DN12e) — the host's
    /// custom-domain inventory (`domain_bindings`) changed: an apex was
    /// attached or removed, a manual check ran, the box's own pending-zone
    /// re-check saw k2.dev flip a zone (`pending_ns` → `active`, or to a
    /// read-only `winddown`/`suspended`), or a bound zone went missing from
    /// k2.dev's list. APP-LEVEL refetch signal: Settings → Network →
    /// Custom Domains re-reads `GET /cli/domains`.
    ///
    /// Wire: `{ "kind": "domains_changed", "reason": string, "apex":
    /// string|null }`. `reason` is one of `attached` | `removed` |
    /// `refreshed` | `status_changed` | `zone_missing`. `apex` names the
    /// one domain that changed, null when several did. No records, no
    /// nameservers, no zone ids on the bus.
    DomainsChanged { reason: String, apex: Option<String> },

    /// 0.45.2 — a pinned federation peer changed on this server: a signed
    /// address notice moved its address (`reason: "address_changed"`).
    /// APP-LEVEL; clients refetch `GET /cli/federation/peers`.
    ///
    /// Wire: `{ "kind": "federation_peers_changed", "fingerprint": string,
    /// "reason": string }`.
    FederationPeersChanged { fingerprint: String, reason: String },

    /// Remote Session Layer 0 — a drive attempt was denied (master switch
    /// OFF → `REMOTE_SESSIONS_DISABLED`, or ON without grant → `NO_GRANT`).
    /// APP-LEVEL: owner visibility across every connected client. Wire:
    /// `{ "kind": "remote_session_access_denied", "principal_label",
    /// "reason", "code", "ts" }` (serde snake_case fields).
    RemoteSessionAccessDenied {
        principal_label: String,
        reason: String,
        code: String,
        ts: i64,
    },

    /// Files under a workspace changed (multi-writer Files-drawer live
    /// refresh). APP-LEVEL with a `workspacePath` + `paths` payload so
    /// every thin client (local multi-window + K2 Connect remote) learns
    /// about agent shell writes and other-client `/cli/fs/*` mutations —
    /// the local Tauri `fs://change` watcher only covers the client Mac
    /// and never reaches remote daemons or other windows.
    ///
    /// Wire: `{ "kind": "fs_changed", "workspacePath": string,
    /// "paths": string[] }`. `paths` = absolute paths that changed
    /// (files or dirs). Consumers refresh parent dirs present in their
    /// tree cache. Payload is a nudge + paths, not a full tree.
    /// `workspacePath` is the longest registered project root that is a
    /// prefix of the mutated path (or the path's parent when no project
    /// matches) — useful for filtering but not the routing class
    /// (APP-LEVEL so every subscriber gets the nudge; FileTree filters
    /// against its own `rootPath`).
    FsChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        paths: Vec<String>,
    },

    /// Changes tab v1 (C1): the git state behind a workspace's Changes
    /// view may have moved (index / HEAD / refs, or a non-ignored
    /// working-tree edit). APP-LEVEL like `FsChanged`: every client gets
    /// it and filters on `workspacePath`. Debounced 300 ms (1 s max) per
    /// workspace by `git_live`.
    ///
    /// Wire: `{ "kind": "git_changed", "workspacePath": string,
    /// "repoRoot": string, "rev": string }`. `rev` is opaque; refetch
    /// `GET /cli/git/snapshot` when it differs from the snapshot's.
    GitChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
        #[serde(rename = "repoRoot")]
        repo_root: String,
        rev: String,
    },

    /// Changes tab v1.1 (C5): the review notes on a workspace changed
    /// (added, edited, resolved, deleted or sent). APP-LEVEL like
    /// `GitChanged`; clients filter on `workspacePath` and refetch
    /// `GET /cli/git/notes`.
    ///
    /// Wire: `{ "kind": "git_notes_changed", "workspacePath": string }`.
    GitNotesChanged {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
    },

    /// Changes tab (C5, `k2 changes open`): a client showing this
    /// workspace should open (or focus) its Changes tab. APP-LEVEL; a
    /// window acts only when its room shows that workspace.
    ///
    /// Wire: `{ "kind": "open_changes", "workspacePath": string }`.
    OpenChanges {
        #[serde(rename = "workspacePath")]
        workspace_path: String,
    },

    /// Mobile dev (prd-mobile-dev-v1, 0.46.6): a workspace's device changed
    /// state (`installing` / `booting` / `running` / `stopping` /
    /// `stopped` / `failed` / `erased`). APP-LEVEL; clients refetch
    /// `GET /cli/sim/status` for that workspace.
    ///
    /// Wire: `{ "kind": "sim_state", "workspace", "workspaceHandle",
    /// "workspacePath", "sim", "state", "reason" }`.
    SimState {
        #[serde(flatten)]
        payload: serde_json::Map<String, serde_json::Value>,
    },

    /// Mobile dev (M-A10): `k2 sim boot` without `--no-tab` asks clients
    /// showing that workspace to open (or focus) its Mobile tab. APP-LEVEL;
    /// a window acts only when its room shows `workspacePath`.
    ///
    /// Wire: `{ "kind": "open_mobile", "workspace", "workspaceHandle",
    /// "workspacePath", "sim" }`.
    OpenMobile {
        #[serde(flatten)]
        payload: serde_json::Map<String, serde_json::Value>,
    },

    /// Mobile dev (§5): who holds a device changed (a person's tap, Take
    /// over, Hand back, a take-over timing out). APP-LEVEL.
    ///
    /// Wire: `{ "kind": "sim_hold", "workspace", "sim", "hold": {kind,
    /// by?, ms? | idleMs?} }`.
    SimHold {
        #[serde(flatten)]
        payload: serde_json::Map<String, serde_json::Value>,
    },

    /// Remote desktop (prd-remote-desktop-tab-v1 D2): the desktop's switch,
    /// state, policy, grants or viewer count changed. APP-LEVEL; Settings
    /// and open Desktop tabs refetch `GET /cli/desktop/status`.
    ///
    /// Wire: `{ "kind": "desktop_state", "desktop", "enabled", "state",
    /// "viewers" }`.
    DesktopState {
        #[serde(flatten)]
        payload: serde_json::Map<String, serde_json::Value>,
    },

    /// Remote desktop: `k2 desktop open` asks the caller's client to open
    /// (or focus) its Desktop tab. APP-LEVEL; a client acts only when `for`
    /// is its own identity on this server (its login, or `owner` for the
    /// owner token).
    ///
    /// Wire: `{ "kind": "open_desktop", "desktop", "display", "for" }`.
    OpenDesktop {
        #[serde(flatten)]
        payload: serde_json::Map<String, serde_json::Value>,
    },

    /// Room-scope R9 (0.46.1): a room's access list may have changed (a
    /// grant, role or guest change, or the owner's hide-names switch).
    /// APP-LEVEL refetch signal for owner clients (Settings, Gardens); the
    /// App activity socket maps it to `room_members_changed` for passes
    /// holding `room:members` in that room.
    ///
    /// Wire: `{ "kind": "room_members_changed", "room": string | null }`
    /// (`null` = any room).
    RoomMembersChanged { room: Option<String> },

    /// Room-scope R16 (0.46.1): an App's live deployment changed (a deploy,
    /// rollback or auto-rollback went live). APP-LEVEL for owner clients;
    /// the App activity socket sends `app_deployed` in the App's own room to
    /// that App's passes and guests only.
    ///
    /// Wire: `{ "kind": "app_deployed", "appId", "serviceId", "projectId",
    /// "seed": string | null, "deployment": string | null, "deployKind" }`.
    ///
    /// `deployKind` (0.46.4, update continuity R16) says what went live:
    /// `deploy`, `start`, `restart`, `rehost` (K2 moved the same Seed to a
    /// fresh instance after a K2 update), `rollback` or `auto_rollback`. It
    /// is not named `kind` because `kind` is the event tag. Older clients
    /// ignore it. `deployment` is the live instance's row, whose own `kind`
    /// can differ after a rollback (the warm instance's original deploy).
    AppDeployed {
        #[serde(rename = "appId")]
        app_id: String,
        #[serde(rename = "serviceId")]
        service_id: String,
        #[serde(rename = "projectId")]
        project_id: String,
        seed: Option<String>,
        deployment: Option<String>,
        #[serde(rename = "deployKind")]
        deploy_kind: String,
    },
    /// thread-read-v1 (0.46.1): one person's read state of one Thread
    /// changed (they read or muted it on some device, someone else posted,
    /// a card was answered / voided / expired, the Thread moved). PERSON-
    /// SCOPED: `/cli/sessions/events` forwards it only to sockets of that
    /// person (the owner token and every login the owner linked are one
    /// person), so the desktop and the phone stay in step.
    ///
    /// Wire: `{ "kind": "thread_read", "id": conversationId, "projectId",
    /// "seq" (= lastReadSeq), "lastReadSeq", "lastSeq", "unread",
    /// "waiting", "muted", "mutedUntil"?, "total", "waitingTotal" }`.
    ThreadRead(ReadFrame),

    /// thread-read-v1: the same for one project chat (`id` = group id,
    /// no `projectId`; `waiting` is always 0). Person-scoped.
    ProjectRead(ReadFrame),

    /// homes-sync-v1 (0.46.1): one person's Homes changed on this server
    /// (a device pushed). PERSON-SCOPED: `/cli/sessions/events` forwards it
    /// only to sockets of that person (the owner token and every login the
    /// owner linked are one person). A device whose cursor is behind
    /// pulls `GET /cli/me/homes?since=`. Carries no Home names.
    ///
    /// Wire: `{ "kind": "homes_changed", "cursor": number }`.
    HomesChanged {
        #[serde(skip)]
        person: String,
        cursor: i64,
    },

    /// Agent live docs (0.47.1, `k5 doc open <file> --for <person>`): open
    /// a doc as a tab in that person's app, in the background (never
    /// focus, never a workspace switch). PERSON-SCOPED like
    /// `homes_changed`: only that person's sockets get it.
    ///
    /// Wire: `{ "kind": "open_doc", "projectId", "workspace" (absolute
    /// root), "rel", "by" (pid), "byName", "focus": false }`.
    OpenDoc {
        #[serde(skip)]
        person: String,
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        by: String,
        #[serde(rename = "byName")]
        by_name: String,
        focus: bool,
    },

    /// homes-sync-v1: a device was removed from this person's Homes sync
    /// (Server settings). Person-scoped like `homes_changed`. The removed
    /// device stops syncing (its pulls and pushes now answer 410).
    ///
    /// Wire: `{ "kind": "homes_device_removed", "deviceId": string }`.
    HomesDeviceRemoved {
        #[serde(skip)]
        person: String,
        #[serde(rename = "deviceId")]
        device_id: String,
    },

    /// stash-sync-v1 (0.46.7): one person's prompt stash changed on this
    /// server (a device pushed). PERSON-SCOPED like `homes_changed`: only
    /// that person's sockets get it. A device whose cursor differs pulls
    /// `GET /cli/me/stash?since=`. Carries no stash content.
    ///
    /// Wire: `{ "kind": "stash_changed", "cursor": number }`.
    StashChanged {
        #[serde(skip)]
        person: String,
        cursor: i64,
    },

    /// 0.46.6 pair success: a Companion pairing code finished. PERSON-
    /// SCOPED to whoever minted it (the owner token and every login the
    /// owner linked are one person; a login that minted for itself is its
    /// own person), so only the minter's clients see it. Pair a phone
    /// switches from the QR to its success or expired state, and the
    /// phones list adds the new phone without a refetch.
    ///
    /// Wire: `{ "kind": "pair_code_changed", "codeId": "pc_…", "state":
    /// "paired" | "expired" | "void", "user": login, "deviceName": string |
    /// null, "sessionId": string | null }`. `deviceName` / `sessionId` (the
    /// paired phone's row id in `GET /cli/auth/devices`, what revoke takes)
    /// are set on `paired` only. `void` = the code can't be used any more
    /// for another reason (a newer code replaced it, or the login changed).
    /// Never the code itself or a token.
    PairCodeChanged {
        #[serde(skip)]
        person: String,
        #[serde(rename = "codeId")]
        code_id: String,
        state: String,
        user: String,
        #[serde(rename = "deviceName")]
        device_name: Option<String>,
        #[serde(rename = "sessionId")]
        session_id: Option<String>,
    },

    /// Voice rooms (prd-k2-voice-rooms-v1 §9.1, preview): this server's
    /// rooms, who's in them or its hosting state changed. APP-LEVEL
    /// refetch signal: clients re-read `GET /cli/voice/rooms` (which
    /// carries `hosting` too, so there is no separate hosting event).
    /// Published by the daemon's SW-3 follower and the room routes, only
    /// while the preview is on.
    ///
    /// Wire: `{ "kind": "voice_rooms_changed", "rev": number }` (`rev` is
    /// the rooms list's own `rev`).
    VoiceRoomsChanged { rev: u64 },

    /// prd-setup-checklist-v1 (C1): a setup checklist changed. Refetch
    /// signal: clients re-read `GET /cli/first-run/status`. PERSON-SCOPED
    /// like `homes_changed` when `person` is set (hide, show, skip and
    /// finish: only that person's sockets, the owner token and every login
    /// the owner linked being one person; the owner dismissing the account
    /// prompt). `None` reaches every socket: something every list reads
    /// changed (the owner linked a login, or the `setupChecklist` switch
    /// flipped). Carries nothing else.
    ///
    /// Wire: `{ "kind": "first_run_changed" }`.
    FirstRunChanged {
        #[serde(skip)]
        person: Option<String>,
    },

    /// What one Connect login may do changed: its role, "Can clone", its
    /// Voice & Chat only shares, a forced password change, the owner link,
    /// or its chat grant (`login_access_live`). LOGIN-SCOPED, narrower than
    /// a person: `/cli/sessions/events` forwards it only to sockets held by
    /// that login's own session ([`Self::login`]), never to the owner
    /// token's or another login's, even the same person's.
    ///
    /// Wire: `{ "kind": "access_changed" }`, the same frame
    /// `/cli/skin/me/events?scope=me` sends an App pass. No details: the
    /// client reads its access again (`GET /cli/auth/whoami`, and in a
    /// call its recording controls).
    AccessChanged {
        #[serde(skip)]
        login: String,
    },
    /// The successor signal (K5 ships as a new app): what
    /// `GET /cli/successor` answers changed. `None` reaches every socket (a
    /// manifest brought, changed or dropped a verified block); a person
    /// only that person's sockets (they hid or showed it). Refetch signal,
    /// carries nothing else.
    ///
    /// Wire: `{ "kind": "successor_changed" }`.
    SuccessorChanged {
        #[serde(skip)]
        person: Option<String>,
    },
}

/// The body of a `thread_read` / `project_read` frame (thread-read-v1).
/// `person` routes it and never goes on the wire.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReadFrame {
    #[serde(skip)]
    pub person: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The person's read cursor (= `lastReadSeq`).
    pub seq: i64,
    pub last_read_seq: i64,
    /// The conversation's newest seq.
    pub last_seq: i64,
    pub unread: i64,
    pub waiting: i64,
    pub muted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted_until: Option<i64>,
    /// The person's badge total on this server.
    pub total: i64,
    pub waiting_total: i64,
}

impl ReadFrame {
    /// A frame from one conversation's state and the person's totals.
    pub fn of(person: &str, item: &k2_core::read_state::ReadItem, totals: k2_core::read_state::Totals) -> Self {
        Self {
            person: person.to_string(),
            id: item.id.clone(),
            project_id: item.project_id.clone(),
            seq: item.last_read_seq,
            last_read_seq: item.last_read_seq,
            last_seq: item.last_seq,
            unread: item.unread,
            waiting: item.waiting,
            muted: item.muted,
            muted_until: item.muted_until,
            total: totals.total,
            waiting_total: totals.waiting_total,
        }
    }
}

impl SessionEvent {
    /// The person a person-scoped event belongs to (thread-read-v1,
    /// homes-sync-v1);
    /// `None` for every other event.
    pub fn person(&self) -> Option<&str> {
        match self {
            SessionEvent::ThreadRead(f) | SessionEvent::ProjectRead(f) => Some(f.person.as_str()),
            SessionEvent::HomesChanged { person, .. }
            | SessionEvent::HomesDeviceRemoved { person, .. }
            | SessionEvent::StashChanged { person, .. }
            | SessionEvent::OpenDoc { person, .. }
            | SessionEvent::PairCodeChanged { person, .. } => Some(person.as_str()),
            SessionEvent::FirstRunChanged { person } | SessionEvent::SuccessorChanged { person } => person.as_deref(),
            _ => None,
        }
    }

    /// The one login a login-scoped event belongs to (`access_changed`);
    /// `None` for every other event.
    pub fn login(&self) -> Option<&str> {
        match self {
            SessionEvent::AccessChanged { login } => Some(login.as_str()),
            _ => None,
        }
    }

    /// The wire `kind` tag serde writes for this variant.
    ///
    /// Home 0.43.2 (Z24): the shared registry
    /// `src/shared/session-event-kinds.json` lists every kind the client
    /// must handle or ignore on purpose. This match is exhaustive, so a new
    /// variant does not compile until it has a name here, and
    /// `session_events_ws::tests::session_event_kinds_match_shared_registry`
    /// fails until the name is in the registry too.
    // Read by the registry test only; the bin target compiles it unused.
    #[allow(dead_code)]
    pub fn kind_name(&self) -> &'static str {
        match self {
            SessionEvent::SessionAdded { .. } => "session_added",
            SessionEvent::SessionRemoved { .. } => "session_removed",
            SessionEvent::ActiveChanged { .. } => "active_changed",
            SessionEvent::SessionRenamed { .. } => "session_renamed",
            SessionEvent::AgentStatusChanged { .. } => "agent_status_changed",
            SessionEvent::SessionActivityChanged { .. } => "session_activity_changed",
            SessionEvent::ReviewQueueChanged { .. } => "review_queue_changed",
            SessionEvent::ReviewChanged { .. } => "review_changed",
            SessionEvent::TunnelStatusChanged { .. } => "tunnel_status_changed",
            SessionEvent::TunnelSubdomainsChanged { .. } => "tunnel_subdomains_changed",
            SessionEvent::TunnelIdentityChanged { .. } => "tunnel_identity_changed",
            SessionEvent::PublishServicesChanged { .. } => "publish_services_changed",
            SessionEvent::WorkspaceResourcesChanged { .. } => "workspace_resources_changed",
            SessionEvent::AgentIdentityChanged { .. } => "agent_identity_changed",
            SessionEvent::TabTitleChanged { .. } => "tab_title_changed",
            SessionEvent::SessionAddressChanged { .. } => "session_address_changed",
            SessionEvent::TabOrderChanged { .. } => "tab_order_changed",
            SessionEvent::HeartbeatStateChanged { .. } => "heartbeat_state_changed",
            SessionEvent::HeartbeatRosterChanged { .. } => "heartbeat_roster_changed",
            SessionEvent::ProjectsChanged {} => "projects_changed",
            SessionEvent::NotifyPrefsChanged {} => "notify_prefs_changed",
            SessionEvent::PersonPictureChanged { .. } => "person_picture_changed",
            SessionEvent::ChatHistoryChanged {} => "chat_history_changed",
            SessionEvent::TokenUsageChanged {} => "token_usage_changed",
            SessionEvent::LlmAccountsChanged { .. } => "llm_accounts_changed",
            SessionEvent::LlmOutOfUsage { .. } => "llm_out_of_usage",
            SessionEvent::HeartbeatTurnedOff { .. } => "heartbeat_turned_off",
            SessionEvent::SubscriptionUsageChanged { .. } => "subscription_usage_changed",
            SessionEvent::ZenChanged {} => "zen_changed",
            SessionEvent::ZenAgentsOrderChanged {} => "zen_agents_order_changed",
            SessionEvent::SourcesChanged { .. } => "sources_changed",
            SessionEvent::GardenDataChanged { .. } => "garden_data_changed",
            SessionEvent::GrokbotsChanged { .. } => "grokbots_changed",
            SessionEvent::HooksInstallFailed { .. } => "hooks_install_failed",
            SessionEvent::ActivityChanged { .. } => "activity_changed",
            SessionEvent::PresenceChanged { .. } => "presence_changed",
            SessionEvent::OpenUrl { .. } => "open_url",
            SessionEvent::ProjectGroupsChanged { .. } => "project_groups_changed",
            SessionEvent::FeedbackChanged { .. } => "feedback_changed",
            SessionEvent::ProductFeedbackStatus { .. } => "product_feedback_status",
            SessionEvent::AppApprovalsChanged { .. } => "app_approvals_changed",
            SessionEvent::DocCoresChanged { .. } => "doc_cores_changed",
            SessionEvent::BoardFileChanged { .. } => "board_file_changed",
            SessionEvent::DocStructureChanged { .. } => "doc_structure_changed",
            SessionEvent::DocConflictCopy { .. } => "doc_conflict_copy",
            SessionEvent::DocVersionChanged { .. } => "doc_version_changed",
            SessionEvent::TicketChanged { .. } => "ticket_changed",
            SessionEvent::MailChanged { .. } => "mail_changed",
            SessionEvent::JobsChanged { .. } => "jobs_changed",
            SessionEvent::SewChanged { .. } => "sew_changed",
            SessionEvent::OrgChartChanged { .. } => "org_chart_changed",
            SessionEvent::DomainsChanged { .. } => "domains_changed",
            SessionEvent::FederationPeersChanged { .. } => "federation_peers_changed",
            SessionEvent::RemoteSessionAccessDenied { .. } => "remote_session_access_denied",
            SessionEvent::FsChanged { .. } => "fs_changed",
            SessionEvent::GitChanged { .. } => "git_changed",
            SessionEvent::GitNotesChanged { .. } => "git_notes_changed",
            SessionEvent::OpenChanges { .. } => "open_changes",
            SessionEvent::SimState { .. } => "sim_state",
            SessionEvent::OpenMobile { .. } => "open_mobile",
            SessionEvent::SimHold { .. } => "sim_hold",
            SessionEvent::DesktopState { .. } => "desktop_state",
            SessionEvent::OpenDesktop { .. } => "open_desktop",
            SessionEvent::RoomMembersChanged { .. } => "room_members_changed",
            SessionEvent::AppDeployed { .. } => "app_deployed",
            SessionEvent::ThreadRead(_) => "thread_read",
            SessionEvent::ProjectRead(_) => "project_read",
            SessionEvent::HomesChanged { .. } => "homes_changed",
            SessionEvent::HomesDeviceRemoved { .. } => "homes_device_removed",
            SessionEvent::StashChanged { .. } => "stash_changed",
            SessionEvent::OpenDoc { .. } => "open_doc",
            SessionEvent::PairCodeChanged { .. } => "pair_code_changed",
            SessionEvent::VoiceRoomsChanged { .. } => "voice_rooms_changed",
            SessionEvent::FirstRunChanged { .. } => "first_run_changed",
            SessionEvent::AccessChanged { .. } => "access_changed",
            SessionEvent::SuccessorChanged { .. } => "successor_changed",
        }
    }
}

/// One nested-subdomain target on the wire (0074): the internal endpoint
/// the label routes to plus the attributed workspace's `projects.id`
/// (`null` = unattributed — the label exists on the control plane but no
/// workspace has created/claimed it through this daemon). Serialized
/// identically inside `GET /cli/tunnel/subdomains` and the
/// [`SessionEvent::TunnelSubdomainsChanged`] broadcast — one shape, two
/// transports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubdomainTargetWire {
    /// Internal target endpoint, e.g. `localhost:3000`.
    pub target: String,
    /// Attributed workspace (`projects.id`), `null` when unattributed.
    #[serde(rename = "projectId")]
    pub project_id: Option<String>,
}

/// The canonical `{primary, targets}` payload BOTH surfaces serve: the
/// cached control-plane routing map (`tunnel::subdomains::current()`)
/// overlaid with the daemon-local 0074 attribution table. Building it in
/// ONE place is what keeps `GET /cli/tunnel/subdomains` and the
/// `tunnel_subdomains_changed` broadcast from ever drifting apart.
/// Attribution rows for labels that are NOT in the routing map are
/// ignored (stale claims for removed labels don't invent rows).
pub fn tunnel_subdomains_snapshot() -> (String, HashMap<String, SubdomainTargetWire>) {
    let map = k2_core::tunnel::subdomains::current();
    let attribution = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::SubdomainWorkspace::map(&conn).unwrap_or_default()
    };
    let targets = map
        .targets
        .iter()
        .map(|(label, target)| {
            (
                label.clone(),
                SubdomainTargetWire {
                    target: target.clone(),
                    project_id: attribution.get(label).cloned(),
                },
            )
        })
        .collect();
    (map.primary.clone(), targets)
}

/// Emit the app-level `tunnel_subdomains_changed` broadcast carrying the
/// current canonical snapshot. Called from the claim/unclaim routes
/// (attribution changed, map identical) — the refresh-loop path arrives
/// via the `HookEvent::TunnelSubdomainsChanged` mirror in `events.rs`,
/// which serializes the same snapshot.
pub fn emit_tunnel_subdomains_changed() {
    let (primary, targets) = tunnel_subdomains_snapshot();
    let _ = emit(SessionEvent::TunnelSubdomainsChanged { primary, targets });
}

static SENDER: OnceLock<broadcast::Sender<SessionEvent>> = OnceLock::new();

/// Lazy accessor for the broadcast sender. First caller creates the
/// channel. Cheap — the OnceLock is a single atomic load on the hot
/// path.
pub fn sender() -> &'static broadcast::Sender<SessionEvent> {
    SENDER.get_or_init(|| broadcast::channel(EVENT_CHANNEL_CAP).0)
}

/// Take a fresh `Receiver`. One per WS subscriber. Drops cleanly
/// when the subscriber disconnects.
pub fn subscribe() -> broadcast::Receiver<SessionEvent> {
    sender().subscribe()
}

/// Best-effort emit. Returns `Ok(n)` with the number of subscribers
/// the event was queued for; `Err` when there are zero subscribers
/// (treated as a no-op by callers via `let _ =`). The emit cost is
/// bounded — broadcast doesn't synchronize beyond a single atomic
/// per subscriber.
pub fn emit(event: SessionEvent) -> Result<usize, broadcast::error::SendError<SessionEvent>> {
    // prd-daemon-activity-and-thread-working-v1 S4 (RL7): the hook and
    // title memos are gone; `/cli/presence/summary`, `/cli/ops/overview`
    // and the `/v1` busy check read the activity store.
    sender().send(event)
}

/// 0.40.150 — best-effort broadcast that the token-usage ledger gained
/// rows. Called from the ledger scanner after a pass that read files;
/// the `let _ =` swallows the no-subscribers case. Payload-free (the
/// ProjectsChanged convention): consumers re-query the ledger.
pub fn emit_token_usage_changed() {
    let _ = emit(SessionEvent::TokenUsageChanged {});
}

/// Best-effort: the custom-domain inventory changed (refetch signal).
pub fn emit_domains_changed(reason: &str, apex: Option<&str>) {
    let _ = emit(SessionEvent::DomainsChanged {
        reason: reason.to_string(),
        apex: apex.map(str::to_string),
    });
}

/// Best-effort: the LLM login wallet changed (refetch signal).
pub fn emit_llm_accounts_changed(tool: Option<&str>) {
    let _ = emit(SessionEvent::LlmAccountsChanged { tool: tool.map(str::to_string) });
}

/// Best-effort: an agent ran out of usage and its Thread has K2's notice
/// (`llm_out_notice`).
pub fn emit_llm_out_of_usage(p: &crate::llm_out_notice::Posted) {
    let _ = emit(SessionEvent::LlmOutOfUsage {
        address: p.addr.clone(),
        workspace_id: p.workspace_id.clone(),
        tool: p.tool.as_str().to_string(),
        login: p.login.clone(),
        resets_at: p.resets_at,
        switched_to: p.switched_to.clone(),
        notice_id: p.doc_id.clone(),
    });
}

/// 0.46.17: a heartbeat was turned off or paused (see
/// [`SessionEvent::HeartbeatTurnedOff`]).
pub fn emit_heartbeat_turned_off(t: &crate::heartbeat_turned_off::TurnedOff) {
    let _ = emit(SessionEvent::HeartbeatTurnedOff {
        workspace_id: t.workspace_id.clone(),
        address: t.address.clone(),
        name: t.name.clone(),
        state: t.state.to_string(),
        reason: t.reason.clone(),
        failures: t.failures,
        paused_until: t.paused_until,
        notice_id: t.notice_id.clone(),
    });
}

/// Best-effort: subscription limits were written (Usage v2, B20).
pub fn emit_subscription_usage_changed(tool: Option<&str>, account_id: Option<&str>, source: &str) {
    emit_subscription_usage_changed_at(tool, account_id, source, None);
}

/// As [`emit_subscription_usage_changed`], naming when the reading was
/// measured (single-record path; the old path sends none).
pub fn emit_subscription_usage_changed_at(tool: Option<&str>, account_id: Option<&str>, source: &str, observed_at: Option<&str>) {
    let _ = emit(SessionEvent::SubscriptionUsageChanged {
        tool: tool.map(str::to_string),
        account_id: account_id.map(str::to_string),
        source: source.to_string(),
        observed_at: observed_at.map(str::to_string),
    });
}

/// 0.39.39 (#677.1) — best-effort broadcast that a heartbeat session's
/// live (PTY-attached) state flipped. Call with `live=true` right after
/// stamping `active_terminal_id` on a heartbeat spawn, and `live=false`
/// when the PTY exits (the unregister chokepoint does the latter). The
/// broadcast `let _ =`-swallows the no-subscribers case. `workspace_path`
/// is the project path. Do not pass "" — an empty cwd is not delivered
/// to a workspace subscriber.
pub fn emit_heartbeat_live(workspace_path: &str, project_id: &str, agent: &str, live: bool) {
    let _ = emit(SessionEvent::HeartbeatStateChanged {
        workspace_path: workspace_path.to_string(),
        project: project_id.to_string(),
        agent: agent.to_string(),
        live,
    });
}

/// Heartbeat-drawer live-update fix — best-effort broadcast that a
/// project's heartbeat roster mutated (a CRUD change, NOT a live flip).
/// Call right after the mutation SUCCEEDS; consumers re-fetch the
/// canonical list. The broadcast `let _ =`-swallows the no-subscribers
/// case. `project_id` may be empty when the caller couldn't resolve it —
/// the WS path filter still routes the nudge on `workspace_path`.
pub fn emit_heartbeat_roster_changed(workspace_path: &str, project_id: &str) {
    let _ = emit(SessionEvent::HeartbeatRosterChanged {
        workspace_path: workspace_path.to_string(),
        project_id: project_id.to_string(),
    });
}

/// The `fields` words an [`SessionEvent::AgentIdentityChanged`] may carry.
pub const AGENT_IDENTITY_FIELDS: [&str; 5] = ["name", "displayName", "handle", "color", "image"];

/// Which registered workspace an identity change is about.
#[derive(Debug, Clone, Copy)]
pub enum AgentIdentityTarget<'a> {
    /// `projects.path`.
    Path(&'a str),
    /// `projects.id`.
    Id(&'a str),
}

/// Build the [`SessionEvent::AgentIdentityChanged`] for one workspace from
/// the daemon's CURRENT rows (never the request). `None` when the workspace
/// isn't registered (nothing on any client shows it) or `fields` is empty.
/// Panics on a `fields` word outside [`AGENT_IDENTITY_FIELDS`] — a typo at
/// an emit site must fail its test, not ship a word no client knows.
pub fn agent_identity_event(target: AgentIdentityTarget<'_>, fields: &[&str]) -> Option<SessionEvent> {
    for f in fields {
        assert!(
            AGENT_IDENTITY_FIELDS.contains(f),
            "unknown agent identity field {f:?} (add it to AGENT_IDENTITY_FIELDS)"
        );
    }
    if fields.is_empty() {
        return None;
    }
    let (id, path, name, color, handle) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (sql, key) = match target {
            AgentIdentityTarget::Path(p) => ("SELECT id, path, name, color FROM projects WHERE path = ?1", p),
            AgentIdentityTarget::Id(i) => ("SELECT id, path, name, color FROM projects WHERE id = ?1", i),
        };
        let row: Option<(String, String, String, Option<String>)> = conn
            .query_row(sql, rusqlite::params![key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .ok();
        let (id, path, name, color) = row?;
        let handle = k2_core::workspace::handle::project_handle(&conn, &id).unwrap_or_default();
        (id, path, name, color.unwrap_or_default(), handle)
    };
    // AGENT.md read happens outside the DB lock.
    let display_name = k2_core::workspace::display::agent_display_name(&path);
    Some(SessionEvent::AgentIdentityChanged {
        project_id: id,
        workspace_path: path,
        fields: fields.iter().map(|f| f.to_string()).collect(),
        name,
        display_name,
        handle,
        color,
    })
}

/// Best-effort broadcast of [`agent_identity_event`]. Call right after the
/// identity write SUCCEEDS, on every path that renames (or recolors /
/// re-images) an agent. The broadcast `let _ =`-swallows the
/// no-subscribers case.
pub fn emit_agent_identity_changed(target: AgentIdentityTarget<'_>, fields: &[&str]) {
    if let Some(ev) = agent_identity_event(target, fields) {
        let _ = emit(ev);
    }
}

/// Test helper: drain everything queued on `rx` (the emit is synchronous,
/// so call it right after the write returns) and keep the
/// `AgentIdentityChanged` events for `project_id`. The bus is
/// process-global; other tests' events are skipped. A lagged receiver
/// fails loudly (an event may have been lost).
#[cfg(test)]
pub(crate) fn take_identity_events(
    rx: &mut broadcast::Receiver<SessionEvent>,
    project_id: &str,
) -> Vec<SessionEvent> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(ev @ SessionEvent::AgentIdentityChanged { .. }) => {
                if let SessionEvent::AgentIdentityChanged { project_id: id, .. } = &ev {
                    if id == project_id {
                        out.push(ev);
                    }
                }
            }
            Ok(_) => continue,
            Err(broadcast::error::TryRecvError::Empty) => return out,
            Err(e) => panic!("session bus recv error: {e:?}"),
        }
    }
}

/// Files-drawer multi-writer live refresh — best-effort broadcast that
/// absolute paths under a workspace changed. Skip empty workspace or an
/// empty path set (no-op). Callers resolve `workspace_path` via
/// [`resolve_workspace_for_path`] (longest registered project prefix, or
/// parent-dir fallback). The broadcast `let _ =`-swallows the
/// no-subscribers case.
pub fn emit_fs_changed(workspace_path: &str, paths: impl IntoIterator<Item = String>) {
    if workspace_path.is_empty() {
        return;
    }
    let paths: Vec<String> = paths.into_iter().filter(|p| !p.is_empty()).collect();
    if paths.is_empty() {
        return;
    }
    let _ = emit(SessionEvent::FsChanged {
        workspace_path: workspace_path.to_string(),
        paths,
    });
}

/// Changes tab v1 — broadcast `git_changed` for one workspace. Empty
/// workspace or rev is a no-op. Called by `git_live` (debounced watcher
/// bursts and git routes that just changed the repo).
pub fn emit_git_changed(workspace_path: &str, repo_root: &str, rev: &str) {
    if workspace_path.is_empty() || rev.is_empty() {
        return;
    }
    let _ = emit(SessionEvent::GitChanged {
        workspace_path: workspace_path.to_string(),
        repo_root: repo_root.to_string(),
        rev: rev.to_string(),
    });
}

/// Changes tab v1.1 — broadcast `git_notes_changed` for one workspace
/// path (empty is a no-op).
pub fn emit_git_notes_changed(workspace_path: &str) {
    if workspace_path.is_empty() {
        return;
    }
    let _ = emit(SessionEvent::GitNotesChanged { workspace_path: workspace_path.to_string() });
}

/// `k2 changes open` — ask clients showing `workspace_path` to open its
/// Changes tab (empty is a no-op).
pub fn emit_open_changes(workspace_path: &str) {
    if workspace_path.is_empty() {
        return;
    }
    let _ = emit(SessionEvent::OpenChanges { workspace_path: workspace_path.to_string() });
}

/// Mobile dev: the sim manager's event hook (`k2_core::sim::manager`):
/// `sim_state`, `open_mobile`, `sim_hold`. Unknown kinds are dropped
/// loudly in the log (a new kind needs a variant and a registry row).
pub fn emit_sim(kind: &str, payload: serde_json::Value) {
    let serde_json::Value::Object(payload) = payload else {
        k2_core::log_debug!("[sim] WARN event {kind} payload is not an object");
        return;
    };
    let ev = match kind {
        "sim_state" => SessionEvent::SimState { payload },
        "open_mobile" => SessionEvent::OpenMobile { payload },
        "sim_hold" => SessionEvent::SimHold { payload },
        other => {
            k2_core::log_debug!("[sim] WARN unknown sim event kind {other}");
            return;
        }
    };
    let _ = emit(ev);
}

/// Remote desktop: `desktop_state` / `open_desktop` (`desktop::routes`).
/// Unknown kinds are dropped loudly in the log.
pub fn emit_desktop(kind: &str, payload: serde_json::Value) {
    let serde_json::Value::Object(payload) = payload else {
        k2_core::log_debug!("[desktop] WARN event {kind} payload is not an object");
        return;
    };
    let ev = match kind {
        "desktop_state" => SessionEvent::DesktopState { payload },
        "open_desktop" => SessionEvent::OpenDesktop { payload },
        other => {
            k2_core::log_debug!("[desktop] WARN unknown desktop event kind {other}");
            return;
        }
    };
    let _ = emit(ev);
}

/// Path-boundary match shared by list-for-workspace and the workspace
/// socket. Trailing slashes are ignored. A query that trims to empty
/// (`/` or `""`) matches an empty cwd or any cwd that starts with `/`.
/// `/x/foo` does not match `/x/foobar`.
pub fn cwd_path_boundary_matches(cwd: &str, query: &str) -> bool {
    let trimmed = query.trim_end_matches('/');
    let prefix_with_slash = if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("{trimmed}/")
    };
    let cwd_trim = cwd.trim_end_matches('/');
    cwd_trim == trimmed || cwd.starts_with(&prefix_with_slash)
}

/// Index of the longest registered project path that is a path-boundary
/// prefix of `path`. Empty project paths (including `/`, which trims to
/// empty) are skipped. No parent-directory fallback. `None` when nothing
/// matches. Equal lengths keep the earlier row.
pub fn longest_registered_project_index(path: &str, project_paths: &[String]) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for (i, raw) in project_paths.iter().enumerate() {
        let root = raw.trim_end_matches('/');
        if root.is_empty() {
            continue;
        }
        if !cwd_path_boundary_matches(path, root) {
            continue;
        }
        let len = root.len();
        let take = match best {
            None => true,
            Some((_, best_len)) => len > best_len,
        };
        if take {
            best = Some((i, len));
        }
    }
    best.map(|(i, _)| i)
}

/// Whether `cwd` belongs on a workspace whose query path is `query`.
///
/// Does not open the database. `project_paths` is the registered project
/// paths (`projects_list()`, which already drops `_orphan` and
/// `_broadcast`). A query that trims to empty keeps the path-boundary
/// rule and does not compare projects. Every other query matches only
/// when the cwd is the query or a child of it, AND the longest registered
/// project path that is a path-boundary prefix of the cwd is the same
/// path as the longest such prefix of the query. Both missing counts as
/// equal, so an empty registry still includes a subdirectory of the query.
pub fn cwd_matches_workspace(cwd: &str, query: &str, project_paths: &[String]) -> bool {
    if query.trim_end_matches('/').is_empty() {
        return cwd_path_boundary_matches(cwd, query);
    }
    if !cwd_path_boundary_matches(cwd, query) {
        return false;
    }
    let owner = |path: &str| {
        longest_registered_project_index(path, project_paths)
            .map(|i| project_paths[i].trim_end_matches('/'))
    };
    owner(cwd) == owner(query)
}

/// Resolve the workspace root for a mutated absolute path: the longest
/// registered project path that is a prefix of `path` (exact match or
/// `root/` prefix — never `/x/foo` for `/x/foobar`). When no project
/// matches, fall back to the path's parent directory (still useful for
/// prefix-style filtering if a client subscribed with that workspace
/// root). Empty input yields empty string.
///
/// Files-drawer only. Session list and the workspace socket use
/// [`cwd_matches_workspace`], which has no parent-directory fallback.
pub fn resolve_workspace_for_path(path: &str) -> String {
    // Bare "/" is a valid absolute path (root). Don't collapse it to empty.
    if path == "/" {
        return "/".to_string();
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return String::new();
    }
    let projects = k2_core::projects_ops::projects_list().unwrap_or_default();
    let mut best: Option<String> = None;
    for p in projects {
        let root = p.path.trim_end_matches('/');
        if root.is_empty() {
            continue;
        }
        let is_match = k2_core::paths::is_under(&path, &root);
        if !is_match {
            continue;
        }
        let take = match &best {
            None => true,
            Some(cur) => root.len() > cur.len(),
        };
        if take {
            best = Some(root.to_string());
        }
    }
    if let Some(ws) = best {
        return ws;
    }
    std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// Emit one (or more) `fs_changed` events for absolute mutated paths,
/// grouping by resolved workspace root. Convenience for `/cli/fs/*`
/// mutation handlers that may touch several paths across workspaces.
pub fn emit_fs_changed_for_paths(paths: impl IntoIterator<Item = String>) {
    use std::collections::HashMap;
    let mut by_ws: HashMap<String, Vec<String>> = HashMap::new();
    for p in paths {
        if p.is_empty() {
            continue;
        }
        let ws = resolve_workspace_for_path(&p);
        if ws.is_empty() {
            continue;
        }
        by_ws.entry(ws).or_default().push(p);
    }
    for (ws, ps) in by_ws {
        emit_fs_changed(&ws, ps);
    }
}

/// Extract `tab-<paneGroupId>` from a `v2_session_map` agent_name.
/// Returns `None` for non-tab-shaped keys (pinned chat = bare UUID,
/// heartbeats = bare workspace key, legacy `<pid>:<agent>` shapes).
/// The renderer uses this to decide whether to surface the event as
/// a new tab — non-tab events are forwarded so the mobile companion
/// can see the full inventory without the renderer adopting them.
pub fn pane_group_id_from_agent(agent_name: &str) -> Option<String> {
    agent_name
        .strip_prefix("tab-")
        .map(|rest| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Agent rename live update: the wire shape clients patch from.
    #[test]
    fn agent_identity_changed_serializes_camel_case() {
        let ev = SessionEvent::AgentIdentityChanged {
            project_id: "pid".into(),
            workspace_path: "/w/sales".into(),
            fields: vec!["displayName".into(), "name".into()],
            name: "Revenue".into(),
            display_name: "Revenue".into(),
            handle: "sales".into(),
            color: "#ff00aa".into(),
        };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(json["kind"], "agent_identity_changed");
        assert_eq!(json["projectId"], "pid");
        assert_eq!(json["workspacePath"], "/w/sales");
        assert_eq!(json["fields"], serde_json::json!(["displayName", "name"]));
        assert_eq!(json["name"], "Revenue");
        assert_eq!(json["displayName"], "Revenue");
        assert_eq!(json["handle"], "sales");
        assert_eq!(json["color"], "#ff00aa");
        assert!(json.get("display_name").is_none());
        assert!(json.get("project_id").is_none());
        assert_eq!(ev.kind_name(), "agent_identity_changed");
    }

    #[test]
    fn agent_identity_event_reads_current_rows_and_skips_unregistered() {
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!("/tmp/k2-identity-ev-{}-{id}", std::process::id());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path, color) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id, "Row Name", path, "#123456"],
            )
            .expect("insert project");
        }
        let ev = agent_identity_event(AgentIdentityTarget::Id(&id), &["color"]).expect("registered");
        let SessionEvent::AgentIdentityChanged { project_id, workspace_path, fields, name, color, .. } = ev
        else {
            panic!("wrong variant");
        };
        assert_eq!(project_id, id);
        assert_eq!(workspace_path, path);
        assert_eq!(fields, vec!["color".to_string()]);
        assert_eq!(name, "Row Name");
        assert_eq!(color, "#123456");
        assert!(agent_identity_event(AgentIdentityTarget::Path(&path), &["name"]).is_some());
        assert!(agent_identity_event(AgentIdentityTarget::Path("/no/such/ws/anywhere"), &["name"]).is_none());
        assert!(agent_identity_event(AgentIdentityTarget::Id(&id), &[]).is_none());
    }

    #[test]
    #[should_panic(expected = "unknown agent identity field")]
    fn agent_identity_event_rejects_unknown_field_words() {
        let _ = agent_identity_event(AgentIdentityTarget::Id("whatever"), &["colour"]);
    }

    /// FROZEN WIRE CONTRACT (task #672): the renderer codes against
    /// EXACTLY `{ "kind": "active_changed", "activeProjectIds":
    /// string[], "activeWindowHours": number }`. Pin the serialized
    /// shape so any field rename / tag drift fails CI loudly.
    #[test]
    fn active_changed_serializes_to_frozen_contract() {
        let ev = SessionEvent::ActiveChanged {
            active_project_ids: vec!["pid-a".to_string(), "pid-b".to_string()],
            active_window_hours: 24,
        };
        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        assert_eq!(json["kind"], "active_changed");
        assert_eq!(
            json["activeProjectIds"],
            serde_json::json!(["pid-a", "pid-b"])
        );
        assert_eq!(json["activeWindowHours"], 24);
        // No stray snake_case leakage.
        assert!(json.get("active_project_ids").is_none());
        assert!(json.get("active_window_hours").is_none());
        // Exactly the three documented keys.
        let obj = json.as_object().unwrap();
        assert_eq!(obj.len(), 3, "unexpected extra fields: {obj:?}");
    }

    // ── 0.39.39 (#675/#676/#677) FROZEN WIRE CONTRACTS ──────────────
    // Each test pins the EXACT serialized `kind` tag + the EXACT field
    // key set the Wave-C renderer consumers code against. A field rename
    // or tag drift fails CI loudly.

    fn as_json(ev: &SessionEvent) -> serde_json::Value {
        serde_json::from_str(&serde_json::to_string(ev).unwrap()).unwrap()
    }

    fn assert_keys(json: &serde_json::Value, keys: &[&str]) {
        let obj = json.as_object().unwrap();
        for k in keys {
            assert!(obj.contains_key(*k), "missing key {k} in {obj:?}");
        }
        assert_eq!(
            obj.len(),
            keys.len(),
            "unexpected key set: {obj:?} (expected exactly {keys:?})"
        );
    }

    #[test]
    fn agent_status_changed_frozen_contract() {
        let json = as_json(&SessionEvent::AgentStatusChanged {
            pane_id: "term-1".into(),
            tab_id: "tab-1".into(),
            status: "start".into(),
            workspace_path: None,
        });
        assert_eq!(json["kind"], "agent_status_changed");
        assert_eq!(json["paneId"], "term-1");
        assert_eq!(json["tabId"], "tab-1");
        assert_eq!(json["status"], "start");
        // workspacePath omitted when None (skip_serializing_if).
        assert_keys(&json, &["kind", "paneId", "tabId", "status"]);

        let json_path = as_json(&SessionEvent::AgentStatusChanged {
            pane_id: "term-1".into(),
            tab_id: "tab-1".into(),
            status: "stop".into(),
            workspace_path: Some("/home/k2/agents/Corvina".into()),
        });
        assert_eq!(json_path["workspacePath"], "/home/k2/agents/Corvina");
        assert_keys(
            &json_path,
            &["kind", "paneId", "tabId", "status", "workspacePath"],
        );
    }

    /// prd-daemon-activity-and-thread-working-v1 §7.3: the renderer's
    /// activity store (S5) codes against exactly these keys; a removal
    /// and an end carry `null`s, never missing keys.
    #[test]
    fn activity_changed_frozen_contract() {
        let json = as_json(&SessionEvent::ActivityChanged {
            seq: 7,
            instance_id: "0123456789abcdef".into(),
            row: Some(serde_json::json!({ "sessionId": "s1", "display": "working" })),
            removed: None,
            turn_ended: None,
            workspace: Some(serde_json::json!({ "projectId": "p1", "display": "working" })),
            workspaces: None,
        });
        assert_eq!(json["kind"], "activity_changed");
        assert_eq!(json["seq"], 7);
        assert_eq!(json["instanceId"], "0123456789abcdef");
        assert_eq!(json["row"]["display"], "working");
        assert!(json["removed"].is_null() && json["turnEnded"].is_null());
        assert_keys(&json, &["kind", "seq", "instanceId", "row", "removed", "turnEnded", "workspace"]);

        let gone = as_json(&SessionEvent::ActivityChanged {
            seq: 8,
            instance_id: "0123456789abcdef".into(),
            row: None,
            removed: Some("s1".into()),
            turn_ended: Some(serde_json::json!({ "outcome": "success", "reason": "turn_done", "at": 1 })),
            workspace: None,
            workspaces: None,
        });
        assert!(gone["row"].is_null() && gone["workspace"].is_null());
        assert_eq!(gone["removed"], "s1");
        assert_eq!(gone["turnEnded"]["outcome"], "success");
        assert_keys(&gone, &["kind", "seq", "instanceId", "row", "removed", "turnEnded", "workspace"]);

        // hub-viewing-v1: a removal with no workspace carries every rollup.
        let rollup = serde_json::json!({ "projectId": "p1", "display": "idle" });
        let keyless = as_json(&SessionEvent::ActivityChanged {
            seq: 9,
            instance_id: "0123456789abcdef".into(),
            row: None,
            removed: Some("s2".into()),
            turn_ended: None,
            workspace: None,
            workspaces: Some(vec![rollup.clone()]),
        });
        assert!(keyless["workspace"].is_null());
        assert_eq!(keyless["workspaces"], serde_json::json!([rollup]));
        assert_keys(&keyless, &["kind", "seq", "instanceId", "row", "removed", "turnEnded", "workspace", "workspaces"]);
    }

    #[test]
    fn review_queue_changed_frozen_contract() {
        let json = as_json(&SessionEvent::ReviewQueueChanged {
            workspace_path: "/x/foo".into(),
        });
        assert_eq!(json["kind"], "review_queue_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_keys(&json, &["kind", "workspacePath"]);
    }

    #[test]
    fn review_changed_frozen_contract() {
        let json = as_json(&SessionEvent::ReviewChanged {
            workspace_path: "/x/foo".into(),
            agent: Some("scout".into()),
        });
        assert_eq!(json["kind"], "review_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["agent"], "scout");
        assert_keys(&json, &["kind", "workspacePath", "agent"]);
        let json2 = as_json(&SessionEvent::ReviewChanged {
            workspace_path: "/x/foo".into(),
            agent: None,
        });
        assert!(json2["agent"].is_null());
    }

    #[test]
    fn tunnel_status_changed_frozen_contract() {
        let json = as_json(&SessionEvent::TunnelStatusChanged {
            running: true,
            public_url: Some("https://rosita.k2.dev".into()),
        });
        assert_eq!(json["kind"], "tunnel_status_changed");
        assert_eq!(json["running"], true);
        assert_eq!(json["publicUrl"], "https://rosita.k2.dev");
        assert_keys(&json, &["kind", "running", "publicUrl"]);
    }

    /// FROZEN WIRE CONTRACT (URLs drawer + K2 Connect settings): the
    /// renderer codes against EXACTLY `{ "kind":
    /// "tunnel_subdomains_changed", "primary": string, "targets":
    /// { label: { "target": string, "projectId": string|null } } }` —
    /// the same shape `GET /cli/tunnel/subdomains` returns (0074: each
    /// target is an object carrying the workspace attribution, not the
    /// bare endpoint string it was pre-release). Pin it so a rename
    /// fails CI loudly.
    #[test]
    fn tunnel_subdomains_changed_frozen_contract() {
        let mut targets = HashMap::new();
        targets.insert(
            "staging".to_string(),
            SubdomainTargetWire {
                target: "localhost:3000".to_string(),
                project_id: Some("proj-uuid".to_string()),
            },
        );
        targets.insert(
            "preview".to_string(),
            SubdomainTargetWire {
                target: "127.0.0.1:8080".to_string(),
                project_id: None,
            },
        );
        let json = as_json(&SessionEvent::TunnelSubdomainsChanged {
            primary: "rosita".into(),
            targets,
        });
        assert_eq!(json["kind"], "tunnel_subdomains_changed");
        assert_eq!(json["primary"], "rosita");
        assert_eq!(json["targets"]["staging"]["target"], "localhost:3000");
        assert_eq!(json["targets"]["staging"]["projectId"], "proj-uuid");
        assert_eq!(json["targets"]["preview"]["target"], "127.0.0.1:8080");
        // Unattributed serializes as an EXPLICIT null, never a missing key.
        assert!(json["targets"]["preview"]["projectId"].is_null());
        assert!(json["targets"]["preview"]
            .as_object()
            .unwrap()
            .contains_key("projectId"));
        assert_eq!(json["targets"].as_object().unwrap().len(), 2);
        assert_keys(&json, &["kind", "primary", "targets"]);
        // An empty map serializes as an empty object (present key), so the
        // renderer's "no nested URLs" empty state never sees `undefined`.
        let json2 = as_json(&SessionEvent::TunnelSubdomainsChanged {
            primary: String::new(),
            targets: HashMap::new(),
        });
        assert_eq!(json2["primary"], "");
        assert!(json2["targets"].as_object().unwrap().is_empty());
    }

    /// FROZEN WIRE CONTRACT: `{ "kind": "publish_services_changed",
    /// "projectId": string }`.
    #[test]
    fn publish_services_changed_frozen_contract() {
        let json = as_json(&SessionEvent::PublishServicesChanged {
            project_id: "proj-uuid".into(),
        });
        assert_eq!(json["kind"], "publish_services_changed");
        assert_eq!(json["projectId"], "proj-uuid");
        assert_keys(&json, &["kind", "projectId"]);
        assert!(json.get("project_id").is_none());
    }

    /// FROZEN WIRE CONTRACT: `{ "kind": "workspace_resources_changed",
    /// "workspaceId": string }` (`projects.id`).
    #[test]
    fn workspace_resources_changed_frozen_contract() {
        let json = as_json(&SessionEvent::WorkspaceResourcesChanged {
            workspace_id: "proj-uuid".into(),
        });
        assert_eq!(json["kind"], "workspace_resources_changed");
        assert_eq!(json["workspaceId"], "proj-uuid");
        assert_keys(&json, &["kind", "workspaceId"]);
        assert!(json.get("workspace_id").is_none());
    }

    /// [`tunnel_subdomains_snapshot`] is the ONE builder both the GET
    /// route and the broadcast serialize: the cached routing map overlaid
    /// with the 0074 attribution table. Attributed labels carry their
    /// project id, unattributed carry None, and stale attribution rows
    /// (labels absent from the routing map) invent nothing. Uses a
    /// sentinel primary + labels so parallel tests sharing the
    /// process-global caches can't false-positive.
    #[test]
    fn tunnel_subdomains_snapshot_overlays_attribution() {
        // The routing map is process-global: every test that stores it holds
        // the env lock. Without it, this test's `store` wiped the map under
        // `nested_target_on_daemon_port_is_502_under_every_alias`, which then
        // routed its label to the daemon (a 405, not the 502; soak 10-29).
        let _env = k2_core::test_env::lock();
        let pid = std::process::id();
        let claimed = format!("snap-claimed-{pid}");
        let bare = format!("snap-bare-{pid}");
        let stale = format!("snap-stale-{pid}");

        let db = k2_core::db::shared();
        {
            let conn = db.lock();
            k2_core::db::schema::SubdomainWorkspace::claim(&conn, &claimed, "proj-snap")
                .expect("claim");
            k2_core::db::schema::SubdomainWorkspace::claim(&conn, &stale, "proj-stale")
                .expect("claim stale");
        }
        let mut map_targets = std::collections::HashMap::new();
        map_targets.insert(claimed.clone(), "localhost:3000".to_string());
        map_targets.insert(bare.clone(), "localhost:4000".to_string());
        k2_core::tunnel::subdomains::store(k2_core::tunnel::subdomains::SubdomainMap {
            primary: format!("snap-primary-{pid}"),
            targets: map_targets,
        });

        let (primary, targets) = tunnel_subdomains_snapshot();
        assert_eq!(primary, format!("snap-primary-{pid}"));
        assert_eq!(
            targets.get(&claimed),
            Some(&SubdomainTargetWire {
                target: "localhost:3000".to_string(),
                project_id: Some("proj-snap".to_string()),
            })
        );
        assert_eq!(
            targets.get(&bare),
            Some(&SubdomainTargetWire {
                target: "localhost:4000".to_string(),
                project_id: None,
            })
        );
        assert!(
            !targets.contains_key(&stale),
            "an attribution row for a label outside the routing map must not invent a target"
        );

        // Clean up the shared in-memory DB + process-global map cache.
        {
            let conn = db.lock();
            let _ = k2_core::db::schema::SubdomainWorkspace::unclaim(&conn, &claimed);
            let _ = k2_core::db::schema::SubdomainWorkspace::unclaim(&conn, &stale);
        }
        k2_core::tunnel::subdomains::store(Default::default());
    }

    #[test]
    fn tab_title_changed_frozen_contract() {
        let json = as_json(&SessionEvent::TabTitleChanged {
            workspace_path: "/x/foo".into(),
            project: "proj-uuid".into(),
            tab_id: "tab-7".into(),
            title: "My Tab".into(),
            locked: true,
        });
        assert_eq!(json["kind"], "tab_title_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["project"], "proj-uuid");
        assert_eq!(json["tabId"], "tab-7");
        assert_eq!(json["title"], "My Tab");
        assert_eq!(json["locked"], true);
        assert_keys(&json, &["kind", "workspacePath", "project", "tabId", "title", "locked"]);
    }

    #[test]
    fn tab_order_changed_frozen_contract() {
        let json = as_json(&SessionEvent::TabOrderChanged {
            workspace_path: "/x/foo".into(),
            project: "proj-uuid".into(),
            workspace: "ws-uuid".into(),
            revision: 5,
        });
        assert_eq!(json["kind"], "tab_order_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["project"], "proj-uuid");
        assert_eq!(json["workspace"], "ws-uuid");
        assert_eq!(json["revision"], 5);
        assert_keys(&json, &["kind", "workspacePath", "project", "workspace", "revision"]);
    }

    #[test]
    fn heartbeat_state_changed_frozen_contract() {
        let json = as_json(&SessionEvent::HeartbeatStateChanged {
            workspace_path: "/x/foo".into(),
            project: "proj-uuid".into(),
            agent: "nightly".into(),
            live: true,
        });
        assert_eq!(json["kind"], "heartbeat_state_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["project"], "proj-uuid");
        assert_eq!(json["agent"], "nightly");
        assert_eq!(json["live"], true);
        assert_keys(&json, &["kind", "workspacePath", "project", "agent", "live"]);
    }

    /// FROZEN WIRE CONTRACT (heartbeat-drawer live-update fix): the
    /// renderer codes against EXACTLY `{ "kind":
    /// "heartbeat_roster_changed", "workspacePath": string, "projectId":
    /// string }`. Pin the serialized shape so any rename fails CI loudly.
    #[test]
    fn heartbeat_roster_changed_frozen_contract() {
        let json = as_json(&SessionEvent::HeartbeatRosterChanged {
            workspace_path: "/x/foo".into(),
            project_id: "proj-uuid".into(),
        });
        assert_eq!(json["kind"], "heartbeat_roster_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["projectId"], "proj-uuid");
        assert_keys(&json, &["kind", "workspacePath", "projectId"]);
    }

    #[test]
    fn pane_group_id_extracts_tab_prefix() {
        assert_eq!(
            pane_group_id_from_agent("tab-abc123"),
            Some("abc123".to_string()),
        );
        assert_eq!(
            pane_group_id_from_agent("tab-uuid-with-hyphens-here"),
            Some("uuid-with-hyphens-here".to_string()),
        );
    }

    #[test]
    fn pane_group_id_is_none_for_non_tab_agents() {
        assert_eq!(pane_group_id_from_agent(""), None);
        assert_eq!(
            pane_group_id_from_agent("c3c5b9d6-e123-4456-89ab-cdef01234567"),
            None,
        );
        assert_eq!(pane_group_id_from_agent("__lead__"), None);
        assert_eq!(
            pane_group_id_from_agent("project-id:agent-name"),
            None,
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn emit_with_no_subscribers_is_a_no_op() {
        // Fresh OnceLock is fine for this test only because no other
        // subscribers exist in this process at this moment. Best-effort
        // assertion: emit returns Err (zero subscribers) and we don't
        // care.
        let res = emit(SessionEvent::SessionRemoved {
            workspace_path: "/tmp".into(),
            pane_group_id: None,
            agent_name: "test-no-subs".into(),
        });
        // Either Err (no subs) or Ok(0+) — both fine; emitter callers
        // never inspect the result.
        let _ = res;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn subscriber_receives_emitted_event() {
        // The broadcast channel is process-global, so concurrent
        // tests (especially `register`/`unregister` integrations on
        // a different test thread) can leak events into our
        // receiver. Use a unique session_id as a probe and drain
        // events until we find the one we emitted — anything else
        // is contamination and gets ignored.
        let probe_id = format!(
            "test-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        let mut rx = subscribe();
        let _ = emit(SessionEvent::SessionAdded {
            workspace_path: "/x/foo".into(),
            pane_group_id: Some("pg-1".into()),
            agent_name: "tab-pg-1".into(),
            command: Some("zsh".into()),
            args: vec![],
            session_id: probe_id.clone(),
            is_v2: true,
            sandbox_backend: None,
            label: None,
            label_locked: false,
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                panic!("did not receive probe event in time");
            }
            let got = match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(ev)) => ev,
                Ok(Err(_)) => panic!("receiver closed"),
                Err(_) => panic!("timed out waiting for probe event"),
            };
            if let SessionEvent::SessionAdded { ref session_id, .. } = got {
                if session_id == &probe_id {
                    match got {
                        SessionEvent::SessionAdded { workspace_path, pane_group_id, agent_name, .. } => {
                            assert_eq!(workspace_path, "/x/foo");
                            assert_eq!(pane_group_id.as_deref(), Some("pg-1"));
                            assert_eq!(agent_name, "tab-pg-1");
                        }
                        _ => unreachable!(),
                    }
                    break;
                }
            }
            // Otherwise: contamination from another test — keep
            // draining.
        }
    }

    #[test]
    fn workspace_path_filter_rules_match_cli_endpoint() {
        // Same predicate list-for-workspace and the workspace socket use.
        let none: Vec<String> = Vec::new();
        let matches = |cwd: &str, workspace_path: &str| {
            cwd_matches_workspace(cwd, workspace_path, &none)
        };
        assert!(matches("/x/K2", "/x/K2"));
        assert!(matches("/x/K2/sub", "/x/K2"));
        assert!(matches("/x/K2/sub/deeper", "/x/K2"));
        // Sibling — must NOT match (the exact bug `list-for-workspace`
        // got bitten by before).
        assert!(!matches("/x/K2-website", "/x/K2"));
        assert!(!matches("/x/other", "/x/K2"));
        // Trailing-slash tolerance.
        assert!(matches("/x/K2/", "/x/K2"));
        assert!(matches("/x/K2", "/x/K2/"));

        // A nested registered project is not the parent's session.
        let parent = "/x/K2".to_string();
        let nested = "/x/K2/ProposalWriter".to_string();
        let projects = vec![parent.clone(), nested.clone()];
        let nested_matches = |cwd: &str, workspace_path: &str| {
            cwd_matches_workspace(cwd, workspace_path, &projects)
        };
        assert!(
            !nested_matches(&nested, &parent),
            "nested project cwd must leave the parent workspace"
        );
        assert!(
            !nested_matches(&format!("{nested}/src"), &parent),
            "a child of the nested project must leave the parent workspace"
        );
        assert!(nested_matches(&format!("{parent}/src"), &parent));
        assert!(nested_matches(&nested, &nested));
        assert!(!nested_matches(&parent, &nested));
    }

    #[test]
    fn nested_workspace_predicate_keeps_registered_projects_apart() {
        let parent = "/proj/Parent".to_string();
        let nested = "/proj/Parent/Nested".to_string();
        let projects = vec![parent.clone(), nested.clone()];
        let matches = |cwd: &str, query: &str| cwd_matches_workspace(cwd, query, &projects);
        let worktree = format!("{parent}/.worktrees/branch");

        assert!(!matches(&nested, &parent));
        assert!(!matches(&format!("{nested}/src"), &parent));
        assert!(matches(&parent, &parent));
        assert!(matches(&format!("{parent}/src"), &parent));
        assert!(matches(&format!("{parent}/src/"), &format!("{parent}/")));
        assert!(matches(&worktree, &parent));
        assert!(matches(&format!("{worktree}/file"), &parent));

        assert!(matches(&worktree, &worktree));
        assert!(matches(&format!("{worktree}/src"), &worktree));
        assert!(!matches(&nested, &worktree));
        assert!(!matches(&parent, &worktree));

        assert!(matches(&nested, &nested));
        assert!(matches(&format!("{nested}/src"), &nested));
        assert!(!matches(&parent, &nested));
        assert!(!matches(&format!("{parent}/src"), &nested));
        assert!(!matches(&worktree, &nested));

        let foo: Vec<String> = vec!["/x/foo".to_string(), "/x/foobar".to_string()];
        assert!(!cwd_matches_workspace("/x/foobar", "/x/foo", &foo));
        assert!(!cwd_matches_workspace("/x/foo", "/x/foobar", &foo));
        assert!(!cwd_matches_workspace("/x/foobar", "/x/foo", &[]));
        assert!(cwd_matches_workspace("/x/foo/sub", "/x/foo", &[]));

        let sandbox = "/home/u/.k2/sandbox-sessions/abc";
        assert!(cwd_matches_workspace("/any/absolute", "/", &projects));
        assert!(cwd_matches_workspace(sandbox, "/", &projects));
        assert!(cwd_matches_workspace("/any/absolute", "", &projects));
        assert!(!cwd_matches_workspace("relative/cwd", "/", &projects));
        assert!(cwd_matches_workspace(&nested, "/", &projects));
    }

    /// S1 presence FROZEN WIRE CONTRACT: `{ "kind": "presence_changed",
    /// "roster": [...] }` with the RosterUser row shape (camelCase field
    /// names). The S2 renderer store + the `GET /cli/presence/roster`
    /// snapshot both code against exactly this.
    #[test]
    fn presence_changed_frozen_contract() {
        let json = as_json(&SessionEvent::PresenceChanged {
            roster: vec![crate::presence::RosterUser {
                user: "owner".into(),
                role: "owner".into(),
                window_count: 2,
                workspaces: vec!["/x/foo".into()],
                granted_edit: false,
                connected_at: 1_700_000_000,
                color: String::new(),
                first_name: None,
                last_name: None,
                display_name: String::new(),
            }],
            colors: Default::default(),
            names: Default::default(),
        });
        assert_eq!(json["kind"], "presence_changed");
        assert_keys(&json, &["kind", "roster"]);
        let row = &json["roster"][0];
        assert_eq!(row["user"], "owner");
        assert_eq!(row["role"], "owner");
        assert_eq!(row["windowCount"], 2);
        assert_eq!(row["workspaces"], serde_json::json!(["/x/foo"]));
        assert_eq!(row["grantedEdit"], false);
        assert_eq!(row["connectedAt"], 1_700_000_000i64);
        assert_eq!(row["firstName"], serde_json::Value::Null, "0.46.0 names, null when unset");
        assert_eq!(row["lastName"], serde_json::Value::Null);
        let row_obj = row.as_object().unwrap();
        assert_eq!(row_obj.len(), 8, "unexpected roster row keys: {row_obj:?}");
    }

    /// 0.40.34 FROZEN WIRE CONTRACT: `{ "kind": "open_url", "url":
    /// string, "source": string }`. The renderer's browser-tab consumer
    /// codes against exactly these keys; a tag/field drift fails CI
    /// loudly (same discipline as the 0.39.39 events above).
    #[test]
    fn open_url_frozen_contract() {
        let json = as_json(&SessionEvent::OpenUrl {
            url: "https://example.com/docs?q=1".into(),
            source: "shim".into(),
        });
        assert_eq!(json["kind"], "open_url");
        assert_eq!(json["url"], "https://example.com/docs?q=1");
        assert_eq!(json["source"], "shim");
        assert_keys(&json, &["kind", "url", "source"]);
    }

    /// Remote live-update FROZEN WIRE CONTRACT: `{ "kind":
    /// "project_groups_changed", "reason": string, "groupId"?: string }`. The renderer's
    /// `stores/project-groups.ts` consumer switches on `reason` (the
    /// legacy hook name minus its `project-group:` prefix); a tag/field
    /// drift fails CI loudly (the open_url discipline).
    #[test]
    fn project_groups_changed_frozen_contract() {
        let json = as_json(&SessionEvent::ProjectGroupsChanged {
            reason: "members-changed".into(),
            group_id: None,
        });
        assert_eq!(json["kind"], "project_groups_changed");
        assert_eq!(json["reason"], "members-changed");
        assert_keys(&json, &["kind", "reason"]);

        // 0.46.1 — with a project id the frame names it as `groupId`.
        let json = as_json(&SessionEvent::ProjectGroupsChanged {
            reason: "message-created".into(),
            group_id: Some("g-1".into()),
        });
        assert_eq!(json["kind"], "project_groups_changed");
        assert_eq!(json["reason"], "message-created");
        assert_eq!(json["groupId"], "g-1");
        assert_keys(&json, &["kind", "reason", "groupId"]);
    }

    /// Remote live-update FROZEN WIRE CONTRACT: `{ "kind":
    /// "feedback_changed", "reason": string }`. The renderer's
    /// `stores/feedback.ts` consumer switches on `reason` (the legacy
    /// hook name minus its `feedback:` prefix).
    #[test]
    fn feedback_changed_frozen_contract() {
        let json = as_json(&SessionEvent::FeedbackChanged {
            reason: "created".into(),
        });
        assert_eq!(json["kind"], "feedback_changed");
        assert_eq!(json["reason"], "created");
        assert_keys(&json, &["kind", "reason"]);
    }

    /// 0.46.4 FROZEN WIRE CONTRACT: `{ "kind": "app_approvals_changed",
    /// "pending": number }` (the renderer's App Approvals badge).
    #[test]
    fn app_approvals_changed_frozen_contract() {
        let json = as_json(&SessionEvent::AppApprovalsChanged { pending: 3 });
        assert_eq!(json["kind"], "app_approvals_changed");
        assert_eq!(json["pending"], 3);
        assert_keys(&json, &["kind", "pending"]);
    }

    /// 0.46.7 FROZEN WIRE CONTRACT: `{ "kind": "doc_cores_changed", "cores":
    /// {id: bool}, "core": string, "on": bool, "by": string }` (Settings →
    /// Cores → Multiplayer, every client).
    #[test]
    fn doc_cores_changed_frozen_contract() {
        let cores = [("markdown", false), ("text", false), ("any-file", false)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let json = as_json(&SessionEvent::DocCoresChanged {
            cores,
            core: "markdown".into(),
            on: false,
            by: "Anna".into(),
        });
        assert_eq!(
            json,
            serde_json::json!({"kind": "doc_cores_changed", "cores": {"markdown": false, "text": false, "any-file": false},
                               "core": "markdown", "on": false, "by": "Anna"})
        );
        assert_keys(&json, &["kind", "cores", "core", "on", "by"]);
    }

    /// K2 Mail FROZEN WIRE CONTRACT: `{ "kind": "mail_changed",
    /// "reason": string }` with `reason` = the legacy hook name minus
    /// its `mail:` prefix. The Settings→Email consumer switches on
    /// `reason`; a tag/field drift fails CI loudly.
    #[test]
    fn sew_changed_frozen_contract() {
        let json = as_json(&SessionEvent::SewChanged { reason: "voice-installed".into() });
        assert_eq!(json["kind"], "sew_changed");
        assert_eq!(json["reason"], "voice-installed");
        assert_keys(&json, &["kind", "reason"]);
    }

    #[test]
    fn org_chart_changed_frozen_contract() {
        let json = as_json(&SessionEvent::OrgChartChanged { revision: 7 });
        assert_eq!(json["kind"], "org_chart_changed");
        assert_eq!(json["revision"], 7);
        assert_keys(&json, &["kind", "revision"]);
    }

    #[test]
    fn mail_changed_frozen_contract() {
        let json = as_json(&SessionEvent::MailChanged {
            reason: "send-approval-requested".into(),
        });
        assert_eq!(json["kind"], "mail_changed");
        assert_eq!(json["reason"], "send-approval-requested");
        assert_keys(&json, &["kind", "reason"]);
    }

    /// FROZEN WIRE CONTRACT (prd-heartbeat-when-v1 §4.5): the Jobs drawer
    /// and Settings → Jobs code against EXACTLY `{ "kind": "jobs_changed",
    /// "workspacePath": string, "projectId": string }`.
    #[test]
    fn jobs_changed_frozen_contract() {
        let json = as_json(&SessionEvent::JobsChanged { workspace_path: "/x/foo".into(), project_id: "proj-uuid".into() });
        assert_eq!(json["kind"], "jobs_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["projectId"], "proj-uuid");
        assert_keys(&json, &["kind", "workspacePath", "projectId"]);
    }

    /// P3c (D1) FROZEN WIRE CONTRACT: a `SessionAdded` for a REAL sandbox cell
    /// carries `sandbox_backend: "microvm"` so the renderer's generic
    /// tab-adoption consumer can light the D9 orange marker. A passthrough /
    /// bare-PTY session omits the key entirely (`skip_serializing_if = None`),
    /// keeping a normal `SessionAdded` byte-identical to pre-P3c (older clients
    /// + the default path see no new field).
    #[test]
    fn session_added_sandbox_backend_serialization_contract() {
        // Real sandbox cell → the key is present and equals "microvm".
        let sandboxed = as_json(&SessionEvent::SessionAdded {
            workspace_path: "/home/u/.k2/sandbox-sessions/abc".into(),
            pane_group_id: None,
            agent_name: "api-owner-uuid".into(),
            command: Some("claude".into()),
            args: vec!["--dangerously-skip-permissions".into()],
            session_id: "sess-1".into(),
            is_v2: true,
            sandbox_backend: Some("microvm".into()),
            label: None,
            label_locked: false,
        });
        assert_eq!(sandboxed["kind"], "session_added");
        assert_eq!(sandboxed["sandbox_backend"], "microvm");
        assert_eq!(sandboxed["isV2"], true);

        // Passthrough / bare-PTY → the key is OMITTED entirely (default-OFF
        // parity: no new wire key for a normal tab).
        let plain = as_json(&SessionEvent::SessionAdded {
            workspace_path: "/x/foo".into(),
            pane_group_id: Some("pg-1".into()),
            agent_name: "tab-pg-1".into(),
            command: Some("zsh".into()),
            args: vec![],
            session_id: "sess-2".into(),
            is_v2: true,
            sandbox_backend: None,
            label: None,
            label_locked: false,
        });
        assert!(
            plain.get("sandbox_backend").is_none(),
            "a non-sandbox SessionAdded must omit sandbox_backend (byte-identical to pre-P3c): {plain:?}",
        );
    }

    /// prd-dns-pending-and-cutover-safety-v1 DN12e FROZEN WIRE CONTRACT:
    /// `{ "kind": "domains_changed", "reason": string, "apex": string|null }`.
    /// Settings → Domains refetches on it; a tag/field drift fails loudly.
    #[test]
    fn domains_changed_frozen_contract() {
        let json = as_json(&SessionEvent::DomainsChanged {
            reason: "status_changed".into(),
            apex: Some("example.com".into()),
        });
        assert_eq!(json["kind"], "domains_changed");
        assert_eq!(json["reason"], "status_changed");
        assert_eq!(json["apex"], "example.com");
        assert_keys(&json, &["kind", "reason", "apex"]);

        // Several domains at once: the key stays, as null.
        let many = as_json(&SessionEvent::DomainsChanged {
            reason: "zone_missing".into(),
            apex: None,
        });
        assert_eq!(many["kind"], "domains_changed");
        assert!(many["apex"].is_null(), "{many}");
        assert_keys(&many, &["kind", "reason", "apex"]);
    }

    /// Files-drawer multi-writer FROZEN WIRE CONTRACT:
    /// `{ "kind": "fs_changed", "workspacePath": string, "paths": string[] }`.
    #[test]
    fn fs_changed_frozen_contract() {
        let json = as_json(&SessionEvent::FsChanged {
            workspace_path: "/x/foo".into(),
            paths: vec!["/x/foo/a.rs".into(), "/x/foo/src".into()],
        });
        assert_eq!(json["kind"], "fs_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(
            json["paths"],
            serde_json::json!(["/x/foo/a.rs", "/x/foo/src"])
        );
        assert_keys(&json, &["kind", "workspacePath", "paths"]);
    }

    /// Changes tab v1 FROZEN WIRE CONTRACT (prd-changes-tab-v1):
    /// `{ "kind": "git_changed", "workspacePath", "repoRoot", "rev" }`.
    #[test]
    fn git_changed_frozen_contract() {
        let json = as_json(&SessionEvent::GitChanged {
            workspace_path: "/x/foo".into(),
            repo_root: "/x/foo".into(),
            rev: "abcd1234:7".into(),
        });
        assert_eq!(json["kind"], "git_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_eq!(json["repoRoot"], "/x/foo");
        assert_eq!(json["rev"], "abcd1234:7");
        assert_keys(&json, &["kind", "workspacePath", "repoRoot", "rev"]);
    }

    /// Changes tab v1.1 FROZEN WIRE CONTRACTS (C5).
    #[test]
    fn git_notes_changed_and_open_changes_frozen_contracts() {
        let json = as_json(&SessionEvent::GitNotesChanged { workspace_path: "/x/foo".into() });
        assert_eq!(json["kind"], "git_notes_changed");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_keys(&json, &["kind", "workspacePath"]);
        let json = as_json(&SessionEvent::OpenChanges { workspace_path: "/x/foo".into() });
        assert_eq!(json["kind"], "open_changes");
        assert_eq!(json["workspacePath"], "/x/foo");
        assert_keys(&json, &["kind", "workspacePath"]);
    }

    #[test]
    fn emit_git_notes_changed_and_open_changes_skip_empty() {
        let ws = format!("/tmp/k2-notes-emit-{}", uuid::Uuid::new_v4().simple());
        let mut rx = subscribe();
        while rx.try_recv().is_ok() {}
        emit_git_notes_changed("");
        emit_open_changes("");
        emit_git_notes_changed(&ws);
        emit_open_changes(&ws);
        let mut got = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                SessionEvent::GitNotesChanged { workspace_path } if workspace_path == ws || workspace_path.is_empty() => {
                    got.push(format!("notes:{workspace_path}"))
                }
                SessionEvent::OpenChanges { workspace_path } if workspace_path == ws || workspace_path.is_empty() => {
                    got.push(format!("open:{workspace_path}"))
                }
                _ => {}
            }
        }
        assert_eq!(got, vec![format!("notes:{ws}"), format!("open:{ws}")]);
    }

    #[test]
    fn emit_git_changed_skips_empty_and_emits_otherwise() {
        let ws = format!("/tmp/k2-git-emit-{}", uuid::Uuid::new_v4().simple());
        let mut rx = subscribe();
        while rx.try_recv().is_ok() {}
        emit_git_changed("", "/r", "x:1");
        emit_git_changed(&ws, "/r", "");
        emit_git_changed(&ws, "/r", "x:2");
        let mut got = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::GitChanged { workspace_path, rev, .. } = ev {
                if workspace_path == ws || workspace_path.is_empty() {
                    got.push(rev);
                }
            }
        }
        assert_eq!(got, vec!["x:2".to_string()]);
    }

    #[test]
    fn emit_fs_changed_skips_empty_workspace_or_paths() {
        // Unique sentinel so parallel tests sharing the process-wide bus
        // can't false-positive our "must not emit empty" assertion.
        let pid = std::process::id();
        let sentinel_ws = format!("/tmp/k2-fs-emit-skip-{pid}");
        let sentinel_path = format!("{sentinel_ws}/a");
        let mut rx = subscribe();
        // Drain any contamination already queued.
        while rx.try_recv().is_ok() {}

        emit_fs_changed("", vec![sentinel_path.clone()]);
        emit_fs_changed(&sentinel_ws, Vec::<String>::new());
        emit_fs_changed(&sentinel_ws, vec![String::new()]);

        // Nothing we just emitted should appear. Other tests may still
        // contaminate; only fail if OUR sentinel workspace shows up.
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::FsChanged { workspace_path, .. } = &ev {
                assert_ne!(
                    workspace_path, &sentinel_ws,
                    "empty workspace/paths must not emit (got {ev:?})"
                );
            }
        }

        emit_fs_changed(&sentinel_ws, vec![sentinel_path.clone()]);
        let mut found = false;
        // Drain until our event or the channel is empty (bounded).
        for _ in 0..32 {
            match rx.try_recv() {
                Ok(SessionEvent::FsChanged {
                    workspace_path,
                    paths,
                }) if workspace_path == sentinel_ws => {
                    assert_eq!(paths, vec![sentinel_path.clone()]);
                    found = true;
                    break;
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        assert!(found, "should emit for non-empty workspace+paths");
    }

    #[test]
    fn resolve_workspace_for_path_parent_fallback_when_no_project() {
        // No registered project will match this synthetic path in a
        // clean test DB — parent-dir fallback is the contract.
        let ws = resolve_workspace_for_path("/tmp/k2-fs-live-no-project/file.txt");
        assert_eq!(ws, "/tmp/k2-fs-live-no-project");
    }

    #[test]
    fn resolve_workspace_for_path_empty_input() {
        assert_eq!(resolve_workspace_for_path(""), "");
        assert_eq!(resolve_workspace_for_path("/"), "/");
    }
}
