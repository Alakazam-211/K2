// The Sessions pane's roster store: `GET /cli/sessions/roster`, refetched on
// the workspace socket's events (debounced), never polled.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { fakeScope } from '@/test-utils/fake-scope'

type Handler = (e: unknown) => void
const handlers: Record<string, Set<Handler>> = {}
function on(name: string) {
  return (_scope: unknown, fn: Handler) => {
    ;(handlers[name] ??= new Set()).add(fn)
    return () => void handlers[name]?.delete(fn)
  }
}
function fire(name: string, e: unknown = {}): void {
  for (const fn of handlers[name] ?? []) fn(e)
}

vi.mock('@/stores/session-events', () => ({
  onSessionAddedApp: on('added'),
  onSessionRemovedApp: on('removed'),
  onAppHello: on('hello'),
  onChatHistoryChanged: on('chatHistory'),
  onProjectsChanged: on('projects'),
}))

const getMock = vi.fn<(scope: unknown, route: string, params?: Record<string, unknown>) => Promise<unknown>>()
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (scope: unknown, route: string, params?: Record<string, unknown>) => getMock(scope, route, params),
}))

import {
  ROSTER_DEBOUNCE_MS,
  attachSessionRoster,
  clearEndedSessions,
  refreshSessionRoster,
  rosterEntry,
  __resetSessionRosterForTests,
} from './session-roster'

const SCOPE = fakeScope('box.example.k2.dev')
const WS = { projectId: 'p-website', path: '/work/website' }

function row(over: Record<string, unknown>): Record<string, unknown> {
  return {
    address: null,
    handle: null,
    role: 'sidecar',
    cli: 'claude',
    preset: 'claude',
    state: 'idle',
    lastActiveAt: 1_700_000_000,
    title: null,
    brief: null,
    conversationId: null,
    sessionId: null,
    agentName: null,
    paneGroupId: null,
    transport: 'terminal',
    worktree: null,
    branch: null,
    openedBy: null,
    attached: false,
    you: false,
    ...over,
  }
}

function roster(rows: Record<string, unknown>[], live = 2, cap = 8): unknown {
  return { ok: true, sidecars: { live, cap }, asleep: 0, sessions: rows }
}

const PRIMARY = row({ role: 'main', agentName: 'p-website', address: 'website', conversationId: 'c-main' })
const REVIEWER = row({ agentName: 'tab-pg1', handle: 'reviewer', address: 'website/reviewer', paneGroupId: 'pg1' })
const RUNNER = row({ agentName: 'tab-pg2', handle: 'test-runner', address: 'website/test-runner', paneGroupId: 'pg2' })

async function flush(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve()
}

beforeEach(() => {
  vi.useFakeTimers()
  for (const k of Object.keys(handlers)) delete handlers[k]
  getMock.mockReset()
  getMock.mockResolvedValue(roster([PRIMARY, REVIEWER]))
  __resetSessionRosterForTests()
})

afterEach(() => {
  vi.useRealTimers()
})

describe('session roster store', () => {
  it('guard: attaching fetches the roster once, for this workspace, on the room scope, without all=1', async () => {
    const off = attachSessionRoster(SCOPE, WS)
    await flush()
    expect(getMock).toHaveBeenCalledTimes(1)
    const [scope, route, params] = getMock.mock.calls[0]
    expect(scope).toBe(SCOPE)
    expect(route).toBe('sessions/roster')
    expect(params).toEqual({ workspace: 'p-website' })
    const entry = rosterEntry(SCOPE, WS.projectId)
    expect(entry.loaded).toBe(true)
    expect(entry.rows.map((r) => r.agentName)).toEqual(['p-website', 'tab-pg1'])
    expect(entry.sidecars).toEqual({ live: 2, cap: 8 })
    off()
  })

  it('guard: roster refetches on SessionAdded/Removed for this workspace only, debounced', async () => {
    const off = attachSessionRoster(SCOPE, WS)
    await flush()
    getMock.mockClear()

    // Another workspace's session: nothing.
    fire('added', { workspace_path: '/work/other', agent_name: 'tab-x' })
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS * 2)
    await flush()
    expect(getMock).not.toHaveBeenCalled()

    // A burst for this workspace (and a folder under it): one refetch, after the debounce.
    fire('added', { workspace_path: '/work/website', agent_name: 'tab-pg2' })
    fire('removed', { workspace_path: '/work/website/', agent_name: 'tab-pg1' })
    fire('added', { workspace_path: '/work/website/sub', agent_name: 'tab-pg3' })
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS - 1)
    await flush()
    expect(getMock).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    await flush()
    expect(getMock).toHaveBeenCalledTimes(1)
    off()
  })

  it('guard: hello, chat history changes and projects_changed refetch too; a detached roster stops listening', async () => {
    const off = attachSessionRoster(SCOPE, WS)
    await flush()
    getMock.mockClear()
    fire('hello')
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS)
    await flush()
    fire('chatHistory')
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS)
    await flush()
    fire('projects', { reason: 'changed' })
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS)
    await flush()
    expect(getMock).toHaveBeenCalledTimes(3)

    off()
    getMock.mockClear()
    fire('hello')
    fire('added', { workspace_path: '/work/website', agent_name: 'tab-z' })
    vi.advanceTimersByTime(ROSTER_DEBOUNCE_MS * 2)
    await flush()
    expect(getMock).not.toHaveBeenCalled()
  })

  it('guard: two attachments share one subscription; the second detach ends it', async () => {
    const a = attachSessionRoster(SCOPE, WS)
    const b = attachSessionRoster(SCOPE, WS)
    await flush()
    expect(handlers.added?.size).toBe(1)
    a()
    expect(handlers.added?.size).toBe(1)
    b()
    expect(handlers.added?.size ?? 0).toBe(0)
  })

  it('guard: a row that leaves the roster shows Ended until the pane closes', async () => {
    const off = attachSessionRoster(SCOPE, WS)
    await flush()
    getMock.mockResolvedValue(roster([PRIMARY, RUNNER], 1))
    await refreshSessionRoster(SCOPE, WS.projectId)
    let entry = rosterEntry(SCOPE, WS.projectId)
    expect(entry.rows.map((r) => r.agentName)).toEqual(['p-website', 'tab-pg2'])
    expect(entry.ended.map((r) => r.agentName)).toEqual(['tab-pg1'])

    // Coming back un-ends it.
    getMock.mockResolvedValue(roster([PRIMARY, RUNNER, REVIEWER], 2))
    await refreshSessionRoster(SCOPE, WS.projectId)
    entry = rosterEntry(SCOPE, WS.projectId)
    expect(entry.ended).toEqual([])

    getMock.mockResolvedValue(roster([PRIMARY], 0))
    await refreshSessionRoster(SCOPE, WS.projectId)
    expect(rosterEntry(SCOPE, WS.projectId).ended.map((r) => r.agentName).sort()).toEqual(['tab-pg1', 'tab-pg2'])
    clearEndedSessions(SCOPE, WS.projectId)
    expect(rosterEntry(SCOPE, WS.projectId).ended).toEqual([])
    off()
  })

  it('guard: a late answer never overwrites a newer one', async () => {
    let resolveOld: (v: unknown) => void = () => {}
    getMock.mockImplementationOnce(() => new Promise((r) => (resolveOld = r)))
    const first = refreshSessionRoster(SCOPE, WS.projectId)
    getMock.mockResolvedValueOnce(roster([PRIMARY, RUNNER], 1))
    await refreshSessionRoster(SCOPE, WS.projectId)
    resolveOld(roster([PRIMARY, REVIEWER]))
    await first
    expect(rosterEntry(SCOPE, WS.projectId).rows.map((r) => r.agentName)).toEqual(['p-website', 'tab-pg2'])
  })

  it('guard: a failed fetch keeps the rows it had and says why', async () => {
    await refreshSessionRoster(SCOPE, WS.projectId)
    getMock.mockRejectedValueOnce(new Error('forbidden'))
    await refreshSessionRoster(SCOPE, WS.projectId)
    const entry = rosterEntry(SCOPE, WS.projectId)
    expect(entry.rows).toHaveLength(2)
    expect(entry.error).toBe('forbidden')
  })

  it('guard: rows are kept per server and workspace', async () => {
    const other = fakeScope('other.example.k2.dev')
    await refreshSessionRoster(SCOPE, WS.projectId)
    expect(rosterEntry(other, WS.projectId).loaded).toBe(false)
    expect(rosterEntry(SCOPE, 'p-docs').rows).toEqual([])
  })

  it('guard: api rows are dropped even if a server sends them; unknown roles too', async () => {
    getMock.mockResolvedValue(
      roster([PRIMARY, row({ role: 'api', agentName: 'api-1' }), row({ role: 'mystery', agentName: 'tab-q' }), REVIEWER]),
    )
    await refreshSessionRoster(SCOPE, WS.projectId)
    expect(rosterEntry(SCOPE, WS.projectId).rows.map((r) => r.agentName)).toEqual(['p-website', 'tab-pg1'])
  })
})

describe('a Connect Member', () => {
  it("guard: a Member's window asks its own server for the live roster only (no all=1, so no api or asleep rows)", async () => {
    // A Member reaches the server through Connect: a remote scope. The roster
    // route's floor is Member, so the same GET works; the client never asks
    // for the owner-only `all=1` view.
    const member = fakeScope('team.example.k2.dev', { remote: true })
    getMock.mockResolvedValue(roster([PRIMARY, REVIEWER], 1, 8))
    const off = attachSessionRoster(member, WS)
    await flush()
    expect(getMock).toHaveBeenCalledTimes(1)
    const [scope, route, params] = getMock.mock.calls[0]
    expect(scope).toBe(member)
    expect(route).toBe('sessions/roster')
    expect(params).not.toHaveProperty('all')
    expect(rosterEntry(member, WS.projectId).sidecars).toEqual({ live: 1, cap: 8 })
    off()
  })
})
