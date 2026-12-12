import { conversationIdFromTerminal } from '@/lib/chat-session-tab'
import {
  designDataFromSerializedBrowser,
  serializeDesignItem,
  type DesignItemData,
} from '@/components/Design/design-serialize'
import {
  mobileDataFromSerializedBrowser,
  serializeMobileItem,
  type MobileItemData,
} from '@/components/Mobile/mobile-serialize'
import {
  desktopDataFromSerializedBrowser,
  serializeDesktopItem,
  type DesktopItemData,
} from '@/components/Desktop/desktop-serialize'
import { collapseEmptyLeadingColumns } from '@/lib/layout-merge'
import {
  type TerminalItemData,
  type FileViewerItemData,
  type AgentItemData,
  type BrowserItemData,
  type ChangesItemData,
  type Item,
  type PaneGroup,
  LAYOUT_SCHEMA_VERSION,
  type SerializedTerminalItemV2,
  type SerializedTerminalItemV1,
  type SerializedFileViewerItem,
  type SerializedChangesItem,
  type SerializedItem,
  type SerializedPaneGroup,
  type SerializedTab,
  type SerializedLayout,
  type WorkspaceTabSnapshot,
  type Tab,
} from './tabs-types'
import { removePaneFromTree, currentRenderer } from './tabs-builders'

/** Serialize a single Tab to SerializedTab (used by serializeCurrentLayout and serializeAllWorkspaces).
 *  Emits the v2 terminal shape: paneGroupId is the canonical key; daemon
 *  owns cwd/command/args/sessionId/renderer (those come back via
 *  `reconcileWithDaemon` at restore time, not from layout JSON). */
function serializeTab(tab: Tab): SerializedTab {
  const paneGroupsObj: Record<string, SerializedPaneGroup> = {}
  for (const [pgId, pg] of tab.paneGroups) {
    const serializedItems: SerializedItem[] = pg.items.map((item) => {
      if (item.type === 'terminal') {
        const d = item.data as TerminalItemData
        const v2: SerializedTerminalItemV2 = {
          id: item.id,
          type: 'terminal' as const,
          paneGroupId: pgId,
          // Heartbeat metadata stays on v2 — daemon's list endpoint
          // doesn't currently expose these, and they're load-bearing
          // for close-as-minimize semantics in
          // `closeTerminalForRenderer`. Removing them is a follow-up
          // once the daemon API grows.
          heartbeatName: d.heartbeatName,
          projectPath: d.projectPath,
          surfacedAgentName: d.surfacedAgentName,
          attachAgentName: d.attachAgentName,
          // D9 — persist the sandbox REQUEST intent only (so a
          // reattach re-asks). The resolved `sandboxBackend` stays
          // runtime-only and is re-derived from the spawn response.
          sandbox: d.sandbox,
          // Icon continuity across restores — live command wins, else
          // carry the prior hint forward. Never written back into
          // `command` on restore.
          commandHint: d.command ?? d.commandHint,
          ...(d.conversationId?.trim() ? { conversationId: d.conversationId.trim() } : {}),
        }
        return v2
      } else if (item.type === 'agent') {
        const d = item.data as AgentItemData
        return {
          id: item.id,
          type: 'agent' as const,
          agentName: d.agentName,
          projectPath: d.projectPath,
          section: d.section,
          // 0.37.12 — pinned chat tab carries its canonical Claude
          // session id so close → reopen resumes the same conversation
          // without a daemon roundtrip race. See PRD
          // .k2/prds/canonical-lane-restore.md.
          sessionId: d.sessionId,
        }
      } else if (item.type === 'browser') {
        const d = item.data as BrowserItemData
        return {
          id: item.id,
          type: 'browser' as const,
          // `url` tracks browser_current_url polling (BrowserPane stamps
          // it via setBrowserItemState), so restore lands where the user
          // actually navigated — not the URL the pane was opened with.
          url: d.url,
          title: d.title,
          icon: d.icon,
        }
      } else if (item.type === 'design') {
        // D-A4 mixed-version guard: a Browser item plus a `design` marker,
        // so an older client shows a Browser tab at the same URL (Q-F3).
        return serializeDesignItem(item.id, item.data as DesignItemData)
      } else if (item.type === 'mobile') {
        // M-A7: the same guard; an older client shows an empty Browser tab.
        return serializeMobileItem(item.id, item.data as MobileItemData)
      } else if (item.type === 'desktop') {
        // Remote desktop §8: the same guard; an older client shows an
        // empty Browser tab.
        return serializeDesktopItem(item.id, item.data as DesktopItemData)
      } else if (item.type === 'changes') {
        const d = item.data as ChangesItemData
        const out: SerializedChangesItem = {
          id: item.id,
          type: 'changes' as const,
          workspacePath: d.workspacePath,
        }
        if (d.selectedPath) {
          out.selectedPath = d.selectedPath
          if (d.selectedGroup) out.selectedGroup = d.selectedGroup
        }
        if (d.mode) out.mode = d.mode
        if (d.base) out.base = d.base
        if (d.view) out.view = d.view
        if (d.listLayout) out.listLayout = d.listLayout
        return out
      } else {
        const d = item.data as FileViewerItemData
        return {
          id: item.id,
          type: 'file-viewer' as const,
          filePath: d.filePath,
          pinned: item.pinned,
          scrollTop: d.scrollTop,
          cursorPos: d.cursorPos,
        }
      }
    })
    paneGroupsObj[pgId] = {
      id: pg.id,
      items: serializedItems,
      activeItemIndex: Math.min(pg.activeItemIndex, Math.max(0, pg.items.length - 1)),
    }
  }
  return {
    id: tab.id,
    title: tab.title,
    mosaicTree: tab.mosaicTree,
    paneGroups: paneGroupsObj,
    ...(tab.isSystemAgent ? { isSystemAgent: true } : {}),
    ...(tab.isPinnedFile ? { isPinnedFile: true } : {}),
    ...(tab.isPinnedDesign ? { isPinnedDesign: true } : {}),
    ...(tab.isPinnedMobile ? { isPinnedMobile: true } : {}),
    ...(tab.asTab ? { asTab: true } : {}),
    // T15 — emit locked: false when unlocked so overlay can tell omit vs false.
    locked: tab.locked === true,
  }
}

/** v2 restore: paneGroupId is SSOT. Daemon owns command/args/sessionId.
 *  `commandHint` is display-only — never copied into `command`. */
function restoredV2TerminalData(
  t: SerializedTerminalItemV2,
  paneGroupId: string,
  cwd: string,
): TerminalItemData {
  return {
    terminalId: paneGroupId,
    cwd,
    renderer: currentRenderer(),
    heartbeatName: t.heartbeatName,
    projectPath: t.projectPath,
    surfacedAgentName: t.surfacedAgentName,
    attachAgentName: t.attachAgentName,
    fromApi:
      typeof t.attachAgentName === 'string' &&
      t.attachAgentName.startsWith('api-'),
    sandbox: t.sandbox,
    commandHint: t.commandHint,
    ...(t.conversationId?.trim() ? { conversationId: t.conversationId.trim() } : {}),
  }
}

/** T15 — never wipe a known conversationId to null when rebuilding a tab. */
function preserveConversationIds(built: Tab, live: Tab | undefined): Tab {
  if (!live) return built
  let changed = false
  const newPaneGroups = new Map<string, PaneGroup>()
  for (const [pgId, pg] of built.paneGroups) {
    const livePg = live.paneGroups.get(pgId)
    if (!livePg) {
      newPaneGroups.set(pgId, pg)
      continue
    }
    const liveCid = (() => {
      for (const item of livePg.items) {
        if (item.type !== 'terminal') continue
        const id = conversationIdFromTerminal(item.data as TerminalItemData)?.trim()
        if (id) return id
      }
      return undefined
    })()
    if (!liveCid) {
      newPaneGroups.set(pgId, pg)
      continue
    }
    let pgChanged = false
    const newItems = pg.items.map((item) => {
      if (item.type !== 'terminal') return item
      const d = item.data as TerminalItemData
      if (d.conversationId?.trim()) return item
      pgChanged = true
      changed = true
      return { ...item, data: { ...d, conversationId: liveCid } }
    })
    newPaneGroups.set(pgId, pgChanged ? { ...pg, items: newItems } : pg)
  }
  return changed ? { ...built, paneGroups: newPaneGroups } : built
}

/** Serialize a WorkspaceTabSnapshot (background workspace with live tabs).
 *  per-client-view-state.md (Phase 1) — like `serializeCurrentLayout`, the
 *  canonical background-workspace layout carries STRUCTURE only; the snapshot's
 *  `activeTabId` (top-level + per-split-group) is per-client VIEW state and is
 *  intentionally omitted so a background-workspace save can't leak this
 *  client's selection to peers. */
function serializeSnapshot(snapshot: WorkspaceTabSnapshot): SerializedLayout {
  return serializeColumnsLayout(snapshot.tabs, snapshot.extraGroups, snapshot.splitCount)
}

/** The shared layout for a set of columns (D1: columns and their tabs are
 *  shared). Per-window view state is never written (D2): not the focused
 *  column (`activeGroupIndex`), not any column's selected tab. When column 0
 *  is empty but a later column is not, the columns move left — every reader
 *  treats an empty `tabs` as "no layout". */
function serializeColumnsLayout(
  tabs: Tab[],
  extraGroups: Array<{ tabs: Tab[] }>,
  splitCount: number,
): SerializedLayout {
  const raw: Tab[][] = [tabs, ...extraGroups.map((g) => g.tabs)]
  while (raw.length < splitCount) raw.push([])
  const cols = collapseEmptyLeadingColumns(raw)
  const [first, ...rest] = cols
  return {
    version: LAYOUT_SCHEMA_VERSION,
    tabs: (first ?? []).map(serializeTab),
    extraGroups: rest.length > 0 ? rest.map((c) => ({ tabs: c.map(serializeTab) })) : undefined,
    splitCount: cols.length > 1 ? cols.length : undefined,
  }
}

/** Fields of a terminal item that the shared layout carries. Everything else
 *  on a live item (daemon command/args/sessionId, resolved sandbox, spawn
 *  time) is runtime and survives a remote restore of the same item. */
function carryLiveTerminalData(restored: TerminalItemData, live: TerminalItemData): TerminalItemData {
  return {
    ...live,
    heartbeatName: restored.heartbeatName,
    projectPath: restored.projectPath,
    surfacedAgentName: restored.surfacedAgentName,
    attachAgentName: restored.attachAgentName,
    fromApi: restored.fromApi,
    sandbox: restored.sandbox,
    commandHint: restored.commandHint ?? live.commandHint,
    conversationId: restored.conversationId ?? live.conversationId,
  }
}

/** Restore one serialized item. Reuses the saved id (V20) when it is a string
 *  not already used in this restore; mints one otherwise (old layouts,
 *  duplicates). */
function restoreSerializedItem(
  si: SerializedItem,
  paneGroupId: string,
  cwd: string,
  liveItemsById: Map<string, Item>,
  usedItemIds: Set<string>,
): Item {
  const savedId =
    typeof si.id === 'string' && si.id.length > 0 && !usedItemIds.has(si.id) ? si.id : null
  const id = savedId ?? crypto.randomUUID()
  usedItemIds.add(id)
  const live = savedId ? liveItemsById.get(savedId) : undefined
  if (si.type === 'terminal') {
    // After migrateLayoutToV2, terminal items are v2 shape: only
    // paneGroupId + heartbeat metadata. cwd/command/args/sessionId/renderer
    // come from the daemon at reconcile time — or, for a pane this window
    // already shows, from the live item.
    const restored = restoredV2TerminalData(si as SerializedTerminalItemV2, paneGroupId, cwd)
    const liveData =
      live?.type === 'terminal' && (live.data as TerminalItemData).terminalId === paneGroupId
        ? (live.data as TerminalItemData)
        : undefined
    return {
      id,
      type: 'terminal' as const,
      data: liveData ? carryLiveTerminalData(restored, liveData) : restored,
    }
  }
  if (si.type === 'agent') {
    const restoredSection = si.section ?? 'inbox'
    return {
      id,
      type: 'agent' as const,
      data: {
        agentName: si.agentName ?? '',
        projectPath: si.projectPath ?? cwd,
        section: restoredSection,
        // 0.37.12 — restore the pinned chat tab's Claude session id (when
        // present). AgentChatPane reads this as a hint and resumes the same
        // session without a daemon round-trip. 0.37.12 P1C scrub: only the
        // chat tab carries it; a leaked value on inbox tabs is dropped. Split
        // columns restore it the same way as column 0.
        sessionId: restoredSection === 'chat' ? si.sessionId : undefined,
      },
    }
  }
  if (si.type === 'browser') {
    // URL, title, and favicon persist; the native child webview is created
    // at that URL by BrowserPane on first visibility. A missing icon (older
    // layouts) is the globe. An empty url = address bar only. `navSeq` (this
    // window's own navigate requests, V21) is never saved and survives.
    const liveNav =
      live?.type === 'browser' || live?.type === 'design'
        ? (live.data as BrowserItemData | DesignItemData).navSeq
        : undefined
    // A Browser item carrying the `desktop` marker is a Desktop tab (§8).
    const desktop = desktopDataFromSerializedBrowser(si)
    if (desktop) return { id, type: 'desktop' as const, data: desktop }
    // A Browser item carrying the `mobile` marker is a Mobile tab (M-A7).
    const mobile = mobileDataFromSerializedBrowser(si)
    if (mobile) return { id, type: 'mobile' as const, data: mobile }
    // A Browser item carrying the `design` marker is a Design tab (D-A4).
    const design = designDataFromSerializedBrowser(si, liveNav)
    if (design) return { id, type: 'design' as const, data: design }
    return {
      id,
      type: 'browser' as const,
      data: {
        url: si.url ?? '',
        title: si.title,
        icon: si.icon,
        ...(liveNav !== undefined ? { navSeq: liveNav } : {}),
      },
    }
  }
  if (si.type === 'changes') {
    return { id, type: 'changes' as const, data: restoredChangesData(si, cwd) }
  }
  const liveMode =
    live?.type === 'file-viewer' ? (live.data as FileViewerItemData).mode : undefined
  return {
    id,
    type: 'file-viewer' as const,
    data: {
      filePath: si.filePath ?? '',
      scrollTop: si.scrollTop,
      cursorPos: si.cursorPos,
      ...(liveMode !== undefined ? { mode: liveMode } : {}),
    },
    pinned: si.pinned ?? false,
  }
}

const CHANGES_GROUPS: ReadonlySet<string> = new Set(['conflicted', 'staged', 'unstaged', 'untracked', 'base'])

/** Restore a Changes item's view state. Unknown enum values (a newer or
 *  hand-edited layout) fall back to the defaults instead of reaching the
 *  pane. A missing workspace path is the tab strip's cwd. */
function restoredChangesData(si: SerializedChangesItem, cwd: string): ChangesItemData {
  const data: ChangesItemData = {
    workspacePath: typeof si.workspacePath === 'string' && si.workspacePath ? si.workspacePath : cwd,
  }
  if (typeof si.selectedPath === 'string' && si.selectedPath) {
    data.selectedPath = si.selectedPath
    if (typeof si.selectedGroup === 'string' && CHANGES_GROUPS.has(si.selectedGroup)) {
      data.selectedGroup = si.selectedGroup
    }
  }
  if (si.mode === 'inline' || si.mode === 'split') data.mode = si.mode
  if (typeof si.base === 'string' && si.base) data.base = si.base
  if (si.view === 'single' || si.view === 'all') data.view = si.view
  if (si.listLayout === 'list' || si.listLayout === 'tree') data.listLayout = si.listLayout
  return data
}

// ── 0.38.0 layout schema v2 migration ────────────────────────────────────

/** v1 terminal items embedded daemon-owned data (cwd / command / args /
 *  sessionId / renderer). v2 makes the daemon the single source of truth
 *  — terminal items only carry their paneGroupId (the canonical key) plus
 *  the heartbeat metadata the daemon's list endpoint doesn't yet expose.
 *
 *  Mutates `layout` in place. Returns whether anything changed (callers
 *  use this to trigger a re-save so the disk copy converges to v2).
 *  Idempotent — running on a v2 layout is a no-op. */
function migrateLayoutToV2(layout: SerializedLayout): boolean {
  if ((layout.version ?? 1) >= LAYOUT_SCHEMA_VERSION) return false

  const migrateTab = (tab: SerializedTab): void => {
    if (!tab.paneGroups || typeof tab.paneGroups !== 'object') return
    for (const [pgId, pg] of Object.entries(tab.paneGroups)) {
      if (!pg || !Array.isArray(pg.items)) continue
      pg.items = pg.items.map((si) => {
        if (!si || si.type !== 'terminal') return si
        // Drop v1 daemon-owned fields; daemon refills via reconcile.
        const v2: SerializedTerminalItemV2 = {
          id: si.id,
          type: 'terminal',
          paneGroupId: pgId,
          heartbeatName: (si as SerializedTerminalItemV1 | SerializedTerminalItemV2).heartbeatName,
          surfacedAgentName: (si as SerializedTerminalItemV1 | SerializedTerminalItemV2).surfacedAgentName,
          attachAgentName: (si as SerializedTerminalItemV1 | SerializedTerminalItemV2).attachAgentName,
          projectPath: (si as SerializedTerminalItemV1 | SerializedTerminalItemV2).projectPath,
        }
        return v2
      })
    }
  }

  for (const tab of layout.tabs ?? []) migrateTab(tab)
  if (layout.extraGroups) {
    for (const group of layout.extraGroups) {
      for (const tab of group.tabs ?? []) migrateTab(tab)
    }
  }
  layout.version = LAYOUT_SCHEMA_VERSION
  return true
}

// ── 0.38.0 layout heal-on-read ───────────────────────────────────────────

/** Canonical identity of a tab. Two tabs that point to the same set of
 *  paneGroup IDs are pointing at the same daemon-side session(s) and
 *  are therefore duplicates regardless of their renderer-side tab UUIDs.
 *  Pre-0.38.0, the sync:tabs-request broadcast race could leak duplicate
 *  rows into workspace_layouts; this signature is what we collapse on. */
function tabSignature(tab: Tab): string {
  return [...tab.paneGroups.keys()].sort().join(',')
}

/** Collapse tabs that share canonical identity. Returns the cleaned list
 *  plus an idMap so callers can remap any pointer (e.g. activeTabId)
 *  that referenced a removed duplicate to its surviving twin. */
function dedupTabsBySignature(
  tabs: Tab[]
): { tabs: Tab[]; idMap: Map<string, string>; removed: number } {
  const seen = new Map<string, Tab>()
  const idMap = new Map<string, string>()
  const kept: Tab[] = []
  for (const tab of tabs) {
    const sig = tabSignature(tab)
    const existing = seen.get(sig)
    if (existing) {
      idMap.set(tab.id, existing.id)
    } else {
      seen.set(sig, tab)
      kept.push(tab)
    }
  }
  return { tabs: kept, idMap, removed: tabs.length - kept.length }
}

/** True when removing the tab is safe under the daemon-authoritative
 *  invariant. Skip pinned/system tabs and any tab whose paneGroups
 *  hold non-terminal items (agent panes, file viewers, etc.) — those
 *  surfaces have their own lifecycle and are not driven by the
 *  daemon's v2 session map. */
function tabIsDropCandidateForSessionRemoval(tab: Tab, removedPgId: string): boolean {
  if (tab.isSystemAgent) return false
  if (tab.paneGroups.size !== 1) return false
  if (!tab.paneGroups.has(removedPgId)) return false
  const pg = tab.paneGroups.get(removedPgId)
  if (!pg) return false
  // Must be terminal-only — agent panes / file viewers / etc. block.
  for (const item of pg.items) {
    if (item.type !== 'terminal') return false
  }
  return true
}

/** Strip one pane id out of a mosaic split. One-terminal tabs are not
 *  touched here — `dropSurfacedTabsForSessionRemoval` owns those. */
function stripSplitPane(tabs: Tab[], paneId: string): { tabs: Tab[]; changed: boolean } {
  let changed = false
  const next = tabs.map((tab) => {
    if (tab.paneGroups.size <= 1 || !tab.paneGroups.has(paneId)) return tab
    changed = true
    const paneGroups = new Map(tab.paneGroups)
    paneGroups.delete(paneId)
    return {
      ...tab,
      paneGroups,
      mosaicTree: removePaneFromTree(tab.mosaicTree, paneId),
    }
  })
  return { tabs: next, changed }
}

/** Look up whether a paneGroupId is already surfaced by any tab
 *  across both group 0 and extraGroups. Used by the `session_added`
 *  handler to dedupe — local Cmd+T fires `addTab` which already
 *  creates the tab; the daemon's subsequent `session_added` push
 *  would otherwise add a duplicate.
 *
 *  Returns true if any tab in any group already includes the paneGroupId. */
function isPaneGroupSurfaced(
  state: { tabs: Tab[]; extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }> },
  pgId: string,
): boolean {
  for (const tab of state.tabs) {
    if (tab.paneGroups.has(pgId)) return true
  }
  for (const group of state.extraGroups) {
    for (const tab of group.tabs) {
      if (tab.paneGroups.has(pgId)) return true
    }
  }
  return false
}

// ── 0.39.39 (#676/#677) tab-title snapshot + remote-reorder re-fetch ───────

interface DaemonTabTitle {
  projectId: string
  tabId: string
  title: string
  /** Tab-rename stickiness — true when the title is a USER rename the
   *  daemon marked locked. Hydrated onto `Tab.locked` so the auto-sync
   *  skip in `setTabTitle` keeps program titles off the locked tab.
   *  Optional for daemons pre-dating the `tab_titles.locked` column. */
  locked?: boolean
}

/** Stable identity for matching a tab across a layout save/restore round-trip.
 *  `paneGroupId`s are preserved on the main group (`restoreLayout` keeps the
 *  saved ids, in `restoreSerializedTab` in tabs.ts). The tab's own `id` is reused
 *  too when the saved tab has one, and minted only when it doesn't (older layouts).
 *  So a tab's signature is its sorted, joined paneGroupId set — this matches a
 *  serialized tab to the live `Tab` that owns the same panes whether or not the
 *  tab id was kept.
 *
 *  The joiner is written as the ESCAPE sequence backslash-u0000, never a raw NUL byte: a
 *  raw NUL makes grep/rg classify this whole FILE as binary and silently skip
 *  it, which turned the 2026-07-02 PTY-leak forensics into a false "removeTab
 *  no longer calls /cli/sessions/v2/close" finding (the call was here all
 *  along — the audit tools just couldn't see into the file). Same runtime
 *  string, text-searchable source. */
function serializedTabSignature(t: SerializedTab): string {
  const pgIds = t.paneGroups ? Object.keys(t.paneGroups) : []
  return pgIds.slice().sort().join('\u0000')
}

function liveTabSignature(t: Tab): string {
  return Array.from(t.paneGroups.keys()).slice().sort().join('\u0000')
}

// ── Legacy format conversion ─────────────────────────────────────────────

interface LegacySerializedPaneData {
  type: 'terminal' | 'file-viewer'
  cwd?: string
  command?: string
  args?: string[]
  filePath?: string
  pinned?: boolean
}

/**
 * Convert legacy serialized panes (flat Record<string, PaneData>)
 * into the new SerializedPaneGroup format for backward-compat restore.
 * Emits v1 terminal items; the v1→v2 migration pass in `restoreLayout`
 * normalises them after.
 */
function convertLegacyPanes(
  panes: Record<string, LegacySerializedPaneData> | undefined
): Record<string, SerializedPaneGroup> {
  if (!panes) return {}

  const result: Record<string, SerializedPaneGroup> = {}
  for (const [id, pane] of Object.entries(panes)) {
    let item: SerializedItem
    if (pane.type === 'terminal') {
      const t: SerializedTerminalItemV1 = {
        id,
        type: 'terminal',
        cwd: pane.cwd,
        command: pane.command,
        args: pane.args,
      }
      item = t
    } else {
      const f: SerializedFileViewerItem = {
        id,
        type: 'file-viewer',
        filePath: pane.filePath,
        pinned: pane.pinned,
      }
      item = f
    }
    result[id] = {
      id,
      items: [item],
      activeItemIndex: 0,
    }
  }
  return result
}

export {
  serializeTab,
  preserveConversationIds,
  serializeSnapshot,
  serializeColumnsLayout,
  restoreSerializedItem,
  migrateLayoutToV2,
  dedupTabsBySignature,
  tabIsDropCandidateForSessionRemoval,
  stripSplitPane,
  isPaneGroupSurfaced,
  DaemonTabTitle,
  serializedTabSignature,
  liveTabSignature,
  LegacySerializedPaneData,
  convertLegacyPanes,
}
