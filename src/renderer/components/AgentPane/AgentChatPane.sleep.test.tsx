// @vitest-environment jsdom
// Sleeping agent Thread-view wake rules and view persistence across sleep/respawn/reload.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { useEffect } from 'react'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { sessionViewTabStorageKey } from '@/components/SessionView/sessionViewTab'
import { configureAgentChatPaneTest, createAgentChatRoom, EMPTY_PRESENCE, FakeWS, makeEnsureHelpers, mountEnsure, resetAgentChatPaneHarness, waitAttached } from './AgentChatPane.test-helpers'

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
const { ensureBodies } = makeEnsureHelpers(h)

beforeEach(() => {
  resetAgentChatPaneHarness(h)
})

// A sleeping agent stays asleep while the person only reads its Thread (K2
// Companion's rule): opening it in Thread or Chatter view asks whether the
// session runs (a read) and never ensures it. Showing the terminal (Terminal
// view, Split with a terminal side, a peek) ensures it once; a message wakes
// it in the daemon, and the terminal attaches only once it is shown.
describe('a sleeping agent stays asleep in Thread view', () => {
  const asleepRoom = testRoom({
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
  const settle = async (): Promise<void> => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30))
    })
  }
  const pickView = async (label: string): Promise<void> => {
    await act(async () => {
      fireEvent.click(screen.getByTestId('session-view-button'))
    })
    const row = Array.from(document.querySelectorAll('[data-context-menu] button')).find((button) =>
      Array.from(button.querySelectorAll('span')).some((span) => span.textContent === label),
    )
    if (!row) throw new Error(`no "${label}" in the view menu`)
    await act(async () => {
      fireEvent.click(row)
    })
  }
  const openAsleep = async (view: string): Promise<void> => {
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view, left: 'terminal', right: 'thread' }))
    renderInRoom(
      asleepRoom,
      <>
        <AgentChatPane agentName="agent" projectPath="/ws" />
        <ContextMenu />
      </>,
    )
    await waitFor(() => expect(h.lookups.value).toBe(1))
    await waitFor(() => expect(screen.getByTestId('terminal-pane').textContent).toContain(ASLEEP_LABEL))
  }

  beforeEach(() => {
    localStorage.clear()
    h.alive.value = false
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'thread/post') return { ok: true, id: 'p1', seq: 1, body: (body as { text: string }).text }
      return mountEnsure()
    })
  })
  afterEach(() => {
    localStorage.clear()
    h.daemonCliPost.mockImplementation(async () => mountEnsure())
  })

  it('Thread view: the Thread is shown, nothing is ensured or spawned, and the terminal place says it is asleep', async () => {
    await openAsleep('thread')
    await settle()
    expect(ensureBodies()).toHaveLength(0)
    expect(screen.getByTestId('thread-overlay-pane')).toBeTruthy()
    const pane = screen.getByTestId('terminal-pane')
    expect(pane.getAttribute('data-hold')).toBe('true')
    expect(pane.getAttribute('data-sessionid')).toBe('NONE')
    // The terminal toggle stays usable: a peek is how the person wakes it.
    expect(screen.getByTestId('thread-drawer-selector').querySelector('[data-thread-drawer-segment="terminal"]')?.hasAttribute('disabled')).toBe(false)
  })

  it('Chatter view: nothing is ensured either', async () => {
    await openAsleep('chatter')
    await settle()
    expect(ensureBodies()).toHaveLength(0)
  })

  it('switching to Terminal view wakes it: one ensure, and the same pane attaches', async () => {
    await openAsleep('thread')
    await pickView('Terminal')
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    await settle()
    expect(ensureBodies()).toHaveLength(1)
    expect(ensureBodies()[0].forceRespawn).toBeFalsy()
    expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-1')
  })

  it('opening Split view wakes it: one ensure', async () => {
    await openAsleep('thread')
    await pickView('Split view')
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    await settle()
    expect(ensureBodies()).toHaveLength(1)
    expect(h.terminalMountCount.value).toBe(1)
  })

  it('a peek at the terminal wakes it: one ensure, and the same pane and Thread stay', async () => {
    await openAsleep('thread')
    const thread = screen.getByTestId('thread-overlay-pane')
    const peek = screen.getByTestId('thread-drawer-selector').querySelector<HTMLElement>('[data-thread-drawer-segment="terminal"]')!
    await act(async () => {
      fireEvent.click(peek)
    })
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    await settle()
    expect(ensureBodies()).toHaveLength(1)
    expect(h.terminalMountCount.value).toBe(1)
    expect(screen.getByTestId('thread-overlay-pane')).toBe(thread)
  })

  it('a message goes through the Thread route without an ensure; the daemon wakes it, and the terminal attaches only when shown', async () => {
    await openAsleep('thread')
    const box = await waitFor(() => {
      const el = screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')
      expect(el).not.toBeNull()
      return el as HTMLTextAreaElement
    })
    box.focus()
    fireEvent.change(box, { target: { value: 'morning' } })
    fireEvent.keyDown(box, { key: 'Enter' })
    await waitFor(() =>
      expect(h.daemonCliPost).toHaveBeenCalledWith('thread/post', expect.objectContaining({ addr: 'sales', text: 'morning', via: 'compose' })),
    )
    // The daemon's delivery woke the session: its SessionAdded arrives.
    await act(async () => {
      h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-woken' })
    })
    // Running now: the pane names the session, and the label no longer says asleep.
    await waitFor(() => {
      const pane = screen.getByTestId('terminal-pane')
      expect(pane.getAttribute('data-sessionid')).toBe('sess-woken')
      expect(pane.textContent).not.toContain(ASLEEP_LABEL)
    })
    // Then a quiet moment: nothing ensures it, and, not shown, it stays held.
    await settle()
    expect(ensureBodies()).toHaveLength(0)
    expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('true')
    // Shown: it attaches to the running session, still with no ensure and no remount.
    await pickView('Terminal')
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    await settle()
    expect(ensureBodies()).toHaveLength(0)
    expect(h.terminalMountCount.value).toBe(1)
  })

  // One click opens the terminal and it stays open: the view (peek, Terminal
  // view, Split) belongs to the view, not to the conversation id the daemon
  // names once it wakes the agent.
  describe('one click wakes it, and the terminal stays open', () => {
    const peekButton = (): HTMLElement =>
      screen.getByTestId('thread-drawer-selector').querySelector<HTMLElement>('[data-thread-drawer-segment="terminal"]')!
    const peekOpen = (): boolean => screen.getByTestId('thread-terminal-toggle').getAttribute('aria-pressed') === 'true'
    const viewNow = (): string | null => screen.getByTestId('session-view-menu').getAttribute('data-view')

    it('the peek: one ensure, and still open after the attach', async () => {
      await openAsleep('thread')
      await act(async () => {
        fireEvent.click(peekButton())
      })
      expect(peekOpen()).toBe(true)
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      await settle()
      expect(ensureBodies()).toHaveLength(1)
      expect(viewNow()).toBe('thread')
      expect(peekOpen()).toBe(true)
      expect(screen.getByTestId('session-reveal-terminal').style.display).toBe('flex')
      // Remembered for the conversation the daemon named.
      expect(localStorage.getItem('local|k2:session-view-terminal:claude-1')).toBe('1')
    })

    it('Terminal view: one ensure, and still Terminal view after the attach', async () => {
      await openAsleep('thread')
      await pickView('Terminal')
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      await settle()
      expect(ensureBodies()).toHaveLength(1)
      expect(viewNow()).toBe('terminal')
    })

    it('Split view: one ensure, and still Split view after the attach', async () => {
      await openAsleep('thread')
      await pickView('Split view')
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      await settle()
      expect(ensureBodies()).toHaveLength(1)
      expect(viewNow()).toBe('split')
    })

    for (const when of ['before', 'after'] as const) {
      it(`the peek, with the daemon's SessionAdded ${when} the ensure answers: one ensure, still open`, async () => {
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
        await openAsleep('thread')
        await act(async () => {
          fireEvent.click(peekButton())
        })
        await waitFor(() => expect(ensureBodies()).toHaveLength(1))
        const added = async (): Promise<void> => {
          await act(async () => {
            h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-1' })
          })
        }
        if (when === 'before') await added()
        expect(peekOpen()).toBe(true)
        await act(async () => release())
        if (when === 'after') await added()
        await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
        await settle()
        expect(ensureBodies()).toHaveLength(1)
        expect(viewNow()).toBe('thread')
        expect(peekOpen()).toBe(true)
        expect(h.terminalMountCount.value).toBe(1)
        // The PTY id never became a view memory key.
        expect(localStorage.getItem('local|k2:session-view-terminal:sess-1')).toBeNull()
      })
    }

    it('a conversation the person never touched keeps its own remembered view when the daemon names it', async () => {
      localStorage.setItem(sessionViewTabStorageKey('local', 'claude-1'), 'terminal')
      h.alive.value = true
      localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
      renderInRoom(asleepRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
      await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
      await waitFor(() => expect(viewNow()).toBe('terminal'))
    })
  })

  it('a running agent in Thread view is attached as before: one look, one ensure, the pane attached', async () => {
    h.alive.value = true
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
    renderInRoom(asleepRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    await settle()
    expect(h.lookups.value).toBe(1)
    expect(ensureBodies()).toHaveLength(1)
    expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-1')
  })

  it('reaped while only the Thread is shown: asleep, the box stays, nothing restarts it until the terminal is shown', async () => {
    h.alive.value = true
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
    renderInRoom(
      asleepRoom,
      <>
        <AgentChatPane agentName="agent" projectPath="/ws" />
        <ContextMenu />
      </>,
    )
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    expect(ensureBodies()).toHaveLength(1)
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-1' })
    })
    // Asleep: the pane says so and the Thread's box stays.
    await waitFor(() => {
      expect(screen.getByTestId('terminal-pane').textContent).toContain(ASLEEP_LABEL)
      expect(screen.getByTestId('agent-session-thread-compose-slot').querySelector('textarea')).not.toBeNull()
    })
    // Then a quiet moment: nothing restarts it.
    await settle()
    expect(screen.queryByText('Chat session ended')).toBeNull()
    expect(ensureBodies()).toHaveLength(1)
    await pickView('Terminal')
    // Shown: one ensure wakes it and the pane attaches.
    await waitFor(() => {
      expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false')
      expect(ensureBodies()).toHaveLength(2)
    })
    await settle()
    expect(ensureBodies()).toHaveLength(2)
  })

  it('Terminal view ensures at once, as before (no look first)', async () => {
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'terminal', left: 'terminal', right: 'thread' }))
    renderInRoom(asleepRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
    expect(h.lookups.value).toBe(0)
    expect(ensureBodies()).toHaveLength(1)
  })
})

// A user reported chats reopening in Split view (Terminal | Thread, the "New
// agents open in" default) after the computer slept. The view is remembered
// per conversation. A respawn the daemon made while the pane was attached or
// idle (the agent reaped while the Mac slept, then woken by a heartbeat or a
// message) named the PTY id as the conversation: a key with no memory, so
// the pane fell to the default and saved it there. A reload before the
// server named the conversation showed the default too.
describe('after sleep: a respawn, a reconnect or a reload keeps the view the person chose', () => {
  // The workspace's handle is known, so the Thread shows without a lookup.
  const sleptRoom = testRoom({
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
  const viewNow = (): string | null => screen.getByTestId('session-view-menu').getAttribute('data-view')
  const settle = async (): Promise<void> => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30))
    })
  }
  let baseGet: ReturnType<typeof h.daemonCliGet.getMockImplementation>
  beforeEach(() => {
    localStorage.clear()
    baseGet = h.daemonCliGet.getMockImplementation()
    h.daemonCliPost.mockImplementation(async () => mountEnsure())
  })
  afterEach(() => {
    if (baseGet) h.daemonCliGet.mockImplementation(baseGet)
    localStorage.clear()
  })
  const openInTerminalView = async (): Promise<void> => {
    localStorage.setItem(sessionViewTabStorageKey('local', 'claude-1'), 'terminal')
    renderInRoom(sleptRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    expect(viewNow()).toBe('terminal')
  }
  const respawned = async (sessionId: string): Promise<void> => {
    await act(async () => {
      h.sessionHandlers.current!.onAdded!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: sessionId })
    })
  }

  it('reaped while asleep, then respawned by the daemon: still Terminal view, and the PTY id is never a view key', async () => {
    await openInTerminalView()
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws', session_id: 'sess-1' })
    })
    await waitFor(() => expect(screen.queryByText('Chat session ended')).not.toBeNull())
    await respawned('sess-woken')
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-woken'))
    await settle()
    expect(viewNow()).toBe('terminal')
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'sess-woken'))).toBeNull()
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'claude-1'))).toBe('terminal')
  })

  it('the removal missed while the socket was down (attached, a new session arrives): still Terminal view', async () => {
    await openInTerminalView()
    await respawned('sess-after-wake')
    await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-sessionid')).toBe('sess-after-wake'))
    await settle()
    expect(viewNow()).toBe('terminal')
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'sess-after-wake'))).toBeNull()
  })

  it('the server names the respawned conversation (one this client never showed): adopted, the view stays', async () => {
    h.daemonCliGet.mockImplementation(async (route: string, params?: unknown) => {
      if (route === 'sessions/list-for-workspace') {
        return [{ kind: 'canonical', handle: 'sales', agentName: 'proj-1', sessionId: 'sess-2', conversationId: 'claude-2' }]
      }
      return baseGet!(route, params)
    })
    await openInTerminalView()
    await respawned('sess-2')
    await waitFor(() => expect(localStorage.getItem(sessionViewTabStorageKey('local', 'claude-2'))).toBe('terminal'))
    expect(viewNow()).toBe('terminal')
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'sess-2'))).toBeNull()
  })

  it('an older server that names no conversation for it: the one shown stays, and so does the view', async () => {
    // The suite's list has no sessionId/conversationId (an older server's shape).
    await openInTerminalView()
    await respawned('sess-3')
    await waitFor(() =>
      expect(h.daemonCliGet.mock.calls.some((c) => c[0] === 'sessions/list-for-workspace')).toBe(true),
    )
    await settle()
    expect(viewNow()).toBe('terminal')
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'sess-3'))).toBeNull()
  })

  it('a reload with no restored conversation, the agent asleep: the Thread view chosen before, and the agent is not woken', async () => {
    // Before the reload the person used Thread view for this agent.
    localStorage.setItem(sessionViewTabStorageKey('local', 'claude-1'), 'thread')
    const first = renderInRoom(sleptRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitAttached()
    expect(viewNow()).toBe('thread')
    first.unmount()

    // Reload after sleep: reaped meanwhile, the layout carries no conversation.
    h.alive.value = false
    h.daemonCliPost.mockClear()
    renderInRoom(sleptRoom, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.getByTestId('terminal-pane').textContent).toContain(ASLEEP_LABEL))
    await settle()
    expect(viewNow()).toBe('thread')
    // Split view (the default) shows the terminal, which would have started it.
    expect(ensureBodies()).toHaveLength(0)
  })
})
