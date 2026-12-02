// Which agents each inbox wakes, read for many inboxes at once.
//
// Every open inbox panel asks `loadInboxWatchers(address)`. Asks made in the
// same tick (several panels mounting, or a mail event reaching every open
// panel) are gathered into one `fetchWatchersBatch` call.
//
// `fetchWatchersBatch` is the one seam for a batch route: while the server
// has none it reads each address on its own (`GET /cli/mail/watch/inbox`),
// exactly as before. When the server reports the batch route, it makes one
// `GET /cli/mail/watch/inbox/batch?addresses=a,b,c` per chunk instead, and
// falls back to the per-address reads if that route is missing or fails.

import { primaryScope } from '@/kessel/server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { perfCount } from '@/lib/perf/perf-count'
import { fetchInboxWatchers, type InboxWatcher } from './mail-watch-api'

export type WatchersResult = { agents: InboxWatcher[] } | { error: unknown }

/** Most addresses in one batch request. */
export const WATCHERS_BATCH_MAX = 100

/** Does the window's server answer the batch route? False until the daemon
 *  ships it and reports it in `/boot-status` features; then this becomes
 *  `primaryScope().serverSupports('<its feature key>')`. */
let batchRouteReady = (): boolean => false
/** Servers whose batch route answered 404 or 501 this session. */
const batchMissing = new Set<string>()

/** For tests: pretend the server has (or lacks) the batch route. */
export function setWatchersBatchReadyForTests(ready: (() => boolean) | null): void {
  batchRouteReady = ready ?? (() => false)
  batchMissing.clear()
}

async function perAddress(addresses: readonly string[]): Promise<Map<string, WatchersResult>> {
  const out = new Map<string, WatchersResult>()
  await Promise.all(
    addresses.map(async (a) => {
      perfCount('addresses.watchersRequest')
      try {
        out.set(a, await fetchInboxWatchers(a))
      } catch (error) {
        out.set(a, { error })
      }
    }),
  )
  return out
}

async function batchChunk(addresses: readonly string[]): Promise<Map<string, WatchersResult>> {
  perfCount('addresses.watchersRequest')
  const res = await daemonCliGet<{ inboxes: { address: string; agents: InboxWatcher[] }[] }>(
    primaryScope(),
    'mail/watch/inbox/batch',
    { addresses: addresses.join(',') },
  )
  const out = new Map<string, WatchersResult>()
  for (const i of res.inboxes ?? []) out.set(i.address, { agents: i.agents ?? [] })
  // An address the reply left out is one this login can't see: the same
  // answer the per-address route gives for it.
  for (const a of addresses) if (!out.has(a)) out.set(a, { error: new Error(`no address '${a}'`) })
  return out
}

/** The watchers of each address: one batch request per chunk when the
 *  server has the route, else one request per address. Never throws; each
 *  address carries its own agents or its own error. */
export async function fetchWatchersBatch(addresses: readonly string[]): Promise<Map<string, WatchersResult>> {
  const unique = [...new Set(addresses)]
  const host = primaryScope().hostKey
  if (unique.length === 0) return new Map()
  if (!batchRouteReady() || batchMissing.has(host)) return perAddress(unique)
  const out = new Map<string, WatchersResult>()
  for (let i = 0; i < unique.length; i += WATCHERS_BATCH_MAX) {
    const chunk = unique.slice(i, i + WATCHERS_BATCH_MAX)
    try {
      for (const [a, r] of await batchChunk(chunk)) out.set(a, r)
    } catch (e) {
      if (e instanceof DaemonHttpError && (e.status === 404 || e.status === 501)) batchMissing.add(host)
      for (const [a, r] of await perAddress(chunk)) out.set(a, r)
    }
  }
  return out
}

// ── Gathering asks made in the same tick ────────────────────────────────

type Waiter = { resolve: (v: { agents: InboxWatcher[] }) => void; reject: (e: unknown) => void }
let queued = new Map<string, Waiter[]>()
let flushTimer: ReturnType<typeof setTimeout> | null = null

function flush(): void {
  const batch = queued
  queued = new Map()
  flushTimer = null
  void fetchWatchersBatch([...batch.keys()]).then((results) => {
    for (const [address, waiters] of batch) {
      const r = results.get(address)
      for (const w of waiters) {
        if (r && 'agents' in r) w.resolve(r)
        else w.reject(r ? r.error : new Error(`no address '${address}'`))
      }
    }
  })
}

/** One address's watchers, read together with every other ask this tick. */
export function loadInboxWatchers(address: string): Promise<{ agents: InboxWatcher[] }> {
  return new Promise((resolve, reject) => {
    const list = queued.get(address) ?? []
    list.push({ resolve, reject })
    queued.set(address, list)
    if (flushTimer === null) flushTimer = setTimeout(flush, 0)
  })
}
