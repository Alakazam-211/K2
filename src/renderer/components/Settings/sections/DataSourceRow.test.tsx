// @vitest-environment jsdom
// Settings → Data: a source row's ⋯ menu is the shared row menu: it names
// its state for assistive tech, Esc and a press outside close it, and
// Remove is marked destructive (quiet at rest, red when lit).

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

import { DataSourceRow } from './DataSourceRow'
import type { SourceListRow, SourceResult } from '@/lib/sources/sources-types'
import type { ServerScope } from '@/kessel/server-scope'

afterEach(() => cleanup())

const VIEW = {
  name: 'fleet',
  label: 'Fleet boxes',
  kind: 'http-json',
  status: 'active',
  health: 'ok',
  phase: 'live',
  display: 'ok',
  reason: null,
  reasonText: null,
  httpStatus: null,
  soft: { count: 0, of: 3 },
  serverNow: 1_760_000_100,
  updatedAt: 1_760_000_060,
  checkedAt: 1_760_000_060,
  nextAt: 1_760_000_120,
  hardSince: null,
  recoveredAt: null,
  gap: null,
  muted: null,
  simulated: null,
  pinned: false,
  keep: 'values',
  masked: false,
  link: null,
  fields: {},
  items: [],
  counts: { ok: 18, warn: 0, crit: 0, unknown: 2 },
  rev: 9,
} as unknown as SourceResult

const ROW: SourceListRow = {
  name: 'fleet',
  label: 'Fleet boxes',
  status: 'active',
  madeBy: 'agent:p-web',
  secret: null,
  pinned: false,
  keep: 'values',
  viewers: 'member',
  agentAccess: 'values',
  everySecs: 60,
  targets: 20,
  triggers: 1,
  view: VIEW,
} as SourceListRow

function draw(): void {
  render(
    <>
      <button type="button" data-testid="page">Page</button>
      <DataSourceRow
        scope={{ id: 'primary', isPrimary: true } as unknown as ServerScope}
        row={ROW}
        open={null}
        onOpen={() => {}}
        onReview={() => {}}
        onChanged={() => {}}
        onError={() => {}}
        onNote={() => {}}
      />
    </>,
  )
}

function openMenu(): HTMLElement {
  const trigger = screen.getByTestId('sources-row-menu')
  fireEvent.click(trigger)
  expect(trigger.getAttribute('aria-haspopup')).toBe('menu')
  expect(trigger.getAttribute('aria-expanded')).toBe('true')
  return screen.getByRole('menu')
}

describe('guard: the Data source ⋯ menu is the shared row menu', () => {
  it('guard: Esc closes it', () => {
    draw()
    const menu = openMenu()
    fireEvent.keyDown(menu, { key: 'Escape' })
    expect(screen.queryByRole('menu')).toBeNull()
  })

  it('guard: a press outside closes it', () => {
    draw()
    openMenu()
    fireEvent.mouseDown(screen.getByTestId('page'))
    fireEvent.pointerDown(screen.getByTestId('page'))
    expect(screen.queryByRole('menu')).toBeNull()
  })

  it('guard: Remove is marked destructive', () => {
    draw()
    openMenu()
    const remove = screen.getByRole('menuitem', { name: 'Remove' })
    expect(remove.className).toContain('hover:text-[var(--color-status-error-soft)]')
  })
})
