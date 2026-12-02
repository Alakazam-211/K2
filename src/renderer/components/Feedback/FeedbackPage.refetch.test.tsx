// @vitest-environment jsdom
// The Tickets page reads the list once per burst of ticket events, not once
// per event, and a change to the registered workspaces doesn't read it
// again (rows carry their workspace). Only an older server, whose list is
// one read per workspace, reads again when the set of workspaces changes.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'

const h = vi.hoisted(() => ({ fetchAll: vi.fn(), listAll: true }))

vi.mock('./feedback-api', async () => {
  const actual = await vi.importActual<typeof import('./feedback-api')>('./feedback-api')
  return { ...actual, fetchAllFeedback: h.fetchAll }
})
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliGetText: vi.fn(async () => ''),
  daemonCliPost: vi.fn(async () => ({})),
  RecoveringError: class RecoveringError extends Error {},
}))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn(async () => {}) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'window-test' }) }))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => null }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
vi.mock('@/components/TopBar/TopBarUtilities', () => ({ default: () => null }))

import { useTicketsPageData } from './FeedbackPage'
import { TICKET_REFETCH_COALESCE_MS } from './useCoalescedRefetch'
import { useFeedbackStore } from '@/stores/feedback'
import { useProjectsStore } from '@/stores/projects'
import { primaryScope } from '@/kessel/server-scope'

type Projects = ReturnType<typeof useProjectsStore.getState>['projects']
const workspace = (id: string): Projects[number] => ({ id, name: id, path: `/ws/${id}` }) as unknown as Projects[number]

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  h.fetchAll.mockReset()
  h.fetchAll.mockResolvedValue([])
  h.listAll = true
  const scope = primaryScope()
  const supports = scope.serverSupports.bind(scope)
  vi.spyOn(scope, 'serverSupports').mockImplementation((f) => (f === 'tickets-list-all' ? h.listAll : supports(f)))
  useProjectsStore.setState({ projects: [workspace('a')] })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

const bump = (): void => act(() => useFeedbackStore.setState((s) => ({ revision: s.revision + 1 })))

describe('reading the Tickets list', () => {
  it('a burst of 10 ticket events reads it once, after the burst', () => {
    renderHook(() => useTicketsPageData(true))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    for (let i = 0; i < 10; i++) bump()
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    act(() => vi.advanceTimersByTime(TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(2)
    act(() => vi.advanceTimersByTime(10 * TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(2)
    // A later event reads it again.
    bump()
    act(() => vi.advanceTimersByTime(TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(3)
  })

  it('a change to the workspaces doesn’t read it again', () => {
    renderHook(() => useTicketsPageData(true))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    act(() => useProjectsStore.setState({ projects: [workspace('a'), workspace('b')] }))
    act(() => vi.advanceTimersByTime(10 * TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
  })

  it('an older server, read one workspace at a time, reads again when the set of workspaces changes', () => {
    h.listAll = false
    renderHook(() => useTicketsPageData(true))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    // A new array with the same workspaces: nothing to read.
    act(() => useProjectsStore.setState({ projects: [workspace('a')] }))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    act(() => useProjectsStore.setState({ projects: [workspace('a'), workspace('b')] }))
    expect(h.fetchAll).toHaveBeenCalledTimes(2)
  })

  it('while hidden, events wait; showing the page reads once', () => {
    const { rerender } = renderHook(({ live }) => useTicketsPageData(live), { initialProps: { live: true } })
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    rerender({ live: false })
    bump()
    bump()
    act(() => vi.advanceTimersByTime(10 * TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(1)
    rerender({ live: true })
    act(() => vi.advanceTimersByTime(10 * TICKET_REFETCH_COALESCE_MS))
    expect(h.fetchAll).toHaveBeenCalledTimes(2)
  })
})
