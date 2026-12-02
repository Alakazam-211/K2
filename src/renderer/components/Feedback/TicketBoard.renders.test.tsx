// @vitest-environment jsdom
// The Tickets list draws only what changed. Heavy users have hundreds to a
// thousand tickets, so:
//   - the 30 s clock moves the age labels and redraws no card;
//   - picking a ticket redraws only the old and the new pick;
//   - a roster update about one person redraws only their chips;
//   - Resolved and Dismissed start folded, their cards not drawn until
//     opened (the open ticket's card stays in view).
// A card's draws are counted through `cardSummary` (each card calls it once
// per draw, with its own body); the chips' through PresenceChip.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import React from 'react'
import type { FeedbackListRow, FeedbackShow } from './feedback-api'

const h = vi.hoisted(() => ({
  cardDraws: new Map<string, number>(),
  chipDraws: new Map<string, number>(),
  fetchFeedbackShow: vi.fn(),
  fetchFeedbackBrief: vi.fn(async () => null),
}))

vi.mock('./feedback-api', async () => {
  const actual = await vi.importActual<typeof import('./feedback-api')>('./feedback-api')
  return {
    ...actual,
    fetchFeedbackShow: h.fetchFeedbackShow,
    fetchFeedbackBrief: h.fetchFeedbackBrief,
    cardSummary: (body: string | null | undefined) => {
      const key = body ?? ''
      h.cardDraws.set(key, (h.cardDraws.get(key) ?? 0) + 1)
      return actual.cardSummary(body)
    },
  }
})
vi.mock('@/components/Presence/PresenceChip', async () => {
  const actual = await vi.importActual<typeof import('@/components/Presence/PresenceChip')>(
    '@/components/Presence/PresenceChip',
  )
  function CountingChip(props: React.ComponentProps<typeof actual.PresenceChip>): React.JSX.Element {
    h.chipDraws.set(props.name, (h.chipDraws.get(props.name) ?? 0) + 1)
    return <actual.PresenceChip {...props} />
  }
  return { ...actual, PresenceChip: CountingChip }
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
vi.mock('@/hooks/useElementWidth', () => ({ useElementWidth: (el: HTMLElement | null) => (el ? 1600 : 0) }))

import { TicketBoard } from './TicketBoard'
import { writeTicketOpenOn } from '@/lib/ticket-open-pref'
import { primaryScope } from '@/kessel/server-scope'
import { usePresenceStore } from '@/stores/presence'

const NOW = 1_759_241_200

function makeRow(id: string, over: Partial<FeedbackListRow>): FeedbackListRow {
  return {
    id,
    projectId: 'p1',
    sessionId: null,
    sessionKind: null,
    agentName: 'ada',
    kind: 'question',
    title: `Ticket ${id.slice(0, 4)}`,
    body: `Body of ${id.slice(0, 4)}`,
    options: null,
    priority: 3,
    status: 'waiting',
    answer: null,
    createdAt: NOW - 3600,
    updatedAt: NOW - 3600,
    answeredAt: null,
    commentCount: 1,
    assignees: ['owner'],
    projectPath: '/ws',
    projectName: 'Alpha',
    linked: true,
    ...over,
  }
}

// 40 s old: "just now", and "1m ago" one tick later.
const a = makeRow('aaaa0000-0000-4000-8000-00000000000a', { assignees: ['ann'], createdAt: NOW - 40 })
const b = makeRow('bbbb0000-0000-4000-8000-00000000000b', { assignees: ['bob'] })
const c = makeRow('cccc0000-0000-4000-8000-00000000000c', { status: 'answered' })
const d = makeRow('dddd0000-0000-4000-8000-00000000000d', { status: 'planned' })
const r1 = makeRow('eeee0000-0000-4000-8000-00000000000e', { status: 'resolved' })
const r2 = makeRow('ffff0000-0000-4000-8000-00000000000f', { status: 'resolved' })
const x1 = makeRow('abab0000-0000-4000-8000-0000000000ab', { status: 'dismissed' })
const OPEN = [a, b, c, d]
const ALL = [...OPEN, r1, r2, x1]

const draws = (r: FeedbackListRow): number => h.cardDraws.get(r.body ?? '') ?? 0
const card = (r: FeedbackListRow): HTMLElement | undefined =>
  screen.queryAllByTestId('ticket-card').find((el) => el.getAttribute('data-ticket-id') === r.id)
const toggle = (label: string): HTMLElement =>
  screen.getAllByTestId('ticket-section-toggle').find((el) => el.getAttribute('data-section') === label)!

/** Ticks of the board's 30 s clock, run by hand (no real interval). */
let ticks: (() => void)[] = []
let nowMs = NOW * 1000
let threadOff: { mockRestore: () => void } | null = null

beforeEach(() => {
  localStorage.clear()
  writeTicketOpenOn('all')
  h.cardDraws.clear()
  h.chipDraws.clear()
  ticks = []
  nowMs = NOW * 1000
  vi.spyOn(Date, 'now').mockImplementation(() => nowMs)
  // The 30 s clock is captured; any other interval (the test library's
  // polling) runs as usual.
  const realSet = window.setInterval.bind(window)
  vi.spyOn(window, 'setInterval').mockImplementation(((fn: () => void, ms?: number) => {
    if (ms !== 30_000) return realSet(fn, ms)
    ticks.push(fn)
    return -1
  }) as typeof window.setInterval)
  h.fetchFeedbackShow.mockImplementation(async (id: string): Promise<FeedbackShow> => {
    const r = ALL.find((x) => x.id === id) ?? a
    return { ...r, workspace: r.projectName, projectPath: r.projectPath, canonicalSessionId: null, comments: [] }
  })
  const scope = primaryScope()
  const supports = scope.serverSupports.bind(scope)
  threadOff = vi.spyOn(scope, 'serverSupports').mockImplementation((f) => f !== 'ticket-thread-v1' && supports(f))
  usePresenceStore.setState({
    colors: { ann: '#3a9e96', bob: '#6a6fc8' },
    names: { ann: { firstName: 'Ann' }, bob: { firstName: 'Bob' } },
  })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  threadOff = null
})

/** Draw the board and wait until who "me" is has landed (it redraws every
 *  card once), then zero the counters. */
async function settledBoard(rows: FeedbackListRow[], initialSelectedId: string | null = null): Promise<void> {
  render(<TicketBoard rows={rows} error={null} revision={0} onMutated={() => {}} initialSelectedId={initialSelectedId} />)
  await waitFor(() => expect(document.querySelectorAll('[data-scope-count]')).toHaveLength(3))
  if (initialSelectedId) await screen.findByTestId('ticket-detail')
  h.cardDraws.clear()
  h.chipDraws.clear()
}

describe('the 30 s clock', () => {
  it('moves the age labels and redraws no card', async () => {
    await settledBoard(OPEN)
    const age = (): string => within(card(a)!).getByTestId('card-age').textContent ?? ''
    expect(age()).toBe('just now')
    expect(ticks.length).toBeGreaterThan(0)
    act(() => {
      nowMs += 30_000
      for (const t of ticks) t()
    })
    expect(age()).toBe('1m ago')
    for (const r of OPEN) expect(draws(r), r.id).toBe(0)
  })
})

describe('picking a ticket', () => {
  it('redraws only the old and the new pick', async () => {
    await settledBoard(OPEN, b.id)
    fireEvent.click(card(c)!)
    await waitFor(() => expect(card(c)!.getAttribute('aria-selected')).toBe('true'))
    expect(draws(b)).toBeGreaterThan(0)
    expect(draws(c)).toBeGreaterThan(0)
    expect(draws(a)).toBe(0)
    expect(draws(d)).toBe(0)
  })
})

describe('presence', () => {
  it('a colour change for the person on ticket A redraws no card and leaves ticket B’s chips alone', async () => {
    await settledBoard(OPEN)
    act(() => {
      const s = usePresenceStore.getState()
      usePresenceStore.setState({ colors: { ...s.colors, ann: '#c45a86' } })
    })
    expect(h.chipDraws.get('ann') ?? 0).toBeGreaterThan(0)
    expect(h.chipDraws.get('bob') ?? 0).toBe(0)
    for (const r of OPEN) expect(draws(r), r.id).toBe(0)
  })

  it('a roster update that replaces the maps with the same values redraws no chip', async () => {
    await settledBoard(OPEN)
    act(() => {
      usePresenceStore.setState({
        colors: { ann: '#3a9e96', bob: '#6a6fc8', zed: '#64778f' },
        names: { ann: { firstName: 'Ann' }, bob: { firstName: 'Bob' }, zed: { firstName: 'Zed' } },
      })
    })
    expect(h.chipDraws.size).toBe(0)
  })
})

describe('Resolved and Dismissed', () => {
  it('start folded, with their counts, and their cards are drawn only once opened', async () => {
    await settledBoard(ALL)
    const resolved = toggle('Resolved')
    const dismissed = toggle('Dismissed')
    expect(resolved.getAttribute('aria-expanded')).toBe('false')
    expect(dismissed.getAttribute('aria-expanded')).toBe('false')
    expect(resolved.textContent).toContain('2')
    expect(dismissed.textContent).toContain('1')
    for (const r of [r1, r2, x1]) expect(card(r), r.id).toBeUndefined()
    for (const r of [r1, r2, x1]) expect(draws(r), r.id).toBe(0)
    for (const r of OPEN) expect(card(r), r.id).toBeDefined()

    fireEvent.click(resolved)
    expect(toggle('Resolved').getAttribute('aria-expanded')).toBe('true')
    expect(card(r1)).toBeDefined()
    expect(card(r2)).toBeDefined()
    expect(card(x1)).toBeUndefined()

    fireEvent.click(toggle('Resolved'))
    expect(card(r1)).toBeUndefined()
  })

  it('the open ticket’s card stays in view under its folded header', async () => {
    await settledBoard(ALL, r1.id)
    expect(toggle('Resolved').getAttribute('aria-expanded')).toBe('false')
    expect(card(r1)?.getAttribute('aria-selected')).toBe('true')
    expect(card(r2)).toBeUndefined()
  })
})
