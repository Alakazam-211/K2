// @vitest-environment jsdom
//
// #683 (0.39.39) — daemon-owned pinned-chat lifecycle, RENDERER cutover.
// `.k2/prds/daemon-owned-pinned-chat.md`.
//
// Verifies the renderer's reduced role against the FROZEN ensure-pinned-chat
// contract:
//   - mount  → POST ensure-pinned-chat {project} → attach (TerminalPane
//              renders under the canonical key, NO command/args)
//   - refresh → ensure {forceRespawn:true}
//   - dropdown switch → set-chat-session then ensure {forceRespawn:true}
//   - SessionRemoved(this workspace) → idle pane, NO auto-respawn
//   - SessionAdded(this workspace)  → re-attach
//   - capability gate: when daemon-pinned-chat is UNSUPPORTED, the legacy
//     renderer-orchestrated path runs (resume-chat-args + breaker wiring).
//
// All daemon/Tauri/terminal boundaries are mocked so the component graph
// imports inert under jsdom. TerminalPane is replaced by a probe that
// records the props the cutover cares about (attachAgentName, command,
// args, onChildExit).

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { act, screen, fireEvent, waitFor, cleanup, within, configure } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { useEffect } from 'react'

// Many tests here take 2.5-5 s on an idle machine (75 tests, 140 s in all;
// the slowest 4.3-5.0 s, and 4.6-5.5 s with half the CPUs busy: job
// e4ea8473), so vitest's 5 s default tipped them over on a busy run. 15 s
// for a whole test, as the legacy Start test already has. Each check waits
// up to 5 s, not Testing Library's 1 s: a pane still attaching on a busy
// run gave up at 1 s (job 2697e29a, 75 tests in 163 s). This file only, as
// PdfTab.test.tsx does. Moving their real-time waits to fake timers is its
// own item.
vi.setConfig({ testTimeout: 15_000 })
configure({ asyncUtilTimeout: 5_000 })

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

class FakeWS {
  url: string
  onmessage: ((ev: { data: string }) => void) | null = null
  constructor(url: string) {
    this.url = url
  }
  close() {}
}
vi.stubGlobal('WebSocket', FakeWS)

import { AgentChatPane, ASLEEP_LABEL } from './AgentChatPane'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { expectOnPopoverLayer } from '@/test-utils/popover-layer'
import { useTabsStore } from '@/stores/tabs'
import { sessionViewTabStorageKey } from '@/components/SessionView/sessionViewTab'
import { createStore } from 'zustand/vanilla'
import type { PresenceView } from '@/stores/server-view'

const EMPTY_PRESENCE = createStore<PresenceView>(() => ({ roster: [], supported: true }))

// Home M3 — the pane reads its room: the mocked tabs store, this suite's
// project list, and an activity sink (MS68). The scope is the primary one,
// so the `primaryOnly` request mocks still hold.
const room = testRoom({
  tabs: useTabsStore,
  projects: [{ id: 'proj-1', path: '/ws', workspaces: [] } as never],
  activity: { setViewing: vi.fn() },
  // Home M4: the pane reads its room's server's Active set (this suite's
  // live fixture).
  activeSet: {
    getState: () => ({ activeProjectIds: h.activeIds.value }),
    getInitialState: () => ({ activeProjectIds: h.activeIds.value }),
    subscribe: () => () => {},
  },
  // The terminal bar's eye/pencil reads who else is here: just you.
  presence: EMPTY_PRESENCE,
})

beforeEach(() => {
  cleanup()
  h.supported.value = true
  h.daemonCliPost.mockClear()
  h.daemonCliGet.mockClear()
  h.setChatSession.mockClear()
  h.resumeChatArgs.mockClear()
  h.stampAgentSessionId.mockClear()
  h.addTabToGroup.mockClear()
  h.unsubscribe.mockClear()
  h.sessionHandlers.current = null
  h.terminalProps.current = null
  h.terminalMountCount.value = 0
  h.activeIds.value = new Set()
  h.alive.value = true
  h.lookups.value = 0
})

function ensureBodies(): Array<Record<string, unknown>> {
  return h.daemonCliPost.mock.calls
    .filter((c) => c[0] === 'workspace/ensure-pinned-chat')
    .map((c) => (c[1] ?? {}) as Record<string, unknown>)
}

function lastEnsureCall(): Record<string, unknown> | null {
  const bodies = ensureBodies()
  return bodies.length === 0 ? null : bodies[bodies.length - 1]
}

/** Waits until the pane is attached to a session (the ensure answered).
 *  A view that shows the Thread draws a held pane while the ensure is in
 *  flight, so the pane being there is not enough: the header has no
 *  current chat until the pane lets go. */
async function waitAttached(): Promise<void> {
  await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
}

/** Waits for the first daemon POST to `route` that matches, and returns it. */
async function waitPost(
  route: string,
  match: (body: Record<string, unknown>) => boolean = () => true,
): Promise<[string, unknown?]> {
  return waitFor(() => {
    const call = h.daemonCliPost.mock.calls.find(
      (c) => c[0] === route && match((c[1] ?? {}) as Record<string, unknown>),
    )
    expect(call).toBeTruthy()
    return call!
  })
}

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

function mountEnsure(over: Record<string, unknown> = {}) {
  return {
    sessionId: 'sess-1',
    claudeSessionId: 'claude-1',
    resumedExisting: true,
    command: 'claude',
    args: ['--resume', 'claude-1'],
    cols: 80,
    rows: 24,
    reused: false,
    provider: 'claude',
    ...over,
  }
}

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
