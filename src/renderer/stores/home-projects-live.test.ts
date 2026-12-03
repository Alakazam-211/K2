// Home Projects engine (stores/home-projects-live.ts): every dependency
// injected. Each server answers for itself; a refused one is never read; a
// server that doesn't answer keeps its last list; a newer read wins.

import { describe, it, expect, vi, afterEach } from 'vitest'
import { createHomeProjectsLive, type HomeProjectsLiveDeps } from './home-projects-live'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ProjectGroup } from '@/components/Projects/projects-api'
import type { HomeServerPrep } from './home-tickets-instance'

function group(id: string, name = id): ProjectGroup {
  return { id, name, pocWorkspaceId: null, pinned: false, color: null, sortOrder: 0, createdAt: 1, updatedAt: 1, memberCount: 2 }
}

function fake(): {
  pre: Record<string, HomeServerPrep | null>
  list: Record<string, () => Promise<ProjectGroup[]>>
  calls: string[]
  deps: HomeProjectsLiveDeps
} {
  const f = {
    pre: {} as Record<string, HomeServerPrep | null>,
    list: {} as Record<string, () => Promise<ProjectGroup[]>>,
    calls: [] as string[],
  }
  const deps: HomeProjectsLiveDeps = {
    label: (k) => k.toUpperCase(),
    prepare: async (k) => f.pre[k] ?? null,
    fetchGroups: async (k) => {
      f.calls.push(k)
      const fn = f.list[k]
      if (!fn) throw new Error(`no list for ${k}`)
      return fn()
    },
    fetchCounts: async () => ({ g1: { unread: 3, waiting: 1, muted: false } }),
    now: () => 5,
  }
  // The same object the deps read, so a test can swap a server's answer.
  return Object.assign(f, { deps })
}

afterEach(() => {
  vi.useRealTimers()
})

describe('the Home Projects engine', () => {
  it('each server answers for itself; a refused server is never read', async () => {
    const f = fake()
    f.list = { a: async () => [group('g1')] }
    f.pre = { b: { state: 'sign-in', detail: 'Sign in' }, c: { state: 'no-access', detail: 'below Member' } }
    const e = createHomeProjectsLive(f.deps)
    await e.refresh(['a', 'b', 'c', 'a'])
    const s = e.store.getState().servers
    expect(s.a).toMatchObject({ state: 'live', label: 'A', fetchedAt: 5, counts: { g1: { unread: 3, waiting: 1 } } })
    expect(s.a.groups?.map((g) => g.id)).toEqual(['g1'])
    expect([s.b.state, s.b.groups]).toEqual(['sign-in', null])
    expect([s.c.state, s.c.groups]).toEqual(['no-access', null])
    expect(f.calls).toEqual(['a'])
  })

  it('a server that stops answering goes offline at the deadline and keeps its last list', async () => {
    vi.useFakeTimers()
    const f = fake()
    f.list = { a: async () => [group('g1')] }
    const e = createHomeProjectsLive({ ...f.deps, deadlineMs: 5_000 })
    await e.refresh(['a'])
    f.list.a = () => new Promise<never>(() => undefined)
    const p = e.refresh(['a'])
    await vi.advanceTimersByTimeAsync(5_001)
    await p
    const a = e.store.getState().servers.a
    expect(a.state).toBe('offline')
    expect(a.groups?.map((g) => g.id)).toEqual(['g1'])
  })

  it('a sign-in answer drops what that server listed before', async () => {
    const f = fake()
    f.list = { a: async () => [group('g1')] }
    const e = createHomeProjectsLive(f.deps)
    await e.refresh(['a'])
    f.list.a = async () => {
      throw new DaemonHttpError('Invalid or missing auth token', 403, null)
    }
    await e.refresh(['a'])
    expect(e.store.getState().servers.a).toMatchObject({ state: 'sign-in', groups: null, counts: {} })
  })

  it('a newer read of the same server wins over an older one that lands late', async () => {
    const f = fake()
    let release: (v: ProjectGroup[]) => void = () => undefined
    f.list = { a: () => new Promise<ProjectGroup[]>((r) => (release = r)) }
    const e = createHomeProjectsLive(f.deps)
    const first = e.refresh(['a'])
    await Promise.resolve()
    const late = release
    f.list.a = async () => [group('new')]
    await e.refresh(['a'])
    late([group('old')])
    await first
    expect(e.store.getState().servers.a.groups?.map((g) => g.id)).toEqual(['new'])
  })

  it('which added project is open is this window’s (select)', () => {
    const e = createHomeProjectsLive(fake().deps)
    e.select('g1::b.example')
    expect(e.store.getState().selected).toBe('g1::b.example')
    e.select(null)
    expect(e.store.getState().selected).toBeNull()
  })
})
