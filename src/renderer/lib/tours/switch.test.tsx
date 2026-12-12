// @vitest-environment jsdom
//
// The Guided tours switch: off until a person turns it on, kept on this
// computer, heard by every window at once. Off, nothing starts (a tour, a
// guide, a progress read) and nothing is asked of the server; turned off
// during a tour it stops as Stop tour does, leaves nothing on screen, gives
// focus back and keeps the person's place.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ contextReads: 0 }))
vi.mock('./context', () => ({
  readTourContext: async () => {
    h.contextReads += 1
    return { role: 'owner', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }
  },
}))
vi.mock('./registry', () => {
  const tour = {
    id: 'tour_app',
    steps: [
      { id: 'a', target: 'a', copy: 'One. More.', advance: 'next' },
      { id: 'b', target: 'b', copy: 'Two. More.', advance: 'next' },
    ],
  }
  return { TOUR_IDS: ['tour_app'], tourById: (id: string) => (id === 'tour_app' ? tour : null) }
})
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import { act } from 'react'
import { cleanup, render, screen } from '@testing-library/react'
import TourLayer from '@/components/Tour/TourLayer'
import { TourBox } from '@/components/Tour/TourBox'
import { primaryScope } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore, windowTour } from '@/stores/first-run'
import { beginTour } from './begin'
import { startPhoneGuide } from './guide-phone'
import { startTunnelGuide } from './guide-tunnel'
import { startGuideWhenReady } from './guides'
import { __resetTourRunnerForTests, __setTourDepsForTests, loadTourProgress, nextStep, startTour, useTourRunner } from './runner'
import { TOURS_SWITCH_KEY, toursOn } from './switch'
import { tourById } from './registry'
import type { TourClient } from './tour-client'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const calls: string[] = []
const client: TourClient = {
  load: async () => (calls.push('load'), null),
  progress: async (t, s) => (calls.push(`progress ${t} ${s}`), null),
  finish: async (t) => (calls.push(`finish ${t}`), null),
  stop: async (t, s) => (calls.push(`stop ${t} ${s}`), null),
}

function anchor(id: string): HTMLElement {
  const el = document.createElement('button')
  el.setAttribute('data-tour', id)
  el.getBoundingClientRect = () => ({ left: 100, top: 100, width: 40, height: 20, right: 140, bottom: 120, x: 100, y: 100, toJSON: () => ({}) }) as DOMRect
  document.body.appendChild(el)
  return el
}

/** Another window of this computer moved the switch. */
function otherWindow(on: boolean): void {
  if (on) localStorage.setItem(TOURS_SWITCH_KEY, '1')
  else localStorage.removeItem(TOURS_SWITCH_KEY)
  window.dispatchEvent(new StorageEvent('storage', { key: TOURS_SWITCH_KEY }))
}

const left = (): number => document.querySelectorAll('[data-tour-layer]').length

beforeEach(() => {
  localStorage.clear()
  calls.length = 0
  h.contextReads = 0
  useFirstRunStore.setState({
    entries: { [primaryScope().id]: { doc: parseFirstRunDoc({ tours: [{ id: 'tour_app', available: true, step: 0, finished: false }] }), error: null } },
  })
  __setTourDepsForTests({ client, zenShown: () => false })
})

afterEach(() => {
  act(() => __resetTourRunnerForTests())
  cleanup()
  resetFirstRunForTests()
  document.body.innerHTML = ''
})

describe('off', () => {
  it('is the default, and how it is kept', () => {
    expect(toursOn()).toBe(false)
    setLocalFlag(TOURS_SWITCH_KEY, true)
    expect(toursOn()).toBe(true)
    expect(localStorage.getItem(TOURS_SWITCH_KEY)).toBe('1')
    setLocalFlag(TOURS_SWITCH_KEY, false)
    expect(localStorage.getItem(TOURS_SWITCH_KEY)).toBeNull()
  })

  it('no tour, guide or progress read starts, and nothing is asked', async () => {
    anchor('a')
    for (const id of ['tunnel-sign-in', 'phone-pair']) anchor(id)
    expect(await beginTour('tour_app')).toBe(false)
    expect(await startTunnelGuide()).toBe(false)
    expect(await startPhoneGuide()).toBe(false)
    await startTour(tourById('tour_app')!)
    await loadTourProgress()
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls).toEqual([])
    expect(h.contextReads).toBe(0)
  })

  it('a guide waiting for its page when tours go off never starts', async () => {
    setLocalFlag(TOURS_SWITCH_KEY, true)
    const started = startGuideWhenReady(() => tourById('tour_app')!, ['[data-tour="a"]'])
    setLocalFlag(TOURS_SWITCH_KEY, false)
    anchor('a')
    expect(await started).toBe(false)
    expect(useTourRunner.getState().tour).toBeNull()
  })

  it('the layer mounts nothing and listens to no key', () => {
    // React's own first-root listeners, before the count.
    render(<p />)
    const add = vi.spyOn(window, 'addEventListener')
    const addDoc = vi.spyOn(document, 'addEventListener')
    render(<TourLayer />)
    // Only the switch itself (another window's change).
    expect([...new Set([...add.mock.calls, ...addDoc.mock.calls].map((c) => c[0]))]).toEqual(['storage'])
    expect(left()).toBe(0)
    add.mockRestore()
    addDoc.mockRestore()
  })

  it('a box made for a ring is drawn only while tours are on, live', () => {
    const { container } = render(
      <TourBox data-tour="x" className="c">
        <p>row</p>
      </TourBox>,
    )
    expect(container.innerHTML).toBe('<p>row</p>')
    act(() => setLocalFlag(TOURS_SWITCH_KEY, true))
    expect(container.innerHTML).toBe('<div class="c" data-tour="x"><p>row</p></div>')
    act(() => otherWindow(false))
    expect(container.innerHTML).toBe('<p>row</p>')
  })
})

describe('turned off during a tour', () => {
  it.each([
    ['in this window', () => setLocalFlag(TOURS_SWITCH_KEY, false)],
    ['in another window', () => otherWindow(false)],
  ])('%s: stops as Stop tour, leaves nothing drawn, gives focus back, keeps the place', async (_where, turnOff) => {
    setLocalFlag(TOURS_SWITCH_KEY, true)
    const was = anchor('was')
    was.focus()
    anchor('a')
    anchor('b')
    render(<TourLayer />)
    await act(async () => {
      await beginTour('tour_app')
    })
    act(() => nextStep())
    expect(screen.getByTestId('tour-count').textContent).toBe('2 of 2')
    expect(screen.getByTestId('tour-callout').contains(document.activeElement)).toBe(true)
    calls.length = 0
    act(() => turnOff())
    expect(useTourRunner.getState().tour).toBeNull()
    expect(left()).toBe(0)
    expect(document.activeElement).toBe(was)
    expect(calls).toEqual(['stop tour_app 1'])
    expect(windowTour('tour_app')).toMatchObject({ step: 1, finished: false })
    expect(windowTour('tour_app')?.stoppedAt).toBeGreaterThan(0)

    // On again: nothing draws by itself, and the tour resumes where it was.
    act(() => setLocalFlag(TOURS_SWITCH_KEY, true))
    expect(left()).toBe(0)
    await act(async () => {
      await beginTour('tour_app')
    })
    expect(screen.getByTestId('tour-count').textContent).toBe('2 of 2')
  })
})
