// @vitest-environment jsdom
// The header's Sessions button and its tray (the pane minimized, or no room
// for it), and the dock's measure of the room beside the message column.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { SessionsButtonView } from './SessionsButton'
import { SessionsTrayView } from './SessionsTray'
import { measureDock } from './useDockMeasure'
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
    row({ role: 'main', agentName: 'p-website' }),
    row({ agentName: 'tab-pg1', handle: 'reviewer', state: 'waiting' }),
    row({ agentName: 'tab-pg2', handle: 'test-runner', state: 'working' }),
    row({ agentName: 'tab-pg3', handle: 'docs' }),
  ],
  ended: [],
  sidecars: { live: 3, cap: 8 },
  activity: { rows: new Map(), unseenDone: new Map() },
  unread: () => null,
  nowMs: Date.now(),
})

describe('the Sessions button', () => {
  it('guard: the list glyph, the count and the needs-you dot; says what it holds', () => {
    const onToggle = vi.fn()
    render(<SessionsButtonView floating count={4} needsYou={1} open={false} onToggle={onToggle} />)
    const b = screen.getByRole('button', { name: 'Sessions: 4, 1 needs you' })
    expect(b.getAttribute('aria-expanded')).toBe('false')
    expect(b.getAttribute('aria-haspopup')).toBe('dialog')
    expect(b.textContent).toContain('4')
    expect(b.querySelector('[data-sessions-button-ny]')).not.toBeNull()
    expect(b.getAttribute('data-k2-float')).toBe('pill')
    fireEvent.click(b)
    expect(onToggle).toHaveBeenCalled()
    cleanup()
    render(<SessionsButtonView floating={false} count={2} needsYou={0} open onToggle={onToggle} />)
    const c = screen.getByRole('button', { name: 'Sessions: 2' })
    expect(c.querySelector('[data-sessions-button-ny]')).toBeNull()
    expect(c.getAttribute('aria-expanded')).toBe('true')
  })
})

describe('the tray', () => {
  function tray(over: Partial<React.ComponentProps<typeof SessionsTrayView>> = {}) {
    const props = {
      model: MODEL,
      shownAgent: 'tab-pg2',
      workspaceName: 'website',
      anchor: { right: 1400, bottom: 60 },
      onPick: vi.fn(),
      onMenu: vi.fn(),
      onNew: vi.fn(),
      onClose: vi.fn(),
      ...over,
    }
    render(<SessionsTrayView {...props} />)
    return props
  }

  it('guard: tray uses the popover float material', () => {
    tray()
    const d = screen.getByRole('dialog', { name: 'Sessions' })
    expect(d.getAttribute('data-float')).toBe('popover')
    expect(d.getAttribute('data-material')).not.toBeNull()
    expect(d.hasAttribute('data-sessions-tray')).toBe(true)
  })

  it('drops 12px below the button, right edges aligned', () => {
    tray()
    const d = screen.getByRole('dialog', { name: 'Sessions' })
    expect(d.style.top).toBe('72px')
    // 240 wide, its right edge on the button's.
    expect(d.style.left).toBe('1160px')
  })

  it('guard: a listbox with a tick on the one shown; Enter picks; Esc closes', () => {
    const p = tray()
    const list = screen.getByRole('listbox', { name: 'Sessions in website' })
    const sel = screen.getAllByRole('option').filter((o) => o.getAttribute('aria-selected') === 'true')
    expect(sel.map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg2'])
    expect(sel[0].querySelector('[data-tray-tick]')).not.toBeNull()
    fireEvent.keyDown(list, { key: 'ArrowDown' })
    fireEvent.keyDown(list, { key: 'Enter' })
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg3' }))
    fireEvent.keyDown(list, { key: 'Escape' })
    expect(p.onClose).toHaveBeenCalled()
  })

  it('a press outside closes it', () => {
    const p = tray()
    fireEvent.mouseDown(document.body)
    expect(p.onClose).toHaveBeenCalled()
  })
})

describe('measureDock', () => {
  function rect(el: Element, r: { left: number; top: number; right: number; bottom: number }): void {
    el.getBoundingClientRect = () => ({ ...r, width: r.right - r.left, height: r.bottom - r.top, x: r.left, y: r.top, toJSON: () => r }) as DOMRect
  }
  /** The column: the tab bodies, and the dock beside them (a sibling layer). */
  function host(withBox: { left: number; right: number } | null): HTMLElement {
    document.body.innerHTML = ''
    const col = document.createElement('div')
    col.innerHTML = `<div data-tab-id="chat"><div data-session-header=""><div></div><div data-right=""></div></div>${withBox ? '<div data-testid="agent-session-thread-compose-box"></div>' : ''}</div><div data-dock=""></div>`
    document.body.appendChild(col)
    const h = col.querySelector('[data-dock]') as HTMLElement
    rect(h, { left: 0, top: 100, right: 1400, bottom: 900 })
    rect(col.querySelector('[data-right]') as Element, { left: 1200, top: 108, right: 1388, bottom: 138 })
    const box = col.querySelector('[data-testid="agent-session-thread-compose-box"]')
    if (box && withBox) rect(box, { left: withBox.left, top: 820, right: withBox.right, bottom: 870 })
    return h
  }

  it('guard: Thread view with a capped column: the margin right of it', () => {
    const m = measureDock(host({ left: 290, right: 1110 }), 'chat')
    expect(m).toMatchObject({ margin: 290, headerBottom: 38, boxTop: 720, width: 1400, height: 800 })
  })

  it('guard: Terminal and Chatter views (no message box) and Full width (the column fills the body) leave no margin', () => {
    expect(measureDock(host(null), 'chat').margin).toBe(0)
    expect(measureDock(host({ left: 12, right: 1388 }), 'chat').margin).toBe(12)
  })
})
