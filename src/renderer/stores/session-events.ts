// 0.38.0 Commit 4 — daemon-authoritative session lifecycle subscription.
//
// Opens a long-lived WebSocket to `/cli/sessions/events?path=<workspace>`.
// The daemon pushes JSON frames every time a v2 session is registered or
// removed (and, eventually, renamed). Callers wire handlers per workspace
// to keep the tab store in sync with what the daemon thinks exists,
// replacing the old `sync:tabs` Tauri-event broadcast.
//
// Wire format (matches `crates/k2-daemon/src/session_events.rs`):
//   { kind: 'hello',           workspace_path, subscriber_id }
//   { kind: 'session_added',   workspace_path, paneGroupId?, agent_name, command?, args, cwd?, isV2 }
//   { kind: 'session_removed', workspace_path, paneGroupId?, agent_name }
//   { kind: 'session_renamed', workspace_path, paneGroupId?, title }
//
// Backoff + auto-reconnect: a clean Close frame from the server is
// treated as "stop trying" (e.g. workspace deauthed); any other drop
// schedules a retry with exponential backoff (500ms → 5s cap). The
// caller's `onHello` handler fires every time the WS reconnects, so
// the tabs store can choose to re-reconcile after a transient drop.
//
// Cleanup: the returned `UnsubscribeFn` closes the socket, cancels
// any pending backoff timer, and prevents further reconnect attempts.

import { getDaemonWs, invalidateDaemonWs, daemonWsBase, type DaemonWsAvailable } from '@/kessel/daemon-ws'
import { daemonCliGet } from '@/lib/daemon-cli'
import { useActiveStore } from '@/stores/active'
import { useConnectHostStore } from '@/stores/connect-host'
import { jittered } from '@/lib/backoff'
import { noteLocalOk, noteLocalTrouble } from '@/lib/local-health'
import { logRemotePath } from '@/lib/remote-path-log'
import {
  noteRemoteEventsClosed,
  noteRemoteEventsOpened,
} from '@/lib/remote-ws-drop'
import type { ServerScope } from '@/kessel/server-scope'
import { openQueuedWebSocket } from '@/lib/grid-dial-queue'
import { notePoolSocketClose } from '@/lib/pool-hooks'
import { CARRIED_KINDS, dispatchFrom, type DispatchTable } from '@/stores/session-event-kinds'
import { publishThreadAddress } from '@/lib/thread-address-bus'

// ── Wire types ───────────────────────────────────────────────────────────

export interface SessionAddedEvent {
  kind: 'session_added'
  workspace_path: string
  /** Serde renames `pane_group_id` → `paneGroupId` per the snake-vs-camel
   *  convention used elsewhere in the wire schema; we just match what the
   *  daemon emits. */
  pane_group_id: string | null
  agent_name: string
  command: string | null
  args: string[]
  session_id: string
  isV2: boolean
  /** P3c (D1) — the resolved sandbox backend name, present ONLY when the
   *  daemon ran this session under a REAL sandbox (e.g. `'microvm'`); absent
   *  (the field is `skip_serializing_if = None` daemon-side) for the default
   *  passthrough / bare-PTY path. The generic tab-adoption consumer reads it
   *  so an externally / API-spawned cell lights the D9 orange tab marker
   *  immediately, without waiting for the spawn-response echo. Optional +
   *  forward-compatible: older daemons omit it and the renderer treats the
   *  absence as "not sandboxed". */
  sandbox_backend?: string
  /** k2 sidecar SC33 — the daemon-seeded label (a sidecar's Chats name).
   *  Absent when the daemon seeded none; adopt paths fall back to the
   *  command. */
  label?: string
  /** SC33 — the label is locked (PTY titles must not replace it). */
  labelLocked?: boolean
  /** Client-only: Chat history explicit open bypasses hide-sessions. */
  forceAdopt?: boolean
}

export interface SessionRemovedEvent {
  kind: 'session_removed'
  workspace_path: string
  pane_group_id: string | null
  agent_name: string
}

export interface SessionRenamedEvent {
  kind: 'session_renamed'
  workspace_path: string
  pane_group_id: string | null
  title: string
}

export interface HelloEvent {
  kind: 'hello'
  workspace_path: string
  subscriber_id: number
  /** 0.40.48 (optional — older daemons omit it): the daemon's per-boot
   *  instance id, snake_case on the WS wire (`instance_id`; the HTTP
   *  /boot-status carries the camelCase `instanceId`). The primary room's
   *  restart detection is ConnectionGate's boot-status poll; a remote room
   *  reads it here (prd-daemon-activity-and-thread-working-v1 RL4/A28:
   *  `onAppHello` handlers receive this frame, and an id that differs
   *  from the last one seen means a daemon restart, so the activity
   *  snapshot is re-pulled). */
  instance_id?: string
}

/**
 * Canonical daemon-owned Active delta (#672,
 * .k2/prds/daemon-canonical-active.md §4.4). Broadcast on the SAME
 * session-events bus, but NOT tied to a workspace path — the daemon emits
 * it to every subscriber after any Active recompute (activate / pin /
 * dismiss / window-tick / reap-close). Carries the WHOLE set so client
 * convergence is trivial + order-independent (last-write-wins).
 */
export interface ActiveChangedEvent {
  kind: 'active_changed'
  activeProjectIds: string[]
  activeWindowHours: number
}

// ── Wave B broadcast events (#675/#677) ───────────────────────────────────
//
// These let the renderer DROP its polling intervals and subscribe to the
// daemon's source-of-truth. Wire-frozen against
// `crates/k2-daemon/src/session_events.rs`. App-level events are
// forwarded to EVERY subscriber regardless of `?path=`; workspace-scoped
// events carry a `workspacePath` and are forwarded only when it matches the
// subscriber's `?path=` (cwd-prefix rule). Field names are camelCase on the
// wire (per-field serde `rename`).

/** APP-LEVEL — an agent's working/idle status flipped. Replaces the
 *  list-running + agent-status poll in `stores/active-agents.ts`.
 *  Deprecated compat (prd-daemon-activity-and-thread-working-v1 RL5): the
 *  daemon derives it from its activity row; `activity_changed` replaces
 *  it. */
export interface AgentStatusChangedEvent {
  kind: 'agent_status_changed'
  /** The `K2_PANE_ID` the PTY was spawned with. For a v2 session this is
   *  the daemon **session id**, not the renderer's terminal id (vs-live
   *  Z30): a room maps it through its tabs' `sessionId`. */
  paneId: string
  tabId: string
  /** Canonical bucket: `start` (working) | `stop` (idle) | `permission`. */
  status: 'start' | 'stop' | 'permission'
  /** Daemon-authoritative workspace path (0.40.65+). Remote-safe
   *  attribution for Active-bar / finish toasts. Absent on older daemons. */
  workspacePath?: string | null
}

/** APP-LEVEL (0.40.39) — daemon-side per-session activity transition
 *  (session_activity.rs): Title/Bell-derived, visibility-independent.
 *  Feeds the activity store's daemon-truth map so tab spinners stay
 *  correct for hidden/unmounted panes. */
/** Deprecated compat (prd-daemon-activity-and-thread-working-v1 RL5): from
 *  the daemon's activity row (`monitoring` → working, `waiting` →
 *  permission, `unverifiable` → idle), no longer the title observer.
 *  `activity_changed` replaces it. */
export interface SessionActivityChangedEvent {
  kind: 'session_activity_changed'
  workspacePath: string
  agentName: string
  /** terminalId for tab-spawned sessions ("tab-" stripped daemon-side). */
  paneGroupId: string | null
  status: 'working' | 'idle' | 'permission'
}

/** APP-LEVEL — K2 Connect tunnel connector state transitioned. Replaces
 *  the `/cli/tunnel/status` poll in `CompanionSection.tsx`. */
export interface TunnelStatusChangedEvent {
  kind: 'tunnel_status_changed'
  running: boolean
  publicUrl: string | null
}

/** APP-LEVEL — the tunnel's cached NESTED-subdomain routing map changed
 *  (URLs drawer + K2 Connect settings): the daemon's refresh loop landed
 *  a map that differs from the cached one, OR a label's workspace
 *  attribution changed (0074 claim/unclaim). Carries the WHOLE map (not a
 *  diff) so the consumer converges without a follow-up GET; the snapshot
 *  twin is `GET /cli/tunnel/subdomains`, which returns the identical
 *  `{primary, targets}` payload. `primary` may be empty when the daemon
 *  hasn't learned the tunnel's primary label. */
export interface TunnelSubdomainsChangedEvent {
  kind: 'tunnel_subdomains_changed'
  primary: string
  /** `nested label → { target, projectId }` where `target` is the internal
   *  endpoint (e.g. `localhost:3000`) and `projectId` the attributed
   *  workspace (null = unattributed). Pre-0074 daemons sent the bare
   *  endpoint string — consumers run both shapes through
   *  `normalizeTargets` (urls-ports.ts) rather than trusting the wire. */
  targets: Record<string, { target: string; projectId: string | null } | string>
}

/** APP-LEVEL (0.45.2) — the K2 Connect tunnel identity changed: a
 *  subdomain switch, a release / forget, or a config write with a new
 *  subdomain or token. The daemon already moved its E2E listener, cert
 *  renewer, nested routes and frpc; clients reload the tunnel config. */
export interface TunnelIdentityChangedEvent {
  kind: 'tunnel_identity_changed'
  previousSubdomain: string | null
  subdomain: string | null
  publicUrl: string | null
  running: boolean
  ok: boolean
}

/** APP-LEVEL — a daemon-owned published service changed (spawn / stop /
 *  exit / boot respawn). Carries `projectId` so the workspace Published
 *  drawer can refetch `GET /cli/publish/list` only when it matches (or
 *  refetch anyway — that list is already project-scoped). Same routing
 *  class as `tunnel_subdomains_changed`. */
export interface PublishServicesChangedEvent {
  kind: 'publish_services_changed'
  projectId: string
}

/** APP-LEVEL — a workspace resource was added or removed. Carries
 *  `workspaceId` (`projects.id`) so Files / Projects / Settings refetch
 *  this list without `fetchProjects()`. Same routing class as
 *  `publish_services_changed`. */
export interface WorkspaceResourcesChangedEvent {
  kind: 'workspace_resources_changed'
  workspaceId: string
}

/** The `fields` words of `agent_identity_changed`. A newer daemon may send
 *  a word this client doesn't know; treat it like `image` (refetch). */
export type AgentIdentityField = 'name' | 'displayName' | 'handle' | 'color' | 'image'

/** APP-LEVEL — an agent was renamed (sidebar name or AGENT.md display
 *  name), re-handled, recolored or given a new picture, by any client or
 *  the CLI. `fields` says what changed; the strings are the daemon's
 *  CURRENT values, so stores patch without a refetch. The picture is never
 *  on the wire: on `image`, refetch. Same routing class as
 *  `workspace_resources_changed` (the Files drawer's live-refresh pattern). */
export interface AgentIdentityChangedEvent {
  kind: 'agent_identity_changed'
  /** `projects.id`. */
  projectId: string
  workspacePath: string
  fields: string[]
  /** `projects.name` — the sidebar / roster label. */
  name: string
  /** AGENT.md `display_name` — what agent panes show. */
  displayName: string
  handle: string
  color: string
}

// NOTE (0.40.31): the WORKSPACE-SCOPED review events (`review_queue_changed`,
// `review_changed`) are still broadcast by the daemon (the `k2 review` system
// lives on), but this app no longer consumes them — the Review Queue modal +
// ReviewPanel surfaces were deleted with the 0.40.31 cleanup. Home 0.43.2:
// they are typed so the kind registry (`session-event-kinds.ts`) can mark
// them ignored on purpose instead of letting them read as unknown.

/** WORKSPACE-SCOPED — the review queue changed. Ignored (see above). */
export interface ReviewQueueChangedEvent {
  kind: 'review_queue_changed'
  workspacePath: string
}

/** WORKSPACE-SCOPED — one review changed. Ignored (see above). */
export interface ReviewChangedEvent {
  kind: 'review_changed'
  workspacePath: string
  agent: string | null
}

/** APP-LEVEL — mail state changed (server, domain, an approval asked for or
 *  decided, a linked inbox added or removed). Refetch signal only.
 *  Consumers: Settings → Email (`onMailChanged`) and the Mail tab (`mail-tab.ts`). `reason` is
 *  `server-state-changed` | `domain-status-changed` |
 *  `send-approval-requested` | `send-decided` | `inboxes-changed` (a linked
 *  inbox added or removed). */
export interface MailChangedEvent {
  kind: 'mail_changed'
  reason: string
}

/** APP-LEVEL — a job (`k2 job`) was added, changed, paused, resumed or
 *  removed, or one of its runs started or ended (prd-heartbeat-when-v1
 *  §4.5). Refetch signal only, coalesced by the daemon to one per workspace
 *  per 250 ms. An empty `workspacePath` and `projectId` mean every workspace
 *  (pause or resume all). Consumers: the drawer's Jobs section and Settings
 *  → Logs → Jobs (`onJobsChanged`). */
export interface JobsChangedEvent {
  kind: 'jobs_changed'
  workspacePath: string
  projectId: string
}

/** APP-LEVEL — the host's custom-domain inventory changed
 *  (prd-dns-pending-and-cutover-safety-v1 DN12e): attach / remove, a manual
 *  check, the daemon's own pending-zone re-check flipping a zone, or a zone
 *  missing from k2.dev's list. Refetch signal. Consumer: Settings → K2
 *  Server → Domains (`onDomainsChanged`). `reason` is `attached` |
 *  `removed` | `refreshed` | `status_changed` | `zone_missing`; `apex` is
 *  null when several domains changed. */
/** APP-LEVEL — the Sew server on this box or its voice changed (S29 K14,
 *  S32 K26). Refetch signal for GET /cli/sew/status. Consumer: Settings →
 *  Cores → Chat Hosting (`onSewChanged`). */
export interface SewChangedEvent {
  kind: 'sew_changed'
  reason: string
}

/** APP-LEVEL — the Org Chart changed (prd-org-chart-v1 §6.2): an org,
 *  member, head, line, bulletin or position. Reload GET
 *  /cli/organization/chart when `revision` is newer than yours. */
export interface OrgChartChangedEvent {
  kind: 'org_chart_changed'
  revision: number
}

/** APP-LEVEL — the voice rooms view on this box moved (prd-k2-voice-rooms
 *  S3, lane C): occupancy, a room added or closed. Refetch signal for GET
 *  /cli/voice/rooms (its hosting state rides it too); `rev` is that list's
 *  own `rev`. Not sent while the voice preview is off. The consumer is the
 *  headset's list (`stores/voice.ts`, `onVoiceRoomsChanged`). */
export interface VoiceRoomsChangedEvent {
  kind: 'voice_rooms_changed'
  rev: number
}

export interface DomainsChangedEvent {
  kind: 'domains_changed'
  reason: string
  apex: string | null
}

/** APP-LEVEL (0.45.2) — a pinned federation peer changed on this server: a
 *  signed address notice moved its address. Refetch signal for the peers
 *  list (Settings → Connections). `reason` is `address_changed`. */
export interface FederationPeersChangedEvent {
  kind: 'federation_peers_changed'
  fingerprint: string
  reason: string
}

/** APP-LEVEL — someone's Thread push prefs changed on this server
 *  (prd-thread-push-notifications-v1 §5.5). No payload on purpose (TP21: it
 *  must not say who changed what). Refetch signal for Settings →
 *  Notifications and the Agent tab's phone switch. */
export interface NotifyPrefsChangedEvent {
  kind: 'notify_prefs_changed'
}

/** APP-LEVEL (0.46.8) — a person's profile picture on THIS server was set,
 *  replaced or removed. `person` is `owner` or a Connect username;
 *  `imageHash` is null when it was removed. `lib/person-pictures.ts`
 *  re-reads that server's list. */
export interface PersonPictureChangedEvent {
  kind: 'person_picture_changed'
  person: string
  imageHash: string | null
}

/** APP-LEVEL (thread-read-v1, 0.46.1) — one conversation's read state for
 *  THIS person changed: they read or muted it on any device, someone else
 *  posted, a card was answered / voided / expired, or a Thread moved. The
 *  daemon sends it only to sockets of the same person. The frame is the
 *  conversation's whole state plus the person's badge totals: it replaces
 *  what the client holds for `id` (`stores/unread.ts`). `projectId` is a
 *  Thread's workspace (`projects.id`); project chats have none. */
export interface ReadStateFrame {
  id: string
  projectId?: string
  /** = `lastReadSeq`. */
  seq: number
  lastReadSeq: number
  lastSeq: number
  /** Capped at 100 by the daemon ("99+"). */
  unread: number
  /** Pending choice / secret cards: only answering or dismissing clears it. */
  waiting: number
  muted: boolean
  mutedUntil?: number
  total: number
  waitingTotal: number
}

export interface ThreadReadEvent extends ReadStateFrame {
  kind: 'thread_read'
}

export interface ProjectReadEvent extends ReadStateFrame {
  kind: 'project_read'
}

/** APP-LEVEL, PERSON-SCOPED (homes-sync-v1) — this person's Homes changed
 *  on this server (one of their devices pushed). Only the person's own
 *  sockets get it; it carries no Home names. The sync runner pulls
 *  `GET /cli/me/homes?since=` when `cursor` is past its own. */
export interface HomesChangedEvent {
  kind: 'homes_changed'
  cursor: number
}

/** APP-LEVEL, PERSON-SCOPED (homes-sync-v1) — one of this person's devices
 *  was removed from Homes sync (Server settings). */
export interface HomesDeviceRemovedEvent {
  kind: 'homes_device_removed'
  deviceId: string
}

/** APP-LEVEL, PERSON-SCOPED (stash-sync-v1) — this person's prompt stash
 *  changed on this server (one of their devices pushed). No content. The
 *  stash sync runner pulls `GET /cli/me/stash?since=` when `cursor`
 *  differs from its own. */
export interface StashChangedEvent {
  kind: 'stash_changed'
  cursor: number
}

/** APP-LEVEL, PERSON-SCOPED (0.46.6 pair success) — a Companion pairing
 *  code this person minted finished: a phone `paired`, it `expired` unused,
 *  or it went `void` (a newer code replaced it, or the login changed).
 *  `deviceName` / `sessionId` (the phone's row id in `GET
 *  /cli/auth/devices`) are set on `paired` only. Never the code or a token. */
export interface PairCodeChangedEvent {
  kind: 'pair_code_changed'
  codeId: string
  state: 'paired' | 'expired' | 'void'
  user: string
  deviceName: string | null
  sessionId: string | null
}

/** APP-LEVEL (setup checklist) — a setup checklist changed: re-read
 *  `GET /cli/first-run/status`. Person-scoped when the daemon names a
 *  person (hide, show, skip, finish, the account prompt dismissed); sent
 *  to every socket when the owner links accounts or flips the switch. No
 *  payload. */
export interface FirstRunChangedEvent {
  kind: 'first_run_changed'
}

/** APP-LEVEL, LOGIN-SCOPED (the phone app) — what this Connect login may do
 *  changed. Sent only to that login's own sockets, never the owner token's.
 *  The same frame `me.events` sends an App pass. No payload: read the
 *  access again (`GET /cli/auth/whoami`). */
export interface AccessChangedEvent {
  kind: 'access_changed'
}

/** APP-LEVEL (the successor signal) — what `GET /cli/successor` answers
 *  changed: a manifest brought, changed or dropped a verified successor
 *  block (every socket), or a person hid or showed it (that person's
 *  sockets). No payload: re-read the route. */
export interface SuccessorChangedEvent {
  kind: 'successor_changed'
}

/** APP-LEVEL — a remote drive attempt was refused (owner audit). Ignored:
 *  no client surface shows it yet. Fields are snake_case on the wire. */
export interface RemoteSessionAccessDeniedEvent {
  kind: 'remote_session_access_denied'
  principal_label: string
  reason: string
  code: string
  ts: number
}

/** WORKSPACE-SCOPED — a tab's title changed (daemon-canonical, #676). A
 *  rename in one client/window broadcasts here so every other client
 *  converges its tab BAR label. `project` is the project PATH echoed under
 *  the contract name (kept distinct from the filter field so they can't
 *  drift); `tabId`/`title` are the renamed tab + its new label. */
export interface TabTitleChangedEvent {
  kind: 'tab_title_changed'
  workspacePath: string
  project: string
  tabId: string
  title: string
  /** Tab-rename stickiness — true when this title is a USER rename the
   *  daemon marked locked. Auto-sync paths in the renderer must not
   *  clobber a locked tab; the broadcast carries it so peers converge the
   *  lock too. Optional for forward-compat with daemons that pre-date the
   *  `tab_titles.locked` column. */
  locked?: boolean
}

/** WORKSPACE-SCOPED — a chat's Thread address changed because it was
 *  renamed (prd-thread-survives-tab-rename S3). The old address keeps
 *  working; views swap the address they send to and show. */
export interface SessionAddressChangedEvent {
  kind: 'session_address_changed'
  workspacePath: string
  paneGroupId: string | null
  conversationId: string
  address: string
  previousAddress: string
}

/** WORKSPACE-SCOPED — workspace tab-order/layout persistence advanced
 *  (#677). Carries the monotonic `revision` the daemon stamped on the
 *  write; a renderer re-fetches the layout when this revision is ahead of
 *  its last-known base (a remote client reordered) and drops a stale local
 *  write whose base is behind. `project`/`workspace` are the
 *  `(projectId, workspaceId)` key of the `workspace_layouts` row. */
export interface TabOrderChangedEvent {
  kind: 'tab_order_changed'
  workspacePath: string
  project: string
  workspace: string
  revision: number
}

/** WORKSPACE-SCOPED — a heartbeat session's live (PTY-attached) state
 *  flipped (#677). The daemon owns the PTY lifecycle and emits this when a
 *  heartbeat's `active_terminal_id` is stamped (live=true) or nulled
 *  (live=false). `project` is the projectId; `agent` is the heartbeat name.
 *  `workspacePath` is the project path the `?path=` filter matches.
 *  The event has no session id — settings refetches `heartbeat/list`. */
export interface HeartbeatStateChangedEvent {
  kind: 'heartbeat_state_changed'
  workspacePath: string
  project: string
  agent: string
  live: boolean
}

/** WORKSPACE-SCOPED — a project's heartbeat ROSTER mutated (a row was
 *  added / removed / archived / unarchived / enabled / disabled / edited /
 *  renamed / delivery re-targeted) — heartbeat-drawer live-update fix.
 *  Deliberately payload-free beyond addressing (the ProjectsChanged
 *  convention): consumers re-fetch the canonical list rather than patching
 *  from a diff, which stays honest for any mutation source (CLI, Settings,
 *  another window). Live (PTY) flips are NOT roster changes — those ride
 *  `heartbeat_state_changed`. `projectId` may be empty when the daemon
 *  couldn't resolve it at the emit site; consumers then rely on the
 *  socket's `?path=` filter alone. */
export interface HeartbeatRosterChangedEvent {
  kind: 'heartbeat_roster_changed'
  workspacePath: string
  projectId: string
}

/** APP-LEVEL — the registered project set changed (a project was added,
 *  removed, or re-registered) — 0.39.45, GH #18/#26. Payload-free by
 *  design: consumers re-fetch the canonical list (`fetchProjects`)
 *  rather than patching from a diff. Fires for mutations made by OTHER
 *  windows, the CLI (`k2 workspace create`), onboarding flows, and on
 *  remote daemons over K2 Connect — all the paths the old local-only
 *  Tauri `sync:projects` event never covered. */
export interface ProjectsChangedEvent {
  kind: 'projects_changed'
}

/** One aggregated PER-USER presence roster row — wire-frozen against
 *  `crates/k2-daemon/src/presence.rs::RosterUser` (S1, presence arc).
 *  `user` is `"owner"` for the synthesized owner row, else the username.
 *  There is no `viewer` role (prd-remove-viewer-role-v1.md). */
export interface PresenceRosterUser {
  user: string
  role: 'owner' | 'admin' | 'member'
  /** Open windows (app-level events sockets) this user holds. */
  windowCount: number
  /** Deduped, sorted workspace paths the user is viewing. */
  workspaces: string[]
  /** RETIRED — the daemon still sends it (always false) for older
   *  clients; nothing reads it. Edit grants went with the Viewer role. */
  grantedEdit?: boolean
  /** Unix seconds of the user's EARLIEST live connection. */
  connectedAt: number
  /** 0.46.0: the person's effective colour (chosen, else the username
   *  hash; owner-linked logins carry the owner's). Absent from an older
   *  daemon — the chip hashes the name itself. */
  color?: string
  /** 0.46.0: optional real name (display only; identity stays `user`).
   *  Absent from an older daemon. */
  firstName?: string | null
  lastName?: string | null
  /** "First Last", else the username. */
  displayName?: string
}

/** APP-LEVEL — the presence roster changed (a connection registered or
 *  deregistered). Whole-set, last-write-wins — the ActiveChanged
 *  convention: replace the local roster with the carried one. The
 *  snapshot twin is `GET /cli/presence/roster` (fetched on hello). */
export interface PresenceChangedEvent {
  kind: 'presence_changed'
  roster: PresenceRosterUser[]
  /** 0.46.0: name → effective person colour for everyone on the server
   *  (`owner`, every Connect login, the owner's display name), for chips
   *  that are not roster rows (ticket assignees). Absent from an older daemon. */
  colors?: Record<string, string>
  /** 0.46.0: login → {firstName, lastName, displayName} (also the owner's
   *  display name key), for chips that are not roster rows. */
  names?: Record<string, unknown>
}

/** APP-LEVEL — the daemon asks the renderer to open a URL in K2's embedded
 *  browser tab (browser-pane arc, 0.40.34). Emitted when a session's shim
 *  (`k2 open <url>`) or a terminal hyperlink click routes an http(s) target
 *  through `/cli/fs/open-external`: when ≥1 session-events subscriber exists
 *  the daemon SKIPS its own `open`/`xdg-open` and emits this instead, so the
 *  URL surfaces INSIDE K2 (locally AND across a K2 Connect tunnel) rather than
 *  the host's system browser. Fires regardless of `?path=` (app-level). The
 *  Rust side has already validated the scheme is http/https — no scheme
 *  handling is needed here. */
export interface OpenUrlEvent {
  kind: 'open_url'
  url: string
  /** Where the open originated: the CLI shim vs a terminal hyperlink click. */
  source: 'shim' | 'terminal-link'
}

/** APP-LEVEL — something about the project-group set changed (remote
 *  live-update fix). Host-aware twin of the legacy loopback-only
 *  `project-group:*` Tauri events, which never arrive when connected to
 *  a REMOTE host over K2 Connect. `reason` is the legacy hook name minus
 *  its `project-group:` prefix: `groups-changed` | `members-changed` |
 *  `poc-changed` | `layout-changed` | `message-created` (typed as string
 *  for forward compat). Deliberately payload-lean — a refetch signal,
 *  consumers re-fetch canonical truth (the ProjectsChanged convention). */
export interface ProjectGroupsChangedEvent {
  kind: 'project_groups_changed'
  reason: string
  /** 0.46.1 daemons: the project the change is about. Absent from older
   *  daemons (and hooks without one) — treat as "any project". */
  groupId?: string
}

/** APP-LEVEL — the feedback set changed (remote live-update fix). Twin
 *  of the legacy loopback-only `feedback:*` Tauri events. `reason` is
 *  the hook name minus its `feedback:` prefix: `created` | `answered` |
 *  `status-changed` | `commented` (string for forward compat). Refetch
 *  signal only — no item payload. */
export interface FeedbackChangedEvent {
  kind: 'feedback_changed'
  reason: string
}

/** APP-LEVEL — the held App requests changed (0.46.4): one was filed or
 *  asked again, approved, denied, withdrawn or expired. `pending` is how
 *  many wait on that server (the Settings → App Approvals badge). */
export interface AppApprovalsChangedEvent {
  kind: 'app_approvals_changed'
  pending: number
}

/** APP-LEVEL — one ticket changed (prd-app-tickets-websocket-v1, 0.43.3).
 *  The app gateway's activity socket maps it to the room-scoped
 *  `ticket_changed` guest frame. This client ignores it: the Tickets board
 *  already refetches on `feedback_changed`. Ids and metadata only. */
export interface TicketChangedEvent {
  kind: 'ticket_changed'
  projectId: string
  id: string
  change: string
  status: string
  via: string | null
  hasBrief: boolean
}

/** 0.40.38 remote live-update — chat-history list mutated (session
 *  rename / pin / refresh). Payload-free refetch signal (ProjectsChanged
 *  convention). */
export interface ChatHistoryChangedEvent {
  kind: 'chat_history_changed'
}

/** APP-LEVEL — the token-usage ledger gained rows (0.40.150). Payload-free
 *  refetch signal (ProjectsChanged convention); the Settings → Token usage
 *  live log re-fetches its newest page and prepends new turns. */
export interface TokenUsageChangedEvent {
  kind: 'token_usage_changed'
}

/** APP-LEVEL — subscription limits were written (Usage v2): a probe of the
 *  shared cache or of one login, or a live feed from a running session
 *  (`source`: probe · live_statusline · live_rollout). Refetch signal for
 *  the top-bar chip, Subs / Tokens, and the Usage limits strip. */
export interface SubscriptionUsageChangedEvent {
  kind: 'subscription_usage_changed'
  tool?: string | null
  account_id?: string | null
  source: string
  /** When the reading was measured (single-record daemons). */
  observed_at?: string | null
}

/** APP-LEVEL — the LLM login wallet changed (add, sign-in state, switch,
 *  rename, remove, keep-warm refresh). Refetch signal for Settings → LLMs → Tokens;
 *  `tool` names the tool when the daemon knows it. */
export interface LlmAccountsChangedEvent {
  kind: 'llm_accounts_changed'
  tool?: string | null
}

/** APP-LEVEL — an agent's LLM login ran out of usage (0.46.17) and K2
 *  posted its notice on the agent's Thread (`noticeId`). The login by its
 *  label only; never a token. */
export interface LlmOutOfUsageEvent {
  kind: 'llm_out_of_usage'
  address: string
  workspaceId: string
  tool: string
  login: string
  /** Unix seconds, when known. */
  resetsAt: number | null
  /** The login auto-rotate switched the server default to. */
  switchedTo: string | null
  noticeId: string
}

/** APP-LEVEL — the daemon turned a heartbeat off after repeated failures
 *  (`disabled`) or paused it on the LLM usage limit (`paused`), and posted
 *  its notice on the agent's Thread (`noticeId`; null when that failed). */
export interface HeartbeatTurnedOffEvent {
  kind: 'heartbeat_turned_off'
  workspaceId: string
  address: string
  name: string
  state: 'disabled' | 'paused'
  reason: string
  failures: number
  /** Unix seconds the pause ends (an unknown reset: the next hourly check); null for a disable. */
  pausedUntil: number | null
  noticeId: string | null
}

/** APP-LEVEL — files under a workspace changed (multi-writer Files-drawer
 *  live refresh). Agent shell writes on the daemon machine, other clients'
 *  `/cli/fs/*` mutations, and compress/upload completions all land here so
 *  every thin client (local multi-window + K2 Connect remote) can refresh
 *  its FileTree. `paths` are absolute; consumers refresh parent dirs
 *  present in their tree cache. Payload is a nudge + paths, not a full
 *  tree. Filter against the tree's own `rootPath` (APP-LEVEL so the
 *  always-live empty-`?path=` app socket delivers it). */
export interface FsChangedEvent {
  kind: 'fs_changed'
  workspacePath: string
  paths: string[]
}

/** APP-LEVEL: a save through K2 changed a `.k5board` (prd-board-tab-v1 §5.3).
 *  `hash` is the file's guard; a tab that has it ignores this. */
export interface BoardFileChangedEvent {
  kind: 'board_file_changed'
  workspace: string
  rel: string
  hash: string
  by: string
}

/** APP-LEVEL: a blob doc's structure or comments changed (a PSD/PSB file's
 *  layer index recorded, a comment op, an anchor's new state, a node claim).
 *  Metadata only: refetch through `/cli/docs/tool` (`outline --json`,
 *  `comments --since <seq> --json`) or `/cli/docs/who`. */
export interface DocStructureChangedEvent {
  kind: 'doc_structure_changed'
  projectId: string
  /** The workspace's folder (as `doc_version_changed`): match `workspace` +
   *  `/` + `rel` to a tab's file. Null only for a workspace with no doc
   *  opened since the daemon started. Older daemons don't send it. */
  workspace?: string | null
  rel: string
  change: 'index_ready' | 'index_not_indexed' | 'annotation' | 'anchor_state' | 'claim_taken' | 'claim_ended'
  version: number | null
  seq: number | null
  thread: string | null
}

/** APP-LEVEL: tier 0 kept both versions after another program saved over
 *  one (an agent's write, or one under someone's lock): the replaced one is
 *  a conflict copy. Sent once per copy. A tab with `workspace` + `rel` open
 *  shows `text` once (the same line goes to the workspace's Thread). */
export interface DocConflictCopyEvent {
  kind: 'doc_conflict_copy'
  projectId: string
  workspace: string
  rel: string
  current: number
  kept: number
  copy: string | null
  text: string
}

/** APP-LEVEL: an any-file doc (tier 0) has a new version, whoever wrote it
 *  (a `k2 doc write` / `restore`, or another program's save). A tab with
 *  `workspace` + `rel` open re-reads the file's bytes (`useDocVersion`). */
export interface DocVersionChangedEvent {
  kind: 'doc_version_changed'
  projectId: string
  workspace: string
  rel: string
  version: number
  /** Who made the version, for a verb edit or an undo (their pid, as
   *  `docs/who` names them); absent when unknown (an outside save, a write). */
  by?: string
}

/** APP-LEVEL — Changes tab v1 (prd-changes-tab-v1): the git state behind a
 *  workspace's Changes view may have moved (index / HEAD / refs, or a
 *  non-ignored working-tree edit). Debounced 300 ms (1 s max) per workspace
 *  on the daemon. `rev` is opaque: refetch `GET /cli/git/snapshot` when it
 *  differs (`!==`) from the last snapshot's `rev`. Filter on
 *  `workspacePath`. */
export interface GitChangedEvent {
  kind: 'git_changed'
  workspacePath: string
  repoRoot: string
  rev: string
}

/** APP-LEVEL — Changes tab v1.1 (C5): the review notes on `workspacePath`
 *  changed (added, edited, resolved, deleted or sent). Refetch
 *  `GET /cli/git/notes`. */
export interface GitNotesChangedEvent {
  kind: 'git_notes_changed'
  workspacePath: string
}

/** APP-LEVEL — `k2 changes open` (C5): a window whose room shows
 *  `workspacePath` opens (or focuses) its Changes tab. */
export interface OpenChangesEvent {
  kind: 'open_changes'
  workspacePath: string
}

/** APP-LEVEL — `k2 sim boot` (prd-mobile-dev-v1 M-A10; k2-core::sim::api):
 *  a window whose room shows `workspace` (a project id, handle or path)
 *  opens (or focuses) its Mobile tab. Sent after a boot without `noTab`. */
export interface OpenMobileEvent {
  kind: 'open_mobile'
  workspace: string
  /** `s<n>`. */
  sim: string
}

/** APP-LEVEL — a workspace's device changed state (k2-core::sim::api), or a
 *  lane's setup did (`lane`, no workspace; `setup-started`, `setup-done`,
 *  `setup-failed`): a Mobile tab showing it re-reads `GET /cli/sim/status`. */
export interface SimStateEvent {
  kind: 'sim_state'
  workspace?: string
  sim?: string
  lane?: string
  state: string
}

/** APP-LEVEL — who holds a workspace's device changed (person tap, Take
 *  over, Hand back). The stream carries the same `hold` to its viewers;
 *  this one reaches tabs that are not streaming. */
export interface SimHoldEvent {
  kind: 'sim_hold'
  workspace: string
  sim: string
  hold: unknown
}

/** APP-LEVEL — Remote desktop (prd-remote-desktop-tab-v1 §5): the switch,
 *  the machine's state or the viewer count changed. Settings → Remote
 *  Desktop and every Desktop tab on that server re-read
 *  `GET /cli/desktop/status`. */
export interface DesktopStateEvent {
  kind: 'desktop_state'
  desktop: string
  enabled: boolean
  state: string
  viewers: number
}

/** APP-LEVEL — `k2 desktop open`: the client whose identity on that server
 *  is `for` (its login's username, or `owner` for this computer's own app)
 *  opens (or focuses) a Desktop tab. */
export interface OpenDesktopEvent {
  kind: 'open_desktop'
  desktop: string
  display: string | null
  for: string
  /** With `for: "owner"` (the owner token or a K2 shell tab asked): the
   *  Owner logins, so the Owner watching that shell tab from another
   *  device opens it too. */
  owners?: string[]
}

/** PERSON-SCOPED (0.47.2, `k5 doc open --for`) — an agent opened a doc for
 *  this client's person: the file `${workspace}/${rel}` opens as a tab in
 *  the background (never focused, no workspace switch). The daemon sends it
 *  only to that person's sockets. `focus` is always false. */
export interface OpenDocEvent {
  kind: 'open_doc'
  projectId: string
  workspace: string
  rel: string
  by: string
  byName?: string
  focus: false
}

/** APP-LEVEL — this computer's Zen files changed (prd-zen-mode-v1 Z12).
 *  Payload-free: the Zen store re-reads `GET /cli/zen/get` from the LOCAL
 *  daemon. Nothing about the file rides the frame. */
export interface ZenChangedEvent {
  kind: 'zen_changed'
}

/** APP-LEVEL — 0.46.4: the person's order or pins in a Garden's Agents
 *  widget changed on this computer. Payload-free: the Agents widget re-reads
 *  `GET /cli/zen/agents/order` from the LOCAL daemon (never a page reload). */
export interface ZenAgentsOrderChangedEvent {
  kind: 'zen_agents_order_changed'
}

/** APP-LEVEL — Garden v3: a data source's definition or state changed on
 *  this server (contract-sources-v1 §5). Carries only the change counter;
 *  readers re-read `GET /cli/sources/changes?since=<rev>`. */
export interface SourcesChangedEvent {
  kind: 'sources_changed'
  rev: number
}

/** APP-LEVEL — Garden data: a widget keyspace changed on this computer
 *  (contract-garden-data-v1 §6). Carries the space (`data:<widget>`) and its
 *  rev only, never keys or values; readers page `store.changes`. */
export interface GardenDataChangedEvent {
  kind: 'garden_data_changed'
  space: string
  rev: number
}

/** APP-LEVEL — room-scope R9 (0.46.1): a room's access list may have
 *  changed (grants, roles, guests, or the owner's hide-names switch).
 *  `room` is null for "any room". Refetch `room.members`. */
export interface RoomMembersChangedEvent {
  kind: 'room_members_changed'
  room: string | null
}

/** What went live on an `app_deployed` event (0.46.4, update continuity
 *  R16). `rehost` is K2 moving the same Seed to a fresh instance after a
 *  K2 update, not a deploy. Open-ended: a newer daemon may send more. */
export type AppDeployKind =
  | 'deploy'
  | 'start'
  | 'restart'
  | 'rehost'
  | 'rollback'
  | 'auto_rollback'
  | (string & {})

/** APP-LEVEL — room-scope R16 (0.46.1): an App's live deployment changed.
 *  Refetch `app.self`. */
/** inbox-stream-v1 (0.46.7): the phone inbox stream's frames. The daemon
 *  sends them only to a socket that subscribed with `{"t":"inbox",…}`
 *  (K2 Companion); the desktop never subscribes, so it never gets one. */
export interface InboxStreamFrame {
  kind: 'inbox_subscribed' | 'inbox_error' | 'thread_message' | 'thread_moved' | 'thread_address' | 'inbox_reset'
}

/** hub-viewing-v1 (0.46.8): the frames a `{"t":"viewing",…}` message adds
 *  on the hub (K2 Companion). The desktop views on its overlay socket, so
 *  it never gets one. */
export interface HubViewingFrame {
  kind: 'viewing_ok' | 'viewing_error' | 'thread_activity' | 'thread_activity_reset' | 'thread_typing'
}

export interface AppDeployedEvent {
  kind: 'app_deployed'
  appId: string
  serviceId: string
  projectId: string
  seed: string | null
  deployment: string | null
  /** 0.46.4+: what went live. Absent from older daemons. Named so because
   *  `kind` is the event tag. */
  deployKind?: AppDeployKind
}

/** APP-LEVEL — Local Grok Bots (0.45.7): the roster or status changed
 *  (`roster`), or these agents' chats grew (`agents`, ids only). */
export interface GrokbotsChangedEvent {
  kind: 'grokbots_changed'
  rev: number
  roster: boolean
  agents: string[]
}

/** APP-LEVEL — Send feedback to K2 (prd-k2-product-feedback-v1 PF18): one
 *  outbox row changed state. The id and state only, never the text: the
 *  Sent tab refetches `GET /cli/product-feedback/list`. */
export interface ProductFeedbackStatusEvent {
  kind: 'product_feedback_status'
  id: string
  state: 'queued' | 'sending' | 'sent' | 'failed' | 'refused' | 'cancelled'
  error: string | null
}

/** APP-LEVEL — Settings → Cores → Multiplayer (prd-multiplayer-cores-settings-v1
 *  §3): an Owner or Admin turned one core on or off. `cores` is every core's
 *  state after the flip; `by` is the person's display name. Every client
 *  gets it (K2 Connect and the web client too, unlike `sync:settings`). */
export interface DocCoresChangedEvent {
  kind: 'doc_cores_changed'
  cores: Record<string, boolean>
  core: string
  on: boolean
  by: string
}

/** APP-LEVEL — the daemon's hook installer could not update an agent CLI
 *  config (it did not parse, so it was left untouched) or hit a write
 *  error (prd-daemon-activity-and-thread-working-v1 A11). At most once per
 *  daemon boot. Replaces the Tauri-only `hook-injection-failed` event. */
export interface HooksInstallFailedEvent {
  kind: 'hooks_install_failed'
  failures: Array<{ cli: string; error: string; path?: string }>
}

/** prd-daemon-activity-and-thread-working-v1 DA19/§7.2: what one live
 *  session's agent is doing, as the daemon decided it. */
export type ActivityDisplay = 'working' | 'monitoring' | 'waiting' | 'idle' | 'unverifiable'

/** §7.2 — one activity row (one live v2 session). No tool or task names. */
/** A row's `counts` (0.45.2): live subagents, this turn's lead tool calls,
 *  and the shell commands among them. Reset to 0 when a turn starts. */
export interface ActivityRowCounts {
  subagents: number
  tools: number
  commands: number
}

/** OSC 7501 (0.47.6): what the session's own program last reported about
 *  itself on its terminal. Unverified and display only: the daemon sends it
 *  only while nothing verified (hooks, transcripts) speaks for the row and
 *  the row's display is `idle`. */
export interface OscHint {
  state: 'working' | 'waiting' | 'done' | 'error'
  kind?: 'permission' | 'question' | 'auth'
  progress?: number
}

export interface ActivityRow {
  sessionId: string
  agentName: string
  projectId: string | null
  workspacePath: string | null
  harness: string
  display: ActivityDisplay
  lead: {
    state: 'idle' | 'working' | 'waiting'
    outcome: 'none' | 'success' | 'failure' | 'cancelled' | 'boundary'
    since: number
    promptId: string | null
  }
  children: {
    subagents: number
    shells: number
    monitors: number
    crons: number
    unknown: number
    owed: number
    waiting: number
  }
  /** 0.45.2+: live subagents and this turn's lead tool calls / shell
   *  commands (numbers only). Absent from older servers and legacy rows. */
  counts?: ActivityRowCounts
  turnStartedAt: number | null
  evidenceAt: number | null
  evidenceSource: 'hook' | 'transcript' | 'title' | 'process' | 'screen' | null
  /** DA31 vocabulary (`k2-core/src/activity/fixtures/reasons.json`). */
  reason: string
  staleSince: number | null
  confirmed: boolean
  rev: number
  /** 0.47.6+: the unverified OSC 7501 hint, or null. Absent from older
   *  daemons. */
  oscHint?: OscHint | null
}

/** RL1 — one workspace's rollup: the highest display across its sessions
 *  (`waiting > working > monitoring > unverifiable > idle`). */
export interface ActivityWorkspace {
  projectId: string | null
  workspacePath: string | null
  display: ActivityDisplay
  counts: Record<ActivityDisplay, number>
  /** The earliest `turnStartedAt` among the `working` sessions. */
  since: number | null
  /** 0.46.0 (plan-agent-status-unify-v1 D1): live PTYs under the workspace
   *  (agent rows plus plain shells). Absent from older daemons. */
  live?: number
  /** 0.46.0 (D1): rows whose lead is working or that still run subagents,
   *  whatever their display. Absent from older daemons. */
  busy?: number
}

/** APP-LEVEL (RL2, §7.3) — one activity row changed or went away. `seq` is
 *  store-wide and gap-free; a gap, a new `instance_id` on hello, or a
 *  (re)opened socket means "pull `GET /cli/activity/snapshot`" (RL4). */
export interface ActivityChangedEvent {
  kind: 'activity_changed'
  seq: number
  instanceId: string
  row: ActivityRow | null
  removed: string | null
  turnEnded: { outcome: ActivityRow['lead']['outcome']; reason: string; at: number } | null
  workspace: ActivityWorkspace | null
  /** hub-viewing-v1 (0.46.8): a removal with `workspace: null` carries
   *  every workspace's rollup (the snapshot's `workspaces`). Absent on
   *  every other frame and from older daemons. */
  workspaces?: ActivityWorkspace[]
}

/** §7.4 — `GET /cli/activity/snapshot[?workspace=]`. */
export interface ActivitySnapshot {
  instanceId: string
  seq: number
  serverNow: number
  staleAfterSecs: number
  rows: ActivityRow[]
  workspaces: ActivityWorkspace[]
}

export type SessionEventMessage =
  | SessionAddedEvent
  | SessionRemovedEvent
  | SessionRenamedEvent
  | HelloEvent
  | ActiveChangedEvent
  | AgentStatusChangedEvent
  | SessionActivityChangedEvent
  | TunnelStatusChangedEvent
  | TunnelSubdomainsChangedEvent
  | TunnelIdentityChangedEvent
  | PublishServicesChangedEvent
  | WorkspaceResourcesChangedEvent
  | AgentIdentityChangedEvent
  | TabTitleChangedEvent
  | SessionAddressChangedEvent
  | TabOrderChangedEvent
  | HeartbeatStateChangedEvent
  | HeartbeatRosterChangedEvent
  | ProjectsChangedEvent
  | PresenceChangedEvent
  | OpenUrlEvent
  | ProjectGroupsChangedEvent
  | FeedbackChangedEvent
  | AppApprovalsChangedEvent
  | TicketChangedEvent
  | ChatHistoryChangedEvent
  | TokenUsageChangedEvent
  | SubscriptionUsageChangedEvent
  | LlmAccountsChangedEvent
  | LlmOutOfUsageEvent
  | HeartbeatTurnedOffEvent
  | FsChangedEvent
  | BoardFileChangedEvent
  | DocStructureChangedEvent
  | DocConflictCopyEvent
  | DocVersionChangedEvent
  | GitChangedEvent
  | GitNotesChangedEvent
  | OpenChangesEvent
  | OpenMobileEvent
  | DesktopStateEvent
  | OpenDesktopEvent
  | OpenDocEvent
  | SimStateEvent
  | SimHoldEvent
  | ZenChangedEvent
  | ZenAgentsOrderChangedEvent
  | SourcesChangedEvent
  | GardenDataChangedEvent
  | GrokbotsChangedEvent
  | ProductFeedbackStatusEvent
  | DocCoresChangedEvent
  | OrgChartChangedEvent
  | HooksInstallFailedEvent
  | ActivityChangedEvent
  | ReviewQueueChangedEvent
  | ReviewChangedEvent
  | MailChangedEvent
  | JobsChangedEvent
  | DomainsChangedEvent
  | FederationPeersChangedEvent
  | NotifyPrefsChangedEvent
  | PersonPictureChangedEvent
  | ThreadReadEvent
  | ProjectReadEvent
  | HomesChangedEvent
  | HomesDeviceRemovedEvent
  | StashChangedEvent
  | PairCodeChangedEvent
  | FirstRunChangedEvent
  | AccessChangedEvent
  | SuccessorChangedEvent
  | RemoteSessionAccessDeniedEvent
  | SewChangedEvent
  | VoiceRoomsChangedEvent
  | RoomMembersChangedEvent
  | AppDeployedEvent
  | InboxStreamFrame
  | HubViewingFrame

export interface SessionEventHandlers {
  onAdded?: (event: SessionAddedEvent) => void
  onRemoved?: (event: SessionRemovedEvent) => void
  onRenamed?: (event: SessionRenamedEvent) => void
  /** Fires after each successful (re)connect. Initial connect counts.
   *  Use it to trigger a one-shot reconcile so any events the renderer
   *  missed during the drop window get backfilled. */
  onHello?: (event: HelloEvent) => void
  /** Home M4 (MS46): a pinned room's ONE workspace socket also carries the
   *  tab-title / tab-order broadcasts (no second tab-events socket). */
  onTabTitleChanged?: (event: TabTitleChangedEvent) => void
  onTabOrderChanged?: (event: TabOrderChangedEvent) => void
  /** Home M4 (MS14/MS16): a pinned room's workspace socket is also its
   *  server's app-bus CARRIER while no app socket is open for that server:
   *  presence, the Active set, chat-history and file-change frames reach
   *  `onPresenceChanged(scope, …)` etc. One carrier per server dispatches
   *  (the first registered); the others stand by. */
  carryAppBus?: boolean
}

export type UnsubscribeFn = () => void

// ── Backoff config ───────────────────────────────────────────────────────

const INITIAL_BACKOFF_MS = 500
const MAX_BACKOFF_MS = 5_000

// ── Remote-recovery hold (0.40.48) ──────────────────────────────────────
//
// While the ACTIVE remote host is in a non-'connected' recovery state
// (ConnectionGate's health poll owns that verdict — down / booting /
// re-authing / wedged pool), a timed WS reconnect attempt CANNOT succeed;
// it just adds to the retry storm that hammered the tunnel edge in the
// 0.40.48 incident (three reconnect loops × un-jittered backoff). Instead
// of a timer, the factories below park on a store subscription and
// reconnect IMMEDIATELY when recovery lands back on 'connected' (the gate
// flips it after a confirmed-healthy /boot-status + session probe, so the
// daemon is genuinely ready for the WS upgrade). Local host: never blocked
// — `recovery` is meaningless while activeHost === 'local'.

/** Is `scope` the window's active host, and a remote that ConnectionGate
 *  says is recovering? A pinned scope for another server is never held by
 *  the window's recovery (its own recovery state is M2's pool). */
function remoteRecoveryBlocked(scope: ServerScope): boolean {
  if (!scope.isWindowHost()) return false
  const s = useConnectHostStore.getState()
  return s.activeHost !== 'local' && s.recovery.kind !== 'connected'
}

/** The window-level WS-drop debounce (remote-ws-drop) is about the
 *  window's connection; only sockets on the window's host feed it. */
function noteClosed(scope: ServerScope): void {
  if (!scope.isWindowHost()) return
  noteRemoteEventsClosed()
  // 0.46.18: the window's LOCAL server (lib/local-health): one probe loop
  // and, if it stays slow, the light "busy" note. Another server's socket
  // (a pinned scope) never reaches here.
  if (!scope.isRemote) noteLocalTrouble()
}

function noteOpened(scope: ServerScope): void {
  if (!scope.isWindowHost()) return
  noteRemoteEventsOpened()
  if (!scope.isRemote) noteLocalOk()
}

/**
 * Fire `onRecovered` ONCE, as soon as the active host is no longer a
 * recovering remote (push-style — a store subscription, nothing polls or
 * spins). Also re-checks synchronously to cover the race where recovery
 * completed between the caller's `remoteRecoveryBlocked()` check and this
 * subscription (setRecovery dedupes same-kind writes, so a missed flip
 * would otherwise never re-notify). Returns a cancel fn.
 *
 * Exported (0.40.48): the tabs store's layout-save durability re-arm parks
 * on the same signal, so a split/reorder saved during a recovery window
 * flushes the moment the host is back instead of being silently dropped.
 */
export function onceRecovered(scope: ServerScope, onRecovered: () => void): () => void {
  let done = false
  const fire = (): void => {
    if (done) return
    done = true
    unsub()
    onRecovered()
  }
  const check = (s: ReturnType<typeof useConnectHostStore.getState>): void => {
    if (!scope.isWindowHost() || s.activeHost === 'local' || s.recovery.kind === 'connected') fire()
  }
  const unsub = useConnectHostStore.subscribe(check)
  check(useConnectHostStore.getState())
  return () => {
    done = true
    unsub()
  }
}

// ── Dispatch tables (derived from the kind registry) ─────────────────────

/** What `subscribeToWorkspaceSessionEvents` does per kind it owns. */
const WORKSPACE_SOCKET_DISPATCH: DispatchTable<'workspace', SessionEventHandlers> = {
  hello: (h, m) => h.onHello?.(m),
  session_added: (h, m) => h.onAdded?.(m),
  session_removed: (h, m) => h.onRemoved?.(m),
  session_renamed: (h, m) => h.onRenamed?.(m),
  tab_title_changed: (h, m) => h.onTabTitleChanged?.(m),
  tab_order_changed: (h, m) => h.onTabOrderChanged?.(m),
  // Every workspace socket feeds the Thread address bus; the sidecar
  // Thread views listen there (no socket of their own).
  session_address_changed: (_h, m) =>
    publishThreadAddress({
      address: m.address,
      previous: m.previousAddress,
      conversationId: m.conversationId,
      paneGroupId: m.paneGroupId,
      workspacePath: m.workspacePath,
    }),
}

// ── Public API ───────────────────────────────────────────────────────────

/** Subscribe to daemon session lifecycle events for one workspace.
 *
 *  Returns an unsubscribe function. Calling it tears down the WS and
 *  stops the reconnect loop. Safe to call multiple times (idempotent).
 *
 *  The handler callbacks are invoked synchronously inside the WS
 *  `onmessage`/`onopen` handlers — keep them cheap, or marshal off to
 *  a setTimeout if they trigger heavy state churn. */
export function subscribeToWorkspaceSessionEvents(
  scope: ServerScope,
  projectPath: string,
  handlers: SessionEventHandlers,
): UnsubscribeFn {
  let socket: WebSocket | null = null
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null
  // 0.40.48: cancel fn for a pending recovery-hold (see onceRecovered).
  let recoveryWait: (() => void) | null = null
  let backoffMs = INITIAL_BACKOFF_MS
  let stopped = false
  const carrier = handlers.carryAppBus ? registerAppBusCarrier(scope) : null

  const clearReconnect = (): void => {
    if (reconnectTimer !== null) {
      clearTimeout(reconnectTimer)
      reconnectTimer = null
    }
    if (recoveryWait !== null) {
      recoveryWait()
      recoveryWait = null
    }
  }

  const scheduleReconnect = (): void => {
    if (stopped) return
    clearReconnect()
    // 0.40.48: a recovering remote can't accept the upgrade — park on the
    // recovery state instead of burning timed attempts, and reconnect
    // immediately (fresh backoff) the moment the gate says 'connected'.
    if (remoteRecoveryBlocked(scope)) {
      recoveryWait = onceRecovered(scope, () => {
        recoveryWait = null
        if (stopped) return
        backoffMs = INITIAL_BACKOFF_MS
        void openSocket()
      })
      return
    }
    // Jitter (0.40.48): decorrelate the reconnect loops so parallel
    // subscribers don't retry in lockstep after a shared drop.
    const delay = jittered(backoffMs)
    backoffMs = Math.min(backoffMs * 2, MAX_BACKOFF_MS)
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null
      void openSocket()
    }, delay)
  }

  /**
   * Issue #5: idempotent reconnect trigger fired from BOTH `onerror`
   * AND `onclose`. The WHATWG spec sequences `onerror → onclose` for
   * an aborted connection, and the pre-0.39.8 code relied on that —
   * `onerror` was a no-op trusting `onclose` would follow. In
   * practice WebKit under process throttling (App Nap), network-
   * stack pressure, or WebKit-Networking-side hiccups can fire
   * `onerror` WITHOUT a follow-up `onclose`, which left the
   * subscriber permanently dead (no reconnect ever scheduled).
   *
   * Calling `triggerReconnect()` from both is safe because of the
   * `reconnectTimer !== null` early-out: the normal
   * `onerror → onclose` sequence schedules exactly one timer (the
   * second call is a no-op), and the pathological
   * `onerror-without-onclose` case still schedules one. The backoff
   * progression isn't double-advanced.
   */
  const triggerReconnect = (): void => {
    if (stopped) return
    // R1: non-deliberate drop (not stop/unsub) — arm module-level debounce
    // across all three event factories. Deliberate stop returns above.
    noteClosed(scope)
    // Idempotent: a pending timer OR a pending recovery-hold means a
    // reconnect is already on its way (the onerror→onclose double-fire).
    if (reconnectTimer !== null || recoveryWait !== null) return
    scheduleReconnect()
  }

  const openSocket = async (): Promise<void> => {
    if (stopped) return
    let creds: DaemonWsAvailable
    try {
      creds = await getDaemonWs(scope)
    } catch (err) {
      // Daemon not reachable yet — invalidate the cached creds so the
      // retry pulls fresh values off disk, then schedule a backoff
      // attempt.
      invalidateDaemonWs()
      console.warn('[session-events] daemon credentials unavailable, retrying:', err)
      // Hard open failure — same surface as a mid-flight drop for R1.
      noteClosed(scope)
      scheduleReconnect()
      return
    }

    if (stopped) return

    // 0.40.68 / GH#57: tear down any prior socket BEFORE opening a new
    // one. Leaving a half-open CONNECTING/CLOSING WS alongside a new
    // dial caused attach/detach thrash and mid-handshake EOF on the
    // daemon E2E listener (client aborted the abandoned handshake).
    if (socket) {
      const prev = socket
      socket = null
      try {
        prev.onopen = null
        prev.onmessage = null
        prev.onerror = null
        prev.onclose = null
        prev.close(1000, 'reconnect')
      } catch {
        // ignore
      }
    }

    // Pragmatic WS auth: in-memory session token on the query (desktop +
    // web). Hosted-web HTTP uses cookie-only; browsers also send the
    // k2_session cookie on same-origin WS upgrades as a second factor.
    const url = `${daemonWsBase(creds)}/cli/sessions/events?path=${encodeURIComponent(projectPath)}&token=${encodeURIComponent(creds.token)}`
    let ws: WebSocket
    try {
      // MS70: every daemon socket dials through the per-server queue under
      // the window-wide handshake cap.
      ws = await openQueuedWebSocket(scope, url)
    } catch (err) {
      console.warn('[session-events] WS construction failed:', err)
      noteClosed(scope)
      scheduleReconnect()
      return
    }
    if (stopped) {
      try {
        ws.close(1000, 'stopped')
      } catch {
        // ignore
      }
      return
    }
    socket = ws

    ws.onopen = () => {
      // Reset backoff so a long-lived stable connection doesn't pay
      // the previous failure's penalty on its next disconnect.
      backoffMs = INITIAL_BACKOFF_MS
      // R1/D4b: cancel WS-drop debounce; soft-resync grids if recovery
      // stayed connected through the blip.
      noteOpened(scope)
    }

    ws.onmessage = (ev) => {
      const raw = typeof ev.data === 'string' ? ev.data : null
      if (raw === null) return
      let msg: SessionEventMessage
      try {
        msg = JSON.parse(raw) as SessionEventMessage
      } catch (err) {
        console.warn('[session-events] failed to parse frame:', err, raw)
        return
      }
      if (carrier) carrier.frame(msg)
      if (isResyncFrame(msg)) return
      // Home 0.43.2 (Z24/Z25): the kinds this socket handles come from the
      // shared registry. Every other registry kind (app-level frames the
      // daemon fans to every `?path=`, heartbeat frames the tab-events
      // socket owns, ignored kinds) is dropped silently; a kind the
      // registry doesn't know warns once per page.
      dispatchFrom(WORKSPACE_SOCKET_DISPATCH, 'workspace', handlers, msg)
    }

    ws.onerror = () => {
      // 0.39.8 (Issue #5): always trigger reconnect on error. The
      // pre-0.39.8 assumption that `onclose` reliably follows
      // `onerror` doesn't hold under WebKit Networking throttling.
      // `triggerReconnect` is idempotent — if `onclose` does
      // follow, its trigger is a no-op (timer already pending).
      triggerReconnect()
    }

    ws.onclose = (ev) => {
      if (socket === ws) {
        socket = null
      }
      // MS71: the pool tells a kick (4001) from a network drop.
      notePoolSocketClose(scope.hostKey, ev.code)
      if (stopped) return
      // A clean close (code 1000) from the server with no reason is
      // ambiguous — could be daemon shutdown, could be route gone.
      // Keep retrying; the daemon comes back fast enough that the
      // user won't notice, and a routed-away path would 403 on the
      // next attempt and the renderer just keeps trying (cheap).
      console.debug(
        `[session-events] WS closed (code=${ev.code}, reason="${ev.reason ?? ''}") — scheduling reconnect`,
      )
      logRemotePath('events-close', {
        bus: 'session-events',
        code: ev.code,
        wasClean: ev.wasClean,
        reason: ev.reason || undefined,
      })
      triggerReconnect()
    }
  }

  void openSocket()

  return () => {
    stopped = true
    carrier?.release()
    clearReconnect()
    if (socket) {
      try {
        socket.close(1000, 'unsubscribe')
      } catch {
        // ignore
      }
      socket = null
    }
  }
}

// ── App-level Active-state mirror (#672) ──────────────────────────────────
//
// The daemon owns the canonical Active set and pushes `active_changed`
// deltas (the WHOLE set) on the SAME session-events bus. Unlike
// `subscribeToWorkspaceSessionEvents` (one WS per active workspace, cwd-
// filtered), this is ONE app-level WS opened at boot that mirrors the
// daemon's Active set 1:1 into `useActiveStore`:
//
//   - on (re)connect (`Hello`) → GET /cli/projects/active snapshot →
//     `setFromSnapshot` (corrects any drift after a transient drop), and
//   - on each `active_changed` frame → `applyActiveChanged` (full-set
//     replace, last-write-wins).
//
// It subscribes with an EMPTY workspace path so it isn't scoped to a
// single workspace; the daemon broadcasts `active_changed` to every
// subscriber regardless of the cwd filter (the event carries no cwd).
// Per-workspace session_added/removed frames that happen to arrive on
// this socket are ignored — the workspace subscriber owns those.
//
// Capability-gated: against a daemon WITHOUT `canonical-active` the
// snapshot route 404s and no deltas arrive, so this is a no-op mirror and
// the Active bar uses its local-derivation fallback. We still open the WS
// (cheap) so a host that gains the capability mid-session starts mirroring
// on its next reconnect snapshot.

/** Fetch the canonical Active snapshot and write it into useActiveStore.
 *  `useActiveStore` mirrors the WINDOW's server, so only the primary scope
 *  writes it; for any other scope this is a no-op until M3 gives rooms
 *  their own Active store. No-op when the server doesn't advertise
 *  `canonical-active` (route absent). */
export async function refreshActiveSnapshot(scope: ServerScope): Promise<void> {
  if (!scope.isPrimary) return
  if (!scope.serverSupports('canonical-active')) return
  try {
    const snap = await daemonCliGet<{ projectIds: string[]; activeWindowHours: number }>(scope,
      'projects/active',
    )
    useActiveStore.getState().setFromSnapshot({
      projectIds: Array.isArray(snap?.projectIds) ? snap.projectIds : [],
      activeWindowHours:
        typeof snap?.activeWindowHours === 'number' ? snap.activeWindowHours : 24,
    })
  } catch (err) {
    // Route absent (old daemon) or transient failure — leave the mirror
    // alone; the local fallback derivation covers display.
    console.debug('[active-state] snapshot fetch skipped:', err)
  }
}

// ── App-level broadcast registry (#675) ───────────────────────────────────
//
// The Wave B APP-LEVEL events (llm/agent/tunnel) ride the SAME empty-path
// app-level WS that `subscribeToActiveState` already opens at boot. Rather
// than have each consumer open its own WS, consumers register a callback
// here; the app-level WS onmessage dispatches to all registered callbacks.
// The `onAppHello` registry lets consumers re-snapshot their truth on every
// (re)connect — the daemon may have dropped frames during the gap.
//
// All registries are module-level singletons (one app-level WS exists), so
// they survive the host-switch teardown/re-open of the WS itself — that's
// fine: the helpers below just (de)register pure callbacks. On a host
// switch the consumers' own host-aware snapshot fetch (fired from
// `onAppHello`) re-establishes truth against the new host.

type AgentStatusHandler = (e: AgentStatusChangedEvent) => void
type TunnelStatusHandler = (e: TunnelStatusChangedEvent) => void
// URLs & Ports drawer — the nested-subdomain map (whole-map replace, the
// ActiveChanged convention). `UrlsPortsSection.tsx` is the consumer.
type TunnelSubdomainsHandler = (e: TunnelSubdomainsChangedEvent) => void
type TunnelIdentityHandler = (e: TunnelIdentityChangedEvent) => void
type PublishServicesHandler = (e: PublishServicesChangedEvent) => void
type AppDeployedHandler = (e: AppDeployedEvent) => void
type WorkspaceResourcesHandler = (e: WorkspaceResourcesChangedEvent) => void
type AgentIdentityHandler = (e: AgentIdentityChangedEvent) => void
/** RL4/A28: receives the hello frame (its `instance_id` tells a restart). */
type AppHelloHandler = (hello: HelloEvent) => void
/** RL4/A30: a `{"kind":"resync"}` control frame — the server is about to
 *  close this socket for lagging; re-read whatever it feeds. */
type AppResyncHandler = () => void
// #688 — app-level session add/remove. The per-workspace
// `subscribeToWorkspaceSessionEvents` only sees its OWN cwd; the
// Active-bar "live session" dot needs liveness across EVERY workspace
// without a poll. `SessionAdded`/`SessionRemoved` carry the session cwd
// in `workspace_path`, and the daemon's `event_matches_workspace` forwards
// any absolute-cwd event to the empty-`?path=` app-level subscriber (the
// `cwd.starts_with("/")` branch), so they DO arrive here. We dispatch them
// to these registries so `stores/active-agents.ts` can keep
// `liveSessionCwds` fresh push-style (no return to the 2.5s poll).
type SessionAddedHandler = (e: SessionAddedEvent) => void
type SessionRemovedHandler = (e: SessionRemovedEvent) => void

type ProjectsChangedHandler = (e: ProjectsChangedEvent) => void

// Presence S2 — APP-LEVEL `presence_changed` (whole-set roster replace).
// Rides the same app-level WS; `stores/presence.ts` is the consumer.
type PresenceChangedHandler = (e: PresenceChangedEvent) => void
type ActiveChangedHandler = (e: ActiveChangedEvent) => void

// Browser-pane arc (0.40.34) — APP-LEVEL `open_url` (daemon-routed URL
// opens: `k2 open <url>` shim + terminal hyperlink clicks through
// /cli/fs/open-external). Rides the same app-level WS; `stores/tabs.ts`
// is the consumer (`initOpenUrlBrowserTabs`, wired once from App.tsx).
// The handler receives the unwrapped `(url, source)` pair rather than the
// event object — consumers never need the `kind` discriminant.
type OpenUrlHandler = (url: string, source: OpenUrlEvent['source']) => void

// Remote live-update fix — APP-LEVEL `project_groups_changed` /
// `feedback_changed` refetch signals (host-aware twins of the legacy
// loopback-only `project-group:*` / `feedback:*` Tauri events).
// `stores/project-groups.ts` / `stores/feedback.ts` are the consumers.
// The handler receives the unwrapped `reason` string (the onOpenUrl
// idiom) — consumers never need the `kind` discriminant.
type ProjectGroupsChangedHandler = (reason: string, groupId?: string) => void
type FeedbackChangedHandler = (reason: string) => void
type AppApprovalsChangedHandler = (pending: number) => void
type ChatHistoryChangedHandler = () => void
type TokenUsageChangedHandler = () => void
type LlmAccountsChangedHandler = (tool: string | null) => void
/** Usage v2: limits were written (`source`: probe · live_statusline · live_rollout). */
export type SubscriptionUsageChangedHandler = (ev: SubscriptionUsageChangedEvent) => void
type ZenChangedHandler = () => void
type ZenAgentsOrderChangedHandler = () => void
type SourcesChangedHandler = (rev: number) => void
type GardenDataChangedHandler = (space: string, rev: number) => void
type GrokbotsChangedHandler = (e: GrokbotsChangedEvent) => void
type ProductFeedbackStatusHandler = (e: ProductFeedbackStatusEvent) => void
type DocCoresChangedHandler = (e: DocCoresChangedEvent) => void
type OrgChartChangedHandler = (e: OrgChartChangedEvent) => void
type HooksInstallFailedHandler = (e: HooksInstallFailedEvent) => void
type ActivityChangedHandler = (e: ActivityChangedEvent) => void
type FsChangedHandler = (e: FsChangedEvent) => void
type GitChangedHandler = (e: GitChangedEvent) => void
type GitNotesChangedHandler = (e: GitNotesChangedEvent) => void
type OpenChangesHandler = (e: OpenChangesEvent) => void
type OpenMobileHandler = (e: OpenMobileEvent) => void
type DesktopStateHandler = (e: DesktopStateEvent) => void
type OpenDesktopHandler = (e: OpenDesktopEvent) => void
type OpenDocHandler = (e: OpenDocEvent) => void
type SimChangedHandler = (e: SimStateEvent | SimHoldEvent) => void
// Home 0.43.2 (Q7) — Settings → Email's refetch signal (`reason` unwrapped,
// the onFeedbackChanged idiom).
type MailChangedHandler = (reason: string) => void
// prd-heartbeat-when-v1 §4.5 — the Jobs drawer section and Settings page.
type JobsChangedHandler = (e: JobsChangedEvent) => void
// S32 K27 — Settings → Chat Hosting's refetch signal (`reason` unwrapped).
type SewChangedHandler = (reason: string) => void
type VoiceRoomsChangedHandler = (rev: number | null) => void
// DN12e — Settings → Domains' refetch signal.
type DomainsChangedHandler = (e: DomainsChangedEvent) => void
// 0.45.2 — Settings → Connections' refetch signal.
type FederationPeersChangedHandler = (e: FederationPeersChangedEvent) => void
// Thread push §5.5 — Settings → Notifications' refetch signal.
type NotifyPrefsChangedHandler = () => void
// 0.46.8 — people's pictures (`lib/person-pictures.ts`).
type PersonPictureChangedHandler = (e: PersonPictureChangedEvent) => void
type BoardFileChangedHandler = (e: BoardFileChangedEvent) => void
type DocConflictCopyHandler = (e: DocConflictCopyEvent) => void
type DocVersionChangedHandler = (e: DocVersionChangedEvent) => void
type DocStructureChangedHandler = (e: DocStructureChangedEvent) => void
// thread-read-v1 — the unread store's live state (`thread_read` /
// `project_read`, the whole frame).
export type ReadStateChangedHandler = (e: ThreadReadEvent | ProjectReadEvent) => void
// homes-sync-v1 — the Homes sync runner's pull signal and device removal.
type HomesChangedHandler = (cursor: number) => void
type HomesDeviceRemovedHandler = (deviceId: string) => void
// stash-sync-v1 — the stash sync runner's pull signal.
type StashChangedHandler = (cursor: number) => void
// 0.46.6 pair success — Pair a phone's success / expiry and the phones list.
type PairCodeChangedHandler = (e: PairCodeChangedEvent) => void
// Setup checklist — `first_run_changed` (a refetch signal).
type FirstRunChangedHandler = () => void
// The successor signal — `successor_changed` (a refetch signal).
type SuccessorChangedHandler = () => void

type SessionActivityHandler = (e: SessionActivityChangedEvent) => void

// ── Per-server app event buses (Home M1) ──────────────────────────────────
//
// Each server has its own bus: the handler sets below live in an `AppBus`
// object, kept in a registry keyed by the scope's `id`. The primary scope's
// bus (`primary`) is the one every existing subscriber (FileTree,
// ChatHistory, AgentChatPane, the stores) attaches to; like the old
// module-level sets it survives a server switch, because its socket is torn
// down and re-opened against the new host by `subscribeToActiveState`.
//
// A bus for another server (`openAppBus(scopeForHost(b))`) is created on first
// use with NO socket: registering a handler never dials. Its socket opens
// only when something calls `subscribeToActiveState(thatScope)` — M4's room
// does that; M1 never does.

interface AppBusHandlers {
  projectsChanged: Set<ProjectsChangedHandler>
  sessionActivity: Set<SessionActivityHandler>
  agentStatus: Set<AgentStatusHandler>
  tunnelStatus: Set<TunnelStatusHandler>
  tunnelSubdomains: Set<TunnelSubdomainsHandler>
  tunnelIdentity: Set<TunnelIdentityHandler>
  publishServices: Set<PublishServicesHandler>
  appDeployed: Set<AppDeployedHandler>
  workspaceResources: Set<WorkspaceResourcesHandler>
  agentIdentity: Set<AgentIdentityHandler>
  appHello: Set<AppHelloHandler>
  appResync: Set<AppResyncHandler>
  sessionAdded: Set<SessionAddedHandler>
  sessionRemoved: Set<SessionRemovedHandler>
  presenceChanged: Set<PresenceChangedHandler>
  openUrl: Set<OpenUrlHandler>
  projectGroupsChanged: Set<ProjectGroupsChangedHandler>
  feedbackChanged: Set<FeedbackChangedHandler>
  appApprovalsChanged: Set<AppApprovalsChangedHandler>
  chatHistoryChanged: Set<ChatHistoryChangedHandler>
  tokenUsageChanged: Set<TokenUsageChangedHandler>
  llmAccountsChanged: Set<LlmAccountsChangedHandler>
  subscriptionUsageChanged: Set<SubscriptionUsageChangedHandler>
  fsChanged: Set<FsChangedHandler>
  boardFileChanged: Set<BoardFileChangedHandler>
  docConflictCopy: Set<DocConflictCopyHandler>
  docVersionChanged: Set<DocVersionChangedHandler>
  docStructureChanged: Set<DocStructureChangedHandler>
  gitChanged: Set<GitChangedHandler>
  gitNotesChanged: Set<GitNotesChangedHandler>
  openChanges: Set<OpenChangesHandler>
  openMobile: Set<OpenMobileHandler>
  desktopState: Set<DesktopStateHandler>
  openDesktop: Set<OpenDesktopHandler>
  openDoc: Set<OpenDocHandler>
  simChanged: Set<SimChangedHandler>
  mailChanged: Set<MailChangedHandler>
  jobsChanged: Set<JobsChangedHandler>
  sewChanged: Set<SewChangedHandler>
  voiceRoomsChanged: Set<VoiceRoomsChangedHandler>
  domainsChanged: Set<DomainsChangedHandler>
  federationPeersChanged: Set<FederationPeersChangedHandler>
  notifyPrefsChanged: Set<NotifyPrefsChangedHandler>
  personPictureChanged: Set<PersonPictureChangedHandler>
  readStateChanged: Set<ReadStateChangedHandler>
  homesChanged: Set<HomesChangedHandler>
  homesDeviceRemoved: Set<HomesDeviceRemovedHandler>
  stashChanged: Set<StashChangedHandler>
  pairCodeChanged: Set<PairCodeChangedHandler>
  firstRunChanged: Set<FirstRunChangedHandler>
  successorChanged: Set<SuccessorChangedHandler>
  activeChanged: Set<ActiveChangedHandler>
  zenChanged: Set<ZenChangedHandler>
  zenAgentsOrderChanged: Set<ZenAgentsOrderChangedHandler>
  sourcesChanged: Set<SourcesChangedHandler>
  gardenDataChanged: Set<GardenDataChangedHandler>
  grokbotsChanged: Set<GrokbotsChangedHandler>
  productFeedbackStatus: Set<ProductFeedbackStatusHandler>
  docCoresChanged: Set<DocCoresChangedHandler>
  orgChartChanged: Set<OrgChartChangedHandler>
  hooksInstallFailed: Set<HooksInstallFailedHandler>
  activityChanged: Set<ActivityChangedHandler>
}

interface BusState {
  readonly scopeId: string
  openSockets: number
  readonly handlers: AppBusHandlers
}

function createBusState(scopeId: string): BusState {
  return {
    scopeId,
    openSockets: 0,
    handlers: {
      projectsChanged: new Set(),
      sessionActivity: new Set(),
      agentStatus: new Set(),
      tunnelStatus: new Set(),
      tunnelSubdomains: new Set(),
      tunnelIdentity: new Set(),
      publishServices: new Set(),
      appDeployed: new Set(),
      workspaceResources: new Set(),
      agentIdentity: new Set(),
      appHello: new Set(),
      appResync: new Set(),
      sessionAdded: new Set(),
      sessionRemoved: new Set(),
      presenceChanged: new Set(),
      openUrl: new Set(),
      projectGroupsChanged: new Set(),
      feedbackChanged: new Set(),
      appApprovalsChanged: new Set(),
      chatHistoryChanged: new Set(),
      tokenUsageChanged: new Set(),
      llmAccountsChanged: new Set(),
      subscriptionUsageChanged: new Set(),
      fsChanged: new Set(),
      boardFileChanged: new Set(),
      docConflictCopy: new Set(),
      docVersionChanged: new Set(),
      docStructureChanged: new Set(),
      gitChanged: new Set(),
      gitNotesChanged: new Set(),
      openChanges: new Set(),
      openMobile: new Set(),
      desktopState: new Set(),
      openDesktop: new Set(),
      openDoc: new Set(),
      simChanged: new Set(),
      mailChanged: new Set(),
      jobsChanged: new Set(),
      sewChanged: new Set(),
      voiceRoomsChanged: new Set(),
      domainsChanged: new Set(),
      federationPeersChanged: new Set(),
      notifyPrefsChanged: new Set(),
      personPictureChanged: new Set(),
      readStateChanged: new Set(),
      homesChanged: new Set(),
      homesDeviceRemoved: new Set(),
      stashChanged: new Set(),
      pairCodeChanged: new Set(),
      firstRunChanged: new Set(),
      successorChanged: new Set(),
      activeChanged: new Set(),
      zenChanged: new Set(),
      zenAgentsOrderChanged: new Set(),
      sourcesChanged: new Set(),
      gardenDataChanged: new Set(),
      grokbotsChanged: new Set(),
      productFeedbackStatus: new Set(),
      docCoresChanged: new Set(),
      orgChartChanged: new Set(),
      hooksInstallFailed: new Set(),
      activityChanged: new Set(),
    },
  }
}

const _buses = new Map<string, BusState>()

function busFor(scope: ServerScope): BusState {
  let bus = _buses.get(scope.id)
  if (!bus) {
    bus = createBusState(scope.id)
    _buses.set(scope.id, bus)
  }
  return bus
}

function addHandler<T>(set: Set<T>, fn: T): UnsubscribeFn {
  set.add(fn)
  return () => void set.delete(fn)
}

/** Subscribe to APP-LEVEL `projects_changed` (0.39.45, GH #18/#26).
 *  Returns an unsubscribe fn. */
export function onProjectsChanged(scope: ServerScope, fn: ProjectsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.projectsChanged, fn)
}

/** Subscribe to APP-LEVEL `session_activity_changed` (0.40.39 daemon-side
 *  activity). Returns an unsubscribe fn. */
export function onSessionActivityChanged(
  scope: ServerScope,
  fn: SessionActivityHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.sessionActivity, fn)
}

/** Subscribe to APP-LEVEL `agent_status_changed`. Returns an unsubscribe fn. */
export function onAgentStatusChanged(scope: ServerScope, fn: AgentStatusHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.agentStatus, fn)
}

/** Subscribe to APP-LEVEL `tunnel_status_changed`. Returns an unsubscribe fn. */
export function onTunnelStatusChanged(scope: ServerScope, fn: TunnelStatusHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.tunnelStatus, fn)
}

/** Subscribe to APP-LEVEL `tunnel_subdomains_changed` (URLs & Ports
 *  drawer — the tunnel's nested-subdomain routing map). The event carries
 *  the whole map; replace, don't patch. Returns an unsubscribe fn. */
export function onTunnelSubdomainsChanged(
  scope: ServerScope,
  fn: TunnelSubdomainsHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.tunnelSubdomains, fn)
}

/** Subscribe to APP-LEVEL `tunnel_identity_changed` (0.45.2 — the tunnel
 *  moved to another subdomain, or was released). Returns an unsubscribe fn. */
export function onTunnelIdentityChanged(
  scope: ServerScope,
  fn: TunnelIdentityHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.tunnelIdentity, fn)
}

/** Subscribe to APP-LEVEL `publish_services_changed` (Published drawer —
 *  daemon-owned hosted services for a workspace). Carries `projectId`;
 *  consumers refetch `GET /cli/publish/list` when it matches. Returns an
 *  unsubscribe fn. */
export function onPublishServicesChanged(
  scope: ServerScope,
  fn: PublishServicesHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.publishServices, fn)
}

/** Subscribe to APP-LEVEL `app_deployed` (an App's live deployment changed:
 *  a deploy, start, restart, re-host or rollback; carries `projectId`, the
 *  App's workspace). The Workspace drawer's Apps section re-reads on it.
 *  Returns an unsubscribe fn. */
export function onAppDeployed(scope: ServerScope, fn: AppDeployedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.appDeployed, fn)
}

/** Subscribe to APP-LEVEL `workspace_resources_changed` (Files drawer +
 *  Projects Resources). Carries `workspaceId` (`projects.id`); consumers
 *  refetch this list when it matches. Returns an unsubscribe fn. */
export function onWorkspaceResourcesChanged(
  scope: ServerScope,
  fn: WorkspaceResourcesHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.workspaceResources, fn)
}

/** Subscribe to APP-LEVEL `agent_identity_changed` (an agent renamed,
 *  re-handled, recolored or re-pictured on that server, by anyone). Carries
 *  the current values; patch, don't refetch the world. Returns an
 *  unsubscribe fn. */
export function onAgentIdentityChanged(scope: ServerScope, fn: AgentIdentityHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.agentIdentity, fn)
}

/** Fires on every app-level WS (re)connect — use it to re-snapshot truth
 *  that may have drifted while the socket was down. Returns an unsub fn. */
export function onAppHello(scope: ServerScope, fn: AppHelloHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.appHello, fn)
}

/** prd-daemon-activity-and-thread-working-v1 RL4/A30 — fires on an app
 *  socket's `{"kind":"resync"}` control frame (sent before a lag close), so
 *  consumers re-pull their snapshot. Returns an unsub fn. */
export function onAppResync(scope: ServerScope, fn: AppResyncHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.appResync, fn)
}

/** A `{"kind":"resync"}` control frame (RL4/A30). Not a bus event: no
 *  registry entry, handled before the dispatch table like `hello`. */
function isResyncFrame(msg: { kind: string }): boolean {
  return msg.kind === 'resync'
}

/** #688 — subscribe to APP-LEVEL `session_added` (EVERY workspace, not just
 *  the active one). The Active-bar live-session dot uses this to add the new
 *  session's cwd to `liveSessionCwds` the instant a PTY is registered (e.g.
 *  a pinned chat opened after startup), without the retired 2.5s poll.
 *  Returns an unsubscribe fn. */
export function onSessionAddedApp(scope: ServerScope, fn: SessionAddedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.sessionAdded, fn)
}

/** #688 — subscribe to APP-LEVEL `session_removed` (EVERY workspace).
 *  Returns an unsubscribe fn. */
export function onSessionRemovedApp(scope: ServerScope, fn: SessionRemovedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.sessionRemoved, fn)
}

/** Presence S2 — subscribe to APP-LEVEL `presence_changed` (the whole-set
 *  roster broadcast). Returns an unsubscribe fn. */
export function onPresenceChanged(scope: ServerScope, fn: PresenceChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.presenceChanged, fn)
}

/** Browser-pane arc (0.40.34) — subscribe to APP-LEVEL `open_url` (the
 *  daemon asks the renderer to surface a URL in K2's embedded browser
 *  tab). The callback receives `(url, source)`. Returns an unsubscribe
 *  fn. The primary bus survives the app-level WS teardown/reopen on a host
 *  switch, so one registration covers the app lifetime. */
export function onOpenUrl(scope: ServerScope, fn: OpenUrlHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.openUrl, fn)
}

/** Remote live-update fix — subscribe to APP-LEVEL `project_groups_changed`
 *  (the project-group set changed: structure / members / PoC / layout /
 *  chat message). The callback receives the unwrapped `reason` (the legacy
 *  hook name minus its `project-group:` prefix) and, from 0.46.1 daemons,
 *  the `groupId` it is about. Returns an unsubscribe
 *  fn. The primary bus survives the app-level WS teardown/reopen on a host
 *  switch, so one registration covers the app lifetime. */
export function onProjectGroupsChanged(
  scope: ServerScope,
  fn: ProjectGroupsChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.projectGroupsChanged, fn)
}

/** Remote live-update fix — subscribe to APP-LEVEL `feedback_changed`
 *  (a feedback item was created / answered / status-changed / commented).
 *  The callback receives the unwrapped `reason` (the legacy hook name
 *  minus its `feedback:` prefix). Returns an unsubscribe fn. The primary
 *  bus survives host-switch WS teardown/reopen. */
export function onFeedbackChanged(scope: ServerScope, fn: FeedbackChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.feedbackChanged, fn)
}

/** 0.46.4 — subscribe to APP-LEVEL `app_approvals_changed` (a held App
 *  request was filed, asked again or decided). The callback gets the
 *  server's pending count. The primary bus survives host-switch WS
 *  teardown/reopen. */
export function onAppApprovalsChanged(scope: ServerScope, fn: AppApprovalsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.appApprovalsChanged, fn)
}

/** 0.40.38 remote live-update — subscribe to APP-LEVEL
 *  `chat_history_changed` (chat session renamed / pinned / refreshed on
 *  the host). Refetch signal; the primary bus survives host-switch WS
 *  teardown/reopen. */
export function onChatHistoryChanged(
  scope: ServerScope,
  fn: ChatHistoryChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.chatHistoryChanged, fn)
}

/** 0.40.150 — subscribe to APP-LEVEL `token_usage_changed` (the ledger
 *  scanner wrote new turns). Payload-free refetch signal; the primary bus
 *  survives host-switch WS teardown/reopen. Returns an unsub fn. */
export function onTokenUsageChanged(
  scope: ServerScope,
  fn: TokenUsageChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.tokenUsageChanged, fn)
}

/** Subscribe to APP-LEVEL `llm_accounts_changed` (the LLM login wallet
 *  changed on that server). Returns an unsub fn. */
export function onLlmAccountsChanged(
  scope: ServerScope,
  fn: LlmAccountsChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.llmAccountsChanged, fn)
}

/** Usage v2 — subscribe to APP-LEVEL `subscription_usage_changed` (limits
 *  were written on that server: a probe, or a live feed from a running
 *  session). Refetch `/cli/usage/limits` or the chip's GET. */
export function onSubscriptionUsageChanged(
  scope: ServerScope,
  fn: SubscriptionUsageChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.subscriptionUsageChanged, fn)
}

/** prd-zen-mode-v1 Z12 — subscribe to APP-LEVEL `zen_changed` (this
 *  computer's `~/.k2/zen/` re-validated to a new resolved page). Payload-free
 *  refetch signal. Zen listens on the LOCAL daemon's bus only
 *  (`lib/zen/zen-api.ts`). */
export function onZenChanged(scope: ServerScope, fn: ZenChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.zenChanged, fn)
}

/** 0.46.4 — subscribe to APP-LEVEL `zen_agents_order_changed` (the person's
 *  order or pins in a Garden's Agents widget, on this computer). Payload-free
 *  refetch signal; Zen listens on the LOCAL daemon's bus only. */
export function onZenAgentsOrderChanged(scope: ServerScope, fn: ZenAgentsOrderChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.zenAgentsOrderChanged, fn)
}

/** Garden v3 — subscribe to APP-LEVEL `sources_changed` on `scope`'s server
 *  (contract-sources-v1 §5). The handler gets the server's change counter. */
export function onSourcesChanged(scope: ServerScope, fn: (rev: number) => void): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.sourcesChanged, fn)
}

/** Garden data — subscribe to APP-LEVEL `garden_data_changed` on `scope`'s
 *  server (contract-garden-data-v1 §6). Gardens only use the local scope. */
export function onGardenDataChanged(scope: ServerScope, fn: GardenDataChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.gardenDataChanged, fn)
}

/** Local Grok Bots — subscribe to APP-LEVEL `grokbots_changed` on `scope`'s
 *  server (0.45.7). Ids only; refetch the list / thread. */
export function onGrokbotsChanged(scope: ServerScope, fn: GrokbotsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.grokbotsChanged, fn)
}

/** Send feedback to K2 — subscribe to APP-LEVEL `product_feedback_status`
 *  on `scope`'s server (one outbox row changed state). */
export function onProductFeedbackStatus(scope: ServerScope, fn: ProductFeedbackStatusHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.productFeedbackStatus, fn)
}

/** Settings → Cores → Multiplayer — subscribe to APP-LEVEL
 *  `doc_cores_changed` on `scope`'s server (a core was turned on or off).
 *  Refetch `GET /cli/docs/cores`. */
export function onDocCoresChanged(scope: ServerScope, fn: DocCoresChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.docCoresChanged, fn)
}

/** Org Chart — subscribe to APP-LEVEL `org_chart_changed` on `scope`'s
 *  server. Refetch `GET /cli/organization/chart` when the revision is newer. */
export function onOrgChartChanged(scope: ServerScope, fn: OrgChartChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.orgChartChanged, fn)
}

/** A11 — subscribe to APP-LEVEL `hooks_install_failed` (the daemon could
 *  not install K2's hooks into an agent CLI config). */
export function onHooksInstallFailed(scope: ServerScope, fn: HooksInstallFailedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.hooksInstallFailed, fn)
}

/** RL2 — subscribe to APP-LEVEL `activity_changed` (the daemon's activity
 *  rows, prd-daemon-activity-and-thread-working-v1). */
export function onActivityChanged(scope: ServerScope, fn: ActivityChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.activityChanged, fn)
}

/** Files-drawer multi-writer live refresh — subscribe to APP-LEVEL
 *  `fs_changed` (paths under a workspace mutated on the host by agents,
 *  other clients, or `/cli/fs/*`). The primary bus survives host-switch
 *  WS teardown/reopen. FileTree filters `paths` / `workspacePath` against
 *  its own `rootPath`. */
export function onFsChanged(scope: ServerScope, fn: FsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.fsChanged, fn)
}

/** A save through K2 changed a board file (filter on `workspace` + `rel`). */
export function onBoardFileChanged(scope: ServerScope, fn: BoardFileChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.boardFileChanged, fn)
}

/** Tier 0 kept both versions of a file (filter on `workspace` + `rel`). */
export function onDocConflictCopy(scope: ServerScope, fn: DocConflictCopyHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.docConflictCopy, fn)
}

/** An any-file doc has a new version (filter on `workspace` + `rel`). */
export function onDocVersionChanged(scope: ServerScope, fn: DocVersionChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.docVersionChanged, fn)
}

/** A blob doc's structure changed: a node claim taken or ended, an index, a comment (filter on `rel` and `change`). */
export function onDocStructureChanged(scope: ServerScope, fn: DocStructureChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.docStructureChanged, fn)
}

/** Changes tab v1 — subscribe to APP-LEVEL `git_changed` on `scope`'s
 *  server. Filter on `workspacePath`; refetch the snapshot when `rev`
 *  differs from the one you hold. */
export function onGitChanged(scope: ServerScope, fn: GitChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.gitChanged, fn)
}

/** Changes tab v1.1 (C5) — subscribe to APP-LEVEL `git_notes_changed` on
 *  `scope`'s server. Filter on `workspacePath`. */
export function onGitNotesChanged(scope: ServerScope, fn: GitNotesChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.gitNotesChanged, fn)
}

/** C5 — subscribe to APP-LEVEL `open_changes` (`k2 changes open`) on
 *  `scope`'s server. The tabs store acts only for a workspace its room
 *  shows. */
export function onOpenChanges(scope: ServerScope, fn: OpenChangesHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.openChanges, fn)
}

/** prd-mobile-dev-v1 M-A10 — subscribe to APP-LEVEL `open_mobile` (`k2 sim
 *  boot`) on `scope`'s server. The tabs store acts only for a workspace its
 *  room shows. */
export function onOpenMobile(scope: ServerScope, fn: OpenMobileHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.openMobile, fn)
}

/** prd-remote-desktop-tab-v1 — subscribe to APP-LEVEL `desktop_state` on
 *  `scope`'s server (Desktop tabs and Settings re-read desktop/status). */
export function onDesktopState(scope: ServerScope, fn: DesktopStateHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.desktopState, fn)
}

/** prd-remote-desktop-tab-v1 — subscribe to APP-LEVEL `open_desktop`
 *  (`k2 desktop open`) on `scope`'s server. The tabs store acts only when
 *  `for` names this client. */
export function onOpenDesktop(scope: ServerScope, fn: OpenDesktopHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.openDesktop, fn)
}

/** 0.47.2 `k5 doc open --for` — subscribe to the PERSON-SCOPED `open_doc`
 *  on `scope`'s server (an agent opened a doc for this client's person). */
export function onOpenDoc(scope: ServerScope, fn: OpenDocHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.openDoc, fn)
}

/** prd-mobile-dev-v1 — subscribe to APP-LEVEL `sim_state` and `sim_hold` on
 *  `scope`'s server (the Mobile tab re-reads its device's status). */
export function onSimChanged(scope: ServerScope, fn: SimChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.simChanged, fn)
}

/** Home 0.43.2 (Q7) — subscribe to APP-LEVEL `mail_changed` (mail server,
 *  domain or approval queue changed on `scope`'s server). Refetch signal;
 *  the handler gets the `reason`. Settings → Email is the consumer, so a
 *  remote Email page refreshes live (before this nothing listened). */
export function onMailChanged(scope: ServerScope, fn: MailChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.mailChanged, fn)
}

/** prd-heartbeat-when-v1 §4.5 — subscribe to APP-LEVEL `jobs_changed` on
 *  `scope`'s server. Refetch signal; the handler gets the workspace it is
 *  about (both empty = every workspace). */
export function onJobsChanged(scope: ServerScope, fn: JobsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.jobsChanged, fn)
}

/** S32 K27 — subscribe to APP-LEVEL `sew_changed` (the Sew server, its
 *  voice, backups or the grant hook changed on `scope`'s server). Refetch
 *  signal; Settings → Chat Hosting is the consumer. */
export function onSewChanged(scope: ServerScope, fn: SewChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.sewChanged, fn)
}

/** Voice rooms: subscribe to APP-LEVEL `voice_rooms_changed` on `scope`'s
 *  server. Refetch signal for GET /cli/voice/rooms; the callback gets the
 *  list's `rev`. */
export function onVoiceRoomsChanged(scope: ServerScope, fn: VoiceRoomsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.voiceRoomsChanged, fn)
}

/** prd-dns-pending-and-cutover-safety-v1 DN12e — subscribe to APP-LEVEL
 *  `domains_changed` on `scope`'s server (custom domains attached, removed,
 *  re-checked, or flipped by the daemon's own pending-zone re-check).
 *  Refetch signal; Settings → Network → Custom Domains is the consumer. */
export function onDomainsChanged(scope: ServerScope, fn: DomainsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.domainsChanged, fn)
}

/** 0.45.2 — subscribe to APP-LEVEL `federation_peers_changed` on `scope`'s
 *  server (a signed address notice moved a peer's address). Refetch signal
 *  for the pinned-peers list. */
export function onFederationPeersChanged(
  scope: ServerScope,
  fn: FederationPeersChangedHandler,
): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.federationPeersChanged, fn)
}

/** prd-thread-push-notifications-v1 §5.5 — subscribe to APP-LEVEL
 *  `notify_prefs_changed` on `scope`'s server. Refetch signal (no payload):
 *  re-read `GET /cli/notify/prefs` (and `/cli/notify/admin` on the admin
 *  page). */
export function onNotifyPrefsChanged(scope: ServerScope, fn: NotifyPrefsChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.notifyPrefsChanged, fn)
}

/** 0.46.8 — subscribe to APP-LEVEL `person_picture_changed` on `scope`'s
 *  server (someone's profile picture there changed). */
export function onPersonPictureChanged(scope: ServerScope, fn: PersonPictureChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.personPictureChanged, fn)
}

/** thread-read-v1 — subscribe to APP-LEVEL `thread_read` / `project_read`
 *  on `scope`'s server: this person's read state for one conversation (the
 *  whole frame, with the person's totals). `stores/unread.ts` is the
 *  consumer. */
export function onReadStateChanged(scope: ServerScope, fn: ReadStateChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.readStateChanged, fn)
}

/** homes-sync-v1 — subscribe to `homes_changed` on `scope`'s server (only
 *  this person's sockets get it). `fn` gets the server's new cursor. */
export function onHomesChanged(scope: ServerScope, fn: HomesChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.homesChanged, fn)
}

/** stash-sync-v1 — subscribe to `stash_changed` on `scope`'s server (only
 *  this person's sockets get it). */
export function onStashChanged(scope: ServerScope, fn: StashChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.stashChanged, fn)
}

/** homes-sync-v1 — subscribe to `homes_device_removed` on `scope`'s server. */
export function onHomesDeviceRemoved(scope: ServerScope, fn: HomesDeviceRemovedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.homesDeviceRemoved, fn)
}

/** 0.46.6 pair success — subscribe to `pair_code_changed` on `scope`'s
 *  server (only the minting person's sockets get it). Pair a phone matches
 *  `codeId` against the code it shows; the phones list adds the phone. */
export function onPairCodeChanged(scope: ServerScope, fn: PairCodeChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.pairCodeChanged, fn)
}

/** Setup checklist — subscribe to `first_run_changed` on `scope`'s server
 *  (only this person's sockets get it). Re-read `first-run/status`. */
export function onFirstRunChanged(scope: ServerScope, fn: FirstRunChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.firstRunChanged, fn)
}

/** The successor signal — subscribe to `successor_changed` on `scope`'s
 *  server. Re-read `GET /cli/successor`. */
export function onSuccessorChanged(scope: ServerScope, fn: SuccessorChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.successorChanged, fn)
}

/** Home M4: the server's whole Active set changed (`active_changed`).
 *  Fed by a pinned room's carrier socket; the window's own Active set
 *  stays on `subscribeToActiveState` → `useActiveStore`. */
export function onActiveChanged(scope: ServerScope, fn: ActiveChangedHandler): UnsubscribeFn {
  return addHandler(busFor(scope).handlers.activeChanged, fn)
}

/** Live handler count on `scope`'s bus (tests and leak checks, MS52 j). */
export function appBusHandlerCount(scope: ServerScope): number {
  let n = 0
  for (const set of Object.values(busFor(scope).handlers) as Array<Set<unknown>>) n += set.size
  return n
}

// ── App-bus carriers (Home M4) ────────────────────────────────────────────
//
// A server with an open pinned room but no app socket of its own (every
// server but the window's) gets its app-level frames from the room's
// workspace socket: the daemon forwards every app-level event to every
// subscriber regardless of `?path=`. Only the HEAD carrier per server
// dispatches, so two rooms on one server never deliver a frame twice; when
// it closes, the next one takes over. A dedicated app socket
// (`subscribeToActiveState`) on that server always wins.

// App-level frames a carrier forwards: `CARRIED_KINDS`, derived from the
// kind registry (`session-event-kinds.ts`, `carried: true`). Not `open_url`
// (a view-only room never opens tabs on B's say-so) and not session
// add/remove (the room's own workspace handlers own those). Home 0.43.2
// (Z22): `agent_status_changed` is carried, so a room sees hook status.

const _carriers = new Map<string, Array<symbol>>()

function registerAppBusCarrier(scope: ServerScope): { frame(msg: SessionEventMessage): void; release(): void } {
  const token = Symbol(scope.id)
  const list = _carriers.get(scope.id) ?? []
  list.push(token)
  _carriers.set(scope.id, list)
  const isHead = (): boolean => _carriers.get(scope.id)?.[0] === token
  return {
    frame(msg) {
      if (!isHead()) return
      const bus = busFor(scope)
      if (bus.openSockets > 0) return
      if (msg.kind === 'hello') {
        for (const fn of bus.handlers.appHello) fn(msg)
        return
      }
      if (isResyncFrame(msg)) {
        for (const fn of bus.handlers.appResync) fn()
        return
      }
      if (!CARRIED_KINDS.has(msg.kind)) return
      dispatchAppEvent(bus, msg)
    },
    release() {
      const cur = _carriers.get(scope.id)
      if (!cur) return
      const next = cur.filter((t) => t !== token)
      if (next.length === 0) _carriers.delete(scope.id)
      else _carriers.set(scope.id, next)
    },
  }
}

/** Test seam: carriers registered for `scope`'s server. */
export function appBusCarrierCountForTests(scope: ServerScope): number {
  return _carriers.get(scope.id)?.length ?? 0
}

/** What the app socket (and a carrier) does per kind the registry marks
 *  `app: true`. A kind that gains `app` without an entry here does not
 *  compile. `hello` is handled before the table by both callers (it
 *  re-snapshots); its entry fans out to `onAppHello`. */
const APP_SOCKET_DISPATCH: DispatchTable<'app', AppBusHandlers> = {
  hello: (h, m) => {
    for (const fn of h.appHello) fn(m)
  },
  active_changed: (h, m) => {
    for (const fn of h.activeChanged) fn(m)
  },
  projects_changed: (h, m) => {
    for (const fn of h.projectsChanged) fn(m)
  },
  session_activity_changed: (h, m) => {
    for (const fn of h.sessionActivity) fn(m)
  },
  agent_status_changed: (h, m) => {
    for (const fn of h.agentStatus) fn(m)
  },
  tunnel_status_changed: (h, m) => {
    for (const fn of h.tunnelStatus) fn(m)
  },
  tunnel_subdomains_changed: (h, m) => {
    for (const fn of h.tunnelSubdomains) fn(m)
  },
  tunnel_identity_changed: (h, m) => {
    for (const fn of h.tunnelIdentity) fn(m)
  },
  publish_services_changed: (h, m) => {
    for (const fn of h.publishServices) fn(m)
  },
  app_deployed: (h, m) => {
    for (const fn of h.appDeployed) fn(m)
  },
  workspace_resources_changed: (h, m) => {
    for (const fn of h.workspaceResources) fn(m)
  },
  agent_identity_changed: (h, m) => {
    for (const fn of h.agentIdentity) fn(m)
  },
  session_added: (h, m) => {
    for (const fn of h.sessionAdded) fn(m)
  },
  session_removed: (h, m) => {
    for (const fn of h.sessionRemoved) fn(m)
  },
  presence_changed: (h, m) => {
    for (const fn of h.presenceChanged) fn(m)
  },
  open_url: (h, m) => {
    for (const fn of h.openUrl) fn(m.url, m.source)
  },
  project_groups_changed: (h, m) => {
    const groupId = typeof m.groupId === 'string' && m.groupId ? m.groupId : undefined
    for (const fn of h.projectGroupsChanged) fn(m.reason, groupId)
  },
  feedback_changed: (h, m) => {
    for (const fn of h.feedbackChanged) fn(m.reason)
  },
  app_approvals_changed: (h, m) => {
    const pending = typeof m.pending === 'number' && m.pending >= 0 ? m.pending : 0
    for (const fn of h.appApprovalsChanged) fn(pending)
  },
  chat_history_changed: (h) => {
    for (const fn of h.chatHistoryChanged) fn()
  },
  token_usage_changed: (h) => {
    for (const fn of h.tokenUsageChanged) fn()
  },
  llm_accounts_changed: (h, m) => {
    for (const fn of h.llmAccountsChanged) fn(m.tool ?? null)
  },
  subscription_usage_changed: (h, m) => {
    for (const fn of h.subscriptionUsageChanged) fn(m)
  },
  fs_changed: (h, m) => {
    for (const fn of h.fsChanged) fn(m)
  },
  board_file_changed: (h, m) => {
    for (const fn of h.boardFileChanged) fn(m)
  },
  doc_conflict_copy: (h, m) => {
    for (const fn of h.docConflictCopy) fn(m)
  },
  doc_version_changed: (h, m) => {
    for (const fn of h.docVersionChanged) fn(m)
  },
  doc_structure_changed: (h, m) => {
    for (const fn of h.docStructureChanged) fn(m)
  },
  git_changed: (h, m) => {
    for (const fn of h.gitChanged) fn(m)
  },
  git_notes_changed: (h, m) => {
    for (const fn of h.gitNotesChanged) fn(m)
  },
  open_changes: (h, m) => {
    for (const fn of h.openChanges) fn(m)
  },
  open_mobile: (h, m) => {
    for (const fn of h.openMobile) fn(m)
  },
  desktop_state: (h, m) => {
    for (const fn of h.desktopState) fn(m)
  },
  open_desktop: (h, m) => {
    for (const fn of h.openDesktop) fn(m)
  },
  open_doc: (h, m) => {
    for (const fn of h.openDoc) fn(m)
  },
  sim_state: (h, m) => {
    for (const fn of h.simChanged) fn(m)
  },
  sim_hold: (h, m) => {
    for (const fn of h.simChanged) fn(m)
  },
  mail_changed: (h, m) => {
    for (const fn of h.mailChanged) fn(m.reason)
  },
  jobs_changed: (h, m) => {
    const e: JobsChangedEvent = {
      kind: 'jobs_changed',
      workspacePath: typeof m.workspacePath === 'string' ? m.workspacePath : '',
      projectId: typeof m.projectId === 'string' ? m.projectId : '',
    }
    for (const fn of h.jobsChanged) fn(e)
  },
  sew_changed: (h, m) => {
    for (const fn of h.sewChanged) fn(m.reason)
  },
  voice_rooms_changed: (h, m) => {
    const rev = typeof m.rev === 'number' && Number.isFinite(m.rev) ? m.rev : null
    for (const fn of h.voiceRoomsChanged) fn(rev)
  },
  domains_changed: (h, m) => {
    for (const fn of h.domainsChanged) fn(m)
  },
  federation_peers_changed: (h, m) => {
    for (const fn of h.federationPeersChanged) fn(m)
  },
  notify_prefs_changed: (h) => {
    for (const fn of h.notifyPrefsChanged) fn()
  },
  person_picture_changed: (h, m) => {
    const e: PersonPictureChangedEvent = {
      kind: 'person_picture_changed',
      person: typeof m.person === 'string' ? m.person : '',
      imageHash: typeof m.imageHash === 'string' ? m.imageHash : null,
    }
    for (const fn of h.personPictureChanged) fn(e)
  },
  thread_read: (h, m) => {
    for (const fn of h.readStateChanged) fn(m)
  },
  project_read: (h, m) => {
    for (const fn of h.readStateChanged) fn(m)
  },
  homes_changed: (h, m) => {
    for (const fn of h.homesChanged) fn(m.cursor)
  },
  homes_device_removed: (h, m) => {
    for (const fn of h.homesDeviceRemoved) fn(m.deviceId)
  },
  stash_changed: (h, m) => {
    for (const fn of h.stashChanged) fn(m.cursor)
  },
  pair_code_changed: (h, m) => {
    for (const fn of h.pairCodeChanged) fn(m)
  },
  first_run_changed: (h) => {
    for (const fn of h.firstRunChanged) fn()
  },
  successor_changed: (h) => {
    for (const fn of h.successorChanged) fn()
  },
  zen_changed: (h) => {
    for (const fn of h.zenChanged) fn()
  },
  zen_agents_order_changed: (h) => {
    for (const fn of h.zenAgentsOrderChanged) fn()
  },
  sources_changed: (h, m) => {
    for (const fn of h.sourcesChanged) fn(m.rev)
  },
  garden_data_changed: (h, m) => {
    for (const fn of h.gardenDataChanged) fn(m.space, m.rev)
  },
  grokbots_changed: (h, m) => {
    for (const fn of h.grokbotsChanged) fn(m)
  },
  product_feedback_status: (h, m) => {
    for (const fn of h.productFeedbackStatus) fn(m)
  },
  doc_cores_changed: (h, m) => {
    for (const fn of h.docCoresChanged) fn(m)
  },
  org_chart_changed: (h, m) => {
    for (const fn of h.orgChartChanged) fn(m)
  },
  hooks_install_failed: (h, m) => {
    for (const fn of h.hooksInstallFailed) fn(m)
  },
  activity_changed: (h, m) => {
    for (const fn of h.activityChanged) fn(m)
  },
}

/** Dispatch one app-level frame on `bus`. `socket` names the caller for
 *  the unknown-kind warning. */
function dispatchAppEvent(bus: BusState, msg: SessionEventMessage, socket = 'app'): void {
  dispatchFrom(APP_SOCKET_DISPATCH, socket, bus.handlers, msg)
}

/** One server's app-level event bus (MS16): the 18 `on*` subscriptions,
 *  bound to that server. Getting it opens nothing; the socket that feeds it
 *  is `subscribeToActiveState(scope)`. */
export interface AppBus {
  /** The owning scope's registry id (`primary` or `host:<hostKey>`). */
  readonly scopeId: string
  /** Live `subscribeToActiveState` sockets feeding this bus. */
  readonly openSockets: number
  /** Registered handler count, for tests and leak checks. */
  handlerCount(): number
  onProjectsChanged(fn: ProjectsChangedHandler): UnsubscribeFn
  onSessionActivityChanged(fn: SessionActivityHandler): UnsubscribeFn
  onAgentStatusChanged(fn: AgentStatusHandler): UnsubscribeFn
  onTunnelStatusChanged(fn: TunnelStatusHandler): UnsubscribeFn
  onTunnelSubdomainsChanged(fn: TunnelSubdomainsHandler): UnsubscribeFn
  onTunnelIdentityChanged(fn: TunnelIdentityHandler): UnsubscribeFn
  onPublishServicesChanged(fn: PublishServicesHandler): UnsubscribeFn
  onWorkspaceResourcesChanged(fn: WorkspaceResourcesHandler): UnsubscribeFn
  onAgentIdentityChanged(fn: AgentIdentityHandler): UnsubscribeFn
  onAppHello(fn: AppHelloHandler): UnsubscribeFn
  onSessionAddedApp(fn: SessionAddedHandler): UnsubscribeFn
  onSessionRemovedApp(fn: SessionRemovedHandler): UnsubscribeFn
  onPresenceChanged(fn: PresenceChangedHandler): UnsubscribeFn
  onOpenUrl(fn: OpenUrlHandler): UnsubscribeFn
  onProjectGroupsChanged(fn: ProjectGroupsChangedHandler): UnsubscribeFn
  onFeedbackChanged(fn: FeedbackChangedHandler): UnsubscribeFn
  onChatHistoryChanged(fn: ChatHistoryChangedHandler): UnsubscribeFn
  onTokenUsageChanged(fn: TokenUsageChangedHandler): UnsubscribeFn
  onLlmAccountsChanged(fn: LlmAccountsChangedHandler): UnsubscribeFn
  onSubscriptionUsageChanged(fn: SubscriptionUsageChangedHandler): UnsubscribeFn
  onFsChanged(fn: FsChangedHandler): UnsubscribeFn
  onGitChanged(fn: GitChangedHandler): UnsubscribeFn
  onGitNotesChanged(fn: GitNotesChangedHandler): UnsubscribeFn
  onOpenChanges(fn: OpenChangesHandler): UnsubscribeFn
  onOpenMobile(fn: OpenMobileHandler): UnsubscribeFn
  onSimChanged(fn: SimChangedHandler): UnsubscribeFn
  onMailChanged(fn: MailChangedHandler): UnsubscribeFn
  onJobsChanged(fn: JobsChangedHandler): UnsubscribeFn
  onSewChanged(fn: SewChangedHandler): UnsubscribeFn
  onVoiceRoomsChanged(fn: VoiceRoomsChangedHandler): UnsubscribeFn
  onDomainsChanged(fn: DomainsChangedHandler): UnsubscribeFn
  onZenChanged(fn: ZenChangedHandler): UnsubscribeFn
  onSourcesChanged(fn: SourcesChangedHandler): UnsubscribeFn
  onGardenDataChanged(fn: GardenDataChangedHandler): UnsubscribeFn
  onHooksInstallFailed(fn: HooksInstallFailedHandler): UnsubscribeFn
  onActivityChanged(fn: ActivityChangedHandler): UnsubscribeFn
}

const _facades = new Map<string, AppBus>()

/** The app-level event bus for `scope`'s server. Creating it opens no
 *  socket. The same object comes back for the same scope id. */
export function openAppBus(scope: ServerScope): AppBus {
  let facade = _facades.get(scope.id)
  if (facade) return facade
  const state = busFor(scope)
  facade = {
    scopeId: state.scopeId,
    get openSockets(): number {
      return state.openSockets
    },
    handlerCount(): number {
      let n = 0
      for (const set of Object.values(state.handlers) as Array<Set<unknown>>) n += set.size
      return n
    },
    onProjectsChanged: (fn) => onProjectsChanged(scope, fn),
    onSessionActivityChanged: (fn) => onSessionActivityChanged(scope, fn),
    onAgentStatusChanged: (fn) => onAgentStatusChanged(scope, fn),
    onTunnelStatusChanged: (fn) => onTunnelStatusChanged(scope, fn),
    onTunnelSubdomainsChanged: (fn) => onTunnelSubdomainsChanged(scope, fn),
    onTunnelIdentityChanged: (fn) => onTunnelIdentityChanged(scope, fn),
    onPublishServicesChanged: (fn) => onPublishServicesChanged(scope, fn),
    onWorkspaceResourcesChanged: (fn) => onWorkspaceResourcesChanged(scope, fn),
    onAgentIdentityChanged: (fn) => onAgentIdentityChanged(scope, fn),
    onAppHello: (fn) => onAppHello(scope, fn),
    onSessionAddedApp: (fn) => onSessionAddedApp(scope, fn),
    onSessionRemovedApp: (fn) => onSessionRemovedApp(scope, fn),
    onPresenceChanged: (fn) => onPresenceChanged(scope, fn),
    onOpenUrl: (fn) => onOpenUrl(scope, fn),
    onProjectGroupsChanged: (fn) => onProjectGroupsChanged(scope, fn),
    onFeedbackChanged: (fn) => onFeedbackChanged(scope, fn),
    onChatHistoryChanged: (fn) => onChatHistoryChanged(scope, fn),
    onTokenUsageChanged: (fn) => onTokenUsageChanged(scope, fn),
    onLlmAccountsChanged: (fn) => onLlmAccountsChanged(scope, fn),
    onSubscriptionUsageChanged: (fn) => onSubscriptionUsageChanged(scope, fn),
    onFsChanged: (fn) => onFsChanged(scope, fn),
    onGitChanged: (fn) => onGitChanged(scope, fn),
    onGitNotesChanged: (fn) => onGitNotesChanged(scope, fn),
    onOpenChanges: (fn) => onOpenChanges(scope, fn),
    onOpenMobile: (fn) => onOpenMobile(scope, fn),
    onSimChanged: (fn) => onSimChanged(scope, fn),
    onMailChanged: (fn) => onMailChanged(scope, fn),
    onJobsChanged: (fn) => onJobsChanged(scope, fn),
    onSewChanged: (fn) => onSewChanged(scope, fn),
    onVoiceRoomsChanged: (fn) => onVoiceRoomsChanged(scope, fn),
    onDomainsChanged: (fn) => onDomainsChanged(scope, fn),
    onZenChanged: (fn) => onZenChanged(scope, fn),
    onSourcesChanged: (fn) => onSourcesChanged(scope, fn),
    onGardenDataChanged: (fn) => onGardenDataChanged(scope, fn),
    onHooksInstallFailed: (fn) => onHooksInstallFailed(scope, fn),
    onActivityChanged: (fn) => onActivityChanged(scope, fn),
  }
  _facades.set(scope.id, facade)
  return facade
}

/**
 * Open the single app-level Active-state subscription. Call once at app
 * boot. Returns an UnsubscribeFn that tears down the WS + reconnect loop.
 * On a host switch, tear this down and call it again (see connect-host
 * wiring) so a remote host's Active set mirrors 1:1.
 *
 * This socket is ALSO the carrier for the Wave B APP-LEVEL broadcasts
 * (agent/tunnel, #675). They're dispatched to the registries above so
 * consumers (`stores/active-agents.ts`, `CompanionSection.tsx`) can drop
 * their polling loops. On (re)connect the
 * `Hello` frame also fans out to `onAppHello` so those consumers re-snapshot.
 */
export function subscribeToActiveState(scope: ServerScope): UnsubscribeFn {
  const bus = busFor(scope)
  bus.openSockets += 1
  let socket: WebSocket | null = null
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null
  // 0.40.48: cancel fn for a pending recovery-hold (see onceRecovered).
  let recoveryWait: (() => void) | null = null
  let backoffMs = INITIAL_BACKOFF_MS
  let stopped = false

  const clearReconnect = (): void => {
    if (reconnectTimer !== null) {
      clearTimeout(reconnectTimer)
      reconnectTimer = null
    }
    if (recoveryWait !== null) {
      recoveryWait()
      recoveryWait = null
    }
  }

  const scheduleReconnect = (): void => {
    if (stopped) return
    clearReconnect()
    // 0.40.48: a recovering remote can't accept the upgrade — park on the
    // recovery state instead of burning timed attempts, and reconnect
    // immediately (fresh backoff) the moment the gate says 'connected'.
    if (remoteRecoveryBlocked(scope)) {
      recoveryWait = onceRecovered(scope, () => {
        recoveryWait = null
        if (stopped) return
        backoffMs = INITIAL_BACKOFF_MS
        void openSocket()
      })
      return
    }
    // Jitter (0.40.48): decorrelate the reconnect loops so parallel
    // subscribers don't retry in lockstep after a shared drop.
    const delay = jittered(backoffMs)
    backoffMs = Math.min(backoffMs * 2, MAX_BACKOFF_MS)
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null
      void openSocket()
    }, delay)
  }

  const triggerReconnect = (): void => {
    if (stopped) return
    // R1: non-deliberate drop — shared debounce across event factories.
    noteClosed(scope)
    // Idempotent: a pending timer OR a pending recovery-hold means a
    // reconnect is already on its way (the onerror→onclose double-fire).
    if (reconnectTimer !== null || recoveryWait !== null) return
    scheduleReconnect()
  }

  const openSocket = async (): Promise<void> => {
    if (stopped) return
    let creds: DaemonWsAvailable
    try {
      creds = await getDaemonWs(scope)
    } catch (err) {
      invalidateDaemonWs()
      console.warn('[active-state] daemon credentials unavailable, retrying:', err)
      noteClosed(scope)
      scheduleReconnect()
      return
    }
    if (stopped) return

    // 0.40.68 / GH#57: close prior socket before redial (see session-events
    // workspace subscriber — same attach/detach thrash class).
    if (socket) {
      const prev = socket
      socket = null
      try {
        prev.onopen = null
        prev.onmessage = null
        prev.onerror = null
        prev.onclose = null
        prev.close(1000, 'reconnect')
      } catch {
        // ignore
      }
    }

    // Empty path → app-level subscriber (not scoped to one workspace).
    const url = `${daemonWsBase(creds)}/cli/sessions/events?path=&token=${encodeURIComponent(creds.token)}`
    let ws: WebSocket
    try {
      // MS70: every daemon socket dials through the per-server queue under
      // the window-wide handshake cap.
      ws = await openQueuedWebSocket(scope, url)
    } catch (err) {
      console.warn('[active-state] WS construction failed:', err)
      noteClosed(scope)
      scheduleReconnect()
      return
    }
    if (stopped) {
      try {
        ws.close(1000, 'stopped')
      } catch {
        // ignore
      }
      return
    }
    socket = ws

    ws.onopen = () => {
      backoffMs = INITIAL_BACKOFF_MS
      noteOpened(scope)
    }

    ws.onmessage = (ev) => {
      const raw = typeof ev.data === 'string' ? ev.data : null
      if (raw === null) return
      let msg: SessionEventMessage
      try {
        msg = JSON.parse(raw) as SessionEventMessage
      } catch (err) {
        console.warn('[active-state] failed to parse frame:', err, raw)
        return
      }
      if (msg.kind === 'hello') {
        // (Re)connected — pull a fresh snapshot to correct any drift
        // (deltas may have been missed during a drop window).
        void refreshActiveSnapshot(scope)
        // Fan out to Wave B app-level consumers so they re-snapshot their
        // own truth (llm/agent/tunnel) after the same drop window.
        for (const h of bus.handlers.appHello) h(msg)
        return
      }
      if (isResyncFrame(msg)) {
        for (const h of bus.handlers.appResync) h()
        return
      }
      if (msg.kind === 'active_changed' && scope.isPrimary) {
        // useActiveStore mirrors the window's server only (see
        // refreshActiveSnapshot). The bus dispatch below still runs.
        useActiveStore.getState().applyActiveChanged({
          activeProjectIds: Array.isArray(msg.activeProjectIds) ? msg.activeProjectIds : [],
          activeWindowHours:
            typeof msg.activeWindowHours === 'number' ? msg.activeWindowHours : 24,
        })
      }
      // Every kind the registry marks `app` (Wave B llm/agent/tunnel, the
      // refetch signals, #688 session add/remove for the live-session dot,
      // mail) dispatches on this server's bus. Workspace-owned kinds
      // (session_renamed, tab_*, heartbeat_*) and ignored ones (review_*)
      // drop silently; a kind the registry doesn't know warns once.
      // Before 0.43.2 this was a hand-kept `if` chain that had already
      // missed `projects_changed` once.
      dispatchAppEvent(bus, msg)
    }

    ws.onerror = () => {
      triggerReconnect()
    }

    ws.onclose = (ev) => {
      if (socket === ws) socket = null
      // MS71: the pool tells a kick (4001) from a network drop.
      notePoolSocketClose(scope.hostKey, ev.code)
      if (stopped) return
      console.debug(
        `[active-state] WS closed (code=${ev.code}, reason="${ev.reason ?? ''}") — scheduling reconnect`,
      )
      logRemotePath('events-close', {
        bus: 'active-state',
        code: ev.code,
        wasClean: ev.wasClean,
        reason: ev.reason || undefined,
      })
      triggerReconnect()
    }
  }

  void openSocket()

  return () => {
    if (!stopped) bus.openSockets -= 1
    stopped = true
    clearReconnect()
    if (socket) {
      try {
        socket.close(1000, 'unsubscribe')
      } catch {
        // ignore
      }
      socket = null
    }
  }
}

// ── Workspace-scoped tab / heartbeat subscription (#676/#677) ──────────────
//
// The Wave B WORKSPACE-SCOPED tab-title / tab-order / heartbeat events
// (`tab_title_changed`, `tab_order_changed`, `heartbeat_state_changed`,
// `heartbeat_roster_changed`) are
// forwarded only to subscribers whose `?path=` matches the carried
// `workspacePath` (cwd-prefix rule). An empty `workspacePath` matches
// no workspace subscriber — `event_matches_workspace` does not
// special-case an empty cwd, so emitters pass the project path.
// This helper opens that per-workspace socket and invokes
// the caller's handlers; consumers (`stores/tabs.ts`,
// `stores/heartbeat-sessions.ts`) re-snapshot their truth on each
// (re)connect (`onHello`) to backfill anything missed during a drop.
// Tearing down + re-subscribing on a workspace switch is the caller's
// responsibility (the path is baked into the URL).

export interface WorkspaceTabHandlers {
  /** A tab's daemon-canonical title changed (rename in another client). */
  onTabTitleChanged?: (event: TabTitleChangedEvent) => void
  /** The workspace layout/tab-order persistence advanced (carries the
   *  monotonic revision for last-write-wins conflict resolution). */
  onTabOrderChanged?: (event: TabOrderChangedEvent) => void
  /** A heartbeat session's live (PTY-attached) state flipped. */
  onHeartbeatStateChanged?: (event: HeartbeatStateChangedEvent) => void
  /** The project's heartbeat roster mutated (CRUD from any source) —
   *  re-fetch the list; the event carries no row data by design. */
  onHeartbeatRosterChanged?: (event: HeartbeatRosterChangedEvent) => void
  /** Fires after each successful (re)connect — re-snapshot here. */
  onHello?: (event: HelloEvent) => void
}

/** What `subscribeToWorkspaceTabEvents` does per kind it owns (registry
 *  `tabs: true`). */
const TAB_SOCKET_DISPATCH: DispatchTable<'tabs', WorkspaceTabHandlers> = {
  hello: (h, m) => h.onHello?.(m),
  tab_title_changed: (h, m) => h.onTabTitleChanged?.(m),
  tab_order_changed: (h, m) => h.onTabOrderChanged?.(m),
  heartbeat_state_changed: (h, m) => h.onHeartbeatStateChanged?.(m),
  heartbeat_roster_changed: (h, m) => h.onHeartbeatRosterChanged?.(m),
}

/** Subscribe to WORKSPACE-SCOPED tab/heartbeat events for one workspace
 *  path. Returns an unsubscribe fn that tears down the WS + reconnect loop. */
export function subscribeToWorkspaceTabEvents(
  scope: ServerScope,
  workspacePath: string,
  handlers: WorkspaceTabHandlers,
): UnsubscribeFn {
  let socket: WebSocket | null = null
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null
  // 0.40.48: cancel fn for a pending recovery-hold (see onceRecovered).
  let recoveryWait: (() => void) | null = null
  let backoffMs = INITIAL_BACKOFF_MS
  let stopped = false

  const clearReconnect = (): void => {
    if (reconnectTimer !== null) {
      clearTimeout(reconnectTimer)
      reconnectTimer = null
    }
    if (recoveryWait !== null) {
      recoveryWait()
      recoveryWait = null
    }
  }

  const scheduleReconnect = (): void => {
    if (stopped) return
    clearReconnect()
    // 0.40.48: a recovering remote can't accept the upgrade — park on the
    // recovery state instead of burning timed attempts, and reconnect
    // immediately (fresh backoff) the moment the gate says 'connected'.
    if (remoteRecoveryBlocked(scope)) {
      recoveryWait = onceRecovered(scope, () => {
        recoveryWait = null
        if (stopped) return
        backoffMs = INITIAL_BACKOFF_MS
        void openSocket()
      })
      return
    }
    // Jitter (0.40.48): decorrelate the reconnect loops so parallel
    // subscribers don't retry in lockstep after a shared drop.
    const delay = jittered(backoffMs)
    backoffMs = Math.min(backoffMs * 2, MAX_BACKOFF_MS)
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null
      void openSocket()
    }, delay)
  }

  const triggerReconnect = (): void => {
    if (stopped) return
    // R1: non-deliberate drop — shared debounce across event factories.
    noteClosed(scope)
    // Idempotent: a pending timer OR a pending recovery-hold means a
    // reconnect is already on its way (the onerror→onclose double-fire).
    if (reconnectTimer !== null || recoveryWait !== null) return
    scheduleReconnect()
  }

  const openSocket = async (): Promise<void> => {
    if (stopped) return
    let creds: DaemonWsAvailable
    try {
      creds = await getDaemonWs(scope)
    } catch (err) {
      invalidateDaemonWs()
      console.warn('[tab-events] daemon credentials unavailable, retrying:', err)
      noteClosed(scope)
      scheduleReconnect()
      return
    }
    if (stopped) return

    // 0.40.68 / GH#57: close prior socket before redial (see session-events
    // workspace subscriber — same attach/detach thrash class).
    if (socket) {
      const prev = socket
      socket = null
      try {
        prev.onopen = null
        prev.onmessage = null
        prev.onerror = null
        prev.onclose = null
        prev.close(1000, 'reconnect')
      } catch {
        // ignore
      }
    }

    const url = `${daemonWsBase(creds)}/cli/sessions/events?path=${encodeURIComponent(workspacePath)}&token=${encodeURIComponent(creds.token)}`
    let ws: WebSocket
    try {
      // MS70: every daemon socket dials through the per-server queue under
      // the window-wide handshake cap.
      ws = await openQueuedWebSocket(scope, url)
    } catch (err) {
      console.warn('[tab-events] WS construction failed:', err)
      noteClosed(scope)
      scheduleReconnect()
      return
    }
    if (stopped) {
      try {
        ws.close(1000, 'stopped')
      } catch {
        // ignore
      }
      return
    }
    socket = ws

    ws.onopen = () => {
      backoffMs = INITIAL_BACKOFF_MS
      noteOpened(scope)
    }

    ws.onmessage = (ev) => {
      const raw = typeof ev.data === 'string' ? ev.data : null
      if (raw === null) return
      let msg: SessionEventMessage
      try {
        msg = JSON.parse(raw) as SessionEventMessage
      } catch (err) {
        console.warn('[tab-events] failed to parse frame:', err, raw)
        return
      }
      // session_added/removed/renamed, app-level and review frames arrive
      // here too; their own subscribers own them, so they drop silently.
      // A kind the registry doesn't know warns once (Z39).
      dispatchFrom(TAB_SOCKET_DISPATCH, 'tab-events', handlers, msg)
    }

    ws.onerror = () => {
      triggerReconnect()
    }

    ws.onclose = (ev) => {
      if (socket === ws) socket = null
      // MS71: the pool tells a kick (4001) from a network drop.
      notePoolSocketClose(scope.hostKey, ev.code)
      if (stopped) return
      console.debug(
        `[tab-events] WS closed (code=${ev.code}, reason="${ev.reason ?? ''}") — scheduling reconnect`,
      )
      logRemotePath('events-close', {
        bus: 'tab-events',
        code: ev.code,
        wasClean: ev.wasClean,
        reason: ev.reason || undefined,
      })
      triggerReconnect()
    }
  }

  void openSocket()

  return () => {
    stopped = true
    clearReconnect()
    if (socket) {
      try {
        socket.close(1000, 'unsubscribe')
      } catch {
        // ignore
      }
      socket = null
    }
  }
}
