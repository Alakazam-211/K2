// @vitest-environment jsdom
// A cut-off label shows its full text on hover, and only while it is cut
// off, with "Show hover tips" on or off. jsdom has no layout, so each test
// sets the element's scrollWidth and clientWidth by hand.
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { showTitleIfCutOff, syncCutOffTitle } from './cut-off-title'
import { useHoverTipsStore } from '@/stores/hover-tips'

afterEach(() => {
  cleanup()
  useHoverTipsStore.setState({ shown: true })
})

function widths(el: HTMLElement, scroll: number, client: number): void {
  Object.defineProperty(el, 'scrollWidth', { configurable: true, value: scroll })
  Object.defineProperty(el, 'clientWidth', { configurable: true, value: client })
}

function label(text: string): HTMLElement {
  render(
    <span data-testid="label" className="truncate" onMouseEnter={showTitleIfCutOff}>
      {text}
    </span>,
  )
  return screen.getByTestId('label')
}

describe('showTitleIfCutOff', () => {
  it('cut off: hover sets the title to the full text', () => {
    const el = label('A very long tab name that does not fit')
    widths(el, 300, 120)
    fireEvent.mouseEnter(el)
    expect(el.getAttribute('title')).toBe('A very long tab name that does not fit')
  })

  it('not cut off: hover leaves no title', () => {
    const el = label('Short')
    widths(el, 40, 120)
    fireEvent.mouseEnter(el)
    expect(el.hasAttribute('title')).toBe(false)
    widths(el, 120, 120)
    fireEvent.mouseEnter(el)
    expect(el.hasAttribute('title')).toBe(false)
  })

  it('once the text fits again, the next hover removes the title', () => {
    const el = label('A name that is cut off at first')
    widths(el, 300, 120)
    fireEvent.mouseEnter(el)
    expect(el.getAttribute('title')).toBe('A name that is cut off at first')
    widths(el, 300, 320)
    fireEvent.mouseEnter(el)
    expect(el.hasAttribute('title')).toBe(false)
  })

  it('shows with "Show hover tips" off: it is the name, not a hint', () => {
    useHoverTipsStore.setState({ shown: false })
    const el = label('A very long tab name that does not fit')
    widths(el, 300, 120)
    fireEvent.mouseEnter(el)
    expect(el.getAttribute('title')).toBe('A very long tab name that does not fit')
  })
})

describe('syncCutOffTitle', () => {
  it('takes a given full text over the element text', () => {
    const el = document.createElement('span')
    el.textContent = 'Short…'
    widths(el, 300, 120)
    syncCutOffTitle(el, 'The whole name')
    expect(el.getAttribute('title')).toBe('The whole name')
  })

  it('an empty label gets no title', () => {
    const el = document.createElement('span')
    widths(el, 300, 120)
    syncCutOffTitle(el)
    expect(el.hasAttribute('title')).toBe(false)
  })
})
