// Dev-only hot-event counters for the frame logger (./frame-log.ts).
//
//   perfCount('tabbar.render')      // one more render
//   perfCount('activity.update', 3) // three more updates
//
// Safe to call anywhere, as often as you like. It does nothing unless the
// frame logger is on (a dev build with `localStorage['k2.perf.frames'] =
// '1'`), which installs the sink below. In a production build
// `import.meta.env.DEV` is the constant false, so the body folds away and
// the call costs one empty function call.
//
// Kept import-free so stores and components can use it without pulling in
// the logger.

type CountSink = (name: string, n: number) => void

let sink: CountSink | null = null

export function perfCount(name: string, n = 1): void {
  if (!import.meta.env.DEV || sink === null) return
  sink(name, n)
}

/** The frame logger installs its counter here when it turns on; null turns
 *  counting off again. Nothing else should call this. */
export function setPerfCountSink(next: CountSink | null): void {
  sink = next
}
