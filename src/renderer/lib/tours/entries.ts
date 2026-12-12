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
import { liveTourCount, resumeIndex, shownSteps, useTourRunner, type LiveTourCount } from './runner'
import type { HelloToolState } from './hello-progress'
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
  /** No AI tool can answer yet: the row says to connect one, and opens that
   *  step (`tour_hello`). */
  needsTool?: boolean
}

/** Who "Say hello to your agent" would be about, and its AI tool. */
export interface HelloRow {
  agent: boolean
  tool: HelloToolState
}

/** The entries for `tours` in this window's context, in the registry's
 *  order. `build` is the registry's lookup (tests pass their own). `live`
 *  is the tour running in this window (`liveTourCount`): its row reads the
 *  callout's own count while it runs. `hello`: the agent and its AI tool;
 *  the row for saying hello waits until that's known, and isn't there while
 *  a tool is connected and there is no agent yet. */
export function tourEntries(
  tours: readonly TourProgress[],
  ctx: TourContext,
  build: (id: string) => Tour | null = tourById,
  live: LiveTourCount | null = null,
  hello: HelloRow | null = null,
): TourEntry[] {
  const out: TourEntry[] = []
  for (const id of TOUR_IDS) {
    const p = tours.find((t) => t.id === id)
    if (!p || !p.available) continue
    const tour = build(id)
    if (!tour) continue
    const steps = shownSteps(tour, ctx)
    if (steps.length === 0) continue
    const needsTool = id === 'tour_hello' && hello?.tool === 'signed_out'
    if (id === 'tour_hello' && !needsTool && !hello?.agent) continue
    let state: TourEntryState
    if (live && live.id === id) {
      out.push({ id, state: { kind: 'partway', n: live.n, of: live.of }, of: live.of })
      continue
    }
    if (tourPartway(p)) {
      state = { kind: 'partway', n: resumeIndex(tour, steps, p.step) + 1, of: steps.length }
    } else {
      state = p.finished ? { kind: 'done' } : { kind: 'new' }
    }
    out.push({ id, state, of: steps.length, ...(needsTool ? { needsTool } : {}) })
  }
  return out
}

/** Any tour the daemon offers that this app could draw (before the
 *  window's context is read). */
function anyCandidate(tours: readonly TourProgress[]): boolean {
  return tours.some((t) => t.available && tourById(t.id) !== null)
}

/** The hello row's agent and AI tool, live; null until read, and while the
 *  row isn't wanted (then nothing is loaded or read for it). */
function useHelloRow(wanted: boolean): HelloRow | null {
  const [row, setRow] = useState<HelloRow | null>(null)
  useEffect(() => {
    if (!wanted) {
      setRow(null)
      return
    }
    let live = true
    let off: (() => void) | null = null
    void import('./hello-agent').then(async (a) => {
      if (!live) return
      const read = (): void => {
        const agent = a.helloAgent()
        const next: HelloRow = { agent: agent !== null, tool: a.helloTool(agent) }
        setRow((prev) => (prev && prev.agent === next.agent && prev.tool === next.tool ? prev : next))
      }
      const offs = [a.watchHelloLogins(), a.onHelloChange(read)]
      off = () => offs.forEach((x) => x())
      await a.readHelloLogins()
      if (live) read()
    })
    return () => {
      live = false
      off?.()
    }
  }, [wanted])
  return row
}

/** The tours to offer in this window, live: the status's `tours` as the
 *  store has them (`first_run_changed` refreshes it), counted against this
 *  window's context. Empty while the context is read, and when none is
 *  offered or tours are off (then no context is read at all). */
export function useTourEntries(): TourEntry[] {
  const tours = useWindowTours()
  const on = useToursOn()
  const wanted = on && anyCandidate(tours)
  const helloOffered = on && tours.some((t) => t.id === 'tour_hello' && t.available)
  const hello = useHelloRow(helloOffered)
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
    // The first row waits for the agent and its tool: the rest wait with it,
    // so nothing is pushed down a moment later.
    if (!ctx || !wanted || (helloOffered && !hello)) return []
    const [id, n, of] = liveKey ? liveKey.split('\u0000') : []
    const live = id ? { id, n: Number(n), of: Number(of) } : null
    return tourEntries(tours, ctx, tourById, live, hello)
  }, [tours, ctx, wanted, liveKey, hello, helloOffered])
}
