// @vitest-environment jsdom
// beginTour, the one way into a tour: it looks the tour up, reads the
// window's context as the runner does, starts a tour from the top, resumes
// one left partway at its kept step (running that step's `before`), starts
// a finished one again, and does nothing for a tour with no steps yet. The
// entries the tours group and Settings draw: which tours, in what order,
// and "Step N of M" counted against this window's steps.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  ctx: { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false },
  contextReads: 0,
  tours: new Map<string, unknown>(),
}))

vi.mock('@/lib/zen/zen-view', () => ({ zenShownNow: () => false }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))
vi.mock('./context', () => ({
  readTourContext: async () => {
    h.contextReads += 1
    return h.ctx
  },
}))
vi.mock('./registry', () => ({
  TOUR_IDS: ['tour_app', 'tour_workspace', 'tour_make_agent'],
  isTourId: (id: string) => ['tour_app', 'tour_workspace', 'tour_make_agent'].includes(id),
  tourById: (id: string) => h.tours.get(id) ?? null,
}))

import { beginTour } from './begin'
import { tourEntries } from './entries'
import { __resetTourRunnerForTests, __setTourDepsForTests, currentTourStep, liveTourCount, useTourRunner } from './runner'
import type { Tour, TourContext } from './types'
import type { TourClient } from './tour-client'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore } from '@/stores/first-run'
import { primaryScope } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { TOURS_SWITCH_KEY } from './switch'

function anchor(id: string): HTMLElement {
  const el = document.createElement('button')
  el.setAttribute('data-tour', id)
  document.body.appendChild(el)
  return el
}

function seedTours(tours: unknown[]): void {
  useFirstRunStore.setState({ entries: { [primaryScope().id]: { doc: parseFirstRunDoc({ tours }), error: null } } })
}

const calls: string[] = []
const client: TourClient = {
  load: async () => null,
  progress: async (t, s) => {
    calls.push(`progress ${t} ${s}`)
    return null
  },
  finish: async (t) => {
    calls.push(`finish ${t}`)
    return null
  },
  stop: async (t, s) => {
    calls.push(`stop ${t} ${s}`)
    return null
  },
}

const onBarOnly = (ctx: TourContext): boolean => ctx.homeServerNav
let before: ReturnType<typeof vi.fn>
function appTour(): Tour {
  return {
    id: 'tour_app',
    steps: [
      { id: 'a', target: 'a', copy: 'A.', advance: 'next' },
      { id: 'b', target: 'b', copy: 'B.', advance: 'next', when: (c) => c.role === 'owner' },
      { id: 'c', target: 'c', copy: 'C.', advance: 'next', before },
      { id: 'd', target: 'd', copy: 'D.', advance: 'next', when: onBarOnly },
    ],
  }
}

beforeEach(() => {
  setLocalFlag(TOURS_SWITCH_KEY, true)
  vi.useFakeTimers()
  calls.length = 0
  h.contextReads = 0
  h.ctx = { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }
  before = vi.fn()
  h.tours = new Map([['tour_app', appTour()]])
  __setTourDepsForTests({ client, zenShown: () => false })
  for (const id of ['a', 'b', 'c', 'd']) anchor(id)
})

afterEach(() => {
  __resetTourRunnerForTests()
  resetFirstRunForTests()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

const stepId = (): string | null => currentTourStep()?.id ?? null

describe('beginTour', () => {
  it('starts a tour not taken yet from its first step, with the window’s context', async () => {
    seedTours([{ id: 'tour_app', available: true, step: 0, finished: false }])
    expect(await beginTour('tour_app')).toBe(true)
    expect(h.contextReads).toBe(1)
    expect(useTourRunner.getState().status).toBe('running')
    // `b` is the owner's: left out for a member.
    expect(useTourRunner.getState().steps.map((s) => s.id)).toEqual(['a', 'c', 'd'])
    expect(stepId()).toBe('a')
    expect(before).not.toHaveBeenCalled()
    expect(calls).toEqual(['progress tour_app 0'])
  })

  it('resumes a tour stopped partway at the kept step, running that step’s before', async () => {
    seedTours([{ id: 'tour_app', available: true, step: 2, finished: false, startedAt: 10, stoppedAt: 20 }])
    await beginTour('tour_app')
    expect(stepId()).toBe('c')
    expect(before).toHaveBeenCalledTimes(1)
    expect(calls).toEqual(['progress tour_app 2'])
  })

  it('a kept step this window leaves out resumes at the next one it shows', async () => {
    seedTours([{ id: 'tour_app', available: true, step: 1, finished: false, startedAt: 10, stoppedAt: 20 }])
    await beginTour('tour_app')
    expect(stepId()).toBe('c')
  })

  it('a finished tour starts again from the top', async () => {
    seedTours([{ id: 'tour_app', available: true, step: 0, finished: true, startedAt: 10 }])
    await beginTour('tour_app')
    expect(stepId()).toBe('a')
    expect(before).not.toHaveBeenCalled()
  })

  it('a finished tour stopped partway on a second run resumes there', async () => {
    seedTours([{ id: 'tour_app', available: true, step: 3, finished: true, startedAt: 10, stoppedAt: 30 }])
    await beginTour('tour_app')
    expect(stepId()).toBe('d')
  })

  it('the window’s one-server shape comes from its context', async () => {
    const shaped: Tour = {
      id: 'tour_app',
      steps: [
        { id: 'one', target: 'a', copy: 'One.', advance: 'next', when: (c) => c.oneServer },
        { id: 'multi', target: 'b', copy: 'Multi.', advance: 'next', when: (c) => !c.oneServer },
      ],
    }
    h.tours.set('tour_app', shaped)
    await beginTour('tour_app')
    expect(useTourRunner.getState().steps.map((s) => s.id)).toEqual(['one'])
    __resetTourRunnerForTests()
    __setTourDepsForTests({ client, zenShown: () => false })
    h.ctx = { ...h.ctx, oneServer: false }
    await beginTour('tour_app')
    expect(useTourRunner.getState().steps.map((s) => s.id)).toEqual(['multi'])
  })

  it('does nothing for a tour with no steps yet, or an id it doesn’t know', async () => {
    expect(await beginTour('tour_workspace')).toBe(false)
    expect(await beginTour('tour_unknown')).toBe(false)
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(h.contextReads).toBe(0)
  })
})

describe('another window', () => {
  it('a status update with a tour in progress never starts drawing it here', async () => {
    // This window hears first_run_changed: the store takes the new answer.
    seedTours([{ id: 'tour_app', available: true, step: 2, finished: false, startedAt: 10 }])
    await vi.advanceTimersByTimeAsync(500)
    expect(useTourRunner.getState().tour).toBeNull()
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(calls).toEqual([])
  })
})

describe('tourEntries', () => {
  const CTX = { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false } as const

  it('lists available tours this app has steps for, in the registry’s order', () => {
    h.tours.set('tour_make_agent', { id: 'tour_make_agent', steps: [{ id: 'x', target: 'x', copy: 'X.', advance: 'next' }] })
    const entries = tourEntries(
      [
        { id: 'tour_make_agent', available: true, step: 0, finished: false },
        { id: 'tour_workspace', available: true, step: 0, finished: false },
        { id: 'tour_app', available: true, step: 0, finished: false },
        { id: 'tour_new_kind', available: true, step: 0, finished: false },
      ],
      CTX,
      (id) => (h.tours.get(id) as Tour | undefined) ?? null,
    )
    expect(entries.map((e) => e.id)).toEqual(['tour_app', 'tour_make_agent'])
  })

  it('leaves out a tour the daemon doesn’t offer, or one with no step for this window', () => {
    const build = (id: string): Tour | null => (h.tours.get(id) as Tour | undefined) ?? null
    expect(tourEntries([{ id: 'tour_app', available: false, step: 0, finished: false }], CTX, build)).toEqual([])
    h.tours.set('tour_app', { id: 'tour_app', steps: [{ id: 'd', target: 'd', copy: 'D.', advance: 'next', when: onBarOnly }] })
    expect(tourEntries([{ id: 'tour_app', available: true, step: 0, finished: false }], { ...CTX, homeServerNav: false }, build)).toEqual([])
  })

  it('new, Step N of M (M is this window’s steps), and done', () => {
    const build = (id: string): Tour | null => (h.tours.get(id) as Tour | undefined) ?? null
    const one = (p: Record<string, unknown>, ctx: TourContext = CTX) =>
      tourEntries([{ id: 'tour_app', available: true, step: 0, finished: false, ...p }], ctx, build)[0]
    expect(one({}).state).toEqual({ kind: 'new' })
    expect(one({ step: 2, startedAt: 1, stoppedAt: 2 }).state).toEqual({ kind: 'partway', n: 2, of: 3 })
    expect(one({ step: 2, startedAt: 1, stoppedAt: 2 }, { ...CTX, role: 'owner' }).state).toEqual({ kind: 'partway', n: 3, of: 4 })
    expect(one({ step: 0, startedAt: 1 }).state).toEqual({ kind: 'partway', n: 1, of: 3 })
    expect(one({ finished: true, startedAt: 1 }).state).toEqual({ kind: 'done' })
    expect(one({}).of).toBe(3)
  })

  it('a live run’s row reads the callout’s count, even when a step’s live `when` has moved on', async () => {
    // As the workspace tour's "open Agents" step: shown when the run
    // starts off the page, false once the person is there.
    let onAgents = false
    h.tours.set('tour_workspace', {
      id: 'tour_workspace',
      steps: [
        { id: 'to-agents', target: 'to-agents', copy: 'A.', advance: 'click', when: () => !onAgents },
        { id: 'row', target: 'row', copy: 'B.', advance: 'next' },
        { id: 'c', target: 'c', copy: 'C.', advance: 'next' },
      ],
    })
    anchor('to-agents')
    anchor('row')
    seedTours([{ id: 'tour_workspace', available: true, step: 0, finished: false }])
    await beginTour('tour_workspace')
    useTourRunner.setState({ index: 1 })
    onAgents = true
    const build = (id: string): Tour | null => (h.tours.get(id) as Tour | undefined) ?? null
    const progress = [{ id: 'tour_workspace', available: true, step: 1, finished: false, startedAt: 1 }]
    // Counted afresh, the row would say 1 of 2; the callout says 2 of 3.
    expect(tourEntries(progress, CTX, build)[0].state).toEqual({ kind: 'partway', n: 1, of: 2 })
    const live = liveTourCount()
    const s = useTourRunner.getState()
    expect(live).toEqual({ id: 'tour_workspace', n: s.index + 1, of: s.steps.length })
    expect(tourEntries(progress, CTX, build, live)[0]).toEqual({ id: 'tour_workspace', state: { kind: 'partway', n: 2, of: 3 }, of: 3 })
    // Another tour's row is not touched by this run.
    expect(tourEntries(progress, CTX, build, { id: 'tour_app', n: 5, of: 9 })[0].state).toEqual({ kind: 'partway', n: 1, of: 2 })
  })

  it('no live count once the run stops', async () => {
    h.tours.set('tour_app', { id: 'tour_app', steps: [{ id: 'a', target: 'a', copy: 'A.', advance: 'next' }] })
    anchor('a')
    seedTours([{ id: 'tour_app', available: true, step: 0, finished: false }])
    await beginTour('tour_app')
    expect(liveTourCount()).toEqual({ id: 'tour_app', n: 1, of: 1 })
    __resetTourRunnerForTests()
    expect(liveTourCount()).toBeNull()
  })
})

describe('the workspace tour’s admin-agent step: the row and the callout agree', () => {
  async function counts(leadAdminAgent: boolean): Promise<{ row: number; live: number; ids: string[] }> {
    const { tourWorkspace } = await import('./tour-workspace')
    const tour = tourWorkspace()
    h.tours.set('tour_workspace', tour)
    for (const st of tour.steps) if (!document.querySelector(`[data-tour="${st.target}"]`)) anchor(st.target)
    h.ctx = { ...h.ctx, role: 'owner', leadAdminAgent }
    const progress = [{ id: 'tour_workspace', available: true, step: 0, finished: false }]
    seedTours(progress)
    const build = (id: string): Tour | null => (h.tours.get(id) as Tour | undefined) ?? null
    const row = tourEntries(progress, h.ctx as TourContext, build)[0].of
    await beginTour('tour_workspace')
    const live = liveTourCount()
    const ids = useTourRunner.getState().steps.map((s) => s.id)
    __resetTourRunnerForTests()
    return { row, live: live?.of ?? -1, ids }
  }

  it('with and without the step, the row’s count is the runner’s step list', async () => {
    const without = await counts(false)
    const withStep = await counts(true)
    expect(without.row).toBe(without.live)
    expect(withStep.row).toBe(withStep.live)
    expect(withStep.live).toBe(without.live + 1)
    expect(without.ids).not.toContain('admin-agent')
    expect(withStep.ids.slice(withStep.ids.indexOf('permissions'), withStep.ids.indexOf('permissions') + 3)).toEqual([
      'permissions',
      'admin-agent',
      'settings',
    ])
  })
})
