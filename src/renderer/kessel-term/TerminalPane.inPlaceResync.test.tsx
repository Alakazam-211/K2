// @vitest-environment jsdom
// R1 (plan-kessel-polish-windows-redraw-v2 §B.1): a soft-resync on a live
// grid socket asks the daemon for a fresh snapshot in place instead of
// redialing; a server without `grid-resync-v1` redials as before; a refresh
// nobody answers falls back to exactly one dial. The real TerminalPane under
// jsdom; only its I/O boundaries are mocked (the TerminalPane.hiddenPaint
// set). The fallback timeout is shortened here; its real value is pinned in
// gridResync.test.ts.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, waitFor } from '@testing-library/react'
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
    onmessage: ((e: { data: string }) => void) | null
  }>,
  resyncSupported: true,
}))

vi.mock('@/lib/grid-dial-queue', () => ({
  gridDialBackoffRemainingMs: () => 0,
  openQueuedGridWebSocket: vi.fn(async () => {
    const socket = {
      readyState: 1,
      binaryType: 'blob',
      sent: [] as string[],
      onmessage: null as ((e: { data: string }) => void) | null,
      onopen: null,
      onerror: null,
      onclose: null,
      send(data: string) {
        this.sent.push(data)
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
  useSettingsStore.setState({ settingsOpen: false })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

function pane(): React.JSX.Element {
  return (
    <TabVisibilityContext.Provider value={true}>
      <TerminalPane terminalId="resync-test" cwd="/tmp/ws" />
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
function deliver(i: number, data: string): void {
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
