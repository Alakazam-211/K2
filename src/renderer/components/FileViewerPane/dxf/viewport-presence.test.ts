// The DXF tab's viewport in presence (0.47.1), fail loud: the region is the
// on-screen part of the drawing in model units, rounded; posts are at most
// one a second, trailing, never repeated, never while hidden, and the
// current region goes at once when the tab shows again.

import { describe, expect, it, vi } from 'vitest'
import { createViewportPresence, fmtCoord, regionOf, visibleModelBox } from './viewport-presence'

describe('the region', () => {
  it('rounds to 3 decimals with no trailing zeros', () => {
    expect(fmtCoord(1.23456)).toBe('1.235')
    expect(fmtCoord(2.5)).toBe('2.5')
    expect(fmtCoord(3)).toBe('3')
    expect(fmtCoord(-0.0001)).toBe('0')
    expect(fmtCoord(-12.3004)).toBe('-12.3')
    expect(() => fmtCoord(Number.NaN)).toThrow(/finite/)
  })

  it('flips the SVG viewBox back to model Y', () => {
    // SVG y = -model y: a viewBox from y=-20 down 10 is model y 10..20.
    expect(visibleModelBox({ x: 5, y: -20, w: 30, h: 10 })).toEqual({ minX: 5, maxX: 35, minY: 10, maxY: 20 })
    expect(regionOf(visibleModelBox({ x: 5, y: -20, w: 30, h: 10 }))).toBe('box:5,10,35,20')
  })

  it('widens to what a "meet"-fitted element shows', () => {
    // A 100 x 100 viewBox in a 200 x 100 element: 200 x 100 units show, centred.
    const b = visibleModelBox({ x: 0, y: -100, w: 100, h: 100 }, { width: 200, height: 100 })
    expect(regionOf(b)).toBe('box:-50,0,150,100')
    // A size of zero (a hidden element) keeps the viewBox.
    expect(regionOf(visibleModelBox({ x: 0, y: -100, w: 100, h: 100 }, { width: 0, height: 0 }))).toBe('box:0,0,100,100')
  })
})

function harness() {
  let t = 0
  const timers: Array<{ at: number; fn: () => void; id: number }> = []
  let next = 1
  const posts: string[] = []
  const p = createViewportPresence({
    post: async (r) => {
      posts.push(r)
    },
    now: () => t,
    setTimer: (fn, ms) => {
      const id = next++
      timers.push({ at: t + ms, fn, id })
      return id
    },
    clearTimer: (id) => {
      const i = timers.findIndex((x) => x.id === id)
      if (i >= 0) timers.splice(i, 1)
    },
  })
  const advance = (ms: number): void => {
    t += ms
    for (;;) {
      const due = timers.filter((x) => x.at <= t).sort((a, b) => a.at - b.at)[0]
      if (!due) return
      timers.splice(timers.indexOf(due), 1)
      due.fn()
    }
  }
  return { p, posts, advance, pending: () => timers.length }
}

describe('the publisher', () => {
  it('sends nothing while hidden, then the current region at once when shown', () => {
    const { p, posts, advance } = harness()
    p.update('box:0,0,1,1')
    p.update('box:0,0,2,2')
    advance(5000)
    expect(posts).toEqual([])
    p.setVisible(true)
    expect(posts).toEqual(['box:0,0,2,2'])
  })

  it('sends at most once a second, and the last view always goes (trailing)', () => {
    const { p, posts, advance, pending } = harness()
    p.setVisible(true)
    p.update('box:0,0,1,1')
    expect(posts).toEqual(['box:0,0,1,1'])
    advance(100)
    p.update('box:0,0,2,2')
    advance(100)
    p.update('box:0,0,3,3')
    expect(posts).toEqual(['box:0,0,1,1'])
    expect(pending()).toBe(1)
    advance(799)
    expect(posts).toEqual(['box:0,0,1,1'])
    advance(1)
    expect(posts).toEqual(['box:0,0,1,1', 'box:0,0,3,3'])
    advance(5000)
    expect(posts).toHaveLength(2)
  })

  it('never sends the same region twice in a row', () => {
    const { p, posts, advance } = harness()
    p.setVisible(true)
    p.update('box:0,0,1,1')
    advance(2000)
    p.update('box:0,0,1,1')
    advance(2000)
    expect(posts).toEqual(['box:0,0,1,1'])
  })

  it('drops a pending send when hidden, resends on show, and stops after dispose', () => {
    const { p, posts, advance, pending } = harness()
    p.setVisible(true)
    p.update('box:0,0,1,1')
    advance(10)
    p.update('box:0,0,2,2')
    p.setVisible(false)
    expect(pending()).toBe(0)
    advance(5000)
    expect(posts).toEqual(['box:0,0,1,1'])
    p.setVisible(true)
    expect(posts).toEqual(['box:0,0,1,1', 'box:0,0,2,2'])
    // Shown again with nothing new: the same region again (presence may have lapsed).
    p.setVisible(false)
    p.setVisible(true)
    expect(posts).toEqual(['box:0,0,1,1', 'box:0,0,2,2', 'box:0,0,2,2'])
    p.dispose()
    advance(2000)
    p.update('box:9,9,9,9')
    p.setVisible(false)
    p.setVisible(true)
    expect(posts).toHaveLength(3)
  })

  it('logs a failed post and goes on', async () => {
    const debug = vi.spyOn(console, 'debug').mockImplementation(() => {})
    const posted: string[] = []
    let t = 0
    const p = createViewportPresence({
      post: async (r) => {
        posted.push(r)
        throw new Error('offline')
      },
      now: () => t,
      setTimer: () => 0,
      clearTimer: () => {},
    })
    p.setVisible(true)
    p.update('box:0,0,1,1')
    await Promise.resolve()
    await Promise.resolve()
    expect(posted).toEqual(['box:0,0,1,1'])
    expect(debug).toHaveBeenCalledTimes(1)
    t = 5000
    p.update('box:0,0,2,2')
    expect(posted).toEqual(['box:0,0,1,1', 'box:0,0,2,2'])
    debug.mockRestore()
  })
})
