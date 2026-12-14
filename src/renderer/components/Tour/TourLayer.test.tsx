// @vitest-environment jsdom
// The tour's layer as drawn: the dim with its hole (one even-odd path, the
// opened surface joined in), the ring, the callout's footer, Esc and the
// arrow keys, focus and aria, reduced motion, the layer order and the
// Browser overlay claim.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

const claims: { active: boolean; fullscreen?: boolean; kind?: string }[] = []
vi.mock('@/lib/browser-overlay', () => ({
  useBrowserOverlay: (o: { active: boolean; fullscreen?: boolean; kind?: string }) => {
    claims.push({ active: o.active, fullscreen: o.fullscreen, kind: o.kind })
  },
}))
let reduced = false
vi.mock('@/hooks/useReducedMotion', () => ({ useReducedMotion: () => reduced }))
vi.mock('@/lib/zen/zen-view', () => ({ zenShownNow: () => false }))
vi.mock('@/lib/tours/context', () => ({ readTourContext: async () => CTX }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

import TourLayer, { framePaths, measureFrame, revealDelta, type TourFrame } from './TourLayer'
import { CALLOUT_FOOTER_SPLIT, TourCallout, calloutFooterStacked } from './TourCallout'
import type { Box } from '@/lib/tours/hole'
import {
  __resetTourRunnerForTests,
  __setTourDepsForTests,
  currentTourStep,
  startTour,
  tick,
  useTourRunner,
} from '@/lib/tours/runner'
import type { Tour, TourContext } from '@/lib/tours/types'
import type { TourClient } from '@/lib/tours/tour-client'
import { TOUR_CALLOUT_Z, TOUR_DIM_Z, CALL_RING_Z, SETTINGS_OVERLAY_Z } from '@/lib/overlay-layers'
import { PANEL_Z } from '@/components/Settings/ProfilePanel/panel-layers'
import { REDUCED_FADE_MS, RING_PULSE_MS } from './tour-motion'
import { useSendFeedbackStore } from '@/stores/send-feedback'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { TOURS_SWITCH_KEY } from '@/lib/tours/switch'

const CTX: TourContext = { role: 'owner', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }

type Rect = { left: number; top: number; width: number; height: number }
function place(el: Element, r: Rect): void {
  el.getBoundingClientRect = () =>
    ({ ...r, right: r.left + r.width, bottom: r.top + r.height, x: r.left, y: r.top, toJSON: () => r }) as DOMRect
}

function anchor(id: string, r: Rect = { left: 100, top: 10, width: 24, height: 24 }): HTMLButtonElement {
  const b = document.createElement('button')
  b.setAttribute('data-tour', id)
  b.textContent = id
  document.body.appendChild(b)
  place(b, r)
  return b
}

const animations: { el: Element; frames: Keyframe[]; opts: KeyframeAnimationOptions }[] = []
function stubAnimate(): void {
  const fn = function (this: Element, frames: Keyframe[], opts: KeyframeAnimationOptions) {
    animations.push({ el: this, frames, opts })
    return { finished: Promise.resolve(), cancel: () => {} } as unknown as Animation
  }
  ;(HTMLElement.prototype as unknown as { animate: unknown }).animate = fn
  ;(SVGElement.prototype as unknown as { animate: unknown }).animate = fn
}

const client: TourClient = {
  load: vi.fn(async () => null),
  progress: vi.fn(async () => null),
  finish: vi.fn(async () => null),
  stop: vi.fn(async () => null),
}

const TWO: Tour = {
  id: 't',
  steps: [
    { id: 'a', target: 'a', copy: 'The first part is for this. More about it here.', advance: 'next' },
    { id: 'b', target: 'b', copy: 'The second part. Open it to go on.', advance: 'click' },
  ],
}

async function begin(tour: Tour = TWO): Promise<void> {
  await act(async () => {
    await startTour(tour, { ctx: CTX })
  })
}

beforeEach(() => {
  setLocalFlag(TOURS_SWITCH_KEY, true)
  reduced = false
  claims.length = 0
  animations.length = 0
  stubAnimate()
  __setTourDepsForTests({ client, zenShown: () => false })
  vi.mocked(client.stop).mockClear()
})

afterEach(() => {
  act(() => __resetTourRunnerForTests())
  cleanup()
  document.body.innerHTML = ''
  document.documentElement.removeAttribute('data-style')
})

describe('the dim and the ring', () => {
  it('draws nothing while no tour runs', () => {
    render(<TourLayer />)
    expect(screen.queryByTestId('tour-layer')).toBeNull()
  })

  it('one even-odd path over the window with the hole cut out; presses inside the hole reach the app', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const svg = screen.getByTestId('tour-layer')
    const dim = screen.getByTestId('tour-dim')
    expect(svg.querySelector('mask')).toBeNull()
    expect(dim.getAttribute('fill-rule')).toBe('evenodd')
    expect(dim.getAttribute('fill')).toBe('var(--color-scrim)')
    expect(dim.getAttribute('d')?.match(/Z/g)).toHaveLength(2)
    // The svg lets presses through; only the dim's painted fill takes them.
    expect((svg as unknown as HTMLElement).style.pointerEvents).toBe('none')
    expect((dim as unknown as HTMLElement).style.pointerEvents.toLowerCase()).toBe('visiblepainted')
    // The ring: a canvas gap and an accent edge.
    const edge = screen.getByTestId('tour-ring-edge')
    expect(edge.getAttribute('stroke')).toBe('var(--color-accent)')
    expect(edge.getAttribute('stroke-width')).toBe('2')
    expect(screen.getByTestId('tour-ring').querySelector('[stroke="var(--color-bg-canvas)"]')?.getAttribute('stroke-width')).toBe('1')
  })

  it('a press on the dim goes no further', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const seen = vi.fn()
    document.addEventListener('mousedown', seen)
    fireEvent.mouseDown(screen.getByTestId('tour-dim'))
    document.removeEventListener('mousedown', seen)
    expect(seen).not.toHaveBeenCalled()
  })

  it('joins an opened surface into the hole while it is up', async () => {
    anchor('a', { left: 100, top: 10, width: 24, height: 24 })
    render(<TourLayer />)
    await begin({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A menu.', advance: 'next', opened: '[data-testid="menu"]' }] })
    const before = screen.getByTestId('tour-dim').getAttribute('d')
    const menu = document.createElement('div')
    menu.setAttribute('data-testid', 'menu')
    place(menu, { left: 90, top: 36, width: 200, height: 120 })
    document.body.appendChild(menu)
    // The next frame measures it.
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)))
    })
    const d = screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    expect(d).not.toBe(before)
    // Still one hole (window + one outline), reaching the menu's far corner.
    expect(d.match(/Z/g)).toHaveLength(2)
    expect(d).toContain('296')
    expect(d).toContain('162')
  })

  it('cuts the corners in Terminal and rounds them in Glass', () => {
    const f: TourFrame = {
      viewport: { width: 800, height: 600 },
      target: { left: 10, top: 10, width: 40, height: 20 },
      opened: null,
      shape: { kind: 'chamfer', c: 5 },
    }
    expect(framePaths(f).dim).not.toContain('A')
    expect(framePaths({ ...f, shape: { kind: 'round', r: 12 } }).dim).toContain('A')
  })

  /** Every coordinate an SVG path names (pairs after M, L, and the end
   *  point of each A). */
  function pathPoints(d: string): [number, number][] {
    const out: [number, number][] = []
    for (const m of d.matchAll(/([MLA])([^MLAZ]+)/g)) {
      const nums = m[2].trim().split(/[\s,]+/).map(Number)
      const xy = m[1] === 'A' ? nums.slice(5, 7) : nums.slice(0, 2)
      out.push([xy[0], xy[1]])
    }
    return out
  }

  /** The farthest any part of a stroke of `width` along `d` reaches. */
  function strokeReach(d: string, width: number): { minX: number; minY: number; maxX: number; maxY: number } {
    const pts = pathPoints(d)
    const xs = pts.map((p) => p[0])
    const ys = pts.map((p) => p[1])
    return {
      minX: Math.min(...xs) - width / 2,
      minY: Math.min(...ys) - width / 2,
      maxX: Math.max(...xs) + width / 2,
      maxY: Math.max(...ys) + width / 2,
    }
  }

  describe('at the window’s edges the whole ring stays inside it, in both looks', () => {
    const VPE = { width: 1440, height: 900 }
    const cases: [string, Box][] = [
      ['a top-bar tab 8 px from the top', { left: 233, top: 8, width: 36, height: 24 }],
      ['the sidebar row at the left edge', { left: 1, top: 79, width: 258, height: 46 }],
      ['the right drawer’s tab at the right edge', { left: 1334, top: 36, width: 106, height: 39 }],
      ['a column down to the bottom edge', { left: 502, top: 107, width: 347, height: 793 }],
      ['a section taller than the window', { left: 1200, top: 74, width: 240, height: 932 }],
    ]
    for (const shape of [
      { kind: 'round', r: 14 },
      { kind: 'chamfer', c: 7 },
    ] as const) {
      for (const [what, target] of cases) {
        it(`${shape.kind}: ${what}`, () => {
          const f: TourFrame = { viewport: VPE, target, opened: null, shape }
          const p = framePaths(f)
          const edge = strokeReach(p.edge, 2)
          expect(edge.minX).toBeGreaterThanOrEqual(-0.01)
          expect(edge.minY).toBeGreaterThanOrEqual(-0.01)
          expect(edge.maxX).toBeLessThanOrEqual(VPE.width + 0.01)
          expect(edge.maxY).toBeLessThanOrEqual(VPE.height + 0.01)
          // The ring's box (the callout's) is inside the window too.
          expect(p.ring.left).toBeGreaterThanOrEqual(0)
          expect(p.ring.top).toBeGreaterThanOrEqual(0)
          expect(p.ring.left + p.ring.width).toBeLessThanOrEqual(VPE.width)
          expect(p.ring.top + p.ring.height).toBeLessThanOrEqual(VPE.height)
          // The hole is cut where the ring is: 3 px inside the ring's box.
          const hole = strokeReach(p.dim.slice(p.dim.indexOf('Z') + 1), 0)
          expect(hole.minX).toBeCloseTo(p.ring.left + 3)
          expect(hole.minY).toBeCloseTo(p.ring.top + 3)
          expect(hole.maxX).toBeCloseTo(p.ring.left + p.ring.width - 3)
          expect(hole.maxY).toBeCloseTo(p.ring.top + p.ring.height - 3)
          // Sides that cross no edge keep their 6 px.
          if (target.left - 9 >= 0) expect(p.ring.left).toBe(target.left - 9)
          if (target.top - 9 >= 0) expect(p.ring.top).toBe(target.top - 9)
        })
      }
    }

    it('a target clear of every edge keeps target + 6 on all four sides', () => {
      const p = framePaths({ viewport: VPE, target: { left: 400, top: 300, width: 100, height: 40 }, opened: null, shape: { kind: 'round', r: 12 } })
      expect(p.ring).toEqual({ left: 391, top: 291, width: 118, height: 58 })
    })
  })

  it('rings the part of a target its scroller shows', async () => {
    const scroller = document.createElement('div')
    scroller.style.overflowY = 'auto'
    document.body.appendChild(scroller)
    // jsdom's window is 1024 × 768; the scroller ends at 700.
    place(scroller, { left: 700, top: 74, width: 240, height: 626 })
    const t = document.createElement('section')
    t.setAttribute('data-tour', 'a')
    scroller.appendChild(t)
    place(t, { left: 700, top: 74, width: 240, height: 932 })
    render(<TourLayer />)
    await begin({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] })
    const d = screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    // The hole is the shown part plus 6 (to 706), not the whole (to 1012).
    expect(d).toContain('706')
    expect(d).not.toContain('1012')
  })

  it('reads the look from <html data-style>', async () => {
    document.documentElement.setAttribute('data-style', 'terminal')
    anchor('a')
    render(<TourLayer />)
    await begin({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] })
    const d = screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    expect(d).not.toContain('A')
  })
})

describe('the callout', () => {
  it('shows the step, `1 of 2`, Stop tour, no Back on the first step, Next only on a next-step', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const callout = screen.getByTestId('tour-callout')
    expect(callout.getAttribute('role')).toBe('dialog')
    expect(callout.hasAttribute('aria-modal')).toBe(false)
    expect(callout.getAttribute('data-float')).toBe('popover')
    expect(callout.hasAttribute('data-k2-menu')).toBe(false)
    expect(screen.getByTestId('tour-count').textContent).toBe('1 of 2')
    expect(screen.getByTestId('tour-stop').textContent).toBe('Stop tour')
    expect(screen.queryByTestId('tour-back')).toBeNull()
    expect(screen.getByTestId('tour-next').textContent).toBe('Next')

    act(() => screen.getByTestId('tour-next').click())
    expect(screen.getByTestId('tour-count').textContent).toBe('2 of 2')
    expect(screen.getByTestId('tour-back')).toBeTruthy()
    // The last step's primary is Done.
    expect(screen.getByTestId('tour-next').textContent).toBe('Done')
  })

  it('a click step shows no Next unless it is the last', async () => {
    anchor('a')
    anchor('b')
    anchor('c')
    render(<TourLayer />)
    await begin({
      id: 't',
      steps: [
        { id: 'a', target: 'a', copy: 'Open A to go on.', advance: 'click' },
        { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
      ],
    })
    expect(screen.queryByTestId('tour-next')).toBeNull()
  })

  it('is labelled by its first sentence and describes the ringed control while the step is open', async () => {
    const a = anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const callout = screen.getByTestId('tour-callout')
    const label = document.getElementById(callout.getAttribute('aria-labelledby') ?? '')
    expect(label?.textContent).toBe('The first part is for this.')
    expect(screen.getByTestId('tour-copy').textContent).toBe('The first part is for this. More about it here.')
    expect(a.getAttribute('aria-describedby')).toBe(callout.id)
    act(() => screen.getByTestId('tour-stop').click())
    expect(a.hasAttribute('aria-describedby')).toBe(false)
  })

  it('takes focus on each step; Tab goes to the ringed control, then the buttons, and round', async () => {
    const a = anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const callout = screen.getByTestId('tour-callout')
    expect(document.activeElement).toBe(callout)
    fireEvent.keyDown(document.activeElement as Element, { key: 'Tab' })
    expect(document.activeElement).toBe(a)
    fireEvent.keyDown(a, { key: 'Tab' })
    expect(document.activeElement).toBe(screen.getByTestId('tour-stop'))
    fireEvent.keyDown(document.activeElement as Element, { key: 'Tab' })
    expect(document.activeElement).toBe(screen.getByTestId('tour-next'))
    fireEvent.keyDown(document.activeElement as Element, { key: 'Tab' })
    expect(document.activeElement).toBe(a)
    fireEvent.keyDown(a, { key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(screen.getByTestId('tour-next'))
  })

  it('gives focus back to where it was when the tour stops', async () => {
    const input = document.createElement('input')
    document.body.appendChild(input)
    input.focus()
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    expect(document.activeElement).toBe(screen.getByTestId('tour-callout'))
    const stop = screen.getByTestId('tour-stop')
    stop.focus()
    act(() => stop.click())
    expect(document.activeElement).toBe(input)
  })

  it('Esc is Stop tour (the step is kept for resuming)', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    act(() => {
      fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'Escape' })
    })
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(client.stop).toHaveBeenCalledWith('t', 0)
    expect(screen.queryByTestId('tour-callout')).toBeNull()
  })

  describe('Esc while the step’s own surface is open', () => {
    const MENU = '[data-testid="usage-menu"]'
    const SURFACE: Tour = {
      id: 't',
      steps: [
        { id: 'u', target: 'u', copy: 'Usage. Open it, then close it to go on.', advance: { appearsThenGone: MENU }, opened: MENU },
        { id: 'b', target: 'b', copy: 'Next part.', advance: 'next' },
      ],
    }
    /** A popover that closes on its own Esc (a `document` bubble
     *  listener, as the Usage menu's anchored-menu hook has). */
    function openMenu(): () => void {
      const menu = document.createElement('div')
      menu.setAttribute('data-testid', 'usage-menu')
      place(menu, { left: 90, top: 40, width: 200, height: 100 })
      document.body.appendChild(menu)
      const onKey = (e: KeyboardEvent): void => {
        if (e.key === 'Escape') menu.remove()
      }
      document.addEventListener('keydown', onKey)
      return () => document.removeEventListener('keydown', onKey)
    }

    it('closes the surface only: a page’s own Esc on window (the Library’s “leave”) never hears it', async () => {
      anchor('u')
      anchor('b')
      const pageEsc = vi.fn()
      const onPage = (e: KeyboardEvent): void => {
        if (e.key === 'Escape') pageEsc()
      }
      window.addEventListener('keydown', onPage)
      try {
        render(<TourLayer />)
        await begin(SURFACE)
        const off = openMenu()
        act(() => tick())
        expect(useTourRunner.getState().surfaceUp).toBe(true)
        act(() => {
          fireEvent.keyDown(document.body, { key: 'Escape' })
        })
        off()
        expect(document.querySelector(MENU)).toBeNull()
        expect(pageEsc).not.toHaveBeenCalled()
        expect(useTourRunner.getState().status).toBe('running')
        act(() => tick())
        expect(currentTourStep()?.id).toBe('b')
        expect(useTourRunner.getState().surfaceUp).toBe(false)
        // With no surface up, the page hears Esc as before (the callout's
        // own Esc stops the tour first).
        act(() => {
          fireEvent.keyDown(document.body, { key: 'Escape' })
        })
        expect(useTourRunner.getState().status).toBe('stopped')
      } finally {
        window.removeEventListener('keydown', onPage)
      }
    })

    it('goes to the surface, which closes; the step then moves on and the tour keeps running', async () => {
      anchor('u')
      anchor('b')
      render(<TourLayer />)
      await begin(SURFACE)
      const off = openMenu()
      act(() => tick())
      expect(useTourRunner.getState().surfaceUp).toBe(true)
      act(() => {
        fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'Escape' })
      })
      off()
      expect(document.querySelector(MENU)).toBeNull()
      expect(useTourRunner.getState().status).toBe('running')
      expect(client.stop).not.toHaveBeenCalled()
      act(() => tick())
      expect(currentTourStep()?.id).toBe('b')
      expect(useTourRunner.getState().surfaceUp).toBe(false)
    })

    it('with the surface closed, Esc is Stop tour again', async () => {
      anchor('u')
      anchor('b')
      render(<TourLayer />)
      await begin(SURFACE)
      act(() => tick())
      expect(useTourRunner.getState().surfaceUp).toBe(false)
      act(() => {
        fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'Escape' })
      })
      expect(useTourRunner.getState().status).toBe('stopped')
      expect(client.stop).toHaveBeenCalledWith('t', 0)
    })
  })

  it('a press on the ringed control does not stop the tour', async () => {
    const a = anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    fireEvent.pointerDown(a, { button: 0 })
    expect(useTourRunner.getState().status).toBe('running')
  })

  it('→ is Next and ← is Back; → does nothing on a click step', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    act(() => {
      fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'ArrowRight' })
    })
    expect(currentTourStep()?.id).toBe('b')
    act(() => {
      fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'ArrowLeft' })
    })
    expect(currentTourStep()?.id).toBe('a')
  })

  it('→ on a click step that isn’t the last does nothing', async () => {
    anchor('a')
    anchor('c')
    render(<TourLayer />)
    await begin({
      id: 't',
      steps: [
        { id: 'a', target: 'a', copy: 'Open A to go on.', advance: 'click' },
        { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
      ],
    })
    act(() => {
      fireEvent.keyDown(screen.getByTestId('tour-callout'), { key: 'ArrowRight' })
    })
    expect(currentTourStep()?.id).toBe('a')
  })
})

describe('Tab when a whole panel is circled', () => {
  const step: Tour = { id: 't', steps: [{ id: 'p', target: 'p', copy: 'Do this. Then that.', advance: { until: () => false } }, { id: 'z', target: 'z', copy: 'Z.', advance: 'next' }] }
  function panel(html: string): HTMLElement {
    const el = document.createElement('div')
    el.setAttribute('data-tour', 'p')
    el.innerHTML = html
    document.body.appendChild(el)
    place(el, { left: 300, top: 200, width: 400, height: 300 })
    render(<TourLayer />)
    return el
  }
  const FORM = `
    <button id="login">Pairs as</button>
    <button id="off" disabled>Off</button>
    <span style="display:none"><button id="hidden">Hidden</button></span>
    <div inert><button id="inert">Inert</button></div>
    <button id="skip" tabindex="-1">Skipped</button>
    <label><input type="radio" name="r" id="r1">1</label><label><input type="radio" name="r" id="r2" checked>2</label>
    <input id="password" type="password">
    <button id="pair">Pair a phone</button>`
  const at = (): string => (document.activeElement as HTMLElement).id || document.activeElement?.getAttribute('data-testid') || document.activeElement?.tagName || ''
  const tab = (shiftKey = false): string => {
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Tab', shiftKey })
    return at()
  }

  it('goes from the callout through the panel’s controls in order, then the buttons, and round', async () => {
    const out = anchor('outside')
    out.id = 'outside'
    panel(FORM)
    await begin(step)
    expect(at()).toContain('tour-callout')
    expect([tab(), tab(), tab(), tab(), tab(), tab()]).toEqual(['login', 'r2', 'password', 'pair', 'tour-stop', 'login'])
  })

  it('Shift+Tab goes back the same way', async () => {
    panel(FORM)
    await begin(step)
    expect([tab(true), tab(true), tab(true), tab(true), tab(true), tab(true)]).toEqual(['tour-stop', 'pair', 'password', 'r2', 'login', 'tour-stop'])
  })

  it('the page having put the focus in the panel (or on something Tab skips) goes on from there', async () => {
    panel(FORM)
    await begin(step)
    document.getElementById('password')!.focus()
    expect(tab()).toBe('pair')
    document.getElementById('skip')!.focus()
    expect(tab()).toBe('r2')
    document.getElementById('skip')!.focus()
    expect(tab(true)).toBe('login')
  })

  it('from anywhere outside the ring, it comes back to it', async () => {
    const out = anchor('outside')
    panel(FORM)
    await begin(step)
    out.focus()
    expect(tab()).toBe('login')
    out.focus()
    expect(tab(true)).toBe('tour-stop')
    ;(document.activeElement as HTMLElement).blur()
    expect(tab()).toBe('login')
  })

  it('a control that can be used only now is a stop from then on', async () => {
    panel(FORM)
    await begin(step)
    ;(document.getElementById('off') as HTMLButtonElement).disabled = false
    expect([tab(), tab()]).toEqual(['login', 'off'])
  })

  it('a dialog the app puts over the tour, and a list open on a field, keep their own Tab', async () => {
    panel(FORM)
    await begin(step)
    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'alertdialog')
    dialog.innerHTML = '<button id="ok">OK</button>'
    document.body.appendChild(dialog)
    document.getElementById('ok')!.focus()
    expect(tab()).toBe('ok')
    const field = document.getElementById('password')!
    field.setAttribute('aria-expanded', 'true')
    field.focus()
    expect(tab()).toBe('password')
  })
})

describe('something else the step needs beside its target', () => {
  it('joins the hole, with its own keys; the callout keeps clear of both', async () => {
    const thread = anchor('a', { left: 800, top: 100, width: 300, height: 500 })
    const terminal = anchor('term', { left: 480, top: 100, width: 320, height: 500 })
    let also: string | null = null
    render(<TourLayer />)
    await begin({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A. More.', advance: { until: () => false }, also: () => also }, { id: 'b', target: 'b', copy: 'B.', advance: 'next' }] })
    const hole = (): string => screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    const alone = hole()
    also = '[data-tour="term"]'
    await act(async () => new Promise((r) => setTimeout(r, 250)))
    expect(hole()).not.toBe(alone)
    expect(screen.getByTestId('tour-callout').hasAttribute('data-tour-compact')).toBe(false)
    // Tab in the terminal is the terminal's.
    terminal.focus()
    fireEvent.keyDown(terminal, { key: 'Tab' })
    expect(document.activeElement).toBe(terminal)
    thread.focus()
    fireEvent.keyDown(thread, { key: 'Tab' })
    expect(document.activeElement).toBe(screen.getByTestId('tour-stop'))
  })
})

describe('what the callout leaves in view', () => {
  it('a step’s keepFree is measured with the frame, and the callout keeps off it', async () => {
    const big = anchor('big', { left: 300, top: 100, width: 600, height: 660 })
    const newest = anchor('newest', { left: 320, top: 190, width: 500, height: 60 })
    big.appendChild(newest)
    expect(measureFrame(big, undefined, () => [newest]).free).toEqual([{ left: 320, top: 190, width: 500, height: 60 }])
    expect(measureFrame(big, undefined).free).toBeUndefined()
    const real = HTMLElement.prototype.getBoundingClientRect
    const own = real
    HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
      if (this.getAttribute('data-testid') === 'tour-callout') return { left: 0, top: 0, width: 300, height: 80, right: 300, bottom: 80, x: 0, y: 0, toJSON: () => ({}) } as DOMRect
      return own.call(this)
    }
    try {
      render(<TourLayer />)
      await begin({ id: 't', steps: [{ id: 'b', target: 'big', copy: 'Big. More.', advance: { until: () => false }, keepFree: () => [newest] }, { id: 'z', target: 'z', copy: 'Z.', advance: 'next' }] })
      const el = screen.getByTestId('tour-callout')
      expect(el.getAttribute('data-tour-side')).toBe('dock')
      expect(parseFloat(el.style.top)).toBeGreaterThanOrEqual(250)
    } finally {
      HTMLElement.prototype.getBoundingClientRect = real
    }
  })
})

describe('Tell us', () => {
  afterEach(() => act(() => useSendFeedbackStore.getState().close()))

  it('on every step of a tour, beside Stop tour: opens the feedback box with the tour and the step filled in; the tour waits', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin({ ...TWO, id: 'tour_app' })
    vi.mocked(client.finish).mockClear()
    fireEvent.click(screen.getByTestId('tour-next'))
    expect(screen.getByTestId('tour-tell-us').textContent).toBe('Tell us')
    fireEvent.click(screen.getByTestId('tour-tell-us'))
    expect(useSendFeedbackStore.getState()).toMatchObject({ open: true, tab: 'send', startText: 'Guided tour “Tour the app”, step 2 of 2:\n' })
    expect(screen.queryByTestId('tour-callout')).toBeNull()
    expect(screen.queryByTestId('tour-layer')).toBeNull()
    expect(useTourRunner.getState().status).toBe('paused')
    act(() => useSendFeedbackStore.getState().close())
    await act(async () => new Promise((r) => setTimeout(r, 150)))
    expect(screen.getByTestId('tour-count').textContent).toBe('2 of 2')
    expect(client.stop).not.toHaveBeenCalled()
    expect(client.finish).not.toHaveBeenCalled()
  })

  it('not on a row’s short guide', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin({ ...TWO, id: 'guide_phone' })
    expect(screen.getByTestId('tour-stop')).toBeTruthy()
    expect(screen.queryByTestId('tour-tell-us')).toBeNull()
  })
})

describe('motion', () => {
  it('pulses the ring once on arrival and slides the callout in', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    const ring = screen.getByTestId('tour-ring')
    const pulses = animations.filter((a) => a.el === ring)
    expect(pulses).toHaveLength(1)
    expect(pulses[0].opts.duration).toBe(RING_PULSE_MS)
    expect(pulses[0].frames[0]).toMatchObject({ opacity: 0.4, transform: 'scale(1.04)' })
    expect(pulses[0].opts.iterations ?? 1).toBe(1)
    const callout = animations.find((a) => a.el === screen.getByTestId('tour-callout'))
    expect(String(callout?.frames[0].transform)).toMatch(/translate/)
  })

  it('glides the ring between targets on screen together; the hole is at the new target at once', async () => {
    let now = 1000
    vi.spyOn(performance, 'now').mockImplementation(() => now)
    anchor('a', { left: 100, top: 10, width: 24, height: 24 })
    anchor('b', { left: 500, top: 10, width: 24, height: 24 })
    render(<TourLayer />)
    await begin()
    act(() => screen.getByTestId('tour-next').click())
    // At the glide's start the drawn ring is still where the last one was…
    let edge = screen.getByTestId('tour-ring-edge').getAttribute('d') ?? ''
    expect(edge).toMatch(/M9\d(\.\d+)? /)
    expect(edge).not.toMatch(/M49\d/)
    // …but the hole (what presses go through) is already at the new one.
    let d = screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    expect(d).toContain('M494 10')
    expect(d).not.toContain('M94 10')
    now += 1000
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)))
    })
    edge = screen.getByTestId('tour-ring-edge').getAttribute('d') ?? ''
    expect(edge).toMatch(/M49\d/)
    d = screen.getByTestId('tour-dim').getAttribute('d') ?? ''
    expect(d).toContain('M494 10')
    vi.mocked(performance.now).mockRestore()
  })

  it('reduced motion: the hole arrives in place', async () => {
    reduced = true
    anchor('a', { left: 100, top: 10, width: 24, height: 24 })
    anchor('b', { left: 500, top: 10, width: 24, height: 24 })
    render(<TourLayer />)
    await begin()
    act(() => screen.getByTestId('tour-next').click())
    expect(screen.getByTestId('tour-dim').getAttribute('d')).toContain('494')
  })

  it('reduced motion: no pulse, glide or slide; only short opacity fades', async () => {
    reduced = true
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    act(() => screen.getByTestId('tour-next').click())
    expect(animations.length).toBeGreaterThan(0)
    for (const a of animations) {
      for (const f of a.frames) expect(f.transform).toBeUndefined()
      expect(Number(a.opts.duration)).toBeLessThanOrEqual(REDUCED_FADE_MS)
    }
    expect(animations.some((a) => a.el === screen.getByTestId('tour-ring'))).toBe(false)
  })

  it('fades the dim out after Stop, then removes it', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    act(() => screen.getByTestId('tour-stop').click())
    expect(screen.queryByTestId('tour-layer')).toBeNull()
    const ghost = screen.getByTestId('tour-ghost')
    expect((ghost as unknown as HTMLElement).style.pointerEvents).toBe('none')
    await act(async () => {
      await Promise.resolve()
    })
    expect(screen.queryByTestId('tour-ghost')).toBeNull()
  })
})

describe('layers', () => {
  it('sits above every dialog, menu, panel and toast; the callout above the dim', () => {
    const DIALOG_FRAME_Z = 99999 // components/ui/Dialog.tsx DialogFrame
    const CONTEXT_MENU_Z = 99999 // components/ContextMenu/ContextMenu.tsx
    const TOAST_Z = 9999 // components/Toast/Toast.tsx over Settings
    expect(TOUR_DIM_Z).toBeGreaterThanOrEqual(100000)
    for (const z of [DIALOG_FRAME_Z, CONTEXT_MENU_Z, TOAST_Z, PANEL_Z, CALL_RING_Z, SETTINGS_OVERLAY_Z]) {
      expect(TOUR_DIM_Z).toBeGreaterThan(z)
    }
    expect(TOUR_CALLOUT_Z).toBeGreaterThan(TOUR_DIM_Z)
  })

  it('draws at those layers', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    expect((screen.getByTestId('tour-layer') as unknown as HTMLElement).style.zIndex).toBe(String(TOUR_DIM_Z))
    expect(screen.getByTestId('tour-callout').style.zIndex).toBe(String(TOUR_CALLOUT_Z))
  })

  it('claims the window over a native Browser page while it runs, and the callout claims its box', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    expect(claims.some((c) => c.active && c.fullscreen && c.kind === 'modal')).toBe(true)
    expect(claims.some((c) => c.active && !c.fullscreen && c.kind === 'popover')).toBe(true)
  })

  it('the dim is not a scrim the profile panel would stand back for', async () => {
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await begin()
    expect(document.querySelector('[data-scrim]')).toBeNull()
    expect(document.querySelector('[aria-modal="true"]')).toBeNull()
  })
})

describe('bringing the target into view', () => {
  it('leaves a target in view alone', () => {
    expect(revealDelta({ start: 100, end: 200 }, { start: 50, end: 800 })).toBe(0)
  })
  it('scrolls the least that shows it: up to its top, down to its bottom', () => {
    expect(revealDelta({ start: 20, end: 120 }, { start: 50, end: 800 })).toBe(-30)
    expect(revealDelta({ start: 700, end: 900 }, { start: 50, end: 800 })).toBe(100)
  })
  it('shows the top of a target taller than the view', () => {
    expect(revealDelta({ start: 438, end: 1279 }, { start: 74, end: 900 })).toBe(364)
    expect(revealDelta({ start: -200, end: 1000 }, { start: 74, end: 900 })).toBe(-274)
  })
})

describe('the callout holds its place', () => {
  it('moves off a menu the step opened, and stays put when the menu closes (a press on Next lands)', () => {
    const real = HTMLElement.prototype.getBoundingClientRect
    HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
      if (this.getAttribute('data-testid') === 'tour-callout') {
        return { left: 0, top: 0, width: 300, height: 100, right: 300, bottom: 100, x: 0, y: 0, toJSON: () => ({}) } as DOMRect
      }
      return real.call(this)
    }
    try {
      const target = anchor('t', { left: 400, top: 40, width: 30, height: 30 })
      const tab: Box = { left: 391, top: 31, width: 48, height: 48 }
      const menu: Box = { left: 391, top: 70, width: 200, height: 180 }
      const props = {
        copy: 'New tabs.',
        n: 2,
        of: 5,
        primary: true,
        target,
        stepKey: 1,
        reduced: true,
        onNext: () => {},
        onBack: () => {},
        onStop: () => {},
      }
      const { rerender } = render(<TourCallout {...props} ring={tab} ringPieces={[tab]} />)
      const el = screen.getByTestId('tour-callout')
      const first = el.style.top
      expect(first).toBe(`${31 + 48 + 10}px`)
      rerender(<TourCallout {...props} ring={{ left: 391, top: 31, width: 200, height: 219 }} ringPieces={[tab, menu]} />)
      const open = el.style.top
      expect(open).toBe(`${70 + 180 + 10}px`)
      rerender(<TourCallout {...props} ring={tab} ringPieces={[tab]} />)
      expect(el.style.top).toBe(open)
      // The target moving (a scroll) places it afresh.
      const moved: Box = { left: 391, top: 131, width: 48, height: 48 }
      rerender(<TourCallout {...props} ring={moved} ringPieces={[moved]} />)
      expect(el.style.top).toBe(`${131 + 48 + 10}px`)
    } finally {
      HTMLElement.prototype.getBoundingClientRect = real
    }
  })
})

describe('the callout’s footer', () => {
  it('stacks under 240 px: the count alone, then the buttons on one line', () => {
    expect(CALLOUT_FOOTER_SPLIT).toBe(240)
    expect(calloutFooterStacked(200)).toBe(true)
    expect(calloutFooterStacked(239)).toBe(true)
    expect(calloutFooterStacked(240)).toBe(false)
    expect(calloutFooterStacked(320)).toBe(false)
  })

  function renderHeld(ringPieces: Box[], ring: Box): HTMLElement {
    const real = HTMLElement.prototype.getBoundingClientRect
    HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
      if (this.getAttribute('data-testid') === 'tour-callout') {
        // Its own width up to 320; narrower when held (its text wraps).
        const cap = parseFloat(this.style.maxWidth) || 320
        const w = Math.min(320, cap)
        const h = Math.ceil(60 + (40 * 320) / w)
        return { left: 0, top: 0, width: w, height: h, right: w, bottom: h, x: 0, y: 0, toJSON: () => ({}) } as DOMRect
      }
      return real.call(this)
    }
    try {
      const target = anchor('t', { left: 990, top: 3, width: 30, height: 30 })
      render(
        <TourCallout
          copy="Your profile and this device’s settings. Open it, then close it to go on."
          n={11}
          of={12}
          primary={false}
          ring={ring}
          ringPieces={ringPieces}
          target={target}
          stepKey={1}
          reduced
          onNext={() => {}}
          onBack={() => {}}
          onStop={() => {}}
        />,
      )
      return screen.getByTestId('tour-callout')
    } finally {
      HTMLElement.prototype.getBoundingClientRect = real
    }
  }

  it('beside a wide dialog it narrows (not under 200) and its footer stacks, buttons in order and unwrapped', () => {
    // jsdom's window is 1024 × 768: a dialog leaving 220 px to its left.
    const button: Box = { left: 987, top: 0, width: 36, height: 36 }
    const dialog: Box = { left: 236, top: 60, width: 770, height: 680 }
    const el = renderHeld([button, dialog], { left: 236, top: 0, width: 787, height: 740 })
    const w = parseFloat(el.style.maxWidth)
    expect(w).toBeGreaterThanOrEqual(200)
    expect(w).toBeLessThan(240)
    expect(el.getAttribute('data-tour-footer')).toBe('stacked')
    const footer = screen.getByTestId('tour-footer')
    // The count first, alone; then one group of buttons: Stop tour, Back.
    expect(footer.children[0]).toBe(screen.getByTestId('tour-count'))
    const buttons = screen.getByTestId('tour-buttons')
    expect([...buttons.querySelectorAll('button')].map((b) => b.getAttribute('data-testid'))).toEqual(['tour-stop', 'tour-back'])
    for (const b of buttons.querySelectorAll('button')) expect(b.className).toContain('whitespace-nowrap')
  })

  it('at its own width (240 and over) the footer is one line', () => {
    const tab: Box = { left: 391, top: 31, width: 48, height: 48 }
    const el = renderHeld([tab], tab)
    expect(el.style.maxWidth).not.toMatch(/^\d+px$/)
    expect(el.getAttribute('data-tour-footer')).toBe('row')
  })
})

describe('while the step’s own surface is open: the one-line bar', () => {
  const MENU = '[data-testid="usage-menu"]'
  const SURFACE: Tour = {
    id: 't',
    steps: [
      { id: 'x', target: 'x', copy: 'First.', advance: 'next' },
      { id: 'u', target: 'u', copy: 'Usage is what your plans have left. Open it, then close it to go on.', advance: { appearsThenGone: MENU }, opened: MENU },
      { id: 'b', target: 'b', copy: 'Next part.', advance: 'next' },
    ],
  }
  function openMenu(): HTMLElement {
    const menu = document.createElement('div')
    menu.setAttribute('data-testid', 'usage-menu')
    place(menu, { left: 90, top: 40, width: 200, height: 100 })
    document.body.appendChild(menu)
    return menu
  }

  it('shows only while the surface is open: count, “Close it to go on.”, Stop tour and Back; the full callout comes back when it closes', async () => {
    anchor('x')
    anchor('u')
    anchor('b')
    render(<TourLayer />)
    await begin(SURFACE)
    act(() => screen.getByTestId('tour-next').click())
    act(() => tick())
    const callout = screen.getByTestId('tour-callout')
    expect(callout.hasAttribute('data-tour-compact')).toBe(false)
    expect(screen.getByTestId('tour-copy').textContent).toContain('Usage is what')
    const menu = openMenu()
    act(() => tick())
    expect(callout.hasAttribute('data-tour-compact')).toBe(true)
    expect(screen.queryByTestId('tour-copy')).toBeNull()
    expect(screen.getByTestId('tour-count').textContent).toBe('2 of 3')
    expect(screen.getByTestId('tour-status').textContent).toBe('Close it to go on.')
    expect(screen.getByTestId('tour-stop')).toBeTruthy()
    expect(screen.getByTestId('tour-back')).toBeTruthy()
    expect(screen.queryByTestId('tour-next')).toBeNull()
    // Back does what Back does.
    // (Closing the surface instead:)
    menu.remove()
    act(() => tick())
    // The step moved on (appears then gone) to the next one, in full.
    expect(currentTourStep()?.id).toBe('b')
    const again = screen.getByTestId('tour-callout')
    expect(again.hasAttribute('data-tour-compact')).toBe(false)
    expect(screen.getByTestId('tour-copy').textContent).toBe('Next part.')
  })

  it('a Next step with a menu: the bar while it’s open, the full callout (with Next) once it’s closed', async () => {
    anchor('x')
    anchor('n')
    const steps: Tour = {
      id: 't',
      steps: [
        { id: 'x', target: 'x', copy: 'First.', advance: 'next' },
        { id: 'n', target: 'n', copy: 'New tabs.', advance: 'next', opened: MENU },
      ],
    }
    render(<TourLayer />)
    await begin(steps)
    act(() => screen.getByTestId('tour-next').click())
    act(() => tick())
    const menu = openMenu()
    act(() => tick())
    const callout = screen.getByTestId('tour-callout')
    expect(callout.hasAttribute('data-tour-compact')).toBe(true)
    menu.remove()
    act(() => tick())
    expect(callout.hasAttribute('data-tour-compact')).toBe(false)
    expect(screen.getByTestId('tour-next').textContent).toBe('Done')
    act(() => screen.getByTestId('tour-back').click())
    expect(currentTourStep()?.id).toBe('x')
  })

  it('announces the switch once, through one polite live region that stays in place', async () => {
    anchor('x')
    anchor('u')
    anchor('b')
    render(<TourLayer />)
    await begin(SURFACE)
    act(() => screen.getByTestId('tour-next').click())
    act(() => tick())
    const status = screen.getByTestId('tour-status')
    expect(status.getAttribute('role')).toBe('status')
    expect(status.getAttribute('aria-live')).toBe('polite')
    expect(status.textContent).toBe('')
    openMenu()
    act(() => tick())
    // The same node (a live region must be there before its text changes).
    expect(screen.getByTestId('tour-status')).toBe(status)
    expect(status.textContent).toBe('Close it to go on.')
    expect(document.querySelectorAll('[aria-live]').length).toBe(1)
    // The dialog keeps its name from the step's first sentence.
    const callout = screen.getByTestId('tour-callout')
    expect(document.getElementById(callout.getAttribute('aria-labelledby') ?? '')?.textContent).toBe('Usage is what your plans have left.')
  })

  it('a press on the bar holds it as a bar until the press ends, even if the surface closes meanwhile', async () => {
    vi.useFakeTimers()
    try {
      anchor('x')
      anchor('n')
      render(<TourLayer />)
      await begin({
        id: 't',
        steps: [
          { id: 'x', target: 'x', copy: 'First.', advance: 'next' },
          { id: 'n', target: 'n', copy: 'New tabs.', advance: 'next', opened: MENU },
        ],
      })
      act(() => screen.getByTestId('tour-next').click())
      act(() => tick())
      const menu = openMenu()
      act(() => tick())
      const callout = screen.getByTestId('tour-callout')
      fireEvent.pointerDown(screen.getByTestId('tour-back'))
      menu.remove()
      act(() => tick())
      expect(callout.hasAttribute('data-tour-compact')).toBe(true)
      fireEvent.pointerUp(window)
      act(() => {
        vi.runOnlyPendingTimers()
      })
      expect(callout.hasAttribute('data-tour-compact')).toBe(false)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('the bar’s line and its Next', () => {
  const MENU = '[data-testid="a-menu"]'
  function openMenu(): HTMLElement {
    const menu = document.createElement('div')
    menu.setAttribute('data-testid', 'a-menu')
    place(menu, { left: 90, top: 40, width: 200, height: 100 })
    document.body.appendChild(menu)
    return menu
  }

  it('says the step’s own line, and announces that line', async () => {
    anchor('v')
    anchor('z')
    render(<TourLayer />)
    await begin({
      id: 't',
      steps: [
        { id: 'v', target: 'v', copy: 'The view. Open it and choose Thread to go on.', compact: 'Choose Thread to go on.', advance: { until: () => false }, opened: MENU },
        { id: 'z', target: 'z', copy: 'Last.', advance: 'next' },
      ],
    })
    const status = screen.getByTestId('tour-status')
    openMenu()
    act(() => tick())
    expect(screen.getByTestId('tour-callout').hasAttribute('data-tour-compact')).toBe(true)
    expect(screen.getByTestId('tour-status')).toBe(status)
    expect(status.textContent).toBe('Choose Thread to go on.')
    expect(status.getAttribute('aria-live')).toBe('polite')
    // Not a Next step: no Next on the bar.
    expect(screen.queryByTestId('tour-next')).toBeNull()
  })

  it('a Next step: Stop tour, Back, Next on the bar; Next closes the surface and moves on', async () => {
    anchor('x')
    anchor('n')
    anchor('z')
    const close = vi.fn(() => document.querySelector(MENU)?.remove())
    render(<TourLayer />)
    await begin({
      id: 't',
      steps: [
        { id: 'x', target: 'x', copy: 'First.', advance: 'next' },
        { id: 'n', target: 'n', copy: 'New tabs.', compact: 'Close it, or press Next.', advance: 'next', opened: MENU, close },
        { id: 'z', target: 'z', copy: 'Last.', advance: 'next' },
      ],
    })
    act(() => screen.getByTestId('tour-next').click())
    act(() => tick())
    openMenu()
    act(() => tick())
    expect(screen.getByTestId('tour-callout').hasAttribute('data-tour-compact')).toBe(true)
    expect(screen.getByTestId('tour-status').textContent).toBe('Close it, or press Next.')
    const order = [...screen.getByTestId('tour-buttons').querySelectorAll('button')].map((b) => b.getAttribute('data-testid'))
    expect(order).toEqual(['tour-stop', 'tour-back', 'tour-next'])
    expect(screen.getByTestId('tour-next').textContent).toBe('Next')
    act(() => screen.getByTestId('tour-next').click())
    expect(close).toHaveBeenCalled()
    expect(document.querySelector(MENU)).toBeNull()
    expect(currentTourStep()?.id).toBe('z')
  })

  it('Done on the bar of a last step finishes the tour', async () => {
    anchor('x')
    anchor('n')
    render(<TourLayer />)
    await begin({
      id: 't',
      steps: [
        { id: 'x', target: 'x', copy: 'First.', advance: 'next' },
        { id: 'n', target: 'n', copy: 'New tabs.', compact: 'Close it, or press Next.', advance: 'next', opened: MENU },
      ],
    })
    act(() => screen.getByTestId('tour-next').click())
    act(() => tick())
    openMenu()
    act(() => tick())
    const done = screen.getByTestId('tour-next')
    expect(done.textContent).toBe('Done')
    act(() => done.click())
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(client.finish).toHaveBeenCalled()
  })
})

describe('the radius round a square target', () => {
  afterEach(() => document.documentElement.removeAttribute('style'))

  it('guard: a token written as a calc() is worked out, once, and leaves nothing on the page', () => {
    document.documentElement.setAttribute('data-style', 'glass')
    const square = anchor('square', { left: 100, top: 100, width: 300, height: 200 })
    const real = window.getComputedStyle
    let asked = 0
    // The browser's part: jsdom doesn't work a calc() out.
    const spy = vi.spyOn(window, 'getComputedStyle').mockImplementation((el, pseudo) => {
      const cs = real.call(window, el, pseudo)
      if (!(el instanceof HTMLElement) || !el.hidden) return cs
      asked++
      expect(el.style.borderTopLeftRadius).toContain('calc(')
      return { borderTopLeftRadius: '16px' } as CSSStyleDeclaration
    })
    document.documentElement.style.setProperty('--radius-selector', 'calc(16px * 1)')
    const before = document.body.childElementCount
    expect(measureFrame(square, undefined).shape).toEqual({ kind: 'round', r: 22 })
    expect(measureFrame(square, undefined).shape).toEqual({ kind: 'round', r: 22 })
    expect(asked).toBe(1)
    expect(document.body.childElementCount).toBe(before)
    // Plain px needs no element.
    document.documentElement.style.setProperty('--radius-selector', '6px')
    expect(measureFrame(square, undefined).shape).toEqual({ kind: 'round', r: 12 })
    expect(asked).toBe(1)
    spy.mockRestore()
  })
})
