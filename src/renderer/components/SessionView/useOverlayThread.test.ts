// @vitest-environment jsdom
import type { ServerScope } from '@/kessel/server-scope'
import { describe, expect, it, afterEach, beforeEach, vi } from 'vitest'
import { act, renderHook, waitFor } from '@testing-library/react'
import { OVERLAY_PAGE_SIZE, OVERLAY_SEARCH_PAGE_SIZE, threadCardsParams } from './overlayThread'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
const getDaemonWs = vi.hoisted(() =>
  vi.fn(async (): Promise<{
    host: string
    port: number
    token: string
    secure: boolean
  }> => {
    throw new Error('ws unused when conversation_id is empty')
  }),
)

// Only the Thread / Chatter routes these hooks call reach the spies the
// tests queue answers on. Other modules in the import graph fire their own
// daemon calls on import (stores/settings.ts loads custom themes through a
// dynamic import → `themes/list`), and that call lands at a moment that
// depends on machine load: on the shared spy it ate a queued page or broke a
// call count (flaky only in the full run). Those calls get a loud rejection
// here instead, which their stores already handle.
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  const isOverlayRoute = (path: string): boolean =>
    path === 'thread' || path.startsWith('thread/') || path === 'chatter' || path.startsWith('chatter/')
  const routed = (spy: (path: string, ...rest: unknown[]) => unknown) =>
    (path: string, ...rest: unknown[]) =>
      isOverlayRoute(path)
        ? spy(path, ...rest)
        : Promise.reject(new Error(`useOverlayThread.test: daemon route not mocked here: ${path}`))
  return {
    daemonCliGet: primaryOnly(routed(daemonCliGet)),
    daemonCliPost: primaryOnly(routed(daemonCliPost)),
  }
})

// test-utils/scope imports server-scope, which imports this module, so the
// scope check is imported lazily at call time (an eager import in the
// factory deadlocks module collection).
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: async (scope: ServerScope) => {
    const { primaryOnly } = await import('@/test-utils/scope')
    return primaryOnly(getDaemonWs)(scope)
  },
  daemonWsBase: () => 'ws://test',
}))

import { ingestOverlayThreadItem } from './overlayThread'
import { useOverlayThread } from './useOverlayThread'
import { resetThreadViewCacheForTests } from './threadViewCache'
import { useOverlayChatter } from './useOverlayChatter'
import { primaryScope } from '@/kessel/server-scope'

function pageItems(start: number, end: number, collection: 'thread' | 'chatter') {
  const items = []
  for (let seq = start; seq <= end; seq++) {
    items.push({
      collection,
      seq,
      id: `${collection}-${seq}`,
      doc: {
        id: `${collection}-${seq}`,
        kind: collection === 'chatter' ? 'chatter' : 'text',
        from: 'k2',
        body: `m${seq}`,
      },
    })
  }
  return items
}

// No Thread copy from an earlier test (the view cache holds local Threads
// too).
beforeEach(async () => {
  await resetThreadViewCacheForTests()
})

describe('useOverlayThread paging', () => {
  afterEach(() => {
    daemonCliGet.mockReset()
    daemonCliPost.mockReset()
  })

  it('initial GET uses limit 25; loadOlder prepends unique items', async () => {
    daemonCliGet
      .mockResolvedValueOnce({
        conversation_id: '',
        has_more: true,
        items: pageItems(16, 40, 'thread'),
      })
      .mockResolvedValueOnce({
        conversation_id: '',
        has_more: false,
        items: pageItems(1, 15, 'thread'),
      })

    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(25))
    // Permission cards: the `cards=2` opt-in rides every Thread GET exactly
    // when the server lists the feature (the test's local daemon reports
    // no list, which reads as "has it").
    const cards = threadCardsParams(primaryScope())
    expect(daemonCliGet).toHaveBeenCalledWith('thread', { addr: 'sales', limit: OVERLAY_PAGE_SIZE, ...cards })
    expect(result.current.hasMore).toBe(true)
    expect(result.current.items[0].seq).toBe(16)
    expect(result.current.items[24].seq).toBe(40)

    await act(async () => {
      await result.current.loadOlder()
    })
    expect(daemonCliGet).toHaveBeenCalledWith('thread', {
      addr: 'sales',
      limit: OVERLAY_PAGE_SIZE,
      before_seq: 16,
      ...cards,
    })
    expect(result.current.items).toHaveLength(40)
    expect(result.current.items[0].seq).toBe(1)
    expect(result.current.hasMore).toBe(false)
  })

  it('loadAll (a search) reads every older page, 500 at a time, to the start', async () => {
    daemonCliGet
      .mockResolvedValueOnce({ conversation_id: '', has_more: true, items: pageItems(1001, 1025, 'thread') })
      .mockResolvedValueOnce({ conversation_id: '', has_more: true, items: pageItems(501, 1000, 'thread') })
      .mockResolvedValueOnce({ conversation_id: '', has_more: false, items: pageItems(1, 500, 'thread') })
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(25))
    await act(async () => {
      await result.current.loadAll()
    })
    const cards = threadCardsParams(primaryScope())
    expect(daemonCliGet).toHaveBeenCalledWith('thread', { addr: 'sales', limit: OVERLAY_SEARCH_PAGE_SIZE, before_seq: 1001, ...cards })
    expect(daemonCliGet).toHaveBeenCalledWith('thread', { addr: 'sales', limit: OVERLAY_SEARCH_PAGE_SIZE, before_seq: 501, ...cards })
    expect(result.current.items).toHaveLength(1025)
    expect(result.current.items[0].seq).toBe(1)
    expect(result.current.hasMore).toBe(false)
    expect(result.current.loadingOlder).toBe(false)
  })

  it('loaded stays false until the first snapshot lands, then true on an empty list', async () => {
    let resolve!: (v: unknown) => void
    daemonCliGet.mockReturnValueOnce(new Promise((r) => { resolve = r }))
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    expect(result.current.loaded).toBe(false)
    await act(async () => {
      resolve({ conversation_id: '', has_more: false, items: [] })
    })
    await waitFor(() => expect(result.current.loaded).toBe(true))
    expect(result.current.items).toHaveLength(0)
  })

  it('loaded is true after a failed first load (error line shows instead)', async () => {
    daemonCliGet.mockRejectedValueOnce(new Error('down'))
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.loaded).toBe(true))
    expect(result.current.error).toBe('down')
  })

  it('loadOlder is a no-op when hasMore is false', async () => {
    daemonCliGet.mockResolvedValueOnce({
      conversation_id: '',
      has_more: false,
      items: pageItems(1, 3, 'thread'),
    })
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(3))
    await act(async () => {
      await result.current.loadOlder()
    })
    expect(daemonCliGet).toHaveBeenCalledTimes(1)
  })

  it('compose ingest appends a new thread row without waiting on WS', async () => {
    daemonCliGet.mockResolvedValueOnce({
      conversation_id: 'conv-1',
      has_more: false,
      items: pageItems(1, 2, 'thread'),
    })
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: 'conv-1', enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(2))
    act(() => {
      ingestOverlayThreadItem({
        collection: 'thread',
        seq: 3,
        id: 'thread-3',
        conversation_id: 'conv-1',
        doc: { id: 'thread-3', kind: 'text', from: 'rosita', body: 'from compose', via: 'compose' },
      })
    })
    expect(result.current.items).toHaveLength(3)
    expect(result.current.items[2].doc.body).toBe('from compose')
  })
})

describe('useOverlayChatter paging', () => {
  afterEach(() => {
    daemonCliGet.mockReset()
  })

  it('initial GET uses limit 25; loadOlder prepends', async () => {
    daemonCliGet
      .mockResolvedValueOnce({
        conversation_id: '',
        has_more: true,
        items: pageItems(16, 40, 'chatter'),
      })
      .mockResolvedValueOnce({
        conversation_id: '',
        has_more: false,
        items: pageItems(1, 15, 'chatter'),
      })

    const { result } = renderHook(() =>
      useOverlayChatter({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(25))
    expect(daemonCliGet).toHaveBeenCalledWith('chatter', { addr: 'sales', limit: OVERLAY_PAGE_SIZE })
    expect(result.current.hasMore).toBe(true)

    await act(async () => {
      await result.current.loadOlder()
    })
    expect(daemonCliGet).toHaveBeenCalledWith('chatter', {
      addr: 'sales',
      limit: OVERLAY_PAGE_SIZE,
      before_seq: 16,
    })
    expect(result.current.items).toHaveLength(40)
    expect(result.current.items[0].id).toBe('chatter-1')
    expect(result.current.hasMore).toBe(false)
  })
  it('is loading from the first render; loadAll (search) reads every older page', async () => {
    daemonCliGet
      .mockResolvedValueOnce({ conversation_id: '', has_more: true, items: pageItems(31, 40, 'chatter') })
      .mockResolvedValueOnce({ conversation_id: '', has_more: true, items: pageItems(11, 30, 'chatter') })
      .mockResolvedValueOnce({ conversation_id: '', has_more: false, items: pageItems(1, 10, 'chatter') })
    const { result } = renderHook(() =>
      useOverlayChatter({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    expect(result.current.loading).toBe(true)
    await waitFor(() => expect(result.current.items).toHaveLength(10))
    expect(result.current.loading).toBe(false)
    await act(async () => {
      await result.current.loadAll()
    })
    expect(daemonCliGet).toHaveBeenCalledWith('chatter', { addr: 'sales', limit: OVERLAY_SEARCH_PAGE_SIZE, before_seq: 31 })
    expect(daemonCliGet).toHaveBeenCalledWith('chatter', { addr: 'sales', limit: OVERLAY_SEARCH_PAGE_SIZE, before_seq: 11 })
    expect(result.current.items).toHaveLength(40)
    expect(result.current.hasMore).toBe(false)
  })
})

class FakeOverlayWS {
  static instances: FakeOverlayWS[] = []
  url: string
  readyState = 1
  onmessage: ((ev: { data: string }) => void) | null = null
  onerror: ((ev: Event) => void) | null = null
  onopen: ((ev: Event) => void) | null = null
  closed = false
  constructor(url: string) {
    this.url = url
    FakeOverlayWS.instances.push(this)
  }
  close() {
    this.closed = true
    this.readyState = 3
  }
}

describe('overlay hooks disable', () => {
  afterEach(() => {
    daemonCliGet.mockReset()
    daemonCliPost.mockReset()
    getDaemonWs.mockReset()
    getDaemonWs.mockImplementation(async () => {
      throw new Error('ws unused when conversation_id is empty')
    })
    FakeOverlayWS.instances = []
    vi.unstubAllGlobals()
  })

  it('skips GET while enabled is false', async () => {
    daemonCliGet.mockResolvedValue({
      conversation_id: '',
      has_more: false,
      items: pageItems(1, 2, 'thread'),
    })
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: false }),
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(daemonCliGet).not.toHaveBeenCalled()
    expect(result.current.items).toEqual([])
  })

  it('closes overlay WS and clears items when enabled flips false', async () => {
    vi.stubGlobal('WebSocket', FakeOverlayWS)
    getDaemonWs.mockResolvedValue({
      host: '127.0.0.1',
      port: 1,
      token: 't',
      secure: false,
    })
    daemonCliGet.mockResolvedValue({
      conversation_id: 'conv-1',
      has_more: false,
      items: pageItems(1, 1, 'thread'),
    })
    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) =>
        useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: 'conv-1', enabled }),
      { initialProps: { enabled: true } },
    )
    await waitFor(() => expect(FakeOverlayWS.instances.length).toBeGreaterThan(0))
    expect(result.current.items).toHaveLength(1)
    rerender({ enabled: false })
    await waitFor(() => expect(result.current.items).toHaveLength(0))
    expect(FakeOverlayWS.instances.every((ws) => ws.closed)).toBe(true)
  })

  it('closes chatter overlay WS when enabled flips false', async () => {
    vi.stubGlobal('WebSocket', FakeOverlayWS)
    getDaemonWs.mockResolvedValue({
      host: '127.0.0.1',
      port: 1,
      token: 't',
      secure: false,
    })
    daemonCliGet.mockResolvedValue({
      conversation_id: 'conv-1',
      has_more: false,
      items: pageItems(1, 1, 'chatter'),
    })
    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) =>
        useOverlayChatter({ scope: primaryScope(), addr: 'sales', conversationId: 'conv-1', enabled }),
      { initialProps: { enabled: true } },
    )
    await waitFor(() => expect(FakeOverlayWS.instances.length).toBeGreaterThan(0))
    expect(result.current.items).toHaveLength(1)
    rerender({ enabled: false })
    await waitFor(() => expect(result.current.items).toHaveLength(0))
    expect(FakeOverlayWS.instances.every((ws) => ws.closed)).toBe(true)
  })
})

// prd-k2-vault-v1 §10.1: a secret card answer rides the POST body only; the
// value never reaches Thread state, and a refusal leaves the card pending.
describe('useOverlayThread secret answers', () => {
  afterEach(() => {
    daemonCliGet.mockReset()
    daemonCliPost.mockReset()
  })

  const VALUE = 'k2test_HOOKVALUE_456'

  function secretSnapshot() {
    return {
      conversation_id: '',
      has_more: false,
      items: [
        {
          collection: 'thread',
          seq: 1,
          id: 'card-1',
          doc: {
            id: 'card-1',
            kind: 'secret',
            from: 'sales',
            secret: { name: 'STRIPE_KEY', status: 'pending', hosts: ['https://api.stripe.com:443'] },
          },
        },
      ],
    }
  }

  it('posts the value with the choices and keeps only status + reference in state', async () => {
    daemonCliGet.mockResolvedValueOnce(secretSnapshot())
    daemonCliPost.mockResolvedValueOnce({
      ok: true,
      id: 'card-1',
      status: 'set',
      name: 'STRIPE_KEY',
      ref: 'k2v://ws/sales/STRIPE_KEY',
      trimmed: false,
      agentCanSee: false,
    })
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(1))
    await act(async () => {
      await result.current.answer('card-1', { secret: VALUE, scope: 'server', hosts: ['api.stripe.com'], confirm: true })
    })
    expect(daemonCliPost).toHaveBeenCalledWith('thread/answer', {
      addr: 'sales',
      id: 'card-1',
      secret: VALUE,
      scope: 'server',
      hosts: 'api.stripe.com',
      confirm: '1',
    })
    const secret = result.current.items[0].doc.secret
    expect(secret?.status).toBe('set')
    expect(secret?.ref).toBe('k2v://ws/sales/STRIPE_KEY')
    expect(JSON.stringify(result.current.items)).not.toContain(VALUE)
  })

  it('a 409 refusal throws to the card and leaves the item pending, with no value in state', async () => {
    daemonCliGet.mockResolvedValueOnce(secretSnapshot())
    daemonCliPost.mockRejectedValueOnce(
      new Error(JSON.stringify({ ok: false, error: { code: 'card_host_mismatch', hint: 'confirm to save anyway' } })),
    )
    const { result } = renderHook(() =>
      useOverlayThread({ scope: primaryScope(), addr: 'sales', conversationId: null, enabled: true }),
    )
    await waitFor(() => expect(result.current.items).toHaveLength(1))
    let thrown: unknown = null
    await act(async () => {
      try {
        await result.current.answer('card-1', { secret: VALUE })
      } catch (e) {
        thrown = e
      }
    })
    expect(thrown).toBeInstanceOf(Error)
    expect((thrown as Error).message).toContain('card_host_mismatch')
    expect(result.current.items[0].doc.secret?.status).toBe('pending')
    expect(JSON.stringify(result.current.items)).not.toContain(VALUE)
  })
})

// thread-reasons-v1: the agent's chat is starting (its AI tool hasn't named
// the conversation yet): the Thread keeps loading and reads again every few
// seconds, for up to a minute and a half; then the failure with Try again.
describe('useOverlayThread while the agent’s chat starts', () => {
  const startingRefusal = async () => {
    const { DaemonHttpError } = await import('@/lib/daemon-http-error')
    return new DaemonHttpError('no Primary conversation for kessel yet', 404, 'not_found', {
      code: 'not_found',
      hint: 'no Primary conversation for kessel yet: its chat is starting',
      reason: 'starting',
      lead: true,
      helloPending: true,
    })
  }
  beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }))
  afterEach(() => {
    vi.useRealTimers()
    daemonCliGet.mockReset()
  })

  it('keeps loading, reads again, and shows the Thread once its chat has an id', async () => {
    const { THREAD_STARTING_RETRY_MS } = await import('./threadReason')
    const refusal = await startingRefusal()
    daemonCliGet
      .mockRejectedValueOnce(refusal)
      .mockRejectedValueOnce(refusal)
      .mockResolvedValueOnce({ conversation_id: '', has_more: false, items: pageItems(1, 2, 'thread') })
    const { result } = renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'kessel', conversationId: null, enabled: true }))
    await waitFor(() => expect(result.current.starting).toBe(true))
    expect(result.current.readFailed).toBeNull()
    expect(result.current.loaded).toBe(false)
    expect(result.current.lead).toEqual({ helloPending: true })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(THREAD_STARTING_RETRY_MS)
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(THREAD_STARTING_RETRY_MS)
    })
    await waitFor(() => expect(result.current.items).toHaveLength(2))
    expect(result.current.starting).toBe(false)
    expect(result.current.readFailed).toBeNull()
    expect(daemonCliGet.mock.calls.filter((c) => c[0] === 'thread')).toHaveLength(3)
  })

  it('after the wait it fails with starting, and Try again starts the wait over', async () => {
    const { THREAD_STARTING_RETRY_MS, THREAD_STARTING_WAIT_MS } = await import('./threadReason')
    const refusal = await startingRefusal()
    daemonCliGet.mockRejectedValue(refusal)
    const { result } = renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'kessel', conversationId: null, enabled: true }))
    await waitFor(() => expect(result.current.starting).toBe(true))
    for (let t = 0; t <= THREAD_STARTING_WAIT_MS; t += THREAD_STARTING_RETRY_MS) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(THREAD_STARTING_RETRY_MS)
      })
    }
    await waitFor(() => expect(result.current.readFailed).toBe('starting'))
    expect(result.current.starting).toBe(false)
    expect(result.current.loaded).toBe(true)
    const reads = daemonCliGet.mock.calls.length
    expect(reads).toBeGreaterThanOrEqual(THREAD_STARTING_WAIT_MS / THREAD_STARTING_RETRY_MS)
    // No more reads by themselves once it has failed.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(THREAD_STARTING_RETRY_MS * 3)
    })
    expect(daemonCliGet.mock.calls.length).toBe(reads)
    act(() => result.current.retry())
    await waitFor(() => expect(result.current.starting).toBe(true))
    expect(result.current.readFailed).toBeNull()
  })

  it('a Thread that is missing (not_found, no starting) fails at once', async () => {
    const { DaemonHttpError } = await import('@/lib/daemon-http-error')
    daemonCliGet.mockRejectedValue(
      new DaemonHttpError('no Primary conversation', 404, 'not_found', { code: 'not_found', hint: 'no Primary conversation', reason: 'not_found' }),
    )
    const { result } = renderHook(() => useOverlayThread({ scope: primaryScope(), addr: 'gone', conversationId: null, enabled: true }))
    await waitFor(() => expect(result.current.readFailed).toBe('not_found'))
    expect(result.current.starting).toBe(false)
  })
})
