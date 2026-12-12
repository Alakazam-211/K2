// The tour runner: which tour this window is showing, which step, and
// whether it's running, paused (while Zen is shown) or stopped.
//
// Per window on purpose: the window that started a tour draws it. The
// daemon keeps how far the person got (`tour-client.ts`), so another window
// or device can resume it, but it never starts drawing there by itself:
// only `startTour` draws, and nothing calls it from a status update.
//
// How far each tour got is read from, and noted ahead of the daemon into,
// the setup list's store (`stores/first-run` `tours`), the one copy the
// tours group, Settings and this runner share.
//
// A short guide on a setup row (`guide-*.ts`) runs here too, untracked: it
// has no daemon id, so no progress call is made for it.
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
import type { Tour, TourContext, TourStatus, TourStep, TourStepAction } from './types'
import { daemonTourClient, type TourClient, type TourProgress } from './tour-client'
import { mergeWindowTours, tourPartway, windowTour } from '@/stores/first-run'
import { readTourContext } from './context'
import { TOUR_LAYER_ATTR, pickTourTarget, targetStillShown } from './pick-target'
import { zenShownNow } from '@/lib/zen/zen-view'
import { useSendFeedbackStore } from '@/stores/send-feedback'
import { subscribeToursSwitch, toursOn } from './switch'

/** How long a step waits for a late target before it drops out. */
export const TARGET_WAIT_MS = 5000
/** After a step that opened a page, how long the next one waits to draw. */
export const PAGE_HOLD_MS = 1000
/** How often the runner looks (targets, conditions, Zen). */
export const TOUR_TICK_MS = 100

export interface TourRunnerDeps {
  client: TourClient
  context: () => Promise<TourContext>
  zenShown: () => boolean
  /** The feedback box is open over the app ("Tell us" opens it). */
  feedbackOpen: () => boolean
  now: () => number
}

const DEFAULT_DEPS: TourRunnerDeps = {
  client: daemonTourClient,
  context: readTourContext,
  zenShown: zenShownNow,
  feedbackOpen: () => useSendFeedbackStore.getState().open,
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
  /** The step's own surface (a menu, Help, the profile panel) is on screen:
   *  Esc is that surface's to close, not Stop tour (`stepSurface`). */
  surfaceUp: boolean
  /** Nothing is drawn for a moment, and nothing is in the way: the last
   *  step opened a page (`PAGE_HOLD_MS`). */
  holding: boolean
  /** The step's words now (`TourStep.copy` may follow what happens). */
  copy: string
  /** The callout shows Next (Done on the last step). */
  primary: boolean
  /** The button the step offers now. */
  action: TourStepAction | null
  /** What else the hole takes in now (`TourStep.also`). */
  also: string | null
  /** The step rings what the step before it ringed: someone typing in there
   *  keeps the focus. */
  sameTarget: boolean
}

const IDLE: Omit<TourRunnerState, 'stepKey'> = {
  tour: null,
  steps: [],
  index: 0,
  status: 'stopped',
  phase: 'seeking',
  target: null,
  surfaceUp: false,
  holding: false,
  copy: '',
  primary: false,
  action: null,
  also: null,
  sameTarget: false,
}

export const useTourRunner = create<TourRunnerState>(() => ({ ...IDLE, stepKey: 0 }))

const get = useTourRunner.getState
const set = useTourRunner.setState

// The running tour's machinery (not state anyone draws).
let timer: ReturnType<typeof setInterval> | null = null
let offSwitch: (() => void) | null = null
let seekStartedAt = 0
/** When the moment before this step draws is over. */
let holdUntil = 0
/** An `appearsThenGone` step's element has appeared. */
let appeared = false
/** Some step of this run was drawn. */
let shownAny = false
/** Where focus was when the tour started; it goes back there at the end
 *  when focus is still in the tour's callout (not when the last click took
 *  the person somewhere new). */
let focusBefore: Element | null = null
/** The running tour reports its progress to the daemon (false for a row
 *  guide, which has no daemon id). */
let tracked = true
/** Bumped by every start and stop: a start still reading its context when
 *  another begins (or the tour stops) lands nowhere. */
let generation = 0
/** Ends what the running tour listens to (`Tour.run`). */
let offRun: (() => void) | null = null
/** The running tour was finished already, on the step it is still on. */
let completed = false
/** Paused because the person is away (`Tour.away`), not for Zen. */
let wasAway = false

/** The current step, or null. */
export function currentTourStep(s: TourRunnerState = get()): TourStep | null {
  return s.tour ? (s.steps[s.index] ?? null) : null
}

/** The step's own number (what the daemon keeps): `num`, or its index in
 *  the tour's full definition where it has none. */
export function stepNumber(tour: Tour, step: TourStep | null): number {
  if (!step) return 0
  return step.num ?? Math.max(0, tour.steps.indexOf(step))
}

/** Where a tour left at step `kept` goes on, among the steps this window
 *  shows: the first with that number or a higher one; past them all, the
 *  last. */
export function resumeIndex(tour: Tour, steps: readonly TourStep[], kept: number): number {
  const at = steps.findIndex((st) => stepNumber(tour, st) >= kept)
  return at < 0 ? Math.max(0, steps.length - 1) : at
}

function mergeProgress(list: TourProgress[] | null): void {
  if (list) mergeWindowTours(list)
}

const nowSeconds = (): number => Math.floor(deps.now() / 1000)

/** Note progress in this window ahead of the daemon's answer, as the
 *  daemon will keep it. Untracked guides note nothing. */
function noteLocal(id: string, patch: Partial<TourProgress>): void {
  if (!tracked) return
  const prev = windowTour(id) ?? { id, available: true, step: 0, finished: false }
  const next: TourProgress = { ...prev, ...patch }
  for (const k of ['startedAt', 'stoppedAt'] as const) if (next[k] === undefined) delete next[k]
  mergeWindowTours([next])
}

function safeWhen(step: TourStep, ctx: TourContext): boolean {
  if (!step.when) return true
  try {
    return step.when(ctx)
  } catch {
    return false
  }
}

/** The steps of `tour` this window shows in `ctx` (`when` applied): what
 *  a start draws, and what the tours group counts when no run is live. */
export function shownSteps(tour: Tour, ctx: TourContext): TourStep[] {
  return tour.steps.filter((st) => safeWhen(st, ctx))
}

/** The tour running (or paused under Zen) in this window, as its callout
 *  counts it: `n of of`, among the steps the run still has. Null when
 *  none runs. A row for this tour reads this while it's live, so the row
 *  and the callout never disagree (a step's `when` can read live state that
 *  has moved on since the start, and a step that dropped out counts no
 *  more). */
export interface LiveTourCount {
  id: string
  n: number
  of: number
}

export function liveTourCount(s: TourRunnerState = get()): LiveTourCount | null {
  if (!s.tour || s.status === 'stopped' || s.steps.length === 0) return null
  return { id: s.tour.id, n: Math.min(s.index, s.steps.length - 1) + 1, of: s.steps.length }
}

function onDocumentClick(e: MouseEvent): void {
  const s = get()
  const step = currentTourStep(s)
  if (s.status !== 'running' || !step || step.advance !== 'click') return
  // Before the step draws, the press still counts: the person went ahead.
  const pick = s.holding ? pickTourTarget(step.target) : null
  const target = pick?.kind === 'found' ? pick.element : s.phase === 'shown' ? s.target : null
  if (!target || !(e.target instanceof Node) || !target.contains(e.target)) return
  // Never stop the real click: move on after it has done its work.
  const key = s.stepKey
  setTimeout(() => advanceFrom(key), 0)
}

/** Tours were turned off (in any window of this computer): the tour stops
 *  as Stop tour does, so the person's place is kept. */
function onSwitch(): void {
  if (!toursOn()) stopTour()
}

function install(): void {
  uninstall()
  offSwitch = subscribeToursSwitch(onSwitch)
  timer = setInterval(tick, TOUR_TICK_MS)
  document.addEventListener('click', onDocumentClick, true)
}

function uninstall(): void {
  if (timer !== null) clearInterval(timer)
  timer = null
  offSwitch?.()
  offSwitch = null
  if (typeof document !== 'undefined') document.removeEventListener('click', onDocumentClick, true)
}

function enterStep(sameTarget = false, hold = false): void {
  seekStartedAt = deps.now()
  holdUntil = hold ? seekStartedAt + PAGE_HOLD_MS : 0
  appeared = false
  set((s) => ({ phase: 'seeking', target: null, stepKey: s.stepKey + 1, surfaceUp: false, sameTarget, holding: hold }))
  const step = currentTourStep()
  attempt(() => step?.enter?.())
  if (step) noteWords(step)
  tick()
}

/** Run one of a tour's hooks; a failure never stops the tour. */
function attempt<T>(fn: () => T): T | undefined {
  try {
    return fn()
  } catch (err) {
    if (import.meta.env.DEV) console.warn('[tours] a step’s hook failed', err)
    return undefined
  }
}

/** The step's words, its Next and its button, as they stand now. */
function noteWords(step: TourStep): void {
  const s = get()
  const copy = typeof step.copy === 'string' ? step.copy : (attempt(step.copy) ?? s.copy)
  const last = s.index + 1 >= s.steps.length
  const primary = step.primary ? attempt(step.primary) === true : step.advance === 'next' || last
  const action = step.action ? (attempt(step.action) ?? null) : null
  const also = step.also ? (attempt(step.also) ?? null) : null
  if (s.copy !== copy || s.primary !== primary || s.action?.label !== action?.label || s.also !== also) set({ copy, primary, action, also })
}

/** Moving between two steps that ring the same element. */
function ringsSame(a: TourStep | null | undefined, b: TourStep | null | undefined): boolean {
  return !!a && !!b && a.target === b.target
}

/** What the tour is for has happened: finished now (kept by the daemon),
 *  whether or not the tour stays on its step. */
function complete(tour: Tour): void {
  if (completed) return
  completed = true
  if (!tracked) return
  noteLocal(tour.id, { finished: true, step: 0, stoppedAt: undefined })
  void deps.client.finish(tour.id).then(mergeProgress)
}

/** The surface a step opens, by selector: its `opened`, else what its
 *  `appearsThenGone` waits on. Null for a step that opens nothing. */
export function stepSurface(step: TourStep): string | null {
  if (step.opened) return step.opened
  const a = step.advance
  return typeof a === 'object' && 'appearsThenGone' in a ? a.appearsThenGone : null
}

function noteSurface(step: TourStep): void {
  const sel = stepSurface(step)
  let up = false
  try {
    up = sel !== null && document.querySelector(sel) !== null
  } catch {
    up = false
  }
  if (get().surfaceUp !== up) set({ surfaceUp: up })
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
  const tour = s.tour
  attempt(() => tour.look?.())
  if (tour.done && !completed && attempt(tour.done) === true) {
    complete(tour)
    if (!tour.stayWhenDone) {
      // What they made has the window now: the focus stays with it.
      focusBefore = null
      teardown()
      return
    }
  }
  const away = tour.away !== undefined && attempt(tour.away) === true
  if (away || deps.zenShown() || deps.feedbackOpen()) {
    wasAway = away
    if (s.status === 'running') set({ status: 'paused', phase: 'seeking', target: null })
    return
  }
  if (s.status === 'paused') {
    if (wasAway && tour.stopAfterAway) {
      stopTour()
      return
    }
    set({ status: 'running' })
    enterStep()
    return
  }
  const step = currentTourStep(s)
  if (!step) return
  if (s.index > 0 && step.backWhen && attempt(step.backWhen) === true) {
    backStep()
    return
  }
  if (s.holding) {
    if (deps.now() < holdUntil) {
      if (conditionMet(step)) advanceFrom(s.stepKey)
      return
    }
    seekStartedAt = deps.now()
    set({ holding: false })
  }
  noteSurface(step)
  noteWords(step)
  if (s.phase === 'seeking') {
    const pick = pickTourTarget(step.target)
    if (pick.kind === 'found') {
      shownAny = true
      set({ phase: 'shown', target: pick.element })
      if (tracked && !completed) {
        const at = stepNumber(tour, step)
        noteLocal(tour.id, { step: at, stoppedAt: undefined, startedAt: windowTour(tour.id)?.startedAt ?? nowSeconds() })
        void deps.client.progress(tour.id, at).then(mergeProgress)
      }
      if (conditionMet(step)) advanceFrom(get().stepKey)
      return
    }
    if (deps.now() - seekStartedAt >= (step.wait ?? TARGET_WAIT_MS)) {
      if (step.required && shownAny) stopTour()
      else dropStep()
    }
    return
  }
  // Shown. The step's condition first: what it waits for may take the
  // target away with it (a sign-in form that gives way to what it unlocks).
  if (conditionMet(step)) {
    advanceFrom(s.stepKey)
    return
  }
  // Keep hold of the target (a re-render may replace it).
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
  if (!shownAny) teardown()
  else if (get().tour?.done && !completed) stopTour()
  else finishTour()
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
  const off = offRun
  offRun = null
  if (off) attempt(off)
  shownAny = false
  appeared = false
  tracked = true
  completed = false
  wasAway = false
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
    const counts = !s.tour?.done || completed || (s.tour.doneCounts !== undefined && attempt(s.tour.doneCounts) === true)
    if (counts) finishTour()
    else stopTour()
    return
  }
  set({ index: s.index + 1 })
  enterStep(ringsSame(step, s.steps[s.index + 1]), step.opensPage === true)
}

export function backStep(): void {
  const s = get()
  if (s.status !== 'running' || s.index === 0) return
  set({ index: s.index - 1 })
  enterStep(ringsSame(s.steps[s.index], s.steps[s.index - 1]))
}

/** Stop tour (or Esc): the daemon keeps the step, so the tour resumes here.
 *  One that is finished already just closes. */
export function stopTour(): void {
  const s = get()
  if (!s.tour) return
  if (completed) {
    teardown()
    return
  }
  const id = s.tour.id
  const step = stepNumber(s.tour, currentTourStep(s))
  const report = tracked
  noteLocal(id, { step, stoppedAt: nowSeconds() })
  teardown()
  if (report) void deps.client.stop(id, step).then(mergeProgress)
}

/** Done on the last step. */
export function finishTour(): void {
  const s = get()
  if (!s.tour) return
  complete(s.tour)
  teardown()
}

/** Start `tour` in this window. Resumes at the step the daemon (or this
 *  window) last kept when it was left partway, unless `step` says where; a
 *  finished tour starts again from the top. `track: false` (a row guide)
 *  makes no progress calls and notes nothing. Nothing starts while tours
 *  are off (`switch.ts`). */
export async function startTour(
  tour: Tour,
  opts: { ctx?: TourContext; step?: number; track?: boolean } = {},
): Promise<void> {
  if (!toursOn()) return
  if (get().tour) stopTour()
  const mine = ++generation
  const ctx = opts.ctx ?? (await deps.context())
  if (mine !== generation || !toursOn()) return
  const steps = shownSteps(tour, ctx)
  if (steps.length === 0) return
  tracked = opts.track !== false
  const kept = tracked ? windowTour(tour.id) : null
  const from = opts.step ?? (kept && tourPartway(kept) ? kept.step : 0)
  const index = resumeIndex(tour, steps, from)
  shownAny = false
  focusBefore = document.activeElement
  completed = false
  wasAway = false
  set({ tour, steps, index, status: 'running', phase: 'seeking', target: null })
  install()
  offRun = attempt(() => tour.run?.(steps[index])) ?? null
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

/** Read the daemon's `tours[]` again (the setup list's status read);
 *  nothing while tours are off. */
export async function loadTourProgress(): Promise<void> {
  if (!toursOn()) return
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
  set({ stepKey: 0 })
}
