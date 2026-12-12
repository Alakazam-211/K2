// @vitest-environment jsdom
// The tour runner: steps left out by `when`, the wait for a late target and
// the quiet drop, each way a step moves on, Stop and resume at the same
// step, the progress calls, and the pause while Zen is shown.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/zen/zen-view', () => ({ zenShownNow: () => false }))
vi.mock('./context', () => ({ readTourContext: async () => ({ role: 'owner', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

import {
  TARGET_WAIT_MS,
  __resetTourRunnerForTests,
  __setTourDepsForTests,
  backStep,
  currentTourStep,
  nextStep,
  startTour,
  stepSurface,
  stopTour,
  tick,
  useTourRunner,
} from './runner'
import type { Tour, TourContext } from './types'
import type { TourClient } from './tour-client'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore, windowTour } from '@/stores/first-run'
import { primaryScope } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { TOURS_SWITCH_KEY } from './switch'

/** The window's first-run answer, carrying `tours` (the runner's one copy). */
function seedTours(tours: unknown[] = []): void {
  useFirstRunStore.setState({ entries: { [primaryScope().id]: { doc: parseFirstRunDoc({ tours }), error: null } } })
}

const CTX: TourContext = { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }

function anchor(id: string, tag = 'button'): HTMLElement {
  const el = document.createElement(tag)
  el.setAttribute('data-tour', id)
  el.textContent = id
  document.body.appendChild(el)
  return el
}

function fakeClient(): TourClient & { calls: string[] } {
  const calls: string[] = []
  return {
    calls,
    load: vi.fn(async () => null),
    progress: vi.fn(async (t: string, s: number) => {
      calls.push(`progress ${t} ${s}`)
      return null
    }),
    finish: vi.fn(async (t: string) => {
      calls.push(`finish ${t}`)
      return null
    }),
    stop: vi.fn(async (t: string, s: number) => {
      calls.push(`stop ${t} ${s}`)
      return null
    }),
  }
}

let client: ReturnType<typeof fakeClient>
let zen = false

beforeEach(() => {
  setLocalFlag(TOURS_SWITCH_KEY, true)
  vi.useFakeTimers()
  client = fakeClient()
  zen = false
  __setTourDepsForTests({ client, zenShown: () => zen, now: () => Date.now() })
  seedTours()
})

afterEach(() => {
  __resetTourRunnerForTests()
  resetFirstRunForTests()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

const state = () => useTourRunner.getState()
const stepId = () => currentTourStep()?.id ?? null

describe('starting and filtering', () => {
  it('leaves out steps whose `when` is false for this window, and counts the rest', async () => {
    anchor('a')
    anchor('c')
    const tour: Tour = {
      id: 't',
      steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next', when: (c) => c.role === 'owner' },
        { id: 'c', target: 'c', copy: 'C.', advance: 'next', when: (c) => !c.web },
        { id: 'd', target: 'd', copy: 'D.', advance: 'next', when: () => {
          throw new Error('bad')
        } },
      ],
    }
    await startTour(tour, { ctx: CTX })
    expect(state().steps.map((s) => s.id)).toEqual(['a', 'c'])
    expect(state().status).toBe('running')
    expect(state().phase).toBe('shown')
    expect(state().target?.getAttribute('data-tour')).toBe('a')
  })

  it('does nothing when no step is for this window', async () => {
    await startTour({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next', when: () => false }] }, { ctx: CTX })
    expect(state().status).toBe('stopped')
    expect(client.calls).toEqual([])
  })

  it('records each step as it shows, by its index in the full tour', async () => {
    anchor('a')
    anchor('c')
    const tour: Tour = {
      id: 't',
      steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next', when: () => false },
        { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
      ],
    }
    await startTour(tour, { ctx: CTX })
    nextStep()
    nextStep()
    expect(client.calls).toEqual(['progress t 0', 'progress t 2', 'finish t'])
    expect(state().status).toBe('stopped')
    expect(windowTour('t')?.finished).toBe(true)
  })
})

describe('a late target', () => {
  const tour: Tour = {
    id: 't',
    steps: [
      { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
      { id: 'late', target: 'late', copy: 'Late.', advance: 'next' },
      { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
    ],
  }

  it('waits for a target that appears within the wait', async () => {
    anchor('a')
    anchor('c')
    await startTour(tour, { ctx: CTX })
    nextStep()
    expect(stepId()).toBe('late')
    expect(state().phase).toBe('seeking')
    vi.advanceTimersByTime(TARGET_WAIT_MS - 500)
    anchor('late')
    vi.advanceTimersByTime(200)
    expect(state().phase).toBe('shown')
    expect(stepId()).toBe('late')
    expect(state().steps).toHaveLength(3)
  })

  it('drops a step whose target never appears, quietly, and counts one fewer', async () => {
    anchor('a')
    anchor('c')
    await startTour(tour, { ctx: CTX })
    nextStep()
    vi.advanceTimersByTime(TARGET_WAIT_MS - 200)
    expect(stepId()).toBe('late')
    expect(state().target).toBeNull()
    vi.advanceTimersByTime(400)
    expect(stepId()).toBe('c')
    expect(state().steps.map((s) => s.id)).toEqual(['a', 'c'])
    expect(state().index).toBe(1)
    expect(client.calls).not.toContain('progress t 1')
  })

  it('never shows a step around nothing: a tour whose only targets are missing ends without finishing', async () => {
    await startTour({ id: 't', steps: [{ id: 'x', target: 'x', copy: 'X.', advance: 'next' }] }, { ctx: CTX })
    expect(state().phase).toBe('seeking')
    vi.advanceTimersByTime(TARGET_WAIT_MS + 200)
    expect(state().status).toBe('stopped')
    expect(client.calls).toEqual([])
  })
})

describe('how a step moves on', () => {
  it('click: the real click happens, then the tour moves on', async () => {
    const a = anchor('a')
    anchor('b')
    const real = vi.fn()
    a.addEventListener('click', real)
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'Open A to go on.', advance: 'click' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    a.click()
    expect(real).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(1)
    expect(stepId()).toBe('b')
  })

  it('click: a click elsewhere does not move on', async () => {
    anchor('a')
    const other = anchor('other')
    await startTour({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'click' }] }, { ctx: CTX })
    other.click()
    vi.advanceTimersByTime(300)
    expect(stepId()).toBe('a')
  })

  it('next: only Next moves on', async () => {
    const a = anchor('a')
    anchor('b')
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    a.click()
    vi.advanceTimersByTime(500)
    expect(stepId()).toBe('a')
    nextStep()
    expect(stepId()).toBe('b')
  })

  it('until: moves on when the condition turns true', async () => {
    anchor('a')
    anchor('b')
    let open = false
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: { until: () => open } },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    vi.advanceTimersByTime(300)
    expect(stepId()).toBe('a')
    open = true
    vi.advanceTimersByTime(150)
    expect(stepId()).toBe('b')
  })

  it('appears then gone: waits for the dialog to open, then to close', async () => {
    anchor('a')
    anchor('b')
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'A. Close it to go on.', advance: { appearsThenGone: '[data-testid="help-explorer"]' } },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    vi.advanceTimersByTime(300)
    expect(stepId()).toBe('a')
    const dialog = document.createElement('div')
    dialog.setAttribute('data-testid', 'help-explorer')
    document.body.appendChild(dialog)
    vi.advanceTimersByTime(300)
    expect(stepId()).toBe('a')
    dialog.remove()
    vi.advanceTimersByTime(150)
    expect(stepId()).toBe('b')
  })

  it('calls the step’s close when it moves on', async () => {
    anchor('a')
    anchor('b')
    const close = vi.fn()
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next', close },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    nextStep()
    expect(close).toHaveBeenCalledTimes(1)
  })

  it('Back goes to the step before, and does nothing on the first', async () => {
    anchor('a')
    anchor('b')
    await startTour(
      { id: 't', steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ] },
      { ctx: CTX },
    )
    backStep()
    expect(stepId()).toBe('a')
    nextStep()
    backStep()
    expect(stepId()).toBe('a')
  })
})

describe('Stop and resume', () => {
  const tour: Tour = {
    id: 't',
    steps: [
      { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
      { id: 'b', target: 'b', copy: 'B.', advance: 'next', before: vi.fn() },
      { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
    ],
  }

  it('Stop keeps the step; starting again resumes there and restores its context', async () => {
    anchor('a')
    anchor('b')
    anchor('c')
    await startTour(tour, { ctx: CTX })
    nextStep()
    stopTour()
    expect(state().status).toBe('stopped')
    expect(client.calls).toContain('stop t 1')
    expect(windowTour('t')).toMatchObject({ step: 1, finished: false })
    expect(windowTour('t')?.stoppedAt).toEqual(expect.any(Number))

    await startTour(tour, { ctx: CTX })
    expect(stepId()).toBe('b')
    expect(state().index).toBe(1)
    expect(tour.steps[1].before).toHaveBeenCalledTimes(1)
  })

  it('resumes from the daemon’s step, and a finished tour starts from the top', async () => {
    anchor('a')
    anchor('b')
    anchor('c')
    seedTours([{ id: 't', available: true, step: 2, finished: false, startedAt: 5 }])
    await startTour(tour, { ctx: CTX })
    expect(stepId()).toBe('c')
    nextStep()
    expect(windowTour('t')?.finished).toBe(true)
    await startTour(tour, { ctx: CTX })
    expect(stepId()).toBe('a')
  })

  it('a step left out in this window resumes at the next one shown', async () => {
    anchor('a')
    anchor('c')
    seedTours([{ id: 't', available: true, step: 1, finished: false, startedAt: 5 }])
    await startTour({ ...tour, steps: tour.steps.map((s) => (s.id === 'b' ? { ...s, when: () => false } : s)) }, { ctx: CTX })
    expect(stepId()).toBe('c')
  })
})

describe('untracked guides and a target that goes with its condition', () => {
  it('a guide (track: false) makes no progress calls and notes nothing', async () => {
    anchor('a')
    anchor('b')
    const guide: Tour = {
      id: 'guide_x',
      steps: [
        { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      ],
    }
    await startTour(guide, { ctx: CTX, track: false })
    expect(stepId()).toBe('a')
    nextStep()
    stopTour()
    await startTour(guide, { ctx: CTX, track: false })
    nextStep()
    nextStep()
    expect(state().status).toBe('stopped')
    expect(client.calls).toEqual([])
    expect(windowTour('guide_x')).toBeNull()
  })

  it('a tracked tour after a guide reports again', async () => {
    anchor('a')
    await startTour({ id: 'g', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] }, { ctx: CTX, track: false })
    stopTour()
    await startTour({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] }, { ctx: CTX })
    expect(client.calls).toEqual(['progress t 0'])
  })

  const tracked: Tour = {
    id: 't',
    steps: [
      { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
      { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
      { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
    ],
  }
  const guide: Tour = {
    id: 'guide_x',
    steps: [
      { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
      { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
    ],
  }

  it('a guide run while a tour is stopped partway leaves that tour’s progress alone', async () => {
    anchor('a')
    anchor('b')
    anchor('c')
    await startTour(tracked, { ctx: CTX })
    nextStep()
    stopTour()
    const kept = windowTour('t')
    expect(kept).toMatchObject({ step: 1, finished: false })
    const before = [...client.calls]

    // Stopped partway, then finished.
    await startTour(guide, { ctx: CTX, track: false })
    nextStep()
    stopTour()
    await startTour(guide, { ctx: CTX, track: false })
    nextStep()
    nextStep()
    expect(state().status).toBe('stopped')
    expect(windowTour('t')).toEqual(kept)
    expect(client.calls).toEqual(before)

    // The tour still resumes where it was left.
    await startTour(tracked, { ctx: CTX })
    expect(stepId()).toBe('b')
  })

  it('a guide started while a tour runs stops that tour at its own step, and the guide notes nothing over it', async () => {
    anchor('a')
    anchor('b')
    anchor('c')
    await startTour(tracked, { ctx: CTX })
    nextStep()
    await startTour(guide, { ctx: CTX, track: false })
    expect(client.calls).toEqual(['progress t 0', 'progress t 1', 'stop t 1'])
    const kept = windowTour('t')
    expect(kept).toMatchObject({ step: 1, finished: false })
    nextStep()
    nextStep()
    expect(windowTour('t')).toEqual(kept)
    expect(client.calls).toEqual(['progress t 0', 'progress t 1', 'stop t 1'])
  })

  it('moves on when its condition comes true in the same moment its target goes', async () => {
    const form = anchor('form')
    anchor('next')
    let signedIn = false
    await startTour(
      {
        id: 't',
        steps: [
          { id: 'sign-in', target: 'form', copy: 'Sign in.', advance: { until: () => signedIn } },
          { id: 'next', target: 'next', copy: 'Next.', advance: 'next' },
        ],
      },
      { ctx: CTX },
    )
    expect(stepId()).toBe('sign-in')
    form.remove()
    signedIn = true
    vi.advanceTimersByTime(150)
    expect(stepId()).toBe('next')
    expect(state().phase).toBe('shown')
  })
})

describe('Zen', () => {
  it('pauses while Zen is shown and picks the step up again after', async () => {
    anchor('a')
    await startTour({ id: 't', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] }, { ctx: CTX })
    zen = true
    tick()
    expect(state().status).toBe('paused')
    expect(state().target).toBeNull()
    // The wait doesn't run out while paused.
    vi.advanceTimersByTime(TARGET_WAIT_MS * 2)
    expect(state().status).toBe('paused')
    zen = false
    vi.advanceTimersByTime(150)
    expect(state().status).toBe('running')
    expect(state().phase).toBe('shown')
    expect(stepId()).toBe('a')
  })
})

describe('the step’s own surface', () => {
  it('is its `opened`, else what its appearsThenGone waits on, else none', () => {
    expect(stepSurface({ id: 'a', target: 'a', copy: 'A.', advance: 'next', opened: '#m' })).toBe('#m')
    expect(stepSurface({ id: 'a', target: 'a', copy: 'A.', advance: { appearsThenGone: '#h' } })).toBe('#h')
    expect(stepSurface({ id: 'a', target: 'a', copy: 'A.', advance: 'click' })).toBeNull()
  })

  it('surfaceUp follows it on screen, and a new step starts without it', async () => {
    anchor('a')
    anchor('b')
    await startTour(
      {
        id: 't',
        steps: [
          { id: 'a', target: 'a', copy: 'A.', advance: 'next', opened: '[data-testid="menu"]' },
          { id: 'b', target: 'b', copy: 'B.', advance: 'next' },
        ],
      },
      { ctx: CTX },
    )
    expect(state().surfaceUp).toBe(false)
    const menu = document.createElement('div')
    menu.setAttribute('data-testid', 'menu')
    document.body.appendChild(menu)
    tick()
    expect(state().surfaceUp).toBe(true)
    nextStep()
    expect(stepId()).toBe('b')
    expect(state().surfaceUp).toBe(false)
    tick()
    expect(state().surfaceUp).toBe(false)
  })
})
