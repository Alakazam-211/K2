// @vitest-environment jsdom
// 0.47.1, the real TerminalPane under jsdom (I/O boundaries mocked as in
// TerminalPane.macTextShortcuts.test.tsx): a restored `k2 terminal spawn`
// tab whose command already ran shows the closed state the daemon answers
// with, sends one spawn POST, never a command, and never starts anything.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, waitFor } from '@testing-library/react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'

const h = vi.hoisted(() => ({
  sockets: [] as Array<{ sent: string[]; onmessage: ((e: { data: string }) => void) | null }>,
}))

vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
  readText: vi.fn(async () => ''),
  writeText: vi.fn(async () => undefined),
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
      close() {
        this.readyState = 3
      },
    }
    h.sockets.push(socket)
    return socket
  }),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => undefined),
  daemonCliPost: vi.fn(async () => undefined),
}))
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
vi.mock('@/lib/handle-remote-drop', () => ({ executeRemoteDrop: vi.fn(async () => undefined) }))
vi.mock('@/components/Terminal/TerminalComposeBar', () => ({ TerminalComposeBar: () => null }))
vi.mock('@/stores/terminal-settings', () => {
  const state = { fontSize: 13, linkClickMode: 'click', painter: 'dom', openLinksInSplitPane: false }
  return {
    useTerminalSettingsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }),
  }
})
vi.mock('@/stores/tabs', () => ({
  useTabsStore: {
    getState: () => ({
      setTerminalSandboxBackend: vi.fn(),
      setTerminalConversationId: vi.fn(),
      setTabTitle: vi.fn(),
      tabs: [],
      extraGroups: [],
      releasePaneOwnedElsewhere: vi.fn(),
    }),
  },
}))
vi.mock('@/stores/window-focus', () => ({
  useWindowFocusStore: { getState: () => ({ isFocused: true }), subscribe: () => () => undefined },
}))
vi.mock('@/stores/session-labels', () => ({
  useSessionLabelsStore: { getState: () => ({ setSessionLabel: vi.fn() }) },
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: { getState: () => ({ agents: new Map() }) },
}))
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: { getState: () => ({ activeHost: 'local' }) },
  onActiveHostChange: () => () => {},
}))

import { TerminalPane } from './TerminalPane'
import { fixedStore, renderInRoom, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'

const room = testRoom({
  tabs: useTabsStore,
  activity: { setViewing: vi.fn() },
  presence: fixedStore({ roster: [], supported: true }),
})

class StubResizeObserver {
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
  close(): void {
    this.readyState = 3
  }
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', StubResizeObserver)
  vi.stubGlobal('WebSocket', StubWebSocket)
  h.sockets = []
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

describe('a restored k2 terminal spawn tab', () => {
  it('shows that its command already ran, and starts nothing', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: { body?: string }) => ({
      ok: false,
      status: 409,
      json: async () => ({}),
      text: async () =>
        JSON.stringify({
          error: 'spawn_already_ran',
          agent_name: 'terminal-k2-deadbeef',
          message: "This command already ran, and it won't run again.",
        }),
    }))
    globalThis.fetch = fetchMock as unknown as typeof fetch
    renderInRoom(
      room,
      <TabVisibilityContext.Provider value={true}>
        <TerminalPane terminalId="pg-restored" cwd="/tmp/ws" attachAgentName="terminal-k2-deadbeef" />
      </TabVisibilityContext.Provider>,
    )
    const box = await waitFor(() => {
      const el = document.querySelector('[data-testid="terminal-pane-error"]')
      expect(el).toBeTruthy()
      return el as HTMLElement
    })
    expect(box.textContent).toContain("This command already ran, and it won't run again.")
    expect(box.textContent).not.toContain('409')
    // Wait past a retry window: one POST, under the spawn key, with no command.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 400))
    })
    const posts = fetchMock.mock.calls.filter((c) => String(c[0]).includes('/cli/sessions/v2/spawn'))
    expect(posts.length).toBe(1)
    const body = JSON.parse(String(posts[0][1]?.body)) as { agent_name: string; command: unknown }
    expect(body.agent_name).toBe('terminal-k2-deadbeef')
    expect(body.command).toBeNull()
    expect(h.sockets.length).toBe(0)
  })
})
