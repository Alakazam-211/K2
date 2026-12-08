// Home 0.43.2 (prd-home-seamless-0432 Z21, Z24, Z25, Z39) — one list of
// `/cli/sessions/events` kinds, and who consumes each one on this client.
//
// The daemon and this client used to keep four hand-written kind lists
// (the per-workspace socket's swallow switch, the app socket's `if` chain,
// `dispatchAppEvent`, and the room carrier's `CARRIED_KINDS`). They drifted:
// `agent_status_changed` shipped in 0.39.39 and the per-workspace socket
// warned "unknown event kind" on every hook for a year.
//
// Now there is one registry, `src/shared/session-event-kinds.json`
// (`kind` → `app` | `workspace` | `handshake`), checked on both sides:
//   - Rust: `session_events_ws::tests::session_event_kinds_match_shared_registry`
//     reads the `SessionEvent` enum's variants from source and fails when
//     one is missing from the JSON, or when a class disagrees with routing.
//   - TS: `SESSION_EVENT_ROUTES` below is typed against the
//     `SessionEventMessage` union (a missing or extra kind does not compile),
//     and `session-event-kinds.test.ts` checks its keys and classes equal the
//     JSON's. A kind the daemon adds therefore fails a test until this table
//     says who handles it, or says on purpose that nobody does.
// The four lists are derived from this table.
//
// At runtime a kind that is in the registry but not owned by a socket is
// dropped silently there. A kind that is NOT in the registry (a newer
// daemon) warns once per kind per page and is counted for tests
// (`unknownEventKindCounts`).

import registry from '@shared/session-event-kinds.json'
import type { SessionEventMessage } from '@/stores/session-events'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'

export type SessionEventClass = 'app' | 'workspace' | 'handshake' | 'inbox' | 'viewing'

/** Who consumes one kind on this client. */
export interface SessionEventRoute {
  /** The daemon's routing class; equals the registry's. */
  readonly class: SessionEventClass
  /** Handled by `subscribeToWorkspaceSessionEvents` (tabs store, pinned
   *  Chat, pinned rooms). */
  readonly workspace?: true
  /** Handled by `subscribeToWorkspaceTabEvents`. */
  readonly tabs?: true
  /** Dispatched on the server's app bus by its app socket
   *  (`subscribeToActiveState`). */
  readonly app?: true
  /** Also dispatched by a pinned room's carrier socket, for a server with
   *  no app socket of its own (Home M4, MS14/MS16). */
  readonly carried?: true
  /** No consumer, on purpose: why. */
  readonly ignored?: string
}

const INBOX_ONLY = `The phone inbox stream (${PRODUCT_NAME} Companion); the desktop never subscribes.`
const VIEWING_ONLY = `Viewing on the hub (${PRODUCT_NAME} Companion); the desktop views on its overlay socket.`

/** Every wire kind, and who handles it. Typed against the client union:
 *  a kind missing here, or one the union doesn't have, does not compile. */
export const SESSION_EVENT_ROUTES = {
  hello: { class: 'handshake', workspace: true, tabs: true, app: true },
  session_added: { class: 'workspace', workspace: true, app: true },
  session_removed: { class: 'workspace', workspace: true, app: true },
  session_renamed: { class: 'workspace', workspace: true },
  active_changed: { class: 'app', app: true, carried: true },
  // Home 0.43.2 (Z22): a pinned room applies hook status through its own
  // server's carrier. Both are deprecated compat since
  // prd-daemon-activity-and-thread-working-v1 S4 (RL5): the daemon derives
  // them from its activity rows, and `activity_changed` replaces them.
  agent_status_changed: { class: 'app', app: true, carried: true },
  session_activity_changed: { class: 'app', app: true, carried: true },
  review_queue_changed: {
    class: 'workspace',
    ignored: `The Review Queue modal was deleted in 0.40.31; \`${CLI_NAME} review\` still emits it for the CLI.`,
  },
  review_changed: {
    class: 'workspace',
    ignored: `ReviewPanel was deleted in 0.40.31; \`${CLI_NAME} review\` still emits it for the CLI.`,
  },
  tunnel_status_changed: { class: 'app', app: true },
  tunnel_subdomains_changed: { class: 'app', app: true },
  tunnel_identity_changed: { class: 'app', app: true },
  publish_services_changed: { class: 'app', app: true, carried: true },
  workspace_resources_changed: { class: 'app', app: true, carried: true },
  // Agent rename live update: carried, so a Home room on another server
  // repaints its agent's name too.
  agent_identity_changed: { class: 'app', app: true, carried: true },
  tab_title_changed: { class: 'workspace', workspace: true, tabs: true },
  // prd-thread-survives-tab-rename S3: a renamed chat's new Thread address
  // (published on the Thread address bus).
  session_address_changed: { class: 'workspace', workspace: true },
  tab_order_changed: { class: 'workspace', workspace: true, tabs: true },
  heartbeat_state_changed: { class: 'workspace', tabs: true },
  heartbeat_roster_changed: { class: 'workspace', tabs: true },
  // prd-heartbeat-when-v1 §4.5: the drawer's Jobs section and Settings →
  // Logs → Jobs refetch on it (`onJobsChanged`). Not carried in v1.
  jobs_changed: { class: 'app', app: true },
  projects_changed: { class: 'app', app: true, carried: true },
  chat_history_changed: { class: 'app', app: true, carried: true },
  token_usage_changed: { class: 'app', app: true },
  subscription_usage_changed: { class: 'app', app: true },
  // Settings → LLMs → Tokens (logins wallet) refetch signal (onLlmAccountsChanged).
  llm_accounts_changed: { class: 'app', app: true },
  llm_out_of_usage: {
    class: 'app',
    ignored: 'The notice row on the agent’s Thread shows it; Home and the Threads list read this later.',
  },
  heartbeat_turned_off: {
    class: 'app',
    ignored: 'The notice row on the agent’s Thread shows it; heartbeat lists refetch on heartbeat_roster_changed.',
  },
  presence_changed: { class: 'app', app: true, carried: true },
  // Not carried: a room never opens tabs on another server's say-so.
  open_url: { class: 'app', app: true },
  project_groups_changed: { class: 'app', app: true },
  feedback_changed: { class: 'app', app: true },
  // 0.46.11 Send feedback to K2: the Sent tab refetches on it
  // (`onProductFeedbackStatus`). Not carried: it reads the window's server.
  product_feedback_status: { class: 'app', app: true },
  // 0.46.4: Settings → App Approvals and its badge (`onAppApprovalsChanged`).
  app_approvals_changed: { class: 'app', app: true },
  // prd-app-tickets-websocket-v1: the per-ticket twin for the app gateway.
  ticket_changed: {
    class: 'app',
    ignored: 'The app activity socket maps it per room; the desktop board refetches on feedback_changed.',
  },
  // Home 0.43.2 (Q7): Settings → Email refetches on it (`onMailChanged`).
  mail_changed: { class: 'app', app: true },
  // Sew on K2 (S29 K14, S32 K27): Settings → Cores → Chat Hosting refetches
  // GET /cli/sew/status on it (`onSewChanged`).
  sew_changed: { class: 'app', app: true },
  // The Org Chart (prd-org-chart-v1 §6.2): the Org Chart tab reloads
  // GET /cli/organization/chart when `revision` is newer.
  org_chart_changed: { class: 'app', app: true },
  // Voice rooms S3/S5: the rooms view moved; the headset's list refetches
  // GET /cli/voice/rooms (`onVoiceRoomsChanged`). Carried: the list covers
  // every signed-in server, so a Home room's socket delivers its server's.
  // The daemon sends it only while the voice preview is on.
  voice_rooms_changed: { class: 'app', app: true, carried: true },
  // prd-dns-pending-and-cutover-safety-v1 DN12e: Settings → Domains
  // refetches on it (`onDomainsChanged`). Not carried: Settings reads the
  // window's own server.
  domains_changed: { class: 'app', app: true },
  // 0.45.2: a signed address notice moved a pinned federation peer's address.
  // Settings → Connections refetches the peers list on it.
  federation_peers_changed: { class: 'app', app: true },
  remote_session_access_denied: {
    class: 'app',
    ignored: 'Owner audit of a refused remote drive; no client surface shows it yet.',
  },
  fs_changed: { class: 'app', app: true, carried: true },
  // A .k5board was saved through K2: an open Board tab re-reads it (read?ifHash).
  board_file_changed: { class: 'app', app: true },
  // A blob doc's structure index or comments changed (a PSD/PSB file's
  // layers indexed, a comment op, an anchor's state, a node claim). The
  // drawing viewer reads agents' holds again on a claim taken or ended
  // (`onDocStructureChanged`); the layer panel and comment pins will follow.
  // Carried, so a pinned room's drawing tab stays live too.
  doc_structure_changed: { class: 'app', app: true, carried: true },
  // Tier 0 kept both versions of a file (kit v0.14.0): an open tab of it
  // shows the notice once (`DocConflictNotice`).
  doc_conflict_copy: { class: 'app', app: true },
  // An any-file doc has a new version: an open preview of it re-reads the
  // bytes (`useDocVersion`). Carried, so a pinned room's tab stays live too.
  doc_version_changed: { class: 'app', app: true, carried: true },
  // Changes tab v1 (prd-changes-tab-v1): the Changes tab refetches its
  // snapshot on it. Carried, so a pinned room's tab stays live too.
  git_changed: { class: 'app', app: true, carried: true },
  // Changes tab v1.1 (C5): the review notes on a workspace changed; the
  // notes store refetches `git/notes`. Carried like git_changed.
  git_notes_changed: { class: 'app', app: true, carried: true },
  // C5 `k2 changes open`: a window whose room shows the workspace opens its
  // Changes tab. Carried, so a pinned room on Home answers for its server
  // (it only opens a view of that room's own workspace, never a URL).
  open_changes: { class: 'app', app: true, carried: true },
  // prd-mobile-dev-v1 M-A10 `k2 sim boot`: a window whose room shows the
  // workspace opens its Mobile tab. Carried like open_changes.
  open_mobile: { class: 'app', app: true, carried: true },
  // prd-remote-desktop-tab-v1 §5: the switch / state / viewer count changed
  // (Desktop tabs and Settings re-read desktop/status), and `k2 desktop
  // open` (the named client opens a Desktop tab). Carried like open_mobile.
  desktop_state: { class: 'app', app: true, carried: true },
  open_desktop: { class: 'app', app: true, carried: true },
  // 0.47.2 `k5 doc open --for`: an agent opened a doc for this person; the
  // tab opens in the background (person-scoped by the daemon). Carried
  // like open_desktop.
  open_doc: { class: 'app', app: true, carried: true },
  // prd-mobile-dev-v1: a device's state / hold changed; a Mobile tab
  // showing that workspace re-reads sim/status. Carried like open_mobile.
  sim_state: { class: 'app', app: true, carried: true },
  sim_hold: { class: 'app', app: true, carried: true },
  // prd-zen-mode-v1 Z12/Z58: this computer's ~/.k2/zen changed. Only the
  // LOCAL daemon's bus matters (Zen config is local); not carried, a room's
  // socket never stands in for it.
  zen_changed: { class: 'app', app: true },
  // 0.46.4: the person's order/pins in a Garden's Agents widget (this
  // computer's agents-order.json). Local bus only, like zen_changed.
  zen_agents_order_changed: { class: 'app', app: true },
  // Garden v3 data sources (contract-sources-v1 §5): the counter only.
  sources_changed: { class: 'app', app: true },
  // Garden data (contract-garden-data-v1 §6): the space and its rev only.
  // Gardens read only this computer's daemon, so it isn't carried.
  garden_data_changed: { class: 'app', app: true },
  // Local Grok Bots (0.45.7): ids only — the roster/status moved or some
  // agents' chats grew. Refetch `grokbots/list` / `grokbots/thread`.
  grokbots_changed: { class: 'app', app: true },
  // prd-multiplayer-cores-settings-v1 §3: a multiplayer core was turned on
  // or off. Settings → Cores → Multiplayer refetches `docs/cores`. Not
  // carried: the page reads only the window's server.
  doc_cores_changed: { class: 'app', app: true },
  // prd-org-chart-v1 §6.2: the Org Chart changed (any write; `revision`).
  // The Org Chart tab refetches `organization/chart`. Not carried: the tab
  // reads only the window's server.
  // prd-daemon-activity-and-thread-working-v1 A11/A27: the daemon's hook
  // installer could not update an agent CLI config. Carried, so a room's
  // server can say so too.
  hooks_install_failed: { class: 'app', app: true, carried: true },
  // prd-daemon-activity-and-thread-working-v1 RL2/A27: the daemon's activity
  // rows (+ seq). Carried: a room renders its own server's rows.
  activity_changed: { class: 'app', app: true, carried: true },
  // prd-thread-push-notifications-v1 §5.5: someone's push prefs changed on
  // this server (no payload). Settings → Notifications and the Agent tab's
  // phone switch refetch (`onNotifyPrefsChanged`). Not carried: Settings
  // reads the window's own server.
  notify_prefs_changed: { class: 'app', app: true },
  // 0.46.8: someone's profile picture on this server changed. Person chips
  // re-read that server's pictures (`lib/person-pictures.ts`). Carried: a
  // pinned room shows its own server's pictures.
  person_picture_changed: { class: 'app', app: true, carried: true },
  // Room-scope R9/R16 (0.46.1): refetch signals for room.members and
  // app.self. Gardens read them through the bridge per call; no desktop
  // surface subscribes yet.
  room_members_changed: {
    class: 'app',
    ignored: 'Gardens call room.members when they draw; no desktop page lists room members yet.',
  },
  // The Workspace drawer's Apps section re-reads on it (Gardens call
  // app.self when they draw). Carried, as publish_services_changed is.
  app_deployed: { class: 'app', app: true, carried: true },
  // thread-read-v1 (0.46.1): this person's read state for one Thread /
  // project chat, sent only to the same person's sockets. The unread store
  // (`stores/unread.ts`) patches its entry and totals. Not carried: the
  // store reads the window's own server.
  thread_read: { class: 'app', app: true },
  project_read: { class: 'app', app: true },
  // homes-sync-v1 (0.46.1): person-scoped (the daemon sends them only to
  // this person's sockets). The Homes sync runner pulls on `homes_changed`
  // and stops on its own `homes_device_removed` (`onHomesChanged`,
  // `onHomesDeviceRemoved`). Not carried: sync talks to this computer's
  // daemon, and the runner also polls.
  homes_changed: { class: 'app', app: true },
  homes_device_removed: { class: 'app', app: true },
  // stash-sync-v1 (0.46.7): person-scoped like the Homes frames. The stash
  // sync runner pulls on it (`onStashChanged`). Not carried: sync talks to
  // this computer's daemon, and the runner also polls.
  stash_changed: { class: 'app', app: true },
  // 0.46.6 pair success: person-scoped to the code's minter. Pair a phone
  // switches to its success / expired state and the phones list adds the
  // phone (`onPairCodeChanged`). Not carried: Settings and the profile modal
  // talk to their own server.
  pair_code_changed: { class: 'app', app: true },
  // Setup checklist (prd-setup-checklist-v1): person-scoped. The checklist
  // re-reads `first-run/status` (`onFirstRunChanged`). Not carried: the
  // checklist talks to the window's own server.
  first_run_changed: { class: 'app', app: true },
  // A Connect login's own access changed: sent only to that login's
  // sockets. The phone app reads its access again; the desktop reads
  // whoami when a window opens.
  access_changed: {
    class: 'app',
    ignored: 'The phone app re-reads its access on it; the desktop reads whoami on open.',
  },
  // The successor signal (K5 ships as a new app): `GET /cli/successor`
  // changed (`onSuccessorChanged`). Every socket when a manifest changed
  // it; that person's when they hid or showed it. Not carried.
  successor_changed: { class: 'app', app: true },
  // inbox-stream-v1 (0.46.7): the phone inbox stream. Sent only to a
  // socket that subscribed with {"t":"inbox",…}; this client never does.
  inbox_subscribed: { class: 'inbox', ignored: INBOX_ONLY },
  inbox_error: { class: 'inbox', ignored: INBOX_ONLY },
  thread_message: { class: 'inbox', ignored: INBOX_ONLY },
  thread_moved: { class: 'inbox', ignored: INBOX_ONLY },
  thread_address: { class: 'inbox', ignored: INBOX_ONLY },
  inbox_reset: { class: 'inbox', ignored: INBOX_ONLY },
  // hub-viewing-v1 (0.46.8): sent only to a socket that said
  // {"t":"viewing",…}; this client never does.
  viewing_ok: { class: 'viewing', ignored: VIEWING_ONLY },
  viewing_error: { class: 'viewing', ignored: VIEWING_ONLY },
  thread_activity: { class: 'viewing', ignored: VIEWING_ONLY },
  thread_activity_reset: { class: 'viewing', ignored: VIEWING_ONLY },
  // thread-typing-v1 (0.46.15): someone typing in the viewed chat.
  thread_typing: { class: 'viewing', ignored: VIEWING_ONLY },
} as const satisfies { readonly [K in SessionEventMessage['kind']]: SessionEventRoute }

type Routes = typeof SESSION_EVENT_ROUTES
export type SessionEventKind = keyof Routes

type Owner = 'workspace' | 'tabs' | 'app' | 'carried'

/** Kinds whose route sets `owner`. */
export type KindsOwnedBy<O extends Owner> = {
  [K in SessionEventKind]: Routes[K] extends { readonly [P in O]: true } ? K : never
}[SessionEventKind]

/** The registry JSON, as read by both sides. */
export const SESSION_EVENT_REGISTRY: Readonly<Record<string, SessionEventClass>> = registry as Record<
  string,
  SessionEventClass
>

function hasOwn(obj: object, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(obj, key)
}

/** True when `kind` is a registry kind (handled somewhere, or ignored on
 *  purpose). */
export function isKnownSessionEventKind(kind: string): kind is SessionEventKind {
  return hasOwn(SESSION_EVENT_ROUTES, kind)
}

/** A route lookup that never reads the prototype (`constructor` is not a
 *  kind). */
export function routeFor(kind: string): SessionEventRoute | null {
  return isKnownSessionEventKind(kind) ? SESSION_EVENT_ROUTES[kind] : null
}

function kindsOwnedBy(owner: Owner): ReadonlySet<string> {
  const out = new Set<string>()
  for (const [kind, route] of Object.entries(SESSION_EVENT_ROUTES) as Array<[string, SessionEventRoute]>) {
    if (route[owner] === true) out.add(kind)
  }
  return out
}

/** App-level frames a room carrier forwards (derived; was hand-kept). */
export const CARRIED_KINDS: ReadonlySet<string> = kindsOwnedBy('carried')

/** Frames the app socket dispatches on its bus (derived). */
export const APP_SOCKET_KINDS: ReadonlySet<string> = kindsOwnedBy('app')

/** A typed handler table keyed by exactly the kinds `owner` handles. A
 *  route that gains the owner without a handler does not compile. */
export type DispatchTable<O extends Owner, H> = {
  readonly [K in KindsOwnedBy<O>]: (handlers: H, msg: Extract<SessionEventMessage, { kind: K }>) => void
}

/** Run `table`'s handler for `msg`, if it has one. Unknown kinds are
 *  reported through `noteUnknownEventKind`; known kinds this socket doesn't
 *  own are dropped silently. Returns true when a handler ran. */
export function dispatchFrom<H>(
  table: Readonly<Record<string, (handlers: H, msg: never) => void>>,
  socket: string,
  handlers: H,
  msg: { kind?: unknown },
): boolean {
  const kind = typeof msg.kind === 'string' ? msg.kind : ''
  if (hasOwn(table, kind)) {
    table[kind](handlers, msg as never)
    return true
  }
  if (!isKnownSessionEventKind(kind)) noteUnknownEventKind(socket, kind)
  return false
}

// ── Unknown kinds: warn once per kind per page (Z25) ──────────────────────

const _unknownCounts = new Map<string, number>()

/** Count a kind the registry doesn't know; warn the first time only. */
export function noteUnknownEventKind(socket: string, kind: string): void {
  const n = (_unknownCounts.get(kind) ?? 0) + 1
  _unknownCounts.set(kind, n)
  if (n === 1) {
    console.warn(
      `[session-events] unknown event kind: ${kind || '(none)'} (first seen on the ${socket} socket; ` +
        'a newer server? add it to src/shared/session-event-kinds.json)',
    )
  }
}

/** Frames per unknown kind since page load (tests read it). */
export function unknownEventKindCounts(): Record<string, number> {
  return Object.fromEntries(_unknownCounts)
}

/** Test seam: forget the counts (and so warn again). */
export function __resetUnknownEventKindsForTests(): void {
  _unknownCounts.clear()
}
