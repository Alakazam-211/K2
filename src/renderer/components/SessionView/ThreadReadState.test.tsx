// @vitest-environment jsdom
// thread-reasons-v1 (0.47.5): a Thread says while it loads (only when the
// read takes a while), and when it can't be read: why, in the app's words,
// with Try again, and its message box turned off meanwhile.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import { ThreadOverlayColumn } from './ThreadOverlayColumn'
import { useThreadComposeDrawer } from './threadComposeDrawer'
import {
  COMPOSE_FILL_EVENT,
  LEAD_EMPTY_EXAMPLES,
  LEAD_EMPTY_HELLO,
  leadEmptyWhat,
  THREAD_LOADING,
  THREAD_LOADING_DELAY_MS,
  THREAD_READ_FAILED,
  THREAD_READ_WORDS,
  threadLeadOf,
} from './threadReason'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope } from '@/kessel/server-scope'

const room = testRoom({ tabs: {}, scope: primaryScope() })

const threadHook = vi.hoisted(() => ({
  items: [] as unknown[],
  error: null as string | null,
  readFailed: null as string | null,
  retry: (() => {}) as () => void,
  lead: null as { helloPending: boolean } | null,
  starting: false,
  post: vi.fn(async () => {}),
  posting: false,
  answer: async () => {},
  voidCard: async () => {},
  hasMore: false,
  loadingOlder: false,
  loaded: false,
  outbox: [] as unknown[],
  loadOlder: async () => {},
}))
const threadBus = vi.hoisted(() => {
  let version = 0
  const listeners = new Set<() => void>()
  return {
    get: () => version,
    sub: (fn: () => void) => {
      listeners.add(fn)
      return () => listeners.delete(fn)
    },
    bump: () => {
      version += 1
      for (const fn of listeners) fn()
    },
  }
})
vi.mock('./useOverlayThread', async () => {
  const { useSyncExternalStore } = await import('react')
  return {
    useOverlayThread: () => {
      useSyncExternalStore(threadBus.sub, threadBus.get)
      return threadHook
    },
  }
})
function setThread(next: Partial<typeof threadHook>): void {
  act(() => {
    Object.assign(threadHook, next)
    threadBus.bump()
  })
}
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { editor: { fontSize: number } }) => unknown) => sel({ editor: { fontSize: 13 } }),
}))
vi.mock('@/components/Thread/ThreadSenderAvatars', () => ({
  AgentAvatar: () => null,
  ThreadSenderPicture: () => null,
}))

/** Stands in for the message box: says what the column tells it. */
function BoxProbe() {
  const drawer = useThreadComposeDrawer()
  return <div data-testid="box-probe" data-unreadable={drawer?.unreadable ? 'yes' : 'no'} />
}

const agentMessage = {
  collection: 'thread',
  seq: 1,
  id: 'm1',
  conversation_id: 'c',
  doc: { id: 'm1', kind: 'text', from: 'sales', to: null, created_at: 1700000000, body: 'Hello', via: null },
}

function renderColumn(): void {
  renderInRoom(room, <ThreadOverlayColumn addr="sales" conversationId="c" active agentName="Sales" composeBar={<BoxProbe />} />)
}

describe('a Thread while it loads and when it can’t be read', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    Object.assign(threadHook, { items: [], outbox: [], loaded: false, error: null, readFailed: null, retry: () => {}, lead: null })
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
  })

  it('a fast read never shows the loading state', () => {
    renderColumn()
    expect(screen.queryByTestId('thread-loading')).toBeNull()
    act(() => vi.advanceTimersByTime(THREAD_LOADING_DELAY_MS - 50))
    setThread({ loaded: true })
    act(() => vi.advanceTimersByTime(THREAD_LOADING_DELAY_MS))
    expect(screen.queryByTestId('thread-loading')).toBeNull()
  })

  it('a slow read shows the loading state after the delay, and it goes when the read lands', () => {
    renderColumn()
    act(() => vi.advanceTimersByTime(THREAD_LOADING_DELAY_MS + 10))
    expect(screen.getByTestId('thread-loading').textContent).toContain(THREAD_LOADING)
    expect(screen.getByTestId('thread-loading').querySelector('[data-k2-spinner]')).not.toBeNull()
    setThread({ loaded: true, items: [agentMessage] })
    expect(screen.queryByTestId('thread-loading')).toBeNull()
  })

  it('a read that failed says why in the app’s words, offers Try again, and turns the box off', () => {
    const retry = vi.fn()
    renderColumn()
    setThread({ loaded: true, error: 'disk I/O error at /home/someone/.k5/overlay.db', readFailed: 'server_problem', retry })
    const failed = screen.getByTestId('thread-read-failed')
    expect(failed.textContent).toContain(THREAD_READ_FAILED)
    expect(screen.getByTestId('thread-read-failed-reason').textContent).toBe(THREAD_READ_WORDS.server_problem)
    expect(document.body.textContent).not.toContain('/home/someone')
    expect(screen.queryByTestId('thread-loading')).toBeNull()
    expect(screen.getByTestId('box-probe').dataset.unreadable).toBe('yes')
    fireEvent.click(screen.getByTestId('thread-read-retry'))
    expect(retry).toHaveBeenCalledTimes(1)
    // Read again: the box is back on.
    setThread({ error: null, readFailed: null, items: [agentMessage] })
    expect(screen.queryByTestId('thread-read-failed')).toBeNull()
    expect(screen.getByTestId('box-probe').dataset.unreadable).toBe('no')
  })

  it('with messages from the view’s own copy, the failure is a line above them', () => {
    renderColumn()
    setThread({ loaded: true, items: [agentMessage], error: 'x', readFailed: 'offline' })
    const failed = screen.getByTestId('thread-read-failed')
    expect(failed.dataset.reason).toBe('offline')
    expect(screen.getByTestId('thread-read-failed-reason').textContent).toBe(THREAD_READ_WORDS.offline)
    expect(screen.getByTestId('box-probe').dataset.unreadable).toBe('yes')
  })
})

/** Stands in for the message box: takes what a message to try puts in it. */
const filled: string[] = []
function FillProbe() {
  return (
    <div
      data-compose-bar=""
      data-testid="fill-probe"
      ref={(el) => {
        if (!el || el.dataset.listening) return
        el.dataset.listening = '1'
        el.addEventListener(COMPOSE_FILL_EVENT, (e) => {
          e.preventDefault()
          filled.push(String((e as CustomEvent<{ text: string }>).detail.text))
        })
      }}
    />
  )
}

describe('the lead agent’s empty conversation', () => {
  beforeEach(() => {
    filled.length = 0
    threadHook.post.mockClear()
    Object.assign(threadHook, { items: [], outbox: [], loaded: true, error: null, readFailed: null, lead: null })
  })
  afterEach(() => cleanup())

  const render = () => renderInRoom(room, <ThreadOverlayColumn addr="kessel" conversationId="c" active agentName="Kessel" composeBar={<FillProbe />} />)

  it('says what the lead agent does, that its hello is on the way, and offers three messages to try', () => {
    threadHook.lead = { helloPending: true }
    render()
    expect(screen.getByTestId('lead-empty-what').textContent).toBe(leadEmptyWhat('Kessel'))
    expect(screen.getByTestId('lead-empty-hello').textContent).toBe(LEAD_EMPTY_HELLO)
    const tries = screen.getAllByTestId('lead-empty-example')
    expect(tries.map((b) => b.textContent)).toEqual([...LEAD_EMPTY_EXAMPLES])
    // A press puts it in the box, unsent.
    fireEvent.click(tries[1])
    expect(filled).toEqual([LEAD_EMPTY_EXAMPLES[1]])
    expect(threadHook.post).not.toHaveBeenCalled()
  })

  it('says the name the lead agent has now, not the template’s', () => {
    threadHook.lead = { helloPending: false }
    renderInRoom(room, <ThreadOverlayColumn addr="kessel" conversationId="c" active agentName="Atlas" composeBar={<FillProbe />} />)
    expect(screen.getByTestId('lead-empty-what').textContent).toBe(leadEmptyWhat('Atlas'))
    expect(screen.getByTestId('lead-empty-what').textContent?.startsWith('Atlas ')).toBe(true)
  })

  it('the hello line shows only while the hello is really pending', () => {
    threadHook.lead = { helloPending: false }
    render()
    expect(screen.getByTestId('lead-empty-what')).toBeTruthy()
    expect(screen.queryByTestId('lead-empty-hello')).toBeNull()
  })

  it('another agent’s Thread, or a server that doesn’t say, shows none of it', () => {
    render()
    expect(screen.queryByTestId('lead-empty-intro')).toBeNull()
  })

  it('the read says lead only with lead: true', () => {
    expect(threadLeadOf({ lead: true, helloPending: true })).toEqual({ helloPending: true })
    expect(threadLeadOf({ lead: true })).toEqual({ helloPending: false })
    expect(threadLeadOf({ helloPending: true })).toBeNull()
    expect(threadLeadOf({ items: [] })).toBeNull()
  })
})

describe('while the agent’s chat starts', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    Object.assign(threadHook, { items: [], outbox: [], loaded: false, error: null, readFailed: null, lead: { helloPending: true }, starting: true })
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
    Object.assign(threadHook, { starting: false, lead: null })
  })

  it('it shows the loading state with the lead’s intro under it, no failure, and the box off', () => {
    renderInRoom(room, <ThreadOverlayColumn addr="kessel" conversationId="c" active agentName="Kessel" composeBar={<BoxProbe />} />)
    act(() => vi.advanceTimersByTime(THREAD_LOADING_DELAY_MS + 10))
    const loading = screen.getByTestId('thread-loading')
    expect(loading.textContent).toContain(THREAD_LOADING)
    expect(loading.querySelector('[data-testid="lead-empty-intro"]')).not.toBeNull()
    expect(screen.queryByTestId('thread-read-failed')).toBeNull()
    expect(screen.getByTestId('box-probe').dataset.unreadable).toBe('yes')
  })
})
