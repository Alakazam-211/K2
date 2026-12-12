// @vitest-environment jsdom
//
// "Make an agent" as it runs: finished when an agent has been made, not when
// the sheet opens; the sheet is the person's; closed without an agent, the
// tour keeps its place. And the moment after a step opens a page.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

let reduced = false
vi.mock('@/hooks/useReducedMotion', () => ({ useReducedMotion: () => reduced }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import TourLayer from '@/components/Tour/TourLayer'
import { primaryScope } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { useAgentTemplatesStore } from '@/stores/agent-templates'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore, windowTour } from '@/stores/first-run'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectsStore } from '@/stores/projects'
import { requestSessionView } from '@/stores/session-view-request'
import { PAGE_HOLD_MS, __resetTourRunnerForTests, __setTourDepsForTests, currentTourStep, startTour, useTourRunner } from './runner'
import { TOURS_SWITCH_KEY } from './switch'
import { tourMakeAgent } from './tour-make-agent'
import type { TourClient } from './tour-client'
import type { Tour, TourContext } from './types'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const CTX: TourContext = { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }
const calls: string[] = []
const client: TourClient = {
  load: async () => null,
  progress: async (_t, s) => (calls.push(`at ${s}`), null),
  finish: async () => (calls.push('finish'), null),
  stop: async (_t, s) => (calls.push(`stop ${s}`), null),
}
const tick = async (ms = 100): Promise<void> => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
  })
}
function anchor(id: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = document.createElement('button')
  el.setAttribute('data-tour', id)
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v)
  el.getBoundingClientRect = () => ({ left: 100, top: 100, width: 40, height: 20, right: 140, bottom: 120, x: 100, y: 100, toJSON: () => ({}) }) as DOMRect
  document.body.appendChild(el)
  return el
}
const drawn = (): number => document.querySelectorAll('[data-testid="tour-layer"], [data-testid="tour-callout"]').length
async function begin(tour: Tour): Promise<void> {
  render(<TourLayer />)
  await act(async () => {
    await startTour(tour, { ctx: CTX })
  })
  await tick()
}

const animate = vi.fn(() => ({ finished: new Promise(() => {}), cancel: () => {} }))

beforeEach(() => {
  vi.useFakeTimers()
  reduced = false
  animate.mockClear()
  ;(Element.prototype as unknown as { animate?: unknown }).animate = animate
  localStorage.clear()
  setLocalFlag(TOURS_SWITCH_KEY, true)
  calls.length = 0
  usePageViewStore.setState({ page: 'agents' } as never)
  useAgentTemplatesStore.setState({ createOpen: false })
  useFirstRunStore.setState({
    entries: { [primaryScope().id]: { doc: parseFirstRunDoc({ tours: [{ id: 'tour_make_agent', available: true, step: 0, finished: false }] }), error: null } },
  })
  __setTourDepsForTests({ client, zenShown: () => false })
})
afterEach(() => {
  act(() => __resetTourRunnerForTests())
  cleanup()
  resetFirstRunForTests()
  document.body.innerHTML = ''
  delete (Element.prototype as unknown as { animate?: unknown }).animate
  vi.useRealTimers()
})

describe('making an agent', () => {
  const sheet = (open: boolean): void => act(() => useAgentTemplatesStore.setState({ createOpen: open }))
  const agents = (...ids: string[]): void => act(() => useProjectsStore.setState({ projects: ids.map((id) => ({ id, name: id, pinned: 0 })) as never }))
  let server: string[] = []
  async function toCreate(): Promise<void> {
    anchor('sidebar-add')
    await begin(tourMakeAgent())
    expect(currentTourStep()?.id).toBe('add')
    const menu = anchor('menu', { 'data-overflow-menu': '' })
    anchor('sidebar-add-create')
    await tick(200)
    expect(currentTourStep()?.id).toBe('create')
    expect(screen.queryByTestId('tour-next')).toBeNull()
    menu.remove()
  }

  beforeEach(() => {
    server = ['p1']
    agents('p1')
    useProjectsStore.setState({ fetchProjects: async () => agents(...server) } as never)
  })

  it('an agent made: finished when it appears in the list, with the sheet open or after it closed; nothing drawn over the sheet', async () => {
    await toCreate()
    sheet(true)
    await tick(5_000)
    expect(drawn()).toBe(0)
    expect(calls).toEqual(['at 3', 'at 4'])
    const field = anchor('new-agent')
    field.focus()
    agents('p1', 'p2')
    await tick(200)
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls).toEqual(['at 3', 'at 4', 'finish'])
    expect(windowTour('tour_make_agent')).toMatchObject({ finished: true })
    expect(document.activeElement).toBe(field)
  })

  it('slow to show: the sheet closes first, and the list read then brings it', async () => {
    await toCreate()
    sheet(true)
    await tick(500)
    server = ['p1', 'p9']
    sheet(false)
    await tick(300)
    expect(calls).toEqual(['at 3', 'at 4', 'finish'])
    expect(drawn()).toBe(0)
  })

  it('no agent made: the sheet closed leaves it partway at this step, whatever else opens', async () => {
    await toCreate()
    sheet(true)
    await tick(500)
    sheet(false)
    // Another agent's Thread opening counts for nothing.
    act(() => requestSessionView('p1', 'thread'))
    await tick(300)
    expect(useTourRunner.getState().tour).toBeNull()
    expect(drawn()).toBe(0)
    expect(calls.at(-1)).toBe('stop 4')
    expect(windowTour('tour_make_agent')).toMatchObject({ finished: false, step: 4 })
    // An agent made later, with the tour gone, is not the tour's.
    agents('p1', 'p3')
    await tick(300)
    expect(calls).not.toContain('finish')
  })

  it('an agent that was there before the step counts for nothing', async () => {
    agents('p1', 'p2')
    await toCreate()
    agents('p1', 'p2')
    sheet(true)
    await tick(300)
    expect(calls).not.toContain('finish')
  })
})

describe('the moment after a step opens a page', () => {
  const two = (over: Partial<Tour['steps'][number]> = {}): Tour => ({
    id: 'tour_make_agent',
    steps: [
      { id: 'a', target: 'a', copy: 'A. More.', advance: 'click', opensPage: true },
      { id: 'b', target: 'b', copy: 'B. More.', advance: 'click', opensPage: true, ...over },
      { id: 'c', target: 'c', copy: 'C. More.', advance: 'next' },
    ],
  })

  it('nothing is drawn or in the way for about a second, then the next step is', async () => {
    const a = anchor('a')
    anchor('b')
    anchor('c')
    await begin(two())
    expect(drawn()).toBe(2)
    fireEvent.click(a)
    await tick(50)
    expect(useTourRunner.getState()).toMatchObject({ holding: true, status: 'running' })
    expect(drawn()).toBe(0)
    expect(screen.queryByTestId('tour-ring')).toBeNull()
    // Only the dim fading out, which no press can land on.
    expect(screen.getByTestId('tour-ghost').style.pointerEvents).toBe('none')
    await tick(PAGE_HOLD_MS - 200)
    expect(drawn()).toBe(0)
    expect(calls).toEqual(['at 0'])
    await tick(400)
    expect(drawn()).toBe(2)
    expect(screen.getByTestId('tour-copy').textContent).toBe('B. More.')
    expect(calls).toEqual(['at 0', 'at 1'])
  })

  it('someone who goes ahead during it isn’t asked again', async () => {
    const a = anchor('a')
    const b = anchor('b')
    anchor('c')
    await begin(two())
    fireEvent.click(a)
    await tick(300)
    fireEvent.click(b)
    await tick(50)
    expect(currentTourStep()?.id).toBe('c')
    expect(useTourRunner.getState().holding).toBe(true)
    await tick(PAGE_HOLD_MS + 200)
    expect(screen.getByTestId('tour-copy').textContent).toBe('C. More.')
  })

  it('a late target still gets its full wait after it', async () => {
    const a = anchor('a')
    anchor('c')
    await begin(two({ wait: 1_000 }))
    fireEvent.click(a)
    await tick(PAGE_HOLD_MS + 800)
    expect(currentTourStep()?.id).toBe('b')
    anchor('b')
    await tick(200)
    expect(screen.getByTestId('tour-copy').textContent).toBe('B. More.')
  })

  it('a step that opens nothing is followed at once', async () => {
    const a = anchor('a')
    anchor('b')
    const t = two()
    t.steps[0].opensPage = false
    await begin(t)
    fireEvent.click(a)
    await tick(100)
    expect(screen.getByTestId('tour-copy').textContent).toBe('B. More.')
  })

  it('Esc during it stops the tour at the step to come', async () => {
    const a = anchor('a')
    anchor('b')
    await begin(two())
    fireEvent.click(a)
    await tick(300)
    act(() => {
      fireEvent.keyDown(document.body, { key: 'Escape' })
    })
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls.at(-1)).toBe('stop 1')
  })

  it('reduced motion: the same wait, with no fade on either side of it', async () => {
    reduced = true
    const a = anchor('a')
    anchor('b')
    await begin(two())
    animate.mockClear()
    fireEvent.click(a)
    await tick(50)
    expect(drawn()).toBe(0)
    expect(screen.queryByTestId('tour-ghost')).toBeNull()
    await tick(PAGE_HOLD_MS - 200)
    expect(drawn()).toBe(0)
    expect(animate).not.toHaveBeenCalled()
    await tick(400)
    expect(drawn()).toBe(2)
    const layer = screen.getByTestId('tour-layer')
    expect((animate.mock.contexts as unknown[]).includes(layer)).toBe(false)
  })
})
