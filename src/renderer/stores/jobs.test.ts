// The jobs store (prd-heartbeat-when-v1 S6): which `jobs_changed` events a
// view refetches on, and the poll a pinned room on another server falls back
// to (K2 Design answer 1: 5 s while a run is going, else 30 s). Fail loud.
import { afterEach, describe, expect, it, vi } from 'vitest'

type Json = Record<string, unknown>
const daemon = vi.hoisted(() => ({ list: null as Json | null, lists: 0 }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route !== 'jobs/list' || !daemon.list) throw new Error(`unexpected ${route}`)
    daemon.lists++
    return daemon.list
  }),
  daemonCliPost: vi.fn(async () => ({ ok: true })),
}))
vi.mock('@/stores/session-events', () => ({ onJobsChanged: () => () => undefined }))

import { ALL_WORKSPACES, POLL_IDLE_MS, POLL_RUNNING_MS, createJobsStore, jobsEventMatches } from './jobs'
import { fakeScope } from '@/test-utils/fake-scope'

const ev = (workspacePath: string, projectId: string) => ({ kind: 'jobs_changed' as const, workspacePath, projectId })

afterEach(() => {
  vi.useRealTimers()
})

describe('jobsEventMatches', () => {
  it('a workspace view takes its own events and the every-workspace ones', () => {
    expect(jobsEventMatches(ev('/w/a', 'p-a'), 'p-a', '/w/a')).toBe(true)
    expect(jobsEventMatches(ev('/w/a', ''), 'p-a', '/w/a')).toBe(true)
    expect(jobsEventMatches(ev('', ''), 'p-a', '/w/a')).toBe(true)
    expect(jobsEventMatches(ev('/w/b', 'p-b'), 'p-a', '/w/a')).toBe(false)
  })
  it('the every-workspace view takes them all', () => {
    expect(jobsEventMatches(ev('/w/b', 'p-b'), ALL_WORKSPACES)).toBe(true)
  })
})

describe('the poll fallback for a server without app-bus events', () => {
  it('re-reads every 30 s, and every 5 s while a run is going; the window’s server never polls', async () => {
    vi.useFakeTimers()
    const idle = { jobs: [{ id: 'j', name: 'x', running: null, lastRun: null }], paused: false, canManage: true, canPauseAll: true }
    daemon.list = idle
    daemon.lists = 0
    const pinned = createJobsStore(fakeScope('b.k2.dev'))
    await pinned.getState().refresh('p-a')
    const stop = pinned.getState().follow('p-a', '/w/a')
    expect(daemon.lists).toBe(1)
    await vi.advanceTimersByTimeAsync(POLL_IDLE_MS - 1)
    expect(daemon.lists).toBe(1)
    daemon.list = { ...idle, jobs: [{ id: 'j', name: 'x', running: 'r1', lastRun: null }] }
    await vi.advanceTimersByTimeAsync(1)
    expect(daemon.lists).toBe(2)
    await vi.advanceTimersByTimeAsync(POLL_RUNNING_MS)
    expect(daemon.lists).toBe(3)
    stop()
    await vi.advanceTimersByTimeAsync(POLL_IDLE_MS * 4)
    expect(daemon.lists).toBe(3)

    daemon.lists = 0
    const primary = createJobsStore({ ...fakeScope('local'), isPrimary: true })
    await primary.getState().refresh('p-a')
    const stop2 = primary.getState().follow('p-a', '/w/a')
    await vi.advanceTimersByTimeAsync(POLL_IDLE_MS * 4)
    expect(daemon.lists).toBe(1)
    stop2()
  })
})
