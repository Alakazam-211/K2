// @vitest-environment jsdom
// R1 (plan-kessel-polish-windows-redraw-v2 §B.1): a soft-resync on a live
// grid socket asks the daemon for a fresh snapshot in place instead of
// redialing; a server without `grid-resync-v1` redials as before; a refresh
// nobody answers falls back to exactly one dial; a same-version full (JSON
// or k1) answers it; hidden, retained and replaced sockets never leave a
// stale timer; a failed keystroke is never sent again. The real TerminalPane under
// jsdom; only its I/O boundaries are mocked (the TerminalPane.hiddenPaint
// set). The fallback timeout is shortened here; its real value is pinned in
// gridResync.test.ts.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, waitFor } from '@testing-library/react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'

const TIMEOUT = 120
vi.mock('./gridResync', async (importOriginal) => {
  const real = await importOriginal<typeof import('./gridResync')>()
  return { ...real, createInPlaceResync: () => real.createInPlaceResync(undefined, TIMEOUT) }
})

const h = vi.hoisted(() => ({
  sockets: [] as Array<{
    sent: string[]
    readyState: number
    closed: number
    onmessage: ((e: { data: string | ArrayBuffer }) => void) | null
    onclose: ((e: { code: number; wasClean: boolean; reason: string }) => void) | null
  }>,
  resyncSupported: true,
  /** Sockets throw on an input send (the attempt is still recorded). */
  throwOnInput: false,
  /** While set, a dial waits for this promise (its dial slot). */
  dialGate: null as Promise<void> | null,
  /** Dials that were aborted while waiting for their slot. */
  abortedDials: 0,
}))

vi.mock('@/lib/grid-dial-queue', () => ({
  gridDialBackoffRemainingMs: () => 0,
  openQueuedGridWebSocket: vi.fn(async (
    _scope: unknown,
    _url: string,
    opts?: { signal?: AbortSignal; beforeDial?: () => void },
  ) => {
    if (h.dialGate) {
      await h.dialGate
      if (opts?.signal?.aborted) {
        h.abortedDials += 1
        throw new Error('grid-dial-aborted')
      }
    }
    // The real queue closes the prior socket once the slot is granted.
    opts?.beforeDial?.()
    const socket = {
      readyState: 1,
      binaryType: 'blob',
      sent: [] as string[],
      onmessage: null as ((e: { data: string | ArrayBuffer }) => void) | null,
      onopen: null,
      onerror: null,
      onclose: null as ((e: { code: number; wasClean: boolean; reason: string }) => void) | null,
      send(data: string) {
        this.sent.push(data)
        if (h.throwOnInput && (JSON.parse(data) as { action?: string }).action === 'input') {
          throw new Error('InvalidStateError')
        }
      },
      closed: 0,
      close() {
        this.closed += 1
        this.readyState = 3
      },
    }
    h.sockets.push(socket)
    return socket
  }),
}))

vi.mock('./webgl/webglPainter', () => ({
  createWebglPainter: () => ({
    mount: () => {},
    setMetrics: () => {},
    render: () => {},
    onFatal: () => {},
    dispose: () => {},
  }),
}))

vi.mock('@/components/SessionView/ThreadOverlayColumn', async () => {
  const React = await import('react')
  return {
    ThreadOverlayColumn: () => {
      return React.createElement('textarea', { 'data-testid': 'stub-thread-box' })
    },
  }
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
// Dynamically imported by the drag-drop effect — must be inert or the
// real module's transformCallback rejects outside any test body.
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => undefined),
  daemonCliPost: vi.fn(async () => undefined),
}))
// Same module TerminalPane imports as '../kessel/daemon-ws' — this test
// file lives in the same directory, so the specifier resolves identically.
vi.mock('../kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9, token: 'tok', host: '127.0.0.1' })),
  invalidateDaemonWs: vi.fn(),
  daemonHttpBase: () => 'http://127.0.0.1:9',
  daemonWsBase: () => 'ws://127.0.0.1:9',
}))
vi.mock('@/lib/remote-session', () => ({
  isPossibleAuthFailure: () => false,
  isPasswordChangeRequired: () => false,
  requirePasswordRotation: vi.fn(),
  reviveRemoteSession: vi.fn(async () => 'still-valid'),
}))
vi.mock('@/lib/file-drag', () => ({
  bracketPaste: (t: string) => t,
  isImagePath: () => false,
  quotePathForImageDrop: (p: string) => p,
}))
vi.mock('@/lib/handle-remote-drop', () => ({
  executeRemoteDrop: vi.fn(async () => undefined),
}))
vi.mock('@/components/Terminal/TerminalComposeBar', () => ({
  TerminalComposeBar: () => null,
}))

// Stores — selector-hook and/or getState() shapes, matching how
// TerminalPane consumes each one.
vi.mock('@/stores/terminal-settings', () => {
  const state = {
    fontSize: 13,
    linkClickMode: 'click',
    painter: 'dom',
    openLinksInSplitPane: false,
  }
  return {
    useTerminalSettingsStore: Object.assign(
      (sel: (s: typeof state) => unknown) => sel(state),
      { getState: () => state },
    ),
  }
})
const tabsApi = vi.hoisted(() => ({
  releasePaneOwnedElsewhere: vi.fn(),
}))
vi.mock('@/stores/tabs', () => ({
  useTabsStore: {
    getState: () => ({
      setTerminalSandboxBackend: vi.fn(),
      setTerminalConversationId: vi.fn(),
      setTabTitle: vi.fn(),
      tabs: [],
      extraGroups: [],
      releasePaneOwnedElsewhere: tabsApi.releasePaneOwnedElsewhere,
    }),
  },
}))
vi.mock('@/stores/window-focus', () => ({
  useWindowFocusStore: {
    getState: () => ({ isFocused: true }),
    subscribe: () => () => undefined,
  },
}))
vi.mock('@/stores/session-labels', () => ({
  useSessionLabelsStore: {
    getState: () => ({ setSessionLabel: vi.fn() }),
  },
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: {
    getState: () => ({
      agents: new Map(),
    }),
  },
}))
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: {
    getState: () => ({ activeHost: 'local' }),
  },
  // S5 — the window-mode store (imported via TerminalPane) registers a
  // host-switch listener at module scope.
  onActiveHostChange: () => () => {},
}))



import { TerminalPane } from './TerminalPane'
import { renderInRoom, fixedStore, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'
import { useSettingsStore } from '@/stores/settings'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { emitSoftResync, SOFT_RESYNC_COALESCE_MS } from '@/lib/soft-resync'

/** The window's scope, with `grid-resync-v1` as the test says. */
const scope: ServerScope = Object.assign(Object.create(primaryScope()) as ServerScope, {
  serverSupports: (f: Parameters<ServerScope['serverSupports']>[0]) =>
    f === 'grid-resync-v1' ? h.resyncSupported : primaryScope().serverSupports(f),
})

const room = testRoom({
  tabs: useTabsStore,
  activity: { setViewing: vi.fn() },
  presence: fixedStore({ roster: [], supported: true }),
  scope,
})

class StubResizeObserver {
  constructor(public cb: ResizeObserverCallback) {}
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}
class StubWebSocket {
  static CONNECTING = 0
  static OPEN = 1
  static CLOSING = 2
  static CLOSED = 3
  readyState = 0
  send(): void {}
  close(): void {}
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', StubWebSocket)
  globalThis.fetch = vi.fn(async () => ({
    ok: true,
    status: 200,
    json: async () => ({ sessionId: 's1', agentName: 'tab-test', cols: 0, rows: 0, reused: false }),
    text: async () => '',
  })) as unknown as typeof fetch
  h.sockets = []
  h.resyncSupported = true
  h.throwOnInput = false
  h.dialGate = null
  h.abortedDials = 0
  useSettingsStore.setState({ settingsOpen: false })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

function pane(opts: { visible?: boolean; retain?: boolean } = {}): React.JSX.Element {
  return (
    <TabVisibilityContext.Provider value={opts.visible ?? true}>
      <TerminalPane terminalId="resync-test" cwd="/tmp/ws" retainWhileHidden={opts.retain} />
    </TabVisibilityContext.Provider>
  )
}

const run = (text: string) => ({ text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false })
let version = 1
function snapshotFrame(text: string): string {
  version += 1
  return JSON.stringify({
    event: 'snapshot',
    payload: {
      paneId: 'p', cols: 80, rows: 24,
      grid: Array.from({ length: 24 }, (_, i) => [run(i === 0 ? text : '')]),
      scrollback: [], cursor: { row: 0, col: 0, visible: true }, version, displayOffset: 0,
      mouseReport: false, sgrMouse: false, altScreen: false,
    },
  })
}
/** A k1 binary snapshot (the gridWire.ts layout), one run per row. */
function k1Snapshot(text: string, v: number): ArrayBuffer {
  const enc = new TextEncoder()
  const parts: number[] = []
  const u8 = (n: number) => parts.push(n & 0xff)
  const u16 = (n: number) => { u8(n); u8(n >> 8) }
  const u32 = (n: number) => { u16(n & 0xffff); u16((n >>> 16) & 0xffff) }
  const u64 = (n: number) => { u32(n); u32(0) }
  const str = (t: string) => { const b = enc.encode(t); u16(b.length); for (const x of b) u8(x) }
  u8(0x6b); u8(1); u8(1)
  str('p'); u16(80); u16(24); u64(v); u32(0)
  u16(0); u16(0); u8(1) // cursor
  u8(0) // mode bits
  u32(24)
  for (let i = 0; i < 24; i++) {
    u16(1); str(i === 0 ? text : ''); u32(0xffffffff); u32(0xffffffff); u8(0)
  }
  u32(0) // scrollback
  return new Uint8Array(parts).buffer
}
/** The same-version JSON full: the daemon's refresh is stamped with the
 *  version the viewer already has. */
function snapshotAt(text: string, v: number): string {
  return JSON.stringify({
    event: 'snapshot',
    payload: {
      paneId: 'p', cols: 80, rows: 24,
      grid: Array.from({ length: 24 }, (_, i) => [run(i === 0 ? text : '')]),
      scrollback: [], cursor: { row: 0, col: 0, visible: true }, version: v, displayOffset: 0,
      mouseReport: false, sgrMouse: false, altScreen: false,
    },
  })
}
/** The grid text the DOM painter has committed. */
const drawn = (): string => document.querySelector('[data-terminal-container]')?.textContent ?? ''
async function frame(): Promise<void> {
  await wait(40)
}
async function softResync(): Promise<void> {
  await act(async () => {
    emitSoftResync('recovery-connected')
  })
  await wait(SOFT_RESYNC_COALESCE_MS + 20)
}
function deliver(i: number, data: string | ArrayBuffer): void {
  act(() => {
    h.sockets[i].onmessage?.({ data })
  })
}
async function wait(ms: number): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms))
  })
}
async function connected(): Promise<void> {
  await waitFor(() => expect(h.sockets.length).toBe(1))
  await waitFor(() => expect(h.sockets[0].onmessage).toBeTruthy())
  deliver(0, snapshotFrame('attach'))
}
const resyncsSent = (i: number): number =>
  h.sockets[i].sent.filter((s) => (JSON.parse(s) as { action?: string }).action === 'resync').length
const inputsSent = (i: number): number =>
  h.sockets[i].sent.filter((s) => (JSON.parse(s) as { action?: string }).action === 'input').length

describe('soft-resync on a live grid socket', () => {
  it('refreshes in place on a server with grid-resync-v1: no new dial', async () => {
    renderInRoom(room, pane())
    await connected()
    await act(async () => {
      emitSoftResync('recovery-connected')
      emitSoftResync('events-reopen')
    })
    await wait(SOFT_RESYNC_COALESCE_MS + 20)
    expect(resyncsSent(0)).toBe(1)
    deliver(0, snapshotFrame('refreshed'))
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(1)
    expect(h.sockets[0].closed).toBe(0)
    expect(inputsSent(0)).toBe(0)
  })

  it('an unanswered refresh (half-open socket, or a server ignoring it) falls back to exactly one dial', async () => {
    renderInRoom(room, pane())
    await connected()
    await act(async () => {
      emitSoftResync('recovery-connected')
    })
    await wait(SOFT_RESYNC_COALESCE_MS + 20)
    expect(resyncsSent(0)).toBe(1)
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(2)
    expect(resyncsSent(1)).toBe(0)
    expect(inputsSent(0) + inputsSent(1)).toBe(0)
  })

  it('a server without grid-resync-v1 redials as before and is sent no resync', async () => {
    h.resyncSupported = false
    renderInRoom(room, pane())
    await connected()
    await act(async () => {
      emitSoftResync('recovery-connected')
    })
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    expect(resyncsSent(0)).toBe(0)
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(2)
  })
})

describe('in-place refresh: answers, hidden panes and stale timers', () => {
  it('a same-version JSON full answers it and is painted', async () => {
    renderInRoom(room, pane())
    await connected()
    await frame()
    await softResync()
    expect(resyncsSent(0)).toBe(1)
    // The refresh carries the version the pane already has.
    deliver(0, snapshotAt('same-version-json', version))
    await frame()
    expect(drawn()).toContain('same-version-json')
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(1)
  })

  it('a same-version k1 full answers it and is painted', async () => {
    renderInRoom(room, pane())
    await connected()
    deliver(0, k1Snapshot('k1-attach', 50))
    await frame()
    await softResync()
    expect(resyncsSent(0)).toBe(1)
    deliver(0, k1Snapshot('same-version-k1', 50))
    await frame()
    expect(drawn()).toContain('same-version-k1')
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(1)
  })

  it('a hidden (not retained) pane neither refreshes nor dials', async () => {
    const { rerender } = renderInRoom(room, pane())
    await connected()
    rerender(pane({ visible: false }))
    await waitFor(() => expect(h.sockets[0].closed).toBe(1))
    await softResync()
    await wait(TIMEOUT * 3)
    expect(resyncsSent(0)).toBe(0)
    expect(h.sockets).toHaveLength(1)
  })

  it('hiding during the wait cancels the timer: no dial while parked, one on show', async () => {
    const { rerender } = renderInRoom(room, pane())
    await connected()
    await softResync()
    expect(resyncsSent(0)).toBe(1)
    rerender(pane({ visible: false }))
    await waitFor(() => expect(h.sockets[0].closed).toBe(1))
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(1)
    rerender(pane({ visible: true }))
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(2)
  })

  it('a retained hidden pane refreshes in place; the full cancels the timer without a paint', async () => {
    const { rerender } = renderInRoom(room, pane({ retain: true }))
    await connected()
    rerender(pane({ visible: false, retain: true }))
    await wait(50)
    expect(h.sockets[0].closed).toBe(0)
    await softResync()
    expect(resyncsSent(0)).toBe(1)
    deliver(0, snapshotAt('retained-refresh', version))
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(1)
    expect(h.sockets[0].closed).toBe(0)
  })

  it('a socket replaced during the wait leaves no stale timeout behind', async () => {
    renderInRoom(room, pane())
    await connected()
    await softResync()
    expect(resyncsSent(0)).toBe(1)
    act(() => {
      h.sockets[0].readyState = 3
      h.sockets[0].onclose?.({ code: 1006, wasClean: false, reason: '' })
    })
    await waitFor(() => expect(h.sockets).toHaveLength(2), { timeout: 3_000 })
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(2)
  })

  it('resync_deferred keeps a healthy socket past the timeout; resync_refused dials once', async () => {
    renderInRoom(room, pane())
    await connected()
    await softResync()
    deliver(0, JSON.stringify({ event: 'resync_deferred', payload: { retry_after_ms: TIMEOUT * 3 } }))
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(1)
    deliver(0, snapshotAt('deferred-refresh', version))
    await wait(TIMEOUT * 5)
    expect(h.sockets).toHaveLength(1)

    await softResync()
    expect(resyncsSent(0)).toBe(2)
    deliver(0, JSON.stringify({ event: 'resync_refused', payload: { reason: 'too_large' } }))
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    await wait(TIMEOUT * 3)
    expect(h.sockets).toHaveLength(2)
  })
})

describe('a failed keystroke', () => {
  it('is never sent again: not on the replacement socket, not after a refresh', async () => {
    renderInRoom(room, pane())
    await connected()
    await waitFor(() => expect(document.querySelector('textarea')).toBeTruthy())
    const input = document.querySelector('textarea') as HTMLTextAreaElement
    h.throwOnInput = true
    fireEvent.keyDown(input, { key: 'ArrowLeft', code: 'ArrowLeft' })
    expect(inputsSent(0)).toBe(1) // attempted once, and it threw
    h.throwOnInput = false
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    // The replacement's first full, then an in-place refresh's full.
    deliver(1, snapshotFrame('replacement'))
    await frame()
    await softResync()
    expect(resyncsSent(1)).toBe(1)
    deliver(1, snapshotAt('refreshed', version))
    await wait(TIMEOUT * 2)
    expect(inputsSent(1)).toBe(0)
    expect(inputsSent(0)).toBe(1)
    expect(h.sockets).toHaveLength(2)
  })

  it('typed while the socket was dead (never attempted) is sent once on the replacement', async () => {
    renderInRoom(room, pane())
    await connected()
    await waitFor(() => expect(document.querySelector('textarea')).toBeTruthy())
    const input = document.querySelector('textarea') as HTMLTextAreaElement
    h.sockets[0].readyState = 3
    fireEvent.keyDown(input, { key: 'ArrowLeft', code: 'ArrowLeft' })
    expect(inputsSent(0)).toBe(0)
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    deliver(1, snapshotFrame('replacement'))
    deliver(1, snapshotFrame('another full'))
    await frame()
    expect(inputsSent(1)).toBe(1)
  })
})

describe('a replacement dial waiting for its slot', () => {
  it('survives a lifecycle open meanwhile, dials once, and in-place refresh works after', async () => {
    h.resyncSupported = false
    const { rerender } = renderInRoom(room, pane())
    await connected()
    // Hold the next dial in the queue.
    let release!: () => void
    h.dialGate = new Promise<void>((r) => {
      release = r
    })
    // Fallback reconnect (#1), waiting for its slot: the old socket is
    // still OPEN and still the pane's socket.
    await softResync()
    expect(h.sockets).toHaveLength(1)
    // A lifecycle open (#2) runs while #1 waits: the grid-WS effect
    // re-runs on a dependency change.
    rerender(pane({ retain: true }))
    await wait(30)
    // #1 gets its slot and completes: exactly one new socket.
    h.dialGate = null
    await act(async () => {
      release()
    })
    await waitFor(() => expect(h.sockets).toHaveLength(2))
    expect(h.abortedDials).toBe(0)
    expect(h.sockets[0].closed).toBe(1)
    await wait(TIMEOUT * 2)
    expect(h.sockets).toHaveLength(2)

    // The replacement landed: the pending flag is clear, so a soft-resync
    // on the new socket refreshes in place.
    h.resyncSupported = true
    await waitFor(() => expect(h.sockets[1].onmessage).toBeTruthy())
    deliver(1, snapshotFrame('replacement'))
    await softResync()
    expect(resyncsSent(1)).toBe(1)
    expect(h.sockets).toHaveLength(2)
  })
})

