// The Sessions pane's rows, from three sources:
//
//   - the roster (`stores/session-roster.ts`): who is in the workspace, their
//     role, CLI, title and addresses;
//   - the activity view (`stores/activity.ts`), by the row's agent name: what
//     each one is doing now. The roster's own state word only paints until
//     the activity view has a row;
//   - the unread store, by the row's Thread conversation: its unread count
//     and any choice card waiting on the person ("Needs you").
//
// Groups: Primary (the workspace's canonical session) first; then Sidecars,
// which holds `sidecar` rows and `chat` rows (an agent a person launched from
// the + menu is a sidecar to them); then Other (`worktree` and `heartbeat`),
// shown collapsed. `api` sessions are never listed. Within a group the
// roster's order (last activity first) is kept, and ended rows go last.

import { agentUnseenOutcome, rowForAgentName, type ScopeActivity } from '@/stores/activity'
import type { RosterRole, RosterRow } from '@/stores/session-roster'
import type { UnreadEntry } from '@/stores/unread'
import { harnessLabel } from '@/lib/pinned-harness'

export type SessionState = 'working' | 'needs-you' | 'idle' | 'asleep' | 'ended'
export type SessionKind = 'primary' | 'sidecar' | 'other'

export interface SessionItem {
  /** Stable key: the v2 agent name. */
  agentName: string
  kind: SessionKind
  role: RosterRole
  /** "Primary", else the session's handle (its label), else its CLI. */
  name: string
  address: string | null
  handle: string | null
  state: SessionState
  /** "Working", "Needs you", "Idle 12m", "Asleep", "Ended". */
  stateText: string
  /** How long it has been working (shown beside line 2), or null. */
  age: string | null
  /** Line 2: "Claude · Opus 5.5", "Codex", or "Claude · <branch>". */
  detail: string
  /** Line 3: the brief's title or the session's name; null when it has none. */
  line3: string | null
  unread: number
  unreadMuted: boolean
  unseen: 'done' | 'failed' | null
  cli: string | null
  model: string | null
  paneGroupId: string | null
  conversationId: string | null
  sessionId: string | null
}

export interface SessionsModel {
  primary: SessionItem | null
  sidecars: SessionItem[]
  other: SessionItem[]
  /** Every listed row in display order. */
  all: SessionItem[]
  /** "3 of 8 sidecars", or null when the server gave no count. */
  footer: string | null
  needsYou: number
  working: number
}

export interface SessionsModelInput {
  rows: readonly RosterRow[]
  ended: readonly RosterRow[]
  sidecars: { live: number; cap: number } | null
  activity: Pick<ScopeActivity, 'rows' | 'unseenDone'>
  /** The Thread conversation's read state (null: nothing unread). */
  unread: (conversationId: string) => UnreadEntry | null
  nowMs: number
}

/** "<1m", "3m", "2h", "3d". */
export function shortAge(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60_000)
  if (m < 1) return '<1m'
  if (m < 60) return `${m}m`
  const h = Math.floor(m / 60)
  if (h < 24) return `${h}h`
  return `${Math.floor(h / 24)}d`
}

/** Seconds or milliseconds → milliseconds (the daemon writes both). */
function toMs(t: number | null | undefined): number | null {
  if (typeof t !== 'number' || !Number.isFinite(t) || t <= 0) return null
  return t > 100_000_000_000 ? t : t * 1000
}

const LISTED: ReadonlySet<string> = new Set(['main', 'sidecar', 'chat', 'worktree', 'heartbeat'])

function kindOf(role: RosterRole): SessionKind {
  if (role === 'main') return 'primary'
  if (role === 'sidecar' || role === 'chat') return 'sidecar'
  return 'other'
}

function line3Of(row: RosterRow): string | null {
  const t = row.title?.trim()
  if (!t) return null
  const brief = /^brief:\s*/i
  return brief.test(t) ? t.replace(brief, '') || null : t
}

function item(row: RosterRow, input: SessionsModelInput, ended: boolean): SessionItem {
  const live = ended ? null : rowForAgentName(input.activity, row.agentName)
  const read = row.conversationId ? input.unread(row.conversationId) : null
  const waitingCard = (read?.waiting ?? 0) > 0
  let state: SessionState
  if (ended) state = 'ended'
  else if (live) {
    state =
      live.display === 'waiting' || waitingCard
        ? 'needs-you'
        : live.display === 'working' || live.display === 'monitoring'
          ? 'working'
          : 'idle'
  } else if (waitingCard || row.state === 'waiting') state = 'needs-you'
  else if (row.state === 'working') state = 'working'
  else if (row.state === 'asleep') state = 'asleep'
  else state = 'idle'

  const since = toMs(live ? live.turnStartedAt ?? live.lead.since : null)
  const lastActive = toMs(live?.evidenceAt ?? null) ?? toMs(row.lastActiveAt)
  const age = state === 'working' && since !== null ? shortAge(input.nowMs - since) : null
  const stateText =
    state === 'needs-you'
      ? 'Needs you'
      : state === 'working'
        ? 'Working'
        : state === 'ended'
          ? 'Ended'
          : state === 'asleep'
            ? 'Asleep'
            : lastActive !== null
              ? `Idle ${shortAge(input.nowMs - lastActive)}`
              : 'Idle'

  const cliLabel = row.cli ? harnessLabel(row.cli) : row.preset ? harnessLabel(row.preset) : ''
  const second = row.role === 'worktree' ? row.branch : row.model
  const detail = [cliLabel, second ?? ''].filter((s) => s !== '').join(' · ')
  const kind = kindOf(row.role)
  return {
    agentName: row.agentName,
    kind,
    role: row.role,
    name: kind === 'primary' ? 'Primary' : row.handle ?? (cliLabel || row.agentName),
    address: row.address,
    handle: row.handle,
    state,
    stateText,
    age,
    detail,
    line3: line3Of(row),
    unread: read?.unread ?? 0,
    unreadMuted: read?.muted ?? false,
    unseen: ended ? null : agentUnseenOutcome(input.activity, row.agentName, row.sessionId),
    cli: row.cli,
    model: row.model ?? null,
    paneGroupId: row.paneGroupId,
    conversationId: row.conversationId,
    sessionId: row.sessionId,
  }
}

export function buildSessionsModel(input: SessionsModelInput): SessionsModel {
  let primary: SessionItem | null = null
  const sidecars: SessionItem[] = []
  const other: SessionItem[] = []
  const place = (it: SessionItem): void => {
    if (it.kind === 'primary') primary ??= it
    else if (it.kind === 'sidecar') sidecars.push(it)
    else other.push(it)
  }
  const seen = new Set<string>()
  for (const r of input.rows) {
    if (seen.has(r.agentName) || !LISTED.has(r.role)) continue
    seen.add(r.agentName)
    place(item(r, input, false))
  }
  for (const r of input.ended) {
    if (seen.has(r.agentName) || !LISTED.has(r.role)) continue
    seen.add(r.agentName)
    place(item(r, input, true))
  }
  const all = [...(primary ? [primary] : []), ...sidecars, ...other]
  return {
    primary,
    sidecars,
    other,
    all,
    footer: input.sidecars ? `${input.sidecars.live} of ${input.sidecars.cap} sidecars` : null,
    needsYou: all.filter((s) => s.state === 'needs-you').length,
    working: all.filter((s) => s.state === 'working').length,
  }
}
