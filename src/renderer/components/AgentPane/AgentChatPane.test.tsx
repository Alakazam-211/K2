// @vitest-environment jsdom
// Daemon-owned pinned-chat lifecycle, session switcher, broadcasts, and overlay chrome.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { useEffect } from 'react'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { expectOnPopoverLayer } from '@/test-utils/popover-layer'
import { sessionViewTabStorageKey } from '@/components/SessionView/sessionViewTab'
import { configureAgentChatPaneTest, createAgentChatRoom, FakeWS, makeEnsureHelpers, resetAgentChatPaneHarness, waitAttached } from './AgentChatPane.test-helpers'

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
const { lastEnsureCall } = makeEnsureHelpers(h)

beforeEach(() => {
  resetAgentChatPaneHarness(h)
})

describe('#683 daemon-owned path — mount → ensure-pinned-chat → attach', () => {
  // A workspace visit mounts this pane; seedBoot / Active-list warming
  // must not. Visit still POSTs ensure-pinned-chat
  // (prd-active-window-wake-and-reap-v1 §3.4 / test 8).
  it('calls ensure-pinned-chat on mount (no forceRespawn) and attaches TerminalPane with NO command/args', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)

    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    const ensure = lastEnsureCall()
    expect(ensure).not.toBeNull()
    expect(ensure?.project).toBe('/ws')
    expect(ensure?.forceRespawn).toBeUndefined()

    const pane = screen.getByTestId('terminal-pane')
    // Attaches under the canonical workspace key (bare projectId).
    expect(pane.getAttribute('data-attach')).toBe('proj-1')
    // The renderer no longer builds claude args — daemon already spawned.
    expect(pane.getAttribute('data-command')).toBe('NONE')
    expect(pane.getAttribute('data-args')).toBe('NONE')
    // R6/R18: ensure response sessionId is forwarded (eager marker, not attach-only).
    expect(pane.getAttribute('data-sessionid')).toBe('sess-1')
    // No breaker wiring on the daemon-owned path.
    expect(pane.getAttribute('data-has-onexit')).toBe('no')
  })

  it('forwards restoredSessionId to ensure ONLY as an offline hint', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" restoredSessionId="hint-9" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    const body = lastEnsureCall()
    expect(body?.restoredSessionId).toBe('hint-9')
  })
})

describe('pinned-chat retention — retainWhileHidden threading', () => {
  it('workspace in the canonical Active set → TerminalPane gets retainWhileHidden=true', async () => {
    h.activeIds.value = new Set(['proj-1'])
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.getByTestId('terminal-pane').getAttribute('data-retain')).toBe('true')
  })

  it('workspace NOT in the Active set → retainWhileHidden=false (park-on-hidden preserved)', async () => {
    h.activeIds.value = new Set(['some-other-proj'])
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.getByTestId('terminal-pane').getAttribute('data-retain')).toBe('false')
  })
})

describe('#683 daemon-owned path — refresh & switch issue forceRespawn', () => {
  it('refresh button → ensure {forceRespawn:true}', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.daemonCliPost.mockClear()

    fireEvent.click(screen.getByLabelText('Refresh chat session'))

    await waitFor(() => {
      expect(lastEnsureCall()?.forceRespawn).toBe(true)
    })
  })

  it('dropdown switch → set-chat-session (persist) THEN ensure {forceRespawn:true}', async () => {
    // chat/list returns one other session so the dropdown has an option.
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') {
        return [{ sessionId: 'other-sess', title: 'Older chat', timestamp: 2, messageCount: 3, provider: 'claude' }]
      }
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.daemonCliPost.mockClear()
    h.daemonCliGet.mockClear()

    // open the dropdown, click the other session.
    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await waitFor(() => expect(screen.queryByText('Older chat')).not.toBeNull())
    fireEvent.click(screen.getByText('Older chat'))

    await waitFor(() => {
      // persisted via the setChatSession client (id + provider)
      expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'other-sess', 'claude', 'keep_main')
      // then a forceRespawn ensure
      expect(lastEnsureCall()?.forceRespawn).toBe(true)
    })
  })
})

describe('guard: the Switch Primary session menu floats on the shared menu layer', () => {
  it('portals to the page, fixed, outside the header (floating Thread buttons never cover it), and Escape closes it', async () => {
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') {
        return [{ sessionId: 'other-sess', title: 'Older chat', timestamp: 2, messageCount: 3, provider: 'claude' }]
      }
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    const trigger = screen.getByLabelText('Switch Primary session')
    fireEvent.click(trigger)
    const list = await screen.findByTestId('pinned-session-list')
    const menu = list.closest('[data-k2-float-menu]') as HTMLElement
    expect(menu).not.toBeNull()
    // Not drawn in place: a child of the page itself, not of the header the floats live in.
    expect(menu.parentElement).toBe(document.body)
    expect(screen.getByTestId('pinned-chat-header').contains(menu)).toBe(false)
    expect(menu.style.position).toBe('fixed')
    expect(Number(menu.style.zIndex)).toBeGreaterThanOrEqual(400)
    expect(trigger.getAttribute('aria-expanded')).toBe('true')

    fireEvent.keyDown(document, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByTestId('pinned-session-list')).toBeNull())
    expect(trigger.getAttribute('aria-expanded')).toBe('false')
  })
})

// ── Slice 4 (agent-degeneralization) — multi-agent canonical dropdown ─────
//
// The picker lists EVERY provider's sessions for the workspace (the
// claude-only filter is gone), renders a provider mark per row, and a
// pick persists the row's provider alongside the id so the daemon stamps
// workspace_sessions.harness and respawns in that harness's grammar.

describe('Slice 4 — multi-agent canonical-session dropdown', () => {
  const MIXED_ROWS = [
    { sessionId: 'claude-sess', title: 'Claude chat', timestamp: 3, messageCount: 5, provider: 'claude' },
    { sessionId: 'pi-sess', title: 'Pi chat', timestamp: 2, messageCount: 4, provider: 'pi' },
    { sessionId: 'codex-sess', title: 'Codex chat', timestamp: 1, messageCount: 2, provider: 'codex' },
  ]

  it('lists ALL providers’ sessions with a provider icon per row (no claude filter)', async () => {
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') return MIXED_ROWS
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await waitFor(() => expect(screen.queryByText('Pi chat')).not.toBeNull())

    // Every provider's session renders — the old filter dropped pi/codex.
    expect(screen.queryByText('Claude chat')).not.toBeNull()
    expect(screen.queryByText('Codex chat')).not.toBeNull()

    // Each row carries its provider's icon.
    const icons = screen.getAllByTestId('provider-icon')
    expect(icons.map((el) => el.getAttribute('data-provider'))).toEqual([
      'claude', 'pi', 'codex',
    ])
  })

  it('shows the current session’s provider icon on the closed dropdown trigger', async () => {
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') {
        return [
          { sessionId: 'claude-1', title: 'Current', timestamp: 9, messageCount: 3, provider: 'pi' },
          ...MIXED_ROWS,
        ]
      }
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    const trigger = screen.getByLabelText('Switch Primary session')
    await waitFor(() => {
      const icon = trigger.querySelector('[data-testid="provider-icon"]')
      expect(icon).not.toBeNull()
      expect(icon?.getAttribute('data-provider')).toBe('pi')
    })
  })

  it('picking a NON-claude row persists its provider via set-chat-session then respawns', async () => {
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') return MIXED_ROWS
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.daemonCliPost.mockClear()

    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await waitFor(() => expect(screen.queryByText('Pi chat')).not.toBeNull())
    fireEvent.click(screen.getByText('Pi chat'))

    await waitFor(() => {
      expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'pi-sess', 'pi', 'keep_main')
      // The respawn goes through ensure-pinned-chat — the DAEMON resolves
      // the stored harness's command; the renderer sends no command/args.
      expect(lastEnsureCall()?.forceRespawn).toBe(true)
    })
    expect(screen.getByTestId('terminal-pane').getAttribute('data-command')).toBe('NONE')
    expect(screen.getByTestId('terminal-pane').getAttribute('data-args')).toBe('NONE')
  })

  it('rows without a provider (older daemon) degrade to claude', async () => {
    h.daemonCliGet.mockImplementation(async (route: string): Promise<unknown> => {
      if (route === 'chat/list') {
        return [{ sessionId: 'legacy-sess', title: 'Legacy chat', timestamp: 1, messageCount: 1 }]
      }
      if (route === 'chat/custom-names') return {}
      return undefined
    })
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await waitFor(() => expect(screen.queryByText('Legacy chat')).not.toBeNull())
    expect(screen.getByTestId('provider-icon').getAttribute('data-provider')).toBe('claude')

    fireEvent.click(screen.getByText('Legacy chat'))
    await waitFor(() => {
      expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'legacy-sess', 'claude', 'keep_main')
    })
  })
})

// ── 0.46.14 — a picked chat with its own Thread: which Thread the main chat shows ──

describe('picking a chat that has its own Thread asks which Thread the main chat keeps', () => {
  const ROWS = [{ sessionId: 'side-sess', title: 'Reviewer', timestamp: 2, messageCount: 3, provider: 'claude' }]
  const post = (id: string) => ({ collection: 'thread', seq: 1, id, doc: { id, kind: 'text', from: 'owner', body: id } })
  /** `thread` reads: the picked chat (`side-sess`) and the main chat (any
   *  other address) answer with a message when told to. */
  function threads(main: boolean, picked: boolean): void {
    h.daemonCliGet.mockImplementation(async (route: string, params?: unknown): Promise<unknown> => {
      if (route === 'chat/list') return ROWS
      if (route === 'chat/custom-names') return {}
      if (route === 'thread') {
        const addr = (params as { addr?: string } | undefined)?.addr ?? ''
        const has = addr === 'side-sess' ? picked : main
        return { conversation_id: addr, items: has ? [post(`m-${addr}`)] : [], has_more: false }
      }
      return undefined
    })
  }
  async function pick(): Promise<void> {
    // The shared dialog (App mounts it once) beside the pane.
    renderInRoom(room, <><AgentChatPane agentName="agent" projectPath="/ws" /><ConfirmDialog /></>)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.setChatSession.mockClear()
    await openAndPick()
  }
  async function openAndPick(): Promise<void> {
    fireEvent.click(screen.getByLabelText('Switch Primary session'))
    await waitFor(() => expect(screen.queryByText('Reviewer')).not.toBeNull())
    fireEvent.click(screen.getByText('Reviewer'))
  }
  const answer = (id: string): HTMLButtonElement | null =>
    document.querySelector<HTMLButtonElement>(`[data-confirm-choice="${id}"]`)

  it('both have a Thread: the dialog asks, keeping the main Thread has the focus, and it is what is sent', async () => {
    threads(true, true)
    await pick()
    await waitFor(() => expect(answer('keep_main')).not.toBeNull())
    expect(screen.getByText('Make Reviewer Primary?')).not.toBeNull()
    expect(screen.getByText('Choose which Thread Primary keeps.')).not.toBeNull()
    expect(answer('keep_main')?.textContent).toBe("Keep Primary's ThreadMoves Reviewer's Thread to its own address.")
    expect(answer('adopt_sidecar')?.textContent).toBe("Use Reviewer's ThreadMoves Primary's Thread to its own address.")
    // Enter presses the focused answer: keeping the main chat's Thread.
    expect(document.activeElement).toBe(answer('keep_main'))
    expect(h.setChatSession).not.toHaveBeenCalled()
    fireEvent.click(answer('keep_main')!)
    await waitFor(() => expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'side-sess', 'claude', 'keep_main'))
    expect(answer('keep_main')).toBeNull()
  })

  it("choosing the picked chat's Thread sends adopt_sidecar", async () => {
    threads(true, true)
    await pick()
    await waitFor(() => expect(answer('adopt_sidecar')).not.toBeNull())
    fireEvent.click(answer('adopt_sidecar')!)
    await waitFor(() => expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'side-sess', 'claude', 'adopt_sidecar'))
  })

  it('Cancel and Esc change nothing', async () => {
    threads(true, true)
    await pick()
    await waitFor(() => expect(answer('keep_main')).not.toBeNull())
    fireEvent.click(screen.getByText('Cancel'))
    await waitFor(() => expect(answer('keep_main')).toBeNull())
    await openAndPick()
    await waitFor(() => expect(answer('keep_main')).not.toBeNull())
    fireEvent.keyDown(document, { key: 'Escape' })
    await waitFor(() => expect(answer('keep_main')).toBeNull())
    expect(h.setChatSession).not.toHaveBeenCalled()
  })

  it('the picked chat has no Thread: no dialog, the main Thread follows (keep_main)', async () => {
    threads(true, false)
    await pick()
    await waitFor(() => expect(h.setChatSession).toHaveBeenCalledWith('/ws', 'side-sess', 'claude', 'keep_main'))
    expect(answer('keep_main')).toBeNull()
  })
})

describe('#683 daemon-owned path — broadcast re-attach / idle', () => {
  it('SessionRemoved(this workspace) → idle pane, NO auto-respawn', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    h.daemonCliPost.mockClear()

    // Daemon observed the child exit → broadcasts SessionRemoved.
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws' })
    })

    await waitFor(() => {
      expect(screen.queryByTestId('terminal-pane')).toBeNull()
      expect(screen.queryByText('Chat session ended')).not.toBeNull()
    })
    // CRITICAL: no auto-respawn — the daemon never auto-spawns a pinned chat.
    expect(h.daemonCliPost.mock.calls.filter((c) => c[0] === 'workspace/ensure-pinned-chat')).toHaveLength(0)
  })

  it('ignores SessionRemoved for a DIFFERENT workspace key', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    // In act: the event is handled (and anything it renders is drawn)
    // before the checks below.
    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'some-other-proj', workspace_path: '/ws' })
    })

    // Still attached — the event wasn't ours.
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.queryByText('Chat session ended')).toBeNull()
  })

  it('SessionAdded(this workspace) re-attaches after going idle (daemon respawn)', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    await act(async () => {
      h.sessionHandlers.current!.onRemoved!({ agent_name: 'proj-1', workspace_path: '/ws' })
    })
    await waitFor(() => expect(screen.queryByText('Chat session ended')).not.toBeNull())

    // Daemon respawned (e.g. k2 msg find-or-spawn) → SessionAdded.
    await act(async () => {
      h.sessionHandlers.current!.onAdded!({
        agent_name: 'proj-1',
        workspace_path: '/ws',
        session_id: 'sess-2',
      })
    })

    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
  })

  it('unsubscribes from session events on unmount', async () => {
    const { unmount } = renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    unmount()
    expect(h.unsubscribe).toHaveBeenCalled()
  })
})

// ── #689 — remount guard: don't react to your own SessionAdded echo ───────
//
// Bug: mount → ensure(false) → daemon emits SessionAdded for the session we
// JUST ensured → onAdded bumped attachNonce → TerminalPane REMOUNTED (the
// 1–3s flicker + tab icon/label reset). Fix: track the attached session id;
// a SessionAdded echoing it is a no-op. A DIFFERENT session id (or a
// forceRespawn we initiated) DOES re-attach.

describe('#689 remount guard — SessionAdded echo is a no-op', () => {
  it('SessionAdded for the ALREADY-ATTACHED session does NOT remount TerminalPane', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    // waitFor the mount counter, not just the DOM node: the probe increments
    // in useEffect, which can lag the first paint under full-suite load.
    await waitFor(() => expect(h.terminalMountCount.value).toBe(1))

    // The daemon echoes SessionAdded for the SAME session we just ensured.
    h.sessionHandlers.current!.onAdded!({
      agent_name: 'proj-1',
      workspace_path: '/ws',
      session_id: 'sess-1',
    })

    // No remount — still the original instance (no flicker, icon stable).
    await Promise.resolve()
    expect(h.terminalMountCount.value).toBe(1)
    expect(screen.queryByTestId('terminal-pane')).not.toBeNull()
  })

  it('SessionAdded for a DIFFERENT session DOES re-attach (remount)', async () => {
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(h.terminalMountCount.value).toBe(1))

    // A genuine change — the daemon respawned on a new session.
    h.sessionHandlers.current!.onAdded!({
      agent_name: 'proj-1',
      workspace_path: '/ws',
      session_id: 'sess-DIFFERENT',
    })

    // Remount happened (attachNonce bumped) → fresh TerminalPane instance.
    await waitFor(() => expect(h.terminalMountCount.value).toBe(2))
  })

  it('refresh (forceRespawn) re-attaches, and the new session’s echo is then a no-op', async () => {
    // mount returns sess-1; the refresh ensure returns sess-2.
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(h.terminalMountCount.value).toBe(1))

    h.daemonCliPost.mockResolvedValueOnce({
      sessionId: 'sess-2',
      claudeSessionId: 'claude-2',
      resumedExisting: false,
      command: 'claude',
      args: [],
      cols: 120,
      rows: 40,
      reused: false,
    })
    fireEvent.click(screen.getByLabelText('Refresh chat session'))

    // forceRespawn bumped attachNonce → remount onto the new PTY.
    await waitFor(() => expect(h.terminalMountCount.value).toBe(2))

    // The daemon's SessionAdded echo for sess-2 (the one we just respawned)
    // must NOT remount again — ensure() already stamped the ref to sess-2.
    h.sessionHandlers.current!.onAdded!({
      agent_name: 'proj-1',
      workspace_path: '/ws',
      session_id: 'sess-2',
    })
    await Promise.resolve()
    expect(h.terminalMountCount.value).toBe(2)
  })
})

describe('#683 capability gate — fallback to legacy renderer-orchestrated path', () => {
  it('when daemon-pinned-chat is UNSUPPORTED, runs the legacy path (resume-chat-args + breaker wiring, NO ensure)', async () => {
    h.supported.value = false
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" restoredSessionId="hint-1" />)

    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    // Legacy path NEVER calls ensure-pinned-chat.
    expect(h.daemonCliPost.mock.calls.filter((c) => c[0] === 'workspace/ensure-pinned-chat')).toHaveLength(0)

    const pane = screen.getByTestId('terminal-pane')
    // Legacy path resolves claude args in the renderer (cold-boot resume).
    expect(pane.getAttribute('data-command')).toBe('claude')
    expect(pane.getAttribute('data-args')).not.toBe('NONE')
    // Breaker is wired ONLY on the fallback path.
    expect(pane.getAttribute('data-has-onexit')).toBe('yes')
  })
})

describe('S2 overlay chrome (C3/C4/C10)', () => {
  it('a new pinned Chat opens in Split view: Terminal left, Thread right (0.46.10 default)', async () => {
    localStorage.clear()
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    const menu = screen.getByTestId('session-view-menu')
    expect(menu.getAttribute('data-view')).toBe('split')
    expect(menu.getAttribute('data-split-left')).toBe('terminal')
    expect(menu.getAttribute('data-split-right')).toBe('thread')
    // The ready pane hands the split to TerminalPane (mocked here) via the
    // session chrome; it asks for both sides.
    expect(h.terminalProps.current).not.toBeNull()
    // Remembered for this conversation on first show.
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'claude-1'))).toBe('split')
    localStorage.clear()
  })

  it('a pinned Chat with a saved Terminal view keeps it', async () => {
    localStorage.clear()
    localStorage.setItem(sessionViewTabStorageKey('local', 'claude-1'), 'terminal')
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    expect(screen.getByTestId('session-view-menu').getAttribute('data-view')).toBe('terminal')
    expect(screen.queryByTestId('session-split-right')).toBeNull()
    expect(localStorage.getItem(sessionViewTabStorageKey('local', 'claude-1'))).toBe('terminal')
    localStorage.clear()
  })

  it('floats its controls in Thread view, and keeps the bar in Terminal view', async () => {
    localStorage.clear()
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'thread', left: 'terminal', right: 'thread' }))
    const { unmount } = renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    const floating = screen.getByTestId('pinned-chat-header')
    expect(floating.hasAttribute('data-thread-floats')).toBe(true)
    expect(floating.className).not.toContain('border-b')
    expect(screen.getByTestId('session-view-button').getAttribute('data-k2-float')).toBe('pill')
    expect(screen.getByLabelText('Switch Primary session').getAttribute('data-k2-float')).toBe('pill')
    expect(screen.getByLabelText('Refresh chat session').getAttribute('data-k2-float')).toBe('round')
    // Terminal, Chatter and Heartbeats: one capsule after the view menu.
    const capsule = screen.getByTestId('thread-drawer-selector')
    expect(floating.contains(capsule)).toBe(true)
    expect(capsule.getAttribute('data-k2-float')).toBe('capsule')
    expect(Array.from(capsule.querySelectorAll('button')).map((b) => b.getAttribute('data-thread-drawer-segment'))).toEqual([
      'terminal',
      'chatter',
      'heartbeats',
    ])
    const chatter = screen.getByTestId('thread-panel-toggle-chatter')
    const beats = screen.getByTestId('thread-panel-toggle-heartbeats')
    fireEvent.click(chatter)
    expect(chatter.getAttribute('aria-pressed')).toBe('true')
    fireEvent.click(beats)
    expect(chatter.getAttribute('aria-pressed')).toBe('false')
    expect(beats.getAttribute('aria-pressed')).toBe('true')
    fireEvent.click(beats)
    expect(beats.getAttribute('aria-pressed')).toBe('false')
    unmount()

    localStorage.clear()
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'terminal', left: 'terminal', right: 'thread' }))
    renderInRoom(room, <AgentChatPane agentName="agent" projectPath="/ws" />)
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())
    const bar = screen.getByTestId('pinned-chat-header')
    expect(bar.hasAttribute('data-thread-floats')).toBe(false)
    expect(bar.className).toContain('border-b')
    expect(screen.getByLabelText('Refresh chat session').hasAttribute('data-k2-float')).toBe(false)
    expect(screen.queryByTestId('thread-drawer-selector')).toBeNull()
    localStorage.clear()
  })

  it('from Terminal, keeps ChatHeader dropdown on Thread without unmounting PTY', async () => {
    // A saved "New agents open in: Terminal" keeps winning over the default.
    localStorage.clear()
    localStorage.setItem('k2.newAgentView', JSON.stringify({ view: 'terminal', left: 'terminal', right: 'thread' }))
    renderInRoom(room,
      <>
        <AgentChatPane agentName="agent" projectPath="/ws" />
        <ContextMenu />
      </>,
    )
    await waitFor(() => expect(screen.queryByTestId('terminal-pane')).not.toBeNull())

    expect(screen.getByTestId('session-view-menu').getAttribute('data-view')).toBe('terminal')
    expect(screen.queryByTestId('session-view-tabs')).toBeNull()
    expect(screen.queryByTestId('session-view-chat')).toBeNull()
    expect(screen.getByLabelText('Switch Primary session')).not.toBeNull()
    expect(screen.getByTestId('pinned-chat-header')).not.toBeNull()
    const header = screen.getByTestId('pinned-chat-header')
    const menu = screen.getByTestId('session-view-menu')
    expect(menu.parentElement?.parentElement?.parentElement).toBe(header)
    const rowKids = Array.from(menu.parentElement!.children)
    expect(rowKids.indexOf(menu)).toBe(0)

    await act(async () => {
      fireEvent.click(screen.getByTestId('session-view-button'))
    })
    expect(screen.getByTestId('session-view-menu').getAttribute('data-view')).toBe('terminal')
    const thread = document.querySelector('[data-context-menu] button')
    expect(thread).toBeTruthy()
    const threadRow = Array.from(document.querySelectorAll('[data-context-menu] button')).find((button) =>
      Array.from(button.querySelectorAll('span')).some((span) => span.textContent === 'Thread'),
    )
    expect(threadRow).toBeTruthy()
    await act(async () => {
      fireEvent.click(threadRow!)
    })

    expect(screen.getByTestId('session-view-menu').getAttribute('data-view')).toBe('thread')
    expect(screen.getByTestId('terminal-pane')).not.toBeNull()
    expect(screen.getByTestId('message-compose')).not.toBeNull()
    expect(screen.queryByTestId('thread-compose')).toBeNull()
    expect(h.terminalProps.current).not.toBeNull()
    expect(h.terminalProps.current!.showComposeBar).toBe(true)
    expect(screen.getByLabelText('Switch Primary session')).not.toBeNull()
    expect(screen.getByLabelText('Refresh chat session')).not.toBeNull()
    localStorage.clear()
  })
})
