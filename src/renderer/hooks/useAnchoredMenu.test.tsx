// @vitest-environment jsdom
//
// "In home, when I select the drop-down, the options are
// cut-off because the agent section borders cuts it off." Dropdown menus are
// portalled and fixed to their trigger (`useAnchoredMenu`), so no clipping
// ancestor can cut them off: the focus-group dropdown (Agents sidebar, Zen's
// Agents view) and the Home picker (Home sidebar).

import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { useHomesStore } from '@/stores/homes'
import { useState } from 'react'
import { ANCHORED_MENU_MARGIN, ZEN_ANCHORED_MENU_LAYER, anchoredMenuBox, useAnchoredMenu } from './useAnchoredMenu'
import {
  applyAppZoomForTest,
  onScreen,
  relayout,
  resetAppZoomForTest,
  setCssSize,
  setScreenRect,
  setWindowSize,
} from '@/test-utils/app-zoom'

const OPTIONS = [
  { id: 'g-work', name: 'Work', color: '#f00' },
  { id: 'g-play', name: 'Play', color: null },
  { id: 'g-ops', name: 'Ops', color: null },
]

afterEach(() => {
  cleanup()
})

/** Give `el` a fixed rect (jsdom has no layout). */
function setRect(el: Element, r: { top: number; left: number; width: number; height: number }): void {
  const rect = { ...r, right: r.left + r.width, bottom: r.top + r.height, x: r.left, y: r.top }
  ;(el as HTMLElement).getBoundingClientRect = () => ({ ...rect, toJSON: () => rect }) as DOMRect
}

function menuEl(selector = '[data-focus-group-menu]'): HTMLElement {
  const el = document.querySelector(selector)
  if (!(el instanceof HTMLElement)) throw new Error(`no open menu ${selector}`)
  return el
}

/** A card that clips like Zen's column card (`overflow: hidden`), with the
 *  dropdown inside, on its own layer. */
function renderClipped(onChange = vi.fn(), wrap?: (n: React.ReactNode) => React.ReactNode): {
  card: HTMLElement
  trigger: HTMLElement
  onChange: ReturnType<typeof vi.fn>
} {
  const tree = (
    <div data-card="" style={{ overflow: 'hidden', height: 40, position: 'relative', zIndex: 7 }}>
      <FocusGroupDropdown options={OPTIONS} value="g-work" onChange={onChange} />
    </div>
  )
  render(<>{wrap ? wrap(tree) : tree}</>)
  const card = document.querySelector('[data-card]') as HTMLElement
  const trigger = card.querySelector('[data-focus-group-trigger]') as HTMLElement
  if (!trigger) throw new Error('no focus-group trigger')
  setRect(trigger.parentElement as HTMLElement, { top: 100, left: 20, width: 190, height: 28 })
  return { card, trigger, onChange }
}

describe('anchoredMenuBox', () => {
  const vp = { width: 1000, height: 800 }
  const opts = { gap: 2, width: 'match' as const, minWidth: 0, menuWidth: 0 }

  it('opens below the trigger at the trigger’s width', () => {
    expect(anchoredMenuBox({ top: 100, bottom: 128, left: 20, width: 190 }, vp, 200, opts)).toEqual({
      placement: 'down',
      top: 130,
      left: 20,
      width: 190,
      minWidth: 190,
    })
  })

  it('flips upward when there isn’t room below and there is more above', () => {
    expect(anchoredMenuBox({ top: 700, bottom: 728, left: 20, width: 190 }, vp, 200, opts)).toEqual({
      placement: 'up',
      bottom: 102,
      left: 20,
      width: 190,
      minWidth: 190,
    })
  })

  it('stays below when below still has more room than above', () => {
    expect(anchoredMenuBox({ top: 300, bottom: 328, left: 20, width: 190 }, vp, 600, opts).placement).toBe('down')
  })

  it('keeps the menu inside the window horizontally; `min` is at least the trigger and the floor', () => {
    const box = anchoredMenuBox({ top: 10, bottom: 30, left: 950, width: 60 }, vp, 100, {
      gap: 4,
      width: 'min',
      minWidth: 180,
      menuWidth: 120,
    })
    expect(box).toEqual({ placement: 'down', top: 34, left: 1000 - ANCHORED_MENU_MARGIN - 180, minWidth: 180 })
  })

  // prd-zen-freeform-chrome FC18 / FC20 / FC-T11: Zen opens toward the page.
  it('`prefer: up` opens above (a bottom band), and flips down only when above has no room and below has more', () => {
    const atBottom = { top: 740, bottom: 770, left: 20, width: 120 }
    expect(anchoredMenuBox(atBottom, vp, 200, { ...opts, width: 'min', prefer: 'up' })).toEqual({
      placement: 'up',
      bottom: 62,
      left: 20,
      minWidth: 120,
    })
    // Even with room below, `up` stays up while above fits.
    expect(anchoredMenuBox({ top: 400, bottom: 430, left: 20, width: 120 }, vp, 200, { ...opts, prefer: 'up' }).placement).toBe('up')
    // Near the top with no room above: down.
    expect(anchoredMenuBox({ top: 40, bottom: 70, left: 20, width: 120 }, vp, 200, { ...opts, prefer: 'up' }).placement).toBe('down')
  })

  it('`align: end` lines the menu up with the trigger’s right edge', () => {
    const box = anchoredMenuBox({ top: 10, bottom: 40, left: 800, width: 30 }, vp, 100, {
      gap: 6,
      width: 'min',
      minWidth: 240,
      menuWidth: 0,
      align: 'end',
    })
    expect(box).toEqual({ placement: 'down', top: 46, left: 830 - 240, minWidth: 240 })
  })
})

describe('FocusGroupDropdown in a clipping card', () => {
  it('renders the menu outside the card (portal, fixed), at the trigger’s width, on a layer above the card', () => {
    const { card, trigger } = renderClipped()
    act(() => {
      fireEvent.click(trigger)
    })
    const menu = menuEl()
    expect(card.contains(menu)).toBe(false)
    expect(menu.parentElement).toBe(document.body)
    expect(menu.style.position).toBe('fixed')
    expect(menu.style.top).toBe('130px')
    expect(menu.style.left).toBe('20px')
    expect(menu.style.width).toBe('190px')
    expect(Number(menu.style.zIndex)).toBeGreaterThanOrEqual(400)
    expect(menu.getAttribute('data-placement')).toBe('down')
    expect(trigger.getAttribute('aria-expanded')).toBe('true')
    // The search box takes the keys.
    expect(document.activeElement).toBe(menu.querySelector('input'))
  })

  it('a pick works and closes the menu', () => {
    const { trigger, onChange } = renderClipped()
    act(() => {
      fireEvent.click(trigger)
    })
    const play = Array.from(menuEl().querySelectorAll('button')).find((b) => b.textContent?.includes('Play'))
    if (!play) throw new Error('no Play option')
    // A press inside the menu is not an outside click.
    act(() => {
      fireEvent.mouseDown(play)
      fireEvent.click(play)
    })
    expect(onChange.mock.calls).toEqual([['g-play']])
    expect(document.querySelector('[data-focus-group-menu]')).toBeNull()
  })

  it('keyboard: ArrowDown + Enter picks; Escape closes', () => {
    const { trigger, onChange } = renderClipped()
    act(() => {
      fireEvent.click(trigger)
    })
    const input = menuEl().querySelector('input') as HTMLInputElement
    act(() => {
      fireEvent.keyDown(input, { key: 'ArrowDown' })
    })
    act(() => {
      fireEvent.keyDown(input, { key: 'Enter' })
    })
    expect(onChange.mock.calls).toEqual([['g-play']])
    expect(document.querySelector('[data-focus-group-menu]')).toBeNull()

    act(() => {
      fireEvent.click(trigger)
    })
    expect(document.querySelector('[data-focus-group-menu]')).not.toBeNull()
    act(() => {
      fireEvent.keyDown(menuEl().querySelector('input') as HTMLInputElement, { key: 'Escape' })
    })
    expect(document.querySelector('[data-focus-group-menu]')).toBeNull()
  })

  it('an outside click closes it; the trigger toggles it', () => {
    const { trigger, onChange } = renderClipped()
    act(() => {
      fireEvent.click(trigger)
    })
    act(() => {
      fireEvent.mouseDown(document.body)
    })
    expect(document.querySelector('[data-focus-group-menu]')).toBeNull()
    act(() => {
      fireEvent.click(trigger)
    })
    expect(document.querySelector('[data-focus-group-menu]')).not.toBeNull()
    act(() => {
      fireEvent.mouseDown(trigger)
      fireEvent.click(trigger)
    })
    expect(document.querySelector('[data-focus-group-menu]')).toBeNull()
    expect(onChange).not.toHaveBeenCalled()
  })

  it('flips upward near the bottom of the window', () => {
    const { trigger } = renderClipped()
    setRect(trigger.parentElement as HTMLElement, { top: window.innerHeight - 40, left: 20, width: 190, height: 28 })
    act(() => {
      fireEvent.click(trigger)
    })
    const menu = menuEl()
    expect(menu.getAttribute('data-placement')).toBe('up')
    expect(menu.style.top).toBe('')
    expect(menu.style.bottom).toBe('42px')
  })

  it('follows the trigger on scroll and resize', () => {
    const { trigger } = renderClipped()
    act(() => {
      fireEvent.click(trigger)
    })
    expect(menuEl().style.top).toBe('130px')
    setRect(trigger.parentElement as HTMLElement, { top: 60, left: 30, width: 190, height: 28 })
    act(() => {
      fireEvent.scroll(window)
    })
    expect(menuEl().style.top).toBe('90px')
    expect(menuEl().style.left).toBe('30px')
    setRect(trigger.parentElement as HTMLElement, { top: 80, left: 30, width: 220, height: 28 })
    act(() => {
      window.dispatchEvent(new Event('resize'))
    })
    expect(menuEl().style.top).toBe('110px')
    expect(menuEl().style.width).toBe('220px')
  })

  it('inside Zen: portalled into the Zen root (its theme tokens), above Zen’s layers', () => {
    const { card, trigger } = renderClipped(vi.fn(), (n) => (
      <div data-zen-root="" style={{ ['--zen-surface' as string]: '#123456', position: 'fixed', zIndex: 150 }}>
        <div style={{ position: 'relative', zIndex: 1 }}>{n}</div>
      </div>
    ))
    act(() => {
      fireEvent.click(trigger)
    })
    const menu = menuEl()
    const root = document.querySelector('[data-zen-root]')
    expect(card.contains(menu)).toBe(false)
    expect(menu.parentElement).toBe(root)
    expect(Number(menu.style.zIndex)).toBe(ZEN_ANCHORED_MENU_LAYER)
    // Above the window-control cluster (3) and the Add agent picker (30).
    expect(ZEN_ANCHORED_MENU_LAYER).toBeGreaterThan(30)
  })
})

// Under the app zoom (CSS `zoom` on <html>) rects and the window size are
// window px, the menu's fixed top/left are CSS px. Every menu on this hook
// (top-bar usage, Keep awake, voice; sidebars; Zen) places in CSS px.
describe('anchored menus under the app zoom', () => {
  const WIN = { width: 1000, height: 800 }
  const MENU = { width: 190, height: 200 }

  function openZoomed(z: number, trigger: { left: number; top: number }): { menu: HTMLElement; anchor: DOMRect } {
    setWindowSize(WIN.width, WIN.height)
    applyAppZoomForTest(z)
    const { trigger: button } = renderClipped()
    const wrap = button.parentElement as HTMLElement
    setScreenRect(wrap, { left: trigger.left, top: trigger.top, width: 190 * z, height: 28 * z })
    act(() => {
      fireEvent.click(button)
    })
    const menu = menuEl()
    setCssSize(menu, MENU, z)
    relayout()
    return { menu, anchor: wrap.getBoundingClientRect() }
  }

  afterEach(() => {
    resetAppZoomForTest()
    setWindowSize(1024, 768)
  })

  for (const z of [1.25, 1.5]) {
    it(`at ${z * 100}%: opens under the trigger, left edges lined up, at its width`, () => {
      const { menu, anchor } = openZoomed(z, { left: 30 * z, top: 100 * z })
      const box = onScreen(menu, MENU, z)
      expect(box.left).toBeCloseTo(anchor.left, 5)
      expect(box.top).toBeCloseTo(anchor.bottom + 2 * z, 5)
      expect(menu.style.width).toBe('190px')
    })

    it(`at ${z * 100}%: a trigger near the right edge keeps the menu inside the window`, () => {
      const { menu } = openZoomed(z, { left: WIN.width - 100, top: 100 * z })
      const box = onScreen(menu, MENU, z)
      expect(box.right).toBeCloseTo(WIN.width - ANCHORED_MENU_MARGIN * z, 5)
      expect(box.left).toBeGreaterThanOrEqual(0)
    })

    it(`at ${z * 100}%: near the bottom it flips up and ends just above the trigger`, () => {
      const { menu, anchor } = openZoomed(z, { left: 30 * z, top: WIN.height - 40 * z })
      expect(menu.getAttribute('data-placement')).toBe('up')
      const box = onScreen(menu, MENU, z)
      expect(box.bottom).toBeCloseTo(anchor.top - 2 * z, 5)
      expect(box.top).toBeGreaterThanOrEqual(0)
    })
  }
})

/** A top-bar style popover: a trigger, the menu on the popover layer, and
 *  the next control after the trigger. */
function Popover(): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const menu = useAnchoredMenu<HTMLDivElement>({ open, onClose: () => setOpen(false), width: 'min', tabOrder: true })
  return (
    <div data-capsule="">
      <div ref={menu.anchorRef}>
        <button type="button" data-trigger="" onClick={() => setOpen((o) => !o)}>
          Open
        </button>
      </div>
      <button type="button" data-next="">
        Next
      </button>
      {open &&
        menu.portal(
          <div ref={menu.menuRef} style={menu.style} data-menu="">
            <button type="button" data-first="">
              First
            </button>
            <button type="button" data-last="">
              Last
            </button>
          </div>,
        )}
    </div>
  )
}

describe('a popover on the popover layer', () => {
  const q = (sel: string): HTMLElement => {
    const el = document.querySelector(sel)
    if (!(el instanceof HTMLElement)) throw new Error(`no ${sel}`)
    return el
  }
  const tab = (shiftKey = false): void => {
    act(() => {
      fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Tab', shiftKey })
    })
  }

  it('`tabOrder`: Tab goes from the trigger into the menu, and on from its last stop to what follows the trigger', () => {
    render(<Popover />)
    act(() => {
      fireEvent.click(q('[data-trigger]'))
    })
    expect(q('[data-menu]').parentElement).toBe(document.body)
    q('[data-trigger]').focus()
    tab()
    expect(document.activeElement).toBe(q('[data-first]'))
    tab(true)
    expect(document.activeElement).toBe(q('[data-trigger]'))
    q('[data-last]').focus()
    tab()
    expect(document.activeElement).toBe(q('[data-next]'))
  })

  it('a pick in a dropdown the menu opened (portalled too) is not an outside click', () => {
    render(<Popover />)
    act(() => {
      fireEvent.click(q('[data-trigger]'))
    })
    const nested = document.createElement('div')
    nested.setAttribute('data-setting-dropdown-menu', '')
    document.body.appendChild(nested)
    act(() => {
      fireEvent.mouseDown(nested)
    })
    expect(document.querySelector('[data-menu]')).not.toBeNull()
    nested.remove()
    act(() => {
      fireEvent.mouseDown(document.body)
    })
    expect(document.querySelector('[data-menu]')).toBeNull()
  })
})

describe('guard: a menu goes with its trigger', () => {
  function Menu({ onClose, style }: { onClose: () => void; style?: React.CSSProperties }): React.JSX.Element {
    const menu = useAnchoredMenu<HTMLButtonElement>({ open: true, onClose })
    return (
      <>
        <button ref={menu.anchorRef} style={style}>Open</button>
        {menu.portal(<div ref={menu.menuRef} style={menu.style} data-went="">Rename</div>)}
      </>
    )
  }
  /** What the engine answers: without options only `display: none` counts. */
  function engineSays(el: HTMLElement, state: { display?: boolean; hiddenByLook?: boolean }): void {
    el.checkVisibility = (o) => state.display !== false && !(state.hiddenByLook && (o?.visibilityProperty || o?.opacityProperty || o?.checkOpacity || o?.checkVisibilityCSS))
  }

  it('guard: it closes when its trigger is no longer drawn (another tab, Settings over the page)', () => {
    const onClose = vi.fn()
    const { getByRole } = render(<Menu onClose={onClose} />)
    engineSays(getByRole('button'), {})
    relayout()
    expect(onClose).not.toHaveBeenCalled()
    engineSays(getByRole('button'), { display: false })
    relayout()
    expect(onClose).toHaveBeenCalled()
  })

  it('guard: a “…” button that shows only on its row’s hover keeps its menu when the pointer leaves the row for it', () => {
    const onClose = vi.fn()
    const { getByRole } = render(<Menu onClose={onClose} />)
    engineSays(getByRole('button'), { hiddenByLook: true })
    relayout()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('guard: a trigger wrapper with no box of its own (display: contents) doesn’t close it', () => {
    const onClose = vi.fn()
    const { getByRole } = render(<Menu onClose={onClose} style={{ display: 'contents' }} />)
    engineSays(getByRole('button'), { display: false })
    relayout()
    expect(onClose).not.toHaveBeenCalled()
  })

  // Every file that opens an anchored menu, its own or through OverflowMenu or
  // the bar's menu: no trigger may come and go with `display` on hover.
  it('guard: no file with a menu shows or hides anything by display on hover', () => {
    const root = join(__dirname, '..')
    const files: string[] = []
    const walk = (dir: string): void => {
      for (const name of readdirSync(dir)) {
        const p = join(dir, name)
        if (statSync(p).isDirectory()) walk(p)
        else if (/\.tsx$/.test(name) && !/\.test\.tsx$/.test(name)) files.push(p)
      }
    }
    walk(root)
    const withMenu = files.map((p) => [p, readFileSync(p, 'utf8')] as const).filter(([, src]) => /\buseAnchoredMenu[<(]|<OverflowMenu\b|bar-menu'/.test(src))
    expect(withMenu.length).toBeGreaterThan(40)
    const byDisplay = /\b(group|peer)?-?(hover|focus-within|focus-visible|focus)(\/[\w-]+)?:(hidden|block|flex|grid|contents|inline(-flex|-block|-grid)?)(?![\w-])/
    expect(withMenu.filter(([, src]) => byDisplay.test(src)).map(([p]) => relative(root, p))).toEqual([])
  })
})
