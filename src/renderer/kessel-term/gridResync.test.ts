import { describe, expect, it } from 'vitest'

import {
  createInPlaceResync,
  GRID_RESYNC_FEATURE,
  gridResyncPath,
  IN_BAND_RESYNC_DEFER_MAX_MS,
  IN_BAND_RESYNC_TIMEOUT_MS,
  type ResyncSocket,
  type ResyncTimers,
} from './gridResync'
import { isReportedFeature } from '@/lib/reported-features'

const OPEN = 1
const CONNECTING = 0
const CLOSING = 2
const CLOSED = 3

/** Manual timers: `fire()` runs every timer still scheduled. */
function manualTimers() {
  let next = 1
  const live = new Map<number, { fn: () => void; ms: number }>()
  const timers: ResyncTimers = {
    setTimeout: (fn, ms) => {
      const id = next++
      live.set(id, { fn, ms })
      return id
    },
    clearTimeout: (h) => {
      live.delete(h as number)
    },
  }
  return {
    timers,
    scheduled: () => [...live.values()].map((t) => t.ms),
    fire: () => {
      const due = [...live.entries()]
      live.clear()
      for (const [, t] of due) t.fn()
    },
  }
}

function socket(opts: { throws?: boolean } = {}) {
  const sent: string[] = []
  const s: ResyncSocket & { sent: string[] } = {
    sent,
    send(data: string) {
      if (opts.throws) throw new Error('InvalidStateError')
      sent.push(data)
    },
  }
  return s
}

describe('gridResyncPath', () => {
  it('refreshes in place only for a soft-resync reason on an OPEN socket to a server with resync', () => {
    for (const reason of ['recovery-connected', 'events-reopen']) {
      expect(gridResyncPath({ reason, readyState: OPEN, serverSupportsResync: true })).toBe('in-place')
    }
  })

  it('an older server (no grid-resync-v1) always reconnects', () => {
    expect(
      gridResyncPath({ reason: 'recovery-connected', readyState: OPEN, serverSupportsResync: false }),
    ).toBe('reconnect')
  })

  it('a socket that is not OPEN (or missing) reconnects', () => {
    for (const readyState of [null, CONNECTING, CLOSING, CLOSED]) {
      expect(
        gridResyncPath({ reason: 'events-reopen', readyState, serverSupportsResync: true }),
      ).toBe('reconnect')
    }
  })

  it('broken-transport reasons, the in-place timeout and unknown reasons reconnect', () => {
    for (const reason of [
      'input-dead-ws',
      'input-send-failed',
      'ready-ws-not-open',
      'visible-error-retry',
      'in-place-resync-timeout',
      'something-new',
    ]) {
      expect(gridResyncPath({ reason, readyState: OPEN, serverSupportsResync: true })).toBe(
        'reconnect',
      )
    }
  })

  it('the feature key is a reported /boot-status feature', () => {
    expect(GRID_RESYNC_FEATURE).toBe('grid-resync-v1')
    expect(isReportedFeature(GRID_RESYNC_FEATURE)).toBe(true)
  })
})

describe('createInPlaceResync', () => {
  it('sends one resync action and arms one bounded timer', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    expect(r.request(ws, () => {})).toBe('sent')
    expect(ws.sent).toEqual([JSON.stringify({ action: 'resync' })])
    expect(t.scheduled()).toEqual([IN_BAND_RESYNC_TIMEOUT_MS])
    expect(r.pending()).toBe(true)
  })

  it('a full frame on that socket answers it: no fallback dial (quiet pane)', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    let dials = 0
    r.request(ws, () => dials++)
    r.noteFullFrame(ws)
    expect(r.pending()).toBe(false)
    expect(t.scheduled()).toEqual([])
    t.fire()
    expect(dials).toBe(0)
  })

  it('a server that ignores the action (or a half-open socket) gets exactly one fallback dial', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    let dials = 0
    expect(r.request(ws, () => dials++)).toBe('sent')
    // More reasons while it is outstanding: nothing more is sent or armed.
    expect(r.request(ws, () => dials++)).toBe('coalesced')
    expect(r.request(ws, () => dials++)).toBe('coalesced')
    expect(ws.sent).toHaveLength(1)
    expect(t.scheduled()).toHaveLength(1)
    t.fire()
    expect(dials).toBe(1)
    expect(r.pending()).toBe(false)
    // A frame arriving after the timeout changes nothing.
    r.noteFullFrame(ws)
    t.fire()
    expect(dials).toBe(1)
  })

  it('a full frame on another socket does not answer it', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    let dials = 0
    r.request(ws, () => dials++)
    r.noteFullFrame(socket())
    expect(r.pending()).toBe(true)
    t.fire()
    expect(dials).toBe(1)
  })

  it('socket replacement or a reconnect cancels the timer: no second dial', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    let dials = 0
    r.request(socket(), () => dials++)
    r.cancel()
    expect(r.pending()).toBe(false)
    t.fire()
    expect(dials).toBe(0)
  })

  it('a request on a new socket drops the old generation without running its timeout', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const oldWs = socket()
    const newWs = socket()
    const fired: string[] = []
    r.request(oldWs, () => fired.push('old'))
    expect(r.request(newWs, () => fired.push('new'))).toBe('sent')
    expect(t.scheduled()).toHaveLength(1)
    t.fire()
    expect(fired).toEqual(['new'])
  })

  it('a send that throws arms nothing and tells the caller to reconnect', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    let dials = 0
    expect(r.request(socket({ throws: true }), () => dials++)).toBe('send-failed')
    expect(r.pending()).toBe(false)
    expect(t.scheduled()).toEqual([])
    t.fire()
    expect(dials).toBe(0)
  })

  it('never sends input: the only frame on the wire is the resync action', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    r.request(ws, () => {})
    r.noteFullFrame(ws)
    r.request(ws, () => {})
    t.fire()
    for (const frame of ws.sent) {
      expect(JSON.parse(frame)).toEqual({ action: 'resync' })
    }
    expect(ws.sent).toHaveLength(2)
  })

  it('resync_deferred re-arms the one timer for the wait plus the timeout, capped', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    let dials = 0
    r.request(ws, () => dials++)
    r.noteDeferred(ws, 4_000)
    expect(t.scheduled()).toEqual([4_000 + IN_BAND_RESYNC_TIMEOUT_MS])
    r.noteDeferred(ws, 10 * IN_BAND_RESYNC_DEFER_MAX_MS)
    expect(t.scheduled()).toEqual([IN_BAND_RESYNC_DEFER_MAX_MS + IN_BAND_RESYNC_TIMEOUT_MS])
    // Another socket's notice changes nothing.
    r.noteDeferred(socket(), 1)
    expect(t.scheduled()).toEqual([IN_BAND_RESYNC_DEFER_MAX_MS + IN_BAND_RESYNC_TIMEOUT_MS])
    t.fire()
    expect(dials).toBe(1)
  })

  it('resync_refused falls back at once, exactly once', () => {
    const t = manualTimers()
    const r = createInPlaceResync(t.timers)
    const ws = socket()
    let dials = 0
    r.request(ws, () => dials++)
    r.noteRefused(socket())
    expect(dials).toBe(0)
    r.noteRefused(ws)
    expect(dials).toBe(1)
    expect(r.pending()).toBe(false)
    expect(t.scheduled()).toEqual([])
    r.noteRefused(ws)
    t.fire()
    expect(dials).toBe(1)
  })
})
