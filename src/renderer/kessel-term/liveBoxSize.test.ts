import { describe, expect, it, vi } from 'vitest'
import { createLiveBoxSize, type Box, type ScaleInputsWithoutBox } from './liveBoxSize'
import { computeScaleLayout, type ScaleLayoutResult } from './scaleLayout'

function frameClock() {
  let next = 1
  const queue = new Map<number, () => void>()
  return {
    raf: (cb: () => void) => {
      const id = next++
      queue.set(id, cb)
      return id
    },
    caf: (id: number) => {
      queue.delete(id)
    },
    tick() {
      const due = [...queue.values()]
      queue.clear()
      for (const cb of due) cb()
    },
  }
}

// A 100×30 grid of 8×16 cells: 800×480 px of content.
const PASSIVE: ScaleInputsWithoutBox = {
  snapCols: 100,
  snapRows: 30,
  cellWidth: 8,
  cellHeight: 16,
  isActiveViewer: false,
  pinned: false,
  pendingResize: null,
}
const ACTIVE: ScaleInputsWithoutBox = { ...PASSIVE, isActiveViewer: true }

// A stand-in for the pane: React state plus the layout it renders.
function pane(inputs: ScaleInputsWithoutBox, start: Box) {
  const clock = frameClock()
  let box = start
  const layout = (): ScaleLayoutResult =>
    computeScaleLayout({ ...inputs, containerWidth: box.width, containerHeight: box.height })
  const setSize = vi.fn((size: Box) => {
    box = size
  })
  const live = createLiveBoxSize({ setSize, inputs: () => inputs, currentLayout: layout, ...clock })
  return { live, setSize, clock, box: () => box }
}

describe('createLiveBoxSize', () => {
  it('10 observer fires in one frame cause one state update', () => {
    // Passive pane smaller than its grid: every width scales differently.
    const p = pane(PASSIVE, { width: 600, height: 400 })
    for (let i = 1; i <= 10; i++) p.live.measure({ width: 600 - i * 10, height: 400 })
    expect(p.setSize).toHaveBeenCalledTimes(1)
    p.clock.tick()
    // The latest box lands on the next frame.
    expect(p.setSize).toHaveBeenCalledTimes(2)
    expect(p.box()).toEqual({ width: 500, height: 400 })
  })

  it('an unchanged size causes no state update', () => {
    const p = pane(PASSIVE, { width: 600, height: 400 })
    for (let i = 0; i < 5; i++) {
      p.live.measure({ width: 600, height: 400 })
      p.clock.tick()
    }
    expect(p.setSize).not.toHaveBeenCalled()
  })

  it('a shrinking 1:1 pane draws the same, so no update until it settles', () => {
    // Active pane already narrower than its grid: offset 0, scale 1.
    const p = pane(ACTIVE, { width: 700, height: 500 })
    for (let w = 690; w >= 600; w -= 10) {
      p.live.measure({ width: w, height: 500 })
      p.clock.tick()
    }
    expect(p.setSize).not.toHaveBeenCalled()
    p.live.settle({ width: 600, height: 500 })
    expect(p.setSize).toHaveBeenCalledTimes(1)
    expect(p.box()).toEqual({ width: 600, height: 500 })
  })

  it('compares against the box it last set, not a screen React has not drawn yet', () => {
    const clock = frameClock()
    const inputs = PASSIVE
    const screen = computeScaleLayout({ ...inputs, containerWidth: 600, containerHeight: 400 })
    const setSize = vi.fn()
    // currentLayout never catches up (React has not rendered).
    const live = createLiveBoxSize({ setSize, inputs: () => inputs, currentLayout: () => screen, ...clock })
    live.measure({ width: 500, height: 400 })
    clock.tick()
    // Back to the old width: differs from what was last set, so it commits.
    live.measure({ width: 600, height: 400 })
    expect(setSize.mock.calls.map((a) => a[0].width)).toEqual([500, 600])
  })

  it('settle cancels a pending frame and commits the exact box once', () => {
    const p = pane(PASSIVE, { width: 600, height: 400 })
    p.live.measure({ width: 590, height: 400 })
    p.live.measure({ width: 580, height: 400 })
    p.live.settle({ width: 580, height: 400 })
    p.clock.tick()
    expect(p.setSize.mock.calls.map((a) => a[0].width)).toEqual([590, 580])
    p.live.settle({ width: 580, height: 400 })
    expect(p.setSize).toHaveBeenCalledTimes(2)
  })
})
