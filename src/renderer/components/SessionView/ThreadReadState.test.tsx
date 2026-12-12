// @vitest-environment jsdom
// thread-reasons-v1 (0.47.5): a Thread says while it loads (only when the
// read takes a while), and when it can't be read: why, in the app's words,
// with Try again, and its message box turned off meanwhile.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import { ThreadOverlayColumn } from './ThreadOverlayColumn'
import { useThreadComposeDrawer } from './threadComposeDrawer'
import { THREAD_LOADING, THREAD_LOADING_DELAY_MS, THREAD_READ_FAILED, THREAD_READ_WORDS } from './threadReason'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope } from '@/kessel/server-scope'

const room = testRoom({ tabs: {}, scope: primaryScope() })

const threadHook = vi.hoisted(() => ({
  items: [] as unknown[],
  error: null as string | null,
  readFailed: null as string | null,
  retry: (() => {}) as () => void,
  posting: false,
  post: async () => {},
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
    Object.assign(threadHook, { items: [], outbox: [], loaded: false, error: null, readFailed: null, retry: () => {} })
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
