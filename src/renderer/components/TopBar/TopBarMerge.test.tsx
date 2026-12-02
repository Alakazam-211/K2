// @vitest-environment jsdom
// The Home | Server bar's merged glass: one frosted layer under the picker,
// the tabs, the people and the right cluster (Glass), the tabs melting into
// the picker and the people with a slight neck each and every other piece
// keeping its own outline; the toggle's cards keep their own glass; never a
// mask while the bar moves (a swap, a resize); Terminal joins the picker,
// the tabs and the people into one bar.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const masks = vi.hoisted(() => ({ result: { fill: 'data:fill', edge: 'data:edge', sheen: 'data:sheen', shadow: null } as unknown }))
vi.mock('@/components/SessionView/floatMerge', async (orig) => ({
  ...(await orig<typeof import('@/components/SessionView/floatMerge')>()),
  renderMergeMasks: vi.fn(() => masks.result),
}))
// The left chrome's own pieces differ by platform (Linux's stoplights talk
// to the window); only where the layer mounts matters here.
vi.mock('./LinuxStoplights', () => ({ default: () => <span data-stub="stoplights" /> }))
vi.mock('./TrafficLightSpacer', () => ({ default: () => <span data-stub="spacer" /> }))
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})

import { MERGE_SETTLE_MS, renderMergeMasks, sdBox, shapeFromBox, smin, type Box } from '@/components/SessionView/floatMerge'
import { JOINED_ATTR, MERGED_ATTR, PIECE_ATTR } from '@/components/ui/merged-glass-engine'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import { NAV_HOME_SERVER_KEY } from '@/stores/nav-mode'
import TopBarMerge from './TopBarMerge'
import DesktopChromeLeft from './DesktopChromeLeft'
import { BAR_MERGE_GAP, BAR_MERGE_K, NAV_CLUSTER_GAP_VAR, TOP_BAR_MERGE, barMergePlan, navNeckStyle } from './top-bar-merge'

const css = readFileSync(resolve(__dirname, 'top-bar-merge.css'), 'utf8')
const styleCss = (id: string): string => readFileSync(resolve(__dirname, '..', '..', '..', '..', 'styles', id, 'overrides.css'), 'utf8')

type R = { x: number; y: number; w: number; h: number }
let rects: Record<string, R> = {}
let observers: Array<() => void> = []

function Bar({ server = true, people = false }: { server?: boolean; people?: boolean }) {
  return (
    <div data-testid="bar" data-chrome="bar">
      <div data-testid="left">
        <TopBarMerge />
        <button type="button" data-nav-toggle="" data-testid="toggle">
          <span data-nav-card="home" data-testid="card" />
        </button>
        {server && (
          <div data-server-switcher="">
            <button type="button" data-testid="picker" data-nav-picker="" data-material="frost" />
          </div>
        )}
        <div data-testid="group" data-nav-group={server ? 'server' : 'home'} data-material="frost" style={navNeckStyle(server)} />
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
/** A DOM change: the observers' callbacks run, then a frame. */
const mutated = async (): Promise<void> => {
  await act(async () => {})
  frame()
}
const bar = () => screen.getByTestId('bar')
const piece = (id: string) => screen.getByTestId(id).hasAttribute(PIECE_ATTR)

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout'] })
  vi.mocked(renderMergeMasks).mockClear()
  masks.result = { fill: 'data:fill', edge: 'data:edge', sheen: 'data:sheen', shadow: null }
  document.documentElement.setAttribute('data-style', 'glass')
  // The style store stamps jsdom (no backdrop-filter) as the solid fallback.
  document.documentElement.removeAttribute('data-frost')
  observers = []
  // Glass, Server: the picker (32px pill) BAR_MERGE_GAP from the tabs, the
  // people as far after them, the right cluster at the far end; the cards
  // in the toggle.
  rects = {
    bar: { x: 0, y: 0, w: 1200, h: 32 },
    toggle: { x: 80, y: 0, w: 36, h: 32 },
    card: { x: 82, y: 4, w: 24, h: 24 },
    picker: { x: 130, y: 0, w: 140, h: 32 },
    group: { x: 282, y: 0.5, w: 200, h: 31 },
    people: { x: 494, y: 0.5, w: 66, h: 31 },
    cluster: { x: 900, y: 0.5, w: 300, h: 31 },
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
  document.documentElement.removeAttribute('data-style')
  localStorage.clear()
})

describe('Glass', () => {
  it('one merged frost layer under the picker, the tabs and the right cluster; the cards keep their own', () => {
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
    expect(renderMergeMasks).toHaveBeenCalledTimes(1)
  })

  it('the tabs melt into the picker (the smooth plate); the cluster is a plain union; the bar’s own k', () => {
    render(<Bar />)
    frame()
    const call = vi.mocked(renderMergeMasks).mock.calls[0][0]
    // The plate is the tabs' 200 x 31 pill.
    expect(call.plate).toMatchObject({ hx: 100, hy: 15.5 })
    expect(call.others.map((s) => s.hx)).toEqual([70, 150])
    expect(call.k).toBe(BAR_MERGE_K)
  })

  it('the people bubble: one more piece of the layer, melting into the tabs', () => {
    render(<Bar people />)
    frame()
    expect(piece('people')).toBe(true)
    const call = vi.mocked(renderMergeMasks).mock.calls[0][0]
    expect(call.plate).toMatchObject({ hx: 100 })
    expect(call.others.map((s) => s.hx)).toEqual([70, 33, 150])
  })

  it('Home (no picker): the tabs stand alone, nothing melts, the layer is still shared', () => {
    render(<Bar server={false} />)
    frame()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    const call = vi.mocked(renderMergeMasks).mock.calls[0][0]
    expect(call.plate).toBeNull()
    expect(call.others).toHaveLength(2)
  })

  it('the masks never reach past the bar’s sides', () => {
    render(<Bar />)
    frame()
    const call = vi.mocked(renderMergeMasks).mock.calls[0][0]
    const left = parseFloat(document.querySelector<HTMLElement>('[data-k2-merge="glass"]')!.style.left)
    expect(left).toBeGreaterThanOrEqual(0)
    expect(left + call.width).toBeLessThanOrEqual(1200)
  })

  it('k is live: the token on the bar is read at each redraw, and the dev redraw asks for one', async () => {
    render(<Bar />)
    frame()
    expect(vi.mocked(renderMergeMasks).mock.calls[0][0].k).toBe(BAR_MERGE_K)
    screen.getByTestId('top-bar-merge').style.setProperty('--bar-merge-k', '24px')
    act(() => {
      ;(window as Window & { __k2BarMerge?: { redraw: () => void } }).__k2BarMerge!.redraw()
    })
    frame()
    act(() => {
      vi.advanceTimersByTime(MERGE_SETTLE_MS)
    })
    expect(renderMergeMasks).toHaveBeenCalledTimes(2)
    expect(vi.mocked(renderMergeMasks).mock.calls[1][0].k).toBe(24)
  })

  it('a window resize shows each piece’s own glass, and draws the masks once, after it’s still', async () => {
    render(<Bar />)
    frame()
    for (let n = 1; n <= 10; n++) {
      rects.bar = { ...rects.bar, w: 1200 - 4 * n }
      rects.cluster = { ...rects.cluster, x: 900 - 4 * n }
      resize()
      expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
      expect(piece('picker')).toBe(false)
    }
    expect(renderMergeMasks).toHaveBeenCalledTimes(1)
    act(() => {
      vi.advanceTimersByTime(MERGE_SETTLE_MS)
    })
    expect(renderMergeMasks).toHaveBeenCalledTimes(2)
    await act(async () => {})
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
  })

  it('a Home | Server swap: no mask while its copies slide; one redraw once it ends, without the copies', async () => {
    render(<Bar />)
    frame()
    expect(renderMergeMasks).toHaveBeenCalledTimes(1)
    // The swap leaves a copy of the picker (still glass) and marks the cards.
    const left = screen.getByTestId('left')
    const ghost = document.createElement('div')
    ghost.setAttribute('data-nav-ghost', '')
    ghost.innerHTML = '<button data-nav-picker data-material="frost" data-testid="ghost"></button>'
    rects.ghost = { x: 130, y: 0, w: 140, h: 32 }
    act(() => {
      left.insertBefore(ghost, left.children[1])
      screen.getByTestId('toggle').setAttribute('data-nav-swap-front', 'home')
    })
    await mutated()
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(false)
    // The swap runs longer than a settle: still no mask.
    act(() => {
      vi.advanceTimersByTime(MERGE_SETTLE_MS * 3)
    })
    expect(renderMergeMasks).toHaveBeenCalledTimes(1)
    // It ends: the copies go, the cards rest.
    act(() => {
      ghost.remove()
      screen.getByTestId('toggle').removeAttribute('data-nav-swap-front')
    })
    await mutated()
    act(() => {
      vi.advanceTimersByTime(MERGE_SETTLE_MS)
    })
    expect(renderMergeMasks).toHaveBeenCalledTimes(2)
    await act(async () => {})
    expect(bar().hasAttribute(MERGED_ATTR)).toBe(true)
    expect(vi.mocked(renderMergeMasks).mock.calls[1][0].others).toHaveLength(2)
  })

  it('a copy left mid-swap is never one of the pieces', () => {
    render(<Bar server={false} />)
    // A copy of the picker that outlived its swap.
    const ghost = document.createElement('div')
    ghost.setAttribute('data-nav-ghost', '')
    ghost.innerHTML = '<div data-server-switcher><button data-nav-picker data-material="frost" data-testid="ghost"></button></div>'
    rects.ghost = { x: 130, y: 0, w: 140, h: 32 }
    screen.getByTestId('left').appendChild(ghost)
    const root = screen.getByTestId('top-bar-merge')
    const plan = TOP_BAR_MERGE.measure({ root, host: bar(), look: 'glass', z: 1 })!
    expect(plan.plate).toBeNull()
    expect(plan.pieces.map((p) => p.el.dataset.testid)).toEqual(['group', 'cluster'])
    expect(screen.getByTestId('ghost').hasAttribute(PIECE_ATTR)).toBe(false)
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

  it('the gap and k are theme tokens (both Styles), the gap under k; the piece after a neck names the cluster’s gap', () => {
    for (const id of ['glass', 'terminal']) {
      expect(styleCss(id)).toContain(`--bar-merge-k: ${BAR_MERGE_K}px;`)
      expect(styleCss(id)).toContain(`--bar-merge-gap: ${BAR_MERGE_GAP}px;`)
    }
    expect(BAR_MERGE_GAP).toBeLessThan(BAR_MERGE_K)
    expect((navNeckStyle(true) as Record<string, string>)[NAV_CLUSTER_GAP_VAR]).toBe(`${TRAFFIC_LIGHT_CLUSTER_GAP_PX}px`)
    expect(navNeckStyle(false)).toBeUndefined()
    // The margin brings that gap down to the token.
    expect(css).toContain('margin-left: calc(var(--bar-merge-gap, 12px) - var(--k2-nav-cluster-gap, var(--bar-merge-gap, 12px)));')
  })

  // The neck's narrowest height between two pills, from the same distance
  // field the masks are drawn with, sampled every 0.05px.
  const neck = (h1: number, h2: number, gap: number, k: number): number => {
    const a = shapeFromBox({ x0: 0, y0: 0, x1: 140, y1: h1 }, h1 / 2)
    const bBox: Box = { x0: 140 + gap, y0: (h1 - h2) / 2, x1: 340 + gap, y1: (h1 + h2) / 2 }
    const b = shapeFromBox(bBox, h2 / 2)
    let thinnest = Infinity
    for (let x = 140; x <= 140 + gap; x += 0.1) {
      let top: number | null = null
      let bottom = 0
      for (let y = -10; y <= h1 + 10; y += 0.05) {
        if (smin(sdBox(x, y, a), sdBox(x, y, b), k) < 0) {
          if (top === null) top = y
          bottom = y
        }
      }
      thinnest = Math.min(thinnest, top === null ? 0 : bottom - top)
    }
    return thinnest
  }

  it('the necks read as a waist: two fifths to three fifths of the pills, and still a waist a pixel either side', () => {
    // Glass: the picker is 32px, the tabs and the people 31px.
    for (const [h1, h2] of [[32, 31], [31, 31]]) {
      const share = neck(h1, h2, BAR_MERGE_GAP, BAR_MERGE_K) / Math.min(h1, h2)
      expect(share).toBeGreaterThanOrEqual(0.4)
      expect(share).toBeLessThanOrEqual(0.6)
      for (const gap of [BAR_MERGE_GAP - 1, BAR_MERGE_GAP + 1]) {
        const off = neck(h1, h2, gap, BAR_MERGE_K) / Math.min(h1, h2)
        expect(off).toBeGreaterThan(0.33)
        expect(off).toBeLessThan(0.67)
      }
    }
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
