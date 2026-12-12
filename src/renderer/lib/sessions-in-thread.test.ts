// Sessions in the Thread: which tabs leave the strip, and how the strip's
// reorder maps back onto the store's full list.

import { describe, expect, it } from 'vitest'
import {
  NO_HIDDEN,
  chatTabIdOf,
  hiddenSessionsOf,
  hiddenTabIds,
  hiddenTerminalsOf,
  isHiddenSessionTab,
  sessionsBodyOf,
  sessionOfHiddenTab,
  storeReorderIndexes,
  stripTabs,
  withAsTab,
} from './sessions-in-thread'
import type { RosterRow } from '@/stores/session-roster'
import type { Item as PaneItem, Tab } from '@/stores/tabs-types'
import { tabStatusOf } from '@/components/TabBar/LiveTabStatus'
import type { ScopeActivity } from '@/stores/activity'
import type { ActivityRow } from '@/stores/session-events'

function rosterRow(over: Partial<RosterRow>): RosterRow {
  return {
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }
}

function tab(id: string, items: PaneItem[], over: Partial<Tab> = {}): Tab {
  const pgId = (items[0]?.data as { terminalId?: string })?.terminalId ?? `pg-${id}`
  return {
    id,
    title: id,
    mosaicTree: pgId,
    paneGroups: new Map([[pgId, { id: pgId, items, activeItemIndex: 0 }]]),
    ...over,
  }
}

function agentTerm(pg: string, command = 'claude'): PaneItem {
  return { id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command } }
}
function shellTerm(pg: string): PaneItem {
  return { id: `item-${pg}`, type: 'terminal', data: { terminalId: pg, cwd: '/work/website', command: 'zsh' } }
}
function fileItem(id: string): PaneItem {
  return { id, type: 'file-viewer', data: { filePath: '/work/website/README.md' } } as PaneItem
}
const CHAT = tab('chat', [{ id: 'agent-chat', type: 'agent', data: { section: 'chat', agentName: 'p-website' } } as PaneItem], { isSystemAgent: true })
const INBOX = tab('inbox', [{ id: 'agent-inbox', type: 'agent', data: { section: 'inbox' } } as PaneItem], { isSystemAgent: true })

const ROWS = [
  rosterRow({ role: 'main', agentName: 'p-website' }),
  rosterRow({ agentName: 'tab-pg1', paneGroupId: 'pg1', handle: 'reviewer' }),
  rosterRow({ agentName: 'tab-pg2', paneGroupId: 'pg2', role: 'chat' }),
  rosterRow({ agentName: 'tab-pg3', paneGroupId: 'pg3', role: 'worktree', handle: 'fix-nav' }),
  rosterRow({ agentName: 'p-website:hb:nightly', role: 'heartbeat' }),
]
const HIDDEN = hiddenSessionsOf(ROWS)

const SIDECAR = tab('adopted-pg1', [agentTerm('pg1')])
const PLUS = tab('5f0c1a2b-plus', [agentTerm('pg2', 'codex')])
const TREE = tab('adopted-pg3', [agentTerm('pg3')])
const SHELL = tab('shell', [shellTerm('pg9')])
const FILE = tab('file', [fileItem('f1')])
const STRANGER = tab('adopted-pg7', [agentTerm('pg7')])

describe('sessions in the thread: the strip', () => {
  it('guard: flag off → strip unchanged (same array)', () => {
    const tabs = [CHAT, INBOX, SIDECAR, SHELL]
    expect(stripTabs(tabs, NO_HIDDEN)).toBe(tabs)
    expect(hiddenSessionsOf([])).toBe(NO_HIDDEN)
  })

  it('guard: flag on hides agent tabs whose pane group is a sidecar/chat/worktree row, keeps shells and files', () => {
    const tabs = [CHAT, INBOX, SIDECAR, SHELL, TREE, FILE, STRANGER]
    expect(stripTabs(tabs, HIDDEN).map((t) => t.id)).toEqual(['chat', 'inbox', 'shell', 'file', 'adopted-pg7'])
    expect(hiddenTabIds(tabs, HIDDEN)).toEqual(new Set(['adopted-pg1', 'adopted-pg3']))
  })

  it('guard: a + menu agent tab (non-adopted id) hides too', () => {
    expect(isHiddenSessionTab(PLUS, HIDDEN)).toBe(true)
    expect(sessionOfHiddenTab(PLUS, HIDDEN)).toEqual({ agentName: 'tab-pg2', paneGroupId: 'pg2' })
  })

  it('guard: a tab matched by its agent name alone hides (no pane group on the row)', () => {
    const hidden = hiddenSessionsOf([rosterRow({ agentName: 'tab-pg1', paneGroupId: null })])
    expect(isHiddenSessionTab(SIDECAR, hidden)).toBe(true)
  })

  it('guard: heartbeat and Primary rows never hide a tab; system and pinned tabs stay', () => {
    const hb = tab('hb', [{ id: 'i', type: 'terminal', data: { terminalId: 'pghb', cwd: '/w', command: 'claude', attachAgentName: 'p-website:hb:nightly' } }])
    expect(isHiddenSessionTab(hb, HIDDEN)).toBe(false)
    expect(isHiddenSessionTab(CHAT, HIDDEN)).toBe(false)
    expect(isHiddenSessionTab({ ...SIDECAR, isPinnedFile: true }, HIDDEN)).toBe(false)
  })

  it('guard: asTab keeps the tab in the strip', () => {
    const popped = { ...SIDECAR, asTab: true }
    expect(isHiddenSessionTab(popped, HIDDEN)).toBe(false)
    expect(stripTabs([CHAT, popped, TREE], HIDDEN).map((t) => t.id)).toEqual(['chat', 'adopted-pg1'])
  })

  it('withAsTab marks and clears one tab, and changes nothing else', () => {
    const tabs = [CHAT, SIDECAR, SHELL]
    const on = withAsTab(tabs, 'adopted-pg1', true)
    expect(on[1].asTab).toBe(true)
    expect(on[0]).toBe(CHAT)
    expect(on[2]).toBe(SHELL)
    const off = withAsTab(on, 'adopted-pg1', false)
    expect('asTab' in off[1]).toBe(false)
    expect(withAsTab(tabs, 'missing', true)).toBe(tabs)
    expect(withAsTab(tabs, 'adopted-pg1', false)).toBe(tabs)
  })

  it('the Chat tab is found by its agent section', () => {
    expect(chatTabIdOf([INBOX, SIDECAR, CHAT])).toBe('chat')
    expect(chatTabIdOf([INBOX, SIDECAR])).toBeNull()
  })

  it('guard: the hidden tabs give the Chat tab their terminals', () => {
    const terms = hiddenTerminalsOf([CHAT, SIDECAR, SHELL, PLUS], HIDDEN)
    expect(terms.map((t) => t.terminalId)).toEqual(['pg1', 'pg2'])
  })

  it('guard: a reorder in the strip moves the same tab in the store, past hidden tabs', () => {
    // store: chat, inbox, A, [hidden], B, C ; strip: chat, inbox, A, B, C
    const A = SHELL
    const B = FILE
    const C = STRANGER
    const store = [CHAT, INBOX, A, SIDECAR, B, C]
    const strip = stripTabs(store, HIDDEN)
    expect(strip.map((t) => t.id)).toEqual(['chat', 'inbox', 'shell', 'file', 'adopted-pg7'])
    // Move C (strip 4) to before A (strip 2).
    const [from, to] = storeReorderIndexes(store, strip, 4, 2) ?? []
    const moved = [...store]
    const [m] = moved.splice(from as number, 1)
    moved.splice(to as number, 0, m)
    expect(stripTabs(moved, HIDDEN).map((t) => t.id)).toEqual(['chat', 'inbox', 'adopted-pg7', 'shell', 'file'])
    // Move A (strip 2) to the end (insertAt 4 after removal).
    const [f2, t2] = storeReorderIndexes(store, strip, 2, 4) ?? []
    const moved2 = [...store]
    const [m2] = moved2.splice(f2 as number, 1)
    moved2.splice(t2 as number, 0, m2)
    expect(stripTabs(moved2, HIDDEN).map((t) => t.id)).toEqual(['chat', 'inbox', 'file', 'adopted-pg7', 'shell'])
    // Nothing hidden: the same indexes.
    expect(storeReorderIndexes(store, store, 4, 2)).toEqual([4, 2])
  })

  it("guard: Chat status ranks a hidden sidecar's needs-you", () => {
    const waiting: ActivityRow = {
      sessionId: 's-pg1', agentName: 'tab-pg1', projectId: 'p-website', workspacePath: '/work/website', harness: 'claude',
      display: 'waiting', lead: { state: 'waiting', outcome: 'none', since: 1, promptId: null },
      children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 1 },
      turnStartedAt: 1, evidenceAt: 1, evidenceSource: 'hook', reason: '', staleSince: null, confirmed: true, rev: 1,
    }
    const s = { rows: new Map([[waiting.sessionId, waiting]]), unseenDone: new Map(), supported: true, skewMs: 0, instanceId: null, seq: 1, workspaces: new Map() } as ScopeActivity
    const tabs = [CHAT, SIDECAR, SHELL]
    // The Chat tab alone: its own session has no row, so nothing waits.
    expect(tabStatusOf(s, { terminals: [], chat: { projectId: 'p-website' } })?.status).not.toBe('needs-you')
    // With the hidden sidecar's terminals folded in: needs you.
    const folded = tabStatusOf(s, { terminals: hiddenTerminalsOf(tabs, HIDDEN), chat: { projectId: 'p-website' } })
    expect(folded?.status).toBe('needs-you')
    // Flag off: nothing folded.
    expect(hiddenTerminalsOf(tabs, NO_HIDDEN)).toEqual([])
  })

  describe('the Chat tab body', () => {
    const tabs = [CHAT, INBOX, SIDECAR, SHELL, PLUS]
    it('guard: viewing a sidecar shows its tab body under the lit Chat tab', () => {
      expect(sessionsBodyOf({ tabs, activeTabId: 'chat', hidden: HIDDEN, viewing: 'tab-pg1' })).toEqual({
        bodyTabId: 'adopted-pg1',
        swappedTabId: 'adopted-pg1',
      })
      expect(sessionsBodyOf({ tabs, activeTabId: 'chat', hidden: HIDDEN, viewing: 'tab-pg2' }).bodyTabId).toBe('5f0c1a2b-plus')
    })
    it('guard: viewing only changes the Chat tab; another active tab shows itself', () => {
      expect(sessionsBodyOf({ tabs, activeTabId: 'shell', hidden: HIDDEN, viewing: 'tab-pg1' })).toEqual({ bodyTabId: 'shell', swappedTabId: null })
      expect(sessionsBodyOf({ tabs, activeTabId: 'chat', hidden: HIDDEN, viewing: null })).toEqual({ bodyTabId: 'chat', swappedTabId: null })
    })
    it('guard: viewing falls back to Primary when the session ends', () => {
      expect(sessionsBodyOf({ tabs: [CHAT, SHELL], activeTabId: 'chat', hidden: HIDDEN, viewing: 'tab-pg1' })).toEqual({ bodyTabId: 'chat', swappedTabId: null })
      expect(sessionsBodyOf({ tabs, activeTabId: 'chat', hidden: HIDDEN, viewing: 'tab-gone' })).toEqual({ bodyTabId: 'chat', swappedTabId: null })
    })
    it('guard: switch off → the active tab, whatever was being viewed', () => {
      expect(sessionsBodyOf({ tabs, activeTabId: 'chat', hidden: NO_HIDDEN, viewing: 'tab-pg1' })).toEqual({ bodyTabId: 'chat', swappedTabId: null })
    })
    it('a popped-out session is not shown in the Chat tab (it has its own tab)', () => {
      const popped = withAsTab(tabs, 'adopted-pg1', true)
      expect(sessionsBodyOf({ tabs: popped, activeTabId: 'chat', hidden: HIDDEN, viewing: 'tab-pg1' }).swappedTabId).toBeNull()
    })
  })
})
