import type { MosaicNode } from 'react-mosaic-component'
import { useTerminalSettingsStore, type TerminalRenderer } from '@/stores/terminal-settings'
import { paintableBrowserIcon } from '@/lib/browser-tab-icon'
import { isPinnedDesignTab, isPinnedMobileTab, orderPinnedTabs } from '@/lib/pinned-tabs'
import type { MobileItemData } from '@/components/Mobile/mobile-serialize'
import {
  desktopTabTitle,
  sameDesktop,
  type DesktopItemData,
} from '@/components/Desktop/desktop-serialize'
import type {
  TerminalItemData,
  FileViewerItemData,
  AgentItemData,
  BrowserItemData,
  ChangesItemData,
  Item,
  PaneGroup,
  PaneData,
  SerializedFileViewerItem,
  SerializedLayout,
  WorkspaceTabSnapshot,
  Tab,
} from './tabs-types'
import type { TabsState } from './tabs-state'

/** Reconcile a restored system agent tab to the current workspace.
 *  Returns the same tab reference when nothing changed (cheap, no
 *  needless re-render); otherwise a shallow-copied tab whose agent
 *  item(s) carry the authoritative agentName/projectPath. Drops the
 *  chat sessionId when projectPath changes — that session was the old
 *  workspace's. See the call site in `ensureSystemAgentTabs`. */
function reconcileSystemAgentTab(tab: Tab, agentName: string, projectPath: string): Tab {
  let mutated = false
  const newPaneGroups = new Map<string, PaneGroup>()
  for (const [pgId, pg] of tab.paneGroups) {
    let pgChanged = false
    const newItems = pg.items.map((item) => {
      if (item.type !== 'agent') return item
      const d = item.data as AgentItemData
      if (d.agentName === agentName && d.projectPath === projectPath) return item
      pgChanged = true
      const pathChanged = d.projectPath !== projectPath
      return {
        ...item,
        data: {
          ...d,
          agentName,
          projectPath,
          sessionId: pathChanged ? undefined : d.sessionId,
        },
      }
    })
    if (pgChanged) mutated = true
    newPaneGroups.set(pgId, pgChanged ? { ...pg, items: newItems } : pg)
  }
  return mutated ? { ...tab, paneGroups: newPaneGroups } : tab
}

function removePaneFromTree(
  tree: MosaicNode<string> | null,
  paneId: string
): MosaicNode<string> | null {
  if (tree === null) return null
  if (typeof tree === 'string') {
    return tree === paneId ? null : tree
  }

  const newFirst = removePaneFromTree(tree.first, paneId)
  const newSecond = removePaneFromTree(tree.second, paneId)

  if (newFirst === null && newSecond === null) return null
  if (newFirst === null) return newSecond
  if (newSecond === null) return newFirst

  return { ...tree, first: newFirst, second: newSecond }
}

function getFirstLeaf(tree: MosaicNode<string> | null): string | null {
  if (tree === null) return null
  if (typeof tree === 'string') return tree
  return getFirstLeaf(tree.first)
}

/** The pinned agent tab of a column: its Chat tab, else its first pinned
 *  system tab (Inbox / Work Board), else null. */
export function pinnedTabOf(tabs: Tab[]): Tab | null {
  const system = tabs.filter((t) => t.isSystemAgent)
  const chat = system.find((t) => {
    const item = Array.from(t.paneGroups.values())[0]?.items[0]
    return item?.type === 'agent' && (item.data as AgentItemData).section === 'chat'
  })
  return chat ?? system[0] ?? null
}

/** Count leaf nodes (panes) in a mosaic tree */
function countLeaves(tree: MosaicNode<string> | null): number {
  if (tree === null) return 0
  if (typeof tree === 'string') return 1
  return countLeaves(tree.first) + countLeaves(tree.second)
}

/** Workspace path as the Changes tab keys it (no trailing `/`). */
export function normalizeChangesPath(p: string): string {
  return p.length > 1 ? p.replace(/\/+$/, '') : p
}

/** The Changes tab for `workspacePath` in this strip set: its column (0 =
 *  primary) and tab id, or null. One per workspace (C2). */
export function findChangesTab(
  state: { tabs: Tab[]; extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }> },
  workspacePath: string,
): { groupIndex: number; tabId: string } | null {
  const want = normalizeChangesPath(workspacePath)
  const columns = [state.tabs, ...state.extraGroups.map((g) => g.tabs)]
  for (let gi = 0; gi < columns.length; gi++) {
    for (const tab of columns[gi]) {
      for (const pg of tab.paneGroups.values()) {
        for (const item of pg.items) {
          if (item.type !== 'changes') continue
          if (normalizeChangesPath((item.data as ChangesItemData).workspacePath) === want) {
            return { groupIndex: gi, tabId: tab.id }
          }
        }
      }
    }
  }
  return null
}

function findTabAcrossGroups(state: { tabs: Tab[], extraGroups: Array<{ tabs: Tab[], activeTabId: string | null }> }, tabId: string): Tab | undefined {
  const found = state.tabs.find((t) => t.id === tabId)
  if (found) return found
  for (const group of state.extraGroups) {
    const f = group.tabs.find((t) => t.id === tabId)
    if (f) return f
  }
  return undefined
}

/** Apply a mapping function to a tab wherever it lives (group 0 or extraGroups) */
function mapTabAcrossGroups(
  state: { tabs: Tab[], extraGroups: Array<{ tabs: Tab[], activeTabId: string | null }> },
  tabId: string,
  fn: (tab: Tab) => Tab
): { tabs: Tab[], extraGroups: Array<{ tabs: Tab[], activeTabId: string | null }> } {
  // Check group 0
  const idx0 = state.tabs.findIndex((t) => t.id === tabId)
  if (idx0 >= 0) {
    return {
      tabs: state.tabs.map((t) => t.id === tabId ? fn(t) : t),
      extraGroups: state.extraGroups
    }
  }
  // Check extra groups
  for (let gi = 0; gi < state.extraGroups.length; gi++) {
    const idx = state.extraGroups[gi].tabs.findIndex((t) => t.id === tabId)
    if (idx >= 0) {
      const newGroups = [...state.extraGroups]
      newGroups[gi] = {
        ...newGroups[gi],
        tabs: newGroups[gi].tabs.map((t) => t.id === tabId ? fn(t) : t)
      }
      return { tabs: state.tabs, extraGroups: newGroups }
    }
  }
  return { tabs: state.tabs, extraGroups: state.extraGroups }
}

/** Read the current user-selected renderer. Snapshot-at-call-time:
 *  tabs stamp the renderer they see AT CREATION, so toggling the
 *  setting mid-session doesn't hot-swap open panes — only new ones
 *  pick up the change. Safe to call from anywhere in the renderer
 *  process (every terminal-tab creation path below goes through this). */
function currentRenderer(): TerminalRenderer {
  try {
    return useTerminalSettingsStore.getState().renderer
  } catch {
    // Store not initialized (SSR/tests) — Alacritty is the safe default.
    return 'alacritty'
  }
}

/** Create a PaneGroup with a single terminal item */
function makeTerminalPaneGroup(
  paneGroupId: string,
  cwd: string,
  options?: { command?: string; args?: string[]; conversationId?: string }
): PaneGroup {
  const itemId = crypto.randomUUID()
  const conversationId = options?.conversationId?.trim()
  return {
    id: paneGroupId,
    items: [
      {
        id: itemId,
        type: 'terminal',
        data: {
          terminalId: paneGroupId, // use paneGroupId as terminalId for compat
          cwd,
          command: options?.command,
          args: options?.args,
          renderer: currentRenderer(),
          spawnedAt: performance.now(),
          ...(conversationId ? { conversationId } : {}),
        },
      },
    ],
    activeItemIndex: 0,
  }
}

/** Create a PaneGroup with a single file-viewer item */
function makeFileViewerPaneGroup(
  paneGroupId: string,
  filePath: string,
  pinned: boolean
): PaneGroup {
  const itemId = crypto.randomUUID()
  return {
    id: paneGroupId,
    items: [
      {
        id: itemId,
        type: 'file-viewer',
        data: { filePath },
        pinned,
      },
    ],
    activeItemIndex: 0,
  }
}

/** A new tab holding one file viewer (`openFileAsTab`, a parked file tab). */
function makeFileTab(filePath: string): Tab {
  const pgId = crypto.randomUUID()
  return {
    id: crypto.randomUUID(),
    title: filePath.split('/').pop() || filePath,
    mosaicTree: pgId,
    paneGroups: new Map([[pgId, makeFileViewerPaneGroup(pgId, filePath, false)]]),
  }
}

/** The column a NEW file tab opens in (`openFileAsTab`): the focused column
 *  (`activeGroupIndex`, where new tabs go), unless that column is showing the
 *  workspace's pinned Chat/Inbox tab and another column isn't. Then the first
 *  such column: the Chat pinned on the left stays on screen (Rosson
 *  2026-11-09: a file opened from the Thread or the Files drawer covered it).
 *  One column: column 0. */
export function fileTabColumn(
  s: Pick<TabsState, 'tabs' | 'activeTabId' | 'extraGroups' | 'splitCount' | 'activeGroupIndex'>,
): number {
  const columns: Array<{ tabs: Tab[]; activeTabId: string | null }> = [
    { tabs: s.tabs, activeTabId: s.activeTabId },
    ...s.extraGroups,
  ].slice(0, Math.max(1, s.splitCount))
  if (columns.length <= 1) return 0
  const showsPinnedChat = (i: number): boolean => {
    const c = columns[i]
    const active = c.tabs.find((t) => t.id === c.activeTabId)
    return active?.isSystemAgent === true
  }
  const focused = Math.min(Math.max(0, s.activeGroupIndex), columns.length - 1)
  if (!showsPinnedChat(focused)) return focused
  for (let i = 0; i < columns.length; i++) {
    if (i !== focused && !showsPinnedChat(i)) return i
  }
  return focused
}

/** Does a stored layout already hold a file viewer for `filePath`? */
function serializedLayoutHasFile(layout: SerializedLayout, filePath: string): boolean {
  const cols = [layout.tabs ?? [], ...(layout.extraGroups ?? []).map((g) => g.tabs ?? [])]
  return cols.some((tabs) =>
    tabs.some((t) =>
      Object.values(t.paneGroups ?? {}).some((pg) =>
        (pg.items ?? []).some((it) => it.type === 'file-viewer' && (it as SerializedFileViewerItem).filePath === filePath),
      ),
    ),
  )
}

/** Does a live (stashed) workspace snapshot hold a file viewer for `filePath`? */
function snapshotHasFile(snap: WorkspaceTabSnapshot, filePath: string): boolean {
  const cols = [snap.tabs, ...snap.extraGroups.map((g) => g.tabs)]
  return cols.some((tabs) =>
    tabs.some((t) =>
      Array.from(t.paneGroups.values()).some((pg) =>
        pg.items.some((it) => it.type === 'file-viewer' && (it.data as FileViewerItemData).filePath === filePath),
      ),
    ),
  )
}

/** Create a PaneGroup with a single browser item (browser-pane arc). */
function makeBrowserPaneGroup(paneGroupId: string, url: string): PaneGroup {
  return {
    id: paneGroupId,
    items: [
      {
        id: crypto.randomUUID(),
        type: 'browser',
        data: { url },
      },
    ],
    activeItemIndex: 0,
  }
}

/** Create a PaneGroup with a single Design item (DD1). */
function makeDesignPaneGroup(paneGroupId: string, url: string): PaneGroup {
  return {
    id: paneGroupId,
    items: [
      {
        id: crypto.randomUUID(),
        type: 'design',
        data: { url },
      },
    ],
    activeItemIndex: 0,
  }
}

/** A new Design tab (title "Design", one Design item). */
function makeDesignTab(url: string, extra: Partial<Tab> = {}): Tab {
  const paneGroupId = crypto.randomUUID()
  return {
    id: crypto.randomUUID(),
    title: 'Design',
    mosaicTree: paneGroupId,
    paneGroups: new Map([[paneGroupId, makeDesignPaneGroup(paneGroupId, url)]]),
    ...extra,
  }
}

/** A new Mobile tab (title "Mobile", one Mobile item; M-A7). */
function makeMobileTab(data: MobileItemData = {}, extra: Partial<Tab> = {}): Tab {
  const paneGroupId = crypto.randomUUID()
  return {
    id: crypto.randomUUID(),
    title: 'Mobile',
    mosaicTree: paneGroupId,
    paneGroups: new Map([
      [paneGroupId, { id: paneGroupId, items: [{ id: crypto.randomUUID(), type: 'mobile', data }], activeItemIndex: 0 }],
    ]),
    ...extra,
  }
}

/** A new Desktop tab (one Desktop item; titled "Desktop" or
 *  "Desktop: <agent>", prd-linux-virtual-desktop-v1 §6). */
function makeDesktopTab(data: DesktopItemData = {}, extra: Partial<Tab> = {}): Tab {
  const paneGroupId = crypto.randomUUID()
  return {
    id: crypto.randomUUID(),
    title: desktopTabTitle(data),
    mosaicTree: paneGroupId,
    paneGroups: new Map([
      [paneGroupId, { id: paneGroupId, items: [{ id: crypto.randomUUID(), type: 'desktop', data }], activeItemIndex: 0 }],
    ]),
    ...extra,
  }
}

/** The room's first Desktop tab on `desktopId` in its live strips, or
 *  null. This server's `console` and `virtual` are one desktop. */
export function findDesktopTab(
  state: {
    tabs: Tab[]
    extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }>
  },
  desktopId: string,
): { groupIndex: number; tabId: string } | null {
  const columns = [state.tabs, ...state.extraGroups.map((g) => g.tabs)]
  for (let gi = 0; gi < columns.length; gi++) {
    for (const tab of columns[gi]) {
      for (const pg of tab.paneGroups.values()) {
        const on = (item: Item): boolean => item.type === 'desktop' && sameDesktop((item.data as DesktopItemData).desktopId, desktopId)
        if (pg.items.some(on)) return { groupIndex: gi, tabId: tab.id }
      }
    }
  }
  return null
}

/** The room's Mobile tab in its live strips (one device per workspace, so
 *  one is enough), or null. */
export function findMobileTab(state: {
  tabs: Tab[]
  extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }>
}): { groupIndex: number; tabId: string } | null {
  const columns = [state.tabs, ...state.extraGroups.map((g) => g.tabs)]
  for (let gi = 0; gi < columns.length; gi++) {
    for (const tab of columns[gi]) {
      for (const pg of tab.paneGroups.values()) {
        if (pg.items.some((item) => item.type === 'mobile')) return { groupIndex: gi, tabId: tab.id }
      }
    }
  }
  return null
}

/** Drop the pinned-Design flag (the tab stays as an ordinary Design tab). */
function withoutPinnedDesign(tab: Tab): Tab {
  const { isPinnedDesign: _was, ...rest } = tab
  return rest
}

/**
 * The strip with the pinned Design tab made right (`ensurePinnedDesignTab`).
 *
 *  - enabled: exactly one `isPinnedDesign` tab, placed after the system tabs
 *    (`orderPinnedTabs`). A second one (two windows each made one before
 *    their saves met) loses the flag and stays as an ordinary Design tab.
 *    `allowCreate` makes one when the strip has none.
 *  - disabled: the pinned Design tab leaves the strip; a + menu Design tab
 *    (not pinned) is untouched.
 *
 * Returns the SAME array when nothing changes (no save).
 */
export function withPinnedDesignTab(tabs: Tab[], enabled: boolean, allowCreate: boolean): Tab[] {
  if (!enabled) {
    return tabs.some((t) => isPinnedDesignTab(t)) ? tabs.filter((t) => !isPinnedDesignTab(t)) : tabs
  }
  let seen = false
  let changed = false
  let next = tabs.map((t) => {
    if (!isPinnedDesignTab(t)) return t
    if (!seen) {
      seen = true
      return t
    }
    changed = true
    return withoutPinnedDesign(t)
  })
  if (!seen && allowCreate) {
    next = [...next, makeDesignTab('', { isPinnedDesign: true })]
    changed = true
  }
  const ordered = orderPinnedTabs(next)
  if (!changed && ordered === next) return tabs
  return ordered
}

/** True when `tab` holds a Mobile item (the workspace's one device view). */
function tabHoldsMobile(tab: Tab): boolean {
  for (const pg of tab.paneGroups.values()) {
    if (pg.items.some((item) => item.type === 'mobile')) return true
  }
  return false
}

/**
 * The strip with the pinned Mobile tab made right (`ensurePinnedMobileTab`).
 *
 *  - shown: exactly one `isPinnedMobile` tab, placed after the system tabs
 *    and the pinned Design tab (`orderPinnedTabs`). A second one loses the
 *    flag. With none, an ordinary Mobile tab already in this strip (from
 *    + → Mobile, ⌘⇧M or `open_mobile` while the setting was off) is pinned
 *    rather than a second view of the same device made; `allowCreate`
 *    makes a new one only when the strip has no Mobile tab at all and
 *    `otherMobileOpen` (one in another column) is false.
 *  - hidden: the pinned Mobile tab leaves the strip; an ordinary Mobile tab
 *    is untouched.
 *
 * Returns the SAME array when nothing changes (no save).
 */
export function withPinnedMobileTab(
  tabs: Tab[],
  shown: boolean,
  allowCreate: boolean,
  otherMobileOpen = false,
): Tab[] {
  if (!shown) {
    return tabs.some((t) => isPinnedMobileTab(t)) ? tabs.filter((t) => !isPinnedMobileTab(t)) : tabs
  }
  let seen = false
  let changed = false
  let next = tabs.map((t) => {
    if (!isPinnedMobileTab(t)) return t
    if (!seen) {
      seen = true
      return t
    }
    changed = true
    const { isPinnedMobile: _was, ...rest } = t
    return rest
  })
  if (!seen) {
    const ordinary = next.findIndex((t) => !t.isSystemAgent && !isPinnedDesignTab(t) && tabHoldsMobile(t))
    if (ordinary >= 0) {
      const { isPinnedFile: _pin, ...rest } = next[ordinary]
      next = next.map((t, i) => (i === ordinary ? { ...rest, isPinnedMobile: true } : t))
      changed = true
    } else if (allowCreate && !otherMobileOpen) {
      next = [...next, makeMobileTab({}, { isPinnedMobile: true })]
      changed = true
    }
  }
  const ordered = orderPinnedTabs(next)
  if (!changed && ordered === next) return tabs
  return ordered
}

/** Create a PaneGroup with a single Changes item (C2). */
function makeChangesPaneGroup(paneGroupId: string, workspacePath: string): PaneGroup {
  return {
    id: paneGroupId,
    items: [
      {
        id: crypto.randomUUID(),
        type: 'changes',
        data: { workspacePath: normalizeChangesPath(workspacePath) },
      },
    ],
    activeItemIndex: 0,
  }
}

/** Best-effort display label for a browser tab: hostname, else the raw
 *  string the user typed. */
function browserTabTitle(url: string): string {
  try {
    return new URL(url).hostname || url
  } catch {
    return url || 'Browser'
  }
}

/** True when every pane item is a browser. A mixed tab keeps its own strip title. */
function tabIsBrowserOnly(tab: Tab): boolean {
  let saw = false
  for (const pg of tab.paneGroups.values()) {
    for (const item of pg.items) {
      if (item.type !== 'browser') return false
      saw = true
    }
  }
  return saw
}

function browserDataWithoutIcon(data: BrowserItemData): BrowserItemData {
  const next: BrowserItemData = { url: data.url }
  if (data.title !== undefined) next.title = data.title
  return next
}

/** Item title/icon always. Strip title only when unlocked, browser-only, and non-empty. */
function withBrowserPageMeta(
  tab: Tab,
  paneGroupId: string,
  itemId: string,
  meta: { title?: string; icon?: string | null },
): Tab {
  const hasTitle = typeof meta.title === 'string'
  const hasIcon = Object.prototype.hasOwnProperty.call(meta, 'icon')
  if (!hasTitle && !hasIcon) return tab
  const pg = tab.paneGroups.get(paneGroupId)
  if (!pg) return tab
  const trimmed = hasTitle ? (meta.title as string).trim() : ''
  const nextIcon = hasIcon ? paintableBrowserIcon(meta.icon) : null
  let itemsChanged = false
  const items = pg.items.map((item) => {
    // A Design item is a Browser page too (same title / favicon fields).
    if (item.id !== itemId || (item.type !== 'browser' && item.type !== 'design')) return item
    const prev = item.data as BrowserItemData
    let data: BrowserItemData = prev
    if (hasTitle && prev.title !== trimmed) {
      data = { ...data, title: trimmed }
    }
    if (hasIcon) {
      if (nextIcon) {
        if (data.icon !== nextIcon) data = { ...data, icon: nextIcon }
      } else if (data.icon) {
        data = browserDataWithoutIcon(data)
      }
    }
    if (data === prev) return item
    itemsChanged = true
    return { ...item, data }
  })
  const paneGroups = itemsChanged ? new Map(tab.paneGroups) : tab.paneGroups
  if (itemsChanged) paneGroups.set(paneGroupId, { ...pg, items })
  let title = tab.title
  if (hasTitle && trimmed && tab.locked !== true && tabIsBrowserOnly(tab)) {
    title = trimmed
  }
  if (!itemsChanged && title === tab.title) return tab
  return { ...tab, title, paneGroups }
}

/** Append `tab` to column `groupIndex`. 0 is the primary strip; a missing extra column is a no-op. */
function placedTab(
  state: {
    tabs: Tab[]
    extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }>
  },
  groupIndex: number,
  tab: Tab,
): { tabs: Tab[]; activeTabId: string } | { extraGroups: Array<{ tabs: Tab[]; activeTabId: string | null }> } {
  if (groupIndex <= 0) {
    return { tabs: [...state.tabs, tab], activeTabId: tab.id }
  }
  const newGroups = [...state.extraGroups]
  const gi = groupIndex - 1
  if (gi >= 0 && gi < newGroups.length) {
    newGroups[gi] = {
      tabs: [...newGroups[gi].tabs, tab],
      activeTabId: tab.id,
    }
  }
  return { extraGroups: newGroups }
}

/** Convert a PaneData to an Item (for backward compat in addPaneToTab) */
function paneDataToItem(pane: PaneData): Item {
  if (pane.type === 'terminal') {
    return {
      id: crypto.randomUUID(),
      type: 'terminal',
      data: {
        terminalId: pane.terminalId,
        cwd: pane.cwd,
        command: pane.command,
        args: pane.args,
        // Splits / paneDataToItem were silently dropping the renderer
        // field, which meant Cmd+D (split pane) always landed in
        // Alacritty even when the user had a different renderer selected.
        // Snapshot the current setting for consistency with makeTerminalPaneGroup.
        renderer: currentRenderer(),
        spawnedAt: performance.now(),
      },
    }
  } else if (pane.type === 'agent') {
    return {
      id: crypto.randomUUID(),
      type: 'agent',
      data: { agentName: pane.agentName, projectPath: pane.projectPath },
    }
  } else {
    return {
      id: crypto.randomUUID(),
      type: 'file-viewer',
      data: { filePath: pane.filePath },
      pinned: pane.pinned,
    }
  }
}

/**
 * Get the active item of a PaneGroup projected as a flat PaneData.
 * Useful for backward-compat reads in consuming components.
 */
export function paneGroupToActivePaneData(pg: PaneGroup): PaneData {
  const item = pg.items[pg.activeItemIndex] ?? pg.items[0]
  if (item.type === 'terminal') {
    const d = item.data as TerminalItemData
    return {
      type: 'terminal',
      terminalId: d.terminalId,
      cwd: d.cwd,
      command: d.command,
      args: d.args,
    }
  } else if (item.type === 'agent') {
    const d = item.data as AgentItemData
    return {
      type: 'agent',
      agentName: d.agentName,
      projectPath: d.projectPath,
      section: d.section,
    }
  } else {
    const d = item.data as FileViewerItemData
    return {
      type: 'file-viewer',
      filePath: d.filePath,
      pinned: item.pinned ?? false,
    }
  }
}

// ── Tree utilities ───────────────────────────────────────────────────────

function remapMosaicIds(
  tree: MosaicNode<string> | null,
  idMap: Map<string, string>
): MosaicNode<string> | null {
  if (tree === null) return null
  if (typeof tree === 'string') {
    return idMap.get(tree) ?? tree
  }
  return {
    ...tree,
    first: remapMosaicIds(tree.first, idMap) as MosaicNode<string>,
    second: remapMosaicIds(tree.second, idMap) as MosaicNode<string>
  }
}

function replaceInTree(
  tree: MosaicNode<string> | null,
  targetId: string,
  replacement: MosaicNode<string>
): MosaicNode<string> | null {
  if (tree === null) return null
  if (typeof tree === 'string') {
    return tree === targetId ? replacement : tree
  }
  return {
    ...tree,
    first: replaceInTree(tree.first, targetId, replacement) as MosaicNode<string>,
    second: replaceInTree(tree.second, targetId, replacement) as MosaicNode<string>
  }
}

// ── 0.38.0 daemon-authoritative reconciliation ───────────────────────────

interface DaemonSessionRow {
  sessionId: string
  agentName: string
  command: string | null
  args: string[]
  cwd: string
  isV2: boolean
  kind?: string
  handle?: string
  conversationId?: string
  /** k2 sidecar SC33 — the daemon-seeded label (sidecar Chats name). */
  label?: string
  labelLocked?: boolean
}

/** Shallow array equality, treating `undefined` and `[]` as equivalent. */
function arraysEqual(a: string[] | undefined, b: string[] | undefined): boolean {
  const aLen = a?.length ?? 0
  const bLen = b?.length ?? 0
  if (aLen !== bLen) return false
  if (aLen === 0) return true
  // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
  return a!.every((v, i) => v === b![i])
}

export {
  reconcileSystemAgentTab,
  removePaneFromTree,
  getFirstLeaf,
  countLeaves,
  findTabAcrossGroups,
  mapTabAcrossGroups,
  currentRenderer,
  makeTerminalPaneGroup,
  makeFileViewerPaneGroup,
  makeFileTab,
  serializedLayoutHasFile,
  snapshotHasFile,
  makeBrowserPaneGroup,
  makeDesignTab,
  makeMobileTab,
  makeDesktopTab,
  tabHoldsMobile,
  makeChangesPaneGroup,
  browserTabTitle,
  withBrowserPageMeta,
  placedTab,
  paneDataToItem,
  remapMosaicIds,
  replaceInTree,
  DaemonSessionRow,
  arraysEqual,
}
