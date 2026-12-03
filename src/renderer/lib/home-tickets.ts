// Home Tickets across servers — the pure part (prd-home-cross-server-
// projects-tickets-v1 §5.1, D3, D4; slice H3).
//
// Home Tickets shows the open tickets assigned to you on every server you're
// connected to, in one list. Each server answers for itself, with your
// sign-in there (`fetchMyTickets`); the client merges. Nothing here reads a
// token or a name: who "you" are is each server's answer.
//
// This module holds what can be decided without a network: how a failure
// reads (which per-server state), which rows go in which group, the order,
// the dedupe of one server reached twice, the badge's sum and its tooltip.

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { ServerRemovedError } from '@/kessel/server-scope'
import { NoTicketIdentityError, type FeedbackListRow, type FeedbackStatus } from '@/components/Feedback/feedback-api'

/** Where one server stands in Home Tickets.
 *  - checking: the first read is in flight;
 *  - live: its rows are current;
 *  - offline: refused, timed out or unreachable (the last rows stay, dimmed);
 *  - sign-in: no saved sign-in, or it was refused;
 *  - no-access: the sign-in there is below Member (or names no one);
 *  - update-needed: the server has no `tickets-list-all`;
 *  - removed: the saved server was deleted (its rows drop at once);
 *  - same-as: the same daemon as an earlier server in the list (shown once). */
export type HomeServerState =
  | 'checking'
  | 'live'
  | 'offline'
  | 'sign-in'
  | 'no-access'
  | 'update-needed'
  | 'removed'
  | 'same-as'

/** A ticket row with the server it lives on. `rowKey` is unique across
 *  servers (`<hostKey>|<ticket id>`). */
export interface HomeTicketRow extends FeedbackListRow {
  hostKey: string
  serverLabel: string
  rowKey: string
}

export interface HomeTicketServer {
  hostKey: string
  label: string
  state: HomeServerState
  /** Rows from the last good read (kept while offline). */
  rows: HomeTicketRow[]
  /** When the rows were read (ms), or null before the first good read. */
  fetchedAt: number | null
  /** "Waiting on you" count from its last good read, or null. */
  count: number | null
  /** Why the state isn't live (for a tooltip), or null. */
  detail: string | null
  /** For `same-as`: the host key it duplicates. */
  sameAs?: string
}

/** Per-server deadline for one read (D1). */
export const HOME_TICKETS_DEADLINE_MS = 5_000
/** How many servers are asked at once (D1). */
export const HOME_TICKETS_CONCURRENCY = 6
/** Servers past this many get no live socket; they are polled (§5.1). */
export const HOME_TICKETS_LIVE_SOCKETS = 10
/** The poll for servers without a socket, and for the badge (§5.1). */
export const HOME_TICKETS_POLL_MS = 30_000

/** The row key for a ticket on a server. */
export function homeTicketKey(hostKey: string, id: string): string {
  return `${hostKey}|${id}`
}

/** Tag a server's rows. */
export function tagRows(hostKey: string, serverLabel: string, rows: readonly FeedbackListRow[]): HomeTicketRow[] {
  return rows.map((r) => ({ ...r, hostKey, serverLabel, rowKey: homeTicketKey(hostKey, r.id) }))
}

/** What a failed read means for that server. A sign-in refusal (401, or the
 *  daemon's 403 "invalid or missing auth token") is Sign in; any other 403
 *  (a role refusal) is No access; a 404 on the route is an older server;
 *  everything else (network, timeout, 5xx, recovering) is Offline. Never a
 *  fallback to another server or to an empty "live" list. */
export function classifyTicketsError(err: unknown): { state: HomeServerState; detail: string } {
  const detail = err instanceof Error ? err.message : String(err)
  if (err instanceof ServerRemovedError) return { state: 'removed', detail }
  if (err instanceof NoTicketIdentityError) return { state: 'no-access', detail }
  if (err instanceof DaemonHttpError) {
    if (err.status === 401) return { state: 'sign-in', detail }
    if (err.status === 403) {
      return /invalid or missing (?:auth )?token/i.test(detail) ? { state: 'sign-in', detail } : { state: 'no-access', detail }
    }
    if (err.status === 404) return { state: 'update-needed', detail }
    return { state: 'offline', detail }
  }
  // A timeout (`CliTimeoutError`, `HomeTicketsTimeoutError`), a server
  // being revived (`RecoveringError`), a network failure: offline.
  return { state: 'offline', detail }
}

export type HomeTicketGroup = 'waiting' | 'answered' | 'closed'

/** Which group a status goes in: Waiting on you (waiting, needs
 *  discussion), Answered (the agent's turn), or Closed (resolved,
 *  dismissed, planned; shown only with "Show closed"). */
export function homeTicketGroup(status: FeedbackStatus): HomeTicketGroup {
  if (status === 'waiting' || status === 'needs_discussion') return 'waiting'
  if (status === 'answered') return 'answered'
  return 'closed'
}

/** Newest `updatedAt` first; a tie by server label, then ticket id (stable). */
export function compareHomeTickets(a: HomeTicketRow, b: HomeTicketRow): number {
  if (b.updatedAt !== a.updatedAt) return b.updatedAt - a.updatedAt
  const byServer = a.serverLabel.localeCompare(b.serverLabel)
  if (byServer !== 0) return byServer
  return a.id.localeCompare(b.id)
}

export interface HomeTicketGroups {
  waiting: HomeTicketRow[]
  answered: HomeTicketRow[]
  closed: HomeTicketRow[]
}

/** Merge every server's rows, in `order` (the first server to show a ticket
 *  keeps it: one daemon reached by two addresses shows each ticket once).
 *  A removed or same-as server adds nothing. Grouped and sorted. */
export function mergeHomeTickets(servers: Readonly<Record<string, HomeTicketServer>>, order: readonly string[]): HomeTicketGroups {
  const seen = new Set<string>()
  const out: HomeTicketGroups = { waiting: [], answered: [], closed: [] }
  for (const key of order) {
    const s = servers[key]
    if (!s || s.state === 'removed' || s.state === 'same-as') continue
    for (const row of s.rows) {
      if (seen.has(row.id)) continue
      seen.add(row.id)
      out[homeTicketGroup(row.status)].push(row)
    }
  }
  out.waiting.sort(compareHomeTickets)
  out.answered.sort(compareHomeTickets)
  out.closed.sort(compareHomeTickets)
  return out
}

/** Host keys that are the same server as an earlier key in `order`, by the
 *  server's stable id (`/boot-status` `serverId`), else by `instanceId`.
 *  Returns `hostKey → the earlier hostKey`. */
export function sameServerKeys(
  order: readonly string[],
  idOf: (hostKey: string) => { serverId: string | null; instanceId: string | null },
): Record<string, string> {
  const firstBy = new Map<string, string>()
  const out: Record<string, string> = {}
  for (const key of order) {
    const { serverId, instanceId } = idOf(key)
    const ids = [serverId ? `s:${serverId}` : null, instanceId ? `i:${instanceId}` : null].filter((x): x is string => x !== null)
    const earlier = ids.map((id) => firstBy.get(id)).find((k) => k !== undefined && k !== key)
    if (earlier) {
      out[key] = earlier
      continue
    }
    for (const id of ids) if (!firstBy.has(id)) firstBy.set(id, key)
  }
  return out
}

/** Does more than one server show in the list (then rows carry a server tag)? */
export function showServerTags(servers: Readonly<Record<string, HomeTicketServer>>): boolean {
  let n = 0
  for (const s of Object.values(servers)) {
    if (s.state === 'removed' || s.state === 'same-as') continue
    n++
  }
  return n > 1
}

export interface HomeTicketsBadge {
  /** The sum of known counts, or '?' when no server's count is known. */
  badge: number | '?'
  /** Some server's count is old or unknown (offline, checking). Never 0 for
   *  a server that can't answer: its last count stays, marked stale. */
  stale: boolean
  /** "3 on This computer, 2 on host, 1 offline (as of 3 min ago)". */
  title: string
}

function agoText(ms: number): string {
  const min = Math.round(ms / 60_000)
  if (min < 1) return 'just now'
  if (min < 60) return `${min} min ago`
  const h = Math.round(min / 60)
  return `${h} h ago`
}

/** The Home Tickets tab's badge: each server's own "waiting on you" count,
 *  summed. A server that can't answer keeps its last count (stale), and
 *  one never read counts as unknown, never 0. Sign-in, no-access,
 *  update-needed, removed and same-as servers aren't counted. */
export function homeTicketsBadge(
  servers: Readonly<Record<string, HomeTicketServer>>,
  order: readonly string[],
  now: number,
): HomeTicketsBadge {
  let sum = 0
  let known = 0
  let stale = false
  const parts: string[] = []
  for (const key of order) {
    const s = servers[key]
    if (!s) continue
    switch (s.state) {
      case 'live':
        if (s.count === null) {
          stale = true
          parts.push(`? on ${s.label}`)
        } else {
          sum += s.count
          known++
          parts.push(`${s.count} on ${s.label}`)
        }
        break
      case 'offline':
      case 'checking':
        stale = true
        if (s.count !== null) {
          sum += s.count
          known++
          const when = s.fetchedAt !== null ? `, as of ${agoText(now - s.fetchedAt)}` : ''
          parts.push(`${s.count} on ${s.label} (${s.state === 'offline' ? 'offline' : 'checking'}${when})`)
        } else {
          parts.push(`${s.label} ${s.state === 'offline' ? 'offline' : 'checking'}`)
        }
        break
      case 'sign-in':
        parts.push(`sign in to ${s.label}`)
        break
      case 'no-access':
        parts.push(`no access on ${s.label}`)
        break
      case 'update-needed':
        parts.push(`${s.label} needs an update`)
        break
      default:
        break
    }
  }
  return { badge: known === 0 ? '?' : sum, stale, title: parts.join(', ') }
}

/** Waiting-on-you count from a server's rows (an older server without the
 *  badge's `me=1`): the same statuses the badge counts, on a workspace
 *  that is still there. */
export function waitingCountFromRows(rows: readonly FeedbackListRow[]): number {
  return rows.filter((r) => r.linked && (r.status === 'waiting' || r.status === 'needs_discussion')).length
}

/** Run `fn` over `items`, at most `limit` at a time. */
export async function runLimited<T>(items: readonly T[], limit: number, fn: (item: T) => Promise<void>): Promise<void> {
  let next = 0
  const worker = async (): Promise<void> => {
    while (next < items.length) {
      const item = items[next++]
      await fn(item)
    }
  }
  await Promise.all(Array.from({ length: Math.max(1, Math.min(limit, items.length)) }, worker))
}

/** One server didn't answer in time. */
export class HomeTicketsTimeoutError extends Error {
  constructor(route: string, ms: number) {
    super(`no answer from the server in ${Math.round(ms / 1000)} s (${route})`)
    this.name = 'HomeTicketsTimeoutError'
  }
}

/** A deadline for one server's read: rejects with `HomeTicketsTimeoutError`
 *  after `ms` and aborts the request. */
export async function withDeadline<T>(ms: number, route: string, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const ac = new AbortController()
  let timer: ReturnType<typeof setTimeout> | null = null
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      ac.abort()
      reject(new HomeTicketsTimeoutError(route, ms))
    }, ms)
  })
  try {
    return await Promise.race([run(ac.signal), timeout])
  } finally {
    if (timer !== null) clearTimeout(timer)
  }
}
