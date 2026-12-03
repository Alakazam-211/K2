// @vitest-environment jsdom
// Home → Tickets across servers (K2 Design spec §1): the notes per server
// state, the sections and their order, the server tags, the offline rows at
// 60%, the count, the empty state, Closed folded, and a ticket on another
// server opened on ITS server's Home scope.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { createStore } from 'zustand/vanilla'
import type { HomeTicketsState } from '@/stores/home-tickets'
import type { FeedbackListRow, FeedbackStatus } from './feedback-api'

const h = vi.hoisted(() => ({
  engine: null as unknown,
  refresh: vi.fn(async () => undefined),
  setShowClosed: vi.fn(async () => undefined),
  opened: [] as Array<{ id: string; scopeId: string | null; elsewhere: boolean; homeView: string | null; cue: string | null }>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/stores/home-tickets-instance', () => ({
  homeTicketsEngine: () => h.engine,
  useHomeTicketsHold: () => undefined,
}))
vi.mock('./FeedbackItemView', async () => {
  const scope = await import('./ticket-scope')
  return {
    FeedbackItemView: ({ id }: { id: string }) => {
      const sc = scope.useTicketScope()
      const elsewhere = scope.useTicketIsElsewhere()
      const cue = scope.useTicketServerCue()
      h.opened.push({ id, scopeId: sc.id, elsewhere, homeView: sc.homeView ?? null, cue: cue?.label ?? null })
      return <div data-testid="detail">{id}</div>
    },
  }
})

import { HomeTicketsView, homeTicketsEmptyLine } from './HomeTicketsView'
import { tagRows, type HomeTicketServer } from '@/lib/home-tickets'
import { useConnectHostStore } from '@/stores/connect-host'

function row(id: string, status: FeedbackStatus, updatedAt: number, agent = 'scout'): FeedbackListRow {
  return {
    id,
    projectId: 'p',
    sessionId: null,
    sessionKind: null,
    agentName: agent,
    kind: 'question',
    title: `T ${id}`,
    body: null,
    options: null,
    priority: 0,
    status,
    answer: null,
    createdAt: updatedAt,
    updatedAt,
    answeredAt: null,
    commentCount: 0,
    assignees: ['owner'],
    projectPath: '/w',
    projectName: 'w',
    linked: true,
  }
}

function srv(hostKey: string, label: string, state: HomeTicketServer['state'], rows: FeedbackListRow[], fetchedAt: number | null = Date.now()): HomeTicketServer {
  return { hostKey, label, state, rows: tagRows(hostKey, label, rows), count: null, fetchedAt, detail: null }
}

function mount(servers: Record<string, HomeTicketServer>, order: string[]): void {
  const store = createStore<HomeTicketsState>(() => ({ servers, order, showClosed: false, revision: 0, lists: true }))
  h.engine = { store, refresh: h.refresh, setShowClosed: h.setShowClosed, acquire: () => () => {} }
  render(<HomeTicketsView />)
}

afterEach(() => {
  cleanup()
  h.opened = []
  h.refresh.mockClear()
  h.setShowClosed.mockClear()
})

describe('Home Tickets', () => {
  it('notes above the sections; Waiting on you, then Answered; tags; offline rows at 60%; the count', () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
    mount(
      {
        local: srv('local', 'This computer', 'live', [row('a', 'waiting', 10), row('b', 'answered', 50)]),
        studio: srv('studio', 'studio', 'live', [row('c', 'needs_discussion', 30, 'Mosaic')]),
        lab: srv('lab', 'lab.k2.dev', 'offline', [row('d', 'waiting', 20)], Date.now() - 3 * 60_000),
        sign: srv('sign', 'signin.k2.dev', 'sign-in', [], null),
        old: srv('old', 'old.k2.dev', 'update-needed', [], null),
        na: srv('na', 'na.k2.dev', 'no-access', [], null),
        chk: srv('chk', 'chk.k2.dev', 'checking', [], null),
      },
      ['local', 'studio', 'lab', 'sign', 'old', 'na', 'chk'],
    )
    const notes = Array.from(document.querySelectorAll('[data-home-tickets-note]')).map((n) => n.textContent)
    expect(notes).toEqual([
      expect.stringContaining('lab.k2.dev didn’t answer. Showing its tickets as of 3 min ago.'),
      expect.stringContaining('Sign in to signin.k2.dev to see its tickets.'),
      expect.stringContaining('Update old.k2.dev to see its tickets.'),
      expect.stringContaining('Your login on na.k2.dev can’t see tickets.'),
      expect.stringContaining('Checking chk.k2.dev…'),
    ])
    const waiting = document.querySelector('[data-home-tickets-group="waiting"]') as HTMLElement
    expect(Array.from(waiting.querySelectorAll('[data-home-ticket-row]')).map((e) => e.getAttribute('data-home-ticket-row'))).toEqual([
      'studio|c',
      'lab|d',
      'local|a',
    ])
    const answered = document.querySelector('[data-home-tickets-group="answered"]') as HTMLElement
    expect(within(answered).getByText('T b')).toBeTruthy()
    expect(document.querySelector('[data-home-ticket-row="lab|d"]')?.className).toContain('opacity-60')
    expect(document.querySelector('[data-home-ticket-row="studio|c"] [data-home-server-tag]')?.textContent).toContain('studio')
    expect(screen.getByTestId('home-tickets-count').textContent).toBe('4')
    expect(screen.getByRole('listbox').getAttribute('aria-label')).toBe('Tickets assigned to you, on 7 servers')
    fireEvent.click(screen.getByRole('button', { name: 'Retry lab.k2.dev' }))
    expect(h.refresh).toHaveBeenCalledWith('lab')
  })

  it('one server in view: no tags; a ticket on the window’s server opens as today, another server’s on its Home scope', () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
    mount({ local: srv('local', 'This computer', 'live', [row('a', 'waiting', 10)]) }, ['local'])
    expect(document.querySelector('[data-home-server-tag]')).toBeNull()
    cleanup()
    mount(
      {
        local: srv('local', 'This computer', 'live', [row('a', 'waiting', 10)]),
        'studio.k2.dev': srv('studio.k2.dev', 'studio', 'live', [row('c', 'waiting', 30)]),
      },
      ['local', 'studio.k2.dev'],
    )
    act(() => {
      fireEvent.click(screen.getByText('T a'))
    })
    act(() => {
      fireEvent.click(screen.getByText('T c'))
    })
    const local = h.opened.find((o) => o.id === 'a')
    const remote = h.opened.find((o) => o.id === 'c')
    // Every Home row is pinned to its server by host key, the window’s own
    // included (never the window’s live scope). The window’s own server’s
    // ticket keeps its Thread, terminal and Open in window (not elsewhere);
    // only another server is elsewhere and gets the cues.
    expect(local).toMatchObject({ scopeId: 'host:local', elsewhere: false, homeView: 'tickets', cue: null })
    expect(remote).toMatchObject({ scopeId: 'host:studio.k2.dev', elsewhere: true, homeView: 'tickets', cue: 'studio' })
  })

  it('Closed is folded; opening it reads the closed tickets', () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
    mount({ local: srv('local', 'This computer', 'live', [row('a', 'waiting', 10), row('z', 'resolved', 99)]) }, ['local'])
    expect(screen.queryByText('T z')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Closed/ }))
    expect(screen.getByText('T z')).toBeTruthy()
    expect(h.setShowClosed).toHaveBeenLastCalledWith(true)
    // Folded again: the all-tickets read stops.
    fireEvent.click(screen.getByRole('button', { name: /Closed/ }))
    expect(screen.queryByText('T z')).toBeNull()
    expect(h.setShowClosed).toHaveBeenLastCalledWith(false)
  })

  it('empty: every server answered and nothing is assigned', () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
    mount({ local: srv('local', 'This computer', 'live', []), s: srv('s', 'studio', 'live', []) }, ['local', 's'])
    expect(screen.getByText('Nothing is assigned to you')).toBeTruthy()
    expect(homeTicketsEmptyLine(['This computer', 'studio', 'lab.k2.dev'])).toBe(
      'When an agent on This computer, studio or lab.k2.dev assigns you a ticket, it shows up here.',
    )
    expect(homeTicketsEmptyLine(['a', 'b', 'c', 'd'])).toContain('any of your servers')
  })
})
