import { describe, expect, it, vi } from 'vitest'
import { createRafCoalescer, sameBox } from './raf-coalesce'

// A hand-stepped frame clock: `tick()` runs the callbacks queued so far.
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
    get queued() {
      return queue.size
    },
  }
}

describe('createRafCoalescer', () => {
  it('commits at most once per frame however many values arrive', () => {
    const clock = frameClock()
    const commit = vi.fn()
    const c = createRafCoalescer<{ width: number; height: number }>({ commit, same: sameBox, ...clock })
    for (let i = 0; i < 10; i++) c.push({ width: 100 + i, height: 50 })
    // One commit in this frame (the first value, with no added lag).
    expect(commit).toHaveBeenCalledTimes(1)
    expect(commit).toHaveBeenLastCalledWith({ width: 100, height: 50 })
    // The latest value lands on the next frame; nothing in between.
    clock.tick()
    expect(commit).toHaveBeenCalledTimes(2)
    expect(commit).toHaveBeenLastCalledWith({ width: 109, height: 50 })
    clock.tick()
    expect(commit).toHaveBeenCalledTimes(2)
  })

  it('a trailing commit uses up its frame too', () => {
    const clock = frameClock()
    const commit = vi.fn()
    const c = createRafCoalescer<number>({ commit, ...clock })
    c.push(1)
    c.push(2)
    clock.tick() // commits 2 in this frame
    c.push(3)
    c.push(4)
    expect(commit.mock.calls.map((a) => a[0])).toEqual([1, 2])
    clock.tick()
    expect(commit.mock.calls.map((a) => a[0])).toEqual([1, 2, 4])
  })

  it('an unchanged value never commits', () => {
    const clock = frameClock()
    const commit = vi.fn()
    const c = createRafCoalescer<{ width: number; height: number }>({ commit, same: sameBox, ...clock })
    c.push({ width: 80, height: 40 })
    clock.tick()
    expect(commit).toHaveBeenCalledTimes(1)
    for (let i = 0; i < 5; i++) {
      c.push({ width: 80, height: 40 })
      clock.tick()
    }
    expect(commit).toHaveBeenCalledTimes(1)
    // And it leaves no frame scheduled.
    expect(clock.queued).toBe(0)
  })

  it('cancel drops the pending value and reopens the frame', () => {
    const clock = frameClock()
    const commit = vi.fn()
    const c = createRafCoalescer<number>({ commit, ...clock })
    c.push(1)
    c.push(2)
    c.cancel()
    clock.tick()
    expect(commit.mock.calls.map((a) => a[0])).toEqual([1])
    c.push(3)
    expect(commit.mock.calls.map((a) => a[0])).toEqual([1, 3])
  })
})
