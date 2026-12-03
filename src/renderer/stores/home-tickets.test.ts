// Home Tickets engine (stores/home-tickets.ts): every dependency injected.
// prd-home-cross-server-projects-tickets-v1 T1, T8, T7, D4.

import { describe, it, expect, vi, afterEach } from 'vitest'
import { createHomeTicketsEngine, type HomeTicketsDeps, type HomeTicketsServerRef } from './home-tickets'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'
import type { FeedbackListRow } from '@/components/Feedback/feedback-api'
import type { HomeServerState } from '@/lib/home-tickets'

function row(id: string, status: FeedbackListRow['status'] = 'waiting'): FeedbackListRow {
  return {
    id,
    projectId: 'p',
    sessionId: null,
    sessionKind: null,
    agentName: 'scout',
    kind: 'question',
    title: id,
    body: null,
    options: null,
    priority: 0,
    status,
    answer: null,
    createdAt: 1,
    updatedAt: 1,
    answeredAt: null,
    commentCount: 0,
    assignees: [],
    projectPath: '/w',
    projectName: 'w',
    linked: true,
  }
}

interface Fake {
  servers: HomeTicketsServerRef[]
  pre: Record<string, { state: HomeServerState; detail: string } | null>
  ids: Record<string, { serverId: string | null; instanceId: string | null }>
  mine: Record<string, () => Promise<FeedbackListRow[]>>
  count: Record<string, number | null>
  mineCalls: Array<{ hostKey: string; all: boolean }>
  countCalls: string[]
  subs: Map<string, () => void>
}

function fake(): { f: Fake; deps: HomeTicketsDeps } {
  const f: Fake = { servers: [], pre: {}, ids: {}, mine: {}, count: {}, mineCalls: [], countCalls: [], subs: new Map() }
  const scope = (hostKey: string): ServerScope => ({ hostKey }) as unknown as ServerScope
  const deps: HomeTicketsDeps = {
    servers: () => f.servers,
    prepare: async (k) => f.pre[k] ?? null,
    identity: (k) => f.ids[k] ?? { serverId: null, instanceId: null },
    scopeFor: scope,
    fetchMine: async (s, opts) => {
      f.mineCalls.push({ hostKey: s.hostKey, all: opts.all })
      const fn = f.mine[s.hostKey]
      if (!fn) throw new Error(`no list for ${s.hostKey}`)
      return { rows: await fn() }
    },
    fetchCount: async (s) => {
      f.countCalls.push(s.hostKey)
      return f.count[s.hostKey] ?? null
    },
    subscribe: (k, fn) => {
      f.subs.set(k, fn)
      return () => f.subs.delete(k)
    },
    now: () => 1_000,
    setInterval: () => 1,
    clearInterval: () => undefined,
  }
  return { f, deps }
}

const flush = async (): Promise<void> => {
  for (let i = 0; i < 10; i++) await Promise.resolve()
}

afterEach(() => {
  vi.useRealTimers()
})

describe('the Home Tickets engine', () => {
  it('T1: each server answers for itself; sign-in and no-access servers show their state and no rows', async () => {
    const { f, deps } = fake()
    f.servers = [
      { hostKey: 'local', label: 'This computer' },
      { hostKey: 'b', label: 'B' },
      { hostKey: 'c', label: 'C' },
      { hostKey: 'd', label: 'D' },
    ]
    f.mine = { local: async () => [row('a1')], b: async () => [row('b1'), row('b2', 'answered')] }
    f.count = { local: 1, b: 1 }
    f.pre = { c: { state: 'sign-in', detail: 'no saved sign-in' }, d: { state: 'no-access', detail: 'below Member' } }
    const e = createHomeTicketsEngine(deps)
    const release = e.acquire('page')
    await e.refresh()
    const s = e.store.getState().servers
    expect(s.local.state).toBe('live')
    expect(s.local.rows.map((r) => r.rowKey)).toEqual(['local|a1'])
    expect(s.b.rows.map((r) => r.rowKey)).toEqual(['b|b1', 'b|b2'])
    expect([s.c.state, s.c.rows.length]).toEqual(['sign-in', 0])
    expect([s.d.state, s.d.rows.length]).toEqual(['no-access', 0])
    expect(f.mineCalls.map((c) => c.hostKey).sort()).not.toContain('c')
    expect(f.subs.has('local') && f.subs.has('b')).toBe(true)
    release()
    expect(e.store.getState().servers).toEqual({})
    expect(f.subs.size).toBe(0)
  })

  it('T8: a black-holed server goes offline at 5 s while the others are already live; its last rows stay', async () => {
    vi.useFakeTimers()
    const { f, deps } = fake()
    f.servers = [
      { hostKey: 'a', label: 'A' },
      { hostKey: 'b', label: 'B' },
    ]
    f.count = { a: 0, b: 1 }
    f.mine = { a: async () => [row('a1')], b: async () => [row('b1')] }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await vi.advanceTimersByTimeAsync(10)
    expect(e.store.getState().servers.b.rows.map((r) => r.id)).toEqual(['b1'])
    // B stops answering.
    f.mine.b = () => new Promise<never>(() => undefined)
    const p = e.refresh()
    await vi.advanceTimersByTimeAsync(100)
    expect(e.store.getState().servers.a.state).toBe('live')
    await vi.advanceTimersByTimeAsync(5_000)
    await p
    const b = e.store.getState().servers.b
    expect(b.state).toBe('offline')
    expect(b.rows.map((r) => r.id)).toEqual(['b1'])
    expect(b.count).toBe(1)
  })

  it('a refused sign-in drops that server’s rows (never shown from before)', async () => {
    const { f, deps } = fake()
    f.servers = [{ hostKey: 'b', label: 'B' }]
    f.count = { b: 1 }
    f.mine = { b: async () => [row('b1')] }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    f.mine.b = async () => {
      throw new DaemonHttpError('Invalid or missing auth token', 403, null)
    }
    await e.refresh()
    expect(e.store.getState().servers.b).toMatchObject({ state: 'sign-in', rows: [], count: null })
  })

  it('T7: the same server by two addresses is read once', async () => {
    const { f, deps } = fake()
    f.servers = [
      { hostKey: 'local', label: 'This computer' },
      { hostKey: 'r.k2.dev', label: 'r.k2.dev' },
    ]
    f.ids = { local: { serverId: 'aaaaaaaaaaaaaaaa', instanceId: null }, 'r.k2.dev': { serverId: 'aaaaaaaaaaaaaaaa', instanceId: null } }
    f.mine = { local: async () => [row('x')], 'r.k2.dev': async () => [row('x')] }
    f.count = { local: 1, 'r.k2.dev': 1 }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    expect(e.store.getState().servers['r.k2.dev']).toMatchObject({ state: 'same-as', sameAs: 'local', rows: [] })
    expect(f.mineCalls.every((c) => c.hostKey === 'local')).toBe(true)
  })

  it('a removed server’s rows drop at the next read', async () => {
    const { f, deps } = fake()
    f.servers = [
      { hostKey: 'a', label: 'A' },
      { hostKey: 'b', label: 'B' },
    ]
    f.mine = { a: async () => [row('a1')], b: async () => [row('b1')] }
    f.count = { a: 1, b: 1 }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    f.servers = [{ hostKey: 'a', label: 'A' }]
    await e.refresh()
    expect(Object.keys(e.store.getState().servers)).toEqual(['a'])
    expect(f.subs.has('b')).toBe(false)
  })

  it('the badge alone reads counts, not lists; a server without a per-login count is counted from its rows', async () => {
    const { f, deps } = fake()
    f.servers = [
      { hostKey: 'a', label: 'A' },
      { hostKey: 'old', label: 'Old' },
    ]
    f.count = { a: 4, old: null }
    f.mine = { old: async () => [row('o1'), row('o2', 'answered')] }
    const e = createHomeTicketsEngine(deps)
    e.acquire('badge')
    await e.refresh()
    const s = e.store.getState().servers
    expect([s.a.count, s.old.count]).toEqual([4, 1])
    expect(f.mineCalls.map((c) => c.hostKey)).toEqual(['old', 'old'])
    expect(s.old.rows).toEqual([])
  })

  it('a ticket event on one server bumps the revision and reads that server again', async () => {
    const { f, deps } = fake()
    f.servers = [{ hostKey: 'a', label: 'A' }]
    f.mine = { a: async () => [row('a1')] }
    f.count = { a: 1 }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    await flush()
    const before = f.mineCalls.length
    f.subs.get('a')?.()
    await flush()
    expect(e.store.getState().revision).toBe(1)
    expect(f.mineCalls.length).toBeGreaterThan(before)
  })

  it('a server that goes to sign-in on its own read loses its socket at once (no full refresh needed)', async () => {
    const { f, deps } = fake()
    f.servers = [{ hostKey: 'a', label: 'A' }]
    f.mine = { a: async () => [row('a1')] }
    f.count = { a: 1 }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    await flush()
    expect([...f.subs.keys()]).toEqual(['a'])
    // Its next read (from its own socket) finds it signed out.
    f.pre = { a: { state: 'sign-in', detail: 'Sign in' } }
    await e.refresh('a')
    await flush()
    expect(e.store.getState().servers.a.state).toBe('sign-in')
    expect([...f.subs.keys()]).toEqual([])
  })

  it('"Show closed" asks each server for all=1', async () => {
    const { f, deps } = fake()
    f.servers = [{ hostKey: 'a', label: 'A' }]
    f.mine = { a: async () => [row('a1')] }
    f.count = { a: 1 }
    const e = createHomeTicketsEngine(deps)
    e.acquire('page')
    await e.refresh()
    await e.setShowClosed(true)
    expect(f.mineCalls.at(-1)).toEqual({ hostKey: 'a', all: true })
  })
})
