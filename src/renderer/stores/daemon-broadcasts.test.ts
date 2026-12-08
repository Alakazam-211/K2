// 0.39.39 (#675/#677) — renderer cutover from polling to daemon broadcasts.
//
// Each renderer consumer (assistant / active-agents / CompanionSection)
// drops its `setInterval`/`setTimeout` poll
// and subscribes to the Wave B broadcast when the daemon supports it
// (`serverSupports('daemon-broadcasts')`), and KEEPS its polling fallback
// when it does not. This suite proves, per consumer:
//   - SUPPORTED  → it subscribes to its event AND does not install its poll.
//   - SUPPORTED  → its event handler triggers a refetch.
//   - UNSUPPORTED → it installs its poll (fallback) and does NOT subscribe.
//
// vitest env is `node` (no Tauri / WebSocket). We mock the session-events
// subscription helpers (the boundary this wave owns) + serverSupports, so
// importing the consumers is inert and we assert the wiring directly.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

// ── Boundary mocks (installed BEFORE the consumers import) ───────────────

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'daemon_ws_url') {
      return { state: 'unavailable', reason: 'test env', port: null, token: null }
    }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

// The capability gate — flipped per test.
const supports = vi.hoisted(() => ({ value: true }))
vi.mock('@/lib/server-capabilities', () => ({
  serverSupports: vi.fn(() => supports.value),
}))

// The session-events helpers this wave owns. We record registered handlers
// so a test can fire the event the consumer subscribed to.
const ev = vi.hoisted(() => {
  type Fn = (...a: unknown[]) => void
  const reg = {
    projects: [] as Fn[],
    agent: [] as Fn[],
    tunnel: [] as Fn[],
    appHello: [] as Fn[],
    sessionAdded: [] as Fn[],
    sessionRemoved: [] as Fn[],
    sessionActivity: [] as Fn[],
    activity: [] as Fn[],
    tabSubs: [] as Array<{ path: string; handlers: Record<string, Fn> }>,
  }
  return { reg }
})
vi.mock('@/stores/session-events', async () => {
  // Home M1: every subscription takes the server scope first; these
  // mocks fail loudly unless it is the primary scope.
  const { expectPrimaryScope } = await import('@/test-utils/scope')
  return {
    onProjectsChanged: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.projects.push(fn)
      return () => void (ev.reg.projects = ev.reg.projects.filter((f) => f !== fn))
    }),
    // Agent rename live update: projects.ts subscribes at load.
    onAgentIdentityChanged: vi.fn((scope: unknown) => {
      expectPrimaryScope(scope)
      return () => {}
    }),
    onAgentStatusChanged: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.agent.push(fn)
      return () => void (ev.reg.agent = ev.reg.agent.filter((f) => f !== fn))
    }),
    onTunnelStatusChanged: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.tunnel.push(fn)
      return () => void (ev.reg.tunnel = ev.reg.tunnel.filter((f) => f !== fn))
    }),
    onAppHello: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.appHello.push(fn)
      return () => void (ev.reg.appHello = ev.reg.appHello.filter((f) => f !== fn))
    }),
    onSessionAddedApp: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.sessionAdded.push(fn)
      return () => void (ev.reg.sessionAdded = ev.reg.sessionAdded.filter((f) => f !== fn))
    }),
    onSessionRemovedApp: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.sessionRemoved.push(fn)
      return () => void (ev.reg.sessionRemoved = ev.reg.sessionRemoved.filter((f) => f !== fn))
    }),
    onSessionActivityChanged: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.sessionActivity.push(fn)
      return () => void (ev.reg.sessionActivity = ev.reg.sessionActivity.filter((f) => f !== fn))
    }),
    // S5: the window server's activity feed (stores/activity.ts).
    onActivityChanged: vi.fn((scope: unknown, fn: (...a: unknown[]) => void) => {
      expectPrimaryScope(scope)
      ev.reg.activity.push(fn)
      return () => void (ev.reg.activity = ev.reg.activity.filter((f) => f !== fn))
    }),
    onAppResync: vi.fn((scope: unknown) => {
      expectPrimaryScope(scope)
      return () => {}
    }),
    // A11: the daemon's hook-install failure toast (not exercised here).
    onHooksInstallFailed: vi.fn((scope: unknown) => {
      expectPrimaryScope(scope)
      return () => {}
    }),
    subscribeToWorkspaceTabEvents: vi.fn(
      (scope: unknown, path: string, handlers: Record<string, (...a: unknown[]) => void>) => {
      expectPrimaryScope(scope)
        const entry = { path, handlers }
        ev.reg.tabSubs.push(entry)
        return () => void (ev.reg.tabSubs = ev.reg.tabSubs.filter((e) => e !== entry))
      },
    ),
    // tabs.ts's active-workspace subscription also opens the session-events
    // WS; inert here (orthogonal to the tab-title/order wiring under test).
    subscribeToWorkspaceSessionEvents: vi.fn(() => () => undefined),
  }
})

// Daemon transport boundary — keep every fire-and-forget fetch inert so a
// store's module-load / startup side effects (settings fetch, agents/running
// snapshot) don't reach the network in node and reject.
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 0, token: 't', secure: false, host: '127.0.0.1' })),
  daemonHttpBase: vi.fn(() => 'http://127.0.0.1:0'),
  daemonWsBase: vi.fn(() => 'ws://127.0.0.1:0'),
  invalidateDaemonWs: vi.fn(),
  prewarmDaemonWs: vi.fn(),
}))
// Daemon CLI boundary — controllable per test. `cli.getImpl` lets a test
// stub a GET response (e.g. the workspace-layouts/load re-fetch); posts are
// recorded so a test can assert `workspace/set-tab-title` fired.
const cli = vi.hoisted(() => ({
  posts: [] as Array<{ route: string; body: unknown }>,
  getImpl: (async () => []) as (route: string, params?: unknown) => Promise<unknown>,
  postImpl: (async () => ({})) as (route: string, body?: unknown) => Promise<unknown>,
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: vi.fn(primaryOnly(async (route: string, params?: unknown) => cli.getImpl(route, params))),
    daemonCliPost: vi.fn(primaryOnly(async (route: string, body?: unknown) => {
      cli.posts.push({ route, body })
      return cli.postImpl(route, body)
    })),
  }
})
vi.mock('@/lib/terminal-daemon', () => ({
  terminalListRunning: vi.fn(async () => []),
  terminalCreate: vi.fn(async () => undefined),
  terminalExists: vi.fn(async () => false),
}))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: Object.assign(vi.fn(() => undefined), {
    getState: () => ({ defaultAgent: null, agenticSystemsEnabled: true, fetchSettings: vi.fn() }),
    setState: vi.fn(),
    subscribe: vi.fn(() => () => undefined),
  }),
}))

// `startAgentPolling` fire-and-forgets `import('@tauri-apps/api/event')` to
// wire legacy hook/CLI listeners. The dynamic import resolves the REAL Tauri
// transport, which reaches for `window` and throws in node. That wiring is
// orthogonal to the broadcast cutover under test; stub a minimal `window` so
// `listen(...)` is inert instead of producing unhandled rejections.
vi.stubGlobal('window', {
  addEventListener: () => undefined,
  removeEventListener: () => undefined,
  __TAURI_INTERNALS__: { transformCallback: () => 0, invoke: async () => undefined },
})

// localStorage stub (some stores load it transitively in node).
const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})

beforeEach(() => {
  supports.value = true
  ev.reg.agent = []
  ev.reg.tunnel = []
  ev.reg.appHello = []
  ev.reg.sessionAdded = []
  ev.reg.sessionRemoved = []
  ev.reg.tabSubs = []
  cli.posts = []
  cli.getImpl = async () => []
  cli.postImpl = async () => ({})
  vi.clearAllTimers()
})

// The tabs module is shared across tests here; reset its layout-sync
// bookkeeping (acked layouts, revisions, save lanes, debounce) per test.
beforeEach(async () => {
  const { __resetLayoutSyncForTests } = await import('./tabs')
  __resetLayoutSyncForTests()
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.useRealTimers()
})

/** Deliver one app-level event to every handler registered for it. */
function fire(list: Array<(...a: unknown[]) => void>): (e: unknown) => void {
  return (e) => {
    for (const fn of [...list]) fn(e)
  }
}

// ── active-agents (#675.2) ──────────────────────────────────────────────

describe('active-agents — the daemon owns activity (prd-daemon-activity-and-thread-working-v1 S5)', () => {
  afterEach(async () => {
    const { stopAgentPolling } = await import('./active-agents')
    stopAgentPolling()
  })

  it('subscribes (no interval) to activity_changed; agent_status_changed only reaches the legacy adapter', async () => {
    vi.useFakeTimers()
    const setInterval = vi.spyOn(globalThis, 'setInterval')
    const { startAgentPolling, stopAgentPolling, useActiveAgentsStore } = await import(
      './active-agents'
    )
    // Stub pollOnce so the initial snapshot doesn't hit the daemon.
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)

    startAgentPolling()
    expect(ev.reg.activity.length).toBe(1)
    // The one hook subscriber is the activity feed's legacy adapter (RL13),
    // which drops it on a server with daemon activity (activity.test.ts).
    expect(ev.reg.agent.length).toBe(1)
    expect(setInterval).not.toHaveBeenCalled()
    stopAgentPolling()
    expect(ev.reg.activity.length).toBe(0)
    expect(ev.reg.agent.length).toBe(0)
  })

  it('falls back to the poll interval when NOT supported; the activity feed still attaches', async () => {
    vi.useFakeTimers()
    supports.value = false
    const setInterval = vi.spyOn(globalThis, 'setInterval')
    const { startAgentPolling, useActiveAgentsStore } = await import(
      './active-agents'
    )
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)

    startAgentPolling()
    expect(ev.reg.agent.length).toBe(1)
    expect(ev.reg.activity.length).toBe(1)
    expect(setInterval).toHaveBeenCalledTimes(1)
  })
})

// ── #688 — live-session dot from SessionAdded/SessionRemoved (NO poll) ─────
//
// Bug: the Active-bar "live session" dot stayed grey for a daemon-owned
// pinned chat opened AFTER startup. `liveSessionCwds` was rebuilt only in
// `pollOnce`, which (post Wave C-1) runs only at startup + reconnect. The
// fix subscribes APP-LEVEL to the daemon's SessionAdded/SessionRemoved and
// keeps `liveSessionCwds` fresh push-style. These tests prove the cwd is
// added on SessionAdded (dot turns green) and removed on SessionRemoved —
// with NO poll firing.

describe('active-agents — live-session dot push (#688)', () => {
  // An older daemon: no `activity-live-busy` (plan-agent-status-unify-v1
  // D1), so the renderer keeps its own live-session set.
  beforeEach(async () => {
    const { noteServerVersion } = await import('@/kessel/server-scope')
    noteServerVersion('local', null, [])
  })
  afterEach(async () => {
    const { stopAgentPolling } = await import('./active-agents')
    stopAgentPolling()
  })

  it('SessionAdded adds the cwd to liveSessionCwds (dot turns green, no poll)', async () => {
    vi.useFakeTimers()
    const { startAgentPolling, useActiveAgentsStore, projectHasLiveSession } =
      await import('./active-agents')
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)

    startAgentPolling()
    // The live-session dot, and the activity feed's legacy adapter (RL13:
    // it learns agent ↔ session ids from them on an older server only).
    expect(ev.reg.sessionAdded.length).toBe(2)
    expect(ev.reg.sessionRemoved.length).toBe(2)

    // Baseline: workspace cwd is NOT live.
    expect(
      projectHasLiveSession(
        useActiveAgentsStore.getState().liveSessionCwds,
        '/ws/pinned',
      ),
    ).toBe(false)

    // A daemon-owned pinned chat opened after startup → SessionAdded.
    fire(ev.reg.sessionAdded)({
      kind: 'session_added',
      workspace_path: '/ws/pinned',
      pane_group_id: null,
      agent_name: 'projP',
      command: 'claude',
      args: [],
      session_id: 'sess-1',
      isV2: true,
    })

    // Dot turns green WITHOUT a poll.
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/pinned')).toBe(true)
    expect(
      projectHasLiveSession(
        useActiveAgentsStore.getState().liveSessionCwds,
        '/ws/pinned',
      ),
    ).toBe(true)
  })

  it('SessionRemoved removes the cwd from liveSessionCwds (dot greys)', async () => {
    vi.useFakeTimers()
    const { startAgentPolling, useActiveAgentsStore } = await import(
      './active-agents'
    )
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)

    startAgentPolling()

    fire(ev.reg.sessionAdded)({
      kind: 'session_added',
      workspace_path: '/ws/pinned',
      pane_group_id: null,
      agent_name: 'projP',
      command: 'claude',
      args: [],
      session_id: 'sess-1',
      isV2: true,
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/pinned')).toBe(true)

    // The pinned chat exits → SessionRemoved (carries the same cwd + key).
    fire(ev.reg.sessionRemoved)({
      kind: 'session_removed',
      workspace_path: '/ws/pinned',
      pane_group_id: null,
      agent_name: 'projP',
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/pinned')).toBe(false)
  })

  it('SessionRemoved keeps the cwd green while another session shares it', async () => {
    vi.useFakeTimers()
    const { startAgentPolling, useActiveAgentsStore } = await import(
      './active-agents'
    )
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)

    startAgentPolling()

    // Two live sessions in the SAME cwd.
    fire(ev.reg.sessionAdded)({
      kind: 'session_added', workspace_path: '/ws/shared', pane_group_id: null,
      agent_name: 'keyA', command: 'claude', args: [], session_id: 's-a', isV2: true,
    })
    fire(ev.reg.sessionAdded)({
      kind: 'session_added', workspace_path: '/ws/shared', pane_group_id: 'tab-x',
      agent_name: 'tab-x', command: 'claude', args: [], session_id: 's-b', isV2: true,
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/shared')).toBe(true)

    // Closing ONE must not grey the dot — the other still lives there.
    fire(ev.reg.sessionRemoved)({
      kind: 'session_removed', workspace_path: '/ws/shared', pane_group_id: null,
      agent_name: 'keyA',
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/shared')).toBe(true)

    // Closing the last one greys it.
    fire(ev.reg.sessionRemoved)({
      kind: 'session_removed', workspace_path: '/ws/shared', pane_group_id: 'tab-x',
      agent_name: 'tab-x',
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/shared')).toBe(false)
  })
})

describe('active-agents — a daemon with rollup live (activity-live-busy)', () => {
  afterEach(async () => {
    const { noteServerVersion } = await import('@/kessel/server-scope')
    noteServerVersion('local', null, [])
    const { stopAgentPolling } = await import('./active-agents')
    stopAgentPolling()
  })

  it('SessionAdded no longer feeds the renderer live-session set', async () => {
    const { noteServerVersion } = await import('@/kessel/server-scope')
    noteServerVersion('local', null, ['activity-live-busy'])
    const { startAgentPolling, useActiveAgentsStore } = await import('./active-agents')
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)
    useActiveAgentsStore.setState({ liveSessionCwds: new Set() })
    startAgentPolling()
    fire(ev.reg.sessionAdded)({
      kind: 'session_added',
      workspace_path: '/ws/daemon-live',
      pane_group_id: null,
      agent_name: 'projD',
      command: 'claude',
      args: [],
      session_id: 'sess-d',
      isV2: true,
    })
    expect(useActiveAgentsStore.getState().liveSessionCwds.has('/ws/daemon-live')).toBe(false)
  })
})

// The review-queue (#675.3) cutover suite was deleted in 0.40.31 together
// with `stores/review-queue.ts` (the Review Queue UI is gone; ⌘J Running
// Agents is the surviving surface).

// ── tabs: tab titles (#676) ─────────────────────────────────────────────

// Seed a live workspace into backgroundWorkspaces and restore it so the
// fast path registers the tab-events subscription synchronously (no daemon
// GET dance). Returns the registered handler bundle + the tab id.
async function openWorkspaceWithLiveTab(
  tabsMod: typeof import('./tabs'),
  key: string,
  cwd: string,
): Promise<{ tabId: string; handlers: Record<string, (...a: unknown[]) => void> }> {
  const { useTabsStore } = tabsMod
  const tabId = 'tab-1'
  useTabsStore.setState({
    tabs: [],
    extraGroups: [],
    activeTabId: null,
    activeWorkspaceKey: null,
    backgroundWorkspaces: {
      [key]: {
        tabs: [
          {
            id: tabId,
            title: 'Original',
            mosaicTree: 'pg-1',
            paneGroups: new Map([['pg-1', { id: 'pg-1', items: [], activeItemIndex: 0 }]]),
          },
        ],
        activeTabId: tabId,
        extraGroups: [],
        splitCount: 1,
        activeGroupIndex: 0,
      },
    } as never,
  })
  await useTabsStore.getState().restoreWorkspace(key, cwd)
  expect(ev.reg.tabSubs.length).toBe(1)
  return { tabId, handlers: ev.reg.tabSubs[0].handlers }
}

describe('tabs — tab-title daemon-canonical (#676)', () => {
  it('setTabTitle POSTs workspace/set-tab-title when supported', async () => {
    const tabsMod = await import('./tabs')
    const { useTabsStore } = tabsMod
    const { tabId } = await openWorkspaceWithLiveTab(tabsMod, 'projA:wsA', '/ws/a')

    cli.posts = [] // ignore the restore's layout saves
    useTabsStore.getState().setTabTitle(tabId, 'Renamed')

    const post = cli.posts.find((p) => p.route === 'workspace/set-tab-title')
    expect(post).toBeDefined()
    expect(post!.body).toMatchObject({ projectId: 'projA', tabId, title: 'Renamed' })
    // Local apply happened too.
    const t = useTabsStore.getState().tabs.find((x) => x.id === tabId)
    expect(t?.title).toBe('Renamed')
  })

  it('does NOT POST set-tab-title when unsupported (local-only fallback)', async () => {
    supports.value = false
    const tabsMod = await import('./tabs')
    const { useTabsStore } = tabsMod
    // Unsupported: no tab-events sub opens; drive setTabTitle on a plain tab.
    useTabsStore.setState({
      tabs: [
        {
          id: 'tab-x',
          title: 'Original',
          mosaicTree: 'pg-x',
          paneGroups: new Map([['pg-x', { id: 'pg-x', items: [], activeItemIndex: 0 }]]),
        },
      ] as never,
      extraGroups: [],
      activeTabId: 'tab-x',
      activeWorkspaceKey: 'projA:wsA',
    })
    cli.posts = []
    useTabsStore.getState().setTabTitle('tab-x', 'Renamed')

    expect(cli.posts.find((p) => p.route === 'workspace/set-tab-title')).toBeUndefined()
    expect(useTabsStore.getState().tabs.find((x) => x.id === 'tab-x')?.title).toBe('Renamed')
  })

  it('tab_title_changed event applies the title locally without re-POST', async () => {
    const tabsMod = await import('./tabs')
    const { useTabsStore } = tabsMod
    const { tabId, handlers } = await openWorkspaceWithLiveTab(tabsMod, 'projA:wsA', '/ws/a')

    cli.posts = []
    handlers.onTabTitleChanged({
      kind: 'tab_title_changed',
      workspacePath: '/ws/a',
      project: '/ws/a',
      tabId,
      title: 'FromOtherClient',
    })

    expect(useTabsStore.getState().tabs.find((x) => x.id === tabId)?.title).toBe('FromOtherClient')
    // Applying a remote rename must NOT echo a POST back (no feedback loop).
    expect(cli.posts.find((p) => p.route === 'workspace/set-tab-title')).toBeUndefined()
  })
})

// ── tabs: tab-order revision LWW (#677.3) ───────────────────────────────

describe('tabs — tab-order revision conflict (#677.3)', () => {
  it('skips a stale tab_order_changed (revision <= base) — no layout re-fetch', async () => {
    const tabsMod = await import('./tabs')
    const { __setLayoutRevisionForTests, __getLayoutRevisionForTests } = tabsMod
    const { handlers } = await openWorkspaceWithLiveTab(tabsMod, 'projB:wsB', '/ws/b')

    __setLayoutRevisionForTests('projB:wsB', 5)
    const getSpy = vi.fn(async () => null)
    cli.getImpl = getSpy as never

    // A broadcast at-or-below our base = our own (or older) write — skip.
    handlers.onTabOrderChanged({
      kind: 'tab_order_changed',
      workspacePath: '/ws/b',
      project: 'projB',
      workspace: 'wsB',
      revision: 5,
    })

    expect(getSpy).not.toHaveBeenCalled()
    expect(__getLayoutRevisionForTests('projB:wsB')).toBe(5)
  })

  it('re-fetches the layout on a newer tab_order_changed (remote reorder)', async () => {
    const tabsMod = await import('./tabs')
    const { useTabsStore, __setLayoutRevisionForTests, __getLayoutRevisionForTests } = tabsMod
    const { handlers } = await openWorkspaceWithLiveTab(tabsMod, 'projB:wsB', '/ws/b')

    __setLayoutRevisionForTests('projB:wsB', 2)
    const remoteLayout = {
      version: 2,
      tabs: [
        { id: 'tab-remote', title: 'Remote', mosaicTree: 'pg-r', paneGroups: { 'pg-r': { id: 'pg-r', items: [], activeItemIndex: 0 } } },
      ],
      activeTabId: 'tab-remote',
      splitCount: 1,
      activeGroupIndex: 0,
    }
    cli.getImpl = async (route: string) =>
      route === 'workspace-layouts/load' ? JSON.stringify(remoteLayout) : null

    handlers.onTabOrderChanged({
      kind: 'tab_order_changed',
      workspacePath: '/ws/b',
      project: 'projB',
      workspace: 'wsB',
      revision: 7,
    })
    // Let the async re-fetch (GET → JSON.parse → restoreLayout) settle.
    await new Promise((r) => setTimeout(r, 0))
    await new Promise((r) => setTimeout(r, 0))

    // Base advanced to the remote revision, and the remote layout was
    // adopted (restoreLayout assigns fresh tab ids, so match on title).
    expect(__getLayoutRevisionForTests('projB:wsB')).toBe(7)
    const tabs = useTabsStore.getState().tabs
    expect(tabs.length).toBe(1)
    expect(tabs[0].title).toBe('Remote')
  })
})

// ── tabs: silent remote-reorder adoption — no echo loop (#676/#677) ──────
//
// The 0.39.39 regression: with ≥2 clients on one daemon, adopting a peer's
// reorder triggered a fresh `workspace-layouts/save` (via the store's
// debounced autosave subscription firing on the `restoreLayout` set), which
// bumped the revision and re-broadcast `tab_order_changed` → the other client
// adopted → re-saved → infinite ping-pong. The fix makes adoption SILENT.
describe('tabs — silent remote-reorder adoption (no echo loop) (#676/#677)', () => {
  it('adopts a newer tab_order_changed WITHOUT echoing workspace-layouts/save', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { useTabsStore, __setLayoutRevisionForTests } = tabsMod
    const { handlers } = await openWorkspaceWithLiveTab(tabsMod, 'projB:wsB', '/ws/b')

    __setLayoutRevisionForTests('projB:wsB', 2)
    const remoteLayout = {
      version: 2,
      tabs: [
        { id: 'tab-remote', title: 'Remote', mosaicTree: 'pg-r', paneGroups: { 'pg-r': { id: 'pg-r', items: [], activeItemIndex: 0 } } },
      ],
      activeTabId: 'tab-remote',
      splitCount: 1,
      activeGroupIndex: 0,
    }
    cli.getImpl = async (route: string) =>
      route === 'workspace-layouts/load' ? JSON.stringify(remoteLayout) : null

    // Clear the restore's own (legitimate) layout saves before the adoption.
    cli.posts = []

    handlers.onTabOrderChanged({
      kind: 'tab_order_changed',
      workspacePath: '/ws/b',
      project: 'projB',
      workspace: 'wsB',
      revision: 7,
    })

    // Flush the async re-fetch (GET → JSON.parse → restoreLayout) AND advance
    // past the 1000ms autosave debounce window. If the adoption echoed, the
    // debounced `workspace-layouts/save` would have fired by now.
    await vi.runAllTimersAsync()

    // The peer's layout was adopted locally...
    const tabs = useTabsStore.getState().tabs
    expect(tabs.length).toBe(1)
    expect(tabs[0].title).toBe('Remote')

    // ...but the adopting client did NOT echo a save back (the loop-breaker).
    expect(cli.posts.find((p) => p.route === 'workspace-layouts/save')).toBeUndefined()
  })

  it('two-client convergence: a second adoption at the same revision is a no-op (no re-fetch, no save)', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { __setLayoutRevisionForTests, __getLayoutRevisionForTests } = tabsMod
    const { handlers } = await openWorkspaceWithLiveTab(tabsMod, 'projB:wsB', '/ws/b')

    __setLayoutRevisionForTests('projB:wsB', 2)
    const remoteLayout = {
      version: 2,
      tabs: [
        { id: 'tab-remote', title: 'Remote', mosaicTree: 'pg-r', paneGroups: { 'pg-r': { id: 'pg-r', items: [], activeItemIndex: 0 } } },
      ],
      activeTabId: 'tab-remote',
      splitCount: 1,
      activeGroupIndex: 0,
    }
    const getSpy = vi.fn(async (route: string) =>
      route === 'workspace-layouts/load' ? JSON.stringify(remoteLayout) : null,
    )
    cli.getImpl = getSpy as never
    cli.posts = []

    // First adoption: base 2 < revision 7 → fetch + adopt, base advances to 7.
    handlers.onTabOrderChanged({
      kind: 'tab_order_changed', workspacePath: '/ws/b', project: 'projB', workspace: 'wsB', revision: 7,
    })
    await vi.runAllTimersAsync()
    expect(__getLayoutRevisionForTests('projB:wsB')).toBe(7)
    const fetchesAfterFirst = getSpy.mock.calls.length

    // Second client re-broadcasts at the SAME revision (the daemon echoes the
    // canonical state). Because the adoption did NOT bump the revision, this is
    // <= our base → a pure no-op: no re-fetch, no save. This is what makes two
    // clients converge instead of ping-ponging.
    handlers.onTabOrderChanged({
      kind: 'tab_order_changed', workspacePath: '/ws/b', project: 'projB', workspace: 'wsB', revision: 7,
    })
    await vi.runAllTimersAsync()

    expect(getSpy.mock.calls.length).toBe(fetchesAfterFirst) // no new layout fetch
    expect(cli.posts.find((p) => p.route === 'workspace-layouts/save')).toBeUndefined()
    expect(__getLayoutRevisionForTests('projB:wsB')).toBe(7)
  })

  it('does NOT suppress a legitimate user-initiated save (drag-reorder) outside the adoption window', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { useTabsStore } = tabsMod
    await openWorkspaceWithLiveTab(tabsMod, 'projB:wsB', '/ws/b')
    cli.posts = []

    // A normal local layout save (e.g. drag-reorder commit) must still POST.
    useTabsStore.getState().saveLayoutForWorkspace('projB', 'wsB')
    await vi.runAllTimersAsync()

    expect(cli.posts.find((p) => p.route === 'workspace-layouts/save')).toBeDefined()
  })
})

// ── tabs: in-place reorder on remote adoption — no remount/flicker (#676/#677)
//
// Companion to the silent-adoption fix: a PURE reorder of the current tab set
// (same tabs, different order) must permute the EXISTING `Tab` objects in
// place — preserving each tab's `id` (the React key) and its live
// `paneGroups`/terminals — instead of the full `restoreLayout` rebuild (which
// re-mints every tab/pane id → React unmounts+remounts every terminal AND the
// pinned-chat pane → a full terminal reload/flicker for a single reorder).
// `restoreLayout` is the fallback ONLY when the tab SET actually differs.
describe('tabs — in-place reorder on remote adoption (no remount) (#676/#677)', () => {
  // Seed a live workspace with TWO tabs (each owning one paneGroup) so a
  // reorder is meaningful. After restore, tab ids are re-minted but the main-
  // group paneGroupIds are preserved ("Reuse the saved ID"), which is the
  // stable identity the in-place reorder matches on. Returns the live tab
  // ids/pgIds (post-restore) + the registered handler bundle.
  async function openWorkspaceWithTwoLiveTabs(
    tabsMod: typeof import('./tabs'),
    key: string,
    cwd: string,
  ): Promise<{
    tabIds: string[]
    pgIds: string[]
    handlers: Record<string, (...a: unknown[]) => void>
  }> {
    const { useTabsStore } = tabsMod
    useTabsStore.setState({
      tabs: [],
      extraGroups: [],
      activeTabId: null,
      activeWorkspaceKey: null,
      backgroundWorkspaces: {
        [key]: {
          tabs: [
            {
              id: 'seed-1',
              title: 'One',
              mosaicTree: 'pg-1',
              paneGroups: new Map([['pg-1', { id: 'pg-1', items: [], activeItemIndex: 0 }]]),
            },
            {
              id: 'seed-2',
              title: 'Two',
              mosaicTree: 'pg-2',
              paneGroups: new Map([['pg-2', { id: 'pg-2', items: [], activeItemIndex: 0 }]]),
            },
          ],
          activeTabId: 'seed-1',
          extraGroups: [],
          splitCount: 1,
          activeGroupIndex: 0,
        },
      } as never,
    })
    await useTabsStore.getState().restoreWorkspace(key, cwd)
    expect(ev.reg.tabSubs.length).toBe(1)
    const liveTabs = useTabsStore.getState().tabs
    expect(liveTabs.length).toBe(2)
    return {
      tabIds: liveTabs.map((t) => t.id),
      pgIds: liveTabs.map((t) => Array.from(t.paneGroups.keys())[0]),
      handlers: ev.reg.tabSubs[0].handlers,
    }
  }

  // A serialized tab carrying a single paneGroup keyed by `pgId` — the shape
  // the daemon persists and `workspace-layouts/load` returns.
  function serializedTabFor(pgId: string, title: string) {
    return {
      id: `serialized-${pgId}`,
      title,
      mosaicTree: pgId,
      paneGroups: { [pgId]: { id: pgId, items: [], activeItemIndex: 0 } },
    }
  }

  it('PURE reorder permutes the SAME tab ids in place — no new ids, no save POST', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { useTabsStore, __setLayoutRevisionForTests } = tabsMod
    const { tabIds, pgIds, handlers } = await openWorkspaceWithTwoLiveTabs(
      tabsMod,
      'projC:wsC',
      '/ws/c',
    )

    __setLayoutRevisionForTests('projC:wsC', 2)
    // Peer reordered: the SAME two paneGroups in SWAPPED order.
    const remoteLayout = {
      version: 2,
      tabs: [serializedTabFor(pgIds[1], 'Two'), serializedTabFor(pgIds[0], 'One')],
      activeTabId: `serialized-${pgIds[0]}`,
      splitCount: 1,
      activeGroupIndex: 0,
    }
    cli.getImpl = async (route: string) =>
      route === 'workspace-layouts/load' ? JSON.stringify(remoteLayout) : null
    cli.posts = []

    handlers.onTabOrderChanged({
      kind: 'tab_order_changed',
      workspacePath: '/ws/c',
      project: 'projC',
      workspace: 'wsC',
      revision: 7,
    })
    await vi.runAllTimersAsync()

    const after = useTabsStore.getState().tabs
    // Same SET of ids, reversed order — a permutation of the EXISTING tabs.
    expect(after.map((t) => t.id)).toEqual([tabIds[1], tabIds[0]])
    // The exact same Set of ids (no id was minted / dropped → no remount).
    expect(new Set(after.map((t) => t.id))).toEqual(new Set(tabIds))
    // paneGroupIds (and thus the live terminals) were reused, not re-minted.
    expect(after.map((t) => Array.from(t.paneGroups.keys())[0])).toEqual([pgIds[1], pgIds[0]])
    // The active tab object stayed active (its id is unchanged in place).
    expect(useTabsStore.getState().activeTabId).toBe(tabIds[0])
    // Adoption was visual-only — NO save echoed back to the daemon.
    expect(cli.posts.find((p) => p.route === 'workspace-layouts/save')).toBeUndefined()
  })

  it('falls back to restoreLayout (rebuild) when the tab SET differs (tab added)', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { useTabsStore, __setLayoutRevisionForTests } = tabsMod
    const { tabIds, pgIds, handlers } = await openWorkspaceWithTwoLiveTabs(
      tabsMod,
      'projC:wsC',
      '/ws/c',
    )

    __setLayoutRevisionForTests('projC:wsC', 2)
    // Peer ADDED a third tab (new paneGroup) — the SET differs, so the
    // in-place path must NOT apply; the full rebuild adopts the new tab.
    const remoteLayout = {
      version: 2,
      tabs: [
        serializedTabFor(pgIds[0], 'One'),
        serializedTabFor(pgIds[1], 'Two'),
        serializedTabFor('pg-3-new', 'Three'),
      ],
      activeTabId: 'serialized-pg-3-new',
      splitCount: 1,
      activeGroupIndex: 0,
    }
    cli.getImpl = async (route: string) =>
      route === 'workspace-layouts/load' ? JSON.stringify(remoteLayout) : null
    cli.posts = []

    handlers.onTabOrderChanged({
      kind: 'tab_order_changed',
      workspacePath: '/ws/c',
      project: 'projC',
      workspace: 'wsC',
      revision: 7,
    })
    await vi.runAllTimersAsync()

    const after = useTabsStore.getState().tabs
    // The added tab was adopted → 3 tabs now.
    expect(after.length).toBe(3)
    expect(after.map((t) => t.title)).toEqual(['One', 'Two', 'Three'])
    // restoreLayout re-mints tab ids on the rebuild path — the old ids are gone
    // (this is the remount path we accept only when the set changed).
    for (const oldId of tabIds) {
      expect(after.some((t) => t.id === oldId)).toBe(false)
    }
    // Still silent — adoption never echoes a save (the #1 invariant holds on
    // the fallback path too).
    expect(cli.posts.find((p) => p.route === 'workspace-layouts/save')).toBeUndefined()
  })
})

// ── tabs: 409 layout_revision_conflict merges, never drops (V15/V18) ────
//
// Split view with two windows: the daemon refuses a save whose
// `baseRevision` is behind. The window merges its change onto the newer
// layout by tab id and saves again with the fresh base — the conflict never
// goes to the blind retry, and a close is never lost.
describe('tabs — layout revision conflict merge (V18)', () => {
  function sTab(id: string, pg: string) {
    return {
      id,
      title: id,
      mosaicTree: pg,
      paneGroups: { [pg]: { id: pg, items: [{ id: `item-${pg}`, type: 'terminal', paneGroupId: pg }], activeItemIndex: 0 } },
    }
  }

  it('a close that hits 409 is merged onto the newer layout and saved with the fresh base', async () => {
    vi.useFakeTimers()
    const tabsMod = await import('./tabs')
    const { useTabsStore, __setLayoutRevisionForTests, __setAckedLayoutForTests, __getLayoutRevisionForTests } = tabsMod
    const key = 'projM:wsM'
    useTabsStore.setState({
      tabs: [],
      extraGroups: [],
      activeTabId: null,
      activeWorkspaceKey: null,
      backgroundWorkspaces: {
        [key]: {
          tabs: [
            { id: 'tab-a', title: 'tab-a', mosaicTree: 'pg-a', paneGroups: new Map([['pg-a', { id: 'pg-a', items: [{ id: 'item-pg-a', type: 'terminal', data: { terminalId: 'pg-a', cwd: '/ws/m', renderer: 'kessel' } }], activeItemIndex: 0 }]]) },
            { id: 'tab-x', title: 'tab-x', mosaicTree: 'pg-x', paneGroups: new Map([['pg-x', { id: 'pg-x', items: [{ id: 'item-pg-x', type: 'terminal', data: { terminalId: 'pg-x', cwd: '/ws/m', renderer: 'kessel' } }], activeItemIndex: 0 }]]) },
          ],
          activeTabId: 'tab-a',
          extraGroups: [],
          splitCount: 1,
          activeGroupIndex: 0,
        },
      } as never,
    })
    await useTabsStore.getState().restoreWorkspace(key, '/ws/m')
    await vi.runAllTimersAsync()
    // What this window last knew the daemon had: revision 3 with A and X.
    __setAckedLayoutForTests(key, { version: 2, tabs: [sTab('tab-a', 'pg-a'), sTab('tab-x', 'pg-x')] } as never)
    __setLayoutRevisionForTests(key, 3)

    // Meanwhile the other window saved revision 4: A, X, and its new B.
    const remote = { version: 2, tabs: [sTab('tab-a', 'pg-a'), sTab('tab-x', 'pg-x'), sTab('tab-b', 'pg-b')] }
    cli.getImpl = async (route: string) =>
      route === 'workspace-layouts/load' ? { layoutJson: JSON.stringify(remote), revision: 4 } : []
    let saves = 0
    cli.postImpl = async (route: string, body?: unknown) => {
      if (route !== 'workspace-layouts/save') return {}
      saves += 1
      const base = (body as { baseRevision?: number }).baseRevision
      if (base !== 4) throw new Error('layout_revision_conflict')
      return { success: true, revision: 5 }
    }
    cli.posts = []

    useTabsStore.getState().removeTab('tab-x')
    await vi.runAllTimersAsync()

    const layoutSaves = cli.posts.filter((p) => p.route === 'workspace-layouts/save')
    expect(layoutSaves).toHaveLength(2)
    expect((layoutSaves[0].body as { baseRevision: number }).baseRevision).toBe(3)
    const merged = layoutSaves[1].body as { baseRevision: number; layoutJson: string }
    expect(merged.baseRevision).toBe(4)
    expect((JSON.parse(merged.layoutJson) as { tabs: Array<{ id: string }> }).tabs.map((t) => t.id)).toEqual(['tab-a', 'tab-b'])
    expect(useTabsStore.getState().tabs.map((t) => t.id)).toEqual(['tab-a', 'tab-b'])
    expect(__getLayoutRevisionForTests(key)).toBe(5)
    // No blind retry of the refused save afterwards.
    expect(saves).toBe(2)
  })
})

// ── heartbeat-sessions: heartbeat_state_changed (#677.1) ────────────────

describe('heartbeat-sessions — heartbeat-live cutover (#677.1)', () => {
  function seedRow(store: typeof import('./heartbeat-sessions')['useHeartbeatSessionsStore']) {
    store.setState({
      active: [
        {
          row: {
            id: 'hb-1',
            projectId: 'projH',
            name: 'nightly',
            frequency: 'daily',
            specJson: '{}',
            wakeupPath: '/w',
            enabled: true,
            lastFired: null,
            lastSessionId: null,
            archivedAt: null,
            createdAt: 0,
          },
          state: 'scheduled',
          liveTerminalId: null,
        },
      ],
      archived: [],
      loadedFor: '/ws/h',
    } as never)
  }

  it('subscribes when supported; live event flips the row to live', async () => {
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore, subscribeHeartbeatLive, unsubscribeHeartbeatLive } = mod
    seedRow(useHeartbeatSessionsStore)

    subscribeHeartbeatLive('/ws/h')
    expect(ev.reg.tabSubs.length).toBe(1)

    ev.reg.tabSubs[0].handlers.onHeartbeatStateChanged({
      kind: 'heartbeat_state_changed',
      workspacePath: '',
      project: 'projH',
      agent: 'nightly',
      live: true,
    })
    expect(useHeartbeatSessionsStore.getState().active[0].state).toBe('live')

    ev.reg.tabSubs[0].handlers.onHeartbeatStateChanged({
      kind: 'heartbeat_state_changed',
      workspacePath: '',
      project: 'projH',
      agent: 'nightly',
      live: false,
    })
    // live=false re-derives the idle state (no lastSessionId → scheduled).
    expect(useHeartbeatSessionsStore.getState().active[0].state).toBe('scheduled')

    unsubscribeHeartbeatLive()
  })

  it('does NOT subscribe when unsupported (poll-derivation fallback)', async () => {
    supports.value = false
    const mod = await import('./heartbeat-sessions')
    const { subscribeHeartbeatLive } = mod

    subscribeHeartbeatLive('/ws/h')
    expect(ev.reg.tabSubs.length).toBe(0)
  })

  it('applyHeartbeatLive ignores a non-matching row', async () => {
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore } = mod
    seedRow(useHeartbeatSessionsStore)

    useHeartbeatSessionsStore.getState().applyHeartbeatLive('projH', 'other-hb', true)
    expect(useHeartbeatSessionsStore.getState().active[0].state).toBe('scheduled')
  })

  // ── heartbeat_roster_changed (heartbeat-drawer live-update fix) ────────

  it('roster event for the loaded project triggers ONE debounced refresh (burst coalesces)', async () => {
    vi.useFakeTimers()
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore, subscribeHeartbeatLive, unsubscribeHeartbeatLive } = mod
    seedRow(useHeartbeatSessionsStore)
    const originalRefresh = useHeartbeatSessionsStore.getState().refresh
    const refreshSpy = vi.fn(async () => undefined)
    useHeartbeatSessionsStore.setState({ refresh: refreshSpy } as never)

    try {
      subscribeHeartbeatLive('/ws/h')
      expect(ev.reg.tabSubs.length).toBe(1)

      // A CLI batch: three mutations arrive back-to-back.
      for (let i = 0; i < 3; i++) {
        ev.reg.tabSubs[0].handlers.onHeartbeatRosterChanged({
          kind: 'heartbeat_roster_changed',
          workspacePath: '/ws/h',
          projectId: 'projH',
        })
      }
      // Trailing debounce — nothing fires synchronously.
      expect(refreshSpy).not.toHaveBeenCalled()

      await vi.advanceTimersByTimeAsync(250)
      expect(refreshSpy).toHaveBeenCalledTimes(1)
      expect(refreshSpy).toHaveBeenCalledWith('/ws/h')
    } finally {
      unsubscribeHeartbeatLive()
      useHeartbeatSessionsStore.setState({ refresh: originalRefresh } as never)
    }
  })

  it('applyRosterChanged no-ops when the loaded rows prove a different project', async () => {
    vi.useFakeTimers()
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore } = mod
    seedRow(useHeartbeatSessionsStore) // loaded rows carry projectId 'projH'
    const originalRefresh = useHeartbeatSessionsStore.getState().refresh
    const refreshSpy = vi.fn(async () => undefined)
    useHeartbeatSessionsStore.setState({ refresh: refreshSpy } as never)

    try {
      useHeartbeatSessionsStore.getState().applyRosterChanged('projOTHER')
      await vi.advanceTimersByTimeAsync(1000)
      expect(refreshSpy).not.toHaveBeenCalled()
    } finally {
      useHeartbeatSessionsStore.setState({ refresh: originalRefresh } as never)
    }
  })

  it('applyRosterChanged refreshes on an EMPTY loaded list (first-ever add is the point)', async () => {
    vi.useFakeTimers()
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore } = mod
    // Loaded workspace with zero rows — no projectId to disprove a match.
    useHeartbeatSessionsStore.setState({
      active: [],
      archived: [],
      loadedFor: '/ws/h',
    } as never)
    const originalRefresh = useHeartbeatSessionsStore.getState().refresh
    const refreshSpy = vi.fn(async () => undefined)
    useHeartbeatSessionsStore.setState({ refresh: refreshSpy } as never)

    try {
      useHeartbeatSessionsStore.getState().applyRosterChanged('projH')
      await vi.advanceTimersByTimeAsync(250)
      expect(refreshSpy).toHaveBeenCalledTimes(1)
      expect(refreshSpy).toHaveBeenCalledWith('/ws/h')
    } finally {
      useHeartbeatSessionsStore.setState({ refresh: originalRefresh } as never)
    }
  })

  it('applyRosterChanged no-ops when no workspace is loaded', async () => {
    vi.useFakeTimers()
    const mod = await import('./heartbeat-sessions')
    const { useHeartbeatSessionsStore } = mod
    useHeartbeatSessionsStore.setState({ active: [], archived: [], loadedFor: null } as never)
    const originalRefresh = useHeartbeatSessionsStore.getState().refresh
    const refreshSpy = vi.fn(async () => undefined)
    useHeartbeatSessionsStore.setState({ refresh: refreshSpy } as never)

    try {
      useHeartbeatSessionsStore.getState().applyRosterChanged('projH')
      await vi.advanceTimersByTimeAsync(1000)
      expect(refreshSpy).not.toHaveBeenCalled()
    } finally {
      useHeartbeatSessionsStore.setState({ refresh: originalRefresh } as never)
    }
  })
})

// 0.47.1 — this computer's app events (Tauri `listen`). `cli:terminal-spawn`
// made a tab holding the command in each window (and in each listener set an
// App remount leaked), and each such tab ran the command again: one spawn,
// three PTYs. Now no listener makes that tab (the daemon writes the one
// tab), and stop releases every listener the start made, so a restart (App
// remount) has exactly one set.
describe('active-agents — app event listeners (0.47.1)', () => {
  it('no cli:terminal-spawn tab maker; stop releases them all; a restart makes one set', async () => {
    vi.useRealTimers()
    const { listen } = await import('@tauri-apps/api/event')
    const made: Array<{ event: string; unlisten: ReturnType<typeof vi.fn> }> = []
    vi.mocked(listen).mockImplementation((async (event: string) => {
      const unlisten = vi.fn()
      made.push({ event, unlisten })
      return unlisten
    }) as never)
    const { startAgentPolling, stopAgentPolling, useActiveAgentsStore } = await import('./active-agents')
    vi.spyOn(useActiveAgentsStore.getState(), 'pollOnce').mockResolvedValue(undefined)
    const appEvents = () => made.filter((m) => m.event.startsWith('cli:') || m.event.startsWith('session:'))

    startAgentPolling()
    await vi.waitFor(() => expect(appEvents().map((m) => m.event)).toContain('cli:agent-launch'))
    await new Promise((r) => setTimeout(r, 0))
    const first = appEvents()
    expect(first.map((m) => m.event)).not.toContain('cli:terminal-spawn')

    stopAgentPolling()
    await new Promise((r) => setTimeout(r, 0))
    for (const m of first) expect(m.unlisten, m.event).toHaveBeenCalledTimes(1)

    made.length = 0
    startAgentPolling()
    await vi.waitFor(() => expect(appEvents().map((m) => m.event)).toContain('cli:agent-launch'))
    await new Promise((r) => setTimeout(r, 0))
    expect(appEvents().map((m) => m.event).sort()).toEqual(first.map((m) => m.event).sort())
    stopAgentPolling()
    vi.mocked(listen).mockImplementation((async () => () => undefined) as never)
  })
})
