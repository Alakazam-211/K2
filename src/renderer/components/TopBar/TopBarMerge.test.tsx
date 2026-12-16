// @vitest-environment jsdom
// The Home | Server bar's merged glass: one frosted layer under the picker,
// the tabs, the people and the right cluster (Glass), the tabs melting into
// the picker and the people with a slight neck each and every other piece
// keeping its own outline; the toggle's cards keep their own glass.
// It shows from the first frame, at mount and through a swap (drawn where
// the tabs rest, never per frame, never waiting to settle), a
// resize that only moves a stretch moves its mask, and Terminal joins the
// picker, the tabs and the people into one bar.
// The app ships the bar with its merged glass off in Glass
// (TOP_BAR_GLASS_MERGE): only the picker is a pill and the engine runs only
// in Terminal. The Glass tests below switch it on (`glass`) to hold the
// engine, so turning it back on is one constant.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const h = vi.hoisted(() => ({ n: 0, leaves: 0 }))
vi.mock('@/components/SessionView/floatMerge', async (orig) => ({
  ...(await orig<typeof import('@/components/SessionView/floatMerge')>()),
  renderMergeMasks: vi.fn(() => {
    h.n += 1
    return { fill: `data:fill${h.n}`, edge: `data:edge${h.n}`, sheen: `data:sheen${h.n}`, shadow: null }
  }),
  renderLeaveFill: vi.fn(() => {
    h.leaves += 1
    return `data:leave${h.leaves}`
  }),
}))
// The left chrome's own pieces differ by platform (Linux's stoplights talk
// to the window); only where the layer mounts matters here.
vi.mock('./LinuxStoplights', () => ({ default: () => <span data-stub="stoplights" /> }))
vi.mock('./TrafficLightSpacer', () => ({ default: () => <span data-stub="spacer" /> }))
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})

import { MERGE_SETTLE_MS, renderLeaveFill, renderMergeMasks, sdBox, shapeFromBox, sminDepth, type Box } from '@/components/SessionView/floatMerge'
import { JOINED_ATTR, MERGED_ATTR, PIECE_ATTR } from '@/components/ui/merged-glass-engine'
import { applyAppZoomForOlderWebKitTest, applyAppZoomForTest, resetAppZoomForTest } from '@/test-utils/app-zoom'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import { NAV_HOME_SERVER_KEY } from '@/stores/nav-mode'
import TopBarMerge, { TOP_BAR_GLASS_MERGE } from './TopBarMerge'
import { CARD_POS, leaveGhosts, type NavFlight } from './nav-swap-motion'
import DesktopChromeLeft from './DesktopChromeLeft'
import {
  BAR_MERGE_AMOUNT,
  BAR_MERGE_GAP,
  BAR_MERGE_K,
  BAR_MERGE_THINNER,
  NAV_CLUSTER_GAP_VAR,
  barMergePlan,
  barMergePreset,
  barNeckDepth,
  measureBar,
  navNeckStyle,
} from './top-bar-merge'

const css = readFileSync(resolve(__dirname, 'top-bar-merge.css'), 'utf8')
const styleCss = (id: string): string => readFileSync(resolve(__dirname, '..', '..', '..', '..', 'styles', id, 'overrides.css'), 'utf8')

type R = { x: number; y: number; w: number; h: number }
let rects: Record<string, R> = {}
let observers: Array<() => void> = []

/** The bar in Server (picker, tabs, maybe the people) or Home (tabs), the
 *  tabs maybe mid-slide (`slide`: their transform). */
function Bar({ server = true, people = false, slide, glassMerge = true }: { server?: boolean; people?: boolean; slide?: string; glassMerge?: boolean }) {
  return (
    <div data-testid="bar" data-chrome="bar">
      <div data-testid="left">
        <TopBarMerge glass={glassMerge} />
        <button type="button" data-nav-toggle="" data-testid="toggle">
          <span data-nav-card="home" data-testid="card" />
        </button>
        {server && (
          <div data-server-switcher="">
            <button type="button" data-testid="picker" data-nav-picker="" data-material="frost" />
          </div>
        )}
        <div
          data-testid="group"
          data-nav-group={server ? 'server' : 'home'}
          data-material="frost"
          style={{ ...navNeckStyle(server), ...(slide ? { transform: slide } : null) }}
        />
        {people && <div data-testid="people" data-nav-people="" data-material="frost" style={navNeckStyle(true)} />}
      </div>
      <div data-testid="cluster" data-top-bar-cluster="" data-material="frost" />
    </div>
  )
}

const frame = (): void => {
  act(() => {
    vi.advanceTimersByTime(16)
  })
}
const resize = (): void => {
  act(() => {
    for (const fire of observers) fire()
  })
  frame()
}
/** A DOM change: the observers' callbacks run, then a frame, then the
 *  masks' decoding (no timers move). */
const flush = async (): Promise<void> => {
  for (let i = 0; i < 4; i++) await act(async () => {})
}
const mutated = async (): Promise<void> => {
  await flush()
  frame()
  await flush()
}
const bar = () => screen.getByTestId('bar')
const piece = (id: string) => screen.getByTestId(id).hasAttribute(PIECE_ATTR)
const layer = (box: 'glass' | 'leave', name: string): HTMLElement =>
  document.querySelector<HTMLElement>(`[data-k2-merge="${box}"] > [data-k2-merge="${name}"]`)!
const renders = () => vi.mocked(renderMergeMasks).mock.calls.length

// Server: the picker (a 31px pill, as the tabs) BAR_MERGE_GAP from the tabs, the people as
// far after them, the right cluster at the far end. Home: the tabs where
// the picker was.
const SERVER_GROUP: R = { x: 282, y: 0.5, w: 200, h: 31 }
const HOME_GROUP: R = { x: 130, y: 0.5, w: 170, h: 31 }

/** A Home | Server swap as nav-swap.ts runs it: copies of what leaves,
 *  the cards marked, the bar redrawn for the new mode with its tabs 18px
 *  into their slide. */
async function swapTo(rerender: (ui: React.ReactElement) => void, server: boolean): Promise<HTMLElement> {
  const left = screen.getByTestId('left')
  const ghost = screen.getByTestId('group').cloneNode(true) as HTMLElement
  ghost.removeAttribute('data-nav-group')
  ghost.removeAttribute('data-testid')
  ghost.setAttribute('data-nav-ghost', '')
  const dx = server ? 18 : -18
  const rest = server ? SERVER_GROUP : HOME_GROUP
  act(() => {
    left.appendChild(ghost)
    screen.getByTestId('toggle').setAttribute('data-nav-swap-front', server ? 'home' : 'server')
  })
  rects.group = { ...rest, x: rest.x + dx }
  rerender(<Bar server={server} slide={`matrix(1, 0, 0, 1, ${dx}, 0)`} />)
  await mutated()
  return ghost
}
async function endSwap(rerender: (ui: React.ReactElement) => void, server: boolean, ghost: HTMLElement): Promise<void> {
  act(() => {
    ghost.remove()
    screen.getByTestId('toggle').removeAttribute('data-nav-swap-front')
  })
  rects.group = server ? SERVER_GROUP : HOME_GROUP
  rerender(<Bar server={server} />)
  await mutated()
}

const fade = { anims: [] as Array<{ cancel: () => void; onfinish: (() => void) | null }> }

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout'] })
  vi.mocked(renderMergeMasks).mockClear()
  vi.mocked(renderLeaveFill).mockClear()
  h.n = 0
  h.leaves = 0
  document.documentElement.setAttribute('data-style', 'glass')
  // The style store stamps jsdom (no backdrop-filter) as the solid fallback.
  document.documentElement.removeAttribute('data-frost')
  observers = []
  rects = {
    bar: { x: 0, y: 0, w: 1200, h: 32 },
    toggle: { x: 80, y: 0, w: 36, h: 32 },
    card: { x: 82, y: 4, w: 24, h: 24 },
    picker: { x: 130, y: 0.5, w: 140, h: 31 },
    group: SERVER_GROUP,
    people: { x: 494, y: 0.5, w: 66, h: 31 },
    cluster: { x: 900, y: 0.5, w: 300, h: 31 },
  }
  fade.anims = []
  // jsdom has no Web Animations: the leaving shape's fade, recorded.
  ;(HTMLElement.prototype as unknown as { animate: unknown }).animate = function () {
    const a = { cancel: () => undefined, onfinish: null as (() => void) | null }
    fade.anims.push(a)
    return a
  }
  vi.stubGlobal(
    'ResizeObserver',
    class {
      cb: () => void
      constructor(cb: () => void) {
        this.cb = cb
        observers.push(() => this.cb())
      }
      observe() {}
      disconnect() {}
    },
  )
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const r = rects[(this as HTMLElement).dataset?.testid ?? '']
    return r ? new DOMRect(r.x, r.y, r.w, r.h) : new DOMRect(0, 0, 0, 0)
  })
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  resetAppZoomForTest()
  delete (HTMLElement.prototype as unknown as { animate?: unknown }).animate
  document.documentElement.removeAttribute('data-style')
  document.documentElement.style.removeProperty('--bar-merge-amount')
  localStorage.clear()
})

describe('Glass', () => {
  it('on mount: one merged frost layer on the first frame, no settle wait; the cards keep their own', () => {
    render(<Bar />)
    frame()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    expect(bar().querySelectorAll('[data-k2-merge="fill"]')).toHaveLength(1)
    // The merged pieces drop their own glass (the CSS below keys on this).
    expect(piece('picker')).toBe(true)
    expect(piece('group')).toBe(true)
    expect(piece('cluster')).toBe(true)
    expect(piece('toggle')).toBe(false)
    expect(piece('card')).toBe(false)
    // Two stretches: the tabs with the picker, and the cluster alone.
    expect(renders()).toBe(2)
    expect(layer('glass', 'fill').style.getPropertyValue('mask-image')).toBe('url(data:fill1), url(data:fill2)')
  })

  it('the tabs melt into the picker (the smooth plate) at the bar’s k and default depth; the cluster stands alone', () => {
    render(<Bar />)
    frame()
    const [tabs, cluster] = vi.mocked(renderMergeMasks).mock.calls.map((c) => c[0])
    expect(tabs.plate).toMatchObject({ hx: 100, hy: 15.5 })
    expect(tabs.others.map((s) => s.hx)).toEqual([70])
    expect(tabs.k).toBe(BAR_MERGE_K)
    expect(tabs.depth).toBeCloseTo(barNeckDepth(BAR_MERGE_K, BAR_MERGE_GAP, BAR_MERGE_AMOUNT))
    expect(cluster.plate).toBeNull()
    expect(cluster.others.map((s) => s.hx)).toEqual([150])
  })

  it('the people bubble melts into the tabs as well, in the same stretch', () => {
    render(<Bar people />)
    frame()
    expect(piece('people')).toBe(true)
    const tabs = vi.mocked(renderMergeMasks).mock.calls[0][0]
    expect(tabs.plate).toMatchObject({ hx: 100 })
    expect(tabs.others.map((s) => s.hx)).toEqual([70, 33])
  })

  it('Home (no picker): the tabs stand alone, nothing melts, the layer is still shared', () => {
    render(<Bar server={false} />)
    frame()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    for (const [call] of vi.mocked(renderMergeMasks).mock.calls) expect(call.plate).toBeNull()
  })

  it('the masks never reach past the bar’s sides', () => {
    render(<Bar />)
    frame()
    const glass = document.querySelector<HTMLElement>('[data-k2-merge="glass"]')!
    expect(parseFloat(glass.style.left)).toBeGreaterThanOrEqual(0)
    expect(parseFloat(glass.style.left) + parseFloat(glass.style.width)).toBeLessThanOrEqual(1200)
  })

  it('guard: zoomed, the bar’s glass is where it is at 100 % whichever way the engine reports boxes, at rest and mid-slide', () => {
    const at100 = rects
    const drawn = (slide?: string): object => {
      vi.mocked(renderMergeMasks).mockClear()
      const { unmount } = render(<Bar people slide={slide} />)
      frame()
      const calls = vi.mocked(renderMergeMasks).mock.calls.map(([{ scale, ...shape }]) => shape)
      const glass = document.querySelector<HTMLElement>('[data-k2-merge="glass"]')!
      const out = JSON.parse(JSON.stringify({ calls, at: glass.style.cssText }, (_k, v) => (typeof v === 'number' ? Math.round(v * 1e6) / 1e6 : v)))
      unmount()
      return out
    }
    const right = drawn()
    expect(right).toHaveProperty('calls.length', 2)
    for (const z of [0.5, 0.9, 1.2, 1.5, 2]) {
      // WebKit 26 and later, Chromium: boxes in window px; the tabs 18 CSS px into their slide.
      const window26 = Object.fromEntries(Object.entries(at100).map(([k, r]) => [k, { x: r.x * z, y: r.y * z, w: r.w * z, h: r.h * z }]))
      applyAppZoomForTest(z)
      rects = window26
      expect(drawn(), `window px, ${z}`).toEqual(right)
      rects = { ...window26, group: { ...window26.group, x: window26.group.x + 18 * z } }
      expect(drawn('translateX(18px)'), `window px, ${z}, sliding`).toEqual(right)
      // WebKit 17 and 18: boxes in CSS px, the same numbers as at 100 %.
      applyAppZoomForOlderWebKitTest(z)
      rects = at100
      expect(drawn(), `CSS px, ${z}`).toEqual(right)
      rects = { ...at100, group: { ...at100.group, x: at100.group.x + 18 } }
      expect(drawn('translateX(18px)'), `CSS px, ${z}, sliding`).toEqual(right)
    }
  })

  it('pieces coming (the people) are drawn at once, no settle wait', async () => {
    const { rerender } = render(<Bar />)
    frame()
    rerender(<Bar people />)
    await mutated()
    expect(renders()).toBe(3)
    expect(piece('people')).toBe(true)
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
  })

  it('the bar’s tokens are live: k and the amount are read at each draw, and the dev redraw asks for one', async () => {
    render(<Bar />)
    frame()
    screen.getByTestId('top-bar-merge').style.setProperty('--bar-merge-k', '24px')
    screen.getByTestId('top-bar-merge').style.setProperty('--bar-merge-amount', '0.25')
    act(() => {
      ;(window as Window & { __k2BarMerge?: { redraw: () => void } }).__k2BarMerge!.redraw()
    })
    await mutated()
    const last = vi.mocked(renderMergeMasks).mock.calls.at(-1)![0]
    expect(last.k).toBe(24)
    expect(last.depth).toBeCloseTo(barNeckDepth(24, BAR_MERGE_GAP, 0.25))
  })

  it('dev: a stylesheet hot reload that changes a token redraws once, on the next frame', async () => {
    render(<Bar />)
    frame()
    await flush()
    // The new value, as the reloaded sheet would give it.
    screen.getByTestId('top-bar-merge').style.setProperty('--bar-merge-amount', '0.6')
    const before = renders()
    const sheet = document.createElement('style')
    sheet.textContent = '[data-style="glass"] { --bar-merge-amount: 0.32; }'
    document.head.appendChild(sheet)
    await flush()
    // Vite replaces its <style> again in the same frame: still one look.
    const next = document.createElement('style')
    next.textContent = '[data-style="glass"] { --bar-merge-amount: 0.6; }'
    act(() => sheet.replaceWith(next))
    await mutated()
    // One redraw: both stretches, at the new depth.
    expect(renders() - before).toBe(2)
    expect(vi.mocked(renderMergeMasks).mock.calls.at(-1)![0].depth).toBeCloseTo(barNeckDepth(BAR_MERGE_K, BAR_MERGE_GAP, 0.6))
    frame()
    await flush()
    expect(renders() - before).toBe(2)
    next.remove()
  })

  describe('a Home | Server swap', () => {
    it('the destination’s glass shows on the swap’s first frame, joined, with no own-glass fallback', async () => {
      const { rerender } = render(<Bar />)
      frame()
      await swapTo(rerender, false)
      // No timer has moved: shown as soon as its masks decoded.
      expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
      expect(piece('group')).toBe(true)
      expect(piece('cluster')).toBe(true)
      expect(layer('glass', 'fill').style.getPropertyValue('mask-image')).toContain('data:fill3')
    })

    it('drawn where the tabs rest, whatever transform is on them mid-swap', async () => {
      const { rerender } = render(<Bar />)
      frame()
      await swapTo(rerender, false)
      // Home's tabs rest at 130 (they are 18px into a slide, at 112): the
      // layer starts at their stretch, 10px of room before them.
      expect(document.querySelector<HTMLElement>('[data-k2-merge="glass"]')!.style.left).toBe('120px')
    })

    it('never a mask per frame: one new stretch for the destination, nothing while it slides or ends', async () => {
      const { rerender } = render(<Bar />)
      frame()
      expect(renders()).toBe(2)
      const ghost = await swapTo(rerender, false)
      // Home's tabs alone are new; the cluster's stretch is the same shape.
      expect(renders()).toBe(3)
      for (let n = 1; n <= 6; n++) {
        rects.group = { ...HOME_GROUP, x: HOME_GROUP.x - 18 + 3 * n }
        rerender(<Bar server={false} slide={`matrix(1, 0, 0, 1, ${-18 + 3 * n}, 0)`} />)
        resize()
      }
      await endSwap(rerender, false, ghost)
      act(() => {
        vi.advanceTimersByTime(MERGE_SETTLE_MS * 2)
      })
      expect(renders()).toBe(3)
      expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    })

    it('a swap back to a layout already drawn draws no masks at all', async () => {
      const { rerender } = render(<Bar />)
      frame()
      let ghost = await swapTo(rerender, false)
      await endSwap(rerender, false, ghost)
      const before = renders()
      ghost = await swapTo(rerender, true)
      await endSwap(rerender, true, ghost)
      ghost = await swapTo(rerender, false)
      expect(renders()).toBe(before)
      expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    })

    it('the old shape fades out: only what the new one doesn’t cover, over the slide, never held at the end', async () => {
      const { rerender } = render(<Bar />)
      frame()
      await swapTo(rerender, false)
      expect(renderLeaveFill).toHaveBeenCalledTimes(1)
      const leave = document.querySelector<HTMLElement>('[data-k2-merge="leave"]')!
      expect(leave.hidden).toBe(false)
      expect(layer('leave', 'leave-fill').style.getPropertyValue('mask-image')).toMatch(/^url\("?data:leave1"?\)$/)
      // Its rim is the old shape's (the tabs with the picker).
      expect(layer('leave', 'edge').style.getPropertyValue('mask-image')).toMatch(/^url\("?data:edge1"?\)$/)
      expect(fade.anims).toHaveLength(1)
      act(() => fade.anims[0].onfinish?.())
      expect(leave.hidden).toBe(true)
    })

    it('a copy left by the swap is never one of the pieces', () => {
      render(<Bar server={false} />)
      const ghost = document.createElement('div')
      ghost.setAttribute('data-nav-ghost', '')
      ghost.innerHTML = '<div data-server-switcher><button data-nav-picker data-material="frost" data-testid="ghost"></button></div>'
      rects.ghost = { x: 130, y: 0, w: 140, h: 32 }
      screen.getByTestId('left').appendChild(ghost)
      const plan = measureBar(screen.getByTestId('top-bar-merge'), bar(), 'glass', 1, BAR_MERGE_K)!
      expect(plan.plate).toBeNull()
      expect(plan.pieces.map((p) => p.el.dataset.testid)).toEqual(['group', 'cluster'])
    })
  })

  describe('a window resize', () => {
    it('a stretch that only moves (the cluster) moves its mask: no redraw, still merged throughout', async () => {
      render(<Bar />)
      frame()
      // Its masks decoded (they are, by the time anyone drags a window).
      await flush()
      const before = layer('glass', 'fill').style.getPropertyValue('mask-position')
      for (let n = 1; n <= 8; n++) {
        rects.bar = { ...rects.bar, w: 1200 - 4 * n }
        rects.cluster = { ...rects.cluster, x: 900 - 4 * n }
        resize()
        expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
      }
      expect(renders()).toBe(2)
      expect(layer('glass', 'fill').style.getPropertyValue('mask-position')).not.toBe(before)
    })

    it('a stretch that changes shape shows each piece’s own glass until the bar is still, then draws once', async () => {
      render(<Bar />)
      frame()
      // (Never so far that the picker leaves the tabs' reach.)
      for (let n = 1; n <= 6; n++) {
        rects.picker = { ...rects.picker, w: 140 - n }
        resize()
        expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
      }
      expect(renders()).toBe(2)
      act(() => {
        vi.advanceTimersByTime(MERGE_SETTLE_MS)
      })
      expect(renders()).toBe(3)
      await flush()
      expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    })
  })

  it('in the solid fallback (reduced transparency), each piece keeps today’s look', () => {
    document.documentElement.setAttribute('data-frost', 'tile')
    render(<Bar />)
    frame()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
    expect(renderMergeMasks).not.toHaveBeenCalled()
    document.documentElement.removeAttribute('data-frost')
  })
})

describe('Glass as the app ships it: no merged glass in the top bar', () => {
  it('guard: the bar measures and draws nothing in Glass: no layer, no masks, no observers, no piece loses its glass to it', () => {
    expect(TOP_BAR_GLASS_MERGE).toBe(false)
    render(<Bar glassMerge={false} people />)
    frame()
    resize()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
    expect(renders()).toBe(0)
    expect(observers).toHaveLength(0)
    expect(['picker', 'group', 'people', 'cluster'].map(piece)).toEqual([false, false, false, false])
  })

  it('guard: Terminal still joins the bar, and back in Glass the engine stops', async () => {
    render(<Bar glassMerge={false} />)
    act(() => document.documentElement.setAttribute('data-style', 'terminal'))
    await flush()
    frame()
    expect(bar().hasAttribute(JOINED_ATTR)).toBe(true)
    act(() => document.documentElement.setAttribute('data-style', 'glass'))
    await flush()
    frame()
    expect(bar().hasAttribute(JOINED_ATTR)).toBe(false)
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
    expect(renders()).toBe(0)
  })
})

describe('the pairs and the neck', () => {
  const at = (x0: number, w: number) => ({ el: document.createElement('div'), box: { x0, y0: 0, x1: x0 + w, y1: 32 } })

  it('the tabs melt into the picker and the people beside them; every other pair is a plain union', () => {
    const picker = at(0, 140)
    const group = at(152, 200)
    const people = at(364, 66)
    const cluster = at(900, 300)
    const near = barMergePlan('glass', { picker, group, people, cluster })
    expect(near.plate).toBe(group)
    expect(near.pieces).toEqual([picker, people, cluster])
    // Both neighbours pulled BAR_MERGE_K away: each keeps its own outline.
    const far = barMergePlan('glass', { picker, group: at(140 + BAR_MERGE_K, 200), people: null, cluster })
    expect(far.plate).toBeNull()
    expect(far.pieces).toHaveLength(3)
    // Only the people close: the tabs still melt (into them).
    expect(barMergePlan('glass', { picker: null, group, people, cluster }).plate).toBe(group)
  })

  it('Terminal: only the tabs and their neighbours take part', () => {
    const picker = at(0, 140)
    const group = at(152, 200)
    const people = at(364, 66)
    const plan = barMergePlan('terminal', { picker, group, people, cluster: at(900, 300) })
    expect(plan.plate).toBe(group)
    expect(plan.pieces).toEqual([picker, people])
  })

  it('k, the gap and the amount are theme tokens (both Styles), the gap under k; the piece after a neck names the cluster’s gap', () => {
    for (const id of ['glass', 'terminal']) {
      expect(styleCss(id)).toContain(`--bar-merge-k: ${BAR_MERGE_K}px;`)
      expect(styleCss(id)).toContain(`--bar-merge-gap: ${BAR_MERGE_GAP}px;`)
      expect(styleCss(id)).toContain(`--bar-merge-amount: ${BAR_MERGE_AMOUNT};`)
    }
    expect(BAR_MERGE_GAP).toBeLessThan(BAR_MERGE_K)
    expect((navNeckStyle(true) as Record<string, string>)[NAV_CLUSTER_GAP_VAR]).toBe(`${TRAFFIC_LIGHT_CLUSTER_GAP_PX}px`)
    expect(navNeckStyle(false)).toBeUndefined()
    // The margin brings that gap down to the token.
    expect(css).toContain('margin-left: calc(var(--bar-merge-gap, 12px) - var(--k2-nav-cluster-gap, var(--bar-merge-gap, 12px)));')
  })

  it('the amount thins the neck at the same range: depth from just joining (0) to the full blend (1)', () => {
    expect(barNeckDepth(30, 12, 0)).toBe(6)
    expect(barNeckDepth(30, 12, 1)).toBe(7.5)
    expect(barNeckDepth(30, 12, 0.5)).toBeGreaterThan(6)
  })

  // The neck's narrowest height between two pills, from the same distance
  // field the masks are drawn with, sampled every 0.05px.
  const neck = (h1: number, h2: number, gap: number, k: number, depth: number): number => {
    const a = shapeFromBox({ x0: 0, y0: 0, x1: 140, y1: h1 }, h1 / 2)
    const bBox: Box = { x0: 140 + gap, y0: (h1 - h2) / 2, x1: 340 + gap, y1: (h1 + h2) / 2 }
    const b = shapeFromBox(bBox, h2 / 2)
    let thinnest = Infinity
    for (let x = 140; x <= 140 + gap; x += 0.1) {
      let top: number | null = null
      let bottom = 0
      for (let y = -10; y <= h1 + 10; y += 0.05) {
        if (sminDepth(sdBox(x, y, a), sdBox(x, y, b), k, depth) < 0) {
          if (top === null) top = y
          bottom = y
        }
      }
      thinnest = Math.min(thinnest, top === null ? 0 : bottom - top)
    }
    return thinnest
  }

  it('at the default amount the pills join in a clear waist: about two fifths of their height', () => {
    // Glass: the picker, the tabs and the people are 31px (--bar-pill-h).
    const depth = barNeckDepth(BAR_MERGE_K, BAR_MERGE_GAP, BAR_MERGE_AMOUNT)
    for (const [h1, h2] of [[31, 31]]) {
      const share = neck(h1, h2, BAR_MERGE_GAP, BAR_MERGE_K, depth) / Math.min(h1, h2)
      expect(share).toBeGreaterThanOrEqual(0.34)
      expect(share).toBeLessThanOrEqual(0.42)
    }
    // The full blend is smin's own (about half the height).
    expect(neck(31, 31, BAR_MERGE_GAP, BAR_MERGE_K, BAR_MERGE_K / 4) / 31).toBeGreaterThan(0.45)
  })
})

describe('the dev preset', () => {
  it('only in dev, only for "thinner": a thinner neck that still joins (about a tenth of the pills)', () => {
    expect(barMergePreset(true, 'thinner')).toBe(BAR_MERGE_THINNER)
    expect(barMergePreset(false, 'thinner')).toBeNull()
    expect(barMergePreset(true, 'thin')).toBeNull()
    expect(barMergePreset(true, null)).toBeNull()
    expect(BAR_MERGE_THINNER).toBeLessThan(BAR_MERGE_AMOUNT)
  })
})

describe('Terminal', () => {
  beforeEach(() => {
    document.documentElement.setAttribute('data-style', 'terminal')
    rects.picker = { x: 130, y: 4, w: 140, h: 24 }
    rects.group = { x: 282, y: 4, w: 200, h: 24 }
    rects.people = { x: 494, y: 4, w: 66, h: 24 }
  })

  it('the picker and the tabs are one joined bar path, no masks; the right cluster is untouched', () => {
    render(<Bar />)
    frame()
    expect(bar().hasAttribute(JOINED_ATTR)).toBe(true)
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
    expect(piece('picker')).toBe(true)
    expect(piece('group')).toBe(true)
    expect(piece('cluster')).toBe(false)
    expect(renderMergeMasks).not.toHaveBeenCalled()
    const d = document.querySelector('[data-k2-merge="bar-fill"]')!.getAttribute('d') ?? ''
    // One loop round both.
    expect(d.match(/M/g)).toHaveLength(1)
    // One hairline, in the gap's middle.
    const dividers = document.querySelector('[data-k2-merge="bar-dividers"]')!.getAttribute('d') ?? ''
    expect(dividers.match(/M/g)).toHaveLength(1)
    expect(dividers).toContain('M275.5 ')
  })

  it('the people join as one more segment: one loop, a hairline each side of the tabs', () => {
    render(<Bar people />)
    frame()
    expect(piece('people')).toBe(true)
    const d = document.querySelector('[data-k2-merge="bar-fill"]')!.getAttribute('d') ?? ''
    expect(d.match(/M/g)).toHaveLength(1)
    const dividers = document.querySelector('[data-k2-merge="bar-dividers"]')!.getAttribute('d') ?? ''
    expect(dividers.match(/M/g)).toHaveLength(2)
    expect(dividers).toContain('M487.5 ')
  })

  it('Home: no picker, nothing joins', () => {
    render(<Bar server={false} />)
    frame()
    expect(bar().hasAttribute(JOINED_ATTR)).toBe(false)
  })
})

describe('the CSS', () => {
  const rule = (sel: string): string => {
    const i = css.indexOf(sel)
    return i < 0 ? '' : css.slice(i, css.indexOf('}', i))
  }

  it('merged pieces drop their own blur, fill, edge and drop; the cards are never named', () => {
    const body = rule('[data-chrome="bar"][data-k2-merged] [data-k2-merge-piece][data-material="frost"]:not([data-zen-root] *) {')
    expect(body).toContain('backdrop-filter: none;')
    expect(body).toContain('-webkit-backdrop-filter: none;')
    expect(body).toContain('--material-tint: transparent;')
    expect(body).toContain('box-shadow: none;')
    expect(css).not.toContain('data-nav-card')
  })

  it('guard: with the bar’s merged glass off, its groups have no glass and only the picker is a pill', () => {
    const sel =
      'html[data-style="glass"] [data-chrome="bar"]:has(.top-bar-merge:not([data-glass-merge])) :is([data-nav-group], [data-page-tabs], [data-nav-people], [data-top-bar-cluster])[data-material="frost"]:not([data-zen-root] *) {'
    const body = rule(sel)
    for (const d of ['--material-tint: transparent;', 'background: transparent;', '-webkit-backdrop-filter: none;', 'backdrop-filter: none;', 'border-color: transparent;', 'box-shadow: none;']) {
      expect([d, body.includes(d)]).toEqual([d, true])
    }
    expect(rule(sel.replace(' {', '::before {'))).toContain('content: none;')
    // The picker keeps its frost pill: it is never named.
    expect(sel).not.toContain('data-nav-picker')
    // The tabs' copy that fades out in a swap (nav-swap-motion's copyOf) loses data-nav-group and keeps data-page-tabs.
    expect(sel).toContain('[data-page-tabs]')
    // The layer says which: as the app ships it, no data-glass-merge.
    render(<TopBarMerge />)
    expect(screen.getByTestId('top-bar-merge').hasAttribute('data-glass-merge')).toBe(false)
  })

  // Reduce Glass's tiles set the frost's background directly, not through
  // --material-tint: a group would keep a solid pill without its own line.
  it('guard: in Reduce Glass’s tiles the bar’s groups have no pill either: their background is cleared, not only the tint', () => {
    const body = rule(
      'html[data-style="glass"] [data-chrome="bar"]:has(.top-bar-merge:not([data-glass-merge])) :is([data-nav-group], [data-page-tabs], [data-nav-people], [data-top-bar-cluster])[data-material="frost"]:not([data-zen-root] *) {',
    )
    expect(body).toMatch(/(^|[\s;{])background: transparent;/)
    // Nothing in the rule asks for data-frost: it holds with tiles and with frost.
    expect(body).not.toContain('data-frost')
  })

  it('guard: the tabs’ copy that fades out in a swap has no glass either: it is named by the bar’s rule', () => {
    const cluster = document.createElement('div')
    cluster.innerHTML =
      '<button data-nav-toggle=""></button><div data-nav-group="server" data-page-tabs="" data-material="frost" data-frost-shape="pill"></div>'
    document.body.appendChild(cluster)
    // jsdom lays nothing out: the group is on screen.
    vi.spyOn(Element.prototype, 'getClientRects').mockReturnValue([new DOMRect(0, 0, 200, 31)] as unknown as DOMRectList)
    try {
      const flight = { to: 'home', front: 'server', dx: -1, ms: 320, easing: 'ease', linear: false, pos: CARD_POS.glass, t0: 0, anims: [], ghosts: [] } as NavFlight
      const [ghost] = leaveGhosts(flight)
      expect(ghost.hasAttribute('data-nav-ghost')).toBe(true)
      expect(ghost.hasAttribute('data-nav-group')).toBe(false)
      expect(ghost.matches(':is([data-nav-group], [data-page-tabs], [data-nav-people], [data-top-bar-cluster])[data-material="frost"]')).toBe(true)
    } finally {
      cluster.remove()
    }
  })

  it('the leaving shape has no blur of its own (a blur must never animate)', () => {
    const body = rule('[data-k2-merge="leave-fill"] {')
    expect(body).toContain('background: var(--material-tint);')
    expect(body).not.toContain('backdrop')
  })

  it('the picker, the tabs and the people read one height token, in both Styles, over the bar’s own picker rule', () => {
    expect(css).toContain(
      'html[data-style] [data-chrome="bar"]:has(.top-bar-merge) :is(button[data-nav-picker], [data-nav-group], [data-nav-people]) { height: var(--bar-pill-h); }',
    )
    // The tabs' and the right cluster's height in Glass (24px + 3px each
    // side + the 0.5px rim each side); the controls' 24px in Terminal.
    expect(styleCss('glass')).toContain('--bar-pill-h: 31px;')
    expect(styleCss('terminal')).toContain('--bar-pill-h: 24px;')
  })

  it('Terminal: where the tabs end the joined bar, the last tab’s fills and underline follow its cut corner', () => {
    expect(
      rule(
        'html[data-style="terminal"] [data-chrome="bar"][data-k2-joined] [data-nav-group][data-k2-merge-piece]:not(:has(+ [data-nav-people][data-k2-merge-piece], + [data-top-bar-pipe] + [data-nav-people][data-k2-merge-piece])) > [data-page-tab]:last-child {',
      ),
    ).toContain('clip-path: var(--bar-merge-cut-end);')
    // The people, when they end it, and the picker at the start, likewise.
    expect(rule('html[data-style="terminal"] [data-chrome="bar"][data-k2-joined] [data-k2-merge-piece][data-nav-people] {')).toContain('clip-path: var(--bar-merge-cut-end);')
    expect(rule('html[data-style="terminal"] [data-chrome="bar"][data-k2-joined] button[data-k2-merge-piece][data-nav-picker] {')).toContain('clip-path: var(--bar-merge-cut-start);')
  })

  it('guard: the divider before the people sits in their neck, from the neck tokens, and takes their pull', () => {
    // Half of --bar-merge-gap each side of the 1px divider, in place of the
    // cluster's gap (navNeckStyle names it on the divider too).
    expect(rule('[data-top-bar-pipe]:has(+ [data-nav-people]) {')).toContain(
      'margin-inline: calc(var(--bar-merge-gap, 12px) / 2 - var(--k2-nav-cluster-gap, var(--bar-merge-gap, 12px)));',
    )
    expect(css).toContain('[data-top-bar-pipe] + [data-nav-people] { margin-left: 0; }')
  })

  it('Glass: the end tabs’ fills stay inside the pill’s round ends (24px circles, 3px in from the rim)', () => {
    const glass = styleCss('glass')
    expect(glass).toMatch(/\[data-style="glass"\] \[data-page-tab\]:not\(\[data-zen-root\] \*\) \{ border-radius: var\(--radius-pill\); width: 24px; height: 24px; padding: 0; \}/)
    expect(glass).toMatch(/\[data-style="glass"\] :is\(\[data-top-bar-cluster\], \[data-page-tabs\]\):not\(\[data-zen-root\] \*\) \{\s*--k2-capsule-gap: 8px;\s*padding: 3px;/)
  })

  it('the solid fallback keeps today’s gap', () => {
    expect(rule('html[data-style="glass"][data-frost="tile"] :is([data-nav-group], [data-nav-people]) {')).toContain('margin-left: 0;')
  })
})

describe('where it mounts', () => {
  it('first in the left chrome, only with the bar’s switch on', () => {
    const off = render(<DesktopChromeLeft />)
    expect(off.container.querySelector('[data-testid="top-bar-merge"]')).toBeNull()
    off.unmount()
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    const on = render(<DesktopChromeLeft />)
    expect(on.container.firstElementChild?.getAttribute('data-testid')).toBe('top-bar-merge')
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})
