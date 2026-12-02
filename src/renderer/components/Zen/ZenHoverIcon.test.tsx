// @vitest-environment jsdom
//
// The Gardens icon draws itself in again on hover (owner, 2026-12-02: bring
// back the draw the old Zen toggle had). `ZenHoverIcon` listens on its
// button.
//
// Asserted (fail loudly):
//   - at rest it is exactly the plain off ensō: still, no mask;
//   - pointing at the button draws it in (the mask), and each new visit
//     draws it again (a fresh draw path), without re-rendering the button's
//     owner;
//   - keyboard focus (focus-visible) draws it; a mouse focus doesn't add a
//     second draw;
//   - reduced motion and a disabled button keep it still.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import { ZenHoverIcon } from './ZenHoverIcon'
import { ZenIcon } from './ZenIcon'
import { REDUCED_MOTION_QUERY } from '@/lib/zen/zen-theme'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let reduced = false
let restoreMatchMedia: PropertyDescriptor | undefined

beforeEach(() => {
  reduced = false
  restoreMatchMedia = Object.getOwnPropertyDescriptor(window, 'matchMedia')
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    value: (query: string) => ({
      matches: query === REDUCED_MOTION_QUERY ? reduced : false,
      media: query,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    }),
  })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  if (restoreMatchMedia) Object.defineProperty(window, 'matchMedia', restoreMatchMedia)
  else delete (window as { matchMedia?: unknown }).matchMedia
})

let ownerRenders = 0
function Owner({ disabled = false }: { disabled?: boolean }): React.JSX.Element {
  ownerRenders++
  return (
    <button type="button" data-host="" disabled={disabled}>
      <ZenHoverIcon variant="enso" on={false} size={16} />
    </button>
  )
}

const host = (c: HTMLElement): HTMLButtonElement => c.querySelector('[data-host]') as HTMLButtonElement
const motionOf = (c: HTMLElement): string | null => c.querySelector('svg[data-zen-icon]')?.getAttribute('data-zen-icon-motion') ?? null
const drawPath = (c: HTMLElement): Element | null => c.querySelector('mask [data-zen-icon-part="enso-draw"]')

/** Make `:focus-visible` answer as a browser would for this focus. */
function focusVisibleIs(el: Element, visible: boolean): void {
  const real = Element.prototype.matches
  vi.spyOn(el, 'matches').mockImplementation(function (this: Element, sel: string) {
    return sel === ':focus-visible' ? visible : real.call(this, sel)
  })
}

describe('ZenHoverIcon', () => {
  it('at rest it is the plain off ensō: still, no mask', () => {
    const hover = render(<Owner />)
    expect(motionOf(hover.container)).toBe('still')
    expect(hover.container.querySelector('mask')).toBeNull()
    const restHtml = hover.container.querySelector('svg')?.outerHTML
    cleanup()
    const plain = render(<ZenIcon variant="enso" on={false} size={16} />)
    expect(restHtml).toBe(plain.container.querySelector('svg')?.outerHTML)
  })

  it('hover draws it in, each visit again, and only the icon re-renders', () => {
    ownerRenders = 0
    const { container } = render(<Owner />)
    expect(ownerRenders).toBe(1)
    act(() => void fireEvent.mouseEnter(host(container)))
    expect(motionOf(container)).toBe('play')
    const mask = container.querySelector('mask')
    if (!mask) throw new Error('no ensō draw mask on hover')
    expect(container.querySelector('[data-zen-icon-part="enso"]')?.getAttribute('mask')).toBe(`url(#${mask.id})`)
    // Drawn from nothing: a zero-length dash.
    expect(drawPath(container)?.getAttribute('stroke-dasharray')).toMatch(/^0(px)? 1(px)?$/)
    const first = drawPath(container)
    act(() => void fireEvent.mouseLeave(host(container)))
    act(() => void fireEvent.mouseEnter(host(container)))
    expect(drawPath(container)).not.toBeNull()
    expect(drawPath(container)).not.toBe(first)
    expect(ownerRenders).toBe(1)
  })

  it('keyboard focus draws it; a mouse focus adds no second draw', () => {
    const kb = render(<Owner />)
    focusVisibleIs(host(kb.container), true)
    act(() => host(kb.container).focus())
    expect(motionOf(kb.container)).toBe('play')
    expect(drawPath(kb.container)).not.toBeNull()
    cleanup()
    vi.restoreAllMocks()

    const mouse = render(<Owner />)
    act(() => void fireEvent.mouseEnter(host(mouse.container)))
    const drawn = drawPath(mouse.container)
    expect(drawn).not.toBeNull()
    focusVisibleIs(host(mouse.container), false)
    act(() => host(mouse.container).focus())
    expect(drawPath(mouse.container)).toBe(drawn)
  })

  it('reduced motion: hover and focus leave it still', () => {
    reduced = true
    const { container } = render(<Owner />)
    focusVisibleIs(host(container), true)
    act(() => void fireEvent.mouseEnter(host(container)))
    act(() => host(container).focus())
    expect(motionOf(container)).toBe('still')
    expect(container.querySelector('mask')).toBeNull()
  })

  it('a disabled button (the pending bar) stays still', () => {
    const { container } = render(<Owner disabled />)
    act(() => void fireEvent.mouseEnter(host(container)))
    expect(motionOf(container)).toBe('still')
    expect(container.querySelector('mask')).toBeNull()
  })
})
