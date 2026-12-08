// 0.47.1: one set of app-event listeners per start. Before, every App
// remount (daemon reconnect, server switch) left the previous set
// listening, so one daemon event ran its handler once per remount (one
// `k2 terminal spawn` → a tab, and a PTY, per leaked set).

import { describe, expect, it, vi } from 'vitest'
import { trackListeners } from './tracked-listeners'

type Handler = (e: { payload: unknown }) => void

/** A tiny event bus with Tauri's listen shape. */
function bus() {
  const handlers = new Map<string, Set<Handler>>()
  const listen = vi.fn(async (event: string, handler: Handler) => {
    const set = handlers.get(event) ?? new Set<Handler>()
    set.add(handler)
    handlers.set(event, set)
    return () => void set.delete(handler)
  })
  const emit = (event: string, payload: unknown) => {
    for (const h of handlers.get(event) ?? []) h({ payload })
  }
  const count = (event: string) => handlers.get(event)?.size ?? 0
  return { listen, emit, count }
}

const flush = () => new Promise((r) => setTimeout(r, 0))

describe('trackListeners', () => {
  it('a stop releases every listener of that start', async () => {
    const b = bus()
    const t = trackListeners(b.listen)
    void t.listen('cli:agent-launch', () => undefined)
    void t.listen('cli:ai-commit', () => undefined)
    await flush()
    expect(b.count('cli:agent-launch')).toBe(1)
    t.release()
    expect(b.count('cli:agent-launch')).toBe(0)
    expect(b.count('cli:ai-commit')).toBe(0)
    expect(t.released).toBe(true)
  })

  it('start, stop, start (an App remount) runs a handler once per event, not twice', async () => {
    const b = bus()
    const seen: unknown[] = []
    const start = () => {
      const t = trackListeners(b.listen)
      void t.listen('cli:agent-launch', (e) => seen.push(e.payload))
      return t
    }
    const first = start()
    await flush()
    first.release()
    start()
    await flush()
    b.emit('cli:agent-launch', 'once')
    expect(seen).toEqual(['once'])
  })

  it('a listen that resolves after the stop is released at once', async () => {
    const unlisten = vi.fn()
    let resolveLate: ((u: () => void) => void) | null = null
    const slow = vi.fn(
      (_event: string, _handler: Handler) =>
        new Promise<() => void>((resolve) => {
          resolveLate = resolve
        }),
    )
    const t = trackListeners(slow)
    void t.listen('cli:agent-launch', () => undefined)
    t.release()
    resolveLate!(unlisten)
    await flush()
    expect(unlisten).toHaveBeenCalledTimes(1)
  })

  it('keeps other releases (a store subscription) too', () => {
    const b = bus()
    const t = trackListeners(b.listen)
    const unsub = vi.fn()
    t.add(unsub)
    t.release()
    expect(unsub).toHaveBeenCalledTimes(1)
    const late = vi.fn()
    t.add(late)
    expect(late).toHaveBeenCalledTimes(1)
  })
})
