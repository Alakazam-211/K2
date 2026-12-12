// @vitest-environment jsdom
// The floating Sessions pane's list: Primary in its own group, a divider,
// "Sidecars", a collapsed "Other"; a listbox (↑/↓, Home/End, Enter); the
// footer from the roster; ⋯ and right-click open the row menu.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { SessionsPaneView } from './SessionsPane'
import { buildSessionsModel } from '@/lib/sessions-model'
import type { RosterRow } from '@/stores/session-roster'

afterEach(cleanup)

function row(over: Partial<RosterRow>): RosterRow {
  return {
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }
}

const MODEL = buildSessionsModel({
  rows: [
    row({ role: 'main', agentName: 'p-website', address: 'website' }),
    row({ agentName: 'tab-pg1', handle: 'reviewer', address: 'website/reviewer', state: 'waiting' }),
    row({ agentName: 'tab-pg2', handle: 'test-runner', cli: 'codex', state: 'working' }),
    row({ agentName: 'tab-pg3', handle: 'docs', role: 'chat' }),
    row({ agentName: 'tab-pg4', handle: 'fix-nav', role: 'worktree', branch: 'fix/nav' }),
  ],
  ended: [],
  sidecars: { live: 3, cap: 8 },
  activity: { rows: new Map(), unseenDone: new Map() },
  unread: () => null,
  nowMs: Date.now(),
})

function pane(over: Partial<React.ComponentProps<typeof SessionsPaneView>> = {}) {
  const props = {
    model: MODEL,
    shownAgent: 'p-website',
    workspaceName: 'website',
    onPick: vi.fn(),
    onMenu: vi.fn(),
    onNew: vi.fn(),
    onMinimize: vi.fn(),
    ...over,
  }
  render(<SessionsPaneView {...props} />)
  return props
}

describe('SessionsPaneView', () => {
  it('guard: Primary first in its own group, then a divider, Sidecars, and Other collapsed with a count', () => {
    pane()
    const list = screen.getByRole('listbox', { name: 'Sessions in website' })
    const groups = within(list).getAllByRole('group')
    expect(groups.map((g) => g.getAttribute('aria-label'))).toEqual(['Primary', 'Sidecars', 'Other'])
    expect(within(groups[0]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['p-website'])
    expect(within(list).getAllByRole('separator')).toHaveLength(1)
    expect(within(groups[1]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg1', 'tab-pg2', 'tab-pg3'])
    // Other is collapsed: its rows aren't options until it opens.
    expect(within(groups[2]).queryAllByRole('option')).toHaveLength(0)
    const toggle = screen.getByRole('button', { name: /Other/ })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(toggle.textContent).toContain('1')
    fireEvent.click(toggle)
    expect(within(groups[2]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg4'])
    // The header: Sessions and the count; + and minimize.
    expect(screen.getByText('Sessions')).not.toBeNull()
    expect(screen.getByRole('button', { name: 'New session' })).not.toBeNull()
    expect(screen.getByRole('button', { name: 'Minimize Sessions' })).not.toBeNull()
  })

  it('guard: the shown session is the selected option; rows say their state', () => {
    pane({ shownAgent: 'tab-pg2' })
    const sel = screen.getAllByRole('option').filter((o) => o.getAttribute('aria-selected') === 'true')
    expect(sel.map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg2'])
    expect(screen.getByText('Needs you')).not.toBeNull()
    expect(screen.getByText('Working')).not.toBeNull()
    expect(screen.getByText('Codex')).not.toBeNull()
  })

  it('guard: listbox keys move and Enter swaps', () => {
    const p = pane()
    const list = screen.getByRole('listbox')
    list.focus()
    // Starts on the shown row.
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: 'ArrowDown' })
    expect(list.getAttribute('aria-activedescendant')).toContain('tab-pg1')
    fireEvent.keyDown(list, { key: 'ArrowDown' })
    fireEvent.keyDown(list, { key: 'Enter' })
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg2' }))
    fireEvent.keyDown(list, { key: 'End' })
    expect(list.getAttribute('aria-activedescendant')).toContain('tab-pg3')
    fireEvent.keyDown(list, { key: 'Home' })
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: 'ArrowUp' })
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: ' ' })
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'p-website' }))
  })

  it('a click swaps; ⋯ and right-click open the row menu', () => {
    const p = pane()
    fireEvent.click(screen.getAllByRole('option')[1])
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg1' }))
    fireEvent.click(screen.getByRole('button', { name: 'More for reviewer' }))
    expect(p.onMenu).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg1' }))
    fireEvent.contextMenu(screen.getAllByRole('option')[2])
    expect(p.onMenu).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg2' }))
    fireEvent.click(screen.getByRole('button', { name: 'Minimize Sessions' }))
    expect(p.onMinimize).toHaveBeenCalled()
  })

  it('guard: footer reads live of cap from the roster', () => {
    pane()
    expect(screen.getByText('3 of 8 sidecars')).not.toBeNull()
    cleanup()
    pane({ model: { ...MODEL, footer: null } })
    expect(screen.queryByText(/sidecars$/)).toBeNull()
  })

  it('guard: the ring and ⋯ show for the keyboard (:focus-visible) and hover only, never because a click left focus there', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).not.toMatch(/:focus-within/)
    expect(css).not.toMatch(/:focus\b(?!-)/)
    const blocks = css.split('}').map((b) => {
      const [sel, body = ''] = b.split('{')
      return { parts: sel.split(',').map((x) => x.trim()).filter(Boolean), body }
    })
    // Every rule that shows ⋯ is a hover, a :focus-visible or an open menu.
    const shows = blocks.filter((b) => /display:\s*inline-flex/.test(b.body) && b.parts.some((p) => p.endsWith('[data-session-more]')))
    expect(shows.length).toBeGreaterThan(0)
    for (const b of shows) for (const p of b.parts) expect(p, p).toMatch(/:hover|:focus-visible|\[data-menu-open\]/)
    // The keyboard ring on the active row is :focus-visible only.
    const rings = blocks.filter((b) => /box-shadow/.test(b.body) && b.parts.some((p) => p.includes('[data-active]')))
    expect(rings.length).toBeGreaterThan(0)
    for (const b of rings) for (const p of b.parts) expect(p, p).toMatch(/:focus-visible/)
  })
})
