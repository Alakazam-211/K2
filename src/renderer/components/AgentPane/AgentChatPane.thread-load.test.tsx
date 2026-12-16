// @vitest-environment jsdom
// Remote Thread load: Thread starts beside ensure-pinned-chat without waiting.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { useEffect } from 'react'
import { sessionViewTabStorageKey } from '@/components/SessionView/sessionViewTab'
import { configureAgentChatPaneTest, createAgentChatRoom, EMPTY_PRESENCE, FakeWS, makeEnsureHelpers, mountEnsure, resetAgentChatPaneHarness } from './AgentChatPane.test-helpers'

configureAgentChatPaneTest()

// ── Hoisted spies / controllable state ───────────────────────────────────

const h = vi.hoisted(() => {
  // Typed mock signatures so `.mock.calls` carries the (route, body) args
  // — avoids the zero-arg-tuple TS errors a bare `vi.fn(async () => …)`
  // produces when its calls are indexed.
  const daemonCliPost = vi.fn<(route: string, body?: unknown) => Promise<unknown>>(
    async () => ({
      sessionId: 'sess-1',
      claudeSessionId: 'claude-1',
      resumedExisting: true,
      command: 'claude',
      args: ['--resume', 'claude-1'],
      cols: 120,
      rows: 40,
      reused: false,
    }),
  )
  const daemonCliGet = vi.fn<(route: string, params?: unknown) => Promise<unknown>>(
    async (route: string) => {
      if (route === 'chat/list') return []
      if (route === 'chat/custom-names') return {}
      if (route === 'workspace/resume-chat-args') {
        return { command: 'claude', args: ['--resume', 'claude-legacy'], cwd: '/ws', resumeSession: 'claude-legacy', resumedExisting: true }
      }
      if (route === 'thread') return { ok: true, conversation_id: 'claude-1', items: [] }
      if (route === 'workspace/handle') return { handle: 'sales' }
      if (route === 'sessions/list-for-workspace') {
        return [{ kind: 'canonical', handle: 'sales', agentName: 'proj-1' }]
      }
      return undefined
    },
  )
  return {
    supported: { value: true },
    daemonCliPost,
    daemonCliGet,
    // session-events subscription handlers captured here so tests can fire
    // SessionAdded / SessionRemoved at will.
    sessionHandlers: { current: null as null | {
      onAdded?: (e: unknown) => void
      onRemoved?: (e: unknown) => void
    } },
    unsubscribe: vi.fn(),
    // Probe TerminalPane props.
    terminalProps: { current: null as null | Record<string, unknown> },
    // #689 — TerminalPane mount counter. A remount (key bump) unmounts +
    // mounts a fresh instance, incrementing this. A no-op (no key change)
    // leaves it untouched. Lets the tests prove the attachNonce guard.
    terminalMountCount: { value: 0 },
    // Pinned-chat retention — controllable canonical-Active mirror. The
    // daemon-owned path derives `retainWhileHidden` from membership here.
    activeIds: { value: new Set<string>() },
    // Slice 4 — host-aware set-chat-session client (workspace-agent.ts).
    // The dropdown switch persists the picked session id + PROVIDER
    // through this, no longer via a raw daemonCliGet call.
    setChatSession: vi.fn<(project: string, sessionId: string, provider?: string, thread?: string) => Promise<void>>(
      async () => undefined,
    ),
    resumeChatArgs: vi.fn(async () => ({
      command: 'claude',
      args: ['--resume', 'claude-legacy'],
      cwd: '/ws',
      resumeSession: 'claude-legacy',
      resumedExisting: true,
    })),
    stampAgentSessionId: vi.fn(),
    addTabToGroup: vi.fn(() => 'pane-should-not-exist'),
    // `sessions/lookup-by-agent`'s answer: the agent's session is running.
    alive: { value: true },
    lookups: { value: 0 },
  }
})

// Thread view's header lazy-loads the picture (the presence + Home avatar stores).
vi.mock('@/components/Thread/ThreadSenderAvatars', () => ({ AgentAvatar: () => null }))
vi.mock('@/lib/server-capabilities', () => ({
  useServerSupports: () => h.supported.value,
  serverSupports: () => h.supported.value,
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliPost: primaryOnly(h.daemonCliPost),
    // `sessions/lookup-by-agent` (a Thread or Chatter view asks it instead
    // of ensuring) answers from `h.alive` whatever a test's GET mock is.
    daemonCliGet: primaryOnly((route: string, params?: unknown) => {
      if (route === 'sessions/lookup-by-agent') {
        h.lookups.value += 1
        return Promise.resolve({ agentName: 'proj-1', sessionId: h.alive.value ? 'sess-1' : null, sessionAlive: h.alive.value })
      }
      return h.daemonCliGet(route, params)
    }),
  }
})

vi.mock('@/stores/session-events', async () => {
  // Home M1: every subscription takes the server scope first; these
  // mocks fail loudly unless it is the primary scope.
  const { expectPrimaryScope } = await import('@/test-utils/scope')
  return {
    subscribeToWorkspaceSessionEvents: (scope: unknown, _path: string, handlers: unknown) => {
      expectPrimaryScope(scope)
      h.sessionHandlers.current = handlers as never
      return h.unsubscribe
    },
    onChatHistoryChanged: () => () => {},
    // The header's agent name follows a rename made by anyone.
    onAgentIdentityChanged: () => () => {},
    // The chat header's Token picker refetches on this event.
    onLlmAccountsChanged: () => () => {},
    onSubscriptionUsageChanged: () => () => {},
    // The Thread shown while the pinned Chat is ensured (remote Thread
    // load Fix 1) asks who is viewing.
    onNotifyPrefsChanged: () => () => {},
  }
})

vi.mock('@/kessel-term/TerminalPane', async () => {
  return {
    TerminalPane: (props: Record<string, unknown>) => {
      h.terminalProps.current = props
      // Count mounts so a test can detect a remount (key bump). Empty deps →
      // fires once per mounted instance; a key-driven remount creates a new
      // instance and fires again.
      // eslint-disable-next-line react-hooks/rules-of-hooks
      useEffect(() => {
        h.terminalMountCount.value += 1
      }, [])
      const terminal = (
        <div
          data-testid="terminal-pane"
          data-attach={String(props.attachAgentName)}
          data-command={props.command === undefined ? 'NONE' : String(props.command)}
          data-args={props.args ? JSON.stringify(props.args) : 'NONE'}
          data-sessionid={props.sessionId === undefined ? 'NONE' : String(props.sessionId)}
          data-has-onexit={props.onChildExit ? 'yes' : 'no'}
          data-retain={String(props.retainWhileHidden === true)}
          data-hold={String(props.holdSpawn === true)}
        >
          {props.holdSpawn === true ? String(props.heldLabel ?? 'Loading session…') : null}
          <div data-testid="message-compose" data-compose-bar="" />
        </div>
      )
      return terminal
    },
  }
})

// Stores / libs the component graph touches at import-time.
vi.mock('@/stores/projects', () => ({
  useProjectsStore: (selector: (s: unknown) => unknown) =>
    selector({ projects: [{ id: 'proj-1', path: '/ws' }] }),
}))
vi.mock('@/stores/active-agents', () => ({
  useActiveAgentsStore: { getState: () => ({ agents: new Map() }) },
}))
// Pinned-chat retention — mocked (rather than the real tiny store) because
// the real module imports `@/stores/settings`, whose module-init fetch graph
// is far heavier than this component test needs.
vi.mock('@/stores/active', () => ({
  useActiveStore: (selector: (s: { activeProjectIds: Set<string> }) => unknown) =>
    selector({ activeProjectIds: h.activeIds.value }),
}))
vi.mock('@/stores/tabs', () => ({
  useTabsStore: {
    getState: () => ({
      stampAgentSessionId: h.stampAgentSessionId,
      addTabToGroup: h.addTabToGroup,
    }),
  },
  registerPresetsStore: () => {},
  closeV2Session: vi.fn(async () => undefined),
}))
vi.mock('@/lib/terminal-id', () => ({
  agentChatId: (pid: string, agent: string) => `agent-chat:${pid}:${agent}`,
}))
vi.mock('@/lib/terminal-daemon', () => ({
  terminalExists: vi.fn(async () => false),
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 1, token: 't', host: '127.0.0.1', secure: false })),
  daemonHttpBase: () => 'http://127.0.0.1:1',
  daemonWsBase: () => 'ws://127.0.0.1:1',
}))

// Split view's chain (home avatars, the host pool) reads other connect-host
// exports at load, so keep the real ones.
vi.mock('@/stores/connect-host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/stores/connect-host')>()),
  useConnectHostStore: Object.assign(
    (sel: (s: { activeHost: 'local' }) => unknown) => sel({ activeHost: 'local' }),
    // The Thread view cache watches the saved logins (it forgets a server's
    // copies on sign-out): no saved servers here.
    { getState: () => ({ activeHost: 'local' as const, hosts: [] }), subscribe: () => () => {} },
  ),
  activeHostKey: () => 'local',
  // settings.ts registers a host-switch listener at module scope; Thread
  // overlay pulls that store in through this pane.
  onActiveHostChange: () => () => {},
}))
vi.mock('@/lib/workspace-agent', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
  agentDisplayName: vi.fn(async () => 'Agent One'),
  claimAgentLock: vi.fn(async () => null),
  setChatSession: primaryOnly(h.setChatSession),
  resumeChatArgs: primaryOnly(h.resumeChatArgs),
  // Mirrors the Slice-4 shape: resume/fresh carry the daemon's
  // command+args verbatim (per-harness grammar).
  reconcileColdBootSession: (hint: string, c: { command?: string; resumeSession?: string; resumedExisting?: boolean; args?: string[] } | null) => {
    if (!c) return { kind: 'fallback', sessionId: hint }
    if (c.resumedExisting) return { kind: 'resume', sessionId: c.resumeSession || hint, command: c.command ?? 'claude', args: c.args ?? [] }
    return { kind: 'fresh', sessionId: c.resumeSession || hint, command: c.command ?? 'claude', args: c.args ?? [] }
  },
  }
})
// Slice 4 — provider icon stub: renders an inspectable marker instead of
// dragging the AgentIcon svg-asset graph into jsdom.
vi.mock('@/components/AgentIcon/ProviderIcon', () => ({
  ProviderIcon: ({ provider }: { provider: string }) => (
    <span data-testid="provider-icon" data-provider={provider} />
  ),
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => undefined),
}))


vi.stubGlobal('WebSocket', FakeWS)

import { AgentChatPane, ASLEEP_LABEL } from './AgentChatPane'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { useTabsStore } from '@/stores/tabs'

const room = createAgentChatRoom(useTabsStore, h)
const { ensureBodies, lastEnsureCall } = makeEnsureHelpers(h)

beforeEach(() => {
  resetAgentChatPaneHarness(h)
})

describe('remote Thread load Fix 1 — the Thread starts beside the ensure', () => {
  const handled = testRoom({
    tabs: useTabsStore,
    projects: [{ id: 'proj-1', path: '/ws', handle: 'sales', workspaces: [] } as never],
    activity: { setViewing: vi.fn() },
    activeSet: {
      getState: () => ({ activeProjectIds: h.activeIds.value }),
      getInitialState: () => ({ activeProjectIds: h.activeIds.value }),
      subscribe: () => () => {},
    },
    presence: EMPTY_PRESENCE,
  })
  const getRoutes = (): string[] => h.daemonCliGet.mock.calls.map((c) => c[0])

  it('the Thread is shown and read while ensure-pinned-chat is still in flight; the known handle needs no lookup', async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await gate
        // The conversation the pane was restored with (the usual case).
        return mountEnsure({ claudeSessionId: 'claude-restored' })
      }
      return undefined
    })
    // This conversation was last shown as the Thread.
    localStorage.setItem(sessionViewTabStorageKey('local', 'claude-restored'), 'thread')
    renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" restoredSessionId="claude-restored" />)
    await waitFor(() => expect(h.daemonCliGet).toHaveBeenCalledWith('thread', expect.objectContaining({ addr: 'sales', limit: 25 })))
    // The ensure has not answered: the terminal side still says so, in the
    // pane that will attach (held: no spawn yet).
    expect(lastEnsureCall()).not.toBeNull()
    expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true')
    expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('NONE')
    const thread = screen.getByTestId('thread-overlay-pane')
    expect(screen.getAllByText('Loading session…').length).toBeGreaterThan(0)
    // The room's list had the handle: no address round trip.
    expect(getRoutes()).not.toContain('sessions/list-for-workspace')
    expect(getRoutes()).not.toContain('workspace/handle')
    const threadReads = (): number => getRoutes().filter((r) => r === 'thread').length
    const readsBefore = threadReads()
    await act(async () => release())
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-1')
    // The same pane attaches and the same Thread stays: no remount, no
    // second first-page read.
    expect(h.terminalMountCount.value).toBe(1)
    expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20))
    })
    expect(threadReads()).toBe(readsBefore)
    expect(ensureBodies()).toHaveLength(1)
    localStorage.removeItem(sessionViewTabStorageKey('local', 'claude-restored'))
    h.daemonCliPost.mockImplementation(async () => mountEnsure())
  })

  it('Thread view: the message box is there and sends while ensure-pinned-chat is still in flight', async () => {
    localStorage.clear()
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await gate
        // The conversation the pane was restored with (the usual case).
        return mountEnsure({ claudeSessionId: 'claude-restored' })
      }
      if (route === 'thread/post') return { ok: true, id: 'p1', seq: 1, body: (body as { text: string }).text }
      return undefined
    })
    localStorage.setItem(sessionViewTabStorageKey('local', 'claude-restored'), 'thread')
    renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" restoredSessionId="claude-restored" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true'))
    const slot = screen.getByTestId('agent-session-thread-compose-slot')
    const box = slot.querySelector('textarea') as HTMLTextAreaElement
    expect(box).not.toBeNull()
    expect(box.disabled).toBe(false)
    expect(box.readOnly).toBe(false)
    box.focus()
    fireEvent.change(box, { target: { value: 'start on the pricing page' } })
    expect(box.value).toBe('start on the pricing page')
    expect(document.activeElement).toBe(box)
    // Saved under the pane's draft (the ready pane's box reads the same).
    expect(localStorage.getItem('local|k2:composer:draft:agent:proj-1:thread')).toBe('start on the pricing page')
    // The Thread route needs the address, not the session: it goes now.
    fireEvent.keyDown(box, { key: 'Enter' })
    await waitFor(() =>
      expect(h.daemonCliPost).toHaveBeenCalledWith('thread/post', expect.objectContaining({ addr: 'sales', text: 'start on the pricing page', via: 'compose' })),
    )
    // Sent with the terminal still held: the post never needed it.
    expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true')
    await act(async () => release())
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    // The same box, still focused: the attach did not remount it.
    expect(screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')).toBe(box)
    expect(document.activeElement).toBe(box)
    expect(h.terminalMountCount.value).toBe(1)
    localStorage.clear()
    h.daemonCliPost.mockImplementation(async () => mountEnsure())
  })

  it('a new agent with no Thread yet: Split view, terminal side left, the empty Thread on the right', async () => {
    localStorage.clear()
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await gate
        return mountEnsure()
      }
      return undefined
    })
    renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(h.daemonCliGet).toHaveBeenCalledWith('thread', expect.objectContaining({ addr: 'sales' })))
    expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true')
    const left = screen.getByTestId('session-split-left')
    const right = screen.getByTestId('session-split-right')
    expect(left.getAttribute('data-split-view')).toBe('terminal')
    expect(left.textContent).toContain('Loading session…')
    expect(right.getAttribute('data-split-view')).toBe('thread')
    expect(right.querySelector('[data-testid="agent-session-thread"]')).not.toBeNull()
    expect(right.querySelector('[data-testid="thread-overlay-pane"]')).not.toBeNull()
    // No Thread messages yet: the Thread's empty state, not a blank side.
    await waitFor(() => expect(right.querySelector('[data-testid="thread-overlay-empty"]')).not.toBeNull())
    await act(async () => release())
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    expect(left.textContent).not.toContain('Loading session…')
    expect(h.terminalMountCount.value).toBe(1)
    h.daemonCliPost.mockImplementation(async () => mountEnsure())
    localStorage.clear()
  })

  it('in Split view one bar spans both columns (the view menu, the name, session and restart) and the Thread column floats its picture and name, search and the bell', async () => {
    localStorage.clear()
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await gate
        return mountEnsure()
      }
      return undefined
    })
    try {
      renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" />)
      const right = screen.getByTestId('session-split-right')
      const bar = screen.getByTestId('pinned-chat-header')
      expect(bar.hasAttribute('data-split-bar')).toBe(true)
      expect(bar.hasAttribute('data-thread-floats')).toBe(false)
      expect(screen.getAllByTestId('pinned-chat-header')).toHaveLength(1)
      // Above both columns, not in either.
      expect(right.contains(bar)).toBe(false)
      expect(screen.getByTestId('session-split-left').contains(bar)).toBe(false)
      expect(bar.compareDocumentPosition(right) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
      expect(right.querySelector('[data-session-header]')).toBeNull()
      // The left group: the view menu and the side choosers.
      const left = bar.querySelector('[data-split-bar-group="left"]')!
      expect(left.querySelector('[data-testid="session-view-button"]')).not.toBeNull()
      expect(left.querySelector('[data-testid="session-view-split-left"]')).not.toBeNull()
      expect(left.querySelector('[data-testid="session-view-split-right"]')).not.toBeNull()
      // The middle: the picture and name, one line.
      expect(bar.querySelector('[data-split-bar-centre] [data-testid="thread-view-identity"]')?.hasAttribute('data-compact')).toBe(true)
      // The Thread's column: its picture and name, search and the bell float
      // at its top, first in the column.
      const floats = await waitFor(() => {
        const el = right.querySelector<HTMLElement>('[data-split-column-floats="thread"]')
        if (!el) throw new Error('no floats on the Thread column')
        return el
      })
      expect(right.firstElementChild).toBe(floats)
      expect(right.hasAttribute('data-thread-floats-host')).toBe(true)
      const search = floats.querySelector<HTMLElement>('[data-testid="thread-search-button"]')!
      expect(search.getAttribute('data-k2-float')).toBe('round')
      expect(floats.querySelector('[data-testid="thread-view-identity"]')).not.toBeNull()
      expect(floats.contains(await screen.findByTestId('workspace-completion-bell'))).toBe(true)
      // The bar's right group: session and restart, no search or bell.
      const rightGroup = bar.querySelector('[data-split-bar-group="right"]')!
      expect(bar.querySelector('[data-testid="thread-search-button"], [data-testid="workspace-completion-bell"]')).toBeNull()
      const history = screen.getByLabelText('Switch Primary session')
      const refresh = screen.getByLabelText('Refresh chat session')
      expect(rightGroup.contains(history)).toBe(true)
      expect(rightGroup.contains(refresh)).toBe(true)
      expect(history.hasAttribute('data-k2-float')).toBe(false)
      expect(refresh.hasAttribute('data-k2-float')).toBe(false)
      expect(history.compareDocumentPosition(refresh) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
      for (const label of ['Switch Primary session', 'Refresh chat session']) {
        expect(screen.getAllByLabelText(label)).toHaveLength(1)
      }
      expect(screen.getAllByTestId('thread-search-button')).toHaveLength(1)
      expect(screen.getAllByTestId('workspace-completion-bell')).toHaveLength(1)
      // Only the name is in both the bar and the Thread.
      expect(screen.getAllByTestId('thread-view-identity')).toHaveLength(2)
      expect(screen.queryByTestId('thread-terminal-toggle')).toBeNull()
      // Ready: the same columns, the bar whole and the floats where they were.
      await act(async () => release())
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      const after = screen.getByTestId('pinned-chat-header')
      expect(after.hasAttribute('data-split-bar')).toBe(true)
      expect(screen.getByLabelText('Refresh chat session')).toBeTruthy()
      expect(screen.getByTestId('session-split-right').firstElementChild).toBe(floats)
      expect(screen.getAllByTestId('thread-search-button')).toHaveLength(1)
    } finally {
      release()
      h.daemonCliPost.mockImplementation(async () => mountEnsure())
      localStorage.clear()
    }
  })

  it('the first ensure\'s own SessionAdded, heard before its answer, does not remount the held pane', async () => {
    localStorage.clear()
    let release: () => void = () => {}
    const pending = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await pending
        return mountEnsure()
      }
      return undefined
    })
    try {
      renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" />)
      await waitFor(() => expect(h.terminalMountCount.value).toBe(1))
      const thread = screen.getByTestId('thread-overlay-pane')
      expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true')
      // The daemon registers the spawn (SessionAdded) before the ensure answers.
      await act(async () => {
        h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-1' })
      })
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      await act(async () => release())
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20))
      })
      expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-1')
      expect(h.terminalMountCount.value).toBe(1)
      expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
      expect(ensureBodies()).toHaveLength(1)
    } finally {
      release()
      h.daemonCliPost.mockImplementation(async () => mountEnsure())
      localStorage.clear()
    }
  })

  it('a refresh (a respawn): the Thread stays (no remount), a fresh held pane waits, then attaches the new session', async () => {
    localStorage.clear()
    renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    const thread = screen.getByTestId('thread-overlay-pane')
    const box = await waitFor(() => {
      const el = screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')
      expect(el).not.toBeNull()
      return el
    })
    // The probe counts a mount in its effect, which can run after the paint.
    await waitFor(() => expect(h.terminalMountCount.value).toBe(1))
    let release: () => void = () => {}
    const pending = new Promise<void>((resolve) => {
      release = resolve
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'workspace/ensure-pinned-chat') {
        await pending
        return mountEnsure({ sessionId: 'sess-2' })
      }
      return undefined
    })
    try {
      await act(async () => {
        fireEvent.click(screen.getByLabelText('Refresh chat session'))
      })
      // The old pane gave way to a fresh held one; the Thread and its box stay.
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true'))
      // The fresh pane's mount, counted in its effect.
      await waitFor(() => expect(h.terminalMountCount.value).toBe(2))
      expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
      expect(screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')).toBe(box)
      await act(async () => release())
      await waitFor(() => {
        const pane = screen.getByTestId('terminal-pane')
        expect(pane.getAttribute('data-sessionid')).toBe('sess-2')
        expect(pane.getAttribute('data-hold')).toBe('false')
      })
      expect(lastEnsureCall()).toMatchObject({ forceRespawn: true })
      // The held pane attached in place: no second remount, same Thread.
      expect(h.terminalMountCount.value).toBe(2)
      expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
    } finally {
      release()
      h.daemonCliPost.mockImplementation(async () => mountEnsure())
      localStorage.clear()
    }
  })

  it('a respawn the daemon made (SessionAdded, a new session): the pane re-attaches, the Thread and its box stay', async () => {
    localStorage.clear()
    renderInRoom(handled, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    const thread = screen.getByTestId('thread-overlay-pane')
    const box = await waitFor(() => {
      const el = screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')
      expect(el).not.toBeNull()
      return el
    })
    await act(async () => {
      h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-NEW' })
    })
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-NEW'))
    // The re-attached pane's mount, counted in its effect.
    await waitFor(() => expect(h.terminalMountCount.value).toBe(2))
    expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
    expect(screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')).toBe(box)
    localStorage.clear()
  })

  it('a list without the handle looks the address up as before', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(getRoutes()).toContain('sessions/list-for-workspace'))
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
  })
})
