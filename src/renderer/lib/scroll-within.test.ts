// @vitest-environment jsdom
// scrollWithin: centre an element in one scrolling box by writing that
// box's scrollTop alone (never scrollIntoView, which moves every ancestor).
import { describe, expect, it, vi } from 'vitest'
import { scrollWithin } from './scroll-within'

function rect(top: number, height: number): DOMRect {
  return { top, height, bottom: top + height, left: 0, right: 100, width: 100, x: 0, y: top, toJSON: () => ({}) } as DOMRect
}

function box(o: { top: number; clientHeight: number; clientTop?: number; scrollTop?: number }): HTMLElement {
  const el = document.createElement('div')
  el.getBoundingClientRect = () => rect(o.top, o.clientHeight + 2 * (o.clientTop ?? 0))
  Object.defineProperty(el, 'clientHeight', { value: o.clientHeight })
  Object.defineProperty(el, 'clientTop', { value: o.clientTop ?? 0 })
  let top = o.scrollTop ?? 0
  Object.defineProperty(el, 'scrollTop', { get: () => top, set: (v: number) => { top = v } })
  return el
}

function child(top: number, height: number): HTMLElement {
  const el = document.createElement('div')
  el.getBoundingClientRect = () => rect(top, height)
  return el
}

describe('scrollWithin', () => {
  it('puts a row below the fold in the middle of the list', () => {
    const list = box({ top: 100, clientHeight: 400 })
    // 800px below the list's top, 40px tall: its middle lands at 200 (half of 400).
    scrollWithin(list, child(900, 40))
    expect(list.scrollTop).toBe(800 - (400 - 40) / 2)
  })

  it('adds to the current offset, and scrolls up for a row above the view', () => {
    const list = box({ top: 0, clientHeight: 300, scrollTop: 1000 })
    scrollWithin(list, child(-500, 20))
    expect(list.scrollTop).toBe(1000 - 500 - (300 - 20) / 2)
  })

  it('a row already in the middle stays put', () => {
    const list = box({ top: 50, clientHeight: 200, scrollTop: 70 })
    scrollWithin(list, child(50 + 90, 20))
    expect(list.scrollTop).toBe(70)
  })

  it('measures from under the top border', () => {
    const list = box({ top: 100, clientHeight: 400, clientTop: 2 })
    scrollWithin(list, child(902, 40))
    expect(list.scrollTop).toBe(800 - 180)
  })

  it('never calls scrollIntoView and leaves ancestors alone', () => {
    const outer = box({ top: 0, clientHeight: 600 })
    const list = box({ top: 100, clientHeight: 400 })
    const row = child(900, 40)
    outer.appendChild(list)
    list.appendChild(row)
    const into = vi.fn()
    row.scrollIntoView = into
    scrollWithin(list, row)
    expect(into).not.toHaveBeenCalled()
    expect(outer.scrollTop).toBe(0)
    expect(list.scrollTop).toBe(620)
  })
})
