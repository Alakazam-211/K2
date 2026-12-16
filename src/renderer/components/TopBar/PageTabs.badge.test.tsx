// @vitest-environment jsdom
// prd-tickets-badge-orphans TB8/TB17 + Appa A3 — what the Tickets tab badge
// paints for each store state: a fresh count; the last count dimmed with
// "may be out of date"; a dimmed `?` on a server too old to count; nothing
// for a 0 (fresh or stale).
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))

import { PageTab, badgeText, ticketsBadgeProps } from './PageTabs'

afterEach(() => cleanup())

function renderTickets(state: { waitingCount: number; waitingStale: boolean; waitingUnsupported: boolean }): void {
  const p = ticketsBadgeProps(state)
  render(
    <PageTab
      selected={false}
      onSelect={vi.fn()}
      badge={p.badge}
      badgeStale={p.badgeStale}
      badgeTitle={p.badgeTitle}
      title="Tickets"
    >
      Tickets
    </PageTab>,
  )
}

describe('Tickets badge', () => {
  it('a fresh count shows the number, not dimmed, no tooltip', () => {
    renderTickets({ waitingCount: 2, waitingStale: false, waitingUnsupported: false })
    const b = screen.getByTestId('page-tab-badge')
    expect(b.textContent).toBe('2')
    expect(b.dataset.stale).toBe('false')
    expect(b.className).not.toContain('opacity-50')
    expect(b.getAttribute('title')).toBeNull()
  })

  it('a stale count keeps the number, dimmed, with "may be out of date"', () => {
    renderTickets({ waitingCount: 2, waitingStale: true, waitingUnsupported: false })
    const b = screen.getByTestId('page-tab-badge')
    expect(b.textContent).toBe('2')
    expect(b.dataset.stale).toBe('true')
    expect(b.className).toContain('opacity-50')
    expect(b.getAttribute('title')).toBe('Tickets count may be out of date')
  })

  it('a server without tickets-list-all shows a dimmed ? with "too old to count tickets"', () => {
    renderTickets({ waitingCount: 0, waitingStale: false, waitingUnsupported: true })
    const b = screen.getByTestId('page-tab-badge')
    expect(b.textContent).toBe('?')
    expect(b.dataset.stale).toBe('true')
    expect(b.className).toContain('opacity-50')
    expect(b.getAttribute('title')).toBe('This server is too old to count tickets')
  })

  it('a 0 shows no badge, fresh or stale (the reset after a server switch)', () => {
    renderTickets({ waitingCount: 0, waitingStale: false, waitingUnsupported: false })
    expect(screen.queryByTestId('page-tab-badge')).toBeNull()
    cleanup()
    renderTickets({ waitingCount: 0, waitingStale: true, waitingUnsupported: false })
    expect(screen.queryByTestId('page-tab-badge')).toBeNull()
  })

  it('badgeText caps at 99+', () => {
    expect(badgeText(100)).toBe('99+')
    expect(badgeText(99)).toBe('99')
    expect(badgeText(undefined)).toBeNull()
    expect(badgeText('?')).toBe('?')
  })
})

describe('where the badge sits', () => {
  it('guard: the badge is pinned by its start edge, so longer counts grow outwards, never back over the icon', () => {
    for (const badge of [1, 12, 120, '?'] as const) {
      cleanup()
      render(
        <PageTab selected={false} onSelect={vi.fn()} badge={badge} title="Tickets">
          Tickets
        </PageTab>,
      )
      const classes = screen.getByTestId('page-tab-badge').className.split(/\s+/)
      // A one-digit badge's start edge: 2px past the tab's end, less its 14px.
      expect(classes).toContain('start-[calc(100%_+_2px_-_14px)]')
      expect(classes).toContain('min-w-[14px]')
      expect(classes).toContain('-top-0.5')
      // Never pinned by its end edge, physical or logical.
      expect(classes.filter((c) => /^-?(right|end|left)-/.test(c))).toEqual([])
    }
  })

  it('guard: the badge sits one step above the tabs, so the next tab\'s hover fill never covers it', () => {
    render(
      <PageTab selected={false} onSelect={vi.fn()} badge={120} title="Tickets">
        Tickets
      </PageTab>,
    )
    expect(screen.getByTestId('page-tab-badge').className.split(/\s+/)).toContain('z-[1]')
    // The tab sets no stacking of its own, so the lift reaches its neighbours.
    expect(screen.getByRole('button').className.split(/\s+/).filter((c) => /^-?z-/.test(c))).toEqual([])
  })

  it('guard: what the badge says is unchanged', () => {
    expect(badgeText(undefined)).toBeNull()
    expect(badgeText(0)).toBeNull()
    expect(badgeText(-3)).toBeNull()
    expect(badgeText(1)).toBe('1')
    expect(badgeText(12)).toBe('12')
    expect(badgeText(99)).toBe('99')
    expect(badgeText(100)).toBe('99+')
    expect(badgeText('?')).toBe('?')
  })
})
