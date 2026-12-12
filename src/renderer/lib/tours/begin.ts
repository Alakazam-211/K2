// One way into a guided tour: the tours group in Get started and Settings →
// Getting started → Tours both call `beginTour`.
//
// It looks the tour up (`registry`), reads this window's context the way
// the runner does (`readTourContext`), and starts it. A tour stopped
// partway resumes at the step the daemon kept, and that step's `before`
// puts its context back (the runner calls it on a resume). A finished tour
// starts again from the top. A tour that needs something first (`prepare`)
// opens that instead and doesn't start.
//
// Only the window that calls this draws the tour. Other windows of the
// same person hear `first_run_changed`, read the status again and redraw
// their rows' "Step N of M"; nothing there starts drawing.

import { tourById } from './registry'
import { toursOn } from './switch'
import { readTourContext } from './context'
import { startTour } from './runner'
import { tourPartway, windowTour } from '@/stores/first-run'

/** Start (or resume) tour `id` in this window. False when tours are off
 *  (`switch.ts`), and when this app has no steps for it yet (its entry is
 *  hidden then, so this is a stale click). */
export async function beginTour(id: string): Promise<boolean> {
  if (!toursOn()) return false
  const tour = tourById(id)
  if (!tour) return false
  if (tour.prepare && (!(await tour.prepare()) || !toursOn())) return false
  const ctx = await readTourContext()
  const kept = windowTour(id)
  const step = kept && tourPartway(kept) ? kept.step : 0
  await startTour(tour, { ctx, step })
  return true
}
