// @vitest-environment jsdom
// The Tickets page is kept: after its first visit it stays mounted, hidden,
// so leaving it (another page, or Settings over it) and coming back finds
// the board as it was: same board instance, same search, same open ticket.
// While hidden it goes quiet: no list reads on ticket events, no 30 s
// clock, no Esc listener. A page never visited isn't mounted at all.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import React, { useEffect } from 'react'
import type { FeedbackListRow, FeedbackShow } from './feedback-api'

const h = vi.hoisted(() => ({
  boardMounts: 0,
  sessions: [] as unknown[],
  termLive: [] as boolean[],
  fetchAll: vi.fn(),
  fetchShow: vi.fn(),
}))

vi.mock('./feedback-api', async () => {
  const actual = await vi.importActual<typeof import('./feedback-api')>('./feedback-api')
  return {
    ...actual,
    fetchAllFeedback: h.fetchAll,
    fetchFeedbackShow: h.fetchShow,
    fetchFeedbackBrief: vi.fn(async () => null),
  }
})
// The real board, wrapped to count its mounts.
vi.mock('./TicketBoard', async () => {
  const actual = await vi.importActual<typeof import('./TicketBoard')>('./TicketBoard')
  function CountingBoard(props: React.ComponentProps<typeof actual.TicketBoard>): React.JSX.Element {
    useEffect(() => {
      h.boardMounts++
    }, [])
    return <actual.TicketBoard {...props} />
  }
  return { ...actual, TicketBoard: CountingBoard }
})
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string): Promise<unknown> => {
    if (route === 'auth/whoami') return { owner: true, username: null, role: 'owner' }
    if (route === 'sessions/list-for-workspace') return h.sessions
    if (route === 'sessions/lookup-by-agent') return { sessionAlive: false, sessionId: null }
    return {}
  }),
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
// The terminal, recording the page-live flag it parks on (false: no grid).
vi.mock('@/kessel-term/TerminalPane', async () => {
  const { usePageLive } = await vi.importActual<typeof import('@/contexts/TabVisibilityContext')>(
    '@/contexts/TabVisibilityContext',
  )
  return {
    TerminalPane: function TermStub() {
      const live = usePageLive()
      h.termLive.push(live)
      return <div data-testid="stub-terminal-pane" data-live={String(live)} />
    },
  }
})
vi.mock('@/hooks/useElementWidth', () => ({ useElementWidth: (el: HTMLElement | null) => (el ? 1600 : 0) }))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => null }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <>{children}</>,
}))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
vi.mock('@/components/TopBar/TopBarUtilities', () => ({ default: () => null }))

import FeedbackPage from './FeedbackPage'
import { AgentTab } from './TicketAgentTerminal'
import { KeptPageScope } from '@/contexts/KeptPageContext'
import { useFeedbackStore } from '@/stores/feedback'
import { useSettingsStore } from '@/stores/settings'
import { writeTicketOpenOn } from '@/lib/ticket-open-pref'
import { primaryScope } from '@/kessel/server-scope'

const NOW = Math.floor(Date.now() / 1000)
function makeRow(id: string, title: string): FeedbackListRow {
  return {
    id,
    projectId: 'p1',
    sessionId: null,
    sessionKind: null,
    agentName: 'ada',
    kind: 'question',
    title,
    body: 'Pick one.',
    options: null,
    priority: 3,
    status: 'waiting',
    answer: null,
    createdAt: NOW - 120,
    updatedAt: NOW - 120,
    answeredAt: null,
    commentCount: 1,
    assignees: ['owner'],
    projectPath: '/ws',
    projectName: 'Alpha',
    linked: true,
  }
}
const first = makeRow('aaaaaaaa-0000-4000-8000-00000000000a', 'First ticket')
const second = makeRow('bbbbbbbb-0000-4000-8000-00000000000b', 'Second ticket')
const show = (r: FeedbackListRow): FeedbackShow => ({
  ...r,
  workspace: r.projectName,
  projectPath: r.projectPath,
  canonicalSessionId: null,
  comments: [{ author: 'ada', body: r.title, at: r.createdAt }],
})

let threadOff: { mockRestore: () => void } | null = null
beforeEach(() => {
  localStorage.clear()
  h.boardMounts = 0
  h.sessions = []
  h.termLive = []
  h.fetchAll.mockReset()
  h.fetchAll.mockResolvedValue([first, second])
  h.fetchShow.mockReset()
  h.fetchShow.mockImplementation(async (id: string) => show(id === second.id ? second : first))
  writeTicketOpenOn('all')
  const scope = primaryScope()
  const supports = scope.serverSupports.bind(scope)
  threadOff = vi.spyOn(scope, 'serverSupports').mockImplementation((f) => f !== 'ticket-thread-v1' && supports(f))
  useFeedbackStore.setState({ isOpen: false })
  useSettingsStore.setState({ settingsOpen: false })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  threadOff?.mockRestore()
  threadOff = null
})

const setOpen = (isOpen: boolean): void => act(() => useFeedbackStore.setState({ isOpen }))
const setSettings = (settingsOpen: boolean): void => act(() => useSettingsStore.setState({ settingsOpen }))
const page = (): HTMLElement => screen.getByLabelText('Search tickets').closest('.fixed') as HTMLElement
const search = (): HTMLInputElement => screen.getByLabelText('Search tickets') as HTMLInputElement
const card = (id: string): HTMLElement =>
  screen.getAllByTestId('ticket-card').find((c) => c.getAttribute('data-ticket-id') === id)!

/** Open the page, search, and open the second ticket. */
async function openAndPick(): Promise<void> {
  setOpen(true)
  await waitFor(() => expect(screen.getAllByTestId('ticket-card')).toHaveLength(2))
  fireEvent.change(search(), { target: { value: 'ticket' } })
  fireEvent.click(card(second.id))
  await waitFor(() => expect(screen.getByTestId('ticket-detail-title').textContent).toBe('Second ticket'))
}

function expectSameBoard(): void {
  expect(h.boardMounts).toBe(1)
  expect(search().value).toBe('ticket')
  expect(card(second.id).getAttribute('aria-selected')).toBe('true')
  expect(screen.getByTestId('ticket-detail-title').textContent).toBe('Second ticket')
}

describe('the kept Tickets page', () => {
  it('is not mounted before its first visit', () => {
    const { container } = render(<FeedbackPage />)
    expect(container.innerHTML).toBe('')
    expect(h.boardMounts).toBe(0)
    expect(h.fetchAll).not.toHaveBeenCalled()
  })

  it('leaving and coming back keeps the board, its search and the open ticket', async () => {
    render(<FeedbackPage />)
    await openAndPick()
    setOpen(false)
    expect(page().style.display).toBe('none')
    expect(page().getAttribute('aria-hidden')).toBe('true')
    setOpen(true)
    expect(page().style.display).toBe('')
    expectSameBoard()
  })

  it('Settings over the page hides it without unmounting; closing Settings finds it as it was', async () => {
    render(<FeedbackPage />)
    await openAndPick()
    setSettings(true)
    // display:none: nothing in it takes focus or a Tab stop under Settings.
    expect(page().style.display).toBe('none')
    setSettings(false)
    expect(page().style.display).toBe('')
    expectSameBoard()
  })

  it('reads the list again on return, not while hidden (ticket events wait)', async () => {
    render(<FeedbackPage />)
    await openAndPick()
    setOpen(false)
    const calls = h.fetchAll.mock.calls.length
    act(() => useFeedbackStore.setState((s) => ({ revision: s.revision + 1 })))
    act(() => useFeedbackStore.setState((s) => ({ revision: s.revision + 1 })))
    expect(h.fetchAll.mock.calls.length).toBe(calls)
    setSettings(true)
    setOpen(true)
    act(() => useFeedbackStore.setState((s) => ({ revision: s.revision + 1 })))
    expect(h.fetchAll.mock.calls.length).toBe(calls)
    setSettings(false)
    await waitFor(() => expect(h.fetchAll.mock.calls.length).toBe(calls + 1))
  })

  it('the 30 s clock and the board’s Esc stop while hidden', async () => {
    const live = new Map<unknown, number>()
    const realSet = window.setInterval
    const realClear = window.clearInterval
    const setSpy = vi.spyOn(window, 'setInterval').mockImplementation(((fn: () => void, ms?: number) => {
      const id = realSet(fn, ms)
      if (ms === 30_000) live.set(id, ms)
      return id
    }) as typeof window.setInterval)
    const clearSpy = vi.spyOn(window, 'clearInterval').mockImplementation(((id?: number) => {
      live.delete(id)
      realClear(id)
    }) as typeof window.clearInterval)
    try {
      render(<FeedbackPage />)
      await openAndPick()
      expect(live.size).toBe(1)
      setOpen(false)
      expect(live.size).toBe(0)
      // Esc on another page leaves the hidden ticket open.
      fireEvent.keyDown(window, { key: 'Escape' })
      setSettings(true)
      setOpen(true)
      expect(live.size).toBe(0)
      fireEvent.keyDown(window, { key: 'Escape' })
      setSettings(false)
      expect(live.size).toBe(1)
      expectSameBoard()
    } finally {
      setSpy.mockRestore()
      clearSpy.mockRestore()
    }
  })
})

describe('the ticket agent terminal on a kept page', () => {
  const live = { sessionId: 's1', agentName: 'ada', command: null, args: [], cwd: '/ws', isV2: true }
  const tab = (
    <AgentTab feedbackId="f1" projectId="p1" projectPath="/ws" sessionId="s1" sessionKind="sidecar" canonicalSessionId={null} />
  )

  it('parks while the page is hidden and attaches again when it is back', async () => {
    h.sessions = [live]
    const { rerender } = render(<KeptPageScope live={true}>{tab}</KeptPageScope>)
    const term = await screen.findByTestId('stub-terminal-pane')
    expect(term.getAttribute('data-live')).toBe('true')
    rerender(<KeptPageScope live={false}>{tab}</KeptPageScope>)
    expect(screen.getByTestId('stub-terminal-pane').getAttribute('data-live')).toBe('false')
    rerender(<KeptPageScope live={true}>{tab}</KeptPageScope>)
    expect(screen.getByTestId('stub-terminal-pane').getAttribute('data-live')).toBe('true')
  })

  it('outside a kept page (a ticket window) it stays live, as before', async () => {
    h.sessions = [live]
    render(tab)
    const term = await screen.findByTestId('stub-terminal-pane')
    expect(term.getAttribute('data-live')).toBe('true')
  })
})
