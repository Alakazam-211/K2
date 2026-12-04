// How far each person got in each tour: the daemon's, never this window's.
//
// The daemon keeps one row per person and tour (`first_run_tour`) and
// answers every call with the same first-run Status as
// `GET /cli/first-run/status`, which carries
// `tours: [{id, available, step, finished, startedAt?, stoppedAt?}]`. Who the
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

import { daemonCliPost } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'
import { FIRST_RUN_STATUS_PATH, parseTours, useFirstRunStore, type TourProgress } from '@/stores/first-run'

export const TOUR_PROGRESS_PATH = 'first-run/tour'
export const TOUR_FINISH_PATH = 'first-run/tour/finish'
export const TOUR_STOP_PATH = 'first-run/tour/stop'
export const TOUR_STATUS_PATH = FIRST_RUN_STATUS_PATH

// The one parser for `tours[]` is the setup list's (stores/first-run), so
// the tours group, Settings and the runner never read it two ways.
export { parseTours, type TourProgress } from '@/stores/first-run'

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
  // The setup list's own read (one request, one parse, one store): the
  // tours come back in its answer.
  async load() {
    const scope = primaryScope()
    await useFirstRunStore.getState().load(scope)
    const entry = useFirstRunStore.getState().entries[scope.id]
    return entry?.doc && !entry.error ? (entry.doc.tours ?? []) : null
  },
  progress: (tour, step) => post(TOUR_PROGRESS_PATH, { tour, step }),
  finish: (tour) => post(TOUR_FINISH_PATH, { tour }),
  stop: (tour, step) => post(TOUR_STOP_PATH, { tour, step }),
}
