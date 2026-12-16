// Viewer refresh on the live grid socket (plan-kessel-polish-windows-redraw-v2
// §B.1, R1).
//
// A grid reattach used to always tear down the socket and dial a new one to
// get a fresh full snapshot. A daemon that lists `grid-resync-v1` in
// `/boot-status` answers `{"action":"resync"}` on the socket we already have
// with one full snapshot for this connection, so a live socket refreshes in
// place. Broken transports still reconnect: a socket that is not OPEN, a send
// that throws, and every reason that means the transport failed.
//
// One bounded timer per socket generation guards the in-place path: if no
// full frame arrives on that socket before it fires (a half-open socket, or a
// server whose `features` were stale and that ignores the action), the pane
// falls back to exactly one reconnect dial. A daemon that has to hold the
// refresh longer (its per-connection byte budget is spent) says so with
// `resync_deferred`, which extends the timer instead of letting a healthy
// socket be redialed; `resync_refused` (the picture is too large to send in
// place) dials at once. The timer is cancelled by a full
// frame on that socket, by the socket being replaced or closed, and by any
// reconnect that starts for another reason. Nothing here touches input: a
// keystroke whose send failed goes the reconnect way it always has and is
// never re-sent by this path.

/** `/boot-status` feature: the grid socket answers `resync`. */
export const GRID_RESYNC_FEATURE = 'grid-resync-v1'

/** How long a refresh may take before the pane reconnects instead. Covers a
 *  large snapshot over a slow link plus the daemon's own pacing (250 ms) and
 *  resize-settle wait (250 ms). */
export const IN_BAND_RESYNC_TIMEOUT_MS = 3_000

/** Longest a `resync_deferred` may extend the wait (the daemon's budget
 *  window is 10 s). */
export const IN_BAND_RESYNC_DEFER_MAX_MS = 15_000

/** Reasons a live socket may be refreshed in place: the soft-resync bus
 *  (`lib/soft-resync.ts`) fires these after a control-plane blip, when the
 *  grid socket may be fine or may be half-open. Every other reason
 *  (`input-dead-ws`, `input-send-failed`, `ready-ws-not-open`,
 *  `visible-error-retry`, anything new) reconnects. */
const IN_PLACE_REASONS: ReadonlySet<string> = new Set([
  'recovery-connected',
  'events-reopen',
])

/** WS readyState: OPEN. */
const WS_OPEN = 1

export type GridResyncPath = 'in-place' | 'reconnect'

/** Refresh in place, or reconnect? In place only for a soft-resync reason, on
 *  an OPEN socket, to a server that lists {@link GRID_RESYNC_FEATURE}. */
export function gridResyncPath(input: {
  reason: string
  /** The pane's current socket's readyState; `null` = no socket. */
  readyState: number | null
  serverSupportsResync: boolean
}): GridResyncPath {
  if (!input.serverSupportsResync) return 'reconnect'
  if (input.readyState !== WS_OPEN) return 'reconnect'
  return IN_PLACE_REASONS.has(input.reason) ? 'in-place' : 'reconnect'
}

/** The part of a WebSocket this needs. */
export interface ResyncSocket {
  send(data: string): void
}

export interface ResyncTimers {
  setTimeout(fn: () => void, ms: number): unknown
  clearTimeout(handle: unknown): void
}

/** What {@link InPlaceResync.request} did. */
export type InPlaceRequest =
  /** Sent; the timer for this socket is armed. */
  | 'sent'
  /** A refresh on this socket is already outstanding: nothing sent. */
  | 'coalesced'
  /** `send` threw: nothing is armed; the caller reconnects. */
  | 'send-failed'

export interface InPlaceResync {
  /** Ask `socket` for a refresh. `onTimeout` runs at most once, if no full
   *  frame arrives on `socket` in time and nothing cancelled it. */
  request(socket: ResyncSocket, onTimeout: () => void): InPlaceRequest
  /** A full frame arrived on `socket` (any full frame answers it: the
   *  daemon may answer with a snapshot it was sending anyway). */
  noteFullFrame(socket: ResyncSocket): void
  /** `socket` answered `resync_deferred`: the refresh comes in about
   *  `retryAfterMs` (capped at {@link IN_BAND_RESYNC_DEFER_MAX_MS}); wait
   *  that long plus the usual timeout before falling back. */
  noteDeferred(socket: ResyncSocket, retryAfterMs: number): void
  /** `socket` answered `resync_refused`: fall back now (one dial). */
  noteRefused(socket: ResyncSocket): void
  /** The socket was replaced or closed, or a reconnect started: drop any
   *  outstanding refresh without running its timeout. */
  cancel(): void
  /** Is a refresh outstanding? */
  pending(): boolean
}

export function createInPlaceResync(
  timers: ResyncTimers = {
    setTimeout: (fn, ms) => globalThis.setTimeout(fn, ms),
    clearTimeout: (h) => globalThis.clearTimeout(h as ReturnType<typeof setTimeout>),
  },
  timeoutMs: number = IN_BAND_RESYNC_TIMEOUT_MS,
): InPlaceResync {
  type Armed = { socket: ResyncSocket; timer: unknown; onTimeout: () => void }
  let armed: Armed | null = null

  const disarm = () => {
    if (armed === null) return
    timers.clearTimeout(armed.timer)
    armed = null
  }

  const arm = (entry: Armed, ms: number) => {
    entry.timer = timers.setTimeout(() => {
      if (armed !== entry) return
      armed = null
      entry.onTimeout()
    }, ms)
    armed = entry
  }

  return {
    request(socket, onTimeout) {
      if (armed !== null && armed.socket === socket) return 'coalesced'
      // A refresh outstanding on an older socket belongs to a generation
      // that is gone.
      disarm()
      try {
        socket.send(JSON.stringify({ action: 'resync' }))
      } catch {
        return 'send-failed'
      }
      arm({ socket, timer: null, onTimeout }, timeoutMs)
      return 'sent'
    },
    noteFullFrame(socket) {
      if (armed !== null && armed.socket === socket) disarm()
    },
    noteDeferred(socket, retryAfterMs) {
      if (armed === null || armed.socket !== socket) return
      const entry = armed
      timers.clearTimeout(entry.timer)
      const wait = Math.min(Math.max(0, retryAfterMs), IN_BAND_RESYNC_DEFER_MAX_MS)
      arm({ socket, timer: null, onTimeout: entry.onTimeout }, wait + timeoutMs)
    },
    noteRefused(socket) {
      if (armed === null || armed.socket !== socket) return
      const { onTimeout } = armed
      disarm()
      onTimeout()
    },
    cancel() {
      disarm()
    },
    pending() {
      return armed !== null
    },
  }
}

/** A soft-resync's first step (TerminalPane's forceGridResync): refresh the
 *  live socket in place when {@link gridResyncPath} allows it and no
 *  replacement dial is already queued for the pane (that dial finishes
 *  instead of asking the socket it replaces). `true` = asked in place (sent
 *  or coalesced): nothing more to do. `false` = the caller reconnects (no
 *  socket, the path says reconnect, or the send threw). */
export function tryInPlaceResync(o: {
  inPlace: InPlaceResync | null
  live: WebSocket | null
  replaceDialPending: boolean
  reason: string
  /** Asked only when there is a live socket and no pending dial. */
  serverSupportsResync: () => boolean
  onTimeout: () => void
  /** Short pane id for the breadcrumb. */
  paneTag: string
}): boolean {
  const { inPlace, live } = o
  if (
    !inPlace ||
    !live ||
    o.replaceDialPending ||
    gridResyncPath({
      reason: o.reason,
      readyState: live.readyState,
      serverSupportsResync: o.serverSupportsResync(),
    }) !== 'in-place'
  ) {
    return false
  }
  const outcome = inPlace.request(live, o.onTimeout)
  if (outcome === 'send-failed') return false
  // eslint-disable-next-line no-console
  console.warn(`[grid-resync] reason=${o.reason} path=in-place ${outcome} pane=${o.paneTag}`)
  return true
}
