// How far each person got in each tour: the daemon's, never this window's.
//
// The daemon keeps one row per person and tour (`first_run_tour`) and
// answers every call with the same first-run Status as
// `GET /cli/first-run/status`, which carries
// `tours: [{id, available, step, steps?, finished, stoppedAt?}]`. Who the
// person is comes from the caller's own credential; nothing here names one.
//
//   POST /cli/first-run/tour         {tour, step}  this step is showing
//   POST /cli/first-run/tour/finish  {tour}        the last step is done
//   POST /cli/first-run/tour/stop    {tour, step}  stopped here (resume here)
//
// `step` is the step's index in the tour's full definition (not among the
// steps one window shows), so every window resumes at the same place.
//
// A daemon without these routes (older, or a failure) leaves the tour
// working in this window; nothing is retried.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'

export const TOUR_PROGRESS_PATH = 'first-run/tour'
export const TOUR_FINISH_PATH = 'first-run/tour/finish'
export const TOUR_STOP_PATH = 'first-run/tour/stop'
export const TOUR_STATUS_PATH = 'first-run/status'

/** One tour in Status `tours[]`. */
export interface TourProgress {
  id: string
  /** The daemon offers it to this person now. */
  available: boolean
  /** Where it was left (index in the full definition). */
  step: number
  /** How many steps the app said it had, when it said. */
  steps?: number
  finished: boolean
  /** When it was last stopped (the daemon's string), if it was. */
  stoppedAt?: string
}

/** Status `tours[]` from any first-run answer; [] when it has none (an
 *  older daemon) or isn't one. Malformed entries are dropped. */
export function parseTours(status: unknown): TourProgress[] {
  if (typeof status !== 'object' || status === null) return []
  const raw = (status as { tours?: unknown }).tours
  if (!Array.isArray(raw)) return []
  const out: TourProgress[] = []
  for (const t of raw) {
    if (typeof t !== 'object' || t === null) continue
    const r = t as Record<string, unknown>
    if (typeof r.id !== 'string' || r.id === '') continue
    const step = typeof r.step === 'number' && Number.isInteger(r.step) && r.step >= 0 ? r.step : 0
    const entry: TourProgress = {
      id: r.id,
      available: r.available !== false,
      step,
      finished: r.finished === true,
    }
    if (typeof r.steps === 'number' && Number.isInteger(r.steps) && r.steps >= 0) entry.steps = r.steps
    if (typeof r.stoppedAt === 'string') entry.stoppedAt = r.stoppedAt
    out.push(entry)
  }
  return out
}

/** The three progress calls and a read, each answering the parsed
 *  `tours[]`, or null when the daemon didn't answer. */
export interface TourClient {
  load(): Promise<TourProgress[] | null>
  progress(tour: string, step: number): Promise<TourProgress[] | null>
  finish(tour: string): Promise<TourProgress[] | null>
  stop(tour: string, step: number): Promise<TourProgress[] | null>
}

async function post(route: string, body: Record<string, unknown>): Promise<TourProgress[] | null> {
  try {
    return parseTours(await daemonCliPost<unknown>(primaryScope(), route, body))
  } catch (err) {
    if (import.meta.env.DEV) console.warn(`[tours] ${route} failed`, err)
    return null
  }
}

/** The window's own server. */
export const daemonTourClient: TourClient = {
  async load() {
    try {
      return parseTours(await daemonCliGet<unknown>(primaryScope(), TOUR_STATUS_PATH))
    } catch {
      return null
    }
  },
  progress: (tour, step) => post(TOUR_PROGRESS_PATH, { tour, step }),
  finish: (tour) => post(TOUR_FINISH_PATH, { tour }),
  stop: (tour, step) => post(TOUR_STOP_PATH, { tour, step }),
}
