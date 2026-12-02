// Inbox watchers for many inboxes: per-address reads while the server has no
// batch route; one request per chunk once it does; back to per-address reads
// when that route is missing; and asks made in the same tick share one read.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliGet: vi.fn(), fetchInboxWatchers: vi.fn() }))

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: (...a: unknown[]) => h.daemonCliGet(...a) }))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => ({ hostKey: 'local' }) }))
vi.mock('./mail-watch-api', () => ({ fetchInboxWatchers: (...a: unknown[]) => h.fetchInboxWatchers(...a) }))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { fetchWatchersBatch, loadInboxWatchers, setWatchersBatchReadyForTests } from './inbox-watchers-batch'

const agent = { workspace: 'ops', projectId: 'p1', wake: 'vip', watching: true }

beforeEach(() => {
  h.daemonCliGet.mockReset()
  h.fetchInboxWatchers.mockReset()
  h.fetchInboxWatchers.mockImplementation(async (a: string) => ({ address: a, agents: [agent] }))
  h.daemonCliGet.mockImplementation(async (_s: unknown, _r: string, p: { addresses: string }) => ({
    inboxes: p.addresses.split(',').filter((a) => a !== 'hidden@x.test').map((address) => ({ address, agents: [agent] })),
  }))
})
afterEach(() => setWatchersBatchReadyForTests(null))

describe('fetchWatchersBatch', () => {
  it('reads each address on its own while the server has no batch route', async () => {
    const out = await fetchWatchersBatch(['a@x.test', 'b@x.test', 'a@x.test'])
    expect(h.daemonCliGet).not.toHaveBeenCalled()
    expect(h.fetchInboxWatchers.mock.calls.map((c) => c[0])).toEqual(['a@x.test', 'b@x.test'])
    expect(out.get('b@x.test')).toEqual({ address: 'b@x.test', agents: [agent] })
  })

  it('makes one request per 100 addresses once the server has it', async () => {
    setWatchersBatchReadyForTests(() => true)
    const many = Array.from({ length: 250 }, (_, i) => `a${i}@x.test`)
    const out = await fetchWatchersBatch([...many, 'hidden@x.test'])
    expect(h.daemonCliGet).toHaveBeenCalledTimes(3)
    expect(h.daemonCliGet.mock.calls[0][1]).toBe('mail/watch/inbox/batch')
    expect(h.daemonCliGet.mock.calls[0][2].addresses.split(',')).toHaveLength(100)
    expect(h.fetchInboxWatchers).not.toHaveBeenCalled()
    expect(out.get('a7@x.test')).toEqual({ agents: [agent] })
    // An address the reply leaves out is one this login can't see.
    expect('error' in out.get('hidden@x.test')!).toBe(true)
  })

  it('falls back to per-address reads when the route is missing, and stops asking it', async () => {
    setWatchersBatchReadyForTests(() => true)
    h.daemonCliGet.mockRejectedValue(new DaemonHttpError('not found', 404, 'not_found'))
    const out = await fetchWatchersBatch(['a@x.test', 'b@x.test'])
    expect(h.daemonCliGet).toHaveBeenCalledTimes(1)
    expect(h.fetchInboxWatchers).toHaveBeenCalledTimes(2)
    expect(out.get('a@x.test')).toEqual({ address: 'a@x.test', agents: [agent] })
    await fetchWatchersBatch(['c@x.test'])
    expect(h.daemonCliGet).toHaveBeenCalledTimes(1)
  })

  it('gives each address its own error', async () => {
    h.fetchInboxWatchers.mockImplementation(async (a: string) => {
      if (a === 'bad@x.test') throw new Error('database is locked')
      return { agents: [] }
    })
    const out = await fetchWatchersBatch(['ok@x.test', 'bad@x.test'])
    expect(out.get('ok@x.test')).toEqual({ agents: [] })
    expect((out.get('bad@x.test') as { error: Error }).error.message).toBe('database is locked')
  })
})

describe('loadInboxWatchers', () => {
  it('gathers the asks made in one tick into one batch read', async () => {
    setWatchersBatchReadyForTests(() => true)
    const all = await Promise.all([loadInboxWatchers('a@x.test'), loadInboxWatchers('b@x.test'), loadInboxWatchers('a@x.test')])
    expect(h.daemonCliGet).toHaveBeenCalledTimes(1)
    expect(h.daemonCliGet.mock.calls[0][2].addresses).toBe('a@x.test,b@x.test')
    expect(all.map((r) => r.agents.length)).toEqual([1, 1, 1])
  })

  it('rejects only the ask whose address failed', async () => {
    h.fetchInboxWatchers.mockImplementation(async (a: string) => {
      if (a === 'bad@x.test') throw new Error('nope')
      return { agents: [] }
    })
    const [ok, bad] = await Promise.allSettled([loadInboxWatchers('ok@x.test'), loadInboxWatchers('bad@x.test')])
    expect(ok.status).toBe('fulfilled')
    expect(bad.status).toBe('rejected')
  })
})
