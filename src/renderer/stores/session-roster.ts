// The workspace's live agent sessions, as the daemon lists them
// (`GET /cli/sessions/roster`): the one list the Sessions pane and tray show
// while a workspace has "Sessions in the Thread" on.
//
//   - Event-driven, never polled. The app socket already says when a session
//     starts or stops (`session_added` / `session_removed`, filtered to this
//     workspace's folder), when it (re)connects (`hello`), when a chat is
//     renamed (`chat_history_changed`) and when a workspace changes
//     (`projects_changed`). Each refetches once, debounced, so a burst is one
//     GET. Opening the pane or the tray refetches too (`refreshSessionRoster`).
//   - Kept per server and workspace (`scope.id` + project id). Only the live
//     view is asked for (no `all=1`), which is also what a Connect Member may
//     read; `api` rows are dropped even if a server sends them.
//   - The roster's `state` word is only a first paint: live state comes from
//     the activity view (see `lib/sessions-model.ts`).
//   - A session seen while the pane is open that leaves the roster is kept as
//     "ended" until the pane closes (`clearEndedSessions`), so a finished
//     sidecar doesn't vanish mid-glance.

import { create } from 'zustand'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import {
  onAppHello,
  onChatHistoryChanged,
  onProjectsChanged,
  onSessionAddedApp,
  onSessionRemovedApp,
} from '@/stores/session-events'

/** Coalesce a burst of socket events into one refetch. */
export const ROSTER_DEBOUNCE_MS = 250

export type RosterRole = 'main' | 'sidecar' | 'worktree' | 'chat' | 'heartbeat'

const ROLES: ReadonlySet<string> = new Set(['main', 'sidecar', 'worktree', 'chat', 'heartbeat'])

/** One session (the roster contract's row, the fields the pane reads). */
export interface RosterRow {
  /** `k2 msg` address (`website/reviewer`), when it has a handle. */
  address: string | null
  handle: string | null
  role: RosterRole
  /** The harness (`claude`, `codex`, …). */
  cli: string | null
  preset: string | null
  /** The daemon's first-paint word: `working | waiting | idle | asleep`. */
  state: string
  /** Unix seconds. */
  lastActiveAt: number | null
  /** Its custom name, or `brief: <the brief's title>`. */
  title: string | null
  brief: string | null
  conversationId: string | null
  sessionId: string | null
  /** The v2 agent name (Primary: the project id; a tab: `tab-<pane group>`). */
  agentName: string
  paneGroupId: string | null
  worktree: string | null
  branch: string | null
  openedBy: string | null
  attached: boolean
  you: boolean
  /** The session's last known model, from servers that report it. */
  model?: string | null
}

export interface RosterEntry {
  loaded: boolean
  error: string | null
  rows: RosterRow[]
  /** Rows seen since the pane opened that have left the roster. */
  ended: RosterRow[]
  /** The roster's sidecar count and cap ("3 of 8 sidecars"). */
  sidecars: { live: number; cap: number } | null
}

interface RosterStoreState {
  byKey: Record<string, RosterEntry>
}

export const useSessionRosterStore = create<RosterStoreState>(() => ({ byKey: {} }))

const EMPTY: RosterEntry = Object.freeze({ loaded: false, error: null, rows: [], ended: [], sidecars: null }) as RosterEntry

export function rosterKey(scope: Pick<ServerScope, 'id'>, projectId: string): string {
  return `${scope.id}|${projectId}`
}

/** One workspace's roster (an empty, not-loaded entry before the first answer). */
export function rosterEntry(scope: Pick<ServerScope, 'id'>, projectId: string): RosterEntry {
  return useSessionRosterStore.getState().byKey[rosterKey(scope, projectId)] ?? EMPTY
}

/** React: one workspace's roster. */
export function useSessionRoster(scope: Pick<ServerScope, 'id'>, projectId: string | null): RosterEntry {
  return useSessionRosterStore((s) => (projectId ? s.byKey[rosterKey(scope, projectId)] ?? EMPTY : EMPTY))
}

// ── Parsing ──────────────────────────────────────────────────────────────

function str(v: unknown): string | null {
  return typeof v === 'string' && v !== '' ? v : null
}

function num(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null
}

export function parseRosterRow(raw: unknown): RosterRow | null {
  if (!raw || typeof raw !== 'object') return null
  const r = raw as Record<string, unknown>
  const role = typeof r.role === 'string' && ROLES.has(r.role) ? (r.role as RosterRole) : null
  const agentName = str(r.agentName)
  if (!role || !agentName) return null
  return {
    address: str(r.address),
    handle: str(r.handle),
    role,
    cli: str(r.cli),
    preset: str(r.preset),
    state: str(r.state) ?? 'idle',
    lastActiveAt: num(r.lastActiveAt),
    title: str(r.title),
    brief: str(r.brief),
    conversationId: str(r.conversationId),
    sessionId: str(r.sessionId),
    agentName,
    paneGroupId: str(r.paneGroupId),
    worktree: str(r.worktree),
    branch: str(r.branch),
    openedBy: str(r.openedBy),
    attached: r.attached === true,
    you: r.you === true,
    model: str(r.model),
  }
}

function parseSidecars(raw: unknown): RosterEntry['sidecars'] {
  if (!raw || typeof raw !== 'object') return null
  const s = raw as Record<string, unknown>
  const live = num(s.live)
  const cap = num(s.cap)
  return live === null || cap === null ? null : { live, cap }
}

// ── Fetching ─────────────────────────────────────────────────────────────

const seqs = new Map<string, number>()

function patch(key: string, next: Partial<RosterEntry>): void {
  useSessionRosterStore.setState((s) => ({ byKey: { ...s.byKey, [key]: { ...(s.byKey[key] ?? EMPTY), ...next } } }))
}

/** Ask the server for the workspace's live sessions now. A late answer never
 *  overwrites a newer one; a failure keeps the rows it had. */
export async function refreshSessionRoster(scope: ServerScope, projectId: string): Promise<void> {
  const key = rosterKey(scope, projectId)
  const seq = (seqs.get(key) ?? 0) + 1
  seqs.set(key, seq)
  let body: unknown
  try {
    body = await daemonCliGet(scope, 'sessions/roster', { workspace: projectId })
  } catch (err) {
    if (seqs.get(key) !== seq) return
    patch(key, { error: err instanceof Error ? err.message : String(err) })
    return
  }
  if (seqs.get(key) !== seq) return
  const b = (body ?? {}) as Record<string, unknown>
  const rows = (Array.isArray(b.sessions) ? b.sessions : []).map(parseRosterRow).filter((r): r is RosterRow => r !== null)
  const prev = useSessionRosterStore.getState().byKey[key] ?? EMPTY
  const live = new Set(rows.map((r) => r.agentName))
  const ended = new Map<string, RosterRow>()
  for (const r of [...prev.ended, ...(prev.loaded ? prev.rows : [])]) {
    if (!live.has(r.agentName) && r.role !== 'main') ended.set(r.agentName, r)
  }
  patch(key, { loaded: true, error: null, rows, ended: [...ended.values()], sidecars: parseSidecars(b.sidecars) })
}

/** The pane closed: forget the ended rows. */
export function clearEndedSessions(scope: Pick<ServerScope, 'id'>, projectId: string): void {
  const key = rosterKey(scope, projectId)
  const cur = useSessionRosterStore.getState().byKey[key]
  if (cur && cur.ended.length > 0) patch(key, { ended: [] })
}

/** Forget one ended row now (its menu's Remove). */
export function clearEndedSession(scope: Pick<ServerScope, 'id'>, projectId: string, agentName: string): void {
  const key = rosterKey(scope, projectId)
  const cur = useSessionRosterStore.getState().byKey[key]
  if (cur && cur.ended.some((r) => r.agentName === agentName)) patch(key, { ended: cur.ended.filter((r) => r.agentName !== agentName) })
}

// ── Event wiring (ref-counted per workspace) ─────────────────────────────

interface Attachment {
  count: number
  timer: ReturnType<typeof setTimeout> | null
  unsubs: Array<() => void>
}

const attachments = new Map<string, Attachment>()

function normPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/\/+$/, '')
}

function inWorkspace(eventPath: unknown, root: string): boolean {
  if (typeof eventPath !== 'string') return false
  const a = normPath(eventPath)
  const r = normPath(root)
  return r.length > 0 && (a === r || a.startsWith(`${r}/`))
}

/** Keep one workspace's roster fresh while something shows it: fetch now,
 *  then refetch on the socket's events. Returns the detach; the last detach
 *  stops listening. */
export function attachSessionRoster(scope: ServerScope, ws: { projectId: string; path: string }): () => void {
  const key = rosterKey(scope, ws.projectId)
  let a = attachments.get(key)
  if (a) {
    a.count += 1
  } else {
    const att: Attachment = { count: 1, timer: null, unsubs: [] }
    a = att
    attachments.set(key, att)
    const soon = (): void => {
      if (att.timer) clearTimeout(att.timer)
      att.timer = setTimeout(() => {
        att.timer = null
        void refreshSessionRoster(scope, ws.projectId)
      }, ROSTER_DEBOUNCE_MS)
    }
    att.unsubs.push(
      onSessionAddedApp(scope, (e) => {
        if (inWorkspace(e.workspace_path, ws.path)) soon()
      }),
      onSessionRemovedApp(scope, (e) => {
        if (inWorkspace(e.workspace_path, ws.path)) soon()
      }),
      onAppHello(scope, soon),
      onChatHistoryChanged(scope, soon),
      onProjectsChanged(scope, soon),
    )
    void refreshSessionRoster(scope, ws.projectId)
  }
  let done = false
  const att = a
  return () => {
    if (done) return
    done = true
    att.count -= 1
    if (att.count > 0) return
    if (att.timer) clearTimeout(att.timer)
    for (const u of att.unsubs) u()
    attachments.delete(key)
  }
}

/** Test seam: drop every entry, subscription and timer. */
export function __resetSessionRosterForTests(): void {
  for (const a of attachments.values()) {
    if (a.timer) clearTimeout(a.timer)
    for (const u of a.unsubs) u()
  }
  attachments.clear()
  seqs.clear()
  useSessionRosterStore.setState({ byKey: {} })
}
