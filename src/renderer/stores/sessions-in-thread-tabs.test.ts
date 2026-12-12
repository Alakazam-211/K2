// Sessions in the Thread in the tabs store: hidden tabs stay in state and in
// the saved layout, the "Open as a tab" mark round-trips through the layout,
// and activating a hidden tab lands on the Chat tab showing that session.

import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'daemon_ws_url') return { state: 'unavailable', reason: 'test env', port: null, token: null }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { useTabsStore, type SerializedLayout, type Tab } from './tabs'
import type { Item } from './tabs-types'
import { hiddenSessionsOf, installHiddenTabRedirect, NO_HIDDEN, stripTabs, withAsTab, type HiddenSessions } from '@/lib/sessions-in-thread'
import type { RosterRow } from '@/stores/session-roster'

function rosterRow(over: Partial<RosterRow>): RosterRow {
  return {
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }
}

function tab(id: string, pg: string, item: Item, over: Partial<Tab> = {}): Tab {
  return { id, title: id, mosaicTree: pg, paneGroups: new Map([[pg, { id: pg, items: [item], activeItemIndex: 0 }]]), ...over }
}

const CHAT = tab('chat', 'pg-chat', { id: 'agent-chat', type: 'agent', data: { section: 'chat', agentName: 'p-website', projectPath: '/work/website' } }, { isSystemAgent: true })
const SIDECAR = tab('adopted-pg1', 'pg1', { id: 'term-pg1', type: 'terminal', data: { terminalId: 'pg1', cwd: '/work/website', command: 'claude' } })
const SHELL = tab('shell', 'pg9', { id: 'term-pg9', type: 'terminal', data: { terminalId: 'pg9', cwd: '/work/website', command: 'zsh' } })
const HIDDEN = hiddenSessionsOf([rosterRow({ agentName: 'tab-pg1', paneGroupId: 'pg1', handle: 'reviewer' })])

function reset(tabs: Tab[], active: string | null = tabs[0]?.id ?? null): void {
  useTabsStore.setState({
    tabs,
    activeTabId: active,
    splitCount: 1,
    extraGroups: [],
    activeGroupIndex: 0,
    activeWorkspaceKey: null,
    navHistory: [],
    navIndex: -1,
  })
}

describe('sessions in the thread: the tabs store', () => {
  beforeEach(() => reset([CHAT, SIDECAR, SHELL]))

  it('guard: hidden tabs stay in state and in the saved layout', () => {
    const state = useTabsStore.getState()
    expect(stripTabs(state.tabs, HIDDEN).map((t) => t.id)).toEqual(['chat', 'shell'])
    expect(useTabsStore.getState().tabs.map((t) => t.id)).toEqual(['chat', 'adopted-pg1', 'shell'])
    const layout = useTabsStore.getState().serializeCurrentLayout()
    expect(layout.tabs.map((t) => t.id)).toEqual(['chat', 'adopted-pg1', 'shell'])
  })

  it('guard: asTab survives serialize/restore and keeps the tab in the strip', () => {
    useTabsStore.setState({ tabs: withAsTab(useTabsStore.getState().tabs, 'adopted-pg1', true) as Tab[] })
    const layout = JSON.parse(JSON.stringify(useTabsStore.getState().serializeCurrentLayout())) as SerializedLayout
    expect(layout.tabs.find((t) => t.id === 'adopted-pg1')?.asTab).toBe(true)
    expect(layout.tabs.find((t) => t.id === 'shell')?.asTab).toBeUndefined()
    reset([])
    useTabsStore.getState().restoreLayout(layout, '/work/website')
    const restored = useTabsStore.getState().tabs.find((t) => t.id === 'adopted-pg1')
    expect(restored?.asTab).toBe(true)
    expect(stripTabs(useTabsStore.getState().tabs, HIDDEN).some((t) => t.id === 'adopted-pg1')).toBe(true)
  })

  it('guard: activating a hidden tab activates Chat and sets viewing', () => {
    const viewed: string[] = []
    let hidden: HiddenSessions = HIDDEN
    const r = installHiddenTabRedirect(useTabsStore, { hidden: () => hidden, onView: (a) => viewed.push(a) })
    useTabsStore.getState().setActiveTab('adopted-pg1')
    expect(useTabsStore.getState().activeTabId).toBe('chat')
    expect(viewed).toEqual(['tab-pg1'])

    useTabsStore.getState().setActiveTab('shell')
    useTabsStore.getState().setActiveTabInGroup(0, 'adopted-pg1')
    expect(useTabsStore.getState().activeTabId).toBe('chat')
    expect(viewed).toEqual(['tab-pg1', 'tab-pg1'])

    // A shell is not redirected.
    useTabsStore.getState().setActiveTab('shell')
    expect(useTabsStore.getState().activeTabId).toBe('shell')

    // Flag off: nothing is hidden, nothing redirects.
    hidden = NO_HIDDEN
    useTabsStore.getState().setActiveTab('adopted-pg1')
    expect(useTabsStore.getState().activeTabId).toBe('adopted-pg1')

    // Flag back on while the sidecar is the active tab: the same redirect.
    hidden = HIDDEN
    r.check()
    expect(useTabsStore.getState().activeTabId).toBe('chat')
    expect(viewed).toEqual(['tab-pg1', 'tab-pg1', 'tab-pg1'])

    r.dispose()
    useTabsStore.getState().setActiveTab('adopted-pg1')
    expect(useTabsStore.getState().activeTabId).toBe('adopted-pg1')
  })

  it('guard: a popped-out tab activates as itself', () => {
    reset(withAsTab([CHAT, SIDECAR, SHELL], 'adopted-pg1', true) as Tab[])
    const viewed: string[] = []
    const r = installHiddenTabRedirect(useTabsStore, { hidden: () => HIDDEN, onView: (a) => viewed.push(a) })
    useTabsStore.getState().setActiveTab('adopted-pg1')
    expect(useTabsStore.getState().activeTabId).toBe('adopted-pg1')
    expect(viewed).toEqual([])
    r.dispose()
  })
})
