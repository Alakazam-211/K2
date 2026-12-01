// @vitest-environment jsdom
import { describe, expect, it, afterEach, beforeEach, vi } from 'vitest'
import { screen, cleanup, act, fireEvent } from '@testing-library/react'
import { COMPOSE_DROP_SURFACE_SELECTOR } from '@/lib/compose-surface-drop'
import { ThreadOverlayColumn } from './ThreadOverlayColumn'
import { ThreadComposeExtrasContext } from './threadComposeExtras'
import { THREAD_LIST_FOOT_GAP_PX, THREAD_LIST_FOOT_VAR } from './threadListFoot'
import { useThreadComposeDrawer } from './threadComposeDrawer'
import type { ThreadTurn } from './overlayThread'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope as overlayPrimaryScope } from '@/kessel/server-scope'

// Home M4: room components read their scope from their room.
const overlayRoom = testRoom({ tabs: {}, scope: overlayPrimaryScope() })

const threadHook = vi.hoisted(() => ({
  items: [] as unknown[],
  error: null as string | null,
  posting: false,
  post: async () => {},
  answer: async () => {},
  voidCard: async () => {},
  hasMore: false,
  loadingOlder: false,
  loaded: true,
  outbox: [] as unknown[],
  loadOlder: async () => {},
}))

vi.mock('./useOverlayThread', () => ({
  useOverlayThread: () => threadHook,
}))

vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { editor: { fontSize: number } }) => unknown) =>
    sel({ editor: { fontSize: 13 } }),
}))

describe('ThreadOverlayColumn', () => {
  afterEach(() => {
    cleanup()
    threadHook.items = []
  })

  it('sets list slot bottom to the compose slot height (compose grow)', () => {
    let height = 40
    const orig = Element.prototype.getBoundingClientRect
    Element.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const node = this as HTMLElement
      if (
        node.getAttribute?.('data-testid') === 'agent-session-thread-compose-slot' ||
        node.closest?.('[data-testid="agent-session-thread-compose-slot"]')
      ) {
        return new DOMRect(0, 0, 100, height)
      }
      return orig.call(this)
    }

    const observers: Array<{ fire: () => void }> = []
    vi.stubGlobal(
      'ResizeObserver',
      class {
        cb: ResizeObserverCallback
        constructor(cb: ResizeObserverCallback) {
          this.cb = cb
          observers.push({
            fire: () => this.cb([] as unknown as ResizeObserverEntry[], this as unknown as ResizeObserver),
          })
        }
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    )

    renderInRoom(overlayRoom, 
      <ThreadOverlayColumn
        addr="sales"
        conversationId="c"
        active
        composeBar={<div data-testid="fake-compose">compose</div>}
      />,
    )
    // The bar floats over the list (Companion's footer fade): the list fills
    // the column and pads its bottom by the dock's height (+ its own 8px).
    // This bar has nothing the band follows, so the band keeps its default
    // top, 6px above the slot: the dock is the bar plus those 6px.
    const slot = screen.getByTestId('agent-session-thread-list-slot')
    expect(slot.className).toContain('inset-0')
    const list = screen.getByTestId('thread-overlay-list')
    expect(list.style.paddingBottom).toBe('var(--thread-list-foot)')
    expect(list.style.getPropertyValue('--thread-list-foot')).toBe('54px')
    // The fade sits behind the bar, under it in paint order, and takes no clicks.
    const compose = screen.getByTestId('agent-session-thread-compose-slot')
    const fade = compose.querySelector('[data-thread-footer-fade]')
    expect(fade?.getAttribute('aria-hidden')).toBe('true')
    expect(compose.firstElementChild).toBe(fade)
    expect((screen.getByTestId('fake-compose').parentElement as HTMLElement).style.zIndex).toBe('1')

    height = 96
    act(() => {
      for (const o of observers) o.fire()
    })
    expect(list.style.getPropertyValue('--thread-list-foot')).toBe('110px')

    Element.prototype.getBoundingClientRect = orig
    vi.unstubAllGlobals()
  })

  it('a host can put its own working strip over the box (a ticket: the agent’s own session)', () => {
    const seen: Array<unknown> = []
    function Probe(): null {
      seen.push(useThreadComposeDrawer()?.turn)
      return null
    }
    const turn = { turnId: 't1', state: 'working' } as unknown as ThreadTurn
    renderInRoom(
      overlayRoom,
      <ThreadComposeExtrasContext.Provider value={{ turn }}>
        <ThreadOverlayColumn addr="ticket:t-1" conversationId="ticket:t-1" active composeBar={<Probe />} />
      </ThreadComposeExtrasContext.Provider>,
    )
    expect(seen.at(-1)).toBe(turn)
  })

  it('a host can put the foot below the list (a ticket): the list ends above it, with no band over it', () => {
    const orig = Element.prototype.getBoundingClientRect
    Element.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const node = this as HTMLElement
      if (node.getAttribute?.('data-testid') === 'agent-session-thread-compose-slot' || node.closest?.('[data-testid="agent-session-thread-compose-slot"]')) {
        return new DOMRect(0, 0, 100, 120)
      }
      return orig.call(this)
    }
    renderInRoom(
      overlayRoom,
      <ThreadComposeExtrasContext.Provider value={{ footInFlow: true }}>
        <ThreadOverlayColumn addr="ticket:t-1" conversationId="ticket:t-1" active composeBar={<div data-testid="fake-compose">compose</div>} />
      </ThreadComposeExtrasContext.Provider>,
    )
    // The list stops where the foot starts, and pads by its own 8px only.
    expect(screen.getByTestId('agent-session-thread-list-slot').style.bottom).toBe('120px')
    expect(screen.getByTestId('thread-overlay-list').style.getPropertyValue('--thread-list-foot')).toBe('8px')
    const slot = screen.getByTestId('agent-session-thread-compose-slot')
    expect(slot.hasAttribute('data-thread-foot-in-flow')).toBe(true)
    expect(slot.querySelector('[data-thread-footer-fade]')).toBeNull()
    Element.prototype.getBoundingClientRect = orig
  })

  it('is an image compose-drop surface for the thread column', () => {
    renderInRoom(overlayRoom, <ThreadOverlayColumn addr="sales" conversationId="c" active composeBar={null} />)
    const root = screen.getByTestId('agent-session-thread')
    expect(root.matches(COMPOSE_DROP_SURFACE_SELECTOR)).toBe(true)
    expect(root.getAttribute('data-compose-drop-surface')).toBe('thread')
  })

  it('caps and centres the messages and the bar when given a limit', () => {
    renderInRoom(overlayRoom,
      <ThreadOverlayColumn
        addr="sales"
        conversationId="c"
        active
        composeBar={<div data-testid="fake-compose">compose</div>}
        textCapPx={640}
      />,
    )
    const column = screen.getByTestId('thread-overlay-column')
    expect(column.style.maxWidth).toBe('640px')
    expect(column.style.marginInline).toBe('auto')
    // The list (and its scrollbar) stays full width.
    expect(screen.getByTestId('thread-overlay-list').style.maxWidth).toBe('')
    const box = screen.getByTestId('agent-session-thread-compose-box')
    expect(box.style.maxWidth).toContain('640px')
    expect(box.style.marginInline).toBe('auto')
    // The footer fade is outside the capped box: it stays full width.
    const slot = screen.getByTestId('agent-session-thread-compose-slot')
    expect(box.contains(slot.querySelector('[data-thread-footer-fade]'))).toBe(false)
  })

  it('has no limit unless given one (Split and Design)', () => {
    renderInRoom(overlayRoom,
      <ThreadOverlayColumn addr="sales" conversationId="c" active composeBar={<div>bar</div>} />,
    )
    expect(screen.getByTestId('thread-overlay-column').style.maxWidth).toBe('')
    expect(screen.getByTestId('agent-session-thread-compose-box').style.maxWidth).toBe('')
  })

  it('the column still goes narrow inside a limit (it measures itself)', () => {
    const orig = Element.prototype.getBoundingClientRect
    Element.prototype.getBoundingClientRect = function getBoundingClientRect() {
      return new DOMRect(0, 0, 300, 400)
    }
    try {
      renderInRoom(overlayRoom,
        <ThreadOverlayColumn addr="sales" conversationId="c" active composeBar={null} textCapPx={720} />,
      )
      expect(screen.getByTestId('thread-overlay-column').hasAttribute('data-thread-narrow')).toBe(true)
    } finally {
      Element.prototype.getBoundingClientRect = orig
    }
  })

  it('clicking empty compose-slot padding focuses the textarea', () => {
    renderInRoom(overlayRoom, 
      <ThreadOverlayColumn
        addr="sales"
        conversationId="c"
        active
        composeBar={
          <div data-compose-bar="">
            <textarea data-testid="thread-compose-ta" />
          </div>
        }
      />,
    )
    const slot = screen.getByTestId('agent-session-thread-compose-slot')
    const ta = screen.getByTestId('thread-compose-ta')
    expect(document.activeElement).not.toBe(ta)
    fireEvent.mouseDown(slot)
    expect(document.activeElement).toBe(ta)
  })
})

describe('ThreadOverlayColumn: the list always clears the message box', () => {
  const SLOT = 'agent-session-thread-compose-slot'
  let boxHeight = 56
  const origRect = Element.prototype.getBoundingClientRect
  const observers: Array<{ fire: () => void }> = []

  beforeEach(() => {
    boxHeight = 56
    observers.length = 0
    // The box's slot is `boxHeight` CSS px; the rect reports it in window
    // px, scaled by the app zoom, as the engines do.
    Element.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const node = this as HTMLElement
      const zoom = (window as { __k2Zoom?: number }).__k2Zoom ?? 1
      if (node.getAttribute?.('data-testid') === SLOT) return new DOMRect(0, 600, 400, boxHeight * zoom)
      // The field, under the bar's 8px top padding: the band starts inside the slot.
      if (node.hasAttribute?.('data-zen-compose-box')) return new DOMRect(0, 600 + 8 * zoom, 400, 40 * zoom)
      return origRect.call(this)
    }
    vi.stubGlobal(
      'ResizeObserver',
      class {
        cb: ResizeObserverCallback
        constructor(cb: ResizeObserverCallback) {
          this.cb = cb
          observers.push({ fire: () => this.cb([] as unknown as ResizeObserverEntry[], this as unknown as ResizeObserver) })
        }
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    )
  })

  afterEach(() => {
    cleanup()
    Element.prototype.getBoundingClientRect = origRect
    delete (window as { __k2Zoom?: number }).__k2Zoom
    vi.unstubAllGlobals()
  })

  const renderColumn = (): HTMLElement => {
    renderInRoom(
      overlayRoom,
      <ThreadOverlayColumn
        addr="sales"
        conversationId="c"
        active
        composeBar={
          <div data-testid="fake-compose">
            <div data-zen-compose-box="" />
          </div>
        }
      />,
    )
    return screen.getByTestId('thread-overlay-list')
  }
  /** Every observer fires, as a browser's would on a resize. */
  const resize = (): void => {
    act(() => {
      for (const o of observers) o.fire()
    })
  }
  /** A laid-out list: its scroll box as a browser reports it. */
  const layOut = (list: HTMLElement, box: { scrollHeight: number; clientHeight: number; scrollTop: number }): void => {
    Object.defineProperty(list, 'scrollHeight', { configurable: true, get: () => box.scrollHeight })
    Object.defineProperty(list, 'clientHeight', { configurable: true, get: () => box.clientHeight })
    Object.defineProperty(list, 'scrollTop', {
      configurable: true,
      get: () => box.scrollTop,
      set: (v: number) => {
        box.scrollTop = Math.max(0, Math.min(v, box.scrollHeight - box.clientHeight))
      },
    })
  }
  const foot = (list: HTMLElement): string => list.style.getPropertyValue(THREAD_LIST_FOOT_VAR)

  it('pads the list by the box height plus the gap at 56, 120 and 220px (a long draft, an attachments row)', () => {
    const list = renderColumn()
    // One variable drives both where the end rests and where a jump lands.
    expect(list.style.paddingBottom).toBe(`var(${THREAD_LIST_FOOT_VAR})`)
    expect(list.style.scrollPaddingBottom).toBe(`var(${THREAD_LIST_FOOT_VAR})`)
    expect(foot(list)).toBe(`${56 + THREAD_LIST_FOOT_GAP_PX}px`)
    for (const h of [120, 220, 56]) {
      boxHeight = h
      resize()
      expect(foot(list)).toBe(`${h + THREAD_LIST_FOOT_GAP_PX}px`)
    }
  })

  it('a list following the newest message stays at its end as the box grows', () => {
    const list = renderColumn()
    const box = { scrollHeight: 1000, clientHeight: 600, scrollTop: 0 }
    layOut(list, box)
    resize()
    expect(box.scrollTop).toBe(400)
    for (const h of [120, 220]) {
      // The browser grows the scroll height by the added padding.
      box.scrollHeight += h - boxHeight
      boxHeight = h
      resize()
      expect(foot(list)).toBe(`${h + THREAD_LIST_FOOT_GAP_PX}px`)
      expect(box.scrollTop).toBe(box.scrollHeight - box.clientHeight)
    }
  })

  it('a reader who scrolled up stays where they are as the box grows', () => {
    const list = renderColumn()
    const box = { scrollHeight: 1000, clientHeight: 600, scrollTop: 0 }
    layOut(list, box)
    resize()
    box.scrollTop = 100
    fireEvent.scroll(list)
    box.scrollHeight += 120 - boxHeight
    boxHeight = 120
    resize()
    expect(box.scrollTop).toBe(100)
  })

  it('measures in CSS px under the app zoom (the rects are window px)', () => {
    ;(window as { __k2Zoom?: number }).__k2Zoom = 0.8
    const list = renderColumn()
    expect(foot(list)).toBe(`${56 + THREAD_LIST_FOOT_GAP_PX}px`)
    ;(window as { __k2Zoom?: number }).__k2Zoom = 1.5
    boxHeight = 220
    resize()
    expect(foot(list)).toBe(`${220 + THREAD_LIST_FOOT_GAP_PX}px`)
  })
})
