// @vitest-environment jsdom
//
// Learn your way around: the tours group under the setup rows. Its rows and
// states (not started, Step N of M, done), that it isn't counted in "N
// left", that it shows only while the list itself does, that a tour this
// app has no steps for isn't offered, that a row starts or resumes its tour,
// and that another window only redraws its rows (it never draws the tour).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
  begin: vi.fn(async (_id: string) => true),
  contextReads: 0,
  ready: new Set<string>(['tour_app', 'tour_workspace', 'tour_make_agent']),
  handlers: new Map<string, Array<() => void>>(),
  hello: { agent: null as { id: string } | null, tool: 'unknown' as string },
  helloReads: 0,
  logins: Promise.resolve() as Promise<void>,
  helloChange: (): void => {},
}))

vi.mock('@/lib/tours/hello-agent', () => ({
  helloAgent: () => h.hello.agent,
  helloTool: () => h.hello.tool,
  readHelloLogins: async () => {
    h.helloReads += 1
    await h.logins
  },
  watchHelloLogins: () => () => {},
  onHelloChange: (cb: () => void) => {
    h.helloChange = cb
    return () => {}
  },
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})

function sub(name: string) {
  return (_scope: unknown, fn: () => void) => {
    const list = h.handlers.get(name) ?? []
    list.push(fn)
    h.handlers.set(name, list)
    return () => {
      list.splice(list.indexOf(fn), 1)
    }
  }
}

vi.mock('@/stores/session-events', () => ({
  onFirstRunChanged: sub('first_run_changed'),
  onLlmAccountsChanged: sub('llm_accounts_changed'),
  onProjectsChanged: sub('projects_changed'),
  onTunnelStatusChanged: sub('tunnel_status_changed'),
  onTunnelIdentityChanged: sub('tunnel_identity_changed'),
  onPairCodeChanged: sub('pair_code_changed'),
  onAppHello: sub('hello'),
}))

vi.mock('@/lib/first-run-openers', () => ({
  openFirstRunTarget: () => true,
  checkDevToolsAgain: async () => {},
  copyDevToolsCommand: async () => {},
}))

vi.mock('@/lib/tours/context', () => ({
  readTourContext: async () => {
    h.contextReads += 1
    return { role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }
  },
}))

// Three fake tours (the real ones are written on their own branch): the app
// tour has 3 steps here, one of them the owner's only.
vi.mock('@/lib/tours/registry', () => {
  const step = (id: string, extra: object = {}) => ({ id, target: id, copy: `${id}.`, advance: 'next', ...extra })
  const tours: Record<string, unknown> = {
    tour_hello: { id: 'tour_hello', steps: [step('h1'), step('h2'), step('h3')] },
    tour_app: { id: 'tour_app', steps: [step('a'), step('b', { when: (c: { role: string }) => c.role === 'owner' }), step('c'), step('d')] },
    tour_workspace: { id: 'tour_workspace', steps: [step('w1'), step('w2'), step('w3'), step('w4'), step('w5')] },
    tour_make_agent: { id: 'tour_make_agent', steps: [step('m1'), step('m2')] },
  }
  return {
    TOUR_IDS: ['tour_hello', 'tour_app', 'tour_workspace', 'tour_make_agent'],
    isTourId: (id: string) => id in tours,
    tourById: (id: string) => (h.ready.has(id) ? (tours[id] ?? null) : null),
  }
})

vi.mock('@/lib/tours/begin', () => ({ beginTour: (id: string) => h.begin(id) }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))
vi.mock('@/lib/zen/zen-view', () => ({ zenShownNow: () => false }))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { SetupChecklist, TOUR_ROW_COPY, TOURS_GROUP_TITLE, tourStateText } from './SetupChecklist'
import TourLayer from '@/components/Tour/TourLayer'
import { resetFirstRunForTests } from '@/stores/first-run'
import { useTourRunner } from '@/lib/tours/runner'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { TOURS_SWITCH_KEY } from '@/lib/tours/switch'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const ROWS = [
  { id: 'llm_sign_in', state: 'todo', opens: 'llm_sign_in' },
  { id: 'first_agent', state: 'done', opens: 'add_workspace' },
  { id: 'tunnel', state: 'todo', opens: 'tunnel' },
]

const TOURS = [
  { id: 'tour_app', available: true, step: 0, finished: false },
  { id: 'tour_workspace', available: true, step: 2, finished: false, startedAt: 100, stoppedAt: 200 },
  { id: 'tour_make_agent', available: true, step: 0, finished: true, startedAt: 90 },
]

function body(over: Record<string, unknown> = {}): Record<string, unknown> {
  return { enabled: true, hidden: false, finished: false, rows: ROWS, tours: TOURS, ...over }
}

let status: Record<string, unknown> = body()

function emit(name: string): void {
  for (const fn of [...(h.handlers.get(name) ?? [])]) fn()
}

async function settled(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve()
  })
}

const group = (): HTMLElement | null => document.querySelector('[data-setup-tours]')
const tourRow = (id: string): HTMLElement | null => document.querySelector(`[data-setup-tour="${id}"]`)

beforeEach(() => {
  setLocalFlag(TOURS_SWITCH_KEY, true)
  resetFirstRunForTests()
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  h.begin.mockClear()
  h.contextReads = 0
  h.helloReads = 0
  h.logins = Promise.resolve()
  h.ready = new Set(['tour_app', 'tour_workspace', 'tour_make_agent'])
  h.handlers.clear()
  status = body()
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'first-run/status') return status
    throw new Error(`unexpected GET ${route}`)
  })
})

afterEach(() => cleanup())

describe('Learn your way around', () => {
  it('draws one row per tour, in order, with its label and line, under the setup rows', async () => {
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    const g = group()!
    expect(g.getAttribute('aria-labelledby')).toBe('setup-tours-title')
    expect(document.getElementById('setup-tours-title')?.textContent).toBe(TOURS_GROUP_TITLE)
    expect(TOURS_GROUP_TITLE).toBe('Learn your way around')
    // After the setup rows, inside the same panel.
    const list = document.querySelector('[data-setup-checklist]')!
    expect(list.contains(g)).toBe(true)
    const lastSetupRow = document.querySelector('[data-setup-row="tunnel"]')!
    expect(lastSetupRow.compareDocumentPosition(g) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect([...g.querySelectorAll('[data-setup-tour]')].map((el) => el.getAttribute('data-setup-tour'))).toEqual([
      'tour_app',
      'tour_workspace',
      'tour_make_agent',
    ])
    expect(TOUR_ROW_COPY).toEqual({
      tour_hello: { label: 'Say hello to your agent', line: 'Write to it and get your first answer.' },
      tour_app: { label: 'Tour the app', line: 'What the top bar is for, by using it.' },
      tour_workspace: { label: 'Get around a workspace', line: 'Thread, terminal, tabs and drawers.' },
      tour_make_agent: { label: 'Make an agent', line: 'Where new agents come from.' },
    })
    expect(within(tourRow('tour_app')!).getByText('Tour the app')).toBeTruthy()
    expect(within(tourRow('tour_app')!).getByText('What the top bar is for, by using it.')).toBeTruthy()
  })

  it('reads not started, Step N of M (over this window’s steps) and done', async () => {
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    expect(tourRow('tour_app')!.getAttribute('data-state')).toBe('new')
    expect(within(tourRow('tour_app')!).getByText('Not started').className).toContain('sr-only')
    expect(tourRow('tour_workspace')!.getAttribute('data-state')).toBe('partway')
    expect(screen.getByTestId('setup-tour-step-tour_workspace').textContent).toBe('Step 3 of 5')
    expect(tourRow('tour_make_agent')!.getAttribute('data-state')).toBe('done')
    expect(tourRow('tour_make_agent')!.querySelector('[data-step-mark="done"]')).not.toBeNull()
    // A done row drops its line, as a done step does, and says Done to a reader.
    expect(within(tourRow('tour_make_agent')!).queryByText('Where new agents come from.')).toBeNull()
    expect(within(tourRow('tour_make_agent')!).getByText('Done').className).toContain('sr-only')
    expect(tourStateText({ kind: 'partway', n: 1, of: 2 })).toBe('Step 1 of 2')
  })

  it('isn’t counted in N left, nor in the progress bar', async () => {
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    expect(screen.getByTestId('setup-left').textContent).toBe('2 left')
    const bar = document.querySelector<HTMLElement>('[data-setup-progress]')!
    expect(bar.style.width).toBe('33%')
    cleanup()
    status = body({ tours: [] })
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    expect(screen.getByTestId('setup-left').textContent).toBe('2 left')
  })

  it('shows only while the list itself shows: not hidden, finished or switched off', async () => {
    status = body({ hidden: true })
    render(<SetupChecklist />)
    await screen.findByTestId('setup-get-started')
    expect(group()).toBeNull()
    cleanup()
    resetFirstRunForTests()
    status = body({ finished: true })
    render(<SetupChecklist />)
    await settled()
    expect(group()).toBeNull()
    cleanup()
    resetFirstRunForTests()
    status = body({ enabled: false })
    render(<SetupChecklist />)
    await settled()
    expect(group()).toBeNull()
  })

  it('leaves out a tour the daemon doesn’t offer, and one this app has no steps for', async () => {
    h.ready.delete('tour_make_agent')
    status = body({ tours: [{ ...TOURS[0], available: false }, TOURS[1], TOURS[2]] })
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    expect([...group()!.querySelectorAll('[data-setup-tour]')].map((el) => el.getAttribute('data-setup-tour'))).toEqual(['tour_workspace'])
  })

  it('no group, and no context read, when no tour is offered (an older daemon)', async () => {
    status = body({ tours: undefined })
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    await settled()
    expect(group()).toBeNull()
    expect(h.contextReads).toBe(0)
    h.ready.clear()
    cleanup()
    resetFirstRunForTests()
    status = body()
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    await settled()
    expect(group()).toBeNull()
    expect(h.contextReads).toBe(0)
  })

  it('a row starts its tour, resumes it, or takes it again; each is a button in the tab order', async () => {
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    for (const id of ['tour_app', 'tour_workspace', 'tour_make_agent']) {
      const b = screen.getByTestId(`setup-tour-${id}`)
      expect(b.tagName).toBe('BUTTON')
      expect(b.hasAttribute('disabled')).toBe(false)
      expect(b.hasAttribute('data-k2-focus')).toBe(true)
      fireEvent.click(b)
    }
    expect(h.begin.mock.calls.map((c) => c[0])).toEqual(['tour_app', 'tour_workspace', 'tour_make_agent'])
    // The setup list's own row focus on Show still goes to a setup step.
    expect(screen.getByTestId('setup-tour-tour_app').hasAttribute('data-setup-row-button')).toBe(false)
  })

  it('another window only redraws its rows: first_run_changed never starts the tour there', async () => {
    status = body({ tours: [TOURS[0]] })
    render(
      <>
        <SetupChecklist />
        <TourLayer />
      </>,
    )
    await waitFor(() => expect(tourRow('tour_app')).not.toBeNull())
    expect(tourRow('tour_app')!.getAttribute('data-state')).toBe('new')
    // The person started it in another window, which reported step 2.
    status = body({ tours: [{ ...TOURS[0], step: 2, startedAt: 100 }] })
    await act(async () => emit('first_run_changed'))
    await waitFor(() => expect(tourRow('tour_app')!.getAttribute('data-state')).toBe('partway'))
    expect(screen.getByTestId('setup-tour-step-tour_app').textContent).toBe('Step 2 of 3')
    expect(useTourRunner.getState().tour).toBeNull()
    expect(screen.queryByTestId('tour-layer')).toBeNull()
    expect(h.begin).not.toHaveBeenCalled()
  })
})

describe('Say hello to your agent', () => {
  const HELLO = { id: 'tour_hello', available: true, step: 0, finished: false }
  const line = async (): Promise<string> => (await screen.findByTestId('setup-tour-tour_hello')).textContent ?? ''

  it('is first; its line asks for an AI tool while none can answer; not there while neither is so', async () => {
    h.ready.add('tour_hello')
    h.hello = { agent: { id: 'p1' }, tool: 'ready' }
    status = body({ tours: [HELLO, ...TOURS] })
    render(<SetupChecklist />)
    expect(await line()).toContain('Write to it and get your first answer.')
    expect(group()!.querySelector('[data-setup-tour]')!.getAttribute('data-setup-tour')).toBe('tour_hello')
    // The tool is signed out while the list is open.
    h.hello = { agent: { id: 'p1' }, tool: 'signed_out' }
    act(() => h.helloChange())
    expect(await line()).toContain('Connect an AI tool first.')
    expect(await line()).not.toContain('first answer')
    fireEvent.click(screen.getByTestId('setup-tour-tour_hello'))
    expect(h.begin).toHaveBeenCalledWith('tour_hello')
    // No agent yet: the line stands until a tool is connected, then no row.
    h.hello = { agent: null, tool: 'signed_out' }
    act(() => h.helloChange())
    expect(await line()).toContain('Connect an AI tool first.')
    h.hello = { agent: null, tool: 'ready' }
    act(() => h.helloChange())
    expect(tourRow('tour_hello')).toBeNull()
    // A tool the app can't check: the agent may answer.
    h.hello = { agent: { id: 'p1' }, tool: 'unknown' }
    act(() => h.helloChange())
    expect(await line()).toContain('first answer')
  })

  it('the rows come together: none is pushed down when the first one is known', async () => {
    h.ready.add('tour_hello')
    h.hello = { agent: { id: 'p1' }, tool: 'ready' }
    let known = (): void => {}
    h.logins = new Promise<void>((done) => {
      known = done
    })
    status = body({ tours: [HELLO, ...TOURS] })
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    await waitFor(() => expect(h.helloReads).toBe(1))
    await settled()
    expect(group()).toBeNull()
    await act(async () => known())
    await waitFor(() => expect(group()?.querySelectorAll('[data-setup-tour]')).toHaveLength(4))
  })

  it('reads nothing about agents or tools while the server doesn’t offer it', async () => {
    status = body({ tours: [{ ...HELLO, available: false }, ...TOURS] })
    render(<SetupChecklist />)
    await waitFor(() => expect(group()).not.toBeNull())
    await settled()
    expect(h.helloReads).toBe(0)
  })
})

describe('with tours off (Settings → Getting started → Guided tours)', () => {
  const list = (): HTMLElement => document.querySelector('[data-setup-checklist]')!

  it('draws the setup rows alone: no group, no second scroller, no context read', async () => {
    setLocalFlag(TOURS_SWITCH_KEY, false)
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    await settled()
    expect(group()).toBeNull()
    expect(h.contextReads).toBe(0)
    // The one scroller is the shared fading frame, the panel's last part,
    // and it holds the setup rows' list alone.
    const frame = screen.getByTestId('setup-scroll')
    expect(list().lastElementChild).toBe(frame)
    const lists = frame.querySelectorAll('ul')
    expect(lists).toHaveLength(1)
    expect(lists[0].children).toHaveLength(ROWS.length)
  })

  it('turned on, the group is there at once; turned off, gone again', async () => {
    setLocalFlag(TOURS_SWITCH_KEY, false)
    render(<SetupChecklist />)
    await screen.findByTestId('setup-row-tunnel')
    await act(async () => setLocalFlag(TOURS_SWITCH_KEY, true))
    await waitFor(() => expect(group()).not.toBeNull())
    expect(screen.getByTestId('setup-scroll').contains(group())).toBe(true)
    // Another window of this computer turns it off.
    await act(async () => {
      localStorage.removeItem(TOURS_SWITCH_KEY)
      window.dispatchEvent(new StorageEvent('storage', { key: TOURS_SWITCH_KEY }))
    })
    expect(group()).toBeNull()
    expect(screen.getByTestId('setup-row-tunnel')).toBeTruthy()
  })
})
