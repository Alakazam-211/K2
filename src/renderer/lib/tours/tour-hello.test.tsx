// @vitest-environment jsdom
//
// "Say hello to your agent" as it runs: the steps, the words for each thing
// that can happen, when Done shows, when it counts as finished, and Sign in.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  agent: { id: 'p1', name: 'Iris', lead: true } as { id: string; name: string; lead: boolean } | null,
  ringed: null as { id: string; name: string; lead: boolean } | null,
  tool: 'ready' as string,
  session: 'working' as string,
  spot: 'agents' as string,
  /** The chat's view (Split shows the terminal). */
  view: 'split' as string,
  log: [] as string[],
}))
vi.mock('./hello-agent', () => ({
  helloAgent: () => h.agent,
  ringedAgent: () => h.ringed,
  helloTool: () => h.tool,
  helloSession: () => h.session,
  openAiToolStep: () => h.log.push('sign in'),
  goToAgents: () => h.log.push('agents'),
  openHelloAgent: (id: string) => h.log.push(`open ${id}`),
  terminalShown: () => h.view === 'split',
  chatView: () => h.view,
  showChatView: (id: string, v: string) => {
    h.log.push(`view ${id} ${v}`)
    h.view = v
  },
  readHelloLogins: async () => {},
  watchHelloLogins: () => {
    h.log.push('watch')
    return () => h.log.push('unwatch')
  },
}))
vi.mock('./live', async (orig) => ({ ...(await orig<object>()), spotNow: () => h.spot }))
vi.mock('./context', () => ({
  readTourContext: async () => ({ role: 'member', web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }),
}))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import TourLayer from '@/components/Tour/TourLayer'
import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { primaryScope } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore, windowTour } from '@/stores/first-run'
import { beginTour } from './begin'
import { TOUR_HELLO_COPY as C } from './copy'
import { PAGE_HOLD_MS, __resetTourRunnerForTests, __setTourDepsForTests, currentTourStep, useTourRunner } from './runner'
import { TOURS_SWITCH_KEY } from './switch'
import { noteWatchedThread } from './thread-watch'
import { HELLO_OPEN_WAIT_MS } from './tour-hello'
import type { TourClient } from './tour-client'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const calls: string[] = []
const client: TourClient = {
  load: async () => null,
  progress: async (_t, s) => (calls.push(`at ${s}`), null),
  finish: async () => (calls.push('finish'), null),
  stop: async (_t, s) => (calls.push(`stop ${s}`), null),
}

function box(tag: string, id: string): HTMLElement {
  const el = document.createElement(tag)
  el.setAttribute('data-tour', id)
  el.getBoundingClientRect = () => ({ left: 300, top: 100, width: 300, height: 400, right: 600, bottom: 500, x: 300, y: 100, toJSON: () => ({}) }) as DOMRect
  document.body.appendChild(el)
  return el
}

let items: OverlayThreadItem[] = []
function post(mine: boolean, extra: object = {}): void {
  const seq = items.length + 1
  items = [
    ...items,
    {
      collection: 'thread', seq, id: `d${seq}`,
      doc: { id: `d${seq}`, kind: 'text', from: '', created_at: Date.now() / 1000, body: 'x', mine, author: mine ? { kind: 'owner', login: 'owner' } : { kind: 'agent', login: 'iris' }, ...extra },
    } as OverlayThreadItem,
  ]
  show()
}
function show(): void {
  noteWatchedThread({ agentId: 'p1', items, turn: null, read: true, mine: (it) => it.doc.mine === true })
}

const tick = async (ms = 100): Promise<void> => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
  })
}
const words = (): string => screen.getByTestId('tour-copy').textContent ?? ''
const count = (): string => screen.getByTestId('tour-count').textContent ?? ''
const button = (id: string): HTMLElement | null => screen.queryByTestId(id)

async function begin(step = 0): Promise<boolean> {
  useFirstRunStore.setState({
    entries: {
      [primaryScope().id]: {
        doc: parseFirstRunDoc({ tours: [{ id: 'tour_hello', available: true, step, finished: false, ...(step ? { startedAt: 1, stoppedAt: 2 } : {}) }] }),
        error: null,
      },
    },
  })
  render(<TourLayer />)
  let started = false
  await act(async () => {
    started = await beginTour('tour_hello')
  })
  await tick()
  return started
}

/** Step 1 done: the Thread is on screen, and step 2 has read it. */
async function toWriting(): Promise<void> {
  await begin()
  box('div', 'session-split-thread').appendChild(document.createElement('textarea'))
  show()
  fireEvent.click(document.querySelector('[data-tour="sidebar-agent"]')!)
  await tick(PAGE_HOLD_MS + 200)
}
async function toWaiting(): Promise<void> {
  await toWriting()
  act(() => post(true))
  await tick(200)
}

beforeEach(() => {
  vi.useFakeTimers()
  localStorage.clear()
  setLocalFlag(TOURS_SWITCH_KEY, true)
  h.agent = { id: 'p1', name: 'Iris', lead: true }
  h.ringed = h.agent
  h.tool = 'ready'
  h.session = 'working'
  h.spot = 'agents'
  h.view = 'split'
  h.log.length = 0
  calls.length = 0
  items = []
  box('div', 'sidebar-agent')
  __setTourDepsForTests({ client, zenShown: () => false })
})

afterEach(() => {
  act(() => __resetTourRunnerForTests())
  cleanup()
  noteWatchedThread({ agentId: '', items: [], turn: null, read: false, mine: () => false })()
  resetFirstRunForTests()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

describe('starting', () => {
  it('puts the person on Agents by itself, then names the agent whose row is ringed', async () => {
    expect(await begin()).toBe(true)
    expect(h.log).toEqual(['agents', 'watch'])
    expect(count()).toBe('1 of 3')
    expect(words()).toBe('This is Iris, your first agent: an AI helper with its own folder. You write to it, and it does the work. Open Iris to go on.')
    expect(button('tour-next')).toBeNull()
    h.ringed = { id: 'p2', name: 'Site', lead: false }
    await tick()
    expect(words()).toBe('This is Site, your agent: an AI helper with its own folder. You write to it, and it does the work. Open Site to go on.')
  })

  it.each([
    ['its AI tool isn’t signed in', { id: 'p1', name: 'Iris', lead: true }],
    ['there is no agent and no tool', null],
  ])('opens the AI-tool step instead when %s', async (_why, agent) => {
    h.agent = agent
    h.tool = 'signed_out'
    expect(await begin()).toBe(false)
    expect(h.log).toEqual(['sign in'])
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls).toEqual([])
  })

  it('a tool the app can’t check doesn’t hold it back', async () => {
    h.tool = 'unknown'
    expect(await begin()).toBe(true)
  })
})

describe('writing', () => {
  it('asks for a message; there is no way past it without one', async () => {
    await toWriting()
    expect(count()).toBe('2 of 3')
    expect(words()).toBe('Write to it here. Try: What can you do for me?')
    expect(button('tour-next')).toBeNull()
    expect(button('tour-action')).toBeNull()
    await tick(90_000)
    expect(count()).toBe('2 of 3')
    expect(calls).not.toContain('finish')
  })

  it('Stop tour before a message keeps the place and finishes nothing', async () => {
    await toWriting()
    fireEvent.click(button('tour-stop')!)
    expect(calls).toEqual(['at 0', 'at 1', 'stop 1'])
    expect(windowTour('tour_hello')).toMatchObject({ step: 1, finished: false })
    expect(h.log.at(-1)).toBe('unwatch')
  })

  it('its Thread closing doesn’t skip the step: the tour stops there', async () => {
    await toWriting()
    document.querySelector('[data-tour="session-split-thread"]')!.remove()
    await tick(HELLO_OPEN_WAIT_MS + 400)
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls.at(-1)).toBe('stop 1')
  })
})

describe('the answer', () => {
  it('while it works, then answered before the minute: finished at that moment, Done closes', async () => {
    await toWaiting()
    expect(count()).toBe('3 of 3')
    expect(words()).toBe('Iris is working on your answer. It shows here.')
    expect(button('tour-next')).toBeNull()
    expect(calls).toEqual(['at 0', 'at 1', 'at 2'])
    act(() => post(false))
    await tick()
    expect(words()).toBe('That’s Iris’s answer. Write to it whenever you like.')
    expect(calls.at(-1)).toBe('finish')
    expect(windowTour('tour_hello')).toMatchObject({ finished: true })
    expect(button('tour-next')!.textContent).toBe('Done')
    fireEvent.click(button('tour-next')!)
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls.filter((c) => c === 'finish')).toHaveLength(1)
  })

  it('answered, then Stop tour or Esc: stays finished', async () => {
    await toWaiting()
    act(() => post(false))
    await tick()
    fireEvent.click(button('tour-stop')!)
    expect(calls.filter((c) => c.startsWith('stop'))).toEqual([])
    expect(windowTour('tour_hello')).toMatchObject({ finished: true })
    expect(windowTour('tour_hello')!.stoppedAt).toBeUndefined()
  })

  it('more than a minute: says so, and Done shows and finishes it', async () => {
    await toWaiting()
    await tick(59_000)
    expect(button('tour-next')).toBeNull()
    await tick(1_500)
    expect(words()).toBe('Iris is still working. The answer shows here when it’s ready.')
    expect(calls).not.toContain('finish')
    fireEvent.click(button('tour-next')!)
    expect(calls.at(-1)).toBe('finish')
  })

  it('an answer after the minute', async () => {
    await toWaiting()
    await tick(61_000)
    act(() => post(false))
    await tick()
    expect(words()).toBe(C.answered('Iris'))
    expect(calls.at(-1)).toBe('finish')
  })
})

describe('no answer', () => {
  it('not signed in: says so on step 3 with Sign in; after signing in it asks for the message again, still on step 3', async () => {
    await toWaiting()
    h.tool = 'signed_out'
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe('Iris can’t answer yet: its AI tool isn’t signed in. Choose Sign in, then write to it again.')
    expect(calls).not.toContain('finish')
    const signIn = button('tour-action')!
    expect(signIn.textContent).toBe('Sign in')
    fireEvent.click(signIn)
    expect(h.log.at(-1)).toBe('sign in')
    // Settings is the person's: nothing of the tour over it.
    h.spot = 'settings'
    await tick(60_000)
    expect(document.querySelectorAll('[data-tour-layer]')).toHaveLength(0)
    expect(useTourRunner.getState().status).toBe('paused')
    h.tool = 'ready'
    h.spot = 'agents'
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe(C.write)
    expect(button('tour-action')).toBeNull()
    act(() => post(true))
    await tick(300)
    expect(words()).toBe(C.working('Iris'))
  })

  it('anything else: says where the reason is, still on step 3, and isn’t finished', async () => {
    await toWaiting()
    act(() => post(false, { author: { kind: 'system', login: 'k2' }, systemNotice: { kind: 'delivery', code: 'delivery.not_taken.never_read_in' } }))
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe('Iris couldn’t answer. The reason is in the conversation. Write to it again when that’s fixed.')
    expect(button('tour-action')).toBeNull()
    fireEvent.click(button('tour-stop')!)
    expect(calls.at(-1)).toBe('stop 2')
    expect(windowTour('tour_hello')).toMatchObject({ finished: false })
  })

  it('it stopped without a word here: says to look in the terminal', async () => {
    await toWaiting()
    h.session = 'none'
    await tick(5_000)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe('Iris didn’t answer. Look in the terminal to see why, then write to it again.')
    expect(useTourRunner.getState().also).toBe('[data-tour="session-split-terminal"]')
    expect(calls).not.toContain('finish')
    // Written to again: working, on from step 3.
    h.session = 'working'
    act(() => post(true))
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe(C.working('Iris'))
  })

  it.each([
    ['didn’t answer', () => (h.session = 'none'), 5_000],
    ['needs you in the terminal', () => (h.session = 'waiting'), 300],
  ])('Thread view, %s: Split shows the terminal first, then the words; the person’s view comes back after', async (_what, happen, ms) => {
    h.view = 'thread'
    await toWaiting()
    expect(h.log.filter((l) => l.startsWith('view'))).toEqual([])
    const seen: string[] = []
    const off = useTourRunner.subscribe((st) => {
      if (st.copy.includes('terminal')) seen.push(`${h.view} ${document.querySelectorAll('[data-testid="tour-callout"]').length}`)
    })
    happen()
    await tick(ms)
    off()
    expect(h.log.filter((l) => l.startsWith('view'))).toEqual(['view p1 split'])
    expect(words()).toContain('terminal')
    // Never those words while the terminal was hidden.
    expect(seen.length).toBeGreaterThan(0)
    expect(seen.every((x) => x.startsWith('split'))).toBe(true)
    // It answers: their Thread view again.
    h.session = 'working'
    act(() => post(false))
    await tick(300)
    expect(words()).toBe(C.answered('Iris'))
    expect(h.log.filter((l) => l.startsWith('view'))).toEqual(['view p1 split', 'view p1 thread'])
  })

  it('a view the person chose meanwhile is theirs: not set back', async () => {
    h.view = 'thread'
    await toWaiting()
    h.session = 'none'
    await tick(5_200)
    h.view = 'terminal'
    fireEvent.click(button('tour-stop')!)
    expect(h.log.filter((l) => l.startsWith('view'))).toEqual(['view p1 split'])
  })

  it('in Split view already, nothing about the view changes', async () => {
    await toWaiting()
    h.session = 'none'
    await tick(5_200)
    expect(words()).toContain('terminal')
    expect(h.log.filter((l) => l.startsWith('view'))).toEqual([])
  })

  it.each([
    ['terminal', null],
    ['conversation', { kind: 'choice', choice: { status: 'pending' } }],
  ])('it waits for the person, its question in the %s: says so, with no Done, until it answers', async (where, card) => {
    await toWaiting()
    if (card) act(() => post(false, card))
    else h.session = 'waiting'
    await tick(300)
    expect(words()).toBe(`Iris needs an answer from you first. Its question is in the ${where}.`)
    await tick(61_000)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe(C.needsYou('Iris', where as 'terminal'))
    expect(button('tour-next')).toBeNull()
    expect(calls).not.toContain('finish')
    // Sent to the terminal, they can use it: it's in the ring too.
    expect(useTourRunner.getState().also).toBe(where === 'terminal' ? '[data-tour="session-split-terminal"]' : null)
    act(() => post(false))
    await tick()
    expect(useTourRunner.getState().also).toBeNull()
    expect(words()).toBe(C.answered('Iris'))
    expect(button('tour-next')!.textContent).toBe('Done')
  })

  it('an error that comes after the minute takes Done away; an answer after it wins', async () => {
    await toWaiting()
    await tick(61_000)
    expect(button('tour-next')).not.toBeNull()
    act(() => post(false, { author: { kind: 'system', login: 'k2' }, systemNotice: { kind: 'delivery', code: 'delivery.not_taken.retry_failed' } }))
    await tick(300)
    expect(words()).toBe(C.failed('Iris'))
    expect(button('tour-next')).toBeNull()
    act(() => post(false))
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe(C.answered('Iris'))
    expect(calls.at(-1)).toBe('finish')
  })
})

describe('left partway', () => {
  it('at the answer: picks up the last message, and opens its Thread', async () => {
    box('div', 'session-split-thread')
    items = []
    post(true)
    noteWatchedThread({ agentId: 'other', items: [], turn: null, read: true, mine: () => false })
    expect(await begin(2)).toBe(true)
    expect(h.log).toContain('open p1')
    act(() => show())
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(words()).toBe(C.working('Iris'))
    act(() => post(false))
    await tick()
    expect(words()).toBe(C.answered('Iris'))
  })

  it('at the answer with no message there: asks for one, still on step 3', async () => {
    box('div', 'session-split-thread')
    show()
    await begin(2)
    await tick(300)
    expect(currentTourStep()?.id).toBe('answer')
    expect(words()).toBe(C.write)
  })
})

describe('someone typing in the Thread', () => {
  it('keeps the focus when the words change, and hears them', async () => {
    await toWriting()
    const field = document.querySelector('textarea')!
    field.focus()
    act(() => post(true))
    await tick(300)
    expect(count()).toBe('3 of 3')
    expect(document.activeElement).toBe(field)
    expect(screen.getByTestId('tour-status').textContent).toBe(C.working('Iris'))
    act(() => post(false))
    await tick()
    expect(document.activeElement).toBe(field)
    expect(screen.getByTestId('tour-status').textContent).toBe(C.answered('Iris'))
  })
})
