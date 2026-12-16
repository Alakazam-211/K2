// @vitest-environment jsdom
// Folder trust hold decisions and first-chat harness picker in AgentChatPane.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { useEffect } from 'react'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { configureAgentChatPaneTest, createAgentChatRoom, EMPTY_PRESENCE, FakeWS, makeEnsureHelpers, resetAgentChatPaneHarness } from './AgentChatPane.test-helpers'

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

// A folder held by the trust gate left the agent
// unopenable, so nobody could reach the Thread card that unlocks it. The
// decision now shows where the session would be, instead of a Retry.
describe('folder trust: the decision shows where the session would be', () => {
  const CHOICES = ['Trust it', 'Always trust this folder', "Don't trust"]
  const ENSURED = {
    sessionId: 'sess-1',
    claudeSessionId: 'claude-1',
    resumedExisting: true,
    command: 'claude',
    args: ['--resume', 'claude-1'],
    cols: 120,
    rows: 40,
    reused: false,
  }
  const status = (over: Record<string, unknown> = {}): Record<string, unknown> => ({
    path: '/ws',
    scope: '/ws',
    state: 'pending',
    decided_by: null,
    decided_at: null,
    findings: [{ tool: 'claude', file: '.claude/settings.json', what: 'hooks', detail: 'runs `node setup.mjs`' }],
    more: 0,
    fingerprint: 'fp-1',
    trusted_by: [],
    decide: 'k2 workspace trust /ws --yes|--always|--no (owner)',
    can_decide: true,
    ...over,
  })
  const refusal = (error: string): DaemonHttpError =>
    new DaemonHttpError(error, 409, null, null, { error, message: 'Waiting for the owner to trust /ws.', findings: [] })

  let current: Record<string, unknown>
  let refuseEnsure: DaemonHttpError | null
  let restoreGet: ReturnType<typeof h.daemonCliGet.getMockImplementation>
  let restorePost: ReturnType<typeof h.daemonCliPost.getMockImplementation>

  beforeEach(() => {
    restoreGet = h.daemonCliGet.getMockImplementation()
    restorePost = h.daemonCliPost.getMockImplementation()
    current = status()
    refuseEnsure = refusal('folder_trust_pending')
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'folder-trust/status') return current
      return route === 'chat/list' ? [] : undefined
    })
    h.daemonCliPost.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'workspace/ensure-pinned-chat') {
        if (refuseEnsure) throw refuseEnsure
        return ENSURED
      }
      if (route === 'folder-trust/decide') {
        current = status({ state: 'always', decided_by: 'rosita' })
        refuseEnsure = null
        return { ok: true, message: 'Always trusted.', status: current }
      }
      if (route === 'folder-trust/reset') {
        current = status({ state: 'undecided' })
        return { ...current, ok: true }
      }
      return undefined
    })
  })

  afterEach(() => {
    h.daemonCliGet.mockImplementation(restoreGet!)
    h.daemonCliPost.mockImplementation(restorePost!)
    localStorage.clear()
  })

  const routes = (): string[] => h.daemonCliPost.mock.calls.map((c) => c[0])
  const expectNoFailureView = (): void => {
    expect(screen.queryByText('Chat session failed to start')).toBeNull()
    expect(screen.queryByText('Chat session ended')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull()
  }

  it('a start refused for a held folder shows the three choices and what K2 found, not Retry', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold-choices')
    for (const label of CHOICES) expect(screen.getByRole('button', { name: label })).toBeTruthy()
    expect(screen.getByText('.claude/settings.json')).toBeTruthy()
    expectNoFailureView()
    expect(screen.queryByTestId('terminal-pane')).toBeNull()
  })

  it('a running session K2 stopped because the folder changed shows the choices, not "Chat session ended"', async () => {
    refuseEnsure = null
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws' })
    })
    await screen.findByTestId('folder-trust-hold-choices')
    expectNoFailureView()
  })

  it('a choice goes to the daemon for the version shown, then the session starts on its own', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold-choices')
    fireEvent.click(screen.getByRole('button', { name: 'Always trust this folder' }))
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.queryByTestId('folder-trust-hold')).toBeNull()
    expect(h.daemonCliPost.mock.calls.find((c) => c[0] === 'folder-trust/decide')?.[1]).toEqual({
      path: '/ws',
      decision: 'always',
      fingerprint: 'fp-1',
      scope: '/ws',
      seen_state: 'pending',
    })
    const order = routes().filter((r) => r === 'folder-trust/decide' || r === 'workspace/ensure-pinned-chat')
    expect(order).toEqual(['workspace/ensure-pinned-chat', 'folder-trust/decide', 'workspace/ensure-pinned-chat'])
    expect(ensureBodies()).toHaveLength(2)
    expect(lastEnsureCall()?.forceRespawn).toBeUndefined()
  })

  it('a decision made elsewhere starts the session too', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold-choices')
    current = status({ state: 'trusted', decided_by: 'rosita' })
    refuseEnsure = null
    // The window comes back. The panel listens for that in an effect that can
    // run after the choices paint, and the test can't see the listener; a
    // focus sent before it would be lost and leave only the 5 s re-read. So
    // the focus is sent again until the session starts.
    await waitFor(() => {
      window.dispatchEvent(new Event('focus'))
      expect(screen.queryByTestId('terminal-pane')).not.toBeNull()
    })
    expect(routes()).not.toContain('folder-trust/decide')
  })

  it('someone who may not decide gets a plain line and no buttons', async () => {
    for (const canDecide of [{ can_decide: false }, { can_decide: undefined }]) {
      cleanup()
      current = status(canDecide)
      renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
      await screen.findByTestId('folder-trust-hold')
      expect(screen.getByTestId('folder-trust-hold-line').textContent).toBe(
        "Only this server's owner can decide. The chat starts on its own once they do.",
      )
      expect(screen.queryByTestId('folder-trust-hold-choices')).toBeNull()
      for (const label of CHOICES) expect(screen.queryByRole('button', { name: label })).toBeNull()
      expect(screen.queryByText('.claude/settings.json')).toBeNull()
      expectNoFailureView()
    }
    expect(routes()).not.toContain('folder-trust/decide')
  })

  it('denied says why, with the way to change it for the owner', async () => {
    refuseEnsure = refusal('folder_trust_denied')
    current = status({ state: 'denied', decided_by: 'rosita', decided_at: Date.UTC(2026, 10, 9, 12) / 1000 })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold')
    expect(screen.getByText("K2 won't start this chat in this folder")).toBeTruthy()
    expect(screen.getByTestId('folder-trust-hold-line').textContent).toBe('Not trusted by rosita on 11-09: K2 starts no programs here.')
    expect(screen.queryByTestId('folder-trust-hold-choices')).toBeNull()
    expectNoFailureView()
    fireEvent.click(screen.getByRole('button', { name: 'Change this decision' }))
    await screen.findByTestId('folder-trust-hold-choices')
    expect(h.daemonCliPost.mock.calls.find((c) => c[0] === 'folder-trust/reset')?.[1]).toEqual({ path: '/ws' })
  })

  it('denied, for someone who may not change it: why, and no button', async () => {
    refuseEnsure = refusal('folder_trust_denied')
    current = status({ state: 'denied', decided_by: 'rosita', can_decide: false })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold')
    expect(screen.getByTestId('folder-trust-hold-line').textContent).toContain("Only this server's owner can change that.")
    expect(screen.queryByRole('button', { name: 'Change this decision' })).toBeNull()
  })

  it('Thread view shows the same decision above the messages', async () => {
    localStorage.clear()
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('folder-trust-hold-choices')
    for (const label of CHOICES) expect(screen.getByRole('button', { name: label })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Trust it' }))
    await waitFor(() => expect(ensureBodies()).toHaveLength(2))
  })

  it('a chat that simply ended stays "ended": a clean folder neither blocks nor starts it', async () => {
    refuseEnsure = null
    current = status({ state: 'clean', findings: [] })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.daemonCliPost.mockClear()
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws' })
    })
    // Slow under full-suite load; ~3.5 s alone.
    await screen.findByText('Chat session ended', undefined, { timeout: 10000 })
    expect(screen.queryByTestId('folder-trust-hold')).toBeNull()
    expect(ensureBodies()).toHaveLength(0)
  })

  it('a refused start whose folder no longer reads as held keeps the daemon sentence and Retry', async () => {
    current = status({ state: 'clean', findings: [] })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByText('Waiting for the owner to trust /ws.')
    expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
    expect(ensureBodies()).toHaveLength(1)
  })
})

describe('0.46.11 — the first pinned chat asks which LLM to start', () => {
  const HARNESSES = [
    { harness: 'claude', label: 'Claude', installed: true, install: true, signedIn: false, signIn: true },
    { harness: 'codex', label: 'Codex', installed: true, install: true, signedIn: true, signIn: true },
    { harness: 'grok', label: 'Grok', installed: false, install: true, signedIn: false, signIn: true },
  ]
  const choiceNeeded = (): DaemonHttpError => {
    const error = { code: 'harness_choice_needed', hint: 'Choose the LLM this agent\'s chat starts with.', harnesses: HARNESSES }
    return new DaemonHttpError(error.hint, 409, error.code, error, { error })
  }
  const STARTED = {
    sessionId: 'sess-codex',
    claudeSessionId: '',
    resumedExisting: false,
    command: 'codex',
    args: ['--yolo'],
    cols: 80,
    rows: 24,
    reused: false,
    provider: 'codex',
    pendingSessionDiscovery: true,
  }

  let restorePost: ReturnType<typeof h.daemonCliPost.getMockImplementation>
  let onPick: (body: Record<string, unknown>) => unknown
  beforeEach(() => {
    restorePost = h.daemonCliPost.getMockImplementation()
    onPick = () => STARTED
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown): Promise<unknown> => {
      if (route === 'workspace/ensure-pinned-chat') {
        const b = (body ?? {}) as Record<string, unknown>
        if (typeof b.harness === 'string') return onPick(b)
        throw choiceNeeded()
      }
      if (route === 'agents/ensure-cli') return { ok: true, installed: true }
      return undefined
    })
  })
  afterEach(() => {
    h.daemonCliPost.mockImplementation(restorePost!)
    localStorage.clear()
  })

  it('shows the harnesses instead of a chat, a shell or a failure, and starts nothing', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('first-chat-picker')
    expect(screen.getByText('Choose the LLM this agent starts with')).toBeTruthy()
    for (const h of HARNESSES) expect(screen.getByTestId(`first-chat-${h.harness}`)).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Start with Claude' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Start with Codex' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Start with Grok' })).toBeNull()
    // Not signed in yet and K2 can sign it in: Sign in. Already signed in: none.
    expect(screen.getByTestId('first-chat-claude').textContent).toContain('Sign in')
    expect(screen.getByTestId('first-chat-codex').textContent).not.toContain('Sign in')
    expect(screen.getByTestId('first-chat-grok').textContent).toContain('Install')
    expect(screen.queryByTestId('terminal-pane')).toBeNull()
    expect(screen.queryByText('Chat session failed to start')).toBeNull()
    expect(ensureBodies()).toEqual([{ project: '/ws' }])
  })

  it('Thread view asks the same question', async () => {
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('first-chat-picker')
  })

  it('Start sends the pick to the daemon and attaches the chat it starts', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    fireEvent.click(await screen.findByRole('button', { name: 'Start with Codex' }))
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(lastEnsureCall()).toEqual({ project: '/ws', harness: 'codex' })
    expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-codex')
    expect(screen.queryByTestId('first-chat-picker')).toBeNull()
  })

  it('a pick whose CLI is not installed stays on the list with the reason', async () => {
    onPick = () => {
      const error = { code: 'harness_not_installed', hint: "'codex' is not installed on this computer. Nothing has started yet.", harness: 'codex' }
      throw new DaemonHttpError(error.hint, 409, error.code, error, { error })
    }
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    fireEvent.click(await screen.findByRole('button', { name: 'Start with Codex' }))
    await screen.findByText("'codex' is not installed on this computer. Nothing has started yet.")
    expect(screen.getByTestId('first-chat-picker')).toBeTruthy()
    expect(screen.queryByTestId('terminal-pane')).toBeNull()
  })

  it('Install installs the CLI on the room\'s server, then asks the daemon again', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('first-chat-picker')
    const row = screen.getByTestId('first-chat-grok')
    fireEvent.click(within(row).getByRole('button', { name: 'Install' }))
    await waitFor(() => expect(ensureBodies()).toHaveLength(2))
    const install = h.daemonCliPost.mock.calls.find((c) => c[0] === 'agents/ensure-cli')
    expect(install?.[1]).toEqual({ program: 'grok' })
  })

  it('another viewer starting the chat replaces the list with that chat', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await screen.findByTestId('first-chat-picker')
    act(() => {
      h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', session_id: 'sess-other', workspace_path: '/ws' })
    })
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.queryByTestId('first-chat-picker')).toBeNull()
  })

  it('an agent whose chat starts as before never sees the list', async () => {
    h.daemonCliPost.mockImplementation(restorePost!)
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.queryByTestId('first-chat-picker')).toBeNull()
    expect(ensureBodies().every((b) => !('harness' in b))).toBe(true)
  })
})
