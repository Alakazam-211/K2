// prd-zen-mode-v1 S6 (Z34–Z43, vs-live Z52, Z54, Z65, Z67)
// and prd-zen-gardens-v1 G26–G28, G32,
// G52–G54, G61 — what the data verbs do.
//
// Every Zen widget, the built-in Agents and Conversation included, reads and
// writes K2 only through the bridge (`zen-bridge.ts`). This module is the K2
// side of the data verbs: `installZenDataVerbs()` registers them with
// `registerZenVerb`. A widget never gets a scope, a token or `daemonCli*`.
//
// The Agents view (`source: "workspaces"`): an Agents
// widget that lists THIS server's workspaces (the window's server) the way
// the app's Agents page does — pinned first, then the active focus group's
// workspaces plus ungrouped ones when focus groups are on (GH #26), else all
// of them. Its focus-group dropdown (`focusGroups.*`) reads and sets the
// app's own active focus group, without switching workspaces.
//
// Views (G27): each Agents widget in a Garden shows ONE Home — its own pick
// (`k2.zen.gardenHomes.v1`), else its `home` prop, else the Garden's
// `seedHome`, else the window's selected Home at that moment (then kept as
// its pick). Never the window's selected Home live: Zen never moves the
// Home page. With an `agent` prop it shows that one agent, filtered from
// its Home. A Conversation widget follows the first
// Agents widget, or the one its `agents` prop names. The empty-Garden
// widget's "Ask my agent" opens a conversation with an agent on this
// computer that needn't be on any Home. Selection is per view:
// `<gardenId>/<widgetId>`. A Conversation with `pick` (Fleet Ops 2)
// shows exactly its listed agents, from the Garden's reach
// (this computer and every Home, any server), in `pick` order
// (`zen-conversation-pick.ts`); its header switches between them. With
// `pick = "all"` (0.46.4) it shows what it follows (or, following nothing,
// the Garden's reach as its own `reach` view) and its header picks any row.
//
// Rows (`agents.list` / `agents.subscribe`): the view's rows in Home order
// (so ⌘1–9 stays meaningful), multi-server, from the stores Home already
// keeps:
//   - live status (Z39, Z65), first source that knows: an open room's
//     server rows, then the window server's rows for a row on the window's
//     server (both the daemon's activity, prd-daemon-activity-and-thread-
//     working-v1 S5), then the pool's `presence/summary` `agentActivity`.
//     Widgets get the daemon's real display (Q13): `working`, `monitoring`,
//     `needs-you` (the daemon's `waiting`), `unverifiable`, `idle`. A server
//     that sends no activity (before 0.43.2) shows no status, never "idle"
//     (Z71). `ZenDataHost` runs Home's row-status poll for every Home a view
//     shows (G53);
//   - availability from the pool (offline, sign in, no access) with Home's
//     own row rules (`computeRowStatus`), plus "Update <server>" below the
//     room floor;
//   - a last-message preview (Z41): one `GET /cli/thread/latest` per server
//     every 15 s while a Zen window shows rows, on start and on window focus;
//     a server without `thread-latest` gets one `thread?addr=&limit=1` per
//     row (never `limit=0`). The open conversation updates its row at once.
//   - Unread (thread-read-v1, supersedes answer 9): `thread.markRead` posts
//     the person's read cursor on the agent's server (`zen-thread-files`).
//
// Conversations (`conversation.open`): Zen NEVER switches the window's server
// (Z35, vs-live Z54). A row on the window's server selects the primary room;
// any other row opens its pinned room in place (`homeRooms.open`) whatever
// "Open other servers' agents in Home" says; a server below the floor shows
// "Update <server> to message this agent here". The Thread address is
// resolved like the Agents page resolves it (`resolvePinnedChatCopyableAddress`,
// vs-live Z52), not the row handle. "Open in Agents" turns Zen off first
// (G32, G54).
//
// Threads (`thread.*`): the live view comes from the existing overlay Thread
// hook (`useOverlayThread`), mounted per subscribed conversation by
// `ZenDataHost`; posts go through the one compose send
// (`postThreadCompose`, vs-live Z67) after the existing attach path
// (`composeAttachPayload`: local paths, or an upload to the agent's own
// server).
//
// 0.46.3 Thread parity: a server with
// `thread-attachments-v1` gets picked files as attachments that ride the
// message (workspace-relative, uploaded into `.k2/downloads` when needed),
// never as paths in the text; `thread.read` takes `afterSeq` (a delta), and
// `thread.markRead`, `thread.attachment`, `thread.open`, `thread.links` and
// `thread.pickFiles` are provided (`zen-thread-files.ts`).

import { zenSidecarThread } from './zen-sidecar-reach'
import { createStore } from 'zustand/vanilla'
import { useHomesStore, selectedHome, resolveHomeId, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { usePageViewStore } from '@/stores/page-view'
import {
  countsUnderRoot,
  projectUnseenOutcome,
  unseenOutcomeUnderRoot,
  workspaceCounts,
  workspaceDisplay,
  type ActivityDisplay,
} from '@/stores/activity'
import { usePresenceStore, usersForWorkspace } from '@/stores/presence'
import { useWindowFocusStore } from '@/stores/window-focus'
import { homeRooms, type HomeRoomEntry } from '@/stores/home-rooms'
import { primaryRoom } from '@/stores/room'
import { hostPool } from '@/lib/host-pool-instance'
import type { HostEntry } from '@/lib/host-pool'
import { scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import {
  LOCAL_HOME_HOST,
  activeHomeHostKey,
  findWorkspaceForRow,
  homeAddress,
  parseHomeAddress,
  savedHostForKey,
  workspaceHandle,
} from '@/lib/home-address'
import { computeRowStatus } from '@/components/Home/home-room'
import { grokBotIdFromAddress } from '@/lib/grokbots'
import { useGrokBotsStore } from '@/stores/grokbots'
import { openHomeRow } from '@/lib/home-open'
import { openOnAgentsPage } from '@/lib/page-selection'
import { cachedProjectIcon, loadProjectIcon } from '@/components/Sidebar/ProjectAvatar'
import { homeRowAvatarFrom, useHomeAvatarStore } from '@/lib/home-avatars'
import { agentLookColor, agentLookImage } from '@/lib/agent-look'
import { roomRowActivity } from '@/lib/home-status'
import { homeRoomVerdict } from '@/lib/home-room-floor'
import { resolvePinnedChatCopyableAddress } from '@/lib/chat-session-tab'
import { composeAttachPayload } from '@/lib/compose-attach'
import {
  OVERLAY_PAGE_SIZE,
  isTurnLive,
  isVoidedHitl,
  postThreadCompose,
  threadCardsParams,
  threadItemsFromSnapshot,
  type OverlayDoc,
  type OverlayThreadItem,
  type ThreadAnswerPayload,
  type ThreadContextBody,
  type ThreadTurn,
  type ThreadWidgetOrigin,
} from '@/components/SessionView/overlayThread'
import { registerZenVerb, type ZenVerbCtx } from './zen-bridge'
import { checkZenWidgetCap } from './zen-widget-routes'
import { exitZen, zenShownNow } from './zen-view'
import type { ZenResolvedPage, ZenWidgetDecl } from './zen-page'
import { useZenGardenHomesStore, zenGardenHomeKey } from './zen-garden-homes'
import { zenConversationPick, zenConversationPickAll, zenFindPickRow, zenMatchesAgent } from './zen-conversation-pick'
import { ZEN_CUSTOM_KIND } from './zen-page'
import { requestZenServerRoster, useZenServerRosters, zenRosterWorkspaces, zenWidgetReachRows } from './zen-custom-scope'
import { ZEN_AGENTS_SHOW_MAX, zenWidgetMayRun, type ZenCustomWidgetPayload } from './zen-custom-types'
import { useZenGardensStore } from './zen-gardens'
import { draftZenCompose } from './zen-compose-drafts'
import { orderZenAgentRows, useZenAgentsOrderStore } from './zen-agents-order'
import { zenAgentsSource } from './zen-rail-views'
import { threadInboxSubscribe, type ZenInboxMessage } from './zen-thread-inbox'
import { initUnreadEvents, unreadKey, useUnreadStore } from '@/stores/unread'
import type { ZenAgentCounts } from './zen-counts'
import {
  ZEN_THREAD_ATTACH_MAX,
  ZenThreadVerbError,
  zenAttachRelPaths,
  zenAttachmentObject,
  zenLinkTransport,
  zenPreviewAttachment,
  zenPreviewRel,
  zenResolveForOpen,
  zenThreadAttachment,
  zenThreadDownload,
  type ZenThreadDownloadInfo,
  zenThreadAttachments,
  zenThreadDelta,
  zenThreadLinks,
  zenThreadMarkRead,
  zenThreadOpenTarget,
  zenThreadPickFiles,
  zenThreadPostAttachments,
  type ZenThreadAttach,
  type ZenThreadFileMode,
  type ZenThreadTarget,
} from './zen-thread-files'
import { showZenFilePreview } from './zen-file-preview'
import {
  ZenContextRefusedError,
  noteZenThreadContext,
  setZenThreadContext,
  zenContextForSend,
  zenConversationsFollowing,
  zenThreadContextKey,
  zenThreadContextForServer,
  zenThreadContextProblem,
  type ZenThreadContext,
} from './zen-thread-context'
import { openThreadAttachment, openThreadFileLink } from '@/lib/thread-file-link-open'
import type { Room } from '@/stores/room'
import {
  isOwnThreadPost,
  loadThreadViewer,
  onThreadViewerChange,
  threadViewerNow,
  type ThreadViewer,
} from '@/lib/thread-viewer'

// ── Shapes a widget sees ──────────────────────────────────────────────────

/** What the agent is doing right now (answer 9): the daemon's display
 *  (prd-daemon-activity-and-thread-working-v1 Q13), with its `waiting`
 *  named `needs-you`, the bridge's word since v1. `monitoring` = only
 *  background work is left; `unverifiable` = nothing heard for a long time
 *  (never "done"). */
export type ZenActivity = 'working' | 'monitoring' | 'needs-you' | 'unverifiable' | 'idle'

/** Whether the row can be messaged, and if not, why. */
export type ZenRowState =
  | 'ok'
  | 'checking'
  | 'starting'
  | 'offline'
  | 'signing-in'
  | 'sign-in'
  | 'no-access'
  | 'not-found'
  | 'update'

export interface ZenPreview {
  /** One line, at most 140 characters. */
  text: string
  /** Seconds since the epoch, or null. */
  at: number | null
  from: string
  /** The viewer's own message (`isOwnThreadPost`: the post's `author` is
   *  this login; an older doc without one: `via=compose`). */
  mine: boolean
  seq: number | null
  /** thread-read-v1: the Thread the preview came from, and this person's
   *  read state on it as `thread/latest` said (servers that report it). */
  conversationId?: string | null
  unread?: number
  waiting?: number
  muted?: boolean
}

/** thread-read-v1: a row's unread dot. `unread` is capped at 100 ("99+");
 *  `waiting` = cards waiting on you (amber); muted = a grey dot. */
export interface ZenUnread {
  unread: number
  waiting: number
  muted: boolean
}

export interface ZenPerson {
  user: string
  name: string
}

export type { ZenAgentCounts }

export interface ZenAgentRow {
  /** The Home row address, `handle::host`. Every verb takes it. */
  address: string
  label: string
  /** Position in the Home (⌘1–9 selects index 0–8). */
  index: number
  hostKey: string
  /** The server's name when the agent isn't on this computer, else null. */
  server: string | null
  /** Your role on that server, when the pool has read it. */
  role: string | null
  reach: 'unknown' | 'live' | 'starting' | 'offline'
  auth: string | null
  /** Live status; null when the server can't say (no indicator). */
  activity: ZenActivity | null
  /** A turn this client hasn't looked at (plan-agent-status-unify-v1 Q4/S7:
   *  Zen's circles map to the same states): `failed` or `done`, else null.
   *  Known for the window's server and an open room only. */
  unseen?: 'done' | 'failed' | null
  /** 0.45.2: live subagents and this turn's tool calls / shell commands,
   *  summed over the agent's busy sessions. Null when the row has no
   *  activity (not `ok`, or the server can't say). */
  counts: ZenAgentCounts | null
  working: boolean
  needsYou: boolean
  state: ZenRowState
  /** Short state text when not `ok` ("Offline", "Sign in", …). */
  stateLabel: string | null
  /** Why, in a sentence (the conversation shows it). */
  detail: string | null
  preview: ZenPreview | null
  /** thread-read-v1: this person's unread / waiting on the agent's Thread
   *  (live for the window's server, else from the preview poll). Null when
   *  nothing is unread or the server can't say. Optional for fixtures. */
  unread?: ZenUnread | null
  /** Other people on this agent right now (never you). */
  people: ZenPerson[]
  selected: boolean
  /** Selecting it opens a conversation that can be messaged. */
  openable: boolean
  /** The agent's picture (a data URL, or the workspace's icon URL), or null:
   *  paint its initials. The same sources the app's Home and Agents pages
   *  paint from (see `rowAvatar`). */
  avatarUrl: string | null
  /** 0.45.5 agent identity: the agent's color (`#rrggbb`) from its server's
   *  workspace row, or null when no loaded project list has it. */
  color: string | null
  /** The same picture as `avatarUrl`, only when a widget may get it: a
   *  PNG/JPEG/WebP/GIF data URL ≤ 256 KiB, never SVG (`agentLookImage`, the
   *  App surface's rule). */
  image: string | null
  /** 0.45.6 Garden 1 (from K2 Companion): the agent's workspace is pinned
   *  on its own server (`projects.pinned`, the Agents page's pin), as far as
   *  a loaded project list says; false otherwise. Garden 1's Agents widget
   *  draws pinned rows in its pin grid (`pins`). Never projected to a
   *  custom widget. Optional for older fixtures: absent reads as false. */
  pinned?: boolean
  /** 0.46.3 r10 list mode (`list-from`): a reach row OFF the list that
   *  needs you (a waiting card, or a permission prompt). Such rows come
   *  after the list; the Agents widget never draws them and counts them in
   *  its "N others need you" footer, so a list can't hide an agent that
   *  needs you. Absent on every other row. */
  offList?: true
}

export type ZenConversationPhase = 'opening' | 'ready' | 'unavailable' | 'failed'

/** The agent's live Thread turn (prd-daemon-activity-and-thread-working-v1
 *  TW14, Q13): the daemon's state for the message it is working on. */
export interface ZenThreadTurn {
  state: 'working' | 'monitoring' | 'needs-you' | 'unverifiable'
  /** When the user's message was sent, on this computer's clock (ms). */
  since: number
}

/** The live Thread a conversation shows (`thread.subscribe`). */
export interface ZenThreadView {
  address: string
  phase: ZenConversationPhase | 'closed'
  /** Copy for anything but `ready` (and for a refused login while ready). */
  note: string | null
  /** Visible items, oldest first (voided cards dropped). */
  items: OverlayThreadItem[]
  loaded: boolean
  hasMore: boolean
  loadingOlder: boolean
  error: string | null
  /** The live Thread turn, or null when none runs. Absent when the server
   *  doesn't report Thread turns (no `daemon-activity`): read the row's
   *  `working` instead (TW14). */
  turn?: ZenThreadTurn | null
  /** Who is looking, on the agent's server: "You" only on their own posts
   *  (`isOwnThreadPost`). Null until known. Never projected to a custom
   *  widget (closed shapes, zen-custom-projection). */
  viewer?: ThreadViewer | null
  /** 0.45.6 Garden 1: the whole live Thread turn (step, tool tally,
   *  subagents, the daemon's clocks) for the activity drawer above the
   *  box, or null when none runs. Absent when the server doesn't report
   *  Thread turns. Built-in widgets only: never projected to a custom
   *  widget (closed shapes, zen-custom-projection). */
  liveTurn?: ThreadTurn | null
  /** thread-read-v1 (0.46.1 Zen defaults): the Thread's conversation id,
   *  so a built-in conversation can mark it read while it is looked at and
   *  mute it. Null until the feed has one. Built-in widgets only: never
   *  projected to a custom widget (closed shapes, zen-custom-projection). */
  conversationId?: string | null
  /** The conversation is on the window's server (the unread store only
   *  knows that server's Threads). Built-in widgets only. */
  windowServer?: boolean
  /** The conversation's server, so a built-in conversation on ANOTHER
   *  server marks its Thread read there (`markReadOnServer`). Null until
   *  the conversation has a server. Built-in widgets only: never projected
   *  to a custom widget (closed shapes, zen-custom-projection). */
  scope?: ServerScope | null
}

/** `thread.post` options: files on this computer, or browser files. A
 *  custom widget's post carries `origin` instead (never files, UWB12a),
 *  with its placement and frame hash (0.46.1). */
export interface ZenPostOptions {
  paths?: string[]
  files?: File[]
  origin?: ThreadWidgetOrigin
  /** Files in the agent's workspace that ride the message
   *  (thread-attachments-v1; a widget's picks from `thread.pickFiles`). */
  attachments?: ZenThreadAttach[]
  /** thread-context-v1: the Board context chip the person saw in this
   *  message box (`ZenCompose` only; never a widget's own post). */
  context?: ZenThreadContext
}

/** What a send did. `contextNote`: its Board context didn't go, in the
 *  words the chip's place shows ("Not sent: dharma is older"). */
export interface ZenPostResult {
  id: string | null
  seq: number | null
  contextNote?: string
}

/** Read a bridge-passed origin (`{widget, garden, placement?, hash?}`). */
function originArg(v: unknown): ThreadWidgetOrigin | undefined {
  if (!isObj(v) || typeof v.widget !== 'string' || typeof v.garden !== 'string') return undefined
  const o: ThreadWidgetOrigin = { widget: v.widget, garden: v.garden }
  if (typeof v.placement === 'string' && typeof v.hash === 'string') {
    o.placement = v.placement
    o.hash = v.hash
  }
  return o
}

/**
 * 0.46.1: the origin a custom widget's post or card answer carries to the
 * agent's server `scope`, after the right daemon checks the widget's
 * approved `thread:post`. Only the daemon that holds the Garden (this
 * computer's) knows the placement:
 * - an agent on this computer: the whole origin (placement + hash) rides
 *   the post and the daemon checks it inline;
 * - an agent on another server: this computer's daemon checks first
 *   (`zen/widget/check`, throws on a refusal), then that server gets the
 *   label only (if it stores origins; older servers get a plain post).
 * Returns undefined for a label-less post on a server without origins.
 */
export async function zenWidgetPostOrigin(
  scope: ServerScope,
  origin: ThreadWidgetOrigin,
): Promise<ThreadWidgetOrigin | undefined> {
  if (!scope.isRemote) return origin
  if (origin.placement === undefined || origin.hash === undefined) {
    throw new Error('zen bridge: a widget’s post names its placement and hash')
  }
  await checkZenWidgetCap({
    garden: origin.garden,
    placement: origin.placement,
    widget: origin.widget,
    hash: origin.hash,
    cap: 'thread:post',
  })
  return scope.serverSupports('thread-widget-origin') ? { widget: origin.widget, garden: origin.garden } : undefined
}

// ── Internal state ─────────────────────────────────────────────────────────

interface Conversation {
  address: string
  phase: ZenConversationPhase
  note: string | null
  hostKey: string
  /** The agent's own server: the primary room's scope on the window's
   *  server, else `scopeForHost(hostKey)`. Null until ready. */
  scope: ServerScope | null
  threadAddr: string | null
  workspacePath: string
  generation: number
}

/** One Thread feed `ZenDataHost` mounts (`useOverlayThread`). */
export interface ZenFeedSpec {
  address: string
  scope: ServerScope
  threadAddr: string
  /** Bumped when the conversation is re-resolved: remounts the feed. */
  generation: number
}

export interface ZenFeedView {
  items: OverlayThreadItem[]
  conversationId: string
  loaded: boolean
  hasMore: boolean
  loadingOlder: boolean
  error: string | null
  /** `useOverlayThread`'s turn, and whether the server reports turns. */
  turn?: ThreadTurn | null
  turnsReported?: boolean
}

/** A widget's view of the feed's turn (TW14): live turns only. */
export function zenTurn(f: ZenFeedView | undefined): ZenThreadTurn | null | undefined {
  if (!f?.turnsReported) return undefined
  const t = f.turn
  if (!isTurnLive(t) || t.state === 'stopped' || t.state === 'idle') return null
  return { state: t.state, since: t.startedAt - t.skewMs }
}

export interface ZenFeedHandlers {
  loadOlder(): Promise<void>
  answer(id: string, payload: ThreadAnswerPayload): Promise<void>
  voidCard(id: string, reason?: string): Promise<void>
}

/** What one widget shows (G27): one Home's rows (optionally one agent of
 *  it), or — `homeId` null — only the agent picked in that widget (the
 *  empty Garden's Ask my agent). */
export interface ZenView {
  /** `<gardenId>/<widgetId>`: the selection key, and the Home pick key. */
  key: string
  gardenId: string
  /** The Agents widget the view belongs to (or the lone widget). */
  widgetId: string
  homeId: string | null
  /** Single-agent mode: a row address, handle or name (the `agent` prop). */
  agent: string | null
  /** `workspaces`: this server's workspaces (the Agents view), not a Home.
   *  `reach`: a custom widget's reach (this computer's agents plus your
   *  Homes' rows, `zenWidgetReachRows`; no permissions since 2026-10-08):
   *  its rows now, never a loose or window-Home fallback.
   *  `list` (0.46.3 r10): an Agents widget with `list-from`: the rows its
   *  custom widget listed with `k2.agents.show`, in that order, that are in
   *  the reach now (`listKey`). Its `key` is the custom widget's, so the
   *  custom widget, the list and a following Conversation share one pick.
   *  `pick` (Fleet Ops 2): a Conversation's own short list (`pick`): the
   *  reach rows its names match, in its order; the rest are left out. */
  source?: 'home' | 'workspaces' | 'reach' | 'list' | 'pick'
  /** `source: 'reach'` or `'list'`: false for a widget that may not run
   *  (v4's imported widgets), or a list whose custom widget isn't on the
   *  page: no rows at all. */
  reach?: boolean
  /** `source: 'list'`: the custom widget's view key its list is held under. */
  listKey?: string
  /** `source: 'pick'`: the names or addresses, in the file's order. */
  pick?: readonly string[]
}

/** One focus group as the Agents view's dropdown shows it. */
export interface ZenFocusGroup {
  id: string
  name: string
  color: string | null
}

/** `focusGroups.get()`: the app's focus groups (Settings turns them on). */
export interface ZenFocusGroups {
  enabled: boolean
  groups: ZenFocusGroup[]
  /** The active group (null: none picked, or focus groups off). */
  active: string | null
}

/** The feeds `ZenDataHost` renders. */
export const zenThreadFeeds = createStore<{ feeds: ZenFeedSpec[] }>(() => ({ feeds: [] }))

/** The Homes the live views show: `ZenDataHost` runs Home's row-status
 *  poll for each (G53), since `HomeShellEffects` only runs on the Home page. */
export const zenViewHomes = createStore<{ homeIds: string[] }>(() => ({ homeIds: [] }))

/** Preview refresh while a Zen window shows rows (Z41). */
export const ZEN_PREVIEW_MS = 15_000
/** `thread/latest` takes at most this many addrs (Z41). */
export const ZEN_LATEST_MAX = 50
const PREVIEW_CHARS = 140

/** The template's own controls (Add agent) act for the page's first
 *  Agents widget. */
export const ZEN_TEMPLATE_CONTROLS_ID = 'template-controls'

const previews = new Map<string, ZenPreview>()
/** View key → the open conversation's address. */
const selection = new Map<string, string>()
const conversations = new Map<string, Conversation>()
/** The newest `conversation.open` per address (older ones give way). */
const latestOpen = new Map<string, number>()
const feedViews = new Map<string, ZenFeedView>()
const feedHandlers = new Map<string, ZenFeedHandlers>()
/** Agents on this computer that are on no Home (`agents.local`). */
const looseRows = new Map<string, HomeRow>()
/** 0.46.3 r10: a custom widget's view key → the addresses it listed with
 *  `k2.agents.show` (renderer memory; cleared by `show(null)` and when the
 *  widget stops or unloads). */
const shownLists = new Map<string, readonly string[]>()
interface RowListener {
  view(): ZenView | null
  cb(rows: ZenAgentRow[]): void
  sig: string
}
const rowListeners = new Set<RowListener>()
const threadListeners = new Map<string, Set<(view: ZenThreadView) => void>>()
let generation = 0

// ── Parsing at the boundary ────────────────────────────────────────────────

function isObj(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v)
}

/** One preview line from a Thread doc, the server's rule (Z41) for servers
 *  without `thread-latest`: a choice card is "Asked: <prompt>", a secret
 *  card "Asked for a secret". */
export function previewText(doc: Pick<OverlayDoc, 'kind' | 'body' | 'choice'>): string {
  const raw =
    doc.kind === 'choice'
      ? `Asked: ${doc.choice?.prompt || doc.body || ''}`
      : doc.kind === 'secret'
        ? 'Asked for a secret'
        : doc.body ?? ''
  const one = raw.split(/\s+/).filter(Boolean).join(' ')
  if ([...one].length <= PREVIEW_CHARS) return one
  return `${[...one].slice(0, PREVIEW_CHARS - 1).join('').trimEnd()}…`
}

export interface ThreadLatestItem {
  addr: string
  conversationId: string | null
  seq: number | null
  at: number | null
  from: string | null
  via: string | null
  /** The newest post's `author` (a person's post on a server that stamps it). */
  author?: unknown
  /** thread-mine-v1: the server's "is it the reader's own?" for that post. */
  mine?: boolean
  kind: string | null
  preview: string | null
  error: string | null
  /** thread-read-v1 servers, for a person caller. */
  unread?: number
  waiting?: number
  muted?: boolean
  lastReadSeq?: number
}

/** Parse `GET /cli/thread/latest`. Throws on a body that isn't one. */
export function parseThreadLatest(raw: unknown): ThreadLatestItem[] {
  if (!isObj(raw) || !Array.isArray(raw.items)) throw new Error('thread/latest: no items in the answer')
  const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null)
  const str = (v: unknown): string | null => (typeof v === 'string' ? v : null)
  const out: ThreadLatestItem[] = []
  for (const it of raw.items) {
    if (!isObj(it) || typeof it.addr !== 'string') continue
    const err = isObj(it.error) ? (str(it.error.hint) ?? str(it.error.code) ?? 'error') : str(it.error)
    out.push({
      addr: it.addr,
      conversationId: str(it.conversationId),
      seq: num(it.seq),
      at: num(it.at),
      from: str(it.from),
      via: str(it.via),
      ...(it.author !== undefined && it.author !== null ? { author: it.author } : {}),
      ...(typeof it.mine === 'boolean' ? { mine: it.mine } : {}),
      kind: str(it.kind),
      preview: str(it.preview),
      error: err,
      ...(typeof it.unread === 'number' ? { unread: it.unread } : {}),
      ...(typeof it.waiting === 'number' ? { waiting: it.waiting } : {}),
      ...(typeof it.muted === 'boolean' ? { muted: it.muted } : {}),
      ...(typeof it.lastReadSeq === 'number' ? { lastReadSeq: it.lastReadSeq } : {}),
    })
  }
  return out
}

function previewFromItem(item: OverlayThreadItem, viewer: ThreadViewer | null): ZenPreview {
  return {
    text: previewText(item.doc),
    at: typeof item.doc.created_at === 'number' ? item.doc.created_at : null,
    from: item.doc.from || '',
    mine: isOwnThreadPost(item.doc, viewer),
    seq: Number.isFinite(item.seq) ? item.seq : null,
  }
}

function setPreview(address: string, next: ZenPreview): boolean {
  const prev = previews.get(address)
  if (prev && prev.seq !== null && next.seq !== null && next.seq < prev.seq) return false
  if (
    prev &&
    prev.text === next.text &&
    prev.seq === next.seq &&
    prev.at === next.at &&
    prev.mine === next.mine &&
    prev.conversationId === next.conversationId &&
    prev.unread === next.unread &&
    prev.waiting === next.waiting &&
    prev.muted === next.muted
  ) {
    return false
  }
  previews.set(address, next)
  return true
}

// ── Row status helpers ─────────────────────────────────────────────────────

function serverLabel(hostKey: string, hosts: ConnectHost[]): string | null {
  if (hostKey === LOCAL_HOME_HOST) return null
  const saved = savedHostForKey(hosts, hostKey)
  return saved ? saved.label || saved.hostname : hostKey || 'unknown server'
}

function fromDisplay(d: ActivityDisplay): ZenActivity {
  return d === 'waiting' ? 'needs-you' : d
}

const STATE_LABEL: Record<Exclude<ZenRowState, 'ok' | 'update'>, string> = {
  checking: 'Checking…',
  starting: 'Starting',
  offline: 'Offline',
  'signing-in': 'Signing in…',
  'sign-in': 'Sign in',
  'no-access': 'No access',
  'not-found': 'Not found',
}

function roomActivityOf(entry: HomeRoomEntry | undefined): ReturnType<typeof roomRowActivity> | null {
  if (!entry || entry.phase !== 'open' || !entry.room) return null
  return roomRowActivity(entry.room.activityView.getState(), entry.room.cwd())
}

/** An open room's live counts (its server's rows under its workspace). */
function roomCountsOf(entry: HomeRoomEntry | undefined): ZenAgentCounts | null {
  if (!entry || entry.phase !== 'open' || !entry.room) return null
  return countsUnderRoot(entry.room.activityView.getState(), entry.room.cwd())
}


// ── Views (G27) ────────────────────────────────────────────────────────────

function propString(props: Record<string, unknown>, ...names: string[]): string | null {
  for (const n of names) {
    const v = props[n]
    if (typeof v === 'string' && v.trim()) return v.trim()
  }
  return null
}

/** The Agents widget's `home-picker` prop (G11, G38). */
export function zenHomePickerOn(props: Record<string, unknown>): boolean {
  return props['home-picker'] === true || props.homePicker === true || props.home_picker === true
}

/** The page's first Agents widget: column order, then declaration order. */
export function firstAgentsWidget(page: ZenResolvedPage): ZenWidgetDecl | null {
  let best: ZenWidgetDecl | null = null
  for (const w of page.widgets) {
    if (w.kind !== 'agents') continue
    if (best === null || w.column < best.column) best = w
  }
  return best
}

/** A Home by id (following a homes-sync merge redirect: a Home merged into
 *  another on a first sync keeps its old id), or by name (case-insensitive). */
function findHome(homes: readonly Home[], ref: string | null): Home | null {
  if (!ref) return null
  const byId = homes.find((h) => h.id === ref)
  if (byId) return byId
  const redirected = resolveHomeId({ homes: [...homes], redirects: useHomesStore.getState().redirects }, ref)
  if (redirected) return homes.find((h) => h.id === redirected) ?? null
  const lower = ref.toLocaleLowerCase()
  return homes.find((h) => h.name.toLocaleLowerCase() === lower) ?? null
}

/** The Home an Agents widget shows: its pick, its `home` prop, the
 *  Garden's `seedHome`, else the window's selected Home now (kept). */
export function zenHomeForWidget(gardenId: string, widget: ZenWidgetDecl): string {
  const homes = useHomesStore.getState().homes
  const key = zenGardenHomeKey(gardenId, widget.id)
  const picked = findHome(homes, useZenGardenHomesStore.getState().picks[key] ?? null)
  if (picked) return picked.id
  const prop = findHome(homes, propString(widget.props, 'home'))
  if (prop) return prop.id
  const seed = findHome(homes, useZenGardensStore.getState().gardens.find((g) => g.id === gardenId)?.seedHome ?? null)
  if (seed) return seed.id
  const now = selectedHome(useHomesStore.getState()).id
  // Keep it, so a later Home-page switch doesn't move this widget. Not
  // during a render: the next microtask.
  if (gardenId) queueMicrotask(() => useZenGardenHomesStore.getState().setPick(key, now))
  return now
}

/** The single agent a widget is filtered to: its
 *  `agent` prop, unless `mode` says the whole Home. The daemon sends every
 *  prop, `mode` derived (`"agent"` when `agent` is set). */
export function zenAgentFilter(props: Record<string, unknown>): string | null {
  if (props.mode === 'home') return null
  return propString(props, 'agent')
}

/** A widget's view of one Home (an Agents widget, or a Conversation pinned
 *  to one agent with `agent` + `home`). */
function homeView(gardenId: string, w: ZenWidgetDecl): ZenView {
  return {
    key: zenGardenHomeKey(gardenId, w.id),
    gardenId,
    widgetId: w.id,
    homeId: zenHomeForWidget(gardenId, w),
    agent: w.kind === 'conversation' ? propString(w.props, 'agent') : zenAgentFilter(w.props),
  }
}

function agentsView(page: ZenResolvedPage, gardenId: string, w: ZenWidgetDecl): ZenView {
  // The Agents rail view forces `source: "workspaces"`: `list-from` is
  // ignored there (CA13).
  if (zenAgentsSource(w.props) === 'workspaces') {
    return {
      key: zenGardenHomeKey(gardenId, w.id),
      gardenId,
      widgetId: w.id,
      homeId: null,
      agent: zenAgentFilter(w.props),
      source: 'workspaces',
    }
  }
  const listFrom = zenAgentsListFrom(w.props)
  if (listFrom) return listView(page, gardenId, w, listFrom)
  return homeView(gardenId, w)
}

/** 0.46.3 r10: the custom widget an Agents widget shows the list of
 *  (`list-from`; the daemon sends it only when the file sets it). */
export function zenAgentsListFrom(props: Record<string, unknown>): string | null {
  return propString(props, 'list-from')
}

/** An Agents widget in list mode (`list-from`, prd-garden-column-collapse-
 *  and-agent-list-v1 A2): keyed by its custom widget, so that widget, the
 *  list and a Conversation following either share one pick. */
function listView(page: ZenResolvedPage, gardenId: string, w: ZenWidgetDecl, listFrom: string): ZenView {
  const source = page.widgets.find((x) => x.id === listFrom && followsCustom(x))
  const key = zenGardenHomeKey(gardenId, listFrom)
  return {
    key,
    gardenId,
    widgetId: w.id,
    homeId: null,
    agent: null,
    source: 'list',
    listKey: key,
    reach: source?.custom ? zenWidgetMayRun(source.custom) : false,
  }
}

/** The app's focus groups, as the Agents view shows them. */
export function zenFocusGroups(): ZenFocusGroups {
  const fg = useFocusGroupsStore.getState()
  return {
    enabled: fg.focusGroupsEnabled,
    groups: fg.focusGroups.map((g) => ({ id: g.id, name: g.name, color: g.color })),
    active: fg.focusGroupsEnabled ? fg.activeFocusGroupId : null,
  }
}

/** This server's workspaces as rows, in the Agents page's order: pinned
 *  first, then the rest — with focus groups on, only the active group's and
 *  the ungrouped ones (GH #26: ungrouped show in every group). */
function workspaceRows(): HomeRow[] {
  const projects = useProjectsStore.getState().projects
  const fg = useFocusGroupsStore.getState()
  const hostKey = activeHomeHostKey(useConnectHostStore.getState().activeHost)
  const group = fg.focusGroupsEnabled ? fg.activeFocusGroupId : null
  const pinned = projects.filter((p) => p.pinned)
  const rest = projects.filter((p) => !p.pinned && (group === null || p.focusGroupId === group || p.focusGroupId == null))
  const out: HomeRow[] = []
  const seen = new Set<string>()
  for (const p of [...pinned, ...rest]) {
    const handle = workspaceHandle(p)
    if (!handle) continue
    const address = homeAddress(handle, hostKey)
    if (seen.has(address)) continue
    seen.add(address)
    out.push({ address, workspaceId: p.id, label: p.name })
  }
  return out
}

function looseView(gardenId: string, widgetId: string): ZenView {
  return { key: zenGardenHomeKey(gardenId, widgetId), gardenId, widgetId, homeId: null, agent: null }
}

/** A custom widget's view (UW48): the Garden's reach for a widget from
 *  your own Garden; no rows at all for one that may not run. */
function customView(gardenId: string, w: ZenWidgetDecl): ZenView {
  return {
    key: zenGardenHomeKey(gardenId, w.id),
    gardenId,
    widgetId: w.id,
    homeId: null,
    agent: null,
    source: 'reach',
    reach: w.custom ? zenWidgetMayRun(w.custom) : false,
  }
}

/** A custom widget's view from its payload (the frame host's binding check). */
export function zenCustomViewFor(gardenId: string, widget: ZenCustomWidgetPayload): ZenView {
  return customView(gardenId, {
    id: widget.id,
    kind: ZEN_CUSTOM_KIND,
    column: widget.column,
    props: {},
    caps: [...widget.caps],
    source: 'user',
    custom: widget,
  })
}

/** A custom placement a Conversation may follow: it asks for agents:read (UW40). */
function followsCustom(w: ZenWidgetDecl): boolean {
  return w.kind === ZEN_CUSTOM_KIND && (w.custom?.requested.includes('agents:read') ?? false)
}

/** What `widgetId` on `page` shows. Template controls act for the first
 *  Agents widget; a Conversation pinned with `agent` (and `home`) shows
 *  that one agent, else it follows its `agents` prop or the first Agents
 *  widget; anything else is a loose view. */
export function zenViewFor(page: ZenResolvedPage, gardenId: string, widgetId: string): ZenView | null {
  const w = page.widgets.find((x) => x.id === widgetId)
  if (!w) {
    if (widgetId !== ZEN_TEMPLATE_CONTROLS_ID) return null
    const first = firstAgentsWidget(page)
    return first ? agentsView(page, gardenId, first) : null
  }
  if (w.kind === 'agents') return agentsView(page, gardenId, w)
  if (w.kind === ZEN_CUSTOM_KIND) return customView(gardenId, w)
  if (w.kind === 'conversation') {
    const pick = zenConversationPick(w.props)
    if (pick) {
      return { key: zenGardenHomeKey(gardenId, w.id), gardenId, widgetId: w.id, homeId: null, agent: null, source: 'pick', pick }
    }
    if (propString(w.props, 'agent')) return homeView(gardenId, w)
    const named = propString(w.props, 'agents')
    // `pick = "all"` (0.46.4) with nothing to follow: the Garden's reach,
    // its own pick. With `agents` it follows that widget as below.
    if (!named && zenConversationPickAll(w.props)) {
      return { key: zenGardenHomeKey(gardenId, w.id), gardenId, widgetId: w.id, homeId: null, agent: null, source: 'reach', reach: true }
    }
    // UW40: it may follow a custom widget that reads agents (always named).
    const custom = named ? page.widgets.find((x) => x.id === named && followsCustom(x)) : undefined
    if (custom) return customView(gardenId, custom)
    const follow =
      (named ? page.widgets.find((x) => x.id === named && x.kind === 'agents') : undefined) ?? firstAgentsWidget(page)
    return follow ? agentsView(page, gardenId, follow) : looseView(gardenId, w.id)
  }
  return looseView(gardenId, w.id)
}

function viewOf(ctx: ZenVerbCtx): ZenView {
  const v = zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId)
  if (!v) throw new Error(`zen: widget ${ctx.widgetId} has no agents`)
  return v
}

/** The calling widget's view (null: no Agents widget to act for). */
export function zenViewForCtx(ctx: ZenVerbCtx): ZenView | null {
  return zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId)
}

/** The view Add agent acts for: the calling widget's own Home, else (the
 *  template's controls, a widget that shows no Home) the page's first
 *  Agents widget. */
export function zenAddTargetForCtx(ctx: ZenVerbCtx): ZenView | null {
  const own = zenViewForCtx(ctx)
  if (own?.homeId) return own
  const page = ctx.page()
  const first = firstAgentsWidget(page)
  return first ? agentsView(page, ctx.gardenId(), first) : null
}

/** The Home id the calling widget's view shows (null: a loose view). */
export function zenHomeIdForCtx(ctx: ZenVerbCtx): string | null {
  return zenViewForCtx(ctx)?.homeId ?? null
}

function matchesAgent(row: HomeRow, agent: string): boolean {
  return zenMatchesAgent(row, agent)
}

/** A `pick` view's rows: per name, its row in the Garden's reach (each row
 *  once), in `pick` order. A name nothing answers to is left out. */
function pickRows(view: ZenView): HomeRow[] {
  const reach = zenWidgetReachRows().rows
  const out: HomeRow[] = []
  for (const name of view.pick ?? []) {
    const r = zenFindPickRow(reach, name)
    if (r && !out.some((x) => x.address === r.address)) out.push(r)
  }
  return out
}

/** A row by address: on any Home, else an agent on this computer that
 *  `agents.local` listed. */
function anyRow(address: string): HomeRow | null {
  for (const h of useHomesStore.getState().homes) {
    const r = h.rows.find((x) => x.address === address)
    if (r) return r
  }
  return looseRows.get(address) ?? null
}

/** The view's rows, in Home order (the Agents view: the Agents page's). */
function viewRows(view: ZenView): HomeRow[] {
  if (view.source === 'reach') return view.reach ? zenWidgetReachRows().rows : []
  if (view.source === 'list') return listRows(view).listed
  if (view.source === 'pick') return pickRows(view)
  if (view.source === 'workspaces') {
    const rows = workspaceRows()
    return view.agent ? rows.filter((r) => matchesAgent(r, view.agent as string)) : rows
  }
  if (view.homeId === null) {
    const address = selection.get(view.key)
    const row = address ? anyRow(address) : null
    return row ? [row] : []
  }
  const home = useHomesStore.getState().homes.find((h) => h.id === view.homeId)
  if (!home) return []
  return view.agent ? home.rows.filter((r) => matchesAgent(r, view.agent as string)) : home.rows
}

/** A list view's rows (CA11): the stored list ∩ the reach NOW, in list
 *  order (a row whose server drops out of the reach comes back with it),
 *  and the reach rows off the list. Nothing listed (before the first
 *  `show`, or after `show(null)`): no listed rows, never the whole reach. */
function listRows(view: ZenView): { listed: HomeRow[]; others: HomeRow[] } {
  if (!view.reach || !view.listKey) return { listed: [], others: [] }
  const reach = zenWidgetReachRows().rows
  const list = shownLists.get(view.listKey) ?? []
  const byAddress = new Map(reach.map((r) => [r.address, r]))
  const listed: HomeRow[] = []
  for (const a of list) {
    const r = byAddress.get(a)
    if (r) listed.push(r)
  }
  const on = new Set(list)
  return { listed, others: reach.filter((r) => !on.has(r.address)) }
}

/** CA12: an off-list row the footer counts: it needs you (a card waits on
 *  you, or the agent asks for permission). */
function needsYouOffList(row: ZenAgentRow): boolean {
  return row.state === 'ok' && (row.needsYou || (row.unread?.waiting ?? 0) > 0)
}

// ── Rows ───────────────────────────────────────────────────────────────────

/** Paths whose `projects/get-icon` this module already asked for. */
const iconAsked = new Set<string>()

/** A row's picture, from where the app's own pages paint it:
 *   - an agent on the window's server (connected): its workspace's
 *     `iconUrl`, else the Agents page's `ProjectAvatar` lookup
 *     (`projects/get-icon`, cached per path and shared with that page);
 *   - any other row: the Home avatar cache (`useHomeRowAvatar`'s rule —
 *     `~/.k2/cache/agent-avatars/`, or this computer's live read for a
 *     `local` row on a remote window).
 *  Null paints the initials, like Home paints its letter. */
function rowAvatar(row: HomeRow, onConnected: boolean): string | null {
  const host = useConnectHostStore.getState()
  if (onConnected && host.connectionStatus === 'connected') {
    const ws = findWorkspaceForRow(useProjectsStore.getState().projects, row)
    if (ws) {
      if (ws.iconUrl) return ws.iconUrl
      const known = cachedProjectIcon(ws.path)
      if (known) return known.found && known.dataUrl ? known.dataUrl : null
      if (!iconAsked.has(ws.path)) {
        iconAsked.add(ws.path)
        void loadProjectIcon(ws.path, ws.id).then((r) => {
          if (r.found && r.dataUrl) emitRows()
        })
      }
      return null
    }
  }
  return homeRowAvatarFrom(row.address, activeHomeHostKey(host.activeHost), useHomeAvatarStore.getState())
}

/** Whether a row's workspace is pinned on its own server: the window
 *  server's project list; for another server, its open room's live list,
 *  else that server's cached `projects/list` (`zenRosterWorkspaces`, read
 *  on the preview poll's cadence). A closed or never-opened room keeps
 *  its pin: Garden 1's pin grid no longer drops remote agents. */
export function rowPinned(row: HomeRow, onConnected: boolean, roomEntry: HomeRoomEntry | undefined): boolean {
  if (onConnected) return Boolean(findWorkspaceForRow(useProjectsStore.getState().projects, row)?.pinned)
  const roomList = roomEntry?.room?.projects.getState().projects
  const inRoom = roomList ? findWorkspaceForRow(roomList, row) : null
  if (inRoom) return Boolean(inRoom.pinned)
  const hostKey = parseHomeAddress(row.address)?.host
  if (!hostKey) return false
  return Boolean(findWorkspaceForRow([...zenRosterWorkspaces(hostKey)], row)?.pinned)
}

/** A row's color: its workspace on the window's server, else in its open
 *  room's own project list (another server), else null. */
function rowColor(row: HomeRow, onConnected: boolean, roomEntry: HomeRoomEntry | undefined): string | null {
  const list = onConnected
    ? useProjectsStore.getState().projects
    : (roomEntry?.room?.projects.getState().projects ?? null)
  if (!list) return null
  const ws = findWorkspaceForRow(list, row)
  return ws ? agentLookColor(ws.color) : null
}

/** thread-read-v1: a row's unread. The window's server: the live unread
 *  store, by the preview's conversation (absent there = nothing unread).
 *  Another server: what its `thread/latest` said on the last poll. */
function rowUnread(preview: ZenPreview | null, onConnected: boolean): ZenUnread | null {
  if (!preview) return null
  const unreadState = useUnreadStore.getState()
  if (onConnected && preview.conversationId && unreadState.loaded) {
    const e = unreadState.byKey[unreadKey('thread', preview.conversationId)]
    if (!e || (e.unread <= 0 && e.waiting <= 0)) return null
    return { unread: e.unread, waiting: e.waiting, muted: e.muted }
  }
  const unread = preview.unread ?? 0
  const waiting = preview.waiting ?? 0
  if (unread <= 0 && waiting <= 0) return null
  return { unread, waiting, muted: preview.muted === true }
}

function rowFor(row: HomeRow, index: number, view: ZenView | null): ZenAgentRow {
  const host = useConnectHostStore.getState()
  const projects = useProjectsStore.getState().projects
  const parsed = parseHomeAddress(row.address)
  const hostKey = parsed?.host ?? ''
  const entry: HostEntry | undefined = hostPool.store.getState().entries[hostKey]
  const roomEntry = homeRooms.store.getState().entries[row.address]
  const roomActivity = roomActivityOf(roomEntry)
  const { status, onConnected } = computeRowStatus(row, {
    activeHost: host.activeHost,
    hosts: host.hosts,
    connectionStatus: host.connectionStatus,
    projects,
    entry,
    sameServerAs: null,
    roomActivity,
  })
  const server = serverLabel(hostKey, host.hosts)
  let state: ZenRowState
  let activity: ZenActivity | null = null
  // An open room on another server reads its own rows; the window's server
  // reads the primary room's (below).
  let counts: ZenAgentCounts | null = onConnected ? null : roomCountsOf(roomEntry)
  let unseen: 'done' | 'failed' | null =
    !onConnected && roomEntry?.phase === 'open' && roomEntry.room
      ? unseenOutcomeUnderRoot(roomEntry.room.activityView.getState(), roomEntry.room.cwd())
      : null
  let people: ZenPerson[] = []
  let detail: string | null = status.detail ?? null
  const grokRow = grokBotIdFromAddress(row.address) !== null
  if (grokRow) {
    // Local Grok Bots (0.45.7): status from the server's Grok Bot list. A
    // Grok Bot is not a workspace: no activity rows, counts or presence.
    if (status.kind === 'working' || status.kind === 'permission' || status.kind === 'idle') {
      state = 'ok'
      activity = status.kind === 'working' ? 'working' : status.kind === 'permission' ? 'needs-you' : 'idle'
    } else {
      state = status.kind === 'not-found' ? 'not-found' : status.kind === 'checking' ? 'checking' : (status.kind as ZenRowState)
    }
  } else if (onConnected) {
    if (status.kind === 'idle') {
      state = 'ok'
      const ws = findWorkspaceForRow(projects, row)
      if (ws) {
        const rows = primaryRoom().activityView.getState()
        activity = fromDisplay(workspaceDisplay(rows, { projectId: ws.id, path: ws.path }))
        counts = workspaceCounts(rows, { projectId: ws.id, path: ws.path })
        unseen = projectUnseenOutcome(rows, ws.id)
        const presence = usePresenceStore.getState()
        const self = host.activeHost === 'local' ? 'owner' : host.activeHost.username || 'owner'
        people = presence.supported
          ? usersForWorkspace(presence.roster, ws.path)
              .filter((u) => u.user !== self)
              .map((u) => ({ user: u.user, name: u.user }))
          : []
      }
    } else {
      state = status.kind === 'not-found' ? 'not-found' : 'checking'
    }
  } else {
    switch (status.kind) {
      case 'working':
      case 'permission':
      case 'monitoring':
      case 'unverifiable':
      case 'live':
      case 'idle':
      case 'review':
        state = 'ok'
        activity =
          status.kind === 'working' || status.kind === 'monitoring' || status.kind === 'unverifiable'
            ? status.kind
            : status.kind === 'permission'
              ? 'needs-you'
              : roomActivity !== null || Array.isArray(entry?.activity)
                ? 'idle'
                : null
        break
      default:
        state = status.kind
    }
    people = status.people.map((p) => ({ user: p.user, name: p.name }))
    // Z35: below the room floor Zen shows the Update copy (never switches).
    if (state === 'ok' && hostKey !== LOCAL_HOME_HOST && homeRoomVerdict(entry?.boot) === 'switch') {
      state = 'update'
      activity = null
    }
  }
  const where = server ?? 'this computer'
  const stateLabel = state === 'ok' ? null : state === 'update' ? `Update ${where}` : STATE_LABEL[state]
  if (state === 'update') detail = `Update ${where} to message this agent here.`
  else if (state === 'no-access') detail = `Your login on ${where} can’t message agents.${detail ? ` ${detail}` : ''}`
  else if (state === 'offline') detail = detail ?? `${where} is offline.`
  else if (state === 'sign-in') detail = detail ?? `Sign in to ${where} to message ${row.label}.`
  else if (state === 'not-found') detail = grokRow ? (status.detail ?? `${row.label} is not on ${where} any more.`) : `${row.label} is not on ${where} any more.`
  else if (state === 'ok') detail = null
  // Another server's pins without an open room (`rowPinned`): its
  // `projects/list`, read once here; the preview poll refreshes it.
  if (!onConnected && state === 'ok' && !grokRow && hostKey) requestZenServerRoster(hostKey)
  const avatarUrl = rowAvatar(row, onConnected)
  return {
    address: row.address,
    label: row.label,
    index,
    hostKey,
    server,
    role: onConnected ? null : (entry?.role ?? null),
    reach: onConnected ? (host.connectionStatus === 'connected' ? 'live' : 'unknown') : (entry?.reach ?? 'unknown'),
    auth: onConnected ? 'ok' : (entry?.auth ?? null),
    activity,
    unseen: state === 'ok' && activity !== null ? unseen : null,
    counts: state === 'ok' && activity !== null ? counts : null,
    working: activity === 'working',
    needsYou: activity === 'needs-you',
    state,
    stateLabel,
    detail,
    preview: previews.get(row.address) ?? null,
    unread: state === 'ok' ? rowUnread(previews.get(row.address) ?? null, onConnected) : null,
    people,
    selected: view !== null && selection.get(view.key) === row.address,
    openable: state === 'ok',
    avatarUrl,
    color: rowColor(row, onConnected, roomEntry),
    image: agentLookImage(avatarUrl),
    pinned: rowPinned(row, onConnected, roomEntry),
  }
}

/** `agents.list()`: the view's rows, in Home order. */
export function zenAgentRows(view: ZenView | null): ZenAgentRow[] {
  if (!view) return []
  if (view.source === 'list') {
    // List mode: the listed rows in list order, then (flagged `offList`)
    // the reach rows off the list that need you, for the footer (CA12).
    const { listed, others } = listRows(view)
    const rows = listed.map((r, i) => rowFor(r, i, view))
    for (const r of others) {
      const row = rowFor(r, rows.length, view)
      // Never `selected`: a Conversation following the list shows a listed
      // agent only (the custom widget's own Conversation may show any).
      if (needsYouOffList(row)) rows.push({ ...row, selected: false, offList: true })
    }
    return rows
  }
  return viewRows(view).map((r, i) => rowFor(r, i, view))
}

/** `k2.agents.show(addresses | null)` (0.46.3 r10, catalog v20): the list
 *  an Agents widget with `list-from` = the calling custom widget draws.
 *  The custom layer checked each address against `agents.list()` (full row
 *  addresses only); this keeps the list in renderer memory under the
 *  widget's view key, never more reach. Sending the same list again does
 *  nothing. Returns the release (clear this list if it is still the
 *  current one) the custom layer runs when the widget stops or unloads;
 *  null for `show(null)`. */
export function zenAgentsShow(ctx: ZenVerbCtx, addresses: unknown): (() => void) | null {
  const view = zenViewForCtx(ctx)
  if (!view || view.source !== 'reach') throw new Error('agents.show is for custom widgets')
  const key = view.key
  if (addresses === null || addresses === undefined) {
    if (shownLists.delete(key)) emitRows()
    return null
  }
  if (!Array.isArray(addresses) || addresses.length > ZEN_AGENTS_SHOW_MAX || !addresses.every((a) => typeof a === 'string')) {
    throw new Error(`agents.show takes a list of at most ${ZEN_AGENTS_SHOW_MAX} addresses, or null`)
  }
  const next = addresses as string[]
  const prev = shownLists.get(key)
  let held: readonly string[]
  if (prev && prev.length === next.length && prev.every((a, i) => a === next[i])) {
    held = prev
  } else {
    held = Object.freeze([...next])
    shownLists.set(key, held)
    emitRows()
  }
  return () => {
    if (shownLists.get(key) !== held) return
    shownLists.delete(key)
    emitRows()
  }
}

function syncViewHomes(): void {
  const ids = new Set<string>()
  const allHomes = (): string[] => useHomesStore.getState().homes.map((h) => h.id)
  for (const l of rowListeners) {
    const v = l.view()
    if (v?.homeId) ids.add(v.homeId)
    // A custom widget reaches every Home's rows (so does a list, which is
    // drawn from that reach): they get Home's row-status poll too.
    if ((v?.source === 'reach' || v?.source === 'list') && v.reach) for (const id of allHomes()) ids.add(id)
    // A pick view: the Homes its rows are on.
    if (v?.source === 'pick') {
      const on = new Set(pickRows(v).map((r) => r.address))
      for (const home of useHomesStore.getState().homes) if (home.rows.some((r) => on.has(r.address))) ids.add(home.id)
    }
  }
  const next = [...ids].sort()
  const prev = zenViewHomes.getState().homeIds
  if (prev.length !== next.length || prev.some((id, i) => id !== next[i])) zenViewHomes.setState({ homeIds: next })
}

function emitRows(): void {
  if (rowListeners.size === 0) return
  for (const l of [...rowListeners]) {
    if (!rowListeners.has(l)) continue
    const rows = zenAgentRows(l.view())
    const sig = JSON.stringify(rows)
    if (sig === l.sig) continue
    l.sig = sig
    l.cb(rows)
  }
  syncViewHomes()
}

/** Every row a live view shows (deduplicated by address). */
function liveRows(): ZenAgentRow[] {
  const out = new Map<string, ZenAgentRow>()
  for (const l of rowListeners) for (const r of zenAgentRows(l.view())) if (!out.has(r.address)) out.set(r.address, r)
  return [...out.values()]
}

// ── Live: store subscriptions + the preview poll ──────────────────────────

let stopLive: (() => void) | null = null

function startLive(): void {
  if (stopLive) return
  const unsubs: Array<() => void> = []
  const on = (): void => emitRows()
  unsubs.push(useHomesStore.subscribe(on))
  unsubs.push(useConnectHostStore.subscribe(on))
  unsubs.push(useProjectsStore.subscribe(on))
  unsubs.push(useFocusGroupsStore.subscribe(on))
  // The window server's activity rows (S5).
  unsubs.push(primaryRoom().activityView.subscribe(on))
  unsubs.push(usePresenceStore.subscribe(on))
  unsubs.push(hostPool.store.subscribe(on))
  unsubs.push(useZenGardenHomesStore.subscribe(on))
  unsubs.push(useZenGardensStore.subscribe(on))
  // Pictures land in the Home avatar cache after the rows first paint.
  unsubs.push(useHomeAvatarStore.subscribe(on))
  unsubs.push(useGrokBotsStore.subscribe(on))
  // thread-read-v1: the window server's unread dots move live.
  initUnreadEvents()
  unsubs.push(useUnreadStore.subscribe(on))
  // A custom widget's server scope fills in as other servers answer.
  unsubs.push(useZenServerRosters.subscribe(on))
  // Open rooms' own activity slices (Z39) and project lists (an agent's
  // color / picture after `agent_identity_changed` on that server, which
  // home-rooms applies to the room's projects): re-subscribe when rooms
  // change or a room is rebuilt.
  const roomSubs = new Map<string, { room: object; off: () => void }>()
  const syncRooms = (): void => {
    const entries = homeRooms.store.getState().entries
    for (const [address, sub] of roomSubs) {
      const e = entries[address]
      if (!e || !e.room || e.room !== sub.room) {
        sub.off()
        roomSubs.delete(address)
      }
    }
    for (const e of Object.values(entries)) {
      const room = e.room
      if (room && !roomSubs.has(e.address)) {
        const offActivity = room.activityView.subscribe(on)
        const offProjects = room.projects.subscribe(on)
        roomSubs.set(e.address, {
          room,
          off: () => {
            offActivity()
            offProjects()
          },
        })
      }
    }
    on()
  }
  syncRooms()
  unsubs.push(homeRooms.store.subscribe(syncRooms))
  unsubs.push(() => {
    for (const sub of roomSubs.values()) sub.off()
    roomSubs.clear()
  })
  // Z41: previews now, every 15 s, and when the window gains focus. Z37:
  // focus with a remote conversation shown is that room's `focused()`.
  void refreshZenPreviews()
  const timer = setInterval(() => void refreshZenPreviews(), ZEN_PREVIEW_MS)
  unsubs.push(() => clearInterval(timer))
  unsubs.push(
    useWindowFocusStore.subscribe((s, prev) => {
      if (!s.isFocused || prev.isFocused) return
      void refreshZenPreviews()
      for (const address of new Set(selection.values())) {
        const conv = conversations.get(address)
        if (conv && conv.phase === 'ready' && !isConnectedHost(conv.hostKey)) homeRooms.focused(address)
      }
    }),
  )
  stopLive = () => {
    for (const u of unsubs) u()
    stopLive = null
  }
}

function isConnectedHost(hostKey: string): boolean {
  return hostKey === activeHomeHostKey(useConnectHostStore.getState().activeHost)
}

/** The agent's own server for a row (Z35): the primary room on the
 *  window's server, else the pinned scope. */
function scopeForRow(hostKey: string): ServerScope {
  return isConnectedHost(hostKey) ? primaryRoom().scope : scopeForHost(hostKey)
}

const previewInFlight = new Set<string>()

/** One preview refresh: one request per server (Z41). */
export async function refreshZenPreviews(): Promise<void> {
  if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return
  const rows = liveRows().filter((r) => r.state === 'ok')
  const byHost = new Map<string, ZenAgentRow[]>()
  for (const r of rows) {
    const list = byHost.get(r.hostKey) ?? []
    list.push(r)
    byHost.set(r.hostKey, list)
  }
  // Pins on other servers follow this cadence (one `projects/list` per
  // server; the old list stays until the new one lands, so no blink).
  const now = Date.now()
  for (const [hostKey, hostRows] of byHost) {
    if (isConnectedHost(hostKey)) continue
    if (hostRows.every((r) => grokBotIdFromAddress(r.address) !== null)) continue
    requestZenServerRoster(hostKey, now, { refresh: true })
  }
  await Promise.all(
    [...byHost].map(async ([hostKey, hostRows]) => {
      if (previewInFlight.has(hostKey)) return
      previewInFlight.add(hostKey)
      try {
        await refreshHostPreviews(hostKey, hostRows)
      } catch (err) {
        console.warn(`[zen] previews from ${hostKey} failed:`, err)
      } finally {
        previewInFlight.delete(hostKey)
      }
    }),
  )
  emitRows()
}

async function refreshHostPreviews(hostKey: string, rows: ZenAgentRow[]): Promise<void> {
  const scope = scopeForRow(hostKey)
  const handleOf = (r: ZenAgentRow): string => parseHomeAddress(r.address)?.handle ?? ''
  // "You:" only on the viewer's own post (one whoami per server, memoized).
  const viewer = await loadThreadViewer(scope)
  if (scope.serverSupports('thread-latest')) {
    for (let i = 0; i < rows.length; i += ZEN_LATEST_MAX) {
      const chunk = rows.slice(i, i + ZEN_LATEST_MAX)
      const raw = await daemonCliGet<unknown>(scope, 'thread/latest', { addrs: chunk.map(handleOf).join(',') })
      const items = parseThreadLatest(raw)
      for (const r of chunk) {
        const it = items.find((x) => x.addr === handleOf(r))
        if (!it || it.error || it.preview === null) continue
        setPreview(r.address, {
          text: it.preview,
          at: it.at,
          from: it.from ?? '',
          mine: isOwnThreadPost({ via: it.via, author: it.author, mine: it.mine }, viewer),
          seq: it.seq,
          conversationId: it.conversationId,
          ...(it.unread !== undefined ? { unread: it.unread } : {}),
          ...(it.waiting !== undefined ? { waiting: it.waiting } : {}),
          ...(it.muted !== undefined ? { muted: it.muted } : {}),
        })
      }
    }
    return
  }
  // Older server: one newest item per row (never limit=0, Z41).
  await Promise.all(
    rows.map(async (r) => {
      const raw = await daemonCliGet<unknown>(scope, 'thread', { addr: handleOf(r), limit: 1 })
      const snap = threadItemsFromSnapshot(raw)
      const last = snap.items[snap.items.length - 1]
      if (last) setPreview(r.address, previewFromItem(last, viewer))
    }),
  )
}

// ── Conversations ──────────────────────────────────────────────────────────

/** The row `address` as `view` shows it: one of its rows, else (the Ask my
 *  agent pick, an agent on another Home) a row of its own. */
function findRow(view: ZenView, address: string): { row: HomeRow; index: number } {
  const rows = viewRows(view)
  const index = rows.findIndex((r) => r.address === address)
  if (index >= 0) return { row: rows[index], index }
  if (view.homeId === null && (view.source === undefined || view.source === 'home')) {
    const loose = anyRow(address)
    if (loose) return { row: loose, index: 0 }
  }
  throw new Error(`zen: ${address} is not an agent this widget shows`)
}

function setConversation(c: Conversation): void {
  conversations.set(c.address, c)
  syncFeeds()
  emitThread(c.address)
  emitRows()
}

/** Feeds = ready conversations someone subscribed to. */
function syncFeeds(): void {
  const feeds: ZenFeedSpec[] = []
  for (const [address, subs] of threadListeners) {
    if (subs.size === 0) continue
    const c = conversations.get(address)
    if (!c || c.phase !== 'ready' || !c.scope || !c.threadAddr) continue
    feeds.push({ address, scope: c.scope, threadAddr: c.threadAddr, generation: c.generation })
  }
  const prev = zenThreadFeeds.getState().feeds
  const same =
    prev.length === feeds.length &&
    prev.every((p, i) => p.address === feeds[i].address && p.generation === feeds[i].generation)
  if (!same) zenThreadFeeds.setState({ feeds })
}

/** `hostKey`'s daemon restarted (`zen-relaunch.ts`): remount the Thread
 *  feed of every ready conversation on it, so its subscription starts over
 *  against the new daemon. Returns how many. */
export function restartZenFeedsOn(hostKey: string): number {
  let n = 0
  for (const [address, c] of conversations) {
    if (c.hostKey !== hostKey || c.phase !== 'ready') continue
    conversations.set(address, { ...c, generation: ++generation })
    n += 1
  }
  if (n > 0) syncFeeds()
  return n
}

/** `conversation.open(address, {where?})` (Z35, Z37, Z43) in `view`. */
export async function openZenConversation(
  view: ZenView,
  address: string,
  opts: { where?: 'zen' | 'agents'; select?: boolean } = {},
): Promise<ZenAgentRow> {
  const { row, index } = findRow(view, address)
  // Local Grok Bots (0.45.7): a Grok Bot's chat is K2's Grok Bot view on
  // Home (no Thread, no room). Zen hands it over; a widget that only reads
  // a row (`select: false`) gets the row as it is.
  if (grokBotIdFromAddress(row.address) !== null) {
    if (opts.select !== false && rowFor(row, index, view).openable) {
      exitZen()
      openHomeRow(row)
    }
    return rowFor(row, index, view)
  }
  if (opts.where === 'agents') {
    await openInAgents(row)
    return rowFor(row, index, view)
  }
  // `select: false` (a custom widget reading or writing any bound agent's
  // Thread, UWB10) resolves the conversation without picking it: the view's
  // selection, the window's room and its active workspace stay as they are.
  const select = opts.select !== false
  // The loose view lists only its pick: select first, so the row is its own.
  if (select) selection.set(view.key, address)
  const current = rowFor(row, index, view)
  const gen = ++generation
  const base = { address, hostKey: current.hostKey, scope: null, threadAddr: null, workspacePath: '', generation: gen }
  if (current.state !== 'ok' && current.state !== 'checking') {
    setConversation({ ...base, phase: 'unavailable', note: current.detail ?? current.stateLabel })
    return rowFor(row, index, view)
  }
  const existing = conversations.get(address)
  latestOpen.set(address, gen)
  const stale = (): boolean => latestOpen.get(address) !== gen
  const where = current.server ?? 'this computer'
  // The row shows as selected at once; its Thread follows.
  if (existing && existing.phase === 'ready') emitRows()
  else {
    setConversation({
      ...base,
      phase: 'opening',
      note: isConnectedHost(current.hostKey) ? `Opening ${row.label}…` : `Connecting to ${where}…`,
    })
  }

  let scope: ServerScope
  let workspacePath: string
  let projectId: string | null
  if (isConnectedHost(current.hostKey)) {
    const ws = findWorkspaceForRow(useProjectsStore.getState().projects, row)
    if (!ws) {
      setConversation({ ...base, phase: 'unavailable', note: `${row.label} is not on ${where} any more.` })
      return rowFor(row, index, view)
    }
    // MS2: the window's own room (no window switch).
    if (select) {
      homeRooms.showPrimary()
      useProjectsStore.getState().setActiveProject(ws.id)
    }
    scope = primaryRoom().scope
    workspacePath = ws.path
    projectId = ws.id
  } else {
    // Know the server's version before the room is built, so a server
    // below the floor never reaches the room's own switch (Z35).
    if (!hostPool.entry(current.hostKey)?.boot?.version) await hostPool.check(current.hostKey)
    if (homeRoomVerdict(hostPool.entry(current.hostKey)?.boot) === 'switch') {
      setConversation({ ...base, phase: 'unavailable', note: `Update ${where} to message this agent here.` })
      return rowFor(row, index, view)
    }
    scope = scopeForHost(current.hostKey)
    if (!select) {
      // Not picked: no room is opened or shown; one `projects/list` with
      // your login there finds the workspace (UWB8: your role applies).
      let ws: LocalWorkspace & { path: string } | null = null
      try {
        ws = findWorkspaceForRow(parseRemoteWorkspaces(await daemonCliGet<unknown>(scope, 'projects/list')), row)
      } catch (err) {
        if (stale()) return rowFor(row, index, view)
        setConversation({ ...base, phase: 'failed', note: `Couldn’t reach ${where}: ${err instanceof Error ? err.message : String(err)}` })
        return rowFor(row, index, view)
      }
      if (stale()) return rowFor(row, index, view)
      if (!ws) {
        setConversation({ ...base, phase: 'unavailable', note: `${row.label} is not on ${where} any more.` })
        return rowFor(row, index, view)
      }
      workspacePath = ws.path
      projectId = ws.id
    } else {
      // In place, whatever "Open other servers' agents in Home" says.
      const entry = await homeRooms.open(row, current.hostKey)
      if (stale()) return rowFor(row, index, view)
      if (entry.phase !== 'open' || !entry.room) {
        const note =
          entry.phase === 'not-found'
            ? `${row.label} is not on ${where} any more.`
            : entry.phase === 'switched'
              ? `Update ${where} to message this agent here.`
              : `Couldn’t open ${row.label}${entry.error ? `: ${entry.error}` : '.'}`
        setConversation({ ...base, phase: 'failed', note })
        return rowFor(row, index, view)
      }
      workspacePath = entry.room.cwd()
      projectId = entry.room.activeProjectId()
    }
  }
  if (existing && existing.phase === 'ready' && existing.scope === scope && existing.workspacePath === workspacePath) {
    // Already resolved: keep the feed (same generation), just re-show.
    syncFeeds()
    emitRows()
    return rowFor(row, index, view)
  }
  // vs-live Z52: the Agents page's own resolver, not the row handle. A
  // sidecar's row (0.46.7 Workbench, `ws/name::local`) IS its Thread address:
  // its own Thread, never its workspace's pinned Chat.
  const sidecar = zenSidecarThread(address)
  const resolved = sidecar ? { clipboard: sidecar } : await resolvePinnedChatCopyableAddress(scope, workspacePath, projectId)
  if (stale()) return rowFor(row, index, view)
  const fallback = parseHomeAddress(address)?.handle ?? ''
  if (!resolved?.clipboard) console.warn(`[zen] no pinned Chat address for ${address}; using ${fallback}`)
  setConversation({
    ...base,
    phase: 'ready',
    note: null,
    scope,
    threadAddr: resolved?.clipboard || fallback,
    workspacePath,
  })
  return rowFor(row, index, view)
}

/** "Open in Agents" (Z43, answer 10, G32, G54): leave Zen for the agent's
 *  terminal, where its permission prompt is. Zen turns off FIRST in both
 *  branches, so the page underneath mounts live. A row on the window's
 *  server opens on the Agents page; a row on another server only has a
 *  room on Home, so Home shows that room, in place. The window's server
 *  never changes. */
async function openInAgents(row: HomeRow): Promise<void> {
  const hostKey = parseHomeAddress(row.address)?.host ?? ''
  exitZen()
  if (isConnectedHost(hostKey)) {
    // Agents' own selection (lib/page-selection): Home's selection, and a
    // remote room open on Home, stay Home's.
    const ws = findWorkspaceForRow(useProjectsStore.getState().projects, row)
    if (ws) openOnAgentsPage(ws.id)
    else usePageViewStore.getState().setPage('agents')
    return
  }
  usePageViewStore.getState().setPage('home')
  if (!hostPool.entry(hostKey)?.boot?.version) await hostPool.check(hostKey)
  if (homeRoomVerdict(hostPool.entry(hostKey)?.boot) === 'switch') return
  await homeRooms.open(row, hostKey)
}

/** `agents.openTerminal` (0.46.7 Workbench, desktop only): leave Zen for
 *  the agent's workspace on the Agents page, where its terminal (and a
 *  sidecar's tab) is. A row this widget doesn't reach opens nothing. */
export async function zenOpenAgentTerminal(view: ZenView, address: string): Promise<boolean> {
  const row = viewRows(view).find((r) => r.address === address) ?? anyRow(address)
  if (!row) return false
  await openInAgents(row)
  return true
}

function closeZenConversation(view: ZenView): void {
  selection.delete(view.key)
  emitRows()
}

/** ⌘1–9 / ⌘0 in Zen (G52): row `index` of the page's first Agents widget;
 *  nothing when the Garden has none. */
export function selectZenRowOnPage(page: ZenResolvedPage, gardenId: string, index: number): void {
  const first = firstAgentsWidget(page)
  if (!first) return
  // List mode: row N of the list, in its order (CA13). 0.46.4: the person's
  // own order for this Garden, when they dragged, sits on top (Q3).
  const view = agentsView(page, gardenId, first)
  const own = gardenId ? useZenAgentsOrderStore.getState().byGarden[gardenId]?.order ?? null : null
  const row = orderZenAgentRows(viewRows(view), own)[index]
  if (!row) return
  void openZenConversation(view, row.address).catch((err: unknown) => console.warn('[zen] open failed:', err))
}

// ── Agents on this computer (G28, G61) ────────────────────────────────────

interface LocalWorkspace {
  id: string
  name: string
  handle?: string | null
}

function parseLocalWorkspaces(raw: unknown): LocalWorkspace[] {
  if (!Array.isArray(raw)) throw new Error('projects/list: not a list')
  const out: LocalWorkspace[] = []
  for (const w of raw) {
    if (!isObj(w) || typeof w.id !== 'string' || typeof w.name !== 'string') continue
    out.push({ id: w.id, name: w.name, handle: typeof w.handle === 'string' ? w.handle : null })
  }
  return out
}

/** Another server's workspaces with their paths (a custom widget's
 *  conversation that isn't picked, UWB10). */
function parseRemoteWorkspaces(raw: unknown): Array<LocalWorkspace & { path: string }> {
  const list = Array.isArray(raw) ? raw : isObj(raw) && Array.isArray(raw.projects) ? raw.projects : null
  if (!list) throw new Error('projects/list: not a list')
  const out: Array<LocalWorkspace & { path: string }> = []
  for (const w of list) {
    if (!isObj(w) || typeof w.id !== 'string' || typeof w.name !== 'string' || typeof w.path !== 'string') continue
    out.push({ id: w.id, name: w.name, handle: typeof w.handle === 'string' ? w.handle : null, path: w.path })
  }
  return out
}

/** A custom widget's Thread verbs on any bound agent (UWB10): the
 *  conversation resolved (once) without picking it. */
export async function ensureZenConversation(view: ZenView, address: string): Promise<void> {
  const c = conversations.get(address)
  if (c && (c.phase === 'ready' || c.phase === 'opening')) return
  await openZenConversation(view, address, { select: false })
}

/** This computer's workspaces: the window's own list when it is on this
 *  computer, else one `projects/list` on the local scope. */
async function localWorkspaces(): Promise<LocalWorkspace[]> {
  if (useConnectHostStore.getState().activeHost === 'local') return useProjectsStore.getState().projects
  return parseLocalWorkspaces(await daemonCliGet<unknown>(scopeForHost(LOCAL_HOME_HOST), 'projects/list'))
}

/** `agents.local()`: agents on this computer only — Home rows on this
 *  computer across every Home, plus this computer's workspaces —
 *  deduplicated by address. Only an agent on this computer can edit this
 *  computer's `~/.k2/zen`. */
export async function zenLocalAgents(view: ZenView | null): Promise<ZenAgentRow[]> {
  const rows = new Map<string, HomeRow>()
  for (const h of useHomesStore.getState().homes) {
    for (const r of h.rows) if (parseHomeAddress(r.address)?.host === LOCAL_HOME_HOST && !rows.has(r.address)) rows.set(r.address, r)
  }
  try {
    for (const w of await localWorkspaces()) {
      const handle = workspaceHandle(w)
      if (!handle) continue
      const address = homeAddress(handle, LOCAL_HOME_HOST)
      if (rows.has(address)) continue
      const row: HomeRow = { address, workspaceId: w.id, label: w.name }
      rows.set(address, row)
      if (!anyRow(address)) looseRows.set(address, row)
    }
  } catch (err) {
    console.warn('[zen] listing this computer’s agents failed:', err)
  }
  return [...rows.values()].map((r, i) => rowFor(r, i, view))
}

// ── Threads ────────────────────────────────────────────────────────────────

const ROLE_REFUSED = /role_required/

function threadView(address: string): ZenThreadView {
  const c = conversations.get(address)
  const f = feedViews.get(address)
  const items = (f?.items ?? []).filter((it) => !isVoidedHitl(it.doc))
  let note = c?.note ?? null
  if (c?.phase === 'ready' && f?.error && ROLE_REFUSED.test(f.error)) {
    const server = serverLabel(c.hostKey, useConnectHostStore.getState().hosts) ?? 'this computer'
    note = `Your login on ${server} can’t message agents.`
  }
  return {
    address,
    phase: c ? c.phase : 'closed',
    note,
    items,
    loaded: f?.loaded ?? false,
    hasMore: f?.hasMore ?? false,
    loadingOlder: f?.loadingOlder ?? false,
    error: f?.error ?? null,
    turn: zenTurn(f),
    ...(f?.turnsReported ? { liveTurn: f.turn ?? null } : {}),
    viewer: viewerOf(address),
    conversationId: f?.conversationId ? f.conversationId : null,
    windowServer: c?.scope ? c.scope.isWindowHost() : false,
    scope: c?.scope ?? null,
  }
}

/** The person looking at `address`'s Thread (its server's login), or null
 *  before the conversation has a server. Asks the server once. */
function viewerOf(address: string): ThreadViewer | null {
  const scope = conversations.get(address)?.scope
  if (!scope) return null
  watchViewers()
  void loadThreadViewer(scope)
  return threadViewerNow(scope)
}

let stopViewerWatch: (() => void) | null = null

/** When a server says who is looking, re-mark every open feed's posts. */
function watchViewers(): void {
  if (stopViewerWatch) return
  stopViewerWatch = onThreadViewerChange(() => {
    let rowsChanged = false
    for (const [address, f] of feedViews) {
      const visible = f.items.filter((it) => !isVoidedHitl(it.doc))
      const last = visible[visible.length - 1]
      if (last && setPreview(address, previewFromItem(last, viewerOf(address)))) rowsChanged = true
      emitThread(address)
    }
    if (rowsChanged) emitRows()
  })
}

function emitThread(address: string): void {
  const subs = threadListeners.get(address)
  if (!subs || subs.size === 0) return
  const view = threadView(address)
  for (const fn of [...subs]) fn(view)
}

/** `ZenDataHost` publishes one feed's state (from `useOverlayThread`). */
export function publishZenFeed(address: string, view: ZenFeedView, handlers: ZenFeedHandlers): void {
  feedViews.set(address, view)
  feedHandlers.set(address, handlers)
  const visible = view.items.filter((it) => !isVoidedHitl(it.doc))
  const last = visible[visible.length - 1]
  const changed = last ? setPreview(address, previewFromItem(last, viewerOf(address))) : false
  emitThread(address)
  if (changed) emitRows()
}

export function clearZenFeed(address: string): void {
  feedViews.delete(address)
  feedHandlers.delete(address)
}

/** The Board context a Conversation's send may carry: the chip it shows
 *  now, still reading `text`, from the widget the page says it follows. */
function sendableContext(ctx: ZenVerbCtx, text: string): { key: string; ctx: ZenThreadContext } | null {
  return zenContextForSend(ctx.page(), ctx.gardenId(), ctx.widgetId, text)
}

function readyConversation(address: string): Conversation & { scope: ServerScope; threadAddr: string } {
  const c = conversations.get(address)
  if (!c || c.phase !== 'ready' || !c.scope || !c.threadAddr) {
    throw new Error(`zen: the conversation with ${address} isn't open`)
  }
  return c as Conversation & { scope: ServerScope; threadAddr: string }
}

/** `thread.post(address, text, {paths?, files?})`: the existing attach
 *  path (local paths as they are, or an upload to the agent's own server),
 *  then the one compose send. */
export async function postZenThread(
  address: string,
  text: string,
  opts: ZenPostOptions = {},
): Promise<ZenPostResult> {
  const c = readyConversation(address)
  let body = text.trim()
  // thread-context-v1 (§4): the Board context rides only the person's own
  // send, as its own field, and only to a server that takes it (CA8: an
  // older one gets the message without it, never folded into the body).
  let context: ThreadContextBody | undefined
  let contextNote: string | undefined
  if (opts.context) {
    if (opts.origin) throw new ZenThreadVerbError('bad_args', 'A widget’s own post never carries a Board context.')
    const problem = zenThreadContextProblem(opts.context.text)
    if (problem) throw new ZenThreadVerbError('bad_args', problem)
    const server = serverLabel(c.hostKey, useConnectHostStore.getState().hosts) ?? 'this computer'
    const r = await zenThreadContextForServer(c.scope, server, opts.context)
    context = r.body
    contextNote = r.note
  }
  const refusedNote = (r: { message: string }): void => {
    contextNote = `Not sent: ${r.message}`
  }
  const done = (id: string | null, seq: number | null): ZenPostResult => ({ id, seq, ...(contextNote ? { contextNote } : {}) })
  const hasFiles = (opts.paths?.length ?? 0) > 0 || (opts.files?.length ?? 0) > 0
  const given = opts.attachments ?? []
  // 0.46.3: files ride the message as attachments on a server that has
  // them (the desktop Thread's rule); an older one gets paths in the text.
  if (given.length > 0 || (hasFiles && c.scope.serverSupports('thread-attachments-v1'))) {
    const t = zenThreadTarget(address)
    const picked = hasFiles ? await zenAttachRelPaths(t, { paths: opts.paths, files: opts.files }) : []
    if (picked === null) throw new Error('The attachment was not uploaded.')
    const all: ZenThreadAttach[] = [...given, ...picked.map((p) => ({ relPath: p.relPath }))]
    if (all.length > ZEN_THREAD_ATTACH_MAX) throw new ZenThreadVerbError('bad_args', 'Attach up to 10 files to a message.')
    if (!body && all.length === 0) throw new Error('Nothing to send.')
    if (!isConnectedHost(c.hostKey)) homeRooms.input(address)
    const origin = opts.origin ? await zenWidgetPostOrigin(c.scope, opts.origin) : undefined
    const item = await zenThreadPostAttachments(t, body, all, origin, context ? { body: context, refused: refusedNote } : undefined)
    if (item && setPreview(address, previewFromItem(item, viewerOf(address)))) emitRows()
    return done(item?.id ?? null, item?.seq ?? null)
  }
  if (hasFiles) {
    const payload = await composeAttachPayload(c.scope, {
      paths: opts.paths,
      files: opts.files,
      workspacePath: c.workspacePath,
    })
    if (!payload) throw new Error('The attachment was not uploaded.')
    body = body ? `${body}\n${payload.trim()}` : payload.trim()
  }
  if (!body) throw new Error('Nothing to send.')
  // Z37: typing or sending counts as input on a pinned room.
  if (!isConnectedHost(c.hostKey)) homeRooms.input(address)
  // UWB12a: a widget's post says which widget sent it ("You · via <widget>",
  // no compose history), on a server that stores it; older servers get a
  // plain compose post. 0.46.1: the daemon holding the Garden checks the
  // widget's approved `thread:post` first (`zenWidgetPostOrigin`).
  const origin = opts.origin ? await zenWidgetPostOrigin(c.scope, opts.origin) : undefined
  const result = origin
    ? await postThreadCompose(c.scope, c.threadAddr, body, null, { origin })
    : context
      ? await postThreadCompose(c.scope, c.threadAddr, body, null, { context })
      : await postThreadCompose(c.scope, c.threadAddr, body)
  if (!result.ok) throw new Error(result.error)
  if (result.contextRefused) refusedNote(result.contextRefused)
  if (result.item) {
    if (setPreview(address, previewFromItem(result.item, viewerOf(address)))) emitRows()
  }
  return done(result.item?.id ?? null, result.item?.seq ?? null)
}

/** The open conversation as `zen-thread-files` takes it. */
function zenThreadTarget(address: string): ZenThreadTarget {
  const c = readyConversation(address)
  const conversationId = feedViews.get(address)?.conversationId || null
  return { address, scope: c.scope, threadAddr: c.threadAddr, workspacePath: c.workspacePath, conversationId }
}

/** The room the agent's files open in outside Zen: the window's own room
 *  for a row on the window's server, else its Home room when one is open. */
function zenFileRoom(address: string): Room | null {
  const c = readyConversation(address)
  if (isConnectedHost(c.hostKey)) return primaryRoom()
  return homeRooms.store.getState().entries[address]?.room ?? null
}

/** `thread.open(address, {docId, n} | {rel, line?})`: full size. In Zen
 *  (no tab strip) on K2's preview sheet, whose "Open in K2" leaves Zen for
 *  the file tab; outside Zen as a file tab in the agent's room. */
async function openZenThreadFile(address: string, raw: unknown): Promise<{ opened: boolean }> {
  const target = zenThreadOpenTarget(raw)
  const t = zenThreadTarget(address)
  const file =
    target.kind === 'attachment' ? await zenAttachmentObject(t, target.docId, target.n, feedViews.get(address)?.items ?? []) : null
  if (target.kind === 'attachment' && (!file || file.state === 'hidden')) return { opened: false }
  const room = zenFileRoom(address)
  const asTab = async (): Promise<boolean> => {
    if (!room) return false
    if (target.kind === 'attachment') return openThreadAttachment(room, zenLinkTransport(t.scope), t.threadAddr, file!)
    const link = await zenResolveForOpen(t, target.rel)
    if (!link) return false
    openThreadFileLink(room, link, target.line)
    return true
  }
  if (!zenShownNow()) return { opened: await asTab() }
  const name = target.kind === 'attachment' ? file?.name || 'File' : target.rel.split('/').filter(Boolean).pop() || target.rel
  const line = target.kind === 'attachment' ? file?.line : target.line
  showZenFilePreview({
    name,
    ...(line !== undefined ? { line } : {}),
    load: () => (target.kind === 'attachment' ? zenPreviewAttachment(t, target.docId, target.n, file) : zenPreviewRel(t, target.rel)),
    // The window's own room only: a file tab needs the agent's room on screen.
    ...(room && isConnectedHost(readyConversation(address).hostKey) && file?.state !== 'gone'
      ? {
          openInK2: () => {
            exitZen()
            usePageViewStore.getState().setPage('agents')
            void asTab().catch((err: unknown) => console.warn('[zen] open file failed:', err))
          },
        }
      : {}),
  })
  return { opened: true }
}

function handlersFor(address: string): ZenFeedHandlers {
  readyConversation(address)
  const h = feedHandlers.get(address)
  if (!h) throw new Error(`zen: the conversation with ${address} isn't on screen`)
  return h
}

/** Dismiss a card on `address`'s Thread as this person, with an optional
 *  reason (K2's permission sheet's Dismiss; the Thread's own void). */
export function zenThreadVoid(address: string, cardId: string, reason?: string): Promise<void> {
  return handlersFor(address).voidCard(cardId, reason)
}

// ── Verbs ──────────────────────────────────────────────────────────────────

function str(v: unknown, what: string): string {
  if (typeof v !== 'string' || !v.trim()) throw new Error(`zen bridge: ${what} must be a non-empty string`)
  return v
}

function fn<T>(v: unknown, what: string): (arg: T) => void {
  if (typeof v !== 'function') throw new Error(`zen bridge: ${what} must be a function`)
  return v as (arg: T) => void
}

function rowsSubscribe(ctx: ZenVerbCtx, cb: (rows: ZenAgentRow[]) => void): () => void {
  const view = (): ZenView | null => zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId)
  const rows = zenAgentRows(view())
  const listener: RowListener = { view, cb, sig: JSON.stringify(rows) }
  rowListeners.add(listener)
  startLive()
  syncViewHomes()
  cb(rows)
  return () => {
    rowListeners.delete(listener)
    syncViewHomes()
    if (rowListeners.size === 0) stopLive?.()
  }
}

/** Permission cards (0.46.3, D1): the card `cardId` on `address`'s open
 *  conversation and the Thread's own server, for K2's sheet outside a
 *  widget's frame. Null when the conversation isn't open or the item isn't
 *  on screen. */
export function zenThreadItemTarget(
  address: string,
  cardId: string,
): { item: OverlayThreadItem; scope: ServerScope; threadAddr: string } | null {
  const c = conversations.get(address)
  if (!c || c.phase !== 'ready' || !c.scope || !c.threadAddr) return null
  const item = feedViews.get(address)?.items.find((it) => it.id === cardId)
  return item ? { item, scope: c.scope, threadAddr: c.threadAddr } : null
}

/** Every change to `address`'s Thread view (keeps its feed live while
 *  subscribed): K2's permission sheet follows the card it shows. */
export function onZenThreadChange(address: string, cb: () => void): () => void {
  return threadSubscribe(address, () => cb())
}

function threadSubscribe(address: string, cb: (view: ZenThreadView) => void): () => void {
  let subs = threadListeners.get(address)
  if (!subs) {
    subs = new Set()
    threadListeners.set(address, subs)
  }
  subs.add(cb)
  syncFeeds()
  cb(threadView(address))
  return () => {
    const s = threadListeners.get(address)
    s?.delete(cb)
    if (s && s.size === 0) threadListeners.delete(address)
    syncFeeds()
  }
}

/** Register the data verbs. Returns the uninstall. */
export function installZenDataVerbs(): () => void {
  const offs = [
    registerZenVerb('agents.list', (ctx) => zenAgentRows(zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId))),
    registerZenVerb('agents.subscribe', (ctx, cb) => rowsSubscribe(ctx, fn<ZenAgentRow[]>(cb, 'agents.subscribe callback'))),
    // G27: the Agents widget's own Home (view state; never `selectHome`).
    registerZenVerb('agents.home', (ctx) => zenHomeIdForCtx(ctx)),
    registerZenVerb('agents.setHome', (ctx, id) => {
      const homeId = str(id, 'a group id')
      if (!useHomesStore.getState().homes.some((h) => h.id === homeId)) throw new Error(`zen: no group ${homeId}`)
      const view = viewOf(ctx)
      if (view.homeId === null) throw new Error(`zen: widget ${ctx.widgetId} shows no group`)
      useZenGardenHomesStore.getState().setPick(view.key, homeId)
      // A conversation from the old Home closes with it.
      const open = selection.get(view.key)
      if (open && !viewRows({ ...view, homeId }).some((r) => r.address === open)) selection.delete(view.key)
      emitRows()
    }),
    registerZenVerb('agents.local', (ctx) => zenLocalAgents(zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId))),
    // 0.46.3 r10: a custom widget's list for an Agents widget's `list-from`.
    registerZenVerb('agents.show', (ctx, addresses) => zenAgentsShow(ctx, addresses)),
    // The Agents view's focus-group dropdown: the app's own focus groups.
    registerZenVerb('focusGroups.get', () => zenFocusGroups()),
    registerZenVerb('focusGroups.set', (ctx, id) => {
      const groupId = str(id, 'a focus group id')
      const fg = useFocusGroupsStore.getState()
      if (!fg.focusGroupsEnabled) throw new Error('zen: focus groups are off')
      if (!fg.focusGroups.some((g) => g.id === groupId)) throw new Error(`zen: no focus group ${groupId}`)
      const view = viewOf(ctx)
      if (view.source !== 'workspaces') throw new Error(`zen: widget ${ctx.widgetId} shows no workspaces`)
      // Never switch workspaces: the list changes, nothing else.
      fg.setActiveFocusGroup(groupId, { autoActivate: false })
      // A conversation from the old group closes with it.
      const open = selection.get(view.key)
      if (open && !viewRows(view).some((r) => r.address === open)) selection.delete(view.key)
      emitRows()
    }),
    registerZenVerb('focusGroups.subscribe', (_ctx, cb) => {
      const f = fn<ZenFocusGroups>(cb, 'focusGroups.subscribe callback')
      let last = JSON.stringify(zenFocusGroups())
      return useFocusGroupsStore.subscribe(() => {
        const next = zenFocusGroups()
        const sig = JSON.stringify(next)
        if (sig === last) return
        last = sig
        f(next)
      })
    }),
    registerZenVerb('presence.get', (ctx, address) => {
      const a = str(address, 'address')
      return zenAgentRows(zenViewFor(ctx.page(), ctx.gardenId(), ctx.widgetId)).find((r) => r.address === a)?.people ?? []
    }),
    registerZenVerb('presence.subscribe', (ctx, address, cb) => {
      const a = str(address, 'address')
      const f = fn<ZenPerson[]>(cb, 'presence.subscribe callback')
      let last = ''
      return rowsSubscribe(ctx, (rows) => {
        const people = rows.find((r) => r.address === a)?.people ?? []
        const sig = JSON.stringify(people)
        if (sig === last) return
        last = sig
        f(people)
      })
    }),
    registerZenVerb('conversation.open', (ctx, address, opts) =>
      openZenConversation(
        viewOf(ctx),
        str(address, 'address'),
        isObj(opts) && (opts.where === 'agents' || opts.where === 'zen') ? { where: opts.where } : {},
      ),
    ),
    registerZenVerb('conversation.close', (ctx) => closeZenConversation(viewOf(ctx))),
    registerZenVerb('thread.subscribe', (_ctx, address, cb) =>
      threadSubscribe(str(address, 'address'), fn<ZenThreadView>(cb, 'thread.subscribe callback')),
    ),
    // app-room-stream (0.46.3): one socket for every agent's new messages.
    registerZenVerb('thread.inbox', (_ctx, cb) => threadInboxSubscribe(fn<ZenInboxMessage>(cb, 'thread.inbox callback'))),
    registerZenVerb('thread.read', async (_ctx, address, opts) => {
      const a = str(address, 'address')
      const o = isObj(opts) ? opts : {}
      const c = readyConversation(a)
      if (o.afterSeq !== undefined) {
        // thread-delta-v1: items after a seq plus changed and removed.
        if (o.beforeSeq !== undefined) throw new ZenThreadVerbError('bad_args', 'thread.read: afterSeq or beforeSeq, not both')
        const limit = typeof o.limit === 'number' ? Math.min(100, Math.max(1, Math.floor(o.limit))) : undefined
        return zenThreadDelta(zenThreadTarget(a), o.afterSeq as number, limit)
      }
      if (typeof o.beforeSeq === 'number') {
        // Older items join the live feed (the overlay hook's own paging).
        await handlersFor(a).loadOlder()
        return threadView(a)
      }
      const limit = Math.min(100, Math.max(1, typeof o.limit === 'number' ? Math.floor(o.limit) : OVERLAY_PAGE_SIZE))
      const snap = threadItemsFromSnapshot(
        await daemonCliGet<unknown>(c.scope, 'thread', { addr: c.threadAddr, limit, ...threadCardsParams(c.scope) }),
      )
      return {
        conversationId: snap.conversation_id,
        items: snap.items.filter((it) => !isVoidedHitl(it.doc)),
        hasMore: snap.has_more,
      }
    }),
    registerZenVerb('thread.post', async (ctx, address, text, opts) => {
      const o = isObj(opts) ? opts : {}
      const paths = Array.isArray(o.paths) ? o.paths.filter((p): p is string => typeof p === 'string') : undefined
      const files =
        Array.isArray(o.files) && typeof File !== 'undefined'
          ? o.files.filter((f): f is File => f instanceof File)
          : undefined
      const origin = originArg(o.origin)
      const attachments = o.attachments !== undefined ? zenThreadAttachments(o.attachments) : undefined
      // thread-context-v1: `context` is the chip text this box showed
      // (ZenCompose). It goes only if this Conversation still follows the
      // widget that set it and the chip still reads exactly that.
      const shown = typeof o.context === 'string' && !origin ? sendableContext(ctx, o.context) : null
      try {
        const r = await postZenThread(str(address, 'address'), typeof text === 'string' ? text : '', {
          paths,
          files,
          origin,
          ...(attachments ? { attachments } : {}),
          ...(shown ? { context: shown.ctx } : {}),
        })
        if (shown && r.contextNote) noteZenThreadContext(shown.key, r.contextNote)
        return r
      } catch (err) {
        if (shown && err instanceof ZenContextRefusedError) noteZenThreadContext(shown.key, `Not sent: ${err.reason}`)
        throw err
      }
    }),
    // §4: a custom widget's Board context, for the Conversations that
    // follow it. The custom layer checked the cap, the rate and the text,
    // and builds `origin` from the widget's port.
    registerZenVerb('conversation.setContext', (ctx, text, origin) => {
      const garden = ctx.gardenId()
      const key = zenThreadContextKey(garden, ctx.widgetId)
      if (text === null) {
        setZenThreadContext(key, null)
        return null
      }
      if (typeof text !== 'string') throw new ZenThreadVerbError('bad_args', 'conversation.setContext takes one line of text, or null')
      const problem = zenThreadContextProblem(text)
      if (problem) throw new ZenThreadVerbError('bad_args', problem)
      const o = isObj(origin) ? origin : {}
      if (o.placement !== ctx.widgetId || o.garden !== garden || typeof o.widget !== 'string' || typeof o.hash !== 'string') {
        throw new ZenThreadVerbError('failed', 'conversation.setContext: the widget’s origin doesn’t match its placement')
      }
      const followers = zenConversationsFollowing(ctx.page(), ctx.widgetId)
      if (followers.length === 0) {
        throw new ZenThreadVerbError('not_bound', 'No Conversation on this page follows this widget (agents = "<id>" or list-from).')
      }
      setZenThreadContext(
        key,
        { text: text.trim(), origin: { widget: o.widget, garden, placement: ctx.widgetId, hash: o.hash } },
        followers,
      )
      return null
    }),
    // 0.46.3 Thread parity (zen-thread-files): read state, files, links.
    registerZenVerb('thread.markRead', (_ctx, address, opts) => {
      const o = isObj(opts) ? opts : {}
      if (o.seq !== undefined && typeof o.seq !== 'number') throw new ZenThreadVerbError('bad_args', 'seq is a number')
      return zenThreadMarkRead(zenThreadTarget(str(address, 'address')), o.seq as number | undefined)
    }),
    registerZenVerb('thread.attachment', (_ctx, address, docId, n, opts) => {
      const o = isObj(opts) ? opts : {}
      return zenThreadAttachment(zenThreadTarget(str(address, 'address')), docId as string, n as number, {
        ...(o.mode !== undefined ? { mode: o.mode as ZenThreadFileMode } : {}),
        ...(o.px !== undefined ? { px: o.px as number } : {}),
      })
    }),
    // Catalog v50: K2 saves the original file from the agent's server (no
    // bytes through a widget). `opts.authorize` is the custom layer's
    // consent card and hourly budget, after the server's own checks.
    registerZenVerb('thread.download', (_ctx, address, docId, n, opts) => {
      const a = str(address, 'address')
      const o = isObj(opts) ? opts : {}
      const authorize =
        typeof o.authorize === 'function'
          ? (o.authorize as (info: ZenThreadDownloadInfo) => Promise<boolean>)
          : (): Promise<boolean> => Promise.resolve(true)
      // The daemon says per viewer whether a file may be saved; K2's own
      // Thread hides the button on false, and so does this verb.
      const file = feedViews.get(a)?.items.find((it) => it.id === docId || it.doc.id === docId)?.doc.attachments?.[n as number]
      if (file && file.canDownload === false) {
        throw new ZenThreadVerbError('not_granted', 'thread.download: the agent’s server says you may not save this file.')
      }
      return zenThreadDownload(zenThreadTarget(a), str(docId, 'docId'), n as number, authorize)
    }),
    registerZenVerb('thread.open', (_ctx, address, target) => openZenThreadFile(str(address, 'address'), target)),
    registerZenVerb('thread.links', (_ctx, address, candidates) =>
      zenThreadLinks(zenThreadTarget(str(address, 'address')), candidates as string[]),
    ),
    registerZenVerb('thread.pickFiles', (_ctx, address) => zenThreadPickFiles(zenThreadTarget(str(address, 'address')))),
    registerZenVerb('thread.answer', async (_ctx, address, cardId, answer) => {
      const payload: ThreadAnswerPayload | null =
        typeof answer === 'string'
          ? { answer }
          : isObj(answer)
            ? {
                ...(typeof answer.answer === 'string' ? { answer: answer.answer } : {}),
                ...(typeof answer.secret === 'string' ? { secret: answer.secret } : {}),
                // K2 vault card choices (prd-k2-vault-v1 §10.1); the daemon
                // checks every one of them.
                ...(answer.scope === 'workspace' || answer.scope === 'server' || answer.scope === 'session'
                  ? { scope: answer.scope }
                  : {}),
                ...(Array.isArray(answer.hosts)
                  ? { hosts: answer.hosts.filter((h): h is string => typeof h === 'string') }
                  : {}),
                ...(answer.delivery === 'fetch' || answer.delivery === 'file' || answer.delivery === 'env'
                  ? { delivery: answer.delivery }
                  : {}),
                ...(answer.confirm === true ? { confirm: true } : {}),
                ...(answer.disclosed === true ? { disclosed: true } : {}),
                // How K2 sends it, as the card showed it (0.46.6): a card
                // that names one is refused without this echo.
                ...(isObj(answer.inject) && typeof answer.inject.dst === 'string' && typeof answer.inject.fmt === 'string'
                  ? { inject: { dst: answer.inject.dst, fmt: answer.inject.fmt } }
                  : {}),
              }
            : null
      if (!payload || (payload.answer === undefined && payload.secret === undefined)) {
        throw new Error('zen bridge: thread.answer needs an answer or a secret')
      }
      const a = str(address, 'address')
      const handlers = handlersFor(a)
      // A custom widget's answer (a choice only) carries its origin; the
      // daemon holding the Garden checks its approved `thread:post` (0.46.1).
      const origin = isObj(answer) ? originArg(answer.origin) : undefined
      if (origin) {
        if (payload.secret !== undefined) throw new Error('zen bridge: a widget answers with a choice only')
        const sent = await zenWidgetPostOrigin(readyConversation(a).scope, origin)
        if (sent) payload.origin = sent
      }
      return handlers.answer(str(cardId, 'cardId'), payload)
    }),
    registerZenVerb('thread.void', (_ctx, address, cardId) =>
      handlersFor(str(address, 'address')).voidCard(str(cardId, 'cardId')),
    ),
    // G28, G60: set a conversation's message box; never sends.
    registerZenVerb('compose.draft', (_ctx, address, text) => {
      if (typeof text !== 'string') throw new Error('zen bridge: compose.draft text must be a string')
      draftZenCompose(str(address, 'address'), text)
    }),
  ]
  return () => {
    for (const off of offs) off()
  }
}

/** Tests only. */
export function __resetZenDataForTests(): void {
  shownLists.clear()
  stopLive?.()
  previews.clear()
  selection.clear()
  conversations.clear()
  latestOpen.clear()
  feedViews.clear()
  feedHandlers.clear()
  looseRows.clear()
  rowListeners.clear()
  threadListeners.clear()
  previewInFlight.clear()
  iconAsked.clear()
  zenThreadFeeds.setState({ feeds: [] })
  zenViewHomes.setState({ homeIds: [] })
  stopViewerWatch?.()
  stopViewerWatch = null
}
