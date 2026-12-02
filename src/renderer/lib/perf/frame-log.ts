// Frame-gap logger: a dev-only tool that says how smooth an interaction
// was, so a smoothness fix can be timed before and after. WebKit has no
// long-animation-frame API, so this watches requestAnimationFrame gaps.
//
// Turn it on (dev builds only; production never starts it):
//   Settings → General → Developer tools, then in the console:
//     localStorage.setItem('k2.perf.frames', '1'); location.reload()
//   Off again: localStorage.removeItem('k2.perf.frames'); location.reload()
//
// Console API (window.__k2Frames):
//   help()          print this list
//   start(label)    open a window; stop() closes it, prints a table and
//                   returns the summary: label, duration, frames, dropped
//                   (gap > 20 ms), long (gap > 50 ms), the worst gap and the
//                   input before it, p95 frame time, and each counter's
//                   total and per-second rate in the window
//   auto(on)        every input opens a 1 s window; one line is printed if
//                   that window dropped any frames
//   last()          the last summary (from stop() or auto)
//   counts()        counter totals and rates since the last reset()
//   gaps()          the latest dropped frames (> 20 ms), each with its input
//   reset()         clear counters, gaps, open windows and last()
//
// Counters come from perfCount(name, n) (./perf-count.ts), placed at hot
// spots (renders, store updates).
//
// Inputs (pointerdown, keydown, wheel) are listened to in the capture phase,
// passive. An input is described by its target's data-testid (the target or
// up to 3 parents), else tag and first class. Never text content, keys or
// aria-labels (a label can hold an agent or workspace name): no person's
// content goes into these logs.
//
// The gate (`frameLogEnabled`) and the browser pieces are injectable so
// tests can drive frames and the production gate directly.

import { setPerfCountSink } from './perf-count'

export const FRAME_LOG_FLAG = 'k2.perf.frames'
/** A frame gap over this is a dropped frame. */
export const DROPPED_MS = 20
/** A frame gap over this is a long frame. */
export const LONG_MS = 50
/** How long an auto window stays open after an input. */
export const AUTO_WINDOW_MS = 1000
const MAX_GAPS = 200
const INPUTS = ['pointerdown', 'keydown', 'wheel'] as const

export interface InputTag {
  type: string
  target: string
  /** performance.now() of the input. */
  at: number
}

export interface DroppedFrame {
  /** Frame time stamp (ms). */
  at: number
  gapMs: number
  /** The latest input before this frame, and how long before it. */
  input: string | null
  inputAgoMs: number | null
}

export interface CounterRate {
  total: number
  perSec: number
}

export interface FrameSummary {
  label: string
  durationMs: number
  frames: number
  dropped: number
  long: number
  worstMs: number
  worstInput: string | null
  p95Ms: number
  counts: Record<string, CounterRate>
}

export interface FrameLogApi {
  readonly enabled: boolean
  help(): void
  start(label?: string): void
  stop(): FrameSummary | null
  auto(on?: boolean): boolean
  last(): FrameSummary | null
  counts(): Record<string, CounterRate>
  gaps(): DroppedFrame[]
  reset(): void
}

interface LogSink {
  table(data: unknown): void
  log(...args: unknown[]): void
}

interface FrameWindowHost {
  requestAnimationFrame(cb: (ts: number) => void): number
  cancelAnimationFrame(id: number): void
  addEventListener(type: string, fn: (e: Event) => void, opts?: AddEventListenerOptions): void
  removeEventListener(type: string, fn: (e: Event) => void, opts?: AddEventListenerOptions): void
}

export interface FrameLogDeps {
  /** Defaults to import.meta.env.DEV. */
  dev?: boolean
  /** Defaults to window.localStorage (read once, guarded). */
  storage?: Pick<Storage, 'getItem'> | null
  win?: FrameWindowHost
  doc?: Pick<Document, 'hidden' | 'addEventListener' | 'removeEventListener'>
  now?: () => number
  out?: LogSink
  /** Put the API on window.__k2Frames (default true). */
  install?: boolean
}

/** On only in a dev build with the storage flag set. */
export function frameLogEnabled(dev: boolean, storage: Pick<Storage, 'getItem'> | null | undefined): boolean {
  if (!dev) return false
  try {
    return storage?.getItem(FRAME_LOG_FLAG) === '1'
  } catch {
    return false
  }
}

function clip(s: string | null): string {
  const t = (s ?? '').trim()
  return t.length > 40 ? `${t.slice(0, 40)}…` : t
}

/** Describe an input's target without its text: data-testid (the target or
 *  up to 3 ancestors), else tag and first class. Never aria-label: a label
 *  can hold a person's agent or workspace name. */
export function describeTarget(t: EventTarget | null): string {
  if (!t) return 'none'
  const el = t as Element
  if (typeof el.getAttribute !== 'function' || typeof el.tagName !== 'string') return 'document'
  let cur: Element | null = el
  for (let depth = 0; cur && depth < 4; depth += 1, cur = cur.parentElement) {
    const v = cur.getAttribute('data-testid')
    if (v) return `${cur.tagName.toLowerCase()}[data-testid=${clip(v)}]`
  }
  const cls = (el.getAttribute('class') ?? '').trim().split(/\s+/)[0]
  return el.tagName.toLowerCase() + (cls ? `.${cls}` : '')
}

function tagText(input: InputTag | null): string | null {
  return input ? `${input.type} ${input.target}` : null
}

function p95(times: number[]): number {
  if (times.length === 0) return 0
  const sorted = [...times].sort((a, b) => a - b)
  return sorted[Math.max(0, Math.ceil(sorted.length * 0.95) - 1)]
}

const round1 = (n: number): number => Math.round(n * 10) / 10

interface OpenWindow {
  label: string
  startAt: number
  times: number[]
  worstMs: number
  worstInput: string | null
  countsAtStart: Map<string, number>
}

function inertApi(out: LogSink): FrameLogApi {
  const off = (): null => null
  return {
    enabled: false,
    help: () =>
      out.log(
        `[k2Frames] off. Turn on: localStorage.setItem('${FRAME_LOG_FLAG}','1'); location.reload()  (dev builds only)`,
      ),
    start: () => undefined,
    stop: off,
    auto: () => false,
    last: off,
    counts: () => ({}),
    gaps: () => [],
    reset: () => undefined,
  }
}

const HELP = [
  '[k2Frames] frame gaps and counters (dev only)',
  '  start(label) / stop()  time one interaction; stop() prints and returns the summary',
  '  auto(true|false)       every input opens a 1 s window; prints one line if it dropped frames',
  '  last()                 the last summary',
  '  counts()               counter totals and per-second rates since reset()',
  '  gaps()                 recent dropped frames (> 20 ms) with the input before each',
  '  reset()                clear everything',
  `  dropped = gap > ${DROPPED_MS} ms, long = gap > ${LONG_MS} ms. Off: localStorage.removeItem('${FRAME_LOG_FLAG}'); location.reload()`,
].join('\n')

export interface FrameLogHandle {
  api: FrameLogApi
  /** Stop the loop and listeners and remove the sink (tests). */
  dispose(): void
}

/**
 * Start the logger if the gate allows. Off: no loop, no listeners, no
 * counter sink; in a dev build an inert window.__k2Frames whose help() says
 * how to turn it on, in production nothing at all (returns null).
 */
export function initFrameLog(deps: FrameLogDeps = {}): FrameLogHandle | null {
  const dev = deps.dev ?? import.meta.env.DEV
  if (!dev) return null
  const win = deps.win ?? (typeof window !== 'undefined' ? (window as unknown as FrameWindowHost) : undefined)
  const out: LogSink = deps.out ?? console
  const install = deps.install ?? true
  let storage = deps.storage
  if (storage === undefined) {
    try {
      storage = typeof localStorage !== 'undefined' ? localStorage : null
    } catch {
      storage = null
    }
  }
  const setGlobal = (api: FrameLogApi | undefined): void => {
    if (install && typeof window !== 'undefined') {
      ;(window as unknown as { __k2Frames?: FrameLogApi }).__k2Frames = api
    }
  }

  if (!frameLogEnabled(dev, storage) || !win) {
    const api = inertApi(out)
    setGlobal(api)
    return { api, dispose: () => setGlobal(undefined) }
  }

  const doc = deps.doc ?? (typeof document !== 'undefined' ? document : undefined)
  const now = deps.now ?? (() => performance.now())

  const totals = new Map<string, number>()
  let totalsSince = now()
  let dropped: DroppedFrame[] = []
  let lastInput: InputTag | null = null
  let prevTs: number | null = null
  let manual: OpenWindow | null = null
  let autoWin: OpenWindow | null = null
  let autoOn = false
  let lastSummary: FrameSummary | null = null
  let rafId = 0
  let running = true

  const openWindow = (label: string, at: number): OpenWindow => ({
    label,
    startAt: at,
    times: [],
    worstMs: 0,
    worstInput: null,
    countsAtStart: new Map(totals),
  })

  const rates = (from: Map<string, number>, ms: number): Record<string, CounterRate> => {
    const res: Record<string, CounterRate> = {}
    const secs = ms / 1000
    for (const [name, total] of totals) {
      const d = total - (from.get(name) ?? 0)
      if (d > 0) res[name] = { total: d, perSec: secs > 0 ? round1(d / secs) : 0 }
    }
    return res
  }

  const summarise = (w: OpenWindow, endAt: number): FrameSummary => {
    const durationMs = Math.max(0, endAt - w.startAt)
    return {
      label: w.label,
      durationMs: Math.round(durationMs),
      frames: w.times.length,
      dropped: w.times.filter((t) => t > DROPPED_MS).length,
      long: w.times.filter((t) => t > LONG_MS).length,
      worstMs: round1(w.worstMs),
      worstInput: w.worstInput,
      p95Ms: round1(p95(w.times)),
      counts: rates(w.countsAtStart, durationMs),
    }
  }

  const printSummary = (s: FrameSummary): void => {
    const { counts, ...row } = s
    out.table([row])
    if (Object.keys(counts).length > 0) out.table(counts)
  }

  const oneLine = (s: FrameSummary): string => {
    const c = Object.entries(s.counts)
      .map(([k, v]) => `${k} ${v.total} (${v.perSec}/s)`)
      .join(', ')
    return (
      `[k2Frames] ${s.label}: ${s.durationMs} ms, ${s.frames} frames, ${s.dropped} dropped, ${s.long} long, ` +
      `worst ${s.worstMs} ms, p95 ${s.p95Ms} ms${c ? `, ${c}` : ''}`
    )
  }

  const addTime = (w: OpenWindow, gap: number, input: string | null): void => {
    w.times.push(gap)
    if (gap > w.worstMs) {
      w.worstMs = gap
      w.worstInput = input
    }
  }

  const onFrame = (ts: number): void => {
    if (!running) return
    if (prevTs !== null) {
      const gap = ts - prevTs
      const input = tagText(lastInput)
      if (gap > DROPPED_MS) {
        dropped.push({ at: ts, gapMs: round1(gap), input, inputAgoMs: lastInput ? round1(ts - lastInput.at) : null })
        if (dropped.length > MAX_GAPS) dropped = dropped.slice(-MAX_GAPS)
      }
      if (manual) addTime(manual, gap, input)
      if (autoWin) addTime(autoWin, gap, input)
    }
    prevTs = ts
    if (autoWin && ts - autoWin.startAt >= AUTO_WINDOW_MS) {
      const s = summarise(autoWin, ts)
      autoWin = null
      lastSummary = s
      if (s.dropped > 0) out.log(oneLine(s))
    }
    rafId = win.requestAnimationFrame(onFrame)
  }

  const onInput = (e: Event): void => {
    const at = now()
    lastInput = { type: e.type, target: describeTarget(e.target), at }
    if (autoOn && !autoWin) autoWin = openWindow(`auto ${tagText(lastInput)}`, at)
  }

  // A hidden window stops frames; the gap across it isn't jank.
  const onVisibility = (): void => {
    prevTs = null
  }

  const listenOpts: AddEventListenerOptions = { capture: true, passive: true }
  for (const type of INPUTS) win.addEventListener(type, onInput, listenOpts)
  doc?.addEventListener('visibilitychange', onVisibility)
  setPerfCountSink((name, n) => {
    totals.set(name, (totals.get(name) ?? 0) + n)
  })
  rafId = win.requestAnimationFrame(onFrame)

  const api: FrameLogApi = {
    enabled: true,
    help: () => out.log(HELP),
    start: (label = 'interaction') => {
      if (manual) out.log(`[k2Frames] '${manual.label}' was still open; restarting as '${label}'`)
      manual = openWindow(label, now())
    },
    stop: () => {
      if (!manual) {
        out.log('[k2Frames] nothing to stop: call start(label) first')
        return null
      }
      const s = summarise(manual, now())
      manual = null
      lastSummary = s
      printSummary(s)
      return s
    },
    auto: (on = true) => {
      autoOn = on
      if (!on) autoWin = null
      return autoOn
    },
    last: () => lastSummary,
    counts: () => {
      const c = rates(new Map(), now() - totalsSince)
      out.table(c)
      return c
    },
    gaps: () => [...dropped],
    reset: () => {
      totals.clear()
      totalsSince = now()
      dropped = []
      manual = null
      autoWin = null
      lastSummary = null
    },
  }
  setGlobal(api)

  return {
    api,
    dispose: () => {
      running = false
      win.cancelAnimationFrame(rafId)
      for (const type of INPUTS) win.removeEventListener(type, onInput, listenOpts)
      doc?.removeEventListener('visibilitychange', onVisibility)
      setPerfCountSink(null)
      setGlobal(undefined)
    },
  }
}
