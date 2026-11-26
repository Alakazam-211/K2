// @vitest-environment jsdom
// Reminders in the Heartbeats drawer: the time reads like a heartbeat's
// "Next run" (short, with the year only when it isn't this year), the text
// wraps to two lines instead of truncating to one, and the row keeps the
// same inset as the heartbeat rows below it.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, waitFor } from '@testing-library/react'

const daemon = vi.hoisted(() => ({ rows: [] as unknown[], calls: [] as Array<[string, unknown]> }))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, params?: unknown) => {
    daemon.calls.push([route, params])
    if (route === 'heartbeat/reminder/list') return daemon.rows
    throw new Error(`unexpected route ${route}`)
  }),
  daemonCliPost: vi.fn(async () => {
    throw new Error('the drawer must not post')
  }),
}))
vi.mock('@/stores/session-events', () => ({
  subscribeToWorkspaceTabEvents: () => () => undefined,
}))

import { RemindersList, reminderWhen } from './RemindersList'
import { fakeScope } from '@/test-utils/fake-scope'

// A fixed local "now": Wed 2026-10-07 14:00:00 local time.
const NOW = new Date(2026, 9, 7, 14, 0, 0).getTime()
const iso = (y: number, mo: number, d: number, h: number, mi = 0): string =>
  new Date(y, mo, d, h, mi).toISOString()

afterEach(() => {
  cleanup()
  daemon.rows = []
  daemon.calls = []
})

describe('reminderWhen: short, like a heartbeat’s Next run', () => {
  it('today, tomorrow and this week use the day words', () => {
    expect(reminderWhen(iso(2026, 9, 7, 21), NOW)).toBe('Today 9:00 PM')
    expect(reminderWhen(iso(2026, 9, 8, 9), NOW)).toBe('Tomorrow 9:00 AM')
    expect(reminderWhen(iso(2026, 9, 12, 9, 30), NOW)).toBe('Mon 9:30 AM')
  })

  it('later this year is month and day, no year', () => {
    expect(reminderWhen(iso(2026, 11, 2, 9), NOW)).toBe('Dec 2 9:00 AM')
  })

  it('another year carries the year', () => {
    expect(reminderWhen(iso(2027, 9, 26, 9, 30), NOW)).toBe('Oct 26, 2027 9:30 AM')
  })

  it('a past time (a finished reminder) is month and day, never a weekday', () => {
    expect(reminderWhen(iso(2026, 9, 7, 9), NOW)).toBe('Today 9:00 AM')
    expect(reminderWhen(iso(2026, 9, 5, 9), NOW)).toBe('Oct 5 9:00 AM')
  })

  it('empty and unreadable values pass through', () => {
    expect(reminderWhen(null, NOW)).toBe('')
    expect(reminderWhen('soon', NOW)).toBe('soon')
  })
})

describe('the drawer list', () => {
  const LONG = 'Check the nightly report and post a short summary of anything that failed to the team thread'

  it('renders pending rows with two-line text, the full text on hover and the full date on hover', async () => {
    daemon.rows = [
      { name: 'r1', text: LONG, fireAt: '2026-12-02T15:00:00Z', tz: null, state: 'pending', firedAt: null },
      { name: 'r2', text: 'Done one', fireAt: null, tz: null, state: 'fired', firedAt: '2026-10-01T15:00:00Z' },
    ]
    const view = render(<RemindersList scope={fakeScope('b.k2.dev')} projectPath="/w" manage={false} />)
    await waitFor(() => {
      expect(view.getAllByTestId('reminder-row')).toHaveLength(2)
    })
    expect(daemon.calls).toEqual([['heartbeat/reminder/list', { project: '/w' }]])

    const text = view.getAllByTestId('reminder-text')[0]
    expect(text.textContent).toBe(LONG)
    expect(text.getAttribute('title')).toBe(LONG)
    expect(text.className).toContain('line-clamp-2')
    expect(text.className).toContain('[overflow-wrap:anywhere]')
    expect(text.className).toContain('flex-1')
    expect(text.className).not.toContain('truncate')

    const when = view.getAllByTestId('reminder-when')[0]
    expect(when.className).toContain('tabular-nums')
    expect(when.className).toContain('flex-shrink-0')
    expect(when.getAttribute('title')).toBe(
      new Date('2026-12-02T15:00:00Z').toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }),
    )

    // The same inset and top alignment as the heartbeat rows.
    const row = view.getAllByTestId('reminder-row')[0]
    expect(row.className).toContain('px-1')
    expect(row.className).toContain('items-start')
    expect(view.queryByRole('button', { name: 'Cancel' })).toBeNull()
  })

  it('renders nothing when no reminder is pending', async () => {
    daemon.rows = [{ name: 'r2', text: 'Done one', fireAt: null, tz: null, state: 'fired', firedAt: null }]
    const view = render(<RemindersList scope={fakeScope('b.k2.dev')} projectPath="/w" manage={false} />)
    await waitFor(() => {
      expect(daemon.calls.length).toBe(1)
    })
    expect(view.queryByTestId('reminders-list')).toBeNull()
  })
})
