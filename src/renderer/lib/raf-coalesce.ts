// Coalesce a burst of values to at most one commit per animation frame.
//
// The first `push(v)` of a frame commits at once (no added lag) and
// closes the frame; later pushes in the same frame keep only the latest
// value, which commits on the next frame tick. A value that
// `same(lastCommitted, v)` calls unchanged never commits. `cancel()`
// drops anything pending and reopens the frame (unmount, or a settle
// that commits directly). The scheduler is injectable so tests can step
// frames, and falls back to a 16 ms timer where requestAnimationFrame
// is missing.
//
// Used where a ResizeObserver (or any continuous source) would otherwise
// set React state on every event: a drawer slide, a sidebar drag or a
// window resize re-rendered the whole subscriber each time.

export interface RafCoalescer<T> {
  push(value: T): void
  cancel(): void
}

export interface RafCoalescerOptions<T> {
  commit: (value: T) => void
  /** True when `next` would change nothing against the last commit. */
  same?: (prev: T, next: T) => boolean
  raf?: (cb: () => void) => number
  caf?: (id: number) => void
}

const hasRaf = (): boolean =>
  typeof requestAnimationFrame === 'function' && typeof cancelAnimationFrame === 'function'

const defaultRaf = (cb: () => void): number =>
  hasRaf() ? requestAnimationFrame(() => cb()) : (setTimeout(cb, 16) as unknown as number)

const defaultCaf = (id: number): void => {
  if (hasRaf()) cancelAnimationFrame(id)
  else clearTimeout(id as unknown as ReturnType<typeof setTimeout>)
}

export function createRafCoalescer<T>(opts: RafCoalescerOptions<T>): RafCoalescer<T> {
  const raf = opts.raf ?? defaultRaf
  const caf = opts.caf ?? defaultCaf
  let frame: number | null = null
  let pending: { value: T } | null = null
  let last: { value: T } | null = null
  // Commits `value` unless unchanged; true when it committed.
  const commit = (value: T): boolean => {
    if (last && opts.same?.(last.value, value)) return false
    last = { value }
    opts.commit(value)
    return true
  }
  const tick = (): void => {
    frame = null
    const next = pending
    pending = null
    // A trailing commit uses up this frame too.
    if (next && commit(next.value)) frame = raf(tick)
  }
  return {
    push(value) {
      if (frame !== null) {
        pending = { value }
        return
      }
      if (commit(value)) frame = raf(tick)
    },
    cancel() {
      if (frame !== null) caf(frame)
      frame = null
      pending = null
    },
  }
}

/** Equality for `{ width, height }` boxes. */
export const sameBox = (
  a: { width: number; height: number },
  b: { width: number; height: number },
): boolean => a.width === b.width && a.height === b.height
