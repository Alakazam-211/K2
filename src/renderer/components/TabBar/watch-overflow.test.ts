// @vitest-environment jsdom
//
// The tab strip's overflow check reads `scrollWidth` (a forced layout) at
// most once per frame, however many DOM mutations arrive, and tells its
// caller only when the answer changes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { watchOverflow } from '@/components/TabBar/watch-overflow'

let frames = new Map<number, () => void>()
let nextFrame = 1
let reads = 0
let scrollWidth = 100

function scroller(): HTMLElement {
  const el = document.createElement('div')
  document.body.appendChild(el)
  Object.defineProperty(el, 'scrollWidth', {
    configurable: true,
    get: () => {
      reads += 1
      return scrollWidth
    },
  })
  Object.defineProperty(el, 'clientWidth', { configurable: true, get: () => 100 })
  return el
}

function runFrame(): void {
  const due = [...frames.values()]
  frames = new Map()
  for (const cb of due) cb()
}

/** MutationObserver callbacks run as microtasks. */
async function flushMutations(): Promise<void> {
  await Promise.resolve()
  await Promise.resolve()
}

beforeEach(() => {
  frames = new Map()
  reads = 0
  scrollWidth = 100
  vi.stubGlobal('requestAnimationFrame', (cb: () => void) => {
    const id = nextFrame++
    frames.set(id, cb)
    return id
  })
  vi.stubGlobal('cancelAnimationFrame', (id: number) => {
    frames.delete(id)
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('watchOverflow', () => {
  it('many mutations in one frame: one scrollWidth read, in the frame, not at each mutation', async () => {
    const el = scroller()
    const onChange = vi.fn()
    const stop = watchOverflow(el, onChange)
    expect(reads).toBe(1)
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(onChange).toHaveBeenLastCalledWith(false)

    for (let i = 0; i < 50; i++) {
      el.appendChild(document.createElement('span'))
      el.firstElementChild!.textContent = `t${i}`
      await flushMutations()
    }
    // Nothing read yet: the read waits for the frame.
    expect(reads).toBe(1)
    expect(frames.size).toBe(1)
    runFrame()
    expect(reads).toBe(2)
    // Same answer: the caller is not told again.
    expect(onChange).toHaveBeenCalledTimes(1)

    scrollWidth = 300
    el.appendChild(document.createElement('span'))
    await flushMutations()
    runFrame()
    expect(reads).toBe(3)
    expect(onChange).toHaveBeenCalledTimes(2)
    expect(onChange).toHaveBeenLastCalledWith(true)
    stop()
  })

  it('stop cancels a pending read', async () => {
    const el = scroller()
    const onChange = vi.fn()
    const stop = watchOverflow(el, onChange)
    el.appendChild(document.createElement('span'))
    await flushMutations()
    stop()
    scrollWidth = 300
    el.appendChild(document.createElement('span'))
    await flushMutations()
    expect(frames.size).toBe(0)
    runFrame()
    expect(onChange).toHaveBeenCalledTimes(1)
  })
})
