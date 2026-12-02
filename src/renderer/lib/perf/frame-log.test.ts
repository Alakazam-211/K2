// @vitest-environment jsdom
// The dev-only frame-gap logger: off by default (no loop, no counting),
// production-gated even with the flag set, and on it counts dropped and long
// frames, the worst gap, p95 and counter rates from fake frame time stamps.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { FRAME_LOG_FLAG, describeTarget, initFrameLog, type FrameLogHandle } from './frame-log'
import { perfCount } from './perf-count'

type FrameCb = (ts: number) => void

function fakeHost() {
  let pending: FrameCb | null = null
  const listeners = new Map<string, (e: Event) => void>()
  const win = {
    requestAnimationFrame: vi.fn((cb: FrameCb) => {
      pending = cb
      return 1
    }),
    cancelAnimationFrame: vi.fn(() => {
      pending = null
    }),
    addEventListener: vi.fn((type: string, fn: (e: Event) => void) => {
      listeners.set(type, fn)
    }),
    removeEventListener: vi.fn((type: string) => {
      listeners.delete(type)
    }),
  }
  return {
    win,
    /** Run the pending frame at time stamp `ts`. */
    frame(ts: number) {
      const cb = pending
      pending = null
      cb?.(ts)
    },
    fire(type: string, target: EventTarget) {
      listeners.get(type)?.({ type, target } as unknown as Event)
    },
    listeners,
  }
}

const flagOn = { getItem: (k: string) => (k === FRAME_LOG_FLAG ? '1' : null) }
const flagOff = { getItem: () => null }
const quietOut = () => ({ table: vi.fn(), log: vi.fn() })

let handle: FrameLogHandle | null = null
afterEach(() => {
  handle?.dispose()
  handle = null
  vi.unstubAllEnvs()
})

type Global = { __k2Frames?: { enabled: boolean } }

describe('frame log: off', () => {
  it('starts no loop, adds no listeners and counts nothing without the flag', () => {
    const host = fakeHost()
    let clock = 0
    handle = initFrameLog({ dev: true, storage: flagOff, win: host.win, now: () => clock, out: quietOut() })
    expect(host.win.requestAnimationFrame).not.toHaveBeenCalled()
    expect(host.win.addEventListener).not.toHaveBeenCalled()
    perfCount('x', 5)
    clock = 1000
    expect(handle?.api.enabled).toBe(false)
    expect(handle?.api.counts()).toEqual({})
    expect((window as unknown as Global).__k2Frames?.enabled).toBe(false)
  })

  it('a storage that throws reads as off', () => {
    const host = fakeHost()
    const storage = {
      getItem: () => {
        throw new Error('blocked')
      },
    }
    handle = initFrameLog({ dev: true, storage, win: host.win, out: quietOut() })
    expect(handle?.api.enabled).toBe(false)
    expect(host.win.requestAnimationFrame).not.toHaveBeenCalled()
  })

  it('production (DEV false) is a no-op even with the flag set', () => {
    const host = fakeHost()
    delete (window as unknown as Global).__k2Frames
    handle = initFrameLog({ dev: false, storage: flagOn, win: host.win, out: quietOut() })
    expect(handle).toBeNull()
    expect(host.win.requestAnimationFrame).not.toHaveBeenCalled()
    expect(host.win.addEventListener).not.toHaveBeenCalled()
    expect((window as unknown as Global).__k2Frames).toBeUndefined()
  })

  it('production by default: import.meta.env.DEV false gates it without a dev option', () => {
    vi.stubEnv('DEV', false)
    const host = fakeHost()
    delete (window as unknown as Global).__k2Frames
    handle = initFrameLog({ storage: flagOn, win: host.win, out: quietOut() })
    expect(handle).toBeNull()
    expect(host.win.requestAnimationFrame).not.toHaveBeenCalled()
    expect((window as unknown as Global).__k2Frames).toBeUndefined()
  })

  it('perfCount does nothing once production gates the sink off', () => {
    const host = fakeHost()
    let clock = 0
    handle = initFrameLog({ dev: true, storage: flagOn, win: host.win, now: () => clock, out: quietOut() })
    const api = handle!.api
    vi.stubEnv('DEV', false)
    perfCount('tabbar.render', 3)
    vi.unstubAllEnvs()
    clock = 1000
    expect(api.counts()).toEqual({})
  })
})

describe('frame log: on', () => {
  function start() {
    const host = fakeHost()
    const out = quietOut()
    let clock = 0
    handle = initFrameLog({
      dev: true,
      storage: flagOn,
      win: host.win,
      now: () => clock,
      out,
    })
    return {
      host,
      out,
      api: handle!.api,
      setClock: (t: number) => {
        clock = t
      },
    }
  }

  it('counts dropped and long frames, the worst gap and p95', () => {
    const { host, api, setClock } = start()
    expect(host.win.requestAnimationFrame).toHaveBeenCalledTimes(1)
    host.frame(0)
    api.start('typing')
    // 16 gaps: 12 smooth (16 ms), 2 dropped only (25, 30), 2 long (60, 90).
    const gaps = [16, 16, 25, 16, 16, 60, 16, 16, 16, 30, 16, 16, 90, 16, 16, 16]
    let ts = 0
    for (const g of gaps) {
      ts += g
      host.frame(ts)
    }
    setClock(ts)
    const s = api.stop()!
    expect(s.label).toBe('typing')
    expect(s.frames).toBe(16)
    expect(s.dropped).toBe(4)
    expect(s.long).toBe(2)
    expect(s.worstMs).toBe(90)
    // 95th percentile of 16 values = the 16th smallest (ceil(15.2) = 16).
    expect(s.p95Ms).toBe(90)
    expect(s.durationMs).toBe(ts)
    expect(api.last()).toBe(s)
  })

  it('p95 ignores the single worst frame among 40', () => {
    const { host, api, setClock } = start()
    host.frame(0)
    api.start('scroll')
    let ts = 0
    for (let i = 0; i < 40; i += 1) {
      ts += i === 7 ? 200 : i < 3 ? 40 : 16
      host.frame(ts)
    }
    setClock(ts)
    const s = api.stop()!
    expect(s.worstMs).toBe(200)
    expect(s.p95Ms).toBe(40)
    expect(s.dropped).toBe(4)
    expect(s.long).toBe(1)
  })

  it('tags dropped frames with the latest input, by target not text', () => {
    const { host, api, setClock } = start()
    const btn = document.createElement('button')
    btn.className = 'send-btn primary'
    btn.textContent = 'secret message text'
    host.frame(0)
    setClock(5)
    host.fire('pointerdown', btn)
    api.start('click')
    host.frame(70)
    const s = api.stop()!
    expect(s.worstInput).toBe('pointerdown button.send-btn')
    const [gap] = api.gaps()
    expect(gap.gapMs).toBe(70)
    expect(gap.input).toBe('pointerdown button.send-btn')
    expect(gap.inputAgoMs).toBe(65)
    expect(JSON.stringify(api.gaps())).not.toContain('secret')
  })

  it('counters accumulate inside a window with per-second rates', () => {
    const { host, api, setClock } = start()
    perfCount('activity.update', 7) // before the window: not in it
    host.frame(0)
    api.start('agents working')
    for (let i = 0; i < 20; i += 1) perfCount('activity.update')
    perfCount('tabbar.render', 5)
    setClock(2000)
    const s = api.stop()!
    expect(s.counts).toEqual({
      'activity.update': { total: 20, perSec: 10 },
      'tabbar.render': { total: 5, perSec: 2.5 },
    })
    expect(api.counts()['activity.update']).toEqual({ total: 27, perSec: 13.5 })
    api.reset()
    expect(api.counts()).toEqual({})
    expect(api.last()).toBeNull()
  })

  it('auto: an input opens a 1 s window and logs one line only if it dropped frames', () => {
    const { host, out, api, setClock } = start()
    api.auto(true)
    host.frame(0)
    const ta = document.createElement('textarea')
    ta.setAttribute('data-testid', 'composer')
    host.fire('keydown', ta)
    for (let ts = 16; ts <= 1008; ts += 16) host.frame(ts)
    expect(out.log).not.toHaveBeenCalled()
    expect(api.last()?.dropped).toBe(0)

    setClock(1100)
    host.fire('keydown', ta)
    host.frame(1100 + 80)
    host.frame(1100 + 1000)
    expect(out.log).toHaveBeenCalledTimes(1)
    const line = String(out.log.mock.calls[0][0])
    expect(line).toContain('auto keydown textarea[data-testid=composer]')
    expect(line).toContain('2 dropped')
  })

  it('a hidden window does not count as a dropped frame', () => {
    const { host, api } = start()
    host.frame(0)
    api.start('bg')
    host.frame(16)
    document.dispatchEvent(new Event('visibilitychange'))
    host.frame(5000)
    host.frame(5016)
    expect(api.stop()!.dropped).toBe(0)
  })

  it('dispose stops the loop and counting', () => {
    const { host, api } = start()
    handle!.dispose()
    handle = null
    expect(host.win.cancelAnimationFrame).toHaveBeenCalled()
    expect(host.listeners.size).toBe(0)
    perfCount('x')
    expect(api.counts()).toEqual({})
  })
})

describe('describeTarget', () => {
  it('prefers data-testid, then tag and first class; never text or aria-label', () => {
    const wrap = document.createElement('div')
    wrap.setAttribute('data-testid', 'tab-strip')
    const span = document.createElement('span')
    span.textContent = 'private project name'
    wrap.appendChild(span)
    expect(describeTarget(span)).toBe('div[data-testid=tab-strip]')

    const b = document.createElement('button')
    b.className = 'tab-close'
    b.setAttribute('aria-label', 'Close agent Juniper')
    b.textContent = 'x hidden text'
    expect(describeTarget(b)).toBe('button.tab-close')
    const inner = document.createElement('span')
    b.appendChild(inner)
    expect(describeTarget(inner)).toBe('span')
    expect(describeTarget(inner)).not.toContain('Juniper')

    const p = document.createElement('p')
    p.textContent = 'hello world'
    expect(describeTarget(p)).toBe('p')
    expect(describeTarget(document)).toBe('document')
    expect(describeTarget(null)).toBe('none')
  })
})
