// One set of app-event listeners per start, released on stop (0.47.1).
//
// `startAgentPolling` wires this computer's daemon events (`cli:agent-launch`,
// `cli:ai-commit`, ...) with Tauri's `listen`. Before 0.47.1 it threw the
// unlisten functions away, and `stopAgentPolling` released nothing, so every
// App remount (a daemon restart or reconnect, a server switch) left the old
// set listening beside the new one. A single event then ran its handler
// once per remount: one `k2 terminal spawn` started its command in several
// tabs. The tracker below keeps every unlisten and releases them all on
// stop, including a listen that resolves after the stop.

type Unlisten = () => void

export interface TrackedListeners<L> {
  /** `listen`, with the unlisten kept for `release`. */
  readonly listen: L
  /** Keep another release (a store subscription, say). */
  add(release: Unlisten): void
  /** Release everything; anything added later is released at once. */
  release(): void
  readonly released: boolean
}

export function trackListeners<L extends (...args: never[]) => Promise<Unlisten>>(raw: L): TrackedListeners<L> {
  let released = false
  const releases: Unlisten[] = []
  const add = (release: Unlisten): void => {
    if (released) release()
    else releases.push(release)
  }
  const listen = ((...args: Parameters<L>) => {
    const pending = raw(...args)
    void pending.then(add, (err: unknown) => console.warn('[tracked-listeners] listen failed:', err))
    return pending
  }) as unknown as L
  return {
    listen,
    add,
    release() {
      released = true
      for (const r of releases.splice(0)) r()
    },
    get released() {
      return released
    },
  }
}
