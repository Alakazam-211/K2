// @vitest-environment jsdom
// The terminal's right-click menu (terminalContextMenu.ts): a right-click
// over a Kessel terminal opens K2's Copy / Paste / Select All / Clear menu and the
// webview's page menu is prevented. Copy is off with no selection and
// copies the selection otherwise; Paste runs the keyboard paste path (the
// clipboard read → sendInput, seen here as the socket's input frame); a
// pane in view mode shows Paste off. The real TerminalPane under jsdom with
// the I/O boundaries of TerminalPane.macTextShortcuts.test.tsx mocked.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, configure, fireEvent, waitFor } from '@testing-library/react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'

// On a busy machine running the whole suite, the async clipboard path can
// take longer than waitFor's 1 s default (one release gate failed on it).
configure({ asyncUtilTimeout: 5_000 })

const h = vi.hoisted(() => ({
  sockets: [] as Array<{ sent: string[]; onmessage: ((e: { data: string }) => void) | null }>,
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
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
  readText: vi.fn(async () => 'echo pasted'),
  writeText: vi.fn(async () => undefined),
}))
// Real cell metrics (jsdom measures text as 0×0), so a press over the grid
// maps to a cell and a forwarded one would be encoded and sent.
vi.mock('./measurePaneFit', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./measurePaneFit')>()),
  probeCellMetrics: () => ({ width: 8, height: 16 }),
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
import { useContextMenuStore } from '@/stores/context-menu'
import { useWindowModeStore } from '@/stores/window-mode'
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager'
import ContextMenu from '@/components/ContextMenu/ContextMenu'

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

function run(text: string) {
  return { text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false }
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
  useWindowModeStore.setState({ mode: 'claimer', resolved: false })
})

afterEach(() => {
  useContextMenuStore.getState().close()
  window.getSelection()?.removeAllRanges()
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
})

/** Mount a pane (and the app's menu) and feed it a snapshot whose first
 *  rows read `lines`. Returns the pane's grid container. */
async function readyPane(lines: string[], opts: { mouseReport?: boolean } = {}): Promise<HTMLElement> {
  renderInRoom(
    room,
    <TabVisibilityContext.Provider value={true}>
      <TerminalPane terminalId="pg-context-menu" cwd="/tmp/ws" />
      <ContextMenu />
    </TabVisibilityContext.Provider>,
  )
  await waitFor(() => expect(h.sockets.length).toBe(1))
  await waitFor(() => expect(h.sockets[0].onmessage).toBeTruthy())
  act(() => {
    h.sockets[0].onmessage?.({
      data: JSON.stringify({
        event: 'snapshot',
        payload: {
          paneId: 'p',
          cols: 80,
          rows: 24,
          grid: lines.map((l) => [run(l)]),
          scrollback: [],
          cursor: { row: 0, col: 0, visible: true },
          version: 1,
          displayOffset: 0,
          mouseReport: opts.mouseReport === true,
          sgrMouse: opts.mouseReport === true,
          altScreen: false,
        },
      }),
    })
  })
  await waitFor(() => expect(document.querySelector('[data-abs-row="0"]')).toBeTruthy())
  return document.querySelector('[data-terminal-container]') as HTMLElement
}

/** The text of every input frame the pane sent. */
function typed(): string[] {
  return h.sockets[0].sent
    .map((x) => JSON.parse(x) as { action?: string; text?: string })
    .filter((m) => m.action === 'input')
    .map((m) => m.text ?? '')
}

function rightClick(el: Element): MouseEvent {
  const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2, clientX: 20, clientY: 20 })
  act(() => {
    el.dispatchEvent(ev)
  })
  return ev
}

function row(id: string): HTMLButtonElement {
  const el = document.querySelector(`[data-context-menu-item="${id}"]`)
  if (!el) throw new Error(`no menu row ${id}`)
  return el as HTMLButtonElement
}

/** Select `from..to` of row 0's text, as a drag would. */
function selectInRow0(from: number, to: number): void {
  const rowDiv = document.querySelector('[data-abs-row="0"]') as HTMLElement
  const walker = document.createTreeWalker(rowDiv, NodeFilter.SHOW_TEXT)
  const textNode = walker.nextNode() as Text
  const range = document.createRange()
  range.setStart(textNode, from)
  range.setEnd(textNode, to)
  const sel = window.getSelection() as Selection
  sel.removeAllRanges()
  sel.addRange(range)
}

describe('terminal right-click menu', () => {
  it('opens over the terminal and prevents the webview menu', async () => {
    const pane = await readyPane(['hello world'])
    const ev = rightClick(pane.querySelector('[data-abs-row="0"]') as Element)
    expect(ev.defaultPrevented).toBe(true)
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(useContextMenuStore.getState().items.map((i) => i.label)).toEqual(['Copy', 'Paste', '', 'Select All', 'Clear'])
  })

  it('opens even while the app reports the mouse, and forwards nothing', async () => {
    const pane = await readyPane(['hello world'], { mouseReport: true })
    const target = pane.querySelector('[data-abs-row="0"]') as Element
    // A left press still belongs to the app (the gate is live here).
    fireEvent.mouseDown(target, { button: 0, clientX: 20, clientY: 20 })
    fireEvent.mouseUp(window, { button: 0, clientX: 20, clientY: 20 })
    expect(typed().filter((t) => t.startsWith('\x1b[<0;'))).not.toEqual([])
    fireEvent.mouseDown(target, { button: 2, clientX: 20, clientY: 20 })
    const ev = rightClick(target)
    expect(ev.defaultPrevented).toBe(true)
    expect(useContextMenuStore.getState().isOpen).toBe(true)
    expect(typed().filter((t) => t.startsWith('\x1b[<2;'))).toEqual([])
  })

  it('Copy is off with no selection', async () => {
    const pane = await readyPane(['hello world'])
    rightClick(pane)
    expect(row('terminal-copy').getAttribute('aria-disabled')).toBe('true')
    fireEvent.click(row('terminal-copy'))
    expect(writeText).not.toHaveBeenCalled()
  })

  it('Copy copies the selection as the keyboard copy builds it', async () => {
    const pane = await readyPane(['hello world', 'second'])
    selectInRow0(0, 5)
    rightClick(pane)
    expect(row('terminal-copy').getAttribute('aria-disabled')).toBeNull()
    fireEvent.click(row('terminal-copy'))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('hello'))
    // The same text the copy event (⌘C) puts on the clipboard.
    const data = new Map<string, string>()
    const copyEv = new Event('copy', { bubbles: true, cancelable: true }) as ClipboardEvent
    Object.defineProperty(copyEv, 'clipboardData', { value: { setData: (k: string, v: string) => data.set(k, v) } })
    act(() => {
      pane.dispatchEvent(copyEv)
    })
    expect(data.get('text/plain')).toBe('hello')
  })

  it('Paste sends the clipboard through the keyboard paste path', async () => {
    const pane = await readyPane(['hello world'])
    rightClick(pane)
    expect(row('terminal-paste').getAttribute('aria-disabled')).toBeNull()
    fireEvent.click(row('terminal-paste'))
    await waitFor(() => expect(typed()).toContain('echo pasted'))
    expect(readText).toHaveBeenCalledTimes(1)
  })

  it('Clear sends Ctrl+L to the program', async () => {
    const pane = await readyPane(['hello world'])
    rightClick(pane)
    fireEvent.click(row('terminal-clear'))
    await waitFor(() => expect(typed()).toEqual(['\x0c']))
  })

  it('a pane in view mode shows Paste and Clear off and sends nothing', async () => {
    const pane = await readyPane(['hello world'])
    act(() => useWindowModeStore.setState({ mode: 'viewer', resolved: true }))
    rightClick(pane)
    expect(row('terminal-paste').getAttribute('aria-disabled')).toBe('true')
    fireEvent.click(row('terminal-paste'))
    expect(row('terminal-clear').getAttribute('aria-disabled')).toBe('true')
    fireEvent.click(row('terminal-clear'))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0))
    })
    expect(readText).not.toHaveBeenCalled()
    expect(typed()).toEqual([])
  })

  it('Select All then Copy copies the whole buffer', async () => {
    const pane = await readyPane(['hello world', 'second'])
    rightClick(pane)
    fireEvent.click(row('terminal-select-all'))
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0))
    })
    expect(window.getSelection()?.isCollapsed).toBe(false)
    rightClick(pane)
    expect(row('terminal-copy').getAttribute('aria-disabled')).toBeNull()
    fireEvent.click(row('terminal-copy'))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('hello world\nsecond'))
  })
})
