// The tour runner: which tour this window is showing, which step, and
// whether it's running, paused (while Zen is shown) or stopped.
//
// Per window on purpose: the window that started a tour draws it. The
// daemon keeps how far the person got (`tour-client.ts`), so another window
// or device can resume it, but it never starts drawing there by itself.
//
// A step's life:
//   1. seeking: look for its `data-tour` target (`pick-target.ts`) every
//      tick, for up to TARGET_WAIT_MS (a menu still loading, a button that
//      appears once its data has loaded). Still missing: the step drops out
//      quietly and "N of M" counts one fewer. The ring never circles nothing.
//   2. shown: the overlay draws it; progress goes to the daemon; the runner
//      watches for the step's advance (a click on the target, a condition,
//      a dialog that appears then goes, or Next).
// Steps whose `when` is false for this window are left out at the start.

import { create } from 'zustand'
import type { Tour, TourContext, TourStatus, TourStep } from './types'
import { daemonTourClient, type TourClient, type TourProgress } from './tour-client'
import { readTourContext } from './context'
import { TOUR_LAYER_ATTR, pickTourTarget, targetStillShown } from './pick-target'
import { zenShownNow } from '@/lib/zen/zen-view'

/** How long a step waits for a late target before it drops out. */
export const TARGET_WAIT_MS = 5000
/** How often the runner looks (targets, conditions, Zen). */
export const TOUR_TICK_MS = 100

export interface TourRunnerDeps {
  client: TourClient
  context: () => Promise<TourContext>
  zenShown: () => boolean
  now: () => number
}

const DEFAULT_DEPS: TourRunnerDeps = {
  client: daemonTourClient,
  context: readTourContext,
  zenShown: zenShownNow,
  now: () => Date.now(),
}

let deps: TourRunnerDeps = DEFAULT_DEPS

export interface TourRunnerState {
  tour: Tour | null
  /** The steps this window shows: `when` applied, dropped ones removed. */
  steps: TourStep[]
  /** Index into `steps`. */
  index: number
  status: TourStatus
  /** Looking for the target, or drawn around it. */
  phase: 'seeking' | 'shown'
  target: HTMLElement | null
  /** Bumped each time a step opens (the overlay's arrival motion). */
  stepKey: number
  /** The daemon's `tours[]`, by id, as last heard (or as this window left it). */
  progress: Record<string, TourProgress>
}

const IDLE: Omit<TourRunnerState, 'progress' | 'stepKey'> = {
  tour: null,
  steps: [],
  index: 0,
  status: 'stopped',
  phase: 'seeking',
  target: null,
}

export const useTourRunner = create<TourRunnerState>(() => ({ ...IDLE, stepKey: 0, progress: {} }))

const get = useTourRunner.getState
const set = useTourRunner.setState

// The running tour's machinery (not state anyone draws).
let timer: ReturnType<typeof setInterval> | null = null
let seekStartedAt = 0
/** An `appearsThenGone` step's element has appeared. */
let appeared = false
/** Some step of this run was drawn. */
let shownAny = false
/** Where focus was when the tour started; it goes back there at the end
 *  when focus is still in the tour's callout (not when the last click took
 *  the person somewhere new). */
let focusBefore: Element | null = null
/** Bumped by every start and stop: a start still reading its context when
 *  another begins (or the tour stops) lands nowhere. */
let generation = 0

/** The current step, or null. */
export function currentTourStep(s: TourRunnerState = get()): TourStep | null {
  return s.tour ? (s.steps[s.index] ?? null) : null
}

/** The step's index in the tour's full definition (what the daemon keeps). */
function fullIndex(s: TourRunnerState, step: TourStep | null): number {
  if (!s.tour || !step) return 0
  return Math.max(0, s.tour.steps.indexOf(step))
}

function mergeProgress(list: TourProgress[] | null): void {
  if (!list) return
  const next = { ...get().progress }
  for (const t of list) next[t.id] = t
  set({ progress: next })
}

function noteLocal(id: string, patch: Partial<TourProgress>): void {
  const prev = get().progress[id] ?? { id, available: true, step: 0, finished: false }
  set({ progress: { ...get().progress, [id]: { ...prev, ...patch } } })
}

function safeWhen(step: TourStep, ctx: TourContext): boolean {
  if (!step.when) return true
  try {
    return step.when(ctx)
  } catch {
    return false
  }
}

function onDocumentClick(e: MouseEvent): void {
  const s = get()
  const step = currentTourStep(s)
  if (s.status !== 'running' || s.phase !== 'shown' || !step || step.advance !== 'click' || !s.target) return
  if (!(e.target instanceof Node) || !s.target.contains(e.target)) return
  // Never stop the real click: move on after it has done its work.
  const key = s.stepKey
  setTimeout(() => advanceFrom(key), 0)
}

function install(): void {
  uninstall()
  timer = setInterval(tick, TOUR_TICK_MS)
  document.addEventListener('click', onDocumentClick, true)
}

function uninstall(): void {
  if (timer !== null) clearInterval(timer)
  timer = null
  if (typeof document !== 'undefined') document.removeEventListener('click', onDocumentClick, true)
}

function enterStep(): void {
  seekStartedAt = deps.now()
  appeared = false
  set((s) => ({ phase: 'seeking', target: null, stepKey: s.stepKey + 1 }))
  tick()
}

function conditionMet(step: TourStep): boolean {
  const a = step.advance
  if (typeof a !== 'object') return false
  if ('until' in a) {
    try {
      return a.until()
    } catch {
      return false
    }
  }
  const present = document.querySelector(a.appearsThenGone) !== null
  if (present) {
    appeared = true
    return false
  }
  return appeared
}

/** One look: Zen, the target, the step's condition. */
export function tick(): void {
  const s = get()
  if (!s.tour || s.status === 'stopped') return
  if (deps.zenShown()) {
    if (s.status === 'running') set({ status: 'paused', phase: 'seeking', target: null })
    return
  }
  if (s.status === 'paused') {
    set({ status: 'running' })
    enterStep()
    return
  }
  const step = currentTourStep(s)
  if (!step) return
  if (s.phase === 'seeking') {
    const pick = pickTourTarget(step.target)
    if (pick.kind === 'found') {
      shownAny = true
      set({ phase: 'shown', target: pick.element })
      const tour = s.tour
      void deps.client.progress(tour.id, fullIndex(s, step)).then(mergeProgress)
      noteLocal(tour.id, { step: fullIndex(s, step), finished: false })
      if (conditionMet(step)) advanceFrom(get().stepKey)
      return
    }
    if (deps.now() - seekStartedAt >= TARGET_WAIT_MS) dropStep()
    return
  }
  // Shown: keep hold of the target (a re-render may replace it).
  if (!targetStillShown(s.target)) {
    const again = pickTourTarget(step.target)
    if (again.kind === 'found') {
      set({ target: again.element })
    } else {
      seekStartedAt = deps.now()
      set({ phase: 'seeking', target: null })
      return
    }
  }
  if (conditionMet(step)) advanceFrom(s.stepKey)
}

function dropStep(): void {
  const s = get()
  const steps = s.steps.filter((_, i) => i !== s.index)
  if (steps.length === 0 || s.index >= steps.length) {
    set({ steps, index: Math.max(0, Math.min(s.index, steps.length - 1)) })
    endRun()
    return
  }
  set({ steps })
  enterStep()
}

/** The last step is behind us: finished if anything was drawn, else the
 *  tour had nothing for this window and ends without a word. */
function endRun(): void {
  if (shownAny) finishTour()
  else teardown()
}

function restoreFocus(): void {
  const back = focusBefore
  focusBefore = null
  if (typeof document === 'undefined') return
  const now = document.activeElement
  const inTour = now === null || now === document.body || now.closest(`[${TOUR_LAYER_ATTR}]`) !== null
  if (inTour && back instanceof HTMLElement && back.isConnected && back !== document.body) back.focus({ preventScroll: true })
}

function teardown(): void {
  generation++
  restoreFocus()
  uninstall()
  shownAny = false
  appeared = false
  set({ ...IDLE })
}

function advanceFrom(key: number): void {
  const s = get()
  if (s.status !== 'running' || s.stepKey !== key) return
  nextStep()
}

/** Next (or a step's own advance): close what the step opened, move on. */
export function nextStep(): void {
  const s = get()
  const step = currentTourStep(s)
  if (!step || s.status !== 'running') return
  try {
    step.close?.()
  } catch {
    // A surface that is already gone.
  }
  if (s.index + 1 >= s.steps.length) {
    finishTour()
    return
  }
  set({ index: s.index + 1 })
  enterStep()
}

export function backStep(): void {
  const s = get()
  if (s.status !== 'running' || s.index === 0) return
  set({ index: s.index - 1 })
  enterStep()
}

/** Stop tour (or Esc): the daemon keeps the step, so the tour resumes here. */
export function stopTour(): void {
  const s = get()
  if (!s.tour) return
  const id = s.tour.id
  const step = fullIndex(s, currentTourStep(s))
  noteLocal(id, { step, finished: false })
  teardown()
  void deps.client.stop(id, step).then(mergeProgress)
}

/** Done on the last step. */
export function finishTour(): void {
  const s = get()
  if (!s.tour) return
  const id = s.tour.id
  noteLocal(id, { finished: true })
  teardown()
  void deps.client.finish(id).then(mergeProgress)
}

/** Start `tour` in this window. Resumes at the step the daemon (or this
 *  window) last kept, unless `step` says where; a finished tour starts
 *  again from the top. */
export async function startTour(tour: Tour, opts: { ctx?: TourContext; step?: number } = {}): Promise<void> {
  if (get().tour) stopTour()
  const mine = ++generation
  const ctx = opts.ctx ?? (await deps.context())
  if (mine !== generation) return
  const steps = tour.steps.filter((st) => safeWhen(st, ctx))
  if (steps.length === 0) return
  const kept = get().progress[tour.id]
  const from = opts.step ?? (kept && !kept.finished ? kept.step : 0)
  let index = steps.findIndex((st) => tour.steps.indexOf(st) >= from)
  if (index < 0) index = 0
  shownAny = false
  focusBefore = document.activeElement
  set({ tour, steps, index, status: 'running', phase: 'seeking', target: null })
  install()
  // Resuming mid-tour: put the step's context back (a first run never
  // does; the person clicks).
  if (index > 0) {
    try {
      steps[index].before?.()
    } catch {
      // The opener failed; the step waits for its target as usual.
    }
  }
  enterStep()
}

/** Read the daemon's `tours[]` (the Getting started group calls this). */
export async function loadTourProgress(): Promise<void> {
  mergeProgress(await deps.client.load())
}

/** Tests: swap the daemon client, the context, Zen or the clock. */
export function __setTourDepsForTests(patch: Partial<TourRunnerDeps>): void {
  deps = { ...deps, ...patch }
}

/** Tests: forget everything. */
export function __resetTourRunnerForTests(): void {
  teardown()
  deps = DEFAULT_DEPS
  set({ stepKey: 0, progress: {} })
}
