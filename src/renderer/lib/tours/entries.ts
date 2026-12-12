// The tours this person can take in this window, with how far each got:
// what the tours group in Get started and Settings → Getting started →
// Tours both draw.
//
// A tour is offered when the daemon lists it as available for this person
// (`stores/first-run` `tours`) and this app has its steps (`tourById` is
// null until then). Its count is the steps this window shows: a step whose
// `when` is false here is left out, as the runner leaves it out, and a tour
// with no step left for this window (the top-bar tour on the old bar) isn't
// offered at all.
//
// While a tour runs in this window, its row reads the runner's own count
// (`liveTourCount`), the one the callout shows: a step's `when` may read
// live state that has moved on since the start (the person is on Agents
// now), and a step whose target never came has dropped out of the run.

import { useEffect, useMemo, useState } from 'react'
import type { Tour, TourContext } from './types'
import { TOUR_IDS, tourById, type TourId } from './registry'
import { readTourContext } from './context'
import { liveTourCount, shownSteps, useTourRunner, type LiveTourCount } from './runner'
import { useToursOn } from './switch'
import { tourPartway, useWindowTours, type TourProgress } from '@/stores/first-run'

export type TourEntryState =
  | { kind: 'new' }
  /** Left partway: it resumes at step `n` of `of`. */
  | { kind: 'partway'; n: number; of: number }
  | { kind: 'done' }

export interface TourEntry {
  id: TourId
  state: TourEntryState
  /** The steps this window shows. */
  of: number
}

/** Indices (in the full definition) of the steps this window shows: the
 *  runner's own list (`shownSteps`), so a start and the row agree. */
function shown(tour: Tour, ctx: TourContext): number[] {
  return shownSteps(tour, ctx).map((st) => tour.steps.indexOf(st))
}

/** The entries for `tours` in this window's context, in the registry's
 *  order. `build` is the registry's lookup (tests pass their own). `live`
 *  is the tour running in this window (`liveTourCount`): its row reads the
 *  callout's own count while it runs. */
export function tourEntries(
  tours: readonly TourProgress[],
  ctx: TourContext,
  build: (id: string) => Tour | null = tourById,
  live: LiveTourCount | null = null,
): TourEntry[] {
  const out: TourEntry[] = []
  for (const id of TOUR_IDS) {
    const p = tours.find((t) => t.id === id)
    if (!p || !p.available) continue
    const tour = build(id)
    if (!tour) continue
    const steps = shown(tour, ctx)
    if (steps.length === 0) continue
    let state: TourEntryState
    if (live && live.id === id) {
      out.push({ id, state: { kind: 'partway', n: live.n, of: live.of }, of: live.of })
      continue
    }
    if (tourPartway(p)) {
      // The runner resumes at the first shown step at or after the kept one.
      const at = steps.findIndex((i) => i >= p.step)
      state = { kind: 'partway', n: (at < 0 ? 0 : at) + 1, of: steps.length }
    } else {
      state = p.finished ? { kind: 'done' } : { kind: 'new' }
    }
    out.push({ id, state, of: steps.length })
  }
  return out
}

/** Any tour the daemon offers that this app could draw (before the
 *  window's context is read). */
function anyCandidate(tours: readonly TourProgress[]): boolean {
  return tours.some((t) => t.available && tourById(t.id) !== null)
}

/** The tours to offer in this window, live: the status's `tours` as the
 *  store has them (`first_run_changed` refreshes it), counted against this
 *  window's context. Empty while the context is read, and when none is
 *  offered or tours are off (then no context is read at all). */
export function useTourEntries(): TourEntry[] {
  const tours = useWindowTours()
  const on = useToursOn()
  const wanted = on && anyCandidate(tours)
  // The live run's count, as one string so the selector stays stable.
  const liveKey = useTourRunner((s) => {
    const c = liveTourCount(s)
    return c ? `${c.id}\u0000${c.n}\u0000${c.of}` : ''
  })
  const [ctx, setCtx] = useState<TourContext | null>(null)
  useEffect(() => {
    if (!wanted || ctx) return
    let live = true
    readTourContext().then(
      (c) => {
        if (live) setCtx(c)
      },
      () => {},
    )
    return () => {
      live = false
    }
  }, [wanted, ctx])
  return useMemo(() => {
    if (!ctx || !wanted) return []
    const [id, n, of] = liveKey ? liveKey.split('\u0000') : []
    const live = id ? { id, n: Number(n), of: Number(of) } : null
    return tourEntries(tours, ctx, tourById, live)
  }, [tours, ctx, wanted, liveKey])
}
