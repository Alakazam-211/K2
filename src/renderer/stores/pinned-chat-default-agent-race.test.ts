// A new agent's pinned Chat survives the empty-workspace default-agent
// spawn (0.46.19 field report: a server agent made at onboarding, on a
// remote server, showed only a side chat `<ws>/1`; its pinned Chat, where
// its cards land and the steps only it may run start, was gone).
//
// A brand-new workspace has no saved layout, so `restoreWorkspace` fires
// `launchDefaultAgent` and resolves; the projects store then runs
// `ensurePinnedAgentTabForMode` (Chat + Inbox). Both are async. The spawn
// used to win when the ensure was slow (a remote server's agents list):
// it started a harness tab, a side chat. And when the pinned tabs came in
// while the spawn waited on `chat/detect-active`, it replaced the strip
// with that one tab. Now the spawn waits for its workspace's ensure and
// never replaces tabs that came in meanwhile.
//
// The REAL tabs store; the daemon and Tauri boundaries are mocked, with
// the agents list and `chat/detect-active` held open by hand.

import { describe, it, expect, beforeEach, vi } from 'vitest'

const h = vi.hoisted(() => {
  type Gate = { promise: Promise<void>; open: () => void }
  const gate = (): Gate => {
    let open = (): void => undefined
    const promise = new Promise<void>((r) => { open = r })
    return { promise, open }
  }
  const state = { agents: gate(), detect: gate(), detectAsked: 0, listed: [] as unknown[] }
  const daemonCliGet = vi.fn(async (route: string) => {
    if (route === 'workspace-layouts/load') return null
    if (route === 'agents/list') {
      await state.agents.promise
      return []
    }
    if (route === 'sessions/list-for-workspace') return state.listed
    if (route === 'chat/detect-active') {
      state.detectAsked++
      await state.detect.promise
      return { sessionId: null }
    }
    return []
  })
  return { state, gate, daemonCliGet }
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'daemon_ws_url') return { state: 'unavailable', reason: 'test env', port: null, token: null }
    if (cmd === 'k2_agents_list') {
      await h.state.agents.promise
      return []
    }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: Parameters<typeof h.daemonCliGet>) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly(vi.fn(async () => ({}))),
  }
})
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({ settings: {} })),
  settingsUpdate: vi.fn(async () => ({ settings: {} })),
  settingsReset: vi.fn(async () => ({ settings: {} })),
}))
vi.mock('@/lib/workspace-agent', () => ({
  agentDisplayName: vi.fn(async () => 'assistant'),
  setChatSession: vi.fn(async () => undefined),
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
  daemonHttpBase: vi.fn(() => 'http://127.0.0.1:9999'),
  daemonWsBase: vi.fn(() => 'ws://127.0.0.1:9999'),
}))
vi.mock('./session-events', () => ({
  subscribeToWorkspaceSessionEvents: vi.fn(() => () => undefined),
  subscribeToWorkspaceTabEvents: vi.fn(() => () => undefined),
}))

import { ensurePinnedAgentTabForMode, registerPresetsStore, useTabsStore, type AgentItemData, type Tab } from './tabs'

const KEY = 'projAssistant:wsAssistant'
const CWD = '/tmp/k2-agents/assistant'

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms))

function section(tab: Tab): string | undefined {
  const item = Array.from(tab.paneGroups.values())[0]?.items[0]
  return item?.type === 'agent' ? (item.data as AgentItemData).section : undefined
}

/** Tabs that hold a terminal: the default spawn's harness tab, a side chat. */
function terminalTabs(): Tab[] {
  return useTabsStore.getState().tabs.filter((t) => Array.from(t.paneGroups.values()).some((g) => g.items.some((i) => i.type === 'terminal')))
}

function chatTab(): Tab | undefined {
  return useTabsStore.getState().tabs.find((t) => t.isSystemAgent && section(t) === 'chat')
}

describe('a new agent opens with its pinned Chat, not only a side chat', () => {
  beforeEach(() => {
    useTabsStore.setState({
      tabs: [],
      activeTabId: null,
      splitCount: 1,
      extraGroups: [],
      activeGroupIndex: 0,
      activeWorkspaceKey: null,
      workspaceLayouts: {},
      backgroundWorkspaces: {},
    })
    h.state.agents = h.gate()
    h.state.detect = h.gate()
    h.state.detectAsked = 0
    h.state.listed = []
    // The server's default agent is a resumable CLI, so the spawn would
    // ask `chat/detect-active` before it starts.
    registerPresetsStore(() => ({ presets: [{ id: 'claude', label: 'Claude', command: 'claude', enabled: 1 }] }))
  })

  it('a slow pinned-tab ensure still wins: no side chat is started, and Chat is the active tab', async () => {
    // The projects store's order: restore (no layout: the default spawn is
    // fired), then the pinned-tab ensure.
    await useTabsStore.getState().restoreWorkspace(KEY, CWD)
    const ensured = ensurePinnedAgentTabForMode('custom', CWD)

    // The agents list (a remote server's round trip) takes longer than the
    // spawn's 100 ms delay.
    await sleep(250)
    expect(terminalTabs()).toHaveLength(0)
    h.state.agents.open()
    await ensured
    h.state.detect.open()
    await sleep(50)

    const tabs = useTabsStore.getState().tabs
    expect(tabs.filter((t) => t.isSystemAgent).map(section)).toEqual(['chat', 'inbox'])
    expect(terminalTabs()).toHaveLength(0)
    expect(h.state.detectAsked).toBe(0)
    expect(useTabsStore.getState().activeTabId).toBe(chatTab()!.id)
  })

  it('an agent a `k2 msg` woke before it was ever opened: its live chat is not made a tab, and no side chat starts', async () => {
    // Hired without --launch, then woken by a live `k2 msg`: the daemon
    // started the agent's own chat in the workspace's canonical slot (keyed
    // on the project id) and recorded it as the pinned chat. The workspace
    // has no saved layout, so the open takes the default-spawn path.
    h.state.listed = [{
      sessionId: 'woken-canonical-pty',
      agentName: 'projAssistant',
      command: 'claude',
      args: ['--dangerously-skip-permissions', '--session-id', '11111111-2222-3333-4444-555555555555'],
      cwd: CWD,
      isV2: true,
    }]
    await useTabsStore.getState().restoreWorkspace(KEY, CWD)
    const ensured = ensurePinnedAgentTabForMode('custom', CWD)
    await sleep(250)
    expect(terminalTabs()).toHaveLength(0)
    h.state.agents.open()
    await ensured
    h.state.detect.open()
    await sleep(50)

    const tabs = useTabsStore.getState().tabs
    expect(tabs.filter((t) => t.isSystemAgent).map(section)).toEqual(['chat', 'inbox'])
    expect(terminalTabs()).toHaveLength(0)
    expect(h.state.detectAsked).toBe(0)
    expect(useTabsStore.getState().activeTabId).toBe(chatTab()!.id)
  })

  it('pinned tabs that come in while the spawn waits on chat/detect-active are never replaced', async () => {
    // No ensure in flight for this workspace: the spawn goes ahead and asks
    // chat/detect-active, which is held open.
    h.state.agents.open()
    await useTabsStore.getState().restoreWorkspace(KEY, CWD)
    await sleep(250)
    expect(h.state.detectAsked).toBe(1)

    // The pinned Chat + Inbox land during that wait.
    useTabsStore.getState().ensureSystemAgentTabs('assistant', CWD, 'Agent')
    const chat = chatTab()
    expect(chat).toBeDefined()
    h.state.detect.open()
    await sleep(50)

    const tabs = useTabsStore.getState().tabs
    expect(tabs.filter((t) => t.isSystemAgent).map(section)).toEqual(['chat', 'inbox'])
    expect(terminalTabs()).toHaveLength(0)
    expect(useTabsStore.getState().activeTabId).toBe(chat!.id)
  })
})
