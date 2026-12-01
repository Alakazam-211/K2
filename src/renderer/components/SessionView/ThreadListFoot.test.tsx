// @vitest-environment jsdom
// The list's end clears everything that overlays its foot: the message box,
// the activity ear standing on it, and the see-through band behind them.
// The ear that has slid out gives its room back. Layout is stubbed: a
// 900px-tall column, the bar's slot on its foot (8px over what is topmost,
// the box 12px off the foot), the list filling the column.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, screen } from '@testing-library/react'
import { ThreadOverlayColumn } from './ThreadOverlayColumn'
import { coerceThreadTurn, type ThreadTurn } from './overlayThread'
import { THREAD_LIST_FOOT_GAP_PX, THREAD_LIST_FOOT_VAR, threadDockOverlayPx } from './threadListFoot'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope } from '@/kessel/server-scope'
import { ThreadComposeBox } from '@/components/Thread/ThreadZenKit'
import { ZEN_DRAWER_MS, ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'

const room = testRoom({ tabs: {}, scope: primaryScope() })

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
vi.mock('./useOverlayThread', () => ({ useOverlayThread: () => threadHook }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { editor: { fontSize: number } }) => unknown) => sel({ editor: { fontSize: 13 } }),
}))

const T0 = Date.now()
function working(): ThreadTurn {
  const t = coerceThreadTurn(
    {
      state: 'working',
      phase: 'tool',
      line: 'Running the checks',
      subagents: 0,
      background: 0,
      tally: { read: 1, cmd: 1 },
      end: null,
      rev: 1,
      serverNow: T0,
      turnId: 'foot-1',
      startedAt: T0 - 8_000,
      phaseSince: T0 - 3_000,
    },
    T0,
  )
  if (!t) throw new Error('fixture is not a turn')
  return t
}

const FOOT = 900
const SLOT = '[data-testid="agent-session-thread-compose-slot"]'
// `lift`: how far the ear's top sits above where the bar's flow puts it
// (0 in the bar as built; the band test pushes it past the slot's top).
const geo = { box: 40, ear: 32, lift: 0 }
const boxTop = (): number => FOOT - 12 - geo.box
const earTop = (): number => boxTop() - geo.ear + 1 - geo.lift
function rectOf(node: Element): DOMRect | null {
  const el = node as HTMLElement
  if (el.matches('[data-zen-compose-box]')) return new DOMRect(0, boxTop(), 600, geo.box)
  if (el.matches('[data-zen-drawer-clip]')) return new DOMRect(0, earTop(), 600, geo.ear)
  if (el.matches(SLOT)) {
    // The slot's layout box: 8px over the ear in the bar's flow (a lifted
    // ear doesn't move it), or over the box.
    const top = (el.querySelector('[data-zen-drawer-clip]') ? boxTop() - geo.ear + 1 : boxTop()) - 8
    return new DOMRect(0, top, 600, FOOT - top)
  }
  if (el.matches('[data-testid="thread-overlay-list"]')) return new DOMRect(0, 0, 600, FOOT)
  return null
}

const observers: Array<() => void> = []
let restoreRect: (() => void) | null = null
beforeEach(() => {
  geo.box = 40
  geo.ear = 32
  geo.lift = 0
  observers.length = 0
  const orig = Element.prototype.getBoundingClientRect
  Element.prototype.getBoundingClientRect = function getBoundingClientRect() {
    return rectOf(this) ?? orig.call(this)
  }
  restoreRect = () => {
    Element.prototype.getBoundingClientRect = orig
  }
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(private readonly cb: ResizeObserverCallback) {
        observers.push(() => this.cb([], this as unknown as ResizeObserver))
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
})
afterEach(() => {
  cleanup()
  restoreRect?.()
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

/** The message bar as TerminalComposeBar draws it: the ear on the box. */
function Bar({ turn }: { turn: ThreadTurn | null }) {
  return (
    <div style={{ padding: '8px 12px 12px' }}>
      <ThreadComposeBox drawer={<div data-zen-stash-row=""><ZenActivityDrawer turn={turn} margin="0" /></div>}>
        <textarea aria-label="Message" />
      </ThreadComposeBox>
    </div>
  )
}
const column = (turn: ThreadTurn | null) => (
  <ThreadOverlayColumn addr="sales" conversationId="c" active composeBar={<Bar turn={turn} />} />
)
const resize = (): void => {
  act(() => {
    for (const fire of observers) fire()
  })
}
const footPx = (): number => Number.parseFloat(screen.getByTestId('thread-overlay-list').style.getPropertyValue(THREAD_LIST_FOOT_VAR))
const slotTop = (): number => (document.querySelector(SLOT) as HTMLElement).getBoundingClientRect().top
/** The band's top in the column (px from its top). */
const bandTop = (): number => {
  const fade = document.querySelector<HTMLElement>('[data-thread-footer-fade]')
  if (!fade) throw new Error('no band')
  return slotTop() + Number.parseFloat(fade.style.top || '-6')
}
/** Where the list's newest message rests: its bottom edge less its room. */
const paddedEnd = (): number => FOOT - footPx()

describe('the list clears the whole bottom dock', () => {
  it('the foot includes a visible activity ear, and drops back once it has slid out', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] })
    const view = renderInRoom(room, column(working()))
    resize()
    // Slot: 8 + ear (32, 1px over the box) + box 40 + 12 = 91; plus the gap.
    expect(footPx()).toBe(91 + THREAD_LIST_FOOT_GAP_PX)
    // The turn ends: the ear slides out, keeping its room while it slides.
    await act(async () => {
      view.rerender(column(null))
    })
    expect(document.querySelector('[data-zen-drawer]')?.getAttribute('data-phase')).toBe('out')
    resize()
    expect(footPx()).toBe(91 + THREAD_LIST_FOOT_GAP_PX)
    // Slid out: it unmounts, its room goes, and the foot follows.
    await act(async () => {
      vi.advanceTimersByTime(ZEN_DRAWER_MS + 100)
    })
    expect(document.querySelector('[data-zen-drawer-clip]')).toBeNull()
    resize()
    expect(footPx()).toBe(8 + 40 + 12 + THREAD_LIST_FOOT_GAP_PX)
  })

  it('the band’s top never sits above the list’s padded end', () => {
    renderInRoom(room, column(working()))
    // 0: the ear in the bar's flow (the band starts 2px under the slot's
    // top); 4 and 18: something standing on the box reaches above it.
    for (const lift of [0, 4, 18]) {
      geo.lift = lift
      resize()
      expect(bandTop() - paddedEnd(), `lift ${lift}`).toBeGreaterThanOrEqual(THREAD_LIST_FOOT_GAP_PX)
    }
  })

  it('a band reaching above the slot adds its overhang to the foot', () => {
    renderInRoom(room, column(working()))
    resize()
    const base = footPx()
    geo.lift = 18
    resize()
    // The ear's top 18px higher, the band 6px over it: 18 - 8 + 6 = 16px
    // past the slot's top, all of it now in the foot.
    expect(footPx()).toBe(base + 16)
  })
})

describe('threadDockOverlayPx', () => {
  it('is the slot when the band starts inside it', () => {
    expect(threadDockOverlayPx(60, 2)).toBe(60)
    expect(threadDockOverlayPx(60, 0)).toBe(60)
  })
  it('adds the band where it reaches above the slot', () => {
    expect(threadDockOverlayPx(60, -18)).toBe(78)
  })
  it('a foot below the list draws no band; an empty slot covers nothing', () => {
    expect(threadDockOverlayPx(60, -18, false)).toBe(60)
    expect(threadDockOverlayPx(0, -6)).toBe(0)
  })
})
