// What a person sees in a drawing, in presence (0.47.2, agent live docs).
//
// The DXF tab publishes its viewport as the doc's `region` (`POST
// /cli/docs/view`), so `k5 doc who` shows it and `k5 doc view --as <person>`
// renders exactly that view. The region is the visible part of the drawing
// in MODEL units (the drawing's own coordinates):
//
//   box:<minX>,<minY>,<maxX>,<maxY>
//
// each number rounded to at most 3 decimals, no trailing zeros.
//
// The publisher is pure (its clock, timers and post are passed in): at most
// one post per second, trailing (the last view is always sent), never the
// same region twice in a row, and nothing while the tab isn't visible. When
// the tab shows again, the current region goes at once (the daemon's
// presence may have lapsed meanwhile). The daemon decides what a region
// means; this only says what is on screen.

/** The SVG viewBox the viewer writes (Y flipped: SVG y = -model y). */
export interface ViewBox {
  x: number
  y: number
  w: number
  h: number
}

/** A box in model units. */
export interface ModelBox {
  minX: number
  minY: number
  maxX: number
  maxY: number
}

/** The region form a drawing tab publishes. */
export const REGION_PREFIX = 'box:'

/** At most one post per this many ms. */
export const PRESENCE_INTERVAL_MS = 1000

/** A number with at most 3 decimals and no trailing zeros (`-0` is `0`). */
export function fmtCoord(n: number): string {
  if (!Number.isFinite(n)) throw new Error(`viewport presence: ${n} is not a finite number`)
  const r = Math.round(n * 1000) / 1000
  // Rounded to 3 decimals, nothing prints in exponent form below 1e21.
  return String(Object.is(r, -0) ? 0 : r)
}

/**
 * The part of the drawing on screen, in model units. The viewer's viewBox
 * is fitted with "meet" into the element, so one direction shows more than
 * the viewBox: with the element's size, that wider area (centred on the
 * viewBox) is what the person sees. Without a size, the viewBox itself.
 */
export function visibleModelBox(v: ViewBox, size?: { width: number; height: number } | null): ModelBox {
  let { x, y, w, h } = v
  if (size && size.width > 0 && size.height > 0) {
    const k = Math.max(w / size.width, h / size.height)
    const vw = size.width * k
    const vh = size.height * k
    x = x + w / 2 - vw / 2
    y = y + h / 2 - vh / 2
    w = vw
    h = vh
  }
  return { minX: x, maxX: x + w, minY: -(y + h), maxY: -y }
}

/** `box:<minX>,<minY>,<maxX>,<maxY>`. */
export function regionOf(b: ModelBox): string {
  return `${REGION_PREFIX}${fmtCoord(b.minX)},${fmtCoord(b.minY)},${fmtCoord(b.maxX)},${fmtCoord(b.maxY)}`
}

export interface PresenceDeps {
  /** Send one region (`POST /cli/docs/view`). A failure is logged, never shown. */
  post: (region: string) => Promise<unknown>
  now: () => number
  setTimer: (fn: () => void, ms: number) => unknown
  clearTimer: (t: unknown) => void
  intervalMs?: number
}

export interface ViewportPresence {
  /** The view changed: this is what the person sees now. */
  update(region: string): void
  /** The tab became visible (true) or hidden (false). Starts hidden. */
  setVisible(visible: boolean): void
  /** Stop: no post after this. */
  dispose(): void
}

export function createViewportPresence(deps: PresenceDeps): ViewportPresence {
  const interval = deps.intervalMs ?? PRESENCE_INTERVAL_MS
  let current: string | null = null
  let lastSent: string | null = null
  let lastSentAt = -Infinity
  let timer: unknown = null
  let visible = false
  let disposed = false

  const clear = (): void => {
    if (timer !== null) deps.clearTimer(timer)
    timer = null
  }
  const send = (): void => {
    if (disposed || current === null) return
    lastSent = current
    lastSentAt = deps.now()
    deps.post(current).catch((err: unknown) => console.debug('[dxf] viewport presence not sent:', err))
  }
  const schedule = (): void => {
    if (disposed || !visible || current === null || current === lastSent) return
    if (timer !== null) return // the trailing send picks up the newest region
    const wait = interval - (deps.now() - lastSentAt)
    if (wait <= 0) {
      send()
      return
    }
    timer = deps.setTimer(() => {
      timer = null
      if (visible && current !== lastSent) send()
    }, wait)
  }

  return {
    update(region) {
      current = region
      schedule()
    },
    setVisible(v) {
      if (disposed || v === visible) return
      visible = v
      clear()
      // Shown again: what is on screen now, at once (presence may have lapsed).
      if (v && current !== null) send()
    },
    dispose() {
      disposed = true
      clear()
    },
  }
}
