import { describe, it, expect, beforeEach, vi } from 'vitest'
import {
  useTabsStore,
  LAYOUT_SCHEMA_VERSION,
  type AgentItemData,
  type FileViewerItemData,
  type Item,
  type SerializedLayout,
  type Tab,
  type TerminalItemData,
} from './tabs'
import { __resetNamedChatTitleCachesForTests } from '@/lib/chat-session-tab'

// No Tauri bridge in the test env: every daemon call resolves to null.
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

/**
 * Old saved layouts still load.
 *
 * - v1 (no `version`): terminal items carry daemon-owned fields
 *   (cwd / command / args / sessionId). Restore drops them; the daemon refills
 *   them at reconcile time.
 * - legacy: a tab with flat `panes` and no `paneGroups`. Restore converts each
 *   pane into its own pane group.
 *
 * Either way the layout written back out is the v2 shape.
 */

const V1_TERMINAL_FIELDS = ['cwd', 'command', 'args', 'sessionId'] as const

function reset(): void {
  __resetNamedChatTitleCachesForTests()
  useTabsStore.setState({
    tabs: [],
    activeTabId: null,
    splitCount: 1,
    extraGroups: [],
    activeGroupIndex: 0,
  })
}

function v1Layout(): SerializedLayout {
  const layout = {
    tabs: [
      {
        id: 't1',
        title: 'Terminal 1',
        mosaicTree: { direction: 'row', first: 'pg1', second: 'pg2' },
        paneGroups: {
          pg1: {
            id: 'pg1',
            activeItemIndex: 1,
            items: [
              {
                id: 'i1',
                type: 'terminal',
                cwd: '/ws/a',
                command: 'claude',
                args: ['--resume', 'x'],
                sessionId: 's1',
                renderer: 'kessel',
                heartbeatName: 'hb',
                projectPath: '/ws',
              },
              { id: 'i2', type: 'file-viewer', filePath: '/ws/README.md', pinned: true },
            ],
          },
          pg2: {
            id: 'pg2',
            activeItemIndex: 0,
            items: [{ id: 'i3', type: 'agent', agentName: 'acme', projectPath: '/ws', section: 'chat' }],
          },
        },
      },
      {
        id: 't2',
        title: 'Changes',
        mosaicTree: 'pg3',
        paneGroups: {
          pg3: {
            id: 'pg3',
            activeItemIndex: 0,
            items: [
              { id: 'i4', type: 'changes', workspacePath: '/ws', path: 'src/a.ts', group: 'staged', mode: 'split' },
            ],
          },
        },
      },
    ],
    activeTabId: 't1',
    extraGroups: [
      {
        tabs: [
          {
            id: 't3',
            title: 'T3',
            mosaicTree: 'pg4',
            paneGroups: {
              pg4: {
                id: 'pg4',
                activeItemIndex: 0,
                items: [{ id: 'i5', type: 'terminal', cwd: '/ws/b', command: 'bash' }],
              },
            },
          },
        ],
        activeTabId: 't3',
      },
    ],
    splitCount: 2,
    activeGroupIndex: 0,
  }
  return layout as unknown as SerializedLayout
}

function legacyLayout(): SerializedLayout {
  const layout = {
    tabs: [
      {
        id: 'L1',
        title: 'Old',
        mosaicTree: { direction: 'column', first: 'p1', second: 'p2' },
        panes: {
          p1: { type: 'terminal', cwd: '/ws', command: 'zsh', args: ['-l'] },
          p2: { type: 'file-viewer', filePath: '/ws/notes.md', pinned: false },
        },
      },
    ],
    activeTabId: 'L1',
  }
  return layout as unknown as SerializedLayout
}

function tabById(tabs: Tab[], id: string): Tab {
  const tab = tabs.find((t) => t.id === id)
  if (!tab) throw new Error(`no tab ${id}; have ${tabs.map((t) => t.id).join(', ')}`)
  return tab
}

function itemsOf(tab: Tab, pgId: string): Item[] {
  const pg = tab.paneGroups.get(pgId)
  if (!pg) throw new Error(`tab ${tab.id} has no pane group ${pgId}`)
  return pg.items
}

/** Every terminal item in a serialized layout, all columns. */
function serializedTerminalItems(layout: SerializedLayout): Record<string, unknown>[] {
  const tabs = [...layout.tabs, ...(layout.extraGroups ?? []).flatMap((g) => g.tabs)]
  return tabs.flatMap((t) =>
    Object.values(t.paneGroups).flatMap((pg) =>
      (pg.items as unknown as Record<string, unknown>[]).filter((it) => it.type === 'terminal'),
    ),
  )
}

describe('restoring a v1 layout', () => {
  beforeEach(reset)

  it('drops the daemon-owned terminal fields from the saved layout and keeps v2 ones', () => {
    const layout = v1Layout()
    useTabsStore.getState().restoreLayout(layout, '/ws')

    // The loader keeps this object as its cached copy, so it must be v2 now.
    expect(layout.version).toBe(LAYOUT_SCHEMA_VERSION)
    const pg1Items = layout.tabs[0].paneGroups.pg1.items as unknown as Record<string, unknown>[]
    expect(pg1Items[0]).toEqual({
      id: 'i1',
      type: 'terminal',
      paneGroupId: 'pg1',
      heartbeatName: 'hb',
      projectPath: '/ws',
    })
    const pg4Items = layout.extraGroups![0].tabs[0].paneGroups.pg4.items as unknown as Record<string, unknown>[]
    expect(pg4Items[0]).toEqual({
      id: 'i5',
      type: 'terminal',
      paneGroupId: 'pg4',
    })
    for (const item of serializedTerminalItems(layout)) {
      for (const field of V1_TERMINAL_FIELDS) expect(item).not.toHaveProperty(field)
    }
  })

  it('restores terminal, file-viewer, agent and changes items with their data', () => {
    useTabsStore.getState().restoreLayout(v1Layout(), '/ws')
    const s = useTabsStore.getState()

    expect(s.tabs.map((t) => t.id)).toEqual(['t1', 't2'])
    expect(s.splitCount).toBe(2)
    expect(s.extraGroups).toHaveLength(1)
    expect(s.extraGroups[0].tabs.map((t) => t.id)).toEqual(['t3'])

    const t1 = tabById(s.tabs, 't1')
    expect(t1.mosaicTree).toEqual({ direction: 'row', first: 'pg1', second: 'pg2' })
    const [terminal, viewer] = itemsOf(t1, 'pg1')
    expect(t1.paneGroups.get('pg1')!.activeItemIndex).toBe(1)

    expect(terminal.id).toBe('i1')
    expect(terminal.type).toBe('terminal')
    const td = terminal.data as TerminalItemData
    // cwd comes from the workspace, not the saved '/ws/a'.
    expect(td.terminalId).toBe('pg1')
    expect(td.cwd).toBe('/ws')
    expect(td.heartbeatName).toBe('hb')
    expect(td.projectPath).toBe('/ws')
    expect(td).not.toHaveProperty('command')
    expect(td).not.toHaveProperty('args')
    expect(td).not.toHaveProperty('sessionId')

    expect(viewer.id).toBe('i2')
    expect(viewer.type).toBe('file-viewer')
    expect((viewer.data as FileViewerItemData).filePath).toBe('/ws/README.md')
    expect(viewer.pinned).toBe(true)

    const [agent] = itemsOf(t1, 'pg2')
    expect(agent.id).toBe('i3')
    expect(agent.type).toBe('agent')
    const ad = agent.data as AgentItemData
    expect(ad.agentName).toBe('acme')
    expect(ad.projectPath).toBe('/ws')
    expect(ad.section).toBe('chat')

    const [changes] = itemsOf(tabById(s.tabs, 't2'), 'pg3')
    expect(changes.id).toBe('i4')
    expect(changes.type).toBe('changes')
    // Deliberate: a v1 changes item keeps only workspacePath and mode; its saved path and group are dropped in the one-time migration.
    expect(changes.data).toEqual({ workspacePath: '/ws', mode: 'split' })

    const [extraTerminal] = itemsOf(s.extraGroups[0].tabs[0], 'pg4')
    expect(extraTerminal.id).toBe('i5')
    expect(extraTerminal.type).toBe('terminal')
    expect((extraTerminal.data as TerminalItemData).terminalId).toBe('pg4')
    expect((extraTerminal.data as TerminalItemData).cwd).toBe('/ws')
  })

  it('writes the layout back out as v2 only', () => {
    useTabsStore.getState().restoreLayout(v1Layout(), '/ws')
    const saved = useTabsStore.getState().serializeCurrentLayout()

    expect(saved.version).toBe(LAYOUT_SCHEMA_VERSION)
    expect(saved.version).toBe(2)
    const terminals = serializedTerminalItems(saved)
    expect(terminals).toEqual([
      { id: 'i1', type: 'terminal', paneGroupId: 'pg1', heartbeatName: 'hb', projectPath: '/ws' },
      { id: 'i5', type: 'terminal', paneGroupId: 'pg4' },
    ])
    expect(saved.tabs[0].paneGroups.pg1.items[1]).toEqual({
      id: 'i2',
      type: 'file-viewer',
      filePath: '/ws/README.md',
      pinned: true,
    })
    expect(saved.tabs[0].paneGroups.pg2.items[0]).toEqual({
      id: 'i3',
      type: 'agent',
      agentName: 'acme',
      projectPath: '/ws',
      section: 'chat',
    })
    expect(saved.tabs[1].paneGroups.pg3.items[0]).toEqual({
      id: 'i4',
      type: 'changes',
      workspacePath: '/ws',
      mode: 'split',
    })
  })
})

describe('restoring a legacy tab with flat panes', () => {
  beforeEach(reset)

  it('turns each pane into a pane group and restores the file pane', () => {
    useTabsStore.getState().restoreLayout(legacyLayout(), '/home/acme/ws')
    const s = useTabsStore.getState()

    expect(s.tabs.map((t) => t.id)).toEqual(['L1'])
    const tab = tabById(s.tabs, 'L1')
    expect(tab.title).toBe('Old')
    expect(tab.mosaicTree).toEqual({ direction: 'column', first: 'p1', second: 'p2' })
    expect(Array.from(tab.paneGroups.keys())).toEqual(['p1', 'p2'])

    const p1 = itemsOf(tab, 'p1')
    expect(p1).toHaveLength(1)
    expect(p1[0].id).toBe('p1')
    expect(p1[0].type).toBe('terminal')
    const td = p1[0].data as TerminalItemData
    expect(td.terminalId).toBe('p1')
    // cwd comes from the workspace, not the saved pane.
    expect(td.cwd).toBe('/home/acme/ws')
    expect(td).not.toHaveProperty('command')
    expect(td).not.toHaveProperty('args')

    const p2 = itemsOf(tab, 'p2')
    expect(p2).toHaveLength(1)
    expect(p2[0].id).toBe('p2')
    expect(p2[0].type).toBe('file-viewer')
    expect((p2[0].data as FileViewerItemData).filePath).toBe('/ws/notes.md')
    expect(p2[0].pinned).toBe(false)
  })

  it('writes the layout back out as v2 pane groups only', () => {
    useTabsStore.getState().restoreLayout(legacyLayout(), '/home/acme/ws')
    const saved = useTabsStore.getState().serializeCurrentLayout()

    expect(saved.version).toBe(LAYOUT_SCHEMA_VERSION)
    expect(saved.tabs).toHaveLength(1)
    expect(saved.tabs[0]).not.toHaveProperty('panes')
    expect(saved.tabs[0].paneGroups).toEqual({
      p1: {
        id: 'p1',
        items: [{ id: 'p1', type: 'terminal', paneGroupId: 'p1' }],
        activeItemIndex: 0,
      },
      p2: {
        id: 'p2',
        items: [{ id: 'p2', type: 'file-viewer', filePath: '/ws/notes.md', pinned: false }],
        activeItemIndex: 0,
      },
    })
  })
})
