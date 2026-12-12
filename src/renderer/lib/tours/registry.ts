// The guided tours the app offers, by the daemon's tour id
// (`GET /cli/first-run/status` tours[].id). The tours group and Settings →
// Getting started → Tours start a tour through here.

import type { Tour } from './types'
import { tourHello } from './tour-hello'
import { tourApp } from './tour-app'
import { tourWorkspace } from './tour-workspace'
import { tourMakeAgent } from './tour-make-agent'

/** The daemon's tour ids, in the order they're offered. */
export const TOUR_IDS = ['tour_hello', 'tour_app', 'tour_workspace', 'tour_make_agent'] as const
export type TourId = (typeof TOUR_IDS)[number]

const BUILDERS: Record<TourId, () => Tour> = {
  tour_hello: tourHello,
  tour_app: tourApp,
  tour_workspace: tourWorkspace,
  tour_make_agent: tourMakeAgent,
}

export function isTourId(id: string): id is TourId {
  return (TOUR_IDS as readonly string[]).includes(id)
}

/** The tour for `id`, or null for an id this app doesn't know or a tour
 *  with no steps yet. */
export function tourById(id: string): Tour | null {
  if (!isTourId(id)) return null
  const tour = BUILDERS[id]()
  return tour.steps.length > 0 ? tour : null
}
