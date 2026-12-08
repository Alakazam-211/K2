// Feedback F2 — renderer-side client for the daemon's `/cli/feedback/*`
// routes (F1, feedback_routes.rs) + the pure list/reply helpers the page
// renders from.
//
// Wire shapes mirror k2-core's `FeedbackItem`/`FeedbackComment` (camelCase
// serde) — see crates/k2-core/src/feedback.rs. The list route is
// PER-WORKSPACE (`?project=<path>`), so the page's "All" view fans out one
// GET per registered project and tags each row with its host workspace;
// the fan-out reads the ALREADY-LOADED projects store, never fetchProjects
// (feedback_dev_mode_performance).

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { homeScopeIsKeyOnly, primaryScope, type ServerScope } from '@/kessel/server-scope'
import { coerceThreadFileObjects, type ThreadFileObject } from '@/components/SessionView/overlayThread'
import { PRODUCT_NAME } from '@/lib/brand'

/** `/boot-status` key: tickets carry files (0.46.6,
 *  prd-ticket-attachments-v1): comment ids and `attachments` on `show`,
 *  `attachments` on `comment`, the door `GET feedback/attachment`. */
export const TICKET_ATTACHMENTS_FEATURE = 'ticket-attachments-v1'

export type FeedbackKind = 'question' | 'approval' | 'fyi'
export type FeedbackStatus =
  | 'waiting'
  | 'answered'
  | 'resolved'
  | 'dismissed'
  | 'planned'
  | 'needs_discussion'

/** Stamp on the asking session. Unknown strings are honest JSON, not canonical. */
export type FeedbackSessionKind = 'canonical' | 'sandbox' | 'sidecar' | 'api' | (string & {}) | null

export interface FeedbackItem {
  id: string
  projectId: string
  sessionId: string | null
  sessionKind: FeedbackSessionKind
  agentName: string
  kind: FeedbackKind
  title: string
  body: string | null
  options: string[] | null
  priority: number
  status: FeedbackStatus
  answer: string | null
  createdAt: number
  updatedAt: number
  answeredAt: number | null
  commentCount: number
  /** Username snapshots for push targeting. */
  assignees: string[]
  /** The agent attached an HTML brief (prd-ticket-html-brief-v1 H17).
   *  Older daemons omit it: treat missing as false. */
  hasBrief?: boolean
  /** Stored (cleaned) brief size in bytes; null/missing when no brief. */
  briefBytes?: number | null
  /** Files across the ticket's messages (0.46.6; the board's paperclip).
   *  Older daemons omit it: treat missing as 0. */
  fileCount?: number
}

/** `show?brief=1` → `brief`: the daemon-CLEANED brief HTML (H11) plus its
 *  plain-text extract. The renderer only presents it (H27). Immutable per
 *  ticket (H8), so `sha256` is a stable cache key. */
export interface FeedbackBrief {
  html: string
  text: string
  bytes: number
  sha256: string
  sanitizer: string
  createdAt: number
}

/** A list row tagged with the workspace it lives on. `linked: false` =
 *  its workspace was removed (or re-added under a new id): no workspace
 *  name or path is recorded, so both are null (prd-tickets-badge-orphans). */
export interface FeedbackListRow extends FeedbackItem {
  projectPath: string | null
  projectName: string | null
  linked: boolean
  /** One of the server's own notices for its Owner (disk, Apps, security;
   *  0.47.1): `linked` is false (no workspace owns it), but it is listed
   *  and counted with the tickets waiting on the Owner (`isNotice`). An
   *  older server never sends it. */
  notice?: boolean
}

/** `list-all` wire row: the item plus where it lives (k2-core
 *  `HostFeedbackItem`). */
interface HostFeedbackWireRow extends FeedbackItem {
  projectPath: string | null
  projectName: string | null
  linked: boolean
  notice?: boolean
}

export interface FeedbackComment {
  /** The message's id (0.46.6): its files' door reads by it. Older
   *  daemons omit it. */
  id?: string
  author: string
  body: string
  at: number
  /** The message's files as this viewer sees them (0.46.6), the Thread's
   *  file objects (`hidden` for one not shared with you). */
  attachments?: ThreadFileObject[]
}

/** The `show` wire shape: the item flat + workspace/projectPath + thread. */
export interface FeedbackShow extends FeedbackItem {
  workspace: string | null
  projectPath: string | null
  comments: FeedbackComment[]
  /** That project's `workspace_sessions.session_id` (pinned conversation). */
  canonicalSessionId?: string | null
  /** Who may pick each option of a ticket on the owner notices' workspace
   *  (`{ "<option>": ["owner", "admin"] }`), e.g. a Member's ask to turn the
   *  setup list on. Absent on every other ticket, whose options stay hidden
   *  there. */
  optionRoles?: Record<string, string[]> | null
}

/** Minimal slice of the projects store the fan-out needs. */
export interface FeedbackProjectRef {
  id: string
  name: string
  path: string
}

/** Every ticket the page shows. A server that reports `tickets-list-all`
 *  answers in ONE GET (`list-all?all=1`), including tickets from removed
 *  workspaces (`linked: false`). An older server keeps the per-workspace
 *  fan-out, where every row is linked. */
export async function fetchAllFeedback(
  projects: FeedbackProjectRef[],
): Promise<FeedbackListRow[]> {
  if (primaryScope().serverSupports('tickets-list-all')) return fetchHostFeedback()
  return fetchFeedbackFanOut(projects)
}

/** GET /cli/feedback/list-all?all=1 — every ticket on the host. Throws on
 *  any failure (the page shows the error). */
export async function fetchHostFeedback(): Promise<FeedbackListRow[]> {
  const res = await daemonCliGet<{ ok: boolean; items: HostFeedbackWireRow[] }>(
    primaryScope(),
    'feedback/list-all',
    { all: 1 },
  )
  if (!Array.isArray(res.items)) throw new Error('the reply had no ticket list')
  return sortNewestFirst(res.items.map(hostListRow))
}

/** A `list-all` wire row as the board's row. */
function hostListRow(item: HostFeedbackWireRow): FeedbackListRow {
  return {
    ...item,
    assignees: item.assignees ?? [],
    projectPath: item.linked ? item.projectPath : null,
    projectName: item.linked ? item.projectName : null,
    linked: item.linked === true,
    notice: item.notice === true,
  }
}

/** `/boot-status` key: `list-all` takes `me=1` (the caller's names come
 *  from the token on that server, never from the request). */
export const TICKETS_LIST_ME_FEATURE = 'tickets-list-me'

/** whoami said nothing that names this login on that server: Home shows
 *  "No access" for it, never anyone else's list. */
export class NoTicketIdentityError extends Error {
  constructor() {
    super('this sign-in has no name on that server to match tickets to')
    this.name = 'NoTicketIdentityError'
  }
}

/** "Me" on an older server (no `tickets-list-me`), from ITS whoami only:
 *  the daemon's `ticketMe` when it sends one, else `owner` for the owner
 *  token and the username for a Connect login. Never this computer's
 *  settings (another server's owner name isn't known here), and never a
 *  guess: an empty answer is no identity. */
export function olderServerTicketMe(
  whoami: { owner?: unknown; username?: unknown; ticketMe?: unknown } | null | undefined,
): string[] {
  if (!whoami || typeof whoami !== 'object') return []
  if (Array.isArray(whoami.ticketMe)) return myAssigneeNames({ ticketMe: whoami.ticketMe }, '')
  if (whoami.owner === true) return ['owner']
  if (typeof whoami.username === 'string' && whoami.username.trim()) return [whoami.username.trim().toLowerCase()]
  return []
}

/** Your tickets on ONE server, for Home Tickets: the tickets assigned to
 *  your sign-in there (open ones; `all` adds resolved and dismissed).
 *
 *  A server with `tickets-list-me` answers `list-all?me=1` and works out
 *  who you are from the token: the request carries no name. Its answer must
 *  say `scope: "me"`; anything else is an error, never shown as yours.
 *  An older server: its whoami names you (`olderServerTicketMe`), and its
 *  `list-all` is filtered here by the same rule as the daemon (trim, lower
 *  case). Throws on any failure (the caller shows that server's state). */
export async function fetchMyTickets(
  scope: ServerScope,
  opts: { all?: boolean; signal?: AbortSignal } = {},
): Promise<{ rows: FeedbackListRow[]; filtered: 'server' | 'client' }> {
  const req = opts.signal ? { signal: opts.signal } : undefined
  const all = opts.all ? { all: 1 } : {}
  // Never another server's owner key: a server saved with its raw key only
  // gets no request; Home asks for a sign-in with a login instead.
  if (homeScopeIsKeyOnly(scope)) throw new NoTicketIdentityError()
  if (scope.serverSupports(TICKETS_LIST_ME_FEATURE)) {
    const res = await daemonCliGet<{ ok?: boolean; items?: HostFeedbackWireRow[]; scope?: unknown }>(
      scope,
      'feedback/list-all',
      { me: 1, ...all },
      req,
    )
    if (!Array.isArray(res.items)) throw new Error('the reply had no ticket list')
    if (res.scope !== 'me') throw new Error('the server did not limit the list to your tickets')
    return { rows: sortNewestFirst(res.items.map(hostListRow)), filtered: 'server' }
  }
  const who = await daemonCliGet<{ owner?: unknown; username?: unknown; ticketMe?: unknown }>(scope, 'auth/whoami', undefined, req)
  // The owner on ANOTHER server means its owner key: never used from Home.
  if (scope.isRemote && who && (who as { owner?: unknown }).owner === true) throw new NoTicketIdentityError()
  const me = olderServerTicketMe(who)
  if (me.length === 0) throw new NoTicketIdentityError()
  const res = await daemonCliGet<{ ok?: boolean; items?: HostFeedbackWireRow[] }>(scope, 'feedback/list-all', { ...all }, req)
  if (!Array.isArray(res.items)) throw new Error('the reply had no ticket list')
  return { rows: sortNewestFirst(res.items.map(hostListRow).filter((r) => isAssignedToMe(r, me))), filtered: 'client' }
}

/** GET /cli/feedback/list?project=<path>&all=1 for every registered
 *  workspace, tag rows with their host project, merge newest-first.
 *  Per-project failures are logged and skipped (one unreachable
 *  workspace must not blank the whole page); a fully-failed fan-out
 *  throws so the page shows a real error instead of a fake empty. */
async function fetchFeedbackFanOut(
  projects: FeedbackProjectRef[],
): Promise<FeedbackListRow[]> {
  if (projects.length === 0) return []
  let failures = 0
  let lastError: unknown = null
  const results = await Promise.all(
    projects.map(async (p) => {
      try {
        const res = await daemonCliGet<{ ok: boolean; items: FeedbackItem[] }>(primaryScope(),
          'feedback/list',
          { project: p.path, all: 1 },
        )
        return (res.items ?? []).map((item) => ({
          ...item,
          assignees: item.assignees ?? [],
          projectPath: p.path,
          projectName: p.name,
          linked: true,
        }))
      } catch (err) {
        failures++
        lastError = err
        console.warn('[feedback] list failed for', p.path, err)
        return [] as FeedbackListRow[]
      }
    }),
  )
  if (failures === projects.length) {
    throw lastError instanceof Error ? lastError : new Error(String(lastError))
  }
  return sortNewestFirst(results.flat())
}

/** Waiting-count for the Tickets badge (top bar + Zen nav rail): one GET.
 *  `me: true` asks for the "Waiting on me" count (tickets assigned to this
 *  login; the daemon works out who from the token). Send it only to a
 *  server that reports `tickets-badge-me`. Without it the count is
 *  host-wide. Throws on ANY failure — there is no per-workspace fallback,
 *  because that turned a dead host into a count of 0
 *  (prd-tickets-badge-orphans TB8). The store keeps the last number and
 *  marks it stale. */
export async function fetchWaitingCount(
  opts: { me?: boolean; signal?: AbortSignal } = {},
  scope: ServerScope = primaryScope(),
): Promise<number> {
  const params = opts.me ? { me: 1 } : undefined
  const res = opts.signal
    ? await daemonCliGet<{ ok: boolean; count: number }>(scope, 'feedback/waiting-count', params, { signal: opts.signal })
    : await daemonCliGet<{ ok: boolean; count: number }>(scope, 'feedback/waiting-count', params)
  if (typeof res.count !== 'number') {
    throw new Error('feedback/waiting-count: response has no count')
  }
  return res.count
}

/** GET /cli/feedback/show?id=<id> — one item + its full thread. Each
 *  comment's `attachments` go through the Thread's coercion (unknown
 *  shapes never reach a bubble). */
export async function fetchFeedbackShow(id: string, scope: ServerScope = primaryScope()): Promise<FeedbackShow> {
  const show = await daemonCliGet<FeedbackShow>(scope, 'feedback/show', { id })
  if (show && Array.isArray(show.comments)) {
    show.comments = show.comments.map((c) => {
      if (!c || typeof c !== 'object' || !('attachments' in c)) return c
      const files = coerceThreadFileObjects((c as { attachments?: unknown }).attachments)
      const { attachments: _drop, ...rest } = c
      void _drop
      return files.length > 0 ? { ...rest, attachments: files } : rest
    })
  }
  return show
}

/** Validate a `brief` wire value. `null`/missing = the ticket has no brief
 *  (or an older daemon ignored `brief=1`). Anything else malformed THROWS,
 *  so a bad body never reaches React state. */
export function parseFeedbackBrief(raw: unknown): FeedbackBrief | null {
  if (raw === null || raw === undefined) return null
  if (typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('feedback/show?brief=1: brief is not an object')
  }
  const b = raw as Record<string, unknown>
  if (typeof b.html !== 'string') throw new Error('feedback/show?brief=1: brief.html is not a string')
  if (typeof b.text !== 'string') throw new Error('feedback/show?brief=1: brief.text is not a string')
  if (typeof b.sha256 !== 'string' || b.sha256.length === 0) {
    throw new Error('feedback/show?brief=1: brief.sha256 is missing')
  }
  if (typeof b.bytes !== 'number') throw new Error('feedback/show?brief=1: brief.bytes is not a number')
  return {
    html: b.html,
    text: b.text,
    bytes: b.bytes,
    sha256: b.sha256,
    sanitizer: typeof b.sanitizer === 'string' ? b.sanitizer : '',
    createdAt: typeof b.createdAt === 'number' ? b.createdAt : 0,
  }
}

/** GET /cli/feedback/show?id=<id>&brief=1 — the ticket's HTML brief. Called
 *  ONCE per ticket (H39); the event-driven thread refetch stays on plain
 *  `show` so it never re-downloads the brief. */
export async function fetchFeedbackBrief(id: string, scope: ServerScope = primaryScope()): Promise<FeedbackBrief | null> {
  const res = await daemonCliGet<{ ok?: boolean; brief?: unknown }>(scope, 'feedback/show', {
    id,
    brief: 1,
  })
  if (typeof res !== 'object' || res === null) {
    throw new Error('feedback/show?brief=1: response is not an object')
  }
  return parseFeedbackBrief(res.brief)
}

/** POST /cli/feedback/comment — it's just a comment thread. The
 *  renderer posts author-less (= `owner`, a HUMAN comment): the daemon
 *  injects it into the asking session, and the FIRST human comment on
 *  a waiting question/approval doubles as the answer behind the scenes
 *  (status → answered, `ask --wait` unblocks). fyi never auto-answers.
 *  (The legacy answer route still exists for API compat; the renderer
 *  no longer uses it.) */
export interface FeedbackCommentResult {
  ok: boolean
  id: string
  commentId?: string
  author?: string
  answered?: boolean
  status?: FeedbackStatus
  delivered?: boolean
  deliveryReason?: string | null
  deliveredSessionId?: string | null
  /** The stored files as this viewer sees them (0.46.6; always present on
   *  a daemon that takes files). */
  attachments?: ThreadFileObject[]
}

export async function commentFeedback(
  id: string,
  body: string,
  opts: { optionPick?: boolean; files?: ReadonlyArray<{ path: string }> } = {},
  scope: ServerScope = primaryScope(),
): Promise<FeedbackCommentResult> {
  // optionPick: the person picked one of the ticket's options → the daemon
  // records it as the answer (status answered). Free text (no flag) moves
  // the ticket to needs_discussion until the agent settles it.
  const payload: Record<string, unknown> = { id, body }
  if (opts.optionPick === true) payload.optionPick = true
  const files = opts.files ?? []
  if (files.length > 0) payload.attachments = files.map((f) => ({ path: f.path }))
  const res = await daemonCliPost<FeedbackCommentResult>(scope, 'feedback/comment', payload)
  // An older daemon drops `attachments` it doesn't know and answers success
  // (TA3): say so instead of losing the files quietly.
  if (files.length > 0 && res && typeof res === 'object' && !('attachments' in res)) {
    throw new Error(`This server's ${PRODUCT_NAME} doesn't take ticket files yet (it needs 0.46.6). The message was sent without them.`)
  }
  return res
}

/** One quick-answer choice: `answer` is what gets sent, `label` what the
 *  button says, `detail` the full option text (tooltip). */
export interface QuickAnswerOption {
  answer: string
  label: string
  detail: string
}

function collapseWs(s: string | null | undefined): string {
  return (s ?? '').replace(/\s+/g, ' ').trim()
}

/** The Options list of a cleaned brief (`<ol class="k2-options">`, or any
 *  element with class `k2-options` wrapping an `<ol>`/`<ul>`): one entry
 *  per `<li>`. An item that starts with `<strong>`/`<b>` answers with that
 *  short label; otherwise with its whole text. Duplicates and empty items
 *  are dropped. Parsed with DOMParser — the brief HTML is never put into
 *  the app's DOM. */
export function extractBriefOptions(html: string | null | undefined): QuickAnswerOption[] {
  if (!html || typeof DOMParser === 'undefined') return []
  const doc = new DOMParser().parseFromString(html, 'text/html')
  const out: QuickAnswerOption[] = []
  const seen = new Set<string>()
  for (const root of Array.from(doc.querySelectorAll('.k2-options'))) {
    const items =
      root.tagName === 'OL' || root.tagName === 'UL'
        ? Array.from(root.children).filter((el) => el.tagName === 'LI')
        : Array.from(root.querySelectorAll('li'))
    for (const li of items) {
      const detail = collapseWs(li.textContent)
      if (!detail) continue
      const first = li.firstElementChild
      const lead =
        first && (first.tagName === 'STRONG' || first.tagName === 'B') ? collapseWs(first.textContent) : ''
      const answer = lead || detail
      if (seen.has(answer)) continue
      seen.add(answer)
      out.push({ answer, label: answer, detail })
    }
  }
  return out
}

/** Quick-answer buttons for a ticket: the brief's Options list when it has
 *  one, else the structured `--options`. */
export function quickAnswerOptions(
  item: { options: string[] | null },
  briefHtml: string | null | undefined,
): QuickAnswerOption[] {
  const fromBrief = extractBriefOptions(briefHtml)
  if (fromBrief.length > 0) return fromBrief
  return (item.options ?? [])
    .map((o) => collapseWs(o))
    .filter(Boolean)
    .map((o) => ({ answer: o, label: o, detail: o }))
}

/** Who is looking at a ticket, for options that say who may pick them. */
export type TicketViewerRole = 'owner' | 'admin' | 'member' | 'agent'

/** The viewer's role from `auth/whoami`: the owner token or an Owner login
 *  is `owner`, an Admin login `admin`, any other login `member`. */
export function ticketViewerRole(who: { owner?: unknown; role?: unknown } | null | undefined): TicketViewerRole | null {
  if (!who) return null
  if (who.owner === true || who.role === 'owner') return 'owner'
  if (who.role === 'admin') return 'admin'
  return 'member'
}

/** The options of an owner-notice ticket this viewer may pick: only those
 *  the daemon's `optionRoles` lists for the viewer's role. No roles (every
 *  other ticket), no role, an agent: none, as before. */
export function noticeOptionsFor(
  item: { options: string[] | null; optionRoles?: Record<string, string[]> | null },
  role: TicketViewerRole | null,
): QuickAnswerOption[] {
  const roles = item.optionRoles
  if (!roles || !role || role === 'agent') return []
  return quickAnswerOptions(item, null).filter((o) => {
    const allowed = roles[o.answer]
    return Array.isArray(allowed) && allowed.includes(role)
  })
}

// ── List scope: Waiting on me / Mine / All ────────────────────────────────

export type TicketScope = 'mine' | 'waiting' | 'all'

/** The list's tabs, in the phone's order: Waiting on you (the default)
 *  first. Its count is the Tickets badge's: the same tickets. */
export const TICKET_SCOPES: ReadonlyArray<{ value: TicketScope; label: string }> = [
  { value: 'waiting', label: 'Waiting on you' },
  { value: 'mine', label: 'Mine' },
  { value: 'all', label: 'All' },
]

/** The board opens on Waiting on me (GitHub #75); a
 *  person can change it in Settings → Tickets (`lib/ticket-open-pref.ts`). */
export const DEFAULT_TICKET_SCOPE: TicketScope = 'waiting'

/** The assignee names that mean "me" for the current login. The daemon's
 *  list wins when whoami carries it (`ticketMe` — the same names
 *  `waiting-count?me=1` counts: `owner`, the display name, and every
 *  owner-linked Connect account for the owner). An older daemon without
 *  it: the owner is `owner` (the wire literal) or the owner's display
 *  name; a Connect user is their username. Lower-cased and trimmed
 *  (assignee matching is case-insensitive, like the daemon's). */
export function myAssigneeNames(
  whoami: { owner?: boolean; username?: string | null; ticketMe?: unknown } | null,
  ownerDisplayName: string,
): string[] {
  if (!whoami) return []
  if (Array.isArray(whoami.ticketMe)) {
    const fromDaemon = whoami.ticketMe
      .filter((n): n is string => typeof n === 'string')
      .map((n) => n.trim().toLowerCase())
      .filter((n) => n.length > 0)
    return [...new Set(fromDaemon)]
  }
  const names: string[] = []
  if (whoami.owner) {
    names.push('owner')
    const display = ownerDisplayName.trim()
    if (display) names.push(display)
  } else if (whoami.username && whoami.username.trim()) {
    names.push(whoami.username.trim())
  }
  return [...new Set(names.map((n) => n.toLowerCase()))]
}

export function isAssignedToMe(
  row: { assignees?: string[] | null },
  me: readonly string[],
): boolean {
  if (me.length === 0) return false
  return (row.assignees ?? []).some((a) => me.includes(a.trim().toLowerCase()))
}

/** The statuses "Waiting on me" keeps: a new ticket still waiting for an
 *  answer, and one marked Needs discussion. */
export function isWaitingOnSomeone(status: FeedbackStatus): boolean {
  return status === 'waiting' || status === 'needs_discussion'
}

/** Whose one of the server's notices is (k2-core `notice_is_mine`, the
 *  rule the badge counts by): assigned to me, or to nobody (a server with
 *  no Owner login files them unassigned), or I am the owner person (`me`
 *  holds the wire `owner`: the owner token or a login the owner linked). */
export function isNoticeMine(row: { assignees?: string[] | null }, me: readonly string[]): boolean {
  const assignees = row.assignees ?? []
  return me.includes('owner') || assignees.length === 0 || isAssignedToMe(row, me)
}

/** Mine = assigned to me (a server notice: `isNoticeMine`); Waiting on you
 *  = mine AND waiting for an answer or needing discussion
 *  (`isWaitingOnSomeone`), on a workspace that's still on this server or a
 *  server notice: exactly what the Tickets badge counts
 *  (`waiting-count?me=1`), so the tab and the badge show one number.
 *  All = everything. */
export function filterByScope<
  T extends { status: FeedbackStatus; assignees?: string[] | null; linked?: boolean; notice?: boolean },
>(rows: T[], scope: TicketScope, me: readonly string[]): T[] {
  if (scope === 'all') return rows
  const mine = rows.filter((r) => (isNotice(r) ? isNoticeMine(r, me) : isAssignedToMe(r, me)))
  return scope === 'waiting' ? mine.filter((r) => isWaitingOnSomeone(r.status) && !isWorkspaceRemoved(r)) : mine
}

/** Up to two initials for an assignee chip: "julie" → "J",
 *  "Rosita Long" → "RL", the wire `owner` → "O". */
export function assigneeInitials(name: string): string {
  const parts = name.trim().split(/[\s._-]+/).filter(Boolean)
  if (parts.length === 0) return '?'
  if (parts.length === 1) return parts[0].charAt(0).toUpperCase()
  return (parts[0].charAt(0) + parts[1].charAt(0)).toUpperCase()
}

/** One line of the card summary: the `--body`, whitespace collapsed. */
export function cardSummary(body: string | null | undefined): string {
  return collapseWs(body)
}

/** Agent-tab wake plan (D6). Never `sandbox/reopen` a pinned conversation id. */
export type AskingSessionWakeAction =
  | 'none'
  | 'checking'
  | 'attach-live'
  | 'ensure-pinned-chat'
  | 'sandbox/reopen'
  | 'dormant-unwakeable'

export function askingSessionWakeAction(args: {
  sessionId: string | null
  sessionKind: FeedbackSessionKind
  /** `undefined` = show payload not loaded yet; `null` = no pinned id. */
  canonicalSessionId: string | null | undefined
  liveById: boolean
}): AskingSessionWakeAction {
  if (!args.sessionId) return 'none'
  if (args.liveById) return 'attach-live'
  const d6 =
    typeof args.canonicalSessionId === 'string' &&
    args.canonicalSessionId.length > 0 &&
    args.sessionId === args.canonicalSessionId
  if (d6) return 'ensure-pinned-chat'
  if (args.sessionKind === 'canonical') return 'ensure-pinned-chat'
  if (args.canonicalSessionId === undefined) return 'checking'
  if (args.sessionKind === 'sandbox') return 'sandbox/reopen'
  return 'dormant-unwakeable'
}

/** POST /cli/feedback/resolve — `resolved`, `dismissed`, `planned`,
 *  `needs_discussion`, or `waiting` (reopen). `answered` is NOT manually
 *  settable. */
export async function resolveFeedback(
  id: string,
  status: 'resolved' | 'dismissed' | 'waiting' | 'planned' | 'needs_discussion' | 'answered',
  answer?: string,
  scope: ServerScope = primaryScope(),
): Promise<void> {
  // `answered` needs the agreed outcome (the daemon refuses a bare one, so
  // `ask --wait` never sees an answered ticket with no answer).
  const payload: Record<string, unknown> = { id, status }
  if (status === 'answered') payload.answer = answer ?? ''
  await daemonCliPost(scope, 'feedback/resolve', payload)
}

/** Human-readable status label for chips / badges. */
export function statusLabel(status: FeedbackStatus | 'all'): string {
  if (status === 'all') return 'All'
  if (status === 'needs_discussion') return 'Needs discussion'
  return status.charAt(0).toUpperCase() + status.slice(1)
}

/** POST /cli/feedback/assign — replace assignee set (username snapshots). */
export async function assignFeedback(
  id: string,
  usernames: string[],
  scope: ServerScope = primaryScope(),
): Promise<{ assignees: string[]; warnings?: Array<{ code: string; hint: string }> }> {
  // A NEW name that is not a user on that server is refused (400
  // `assignee_unknown`); one already on the ticket may stay, with an
  // `assignee_unknown` warning in `warnings` (feedback_routes handle_assign).
  return daemonCliPost<{ assignees: string[]; warnings?: Array<{ code: string; hint: string }> }>(scope, 'feedback/assign', {
    id,
    usernames,
  })
}

// ── Pure helpers (unit-tested in feedback-api.test.ts) ────────────────────

export function sortNewestFirst<T extends { createdAt: number }>(rows: T[]): T[] {
  return [...rows].sort((a, b) => b.createdAt - a.createdAt)
}

/** Page grouping: waiting / needs discussion are open sections; answered
 *  and closed (resolved/dismissed) stay accessible below. An OPEN ticket
 *  whose workspace is gone (`isWorkspaceRemoved`) goes in `unlinked`,
 *  never `waiting`, so "Waiting on you" still matches the badge; a closed
 *  one goes in `closed`. A server notice goes by its status, like a
 *  workspace ticket: the badge counts it. */
export interface GroupedFeedback<T> {
  waiting: T[]
  needs_discussion: T[]
  answered: T[]
  planned: T[]
  unlinked: T[]
  closed: T[]
}

/** True for a row no workspace on this server owns (only `list-all` sets
 *  it): its workspace was removed, or it is a server notice. Either way no
 *  agent can take a reply, so the ticket view is read-only. */
export function isUnlinked(row: { linked?: boolean }): boolean {
  return row.linked === false
}

/** One of the server's own notices for its Owner (disk, Apps, security). */
export function isNotice(row: { notice?: boolean }): boolean {
  return row.notice === true
}

/** An unlinked row that isn't a server notice: its workspace was removed. */
export function isWorkspaceRemoved(row: { linked?: boolean; notice?: boolean }): boolean {
  return isUnlinked(row) && !isNotice(row)
}

export function groupByStatus<T extends { status: FeedbackStatus; linked?: boolean; notice?: boolean }>(
  rows: T[],
): GroupedFeedback<T> {
  const grouped: GroupedFeedback<T> = {
    waiting: [],
    needs_discussion: [],
    answered: [],
    planned: [],
    unlinked: [],
    closed: [],
  }
  for (const row of rows) {
    const closed = row.status === 'resolved' || row.status === 'dismissed'
    if (isWorkspaceRemoved(row) && !closed) grouped.unlinked.push(row)
    else if (row.status === 'waiting') grouped.waiting.push(row)
    else if (row.status === 'needs_discussion') grouped.needs_discussion.push(row)
    else if (row.status === 'answered') grouped.answered.push(row)
    else if (row.status === 'planned') grouped.planned.push(row)
    else grouped.closed.push(row)
  }
  return grouped
}

/** Per-status counts for the page's status-filter chips (AFSROW-style:
 *  every status shows its count, plus the total for "All"). Counted
 *  AFTER the workspace + search filters so the chips describe exactly
 *  what toggling them would reveal. */
export interface StatusCounts {
  all: number
  waiting: number
  needs_discussion: number
  answered: number
  resolved: number
  dismissed: number
  planned: number
}

export function countByStatus<T extends { status: FeedbackStatus }>(rows: T[]): StatusCounts {
  const counts: StatusCounts = {
    all: rows.length,
    waiting: 0,
    needs_discussion: 0,
    answered: 0,
    resolved: 0,
    dismissed: 0,
    planned: 0,
  }
  for (const row of rows) counts[row.status]++
  return counts
}

/** One-tap option buttons are live only while the ask still waits. */
export function optionsActionable(item: {
  status: FeedbackStatus
  options: string[] | null
}): boolean {
  return item.status === 'waiting' && (item.options?.length ?? 0) > 0
}

/** Tokenized, order-independent AND search over the list. The query is
 *  split on whitespace; a row matches only if EVERY term is a substring
 *  of its combined lowercased haystack (title/agent/workspace/kind/
 *  status/id), so each term can hit a different field. Empty query = no
 *  filter. Substring-only — no fuzzy matching. */
export function filterBySearch<
  T extends Pick<FeedbackListRow, 'id' | 'title' | 'agentName' | 'projectName' | 'kind' | 'status'>,
>(rows: T[], query: string): T[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  if (terms.length === 0) return rows
  return rows.filter((r) => {
    const haystack = [r.title, r.agentName, r.projectName, r.kind, r.status, r.id]
      .join(' ')
      .toLowerCase()
    return terms.every((t) => haystack.includes(t))
  })
}

/** The label an unlinked ticket's workspace shows. */
export const UNLINKED_WORKSPACE_LABEL = 'Workspace removed'

/** Where a server notice says it's from, in place of a workspace. */
export const NOTICE_WORKSPACE_LABEL = `${PRODUCT_NAME} notice`

/** The workspace label of a row no workspace owns. */
export function unlinkedLabel(row: { notice?: boolean }): string {
  return isNotice(row) ? NOTICE_WORKSPACE_LABEL : UNLINKED_WORKSPACE_LABEL
}

/** The statuses a card's menu offers. An unlinked ticket gets only
 *  Resolve and Dismiss (TB18): no agent is left to discuss or plan with,
 *  and these may be legal or money items, so they close one at a time. */
export function selectableStatusesFor(row: { linked?: boolean }): readonly SelectableStatus[] {
  return isUnlinked(row) ? UNLINKED_STATUSES : SELECTABLE_STATUSES
}

export const SELECTABLE_STATUSES = [
  'waiting',
  'needs_discussion',
  'planned',
  'resolved',
  'dismissed',
] as const

/** Every status a ticket can have, in the order the status menus offer
 *  them and the list groups them: one list everywhere. Answered needs the
 *  agreed outcome, so a menu asks for it before setting it. */
export const TICKET_STATUSES = [
  'waiting',
  'needs_discussion',
  'answered',
  'planned',
  'resolved',
  'dismissed',
] as const satisfies readonly FeedbackStatus[]
export type TicketStatus = (typeof TICKET_STATUSES)[number]

/** The statuses a ticket's menu offers: all of them, or for a ticket whose
 *  workspace is gone only Resolved and Dismissed (no agent is left to
 *  answer or plan with). */
export function menuStatusesFor(row: { linked?: boolean }): readonly TicketStatus[] {
  return isUnlinked(row) ? ['resolved', 'dismissed'] : TICKET_STATUSES
}
export type SelectableStatus = (typeof SELECTABLE_STATUSES)[number]
const UNLINKED_STATUSES: readonly SelectableStatus[] = ['resolved', 'dismissed']

/** What identifies an unlinked ticket when its workspace name is gone
 *  (Appa A1): title, the date it was filed, the agent it was filed as (the
 *  only name the row still records), and a short id for `k2 tickets show`. */
export function unlinkedDetails(row: {
  id: string
  title: string
  agentName: string
  createdAt: number
}): { title: string; filed: string; agent: string; shortId: string } {
  return {
    title: row.title,
    filed: formatFiledDate(row.createdAt),
    agent: row.agentName,
    shortId: row.id.slice(0, 8),
  }
}

/** `createdAt` (unix seconds) as a fixed UTC date + time, so the same
 *  ticket reads the same on every machine: `2026-09-30 14:05 UTC`. */
export function formatFiledDate(createdAtSec: number): string {
  const iso = new Date(createdAtSec * 1000).toISOString()
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`
}

/** Assignee filter values for the board people dropdown. */
export type AssigneeFilter = 'all' | 'unassigned' | string

/** Unique assignee usernames across rows, sorted A–Z. */
export function collectAssignees<T extends { assignees?: string[] | null }>(rows: T[]): string[] {
  const set = new Set<string>()
  for (const row of rows) {
    for (const name of row.assignees ?? []) {
      const t = name.trim()
      if (t) set.add(t)
    }
  }
  return [...set].sort((a, b) => a.localeCompare(b))
}

/** Filter rows by assignee. `all` = no filter; `unassigned` = empty
 *  assignee set; otherwise the username must appear on the ticket. */
export function filterByAssignee<T extends { assignees?: string[] | null }>(
  rows: T[],
  assignee: AssigneeFilter,
): T[] {
  if (assignee === 'all') return rows
  if (assignee === 'unassigned') {
    return rows.filter((r) => (r.assignees?.length ?? 0) === 0)
  }
  return rows.filter((r) => (r.assignees ?? []).includes(assignee))
}
