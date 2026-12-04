// @vitest-environment jsdom
//
// One Esc closes only the top-most thing on the Tickets board. The board's
// Esc (close the ticket) and the discussion drawer's Esc listen in the
// capture phase, before an anchored menu's (a top-bar menu) document
// listener: with such a menu open they leave the Esc to it. An Esc already
// claimed never closes them.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { act, useState } from 'react'
import type { FeedbackListRow, FeedbackShow } from './feedback-api'

const api = vi.hoisted(() => ({
  fetchFeedbackShow: vi.fn(),
  fetchFeedbackBrief: vi.fn(),
}))

vi.mock('./feedback-api', async () => {
  const actual = await vi.importActual<typeof import('./feedback-api')>('./feedback-api')
  return {
    ...actual,
    fetchFeedbackShow: api.fetchFeedbackShow,
    fetchFeedbackBrief: api.fetchFeedbackBrief,
    resolveFeedback: vi.fn(async () => {}),
    commentFeedback: vi.fn(async () => ({ ok: true, id: 'x', delivered: true })),
  }
})
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string): Promise<unknown> => {
    if (route === 'auth/whoami') return { owner: true, username: null, role: 'owner' }
    if (route === 'sessions/list-for-workspace') return []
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
vi.mock('@/kessel-term/TerminalPane', () => ({ TerminalPane: () => <div data-testid="stub-terminal-pane" /> }))

const measured = vi.hoisted(() => ({ width: 0 }))
vi.mock('@/hooks/useElementWidth', () => ({
  useElementWidth: (el: HTMLElement | null) => (el ? measured.width : 0),
}))

import { TicketBoard } from './TicketBoard'
import { briefCache } from './FeedbackItemView'
import { writeTicketOpenOn } from '@/lib/ticket-open-pref'
import { primaryScope } from '@/kessel/server-scope'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'

const NOW = 1_759_241_200

const row: FeedbackListRow = {
  id: 'aaaaaaaa-0000-4000-8000-00000000000a',
  projectId: 'p1',
  sessionId: null,
  sessionKind: null,
  agentName: 'ada',
  kind: 'question',
  title: 'First ticket',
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

const show = (r: FeedbackListRow): FeedbackShow => ({
  ...r,
  workspace: r.projectName,
  projectPath: r.projectPath,
  canonicalSessionId: null,
  comments: [{ author: 'ada', body: r.title, at: r.createdAt }],
})

/** A menu on the app's popover layer (useAnchoredMenu), open from the start,
 *  like the top bar's Usage menu over the board. */
function OpenMenu(): React.JSX.Element {
  const [open, setOpen] = useState(true)
  const menu = useAnchoredMenu<HTMLSpanElement>({ open, onClose: () => setOpen(false) })
  return <span ref={menu.anchorRef}>{open && menu.portal(<div ref={menu.menuRef} style={menu.style} data-testid="test-menu" />)}</span>
}

/** A listener ahead of the board's that claims Esc while `claiming.on`. */
const claiming = { on: false }
const claim = (e: KeyboardEvent): void => {
  if (claiming.on && e.key === 'Escape') e.preventDefault()
}

let ticketThreadOff: { mockRestore: () => void } | null = null

beforeEach(() => {
  localStorage.clear()
  measured.width = 1264
  claiming.on = false
  // Registered before the board mounts, so it runs first.
  window.addEventListener('keydown', claim, true)
  const scope = primaryScope()
  const supports = scope.serverSupports.bind(scope)
  ticketThreadOff = vi.spyOn(scope, 'serverSupports').mockImplementation((f) => f !== 'ticket-thread-v1' && supports(f))
  writeTicketOpenOn('all')
  api.fetchFeedbackShow.mockImplementation(async () => show(row))
})

afterEach(() => {
  cleanup()
  window.removeEventListener('keydown', claim, true)
  ticketThreadOff?.mockRestore()
  ticketThreadOff = null
  api.fetchFeedbackShow.mockReset()
  api.fetchFeedbackBrief.mockReset()
  briefCache.clear()
})

async function openTicket(): Promise<void> {
  render(<TicketBoard rows={[row]} error={null} revision={0} onMutated={vi.fn()} />)
  const card = screen.getAllByTestId('ticket-card').find((c) => c.getAttribute('data-ticket-id') === row.id)!
  fireEvent.click(card)
  await screen.findByTestId('ticket-detail')
}

async function openDrawer(): Promise<void> {
  measured.width = 620
  await openTicket()
  expect(screen.getByTestId('ticket-board').getAttribute('data-discussion-mode')).toBe('drawer')
  fireEvent.click(await screen.findByTestId('ticket-discussion-tab'))
  await screen.findByTestId('ticket-agent-rail')
}

function esc(): void {
  act(() => {
    fireEvent.keyDown(document.body, { key: 'Escape' })
  })
}

describe('the open ticket and Esc', () => {
  it('guard: with a menu open, Esc closes the menu and the ticket stays open; a second Esc closes the ticket', async () => {
    await openTicket()
    render(<OpenMenu />)
    await screen.findByTestId('test-menu')

    esc()
    expect(screen.queryByTestId('test-menu')).toBeNull()
    expect(screen.queryByTestId('ticket-detail')).not.toBeNull()

    esc()
    await waitFor(() => expect(screen.queryByTestId('ticket-detail')).toBeNull())
  })

  it('guard: an Esc already claimed does not close the ticket; a plain Esc does', async () => {
    await openTicket()
    claiming.on = true
    esc()
    expect(screen.queryByTestId('ticket-detail')).not.toBeNull()

    claiming.on = false
    esc()
    await waitFor(() => expect(screen.queryByTestId('ticket-detail')).toBeNull())
  })
})

describe('the discussion drawer and Esc', () => {
  it('guard: with a menu open, Esc closes the menu and the drawer stays; the next Esc closes the drawer', async () => {
    await openDrawer()
    render(<OpenMenu />)
    await screen.findByTestId('test-menu')

    esc()
    expect(screen.queryByTestId('test-menu')).toBeNull()
    expect(screen.queryByTestId('ticket-agent-rail')).not.toBeNull()

    esc()
    await waitFor(() => expect(screen.queryByTestId('ticket-agent-rail')).toBeNull())
    expect(screen.queryByTestId('ticket-detail')).not.toBeNull()
  })

  it('guard: an Esc already claimed does not close the drawer; a plain Esc does', async () => {
    await openDrawer()
    claiming.on = true
    esc()
    expect(screen.queryByTestId('ticket-agent-rail')).not.toBeNull()

    claiming.on = false
    esc()
    await waitFor(() => expect(screen.queryByTestId('ticket-agent-rail')).toBeNull())
    expect(screen.queryByTestId('ticket-detail')).not.toBeNull()
  })
})
