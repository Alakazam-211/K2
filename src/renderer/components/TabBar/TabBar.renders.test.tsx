// @vitest-environment jsdom
//
// Typing stays smooth while agents work: an activity update (up to 10 a
// second per working session) must not redraw the tab bar. Each tab reads
// its own status (LiveTabStatus.tsx); only a tab whose status changes
// redraws, and the bar itself never does.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))

vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

import { TabBar } from '@/components/TabBar/TabBar'
import { PaneTabBar } from '@/components/PaneLayout/PaneTabBar'
import { useTabsStore, type Item, type PaneGroup, type Tab } from '@/stores/tabs'
import { useProjectsStore } from '@/stores/projects'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { primaryScope } from '@/kessel/server-scope'
import { __resetActivityForTests, __seedActivityForTests, type ActivityRow } from '@/stores/activity'
import { setPerfCountSink } from '@/lib/perf/perf-count'
import type { ActivityDisplay } from '@/stores/session-events'

function row(sessionId: string, agentName: string, display: ActivityDisplay, extra: Partial<ActivityRow> = {}): ActivityRow {
  return {
    sessionId,
    agentName,
    projectId: 'p1',
    workspacePath: '/ws',
    harness: 'claude',
    display,
    lead: { state: display === 'working' ? 'working' : 'idle', outcome: 'none', since: 0, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: null,
    evidenceAt: null,
    evidenceSource: null,
    reason: 'turn_running',
    staleSince: null,
    confirmed: true,
    rev: 1,
    ...extra,
  }
}

function termTab(id: string): Tab {
  const item: Item = {
    id: `${id}-item`,
    type: 'terminal',
    data: { terminalId: `t-${id}`, cwd: '/ws', command: 'claude', sessionId: `s-${id}` },
  } as Item
  const pg: PaneGroup = { id: `${id}-pg`, items: [item], activeItemIndex: 0 }
  return { id, title: `Tab ${id}`, mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
}

function chatTab(): Tab {
  const item: Item = { id: 'chat-item', type: 'agent', data: { agentName: 'manager', projectPath: '/ws', section: 'chat' } } as Item
  const pg: PaneGroup = { id: 'chat-pg', items: [item], activeItemIndex: 0 }
  return { id: 'chat', title: 'Chat', mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]), isSystemAgent: true }
}

let counts: Record<string, number> = {}

beforeEach(() => {
  localStorage.clear()
  __resetActivityForTests()
  useProjectsStore.setState({ projects: [{ id: 'p1', path: '/ws', name: 'ws' }] as never })
  const tabs = [chatTab(), termTab('a'), termTab('b')]
  useTabsStore.setState({ tabs, activeTabId: 'a', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  counts = {}
  setPerfCountSink((name, n) => {
    counts[name] = (counts[name] ?? 0) + n
  })
})

afterEach(() => {
  setPerfCountSink(null)
  cleanup()
  __resetActivityForTests()
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
})

function seed(rows: ActivityRow[]): void {
  act(() => {
    __seedActivityForTests(primaryScope(), { rows, supported: true })
  })
}

describe('activity updates redraw only the tab whose status changed', () => {
  it('20 updates for one working session: the bar renders 0 times; only that tab redraws', () => {
    seed([row('s-a', 'tab-t-a', 'working'), row('s-b', 'tab-t-b', 'idle')])
    renderInPrimaryRoom(<TabBar cwd="/ws" />)
    expect(document.querySelector('[data-tab-id="a"] [data-tab-slot-working]')).not.toBeNull()
    counts = {}
    // The working tooltip names the reason, so each update changes tab a's
    // status (and only tab a's).
    for (let i = 0; i < 20; i++) {
      seed([row('s-a', 'tab-t-a', 'working', { reason: i % 2 ? 'thinking' : 'tool_running', evidenceAt: i }), row('s-b', 'tab-t-b', 'idle')])
    }
    expect(counts['tabbar.render'] ?? 0).toBe(0)
    // Tab a's slot: 20 redraws. Tab b and the pinned Chat: none.
    expect(counts['tabstatus.render'] ?? 0).toBe(20)
    const slot = document.querySelector('[data-tab-id="a"] [data-tab-slot-working] [data-slot="working"]')
    expect(slot?.getAttribute('title') ?? slot?.getAttribute('aria-label')).toContain('Thinking')
  })

  it('updates that change nothing a tab shows redraw no tab and not the bar', () => {
    seed([row('s-a', 'tab-t-a', 'working'), row('s-b', 'tab-t-b', 'idle')])
    renderInPrimaryRoom(<TabBar cwd="/ws" />)
    counts = {}
    for (let i = 0; i < 20; i++) {
      // A new row object each time (fresh evidence), same display and reason.
      seed([row('s-a', 'tab-t-a', 'working', { evidenceAt: 1000 + i, rev: i }), row('s-b', 'tab-t-b', 'idle')])
    }
    expect(counts['tabbar.render'] ?? 0).toBe(0)
    expect(counts['tabstatus.render'] ?? 0).toBe(0)
  })

  it('a status change still draws: the tab goes from working to needs you', () => {
    seed([row('s-a', 'tab-t-a', 'working'), row('s-b', 'tab-t-b', 'idle')])
    renderInPrimaryRoom(<TabBar cwd="/ws" />)
    seed([row('s-a', 'tab-t-a', 'waiting', { reason: 'waiting_permission' }), row('s-b', 'tab-t-b', 'idle')])
    const slot = document.querySelector('[data-tab-id="a"] [data-tab-close-slot]')
    expect(slot?.getAttribute('data-tab-status')).toBe('needs-you')
    expect(slot?.getAttribute('title')).toBe('Agent is active — close anyway')
  })
})

describe('Split view pane tabs: the same rule', () => {
  it('20 updates for one pane tab: the pane strip renders 0 times; only that tab redraws', () => {
    const term = (id: string) => ({ id, type: 'terminal' as const, data: { terminalId: `t-${id}`, cwd: '/ws', command: 'claude', sessionId: `s-${id}` } as never })
    seed([row('s-a', 'tab-t-a', 'working'), row('s-b', 'tab-t-b', 'idle')])
    renderInPrimaryRoom(<PaneTabBar items={[term('a'), term('b')]} activeItemIndex={0} onActivate={() => {}} onClose={() => {}} />)
    counts = {}
    for (let i = 0; i < 20; i++) {
      seed([row('s-a', 'tab-t-a', 'working', { reason: i % 2 ? 'thinking' : 'tool_running' }), row('s-b', 'tab-t-b', 'idle')])
    }
    expect(counts['panetabbar.render'] ?? 0).toBe(0)
    expect(counts['tabstatus.render'] ?? 0).toBe(20)
    seed([row('s-a', 'tab-t-a', 'idle'), row('s-b', 'tab-t-b', 'idle')])
    expect(document.querySelector('[data-pane-tab-id="a"]')?.getAttribute('data-pane-tab-status')).toBe('live')
  })
})
