// Sessions in the Thread: the tab strip's side.
//
// With a workspace's "Sessions in the Thread" switch on, its agent sessions
// (sidecars, agents launched from +, worktree sidecars) leave the main tab
// strip and list in the Chat tab's Sessions pane instead. They are HIDDEN,
// never closed:
//
//   - the tabs stay in the store and in the saved layout. The reconcile and
//     socket paths would re-adopt a missing sidecar tab, and the daemon
//     re-adds a sidecar's layout tab when none holds it, so removing them
//     would fight both;
//   - only the main strip (column 0) leaves them out. A tab the person
//     dragged into a split column stays where they put it;
//   - a tab is hidden when its first agent terminal (an agent PTY, not a
//     shell, file, heartbeat or api cell) belongs to a roster row whose role
//     is `sidecar`, `chat` or `worktree`, matched by pane group or agent name
//     (a + menu tab has its own id, so never key on the tab id);
//   - "Open as a tab" marks one tab `asTab` in the saved layout (every
//     client agrees), and a pinned tab is the person's choice too: both stay
//     in the strip;
//   - turning the switch off just stops the filter: the tabs come back in
//     their saved order.
//
// Activating a hidden tab (a click elsewhere, a key, a notification, a focus
// request) lands on the Chat tab showing that session instead
// (`installHiddenTabRedirect`).

import type { RosterRow } from '@/stores/session-roster'
import type { Tab, TerminalItemData } from '@/stores/tabs-types'
import { agentNameForTerminal } from '@/stores/activity'
import { isAgentPtyTerminalItem } from '@/lib/chat-session-tab'
import type { StatusTerminal } from '@/components/TabBar/TabStatus'

export interface HiddenSessions {
  /** Pane groups of the sessions that leave the strip. */
  paneGroups: ReadonlySet<string>
  /** Their v2 agent names. */
  agentNames: ReadonlySet<string>
}

/** Nothing hidden (the switch is off, or the roster has no sidecars). */
export const NO_HIDDEN: HiddenSessions = Object.freeze({ paneGroups: new Set<string>(), agentNames: new Set<string>() })

const HIDDEN_ROLES: ReadonlySet<string> = new Set(['sidecar', 'chat', 'worktree'])

/** The sessions whose tabs leave the strip: the roster's sidecar, chat and
 *  worktree rows. */
export function hiddenSessionsOf(rows: readonly RosterRow[]): HiddenSessions {
  const paneGroups = new Set<string>()
  const agentNames = new Set<string>()
  for (const r of rows) {
    if (!HIDDEN_ROLES.has(r.role)) continue
    if (r.paneGroupId) paneGroups.add(r.paneGroupId)
    agentNames.add(r.agentName)
  }
  return paneGroups.size === 0 && agentNames.size === 0 ? NO_HIDDEN : { paneGroups, agentNames }
}

/** The session a tab would hide as: its first agent terminal that matches a
 *  hidden row, or null. System, pinned and "Open as a tab" tabs never hide. */
export function sessionOfHiddenTab(
  tab: Tab,
  hidden: HiddenSessions,
): { agentName: string; paneGroupId: string } | null {
  if (hidden === NO_HIDDEN) return null
  if (tab.isSystemAgent || tab.isPinnedFile || tab.isPinnedDesign || tab.isPinnedMobile || tab.asTab) return null
  for (const [pgId, pg] of tab.paneGroups) {
    for (const item of pg.items) {
      if (!isAgentPtyTerminalItem(item)) continue
      const agentName = agentNameForTerminal(item.data as TerminalItemData)
      if (hidden.paneGroups.has(pgId) || hidden.agentNames.has(agentName)) return { agentName, paneGroupId: pgId }
    }
  }
  return null
}

export function isHiddenSessionTab(tab: Tab, hidden: HiddenSessions): boolean {
  return sessionOfHiddenTab(tab, hidden) !== null
}

/** The main strip's tabs with the hidden ones left out (the same array when
 *  none are). */
export function stripTabs<T extends Tab>(tabs: readonly T[], hidden: HiddenSessions): readonly T[] {
  if (hidden === NO_HIDDEN) return tabs
  const out = tabs.filter((t) => !isHiddenSessionTab(t, hidden))
  return out.length === tabs.length ? tabs : out
}

/** Ids of the tabs the main strip leaves out. */
export function hiddenTabIds(tabs: readonly Tab[], hidden: HiddenSessions): Set<string> {
  const out = new Set<string>()
  if (hidden === NO_HIDDEN) return out
  for (const t of tabs) if (isHiddenSessionTab(t, hidden)) out.add(t.id)
  return out
}

/** The hidden tabs' terminals: the Chat tab's status folds them in, so a
 *  sidecar waiting on the person shows from any tab. */
export function hiddenTerminalsOf(tabs: readonly Tab[], hidden: HiddenSessions): StatusTerminal[] {
  const out: StatusTerminal[] = []
  if (hidden === NO_HIDDEN) return out
  for (const t of tabs) {
    if (!isHiddenSessionTab(t, hidden)) continue
    for (const pg of t.paneGroups.values()) {
      for (const item of pg.items) {
        if (item.type !== 'terminal') continue
        const d = item.data as TerminalItemData
        out.push({ terminalId: d.terminalId, sessionId: d.sessionId, attachAgentName: d.attachAgentName })
      }
    }
  }
  return out
}

/** The pinned Chat tab's id (the system agent tab whose section is chat). */
export function chatTabIdOf(tabs: readonly Tab[]): string | null {
  for (const t of tabs) {
    if (!t.isSystemAgent) continue
    for (const pg of t.paneGroups.values()) {
      const first = pg.items[0]
      if (first?.type === 'agent' && (first.data as { section?: string }).section === 'chat') return t.id
    }
  }
  return null
}

/** Mark (or clear) one tab's "Open as a tab". The same array when nothing
 *  changes. */
export function withAsTab<T extends Tab>(tabs: readonly T[], tabId: string, on: boolean): readonly T[] {
  const i = tabs.findIndex((t) => t.id === tabId)
  if (i < 0 || (tabs[i].asTab === true) === on) return tabs
  const { asTab: _was, ...rest } = tabs[i]
  const next = [...tabs]
  next[i] = (on ? { ...rest, asTab: true } : rest) as T
  return next
}

/** A reorder in the strip (indexes into `strip`: remove at `from`, insert at
 *  `to` in the list without it) as the same move in the store's `full` list,
 *  so the moved tab lands before the same visible neighbour. */
export function storeReorderIndexes(
  full: readonly Tab[],
  strip: readonly Tab[],
  from: number,
  to: number,
): [number, number] | null {
  if (strip === full) return [from, to]
  const moving = strip[from]
  if (!moving) return null
  const fullFrom = full.findIndex((t) => t.id === moving.id)
  if (fullFrom < 0) return null
  const stripRest = strip.filter((t) => t.id !== moving.id)
  const fullRest = full.filter((t) => t.id !== moving.id)
  if (to < stripRest.length) {
    const before = fullRest.findIndex((t) => t.id === stripRest[to].id)
    return before < 0 ? null : [fullFrom, before]
  }
  const last = stripRest[stripRest.length - 1]
  const after = last ? fullRest.findIndex((t) => t.id === last.id) : -1
  return [fullFrom, after + 1]
}

interface RedirectStore {
  getState(): { tabs: Tab[]; activeTabId: string | null; setActiveTabInGroup(groupIndex: number, tabId: string): void }
  subscribe(fn: (state: { activeTabId: string | null; tabs: Tab[] }, prev: { activeTabId: string | null; tabs: Tab[] }) => void): () => void
}

/** Every path that makes a hidden tab the main strip's active tab ends on the
 *  Chat tab instead, showing that session (`onView`). It never changes which
 *  session is the workspace's primary. `check()` re-runs the rule (the
 *  switch or the roster changed while a now-hidden tab was active). */
export function installHiddenTabRedirect(
  store: RedirectStore,
  deps: { hidden: () => HiddenSessions; onView: (agentName: string) => void },
): { check: () => void; dispose: () => void } {
  let busy = false
  const check = (): void => {
    if (busy) return
    const s = store.getState()
    const active = s.activeTabId ? s.tabs.find((t) => t.id === s.activeTabId) : undefined
    if (!active) return
    const session = sessionOfHiddenTab(active, deps.hidden())
    if (!session) return
    const chatId = chatTabIdOf(s.tabs)
    if (!chatId) return
    busy = true
    try {
      store.getState().setActiveTabInGroup(0, chatId)
    } finally {
      busy = false
    }
    deps.onView(session.agentName)
  }
  const unsub = store.subscribe((state, prev) => {
    if (state.activeTabId !== prev.activeTabId) check()
  })
  return { check, dispose: unsub }
}

/** The Chat tab's body. With a session chosen ("viewing") and the Chat tab
 *  active, the column shows that session's own retained tab body (already
 *  mounted, with its terminal, Thread and scroll) while the strip keeps
 *  Chat lit: nothing remounts and no second terminal attaches. A choice
 *  with no hidden tab (the session ended, or it was popped out to its own
 *  tab) shows Primary. Any other active tab shows itself. */
export function sessionsBodyOf(opts: {
  tabs: readonly Tab[]
  activeTabId: string | null
  hidden: HiddenSessions
  viewing: string | null
}): { bodyTabId: string | null; swappedTabId: string | null } {
  const { tabs, activeTabId, hidden, viewing } = opts
  const plain = { bodyTabId: activeTabId, swappedTabId: null }
  if (!viewing || hidden === NO_HIDDEN || !activeTabId || activeTabId !== chatTabIdOf(tabs)) return plain
  for (const t of tabs) {
    if (sessionOfHiddenTab(t, hidden)?.agentName === viewing) return { bodyTabId: t.id, swappedTabId: t.id }
  }
  return plain
}
