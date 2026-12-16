// @vitest-environment jsdom
// Continue in a new chat flow from the pinned session switcher.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { useEffect } from 'react'
import { expectOnPopoverLayer } from '@/test-utils/popover-layer'
import { configureAgentChatPaneTest, createAgentChatRoom, FakeWS, makeEnsureHelpers, mountEnsure, resetAgentChatPaneHarness, waitAttached } from './AgentChatPane.test-helpers'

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
const { ensureBodies, waitPost } = makeEnsureHelpers(h)

beforeEach(() => {
  resetAgentChatPaneHarness(h)
})

const SOURCE = {
  sessionId: 'claude-1',
  title: 'Finish the editor',
  timestamp: 9,
  messageCount: 12,
  provider: 'claude',
}
const OTHER = {
  sessionId: 'grok-older',
  title: 'Notes from Monday',
  timestamp: 1,
  messageCount: 4,
  provider: 'grok',
}
const PREMINT = '11111111-2222-4333-8444-555555555555'

function freshEnsure(over: Record<string, unknown> = {}) {
  return {
    sessionId: 'pty-new',
    claudeSessionId: PREMINT,
    resumedExisting: false,
    command: 'claude',
    args: ['--dangerously-skip-permissions', '--session-id', PREMINT],
    cols: 80,
    rows: 24,
    reused: false,
    provider: 'claude',
    pendingSessionDiscovery: false,
    freshSpawn: true,
    ...over,
  }
}

function delivered() {
  return {
    success: true,
    target_session_id: 'pty-new',
    attempts: 1,
    reason: null,
    hint: null,
  }
}

describe('Continue in a new chat — pinned session switcher', () => {
  function listRows(extra: Array<Record<string, unknown>> = []) {
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'chat/list') return [SOURCE, OTHER, ...extra]
      if (route === 'chat/custom-names') return {}
      if (route === 'workspace/handle') return { handle: 'sales' }
      if (route === 'sessions/list-for-workspace') {
        return [{ kind: 'canonical', handle: 'sales', agentName: 'proj-1' }]
      }
      return undefined
    })
  }

  async function openSwitcher(): Promise<void> {
    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await screen.findByTestId('pinned-continue-new-chat')
  }

  function continueRow(): HTMLButtonElement {
    return screen.getByTestId('pinned-continue-new-chat') as HTMLButtonElement
  }

  it('pins Continue in a new chat… above the rows, including when the list is empty', async () => {
    listRows()
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    await openSwitcher()
    // The rows come from the header's chat/list read, which can answer
    // after the menu is drawn.
    await waitFor(() => {
      const rows = screen.getByTestId('pinned-session-list').textContent
      expect(rows).toContain('Finish the editor')
      expect(rows).toContain('Notes from Monday')
    })

    const row = continueRow()
    const list = screen.getByTestId('pinned-session-list')
    // On the app's menu layer, over the pane's floating buttons.
    expectOnPopoverLayer(document.querySelector<HTMLElement>('[data-k2-float-menu]')!)
    expect(row.textContent).toBe('Continue in a new chat…')
    expect(list.contains(row)).toBe(false)
    expect(list.className).toContain('overflow-y-auto')
    expect(list.className).toContain('border-t')
    expect(row.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0)
    expect(screen.getByLabelText('Refresh chat session')).not.toBeNull()
    expect(row.parentElement?.contains(screen.getByLabelText('Refresh chat session'))).toBe(false)

    cleanup()
    listRows()
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'chat/list') return []
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    await openSwitcher()
    const emptyList = screen.getByTestId('pinned-session-list')
    const again = continueRow()
    expect(emptyList.textContent).toContain('No past sessions yet.')
    expect(emptyList.contains(again)).toBe(false)
    expect(again.compareDocumentPosition(emptyList) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0)
  })

  it('disables a null or empty provider id, and still opens for a premint missing from the list', async () => {
    listRows()
    h.daemonCliPost.mockRejectedValueOnce(new Error('ensure failed'))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByLabelText('Switch Primary session')
    await openSwitcher()
    expect(continueRow().disabled).toBe(true)
    expect(continueRow().getAttribute('title')).toBe('No chat to continue.')
    fireEvent.click(continueRow())
    expect(screen.queryByTestId('continue-new-chat')).toBeNull()

    cleanup()
    listRows()
    h.daemonCliPost.mockResolvedValueOnce(mountEnsure({ claudeSessionId: '', pendingSessionDiscovery: true, resumedExisting: false, args: [] }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    await openSwitcher()
    expect(screen.getByLabelText('Switch Primary session').textContent).toContain('New chat')
    expect(continueRow().disabled).toBe(true)
    expect(continueRow().getAttribute('title')).toBe('No chat to continue.')
    fireEvent.click(continueRow())
    expect(screen.queryByTestId('continue-new-chat')).toBeNull()

    cleanup()
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'chat/list') return [OTHER]
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    h.daemonCliPost.mockResolvedValueOnce(mountEnsure({
      claudeSessionId: PREMINT,
      resumedExisting: false,
      args: ['--dangerously-skip-permissions', '--session-id', PREMINT],
    }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    await openSwitcher()
    expect(screen.getByLabelText('Switch Primary session').textContent).toContain('New chat')
    expect(continueRow().disabled).toBe(false)
    expect(continueRow().getAttribute('title')).not.toBe('No chat to continue.')
    fireEvent.click(continueRow())
    expect(await screen.findByTestId('continue-new-chat')).toBeTruthy()
    expect(screen.getByTestId('continue-new-chat').querySelector('select')).toBeNull()
  })

  it('opens the shared dialog without switching, seeding, or adding a tab', async () => {
    listRows()
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    h.daemonCliPost.mockClear()
    h.setChatSession.mockClear()
    h.addTabToGroup.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    const dialog = await screen.findByTestId('continue-new-chat')
    expect(dialog.textContent).toContain('Finish the editor')
    expect(dialog.textContent).not.toContain('From Claude')
    expect(dialog.querySelector('[data-continue-source] svg')).toBeTruthy()
    expect(dialog.textContent).toContain('Claude')
    expect(dialog.querySelector('select')).toBeNull()
    expect((screen.getByLabelText('Harness') as HTMLElement).tagName).toBe('BUTTON')
    expect(h.setChatSession).not.toHaveBeenCalled()
    expect(h.addTabToGroup).not.toHaveBeenCalled()
    expect(h.daemonCliPost.mock.calls.filter((call) => call[0] === 'workspace/ensure-pinned-chat')).toHaveLength(0)
    expect(h.daemonCliPost.mock.calls.filter((call) => call[0] === 'chat/continue-seed')).toHaveLength(0)
  })

  it('Esc, Cancel, and the scrim do not seed or send', async () => {
    listRows()
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT' }
      if (route === 'terminal/send-message') return delivered()
      return mountEnsure()
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    h.daemonCliPost.mockClear()

    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByTestId('continue-new-chat')).toBeNull())
    expect(h.daemonCliPost).not.toHaveBeenCalled()

    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await waitFor(() => expect(screen.queryByTestId('continue-new-chat')).toBeNull())
    expect(h.daemonCliPost).not.toHaveBeenCalled()

    await openSwitcher()
    fireEvent.click(continueRow())
    const frame = await screen.findByTestId('continue-new-chat')
    const scrim = frame.parentElement?.previousElementSibling
    expect(scrim).toBeTruthy()
    fireEvent.pointerDown(scrim as Element)
    await waitFor(() => expect(screen.queryByTestId('continue-new-chat')).toBeNull())
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    expect(h.addTabToGroup).not.toHaveBeenCalled()
  })

  it('Start seeds the pinned chat, fresh-spawns, and sends to ensure’s PTY id', async () => {
    listRows([{ sessionId: PREMINT, title: 'Continued', timestamp: 20, messageCount: 0, provider: 'claude' }])
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT from the daemon' }
      if (route === 'terminal/send-message') return delivered()
      const posted = (body ?? {}) as Record<string, unknown>
      if (route === 'workspace/ensure-pinned-chat' && posted.freshProvider) return freshEnsure()
      return mountEnsure()
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    h.daemonCliPost.mockClear()
    h.setChatSession.mockClear()
    h.addTabToGroup.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByRole('button', { name: 'Start' }))

    const seed = await waitPost('chat/continue-seed')
    expect(seed[1]).toEqual({
      provider: 'claude',
      sessionId: 'claude-1',
      projectPath: '/ws',
      mode: 'recent',
      targetProvider: 'claude',
    })
    // The fresh ensure goes out only after the seed (and the chat list) answer.
    const ensured = await waitPost('workspace/ensure-pinned-chat', (body) => Boolean(body.freshProvider))
    expect(ensured[1]).toEqual({ project: '/ws', freshProvider: 'claude' })
    expect(h.addTabToGroup).not.toHaveBeenCalled()

    const send = await waitPost('terminal/send-message')
    expect(send[1]).toEqual({
      session_id: 'pty-new',
      text: 'SEED TEXT from the daemon\n\nPrevious session file: /ws',
    })
    // The tab is stamped once set-chat-session answers, a step after the call.
    await waitFor(() => {
      expect(h.setChatSession).toHaveBeenCalledWith('/ws', PREMINT, 'claude')
      expect(h.stampAgentSessionId).toHaveBeenCalledWith('agent', '/ws', PREMINT, 'proj-1')
    })
    expect(h.setChatSession.mock.calls.some((call) => call[1] === 'claude-1')).toBe(false)
    await waitFor(() => expect(screen.queryByTestId('continue-new-chat')).toBeNull())

    await openSwitcher()
    // The header marks the new chat once its list read names it.
    await waitFor(() => expect(screen.getByRole('option', { selected: true }).textContent).toContain('Continued'))
    const sourceRow = screen.getByRole('option', { name: /Finish the editor/ })
    expect(sourceRow.getAttribute('aria-selected')).toBe('false')
    expect(screen.getByRole('option', { name: /Notes from Monday/ })).toBeTruthy()
  })

  it('keeps the dialog mounted through ensuring, and a pty_died leaves the source selected', async () => {
    listRows()
    let release: (value: unknown) => void = () => {}
    const gate = new Promise((resolve) => { release = resolve })
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT' }
      if (route === 'terminal/send-message') {
        return { success: false, reason: 'pty_died', hint: 'the pty died', target_session_id: 'pty-new', attempts: 1 }
      }
      const posted = (body ?? {}) as Record<string, unknown>
      if (route === 'workspace/ensure-pinned-chat' && posted.freshProvider) {
        await gate
        return freshEnsure()
      }
      return mountEnsure()
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByRole('button', { name: 'Start' }))
    await screen.findByText('Loading session…')
    expect(screen.getByTestId('continue-new-chat')).toBeTruthy()
    // Heard while the fresh ensure is in flight: handled (in act) before it answers.
    await act(async () => {
      h.sessionHandlers.current!.onAdded!({
        agent_name: 'proj-1',
        workspace_path: '/ws',
        session_id: 'pty-uuid-not-a-chat',
      })
    })
    release(undefined)
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('the pty died')
    expect(screen.getByTestId('continue-new-chat')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Copy text' })).toBeTruthy()
    expect(h.setChatSession).not.toHaveBeenCalled()
    await waitFor(() => {
      expect(screen.getByLabelText('Switch Primary session').textContent).toContain('Finish the editor')
    })
    expect(screen.queryByText('pty-uuid-not-a-chat')).toBeNull()
  })

  it('waits to persist a self-mint id until the new transcript appears', async () => {
    const rows: Array<Record<string, unknown>> = [SOURCE, OTHER]
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'chat/list') return rows.slice()
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT' }
      if (route === 'terminal/send-message') return delivered()
      const posted = (body ?? {}) as Record<string, unknown>
      if (route === 'workspace/ensure-pinned-chat' && posted.freshProvider) {
        return freshEnsure({
          claudeSessionId: '',
          pendingSessionDiscovery: true,
          provider: 'codex',
          command: 'codex',
          args: ['--yolo'],
        })
      }
      return mountEnsure()
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    h.setChatSession.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByLabelText('Harness'))
    const menu = await screen.findByTestId('setting-dropdown-menu')
    const codex = Array.from(menu.querySelectorAll('button')).find((btn) =>
      btn.textContent?.includes('Codex'),
    )
    expect(codex).toBeTruthy()
    fireEvent.click(codex!)
    fireEvent.click(screen.getByRole('button', { name: 'Start' }))
    await waitFor(() => expect(screen.queryByTestId('continue-new-chat')).toBeNull())
    expect(h.setChatSession).not.toHaveBeenCalled()
    expect(h.addTabToGroup).not.toHaveBeenCalled()
    const ensured = h.daemonCliPost.mock.calls.find((call) => {
      const body = call[1] as Record<string, unknown> | undefined
      return call[0] === 'workspace/ensure-pinned-chat' && body?.freshProvider === 'codex'
    })
    expect(ensured?.[1]).toEqual({ project: '/ws', freshProvider: 'codex' })

    rows.push({ sessionId: 'codex-new', title: 'Codex continued', timestamp: 30, messageCount: 1, provider: 'codex' })
    await waitFor(() => expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'codex-new', 'codex'), { timeout: 3000 })
    expect(h.setChatSession.mock.calls.some((call) => call[1] === 'claude-1')).toBe(false)
    await openSwitcher()
    // The header marks the new chat once its list read names it.
    await waitFor(() => expect(screen.getByRole('option', { selected: true }).textContent).toContain('Codex continued'))
    expect(screen.getByRole('option', { name: /Finish the editor/ }).getAttribute('aria-selected')).toBe('false')
  })

  it('a daemon without freshSpawn shows the error and does not send or resume', async () => {
    listRows()
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT' }
      if (route === 'terminal/send-message') return delivered()
      const posted = (body ?? {}) as Record<string, unknown>
      if (posted.freshProvider) {
        return mountEnsure()
      }
      return mountEnsure()
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    h.daemonCliPost.mockClear()
    h.resumeChatArgs.mockClear()
    h.setChatSession.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    fireEvent.click(await screen.findByRole('button', { name: 'Start' }))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('cannot continue Primary in place')
    expect(screen.getByTestId('continue-new-chat')).toBeTruthy()
    expect(h.daemonCliPost.mock.calls.some((call) => call[0] === 'terminal/send-message')).toBe(false)
    expect(h.resumeChatArgs).not.toHaveBeenCalled()
    expect(h.setChatSession).not.toHaveBeenCalled()
    expect(h.addTabToGroup).not.toHaveBeenCalled()
    const body = h.daemonCliPost.mock.calls.find((call) => call[0] === 'workspace/ensure-pinned-chat')?.[1] as Record<string, unknown>
    expect(body.forceRespawn).toBeUndefined()
    expect(body.explicitSelection).toBeUndefined()
    expect(body.freshProvider).toBe('claude')
  })

  // Slow under full-suite load; ~3.5 s alone: an explicit limit above vitest's 5 s default.
  it('legacy Start does not refresh or resume, and the dialog survives Loading session…', async () => {
    h.supported.value = false
    let resumeCalls = 0
    h.resumeChatArgs.mockImplementation(async () => {
      resumeCalls += 1
      if (resumeCalls > 1) await new Promise(() => {})
      return {
        command: 'claude',
        args: ['--resume', 'claude-legacy'],
        cwd: '/ws',
        resumeSession: 'claude-legacy',
        resumedExisting: true,
      }
    })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'chat/continue-seed') return { text: 'SEED TEXT' }
      if (route === 'terminal/send-message') return delivered()
      return mountEnsure()
    })
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'chat/list') return [{ ...SOURCE, sessionId: 'claude-legacy' }]
      if (route === 'chat/custom-names') return {}
      if (route === 'workspace/resume-chat-args') {
        return {
          command: 'claude',
          args: ['--resume', 'claude-legacy'],
          cwd: '/ws',
          resumeSession: 'claude-legacy',
          resumedExisting: true,
        }
      }
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.resumeChatArgs.mockClear()
    h.daemonCliPost.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByLabelText('Refresh chat session'))
    await screen.findByText('Loading session…')
    expect(screen.getByTestId('continue-new-chat')).toBeTruthy()

    cleanup()
    h.supported.value = false
    resumeCalls = 0
    h.resumeChatArgs.mockImplementation(async () => ({
      command: 'claude',
      args: ['--resume', 'claude-legacy'],
      cwd: '/ws',
      resumeSession: 'claude-legacy',
      resumedExisting: true,
    }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.resumeChatArgs.mockClear()
    h.daemonCliPost.mockClear()
    h.addTabToGroup.mockClear()
    await openSwitcher()
    fireEvent.click(continueRow())
    await screen.findByTestId('continue-new-chat')
    fireEvent.click(screen.getByRole('button', { name: 'Start' }))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('cannot continue Primary in place')
    expect(h.resumeChatArgs).not.toHaveBeenCalled()
    expect(h.daemonCliPost.mock.calls.some((call) => call[0] === 'workspace/ensure-pinned-chat')).toBe(false)
    expect(h.daemonCliPost.mock.calls.some((call) => call[0] === 'terminal/send-message')).toBe(false)
    expect(h.addTabToGroup).not.toHaveBeenCalled()
    expect(screen.getByTestId('continue-new-chat')).toBeTruthy()
  }, 15_000)
})
