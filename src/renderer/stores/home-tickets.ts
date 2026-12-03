// Home Tickets across servers — the engine (prd-home-cross-server-projects-
// tickets-v1 §5.1, D1, D4; slice H3).
//
// Asks every connected server (this computer, then each saved server you
// can open) for the tickets assigned to you there, with your sign-in there,
// at most 6 servers at a time and 5 s each, and keeps one entry per server:
// its state, its rows from the last good read, its "waiting on you" count.
// The page merges the entries (`lib/home-tickets.ts`); the Home bar's
// Tickets badge sums the counts.
//
// Two users:
//   - the Home Tickets page (`acquire('page')`): lists and counts, live on
//     each server's event bus for the first 10 servers, polled every 30 s
//     past those;
//   - the Home bar's badge (`acquire('badge')`): counts only, polled every
//     30 s, and re-read on a server's ticket event.
// Nothing runs while neither holds it. The merged list is memory only: it is
// dropped on release, and a saved server's removal drops its rows at once.
//
// Daemon-first: nothing here is a loop a headless server needs. Each server
// still stores, notifies, pushes and wakes on its own; this is a view of
// what each one says (D1).

import { createStore, type StoreApi } from 'zustand/vanilla'
import type { ServerScope } from '@/kessel/server-scope'
import type { FeedbackListRow } from '@/components/Feedback/feedback-api'
import {
  HOME_TICKETS_CONCURRENCY,
  HOME_TICKETS_DEADLINE_MS,
  HOME_TICKETS_LIVE_SOCKETS,
  HOME_TICKETS_POLL_MS,
  classifyTicketsError,
  runLimited,
  sameServerKeys,
  tagRows,
  waitingCountFromRows,
  withDeadline,
  type HomeServerState,
  type HomeTicketServer,
} from '@/lib/home-tickets'

export interface HomeTicketsServerRef {
  hostKey: string
  label: string
}

export interface HomeTicketsDeps {
  /** The connected servers right now, in order (this computer first). */
  servers(): HomeTicketsServerRef[]
  /** Before reading a server: its reach, sign-in, role and features (the
   *  connection pool's check). A state means "don't read it now". */
  prepare(hostKey: string): Promise<{ state: HomeServerState; detail: string } | null>
  /** The server's stable ids, for "same server by two addresses". */
  identity(hostKey: string): { serverId: string | null; instanceId: string | null }
  /** The Home Tickets scope for that server (its own sign-in, the Home
   *  ticket allowlist). */
  scopeFor(hostKey: string): ServerScope
  fetchMine(scope: ServerScope, opts: { all: boolean; signal: AbortSignal }): Promise<{ rows: FeedbackListRow[] }>
  /** The server's own "waiting on you" count, or null when it can't count
   *  per login (the rows are counted instead). */
  fetchCount(scope: ServerScope, signal: AbortSignal): Promise<number | null>
  /** That server's ticket events. */
  subscribe(hostKey: string, fn: () => void): () => void
  now(): number
  setInterval(fn: () => void, ms: number): unknown
  clearInterval(handle: unknown): void
}

export interface HomeTicketsState {
  servers: Record<string, HomeTicketServer>
  /** Host keys in list order. */
  order: string[]
  /** Resolved and dismissed tickets too. */
  showClosed: boolean
  /** Bumped by every ticket event on any server: the open ticket refetches. */
  revision: number
  /** A page holds the engine (lists are read, not only counts). */
  lists: boolean
}

export type HomeTicketsHold = 'page' | 'badge'

export interface HomeTicketsEngine {
  readonly store: StoreApi<HomeTicketsState>
  /** Start (or join) reading; returns the release. */
  acquire(kind: HomeTicketsHold): () => void
  /** Read every server again now (or one). */
  refresh(only?: string): Promise<void>
  setShowClosed(on: boolean): Promise<void>
}

function emptyServer(ref: HomeTicketsServerRef): HomeTicketServer {
  return { hostKey: ref.hostKey, label: ref.label, state: 'checking', rows: [], fetchedAt: null, count: null, detail: null }
}

/** States whose rows are dropped (a sign-in or access problem shows no
 *  tickets; an offline server keeps its last rows, dimmed). */
function dropsRows(state: HomeServerState): boolean {
  return state !== 'offline' && state !== 'checking' && state !== 'live'
}

export function createHomeTicketsEngine(deps: HomeTicketsDeps): HomeTicketsEngine {
  const store = createStore<HomeTicketsState>(() => ({ servers: {}, order: [], showClosed: false, revision: 0, lists: false }))
  const holds: Record<HomeTicketsHold, number> = { page: 0, badge: 0 }
  /** Per-server read generation: a late answer never overwrites a newer one. */
  const gen = new Map<string, number>()
  let poll: unknown = null
  const subs = new Map<string, () => void>()

  const patch = (key: string, next: Partial<HomeTicketServer>): void => {
    store.setState((s) => {
      const cur = s.servers[key]
      if (!cur) return s
      return { servers: { ...s.servers, [key]: { ...cur, ...next } } }
    })
  }

  /** Sync the entries with the saved servers: a removed one drops now. */
  const syncServers = (): HomeTicketsServerRef[] => {
    const refs = deps.servers()
    const keys = refs.map((r) => r.hostKey)
    store.setState((s) => {
      const servers: Record<string, HomeTicketServer> = {}
      for (const ref of refs) {
        const cur = s.servers[ref.hostKey]
        servers[ref.hostKey] = cur ? { ...cur, label: ref.label } : emptyServer(ref)
      }
      return { servers, order: keys }
    })
    for (const [key, off] of subs) {
      if (!keys.includes(key)) {
        off()
        subs.delete(key)
      }
    }
    return refs
  }

  const settle = (key: string, g: number, next: Partial<HomeTicketServer>): void => {
    if (gen.get(key) !== g) return
    patch(key, next)
  }

  const fail = (key: string, g: number, err: unknown): void => {
    const { state, detail } = classifyTicketsError(err)
    if (state === 'offline') settle(key, g, { state, detail })
    else settle(key, g, { state, detail, rows: [], count: null, fetchedAt: null })
  }

  const readOne = async (ref: HomeTicketsServerRef, g: number): Promise<void> => {
    const key = ref.hostKey
    const lists = store.getState().lists
    const all = store.getState().showClosed
    const scope = deps.scopeFor(key)
    try {
      let rows: FeedbackListRow[] | null = null
      if (lists) {
        rows = (await withDeadline(HOME_TICKETS_DEADLINE_MS, 'feedback/list-all', (signal) => deps.fetchMine(scope, { all, signal }))).rows
      }
      let count = await withDeadline(HOME_TICKETS_DEADLINE_MS, 'feedback/waiting-count', (signal) => deps.fetchCount(scope, signal))
      if (count === null) {
        // No per-login count on that server: count your own rows.
        if (rows === null) {
          rows = (await withDeadline(HOME_TICKETS_DEADLINE_MS, 'feedback/list-all', (signal) => deps.fetchMine(scope, { all: false, signal }))).rows
          count = waitingCountFromRows(rows)
          rows = null
        } else {
          count = waitingCountFromRows(rows)
        }
      }
      const next: Partial<HomeTicketServer> = { state: 'live', detail: null, count, fetchedAt: deps.now() }
      if (rows !== null) next.rows = tagRows(key, ref.label, rows)
      settle(key, g, next)
    } catch (err) {
      fail(key, g, err)
    }
  }

  const refresh = async (only?: string): Promise<void> => {
    const refs = syncServers().filter((r) => only === undefined || r.hostKey === only)
    const gens = new Map<string, number>()
    for (const ref of refs) {
      const g = (gen.get(ref.hostKey) ?? 0) + 1
      gen.set(ref.hostKey, g)
      gens.set(ref.hostKey, g)
    }
    // 1. Reach, sign-in, role and features for each server.
    const ready: HomeTicketsServerRef[] = []
    await runLimited(refs, HOME_TICKETS_CONCURRENCY, async (ref) => {
      const g = gens.get(ref.hostKey) as number
      try {
        const pre = await withDeadline(HOME_TICKETS_DEADLINE_MS, 'boot-status', () => deps.prepare(ref.hostKey))
        if (pre) {
          if (dropsRows(pre.state)) settle(ref.hostKey, g, { state: pre.state, detail: pre.detail, rows: [], count: null, fetchedAt: null })
          else settle(ref.hostKey, g, { state: pre.state, detail: pre.detail })
          return
        }
        ready.push(ref)
      } catch (err) {
        fail(ref.hostKey, g, err)
      }
    })
    // 2. One daemon by two addresses: the earlier one in the list answers.
    const order = store.getState().order
    const same = sameServerKeys(order, deps.identity)
    const toRead = ready.filter((ref) => {
      const earlier = same[ref.hostKey]
      if (!earlier) return true
      const label = store.getState().servers[earlier]?.label ?? earlier
      settle(ref.hostKey, gens.get(ref.hostKey) as number, {
        state: 'same-as',
        sameAs: earlier,
        detail: `the same server as ${label}`,
        rows: [],
        count: null,
        fetchedAt: null,
      })
      return false
    })
    // 3. Your tickets and your count on each.
    await runLimited(toRead, HOME_TICKETS_CONCURRENCY, (ref) => readOne(ref, gens.get(ref.hostKey) as number))
  }

  const resubscribe = (): void => {
    // Only a server that answered with your login there gets a socket (a
    // sign-in, no-access, key-only, offline or same-as one gets none).
    const keys = store
      .getState()
      .order.filter((k) => store.getState().servers[k]?.state === 'live')
      .slice(0, HOME_TICKETS_LIVE_SOCKETS)
    for (const [key, off] of subs) {
      if (!keys.includes(key)) {
        off()
        subs.delete(key)
      }
    }
    for (const key of keys) {
      if (subs.has(key)) continue
      subs.set(
        key,
        deps.subscribe(key, () => {
          store.setState((s) => ({ revision: s.revision + 1 }))
          void refresh(key)
        }),
      )
    }
  }

  // Any server's state changing (one server's own refresh, a socket's
  // nudge, a retry) closes or opens its socket at once, not only after the
  // next full refresh.
  store.subscribe((s, prev) => {
    if (poll === null) return
    if (s.servers !== prev.servers || s.order !== prev.order) resubscribe()
  })

  const tick = (): void => {
    // Servers with a socket follow it; the rest (and every count while only
    // the badge holds the engine) are read on the poll.
    void refresh().then(resubscribe)
  }

  const start = (): void => {
    store.setState({ lists: holds.page > 0 })
    void refresh().then(resubscribe)
    if (poll === null) poll = deps.setInterval(tick, HOME_TICKETS_POLL_MS)
  }

  const stop = (): void => {
    if (poll !== null) deps.clearInterval(poll)
    poll = null
    for (const off of subs.values()) off()
    subs.clear()
    gen.clear()
    // Memory only: nothing stays once no one holds it.
    store.setState({ servers: {}, order: [], lists: false })
  }

  return {
    store,
    acquire(kind) {
      const before = holds.page + holds.badge
      const pageBefore = holds.page
      holds[kind]++
      if (before === 0 || (kind === 'page' && pageBefore === 0)) start()
      let released = false
      return () => {
        if (released) return
        released = true
        holds[kind]--
        if (holds.page + holds.badge === 0) stop()
        else if (kind === 'page' && holds.page === 0) {
          // Back to counts only: drop the rows.
          store.setState((s) => ({
            lists: false,
            servers: Object.fromEntries(Object.entries(s.servers).map(([k, v]) => [k, { ...v, rows: [] }])),
          }))
        }
      }
    },
    refresh,
    async setShowClosed(on) {
      if (store.getState().showClosed === on) return
      store.setState({ showClosed: on })
      if (store.getState().lists) await refresh()
    },
  }
}
