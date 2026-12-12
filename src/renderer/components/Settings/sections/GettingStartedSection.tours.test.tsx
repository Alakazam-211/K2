// @vitest-environment jsdom
//
// Settings → Getting started → Tours: the tours the daemon offers this
// person, for every role that reaches the page (Owner, Admin, Member),
// whether or not the setup list is on, each with Start, Resume (Step N of
// M) or Take it again. Starting one closes Settings first, then begins the
// tour. The daemon is mocked at daemon-cli; the tours are fakes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
  log: [] as string[],
  role: 'owner' as string,
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})

vi.mock('@/stores/session-events', () => {
  const none = () => () => {}
  return {
    onFirstRunChanged: none,
    onLlmAccountsChanged: none,
    onProjectsChanged: none,
    onTunnelStatusChanged: none,
    onTunnelIdentityChanged: none,
    onPairCodeChanged: none,
    onAppHello: none,
  }
})
vi.mock('@/lib/open-workspace-thread', () => ({ openWorkspaceThread: () => {} }))
vi.mock('@/stores/kessel-sheet', () => ({ openKesselSheet: () => {} }))
vi.mock('@/lib/tours/context', () => ({
  readTourContext: async () => ({ role: h.role, web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }),
}))
vi.mock('@/lib/tours/registry', () => {
  const step = (id: string, extra: object = {}) => ({ id, target: id, copy: `${id}.`, advance: 'next', ...extra })
  const tours: Record<string, unknown> = {
    // One step is the owner's only, so the count differs by role.
    tour_app: { id: 'tour_app', steps: [step('a'), step('b', { when: (c: { role: string }) => c.role === 'owner' }), step('c')] },
    tour_workspace: { id: 'tour_workspace', steps: [step('w1'), step('w2'), step('w3'), step('w4')] },
    tour_make_agent: { id: 'tour_make_agent', steps: [step('m1'), step('m2')] },
  }
  return {
    TOUR_IDS: ['tour_app', 'tour_workspace', 'tour_make_agent'],
    isTourId: (id: string) => id in tours,
    tourById: (id: string) => tours[id] ?? null,
  }
})
vi.mock('@/lib/tours/begin', () => ({
  beginTour: async (id: string) => {
    h.log.push(`begin ${id}`)
    return true
  },
}))

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { resetFirstRunForTests } from '@/stores/first-run'
import { useSettingsStore } from '@/stores/settings'
import { GETTING_STARTED_COPY, GETTING_STARTED_MANIFEST, GettingStartedSection, tourActionText } from './GettingStartedSection'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const TOURS = [
  { id: 'tour_app', available: true, step: 2, finished: false, startedAt: 100, stoppedAt: 200 },
  { id: 'tour_workspace', available: true, step: 0, finished: false },
  { id: 'tour_make_agent', available: true, step: 0, finished: true, startedAt: 50 },
]

let current: Record<string, unknown> = {}

function status(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    enabled: true,
    hidden: false,
    finished: false,
    rows: [{ id: 'llm_sign_in', state: 'todo', opens: 'llm_sign_in' }],
    kesselFirstRun: false,
    kesselSeat: { exists: false },
    tours: TOURS,
    ...over,
  }
}

beforeEach(() => {
  resetFirstRunForTests()
  h.log.length = 0
  h.role = 'owner'
  current = status()
  useSettingsStore.setState({ closeSettings: () => h.log.push('close settings') })
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'first-run/status') return current
    if (route === 'auth/whoami') return { owner: h.role === 'owner', role: h.role }
    throw new Error(`unexpected GET ${route}`)
  })
})

afterEach(() => cleanup())

const tourButton = (id: string): HTMLElement => screen.getByTestId(`getting-started-tour-${id}`)

describe('Settings → Getting started → Tours', () => {
  it.each([
    ['owner', 'Resume (Step 3 of 3)'],
    ['admin', 'Resume (Step 2 of 2)'],
    ['member', 'Resume (Step 2 of 2)'],
  ])('%s sees every tour offered, with Start, Resume or Take it again', async (role, resume) => {
    h.role = role
    render(<GettingStartedSection />)
    await waitFor(() => expect(document.querySelector('[data-settings-group="getting-started-tours"]')).not.toBeNull())
    const group = document.querySelector('[data-settings-group="getting-started-tours"]')!
    expect(group.querySelector('h3')?.textContent).toBe(GETTING_STARTED_COPY.toursHeading)
    expect([...group.querySelectorAll('[data-settings-id^="getting-started.tour."]')].map((el) => el.getAttribute('data-settings-id'))).toEqual([
      'getting-started.tour.tour_app',
      'getting-started.tour.tour_workspace',
      'getting-started.tour.tour_make_agent',
    ])
    expect(screen.getByText('Tour the app')).toBeTruthy()
    expect(screen.getByText('Thread, terminal, tabs and drawers.')).toBeTruthy()
    expect(tourButton('tour_app').textContent).toBe(resume)
    expect(tourButton('tour_workspace').textContent).toBe('Start')
    expect(tourButton('tour_make_agent').textContent).toBe('Take it again')
  })

  it('shows whether or not the setup list is on', async () => {
    current = status({ enabled: false, rows: [] })
    render(<GettingStartedSection />)
    await waitFor(() => expect(screen.queryByTestId('getting-started-tour-tour_app')).not.toBeNull())
    current = status({ finished: true })
    cleanup()
    resetFirstRunForTests()
    render(<GettingStartedSection />)
    await waitFor(() => expect(screen.queryByTestId('getting-started-tour-tour_app')).not.toBeNull())
  })

  it('nothing when no tour is offered (an older daemon, or none available)', async () => {
    current = status({ tours: undefined })
    render(<GettingStartedSection />)
    await screen.findByTestId('getting-started-restart')
    await new Promise((r) => setTimeout(r, 0))
    expect(document.querySelector('[data-settings-group="getting-started-tours"]')).toBeNull()
    cleanup()
    resetFirstRunForTests()
    current = status({ tours: TOURS.map((t) => ({ ...t, available: false })) })
    render(<GettingStartedSection />)
    await screen.findByTestId('getting-started-restart')
    await new Promise((r) => setTimeout(r, 0))
    expect(document.querySelector('[data-settings-group="getting-started-tours"]')).toBeNull()
  })

  it('starting a tour closes Settings first, then begins it', async () => {
    render(<GettingStartedSection />)
    await waitFor(() => expect(screen.queryByTestId('getting-started-tour-tour_app')).not.toBeNull())
    fireEvent.click(tourButton('tour_app'))
    fireEvent.click(tourButton('tour_make_agent'))
    expect(h.log).toEqual(['close settings', 'begin tour_app', 'close settings', 'begin tour_make_agent'])
  })

  it('the button’s words, and the search entry', () => {
    expect(tourActionText({ kind: 'new' })).toBe('Start')
    expect(tourActionText({ kind: 'partway', n: 4, of: 9 })).toBe('Resume (Step 4 of 9)')
    expect(tourActionText({ kind: 'done' })).toBe('Take it again')
    expect(GETTING_STARTED_MANIFEST.find((e) => e.id === 'getting-started.tours')?.section).toBe('getting-started')
  })
})
