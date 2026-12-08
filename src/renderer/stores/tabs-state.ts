import type { StoreApi, UseBoundStore } from 'zustand'
import type { MosaicNode, MosaicDirection } from 'react-mosaic-component'
import type { HeartbeatEntry } from '@/stores/heartbeat-sessions'
import type { SessionAddedEvent, SessionRemovedEvent, UnsubscribeFn } from '@/stores/session-events'
import type { DesktopItemData } from '@/components/Desktop/desktop-serialize'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectPathEntry } from './tabs-room-deps'
import type {
  ChangesItemData,
  Item,
  TerminalPaneData,
  PaneData,
  SerializedLayout,
  FileTabOpenResult,
  WorkspaceTabSnapshot,
  Tab,
} from './tabs-types'

// ── One tabs store per room (Home M3, prd-home-multi-server-client MS14/MS15) ──
//
// A ROOM is one workspace shown on one server: `(hostKey, projectId,
// workspaceId)`. Each room has its own tabs store instance, built by
// `createTabsStore(binding)`. Everything that used to be module state in tabs.ts
// (layout revisions, acked layouts, the save lanes, the autosave debounce
// and retry timers, the workspace socket handles, the load gate, the tab
// counter) lives in that instance's closure, and every daemon call the
// instance makes goes to the binding's `ServerScope` — captured at creation,
// never passed per call (vs-live MS65), so the store cannot express a write
// to another server.
//
//   - The PRIMARY room (`useTabsStore`, in tabs.ts) is the window's own room. It
//     follows the window's selected workspace, stashes the others, loads
//     every layout (`load-all`), and resets on a server switch — exactly
//     what the module singleton did before M3.
//   - A PINNED room holds ONE workspace on one scope. It never stashes, never
//     runs `load-all`, never listens to `onActiveHostChange`, and has its own
//     autosave subscription. `room.dispose()` flushes its based save and
//     closes its sockets.
//
// The cross-store getters the projects / presets stores used to inject into
// module refs are now the binding's `deps`. The primary room's deps are the
// registered ones (`register*` in tabs-room-deps.ts); a pinned room's deps are its own
// server's data, passed at creation. A path lookup only ever searches the
// room's own project list (MS3).

/** What a tabs store reads from the stores around it. */
export interface TabsRoomDeps {
  /** The room's own project list, for path → (project, workspace) lookups. */
  projectsPathIndex: () => ProjectPathEntry[]
  /** The room's selected project, when the tabs store has no workspace key. */
  activeProjectId: () => string | null
  /** The open/attach ⇒ activate gesture (#672), on the room's server. */
  activateProject: (projectId: string) => void
  /** A project's per-workspace default agent (NULL ⇒ inherit global). */
  projectDefaultAgent: (projectId: string) => string | undefined
  /** Agent presets for `launchDefaultAgent`. */
  presets: () => { presets: any[] } | null
  /** Heartbeat rows the close-as-minimize cross-reference reads. */
  heartbeatEntries: () => HeartbeatEntry[]
}

/** The one workspace a pinned room shows. */
export interface TabsRoomWorkspace {
  projectId: string
  workspaceId: string
  /** The workspace path ON THAT SERVER (cwd of its terminals). */
  path: string
}

export interface TabsRoomBinding {
  /** The server every request, socket and save of this room goes to. */
  scope: ServerScope
  /** `null` = the primary room (follows the window's selected workspace).
   *  Otherwise the one workspace a pinned room holds. */
  workspace: TabsRoomWorkspace | null
  deps: TabsRoomDeps
  /** MS67 — may this room call THIS computer's Tauri commands
   *  (`k2_agents_list`, …)? The primary room keeps today's behaviour
   *  (true); a pinned room is true only when its scope is `local`. */
  localCommands: boolean
}

/** Options for addTab / addTabToGroup. `conversationId` is the provider
 *  chat uuid (Chats resume), stamped at create — never the Kessel PTY id. */
export interface AddTerminalTabOptions {
  title?: string
  command?: string
  args?: string[]
  locked?: boolean
  conversationId?: string
}

export interface TabsState {
  tabs: Tab[]
  activeTabId: string | null

  // Existing actions (signatures preserved)
  addTab: (cwd: string, options?: AddTerminalTabOptions) => string
  removeTab: (tabId: string, opts?: { forceReap?: boolean }) => void
  setActiveTab: (tabId: string) => void
  splitPane: (
    tabId: string,
    existingPaneId: string,
    newPaneId: string,
    newPane: TerminalPaneData,
    direction: MosaicDirection
  ) => void
  updateMosaicTree: (tabId: string, tree: MosaicNode<string> | null) => void
  reorderTabs: (fromIndex: number, toIndex: number, groupIndex?: number) => void
  addPaneToTab: (tabId: string, paneId: string, pane: PaneData) => void
  removePaneFromTab: (tabId: string, paneGroupId: string) => void
  /** Spawn 409 `session_owned_elsewhere`: drop this pane from the open
   *  workspace and save. Does not POST v2/close. */
  releasePaneOwnedElsewhere: (paneId: string) => void
  moveItemBetweenPanes: (fromTabId: string, fromPaneGroupId: string, itemId: string, toTabId: string, toPaneGroupId: string) => void
  getActiveTab: () => Tab | undefined
  openFileInPane: (tabId: string, filePath: string) => void
  /** 0.37.12 — stamp the canonical Claude session id on an agent
   *  item's data so the next `serializeTab` captures it. Called by
   *  `AgentChatPane` after it resolves the session_id (either from
   *  a restored hint or from `k2so_agents_resume_chat_args`). The
   *  serialized layout becomes the renderer-side canonical record,
   *  surviving daemon DB races + crash windows. See
   *  `.k2/prds/canonical-lane-restore.md`.
   *
   *  GH#608: `ownerProjectId` is the canonical id of the workspace whose
   *  pinned chat spawned this session (AgentChatPane resolves it
   *  synchronously from the projects store). `state.tabs` only ever holds
   *  the ACTIVE workspace's tabs, so a stamp originating from a stale /
   *  background chat pane (same agentName+projectPath, different
   *  workspace) must NOT land on the active workspace's chat item. The
   *  stamp is dropped unless `ownerProjectId` matches the project that
   *  `activeWorkspaceKey` is bound to (GH#679 — was the cross-store
   *  projects-active id, which raced and dropped legit stamps). */
  stampAgentSessionId: (agentName: string, projectPath: string, sessionId: string, ownerProjectId: string) => void
  openAgentPane: (agentName: string, projectPath: string, title?: string) => void
  /** Focus the chat this heartbeat is already running in, or attach
   *  the live PTY. Pinned chat is decided by the caller
   *  (`openHeartbeatTarget`) before this runs — pinned mode leaves
   *  `last_session_id` set, and a conversation search first would
   *  focus that leftover chat. Returns the tab id that was focused
   *  or attached, or null when there is nothing to open yet. */
  openHeartbeatTab: (
    projectPath: string,
    heartbeatName: string,
  ) => Promise<string | null>
  /** Open `filePath` as a file tab, or bring its existing tab forward.
   *  `activate: false` (a Thread link's Option/Alt-click): add the tab, or
   *  find the one already open, without selecting it or changing column, so
   *  the view stays where it is. Says whether the tab was new. */
  openFileAsTab: (filePath: string, opts?: { activate?: boolean }) => FileTabOpenResult
  openFileInPaneGroup: (tabId: string, paneGroupId: string, filePath: string) => void
  openDiffInPane: (tabId: string, filePath: string) => void
  pinPane: (tabId: string, paneGroupId: string) => void
  unpinPane: (tabId: string, paneGroupId: string) => void
  openFileInNewTab: (filePath: string) => void
  /** Browser-pane arc — open `url` in a NEW tab holding a single browser
   *  item (mirrors openFileInNewTab). This is the shared entry point for
   *  integrations (terminal URL clicks, daemon events, menus). Non-http(s)
   *  URLs still get a tab; the Rust side rejects them at browser_create
   *  and BrowserPane shows the error inline.
   *  `groupIndex` omitted or 0 appends to the primary strip. */
  openUrlInNewTab: (url: string, groupIndex?: number) => void
  /** Browser-pane arc — open `url` in the given tab's active pane group
   *  (mirrors openFileInPane): reuse the pane group's existing unpinned
   *  browser item when present (navigate-in-place), else append a new
   *  browser item. */
  openUrlInPane: (tabId: string, url: string) => void
  /** Browser-pane arc — stamp the polled current URL back onto a browser
   *  item so the next serialize captures where the user actually navigated
   *  (mirrors setFileViewerState). Does not write `tab.title`. Page title
   *  and favicon go through `applyBrowserPageMeta`. */
  setBrowserItemState: (tabId: string, paneGroupId: string, itemId: string, state: { url?: string; title?: string }) => void
  /** Page title + favicon from the child webview. Writes the item always.
   *  Writes `tab.title` only for an unlocked browser-only tab with a
   *  non-empty trimmed title. Does not set `locked` and does not call
   *  `setTabTitle` (that door drops harness-looking titles). */
  applyBrowserPageMeta: (
    tabId: string,
    paneGroupId: string,
    itemId: string,
    meta: { title?: string; icon?: string | null },
  ) => void
  /** `groupIndex` omitted or 0 appends to the primary strip. */
  /** A new document's tab, under a name the daemon checked against the disk.
   *  Resolves once the tab is placed; presses run one at a time. */
  openUntitledDocument: (cwd: string, groupIndex?: number) => Promise<void>
  /** A new document's first save landed on another name: point its tab there. */
  retargetUntitledFile: (tabId: string, oldPath: string, newPath: string) => void
  /** Changes tab (C2) — open the workspace's Changes tab in column
   *  `groupIndex` (0 / omitted = primary). One per workspace: when one is
   *  already open (any column) it is focused instead. Returns its tab id. */
  openChangesTab: (cwd: string, groupIndex?: number) => string
  /** Design tab (prd-browser-design-mode-v1 DD3, + menu → Design): always a
   *  NEW Design tab in column `groupIndex` (0 / omitted = primary); many
   *  are allowed. Returns its tab id. */
  openDesignTab: (groupIndex?: number, url?: string) => string
  /** Mobile tab (prd-mobile-dev-v1 §2.3, + menu → Mobile, ⌘⇧M, the
   *  `open_mobile` event): one device per workspace, so an open Mobile tab
   *  (any column) is focused; else a NEW one opens in column `groupIndex`
   *  (0 / omitted = primary). Returns its tab id. */
  openMobileTab: (groupIndex?: number) => string
  /** Desktop tab (+ menu → Desktop (Beta); prd-linux-virtual-desktop-v1
   *  §6, LD-35): always a NEW Desktop tab in column `groupIndex` (0 /
   *  omitted = primary); many are allowed, two may show the same desktop.
   *  `opts.desktopId` is the desktop to show; left out, the pane picks the
   *  first one (its workspace's agent desktop, else This server).
   *  Returns its tab id. */
  openDesktopTab: (groupIndex?: number, opts?: { desktopId?: string; name?: string; displayId?: string }) => string
  /** `open_desktop` (`k2 desktop open [--desktop <id>]`): focus a tab
   *  already on that desktop (any column), else open one in column
   *  `groupIndex`. Returns its tab id. */
  showDesktopTab: (groupIndex: number | undefined, desktopId: string, displayId?: string) => string
  /** Remember the device profile a Mobile tab last picked (its chooser's
   *  default next time). A same-value stamp changes nothing. */
  setMobileItemDevice: (tabId: string, paneGroupId: string, itemId: string, deviceType: string) => void
  /** Stamp a Desktop item's desktop (the picker; the tab is retitled) and
   *  view choices (display, fit, view only) so they survive a restore. A
   *  key set to `undefined` is dropped. A same-value stamp changes nothing
   *  (no save). */
  setDesktopItemState: (
    tabId: string,
    paneGroupId: string,
    itemId: string,
    patch: Partial<DesktopItemData>,
  ) => void
  /** Keep the room's pinned Design tab in line with the workspace's
   *  "Design mode" setting (late decision Q-F2): on → exactly one
   *  `isPinnedDesign` tab after Chat and Inbox (created when missing); off →
   *  none. Idempotent; a no-op change writes nothing. `enabled` defaults to
   *  the room's project list (`ProjectPathEntry.designMode`, missing = on);
   *  a path that list does not know changes nothing. */
  ensurePinnedDesignTab: (projectPath: string, enabled?: boolean) => void
  /** Keep the room's pinned Mobile tab in line with the workspace's "Show
   *  the Mobile tab" setting: shown → exactly one `isPinnedMobile` tab after
   *  Chat, Inbox and Design (an ordinary Mobile tab in the strip is promoted
   *  rather than a second device view made); off → none. `shown` defaults
   *  to the room's project list and server: off only when the setting is
   *  off; auto / on create it only where the server can run a phone
   *  (`mobile-sim-v1`), and never remove it on a server whose features are
   *  not known yet. A path the list does not know changes nothing. */
  ensurePinnedMobileTab: (projectPath: string, shown?: boolean) => void
  /** Stamp the Changes item's view state (selection, diff mode, base,
   *  view, list layout). A same-value stamp changes nothing (no save). */
  setChangesItemState: (
    tabId: string,
    paneGroupId: string,
    itemId: string,
    patch: Partial<Omit<ChangesItemData, 'workspacePath'>>,
  ) => void
  /** Set a tab's bar title.
   *  - USER renames (TabBar `commitRename`) pass `{ locked: true }` — that
   *    marks the tab locked locally AND in the daemon `tab_titles` store so
   *    the rename is sticky and program titles can't snap it back.
   *  - AUTO paths (PTY/OSC title listeners, daemon `label_changed`) call it
   *    WITHOUT `locked`; the action skips any tab already `locked` so the
   *    user's rename wins. */
  setTabTitle: (tabId: string, title: string, opts?: { locked?: boolean }) => void
  /** D9 — stamp the resolved sandbox backend name from the spawn
   *  response onto the matching terminal item. TerminalPane calls this
   *  after every successful spawn (fresh + reuse). `'microvm'` drives
   *  the orange tab marker; `'passthrough' | undefined` clears it. */
  setTerminalSandboxBackend: (terminalId: string, backend: string | undefined) => void
  setTerminalConversationId: (terminalId: string, conversationId: string | undefined) => void
  /** 0.39.39 (#676) — apply a daemon-canonical title to a tab WITHOUT
   *  re-POSTing (used by the `tab_title_changed` broadcast handler + the
   *  on-load `tab-titles` snapshot, so a rename in another client shows
   *  here). Also carries the daemon's `locked` flag so a remote/restored
   *  user-rename stays sticky here. No-op when the tab id isn't surfaced. */
  applyDaemonTabTitle: (tabId: string, title: string, locked?: boolean) => void
  renameTabByTitle: (oldTitle: string, newTitle: string) => void
  setTabDirty: (tabId: string, dirty: boolean) => void
  // ── Unsaved-changes leave guard support ──────────────────────────────
  /** Enumerate the dirty tab ids in the ACTIVE (in-view) workspace. `state.tabs`
   *  + `extraGroups` only ever hold the active workspace's tabs, so this is the
   *  set of unsaved tabs that would be lost by leaving. `projectId` is accepted
   *  for call-site clarity but the active view IS the leaving workspace. */
  dirtyTabIdsForProject: (projectId: string) => string[]
  /** Mark tabs so their FileViewerPane unmount-flush SKIPS the disk write
   *  (the user chose Discard). In-memory only — never persisted. */
  markTabsDiscardPending: (tabIds: string[]) => void
  /** Returns true (and clears the flag) if this tab was marked discard-pending.
   *  Called from the FileViewerPane unmount-flush right before it would write. */
  consumeDiscardPending: (tabId: string) => boolean
  /** Mark tabs whose person chose Save in the leave guard. The unmount-flush
   *  needs this to write a file that was deleted or moved outside K2 after
   *  it was opened (it never recreates one on its own). In-memory only. */
  markTabsSaveConfirmed: (tabIds: string[]) => void
  /** Returns true (and clears the flag) if this tab was marked save-confirmed. */
  consumeSaveConfirmed: (tabId: string) => boolean
  setFileViewerState: (tabId: string, paneId: string, itemId: string, state: { scrollTop?: number; cursorPos?: number }) => void
  /** @deprecated Use openFileInPane instead */
  openMarkdownPane: (tabId: string, filePath: string, splitDirection?: 'row' | 'column') => void

  // NEW: PaneGroup item management
  addItemToPaneGroup: (tabId: string, paneGroupId: string, item: Item) => void
  activateItemInPaneGroup: (tabId: string, paneGroupId: string, itemIndex: number) => void
  closeItemInPaneGroup: (tabId: string, paneGroupId: string, itemId: string) => void
  getActivePaneGroupId: (tabId: string) => string | null

  // Split the active tab's panes (up to max panes within a tab)
  splitActivePane: (cwd: string, maxPanes?: number) => boolean

  // Get the number of panes in the active tab
  getActivePaneCount: () => number

  // ── Tab Groups (independent columns, each with own tab bar) ──────
  splitCount: number  // 1, 2, or 3 columns
  extraGroups: Array<{ tabs: Tab[], activeTabId: string | null }>
  activeGroupIndex: number  // which group receives new tabs by default

  /** Add a column (max 3). The same rule for every new column (2nd, 3rd):
   *  the source is `fromGroup`, else the focused column (`activeGroupIndex`).
   *  If its selected tab is a regular tab and the column keeps something
   *  (its pinned Chat/Inbox tab or another tab), that tab MOVES into the new
   *  column and the source shows its pinned tab (else its neighbour).
   *  Otherwise (on the pinned tab, an empty column, or the column's only
   *  tab) the new column starts EMPTY. A split never makes a terminal
   *  (the third column opened with a fresh terminal).
   *  `cwd` is unused; kept for the callers. */
  splitTerminalArea: (cwd: string, fromGroup?: number) => void
  unsplitTerminalArea: () => void              // remove rightmost column
  setActiveGroup: (index: number) => void
  addTabToGroup: (groupIndex: number, cwd: string, options?: AddTerminalTabOptions) => string
  removeTabFromGroup: (groupIndex: number, tabId: string, opts?: { forceReap?: boolean }) => void
  /** Kill every non-system tab in the strip, including API host-sessions
   *  (does not minimize). Drops the durable index so reboot cannot revive. */
  forceReapAllTabsInGroup: (groupIndex: number) => void
  setActiveTabInGroup: (groupIndex: number, tabId: string) => void
  moveTabToGroup: (fromGroup: number, toGroup: number, tabId: string) => void
  getGroupTabs: (groupIndex: number) => { tabs: Tab[], activeTabId: string | null }

  // Navigation history (back/forward) — tab strip, not the browser page.
  // ⌘[ / ⌘] in App.tsx call goBack / goForward. Page history is browser_*.
  navHistory: string[]     // stack of tabIds
  navIndex: number         // current position (-1 = no history)
  goBack: () => void
  goForward: () => void

  // Layout persistence per workspace
  activeWorkspaceKey: string | null  // "projectId:workspaceId" for auto-save
  // per-client-view-state.md — the project/workspace ids of the active
  // workspace, threaded in by `loadLayoutForWorkspace`/`restoreWorkspace`
  // so the selected-tab reads/writes (which run inside `restoreLayout` /
  // `setActiveTabInGroup`, neither of which receives the ids as args) can
  // key the per-client selected-tabs store. Kept in lockstep with
  // `activeWorkspaceKey` (which is `${projectId}:${workspaceId}`), but split
  // explicitly so a colon in a projectId can't corrupt the key.
  activeProjectId: string | null
  activeWorkspaceId: string | null
  backgroundWorkspaces: Record<string, WorkspaceTabSnapshot>
  workspaceLayouts: Record<string, SerializedLayout>
  serializeCurrentLayout: () => SerializedLayout
  restoreLayout: (layout: SerializedLayout, cwd: string) => void
  saveLayoutForWorkspace: (projectId: string, workspaceId: string, opts?: { force?: boolean }) => void
  /** Restore the saved tab layout for a workspace into the active view.
   *  Returns a promise that resolves once the *initial* restore has run
   *  (`restoreLayout` synchronously sets tabs + activeTabId + sessionId,
   *  or `launchDefaultAgent` seeds the empty-workspace case). The daemon
   *  reconcile pass runs in the background and is NOT awaited. Cold-boot
   *  callers (#658) await this before `ensurePinnedAgentTabForMode` so
   *  the restored Chat tab — with its activeTabId + sessionId — wins the
   *  ordering race against the pinned-tab ensure. */
  loadLayoutForWorkspace: (projectId: string, workspaceId: string, cwd: string) => Promise<void>
  loadWorkspaceSessionsFromDb: () => Promise<void>
  /** Speed pass P4: `load-all` in the background once the projects list has
   *  landed (`tabs-layout-load.ts`). A no-op in a pinned room or once loaded. */
  requestWorkspaceLayoutsLoad: () => void
  /** @deprecated Use loadWorkspaceSessionsFromDb instead */
  loadWorkspaceLayoutsFromSettings: () => Promise<void>
  clearAllTabs: () => void
  detectAndSaveSessionIds: () => Promise<void>

  // Background workspace management
  launchDefaultAgent: (key: string, cwd: string) => void
  stashWorkspace: (key: string) => void
  restoreWorkspace: (key: string, cwd: string) => Promise<void>
  serializeAllWorkspaces: (activeKey: string) => Promise<void>
  clearBackgroundWorkspace: (key: string) => void
  // #672 — the renderer reaper API (scheduleWorkspaceChatReap /
  // cancelWorkspaceChatReap / sweepAgedOutWorkspaceChats /
  // sweepAgedOutWorkspaceChatsFromDaemon) was REMOVED. The daemon owns
  // reaping now (daemon-canonical-active.md §4.5). Do not re-introduce a
  // renderer reap — it would race the daemon's canonical decision.
  persistActiveWorkspace: () => void
  /** 0.40.48: cancel the autosave debounce and save the active workspace
   *  layout NOW. For structural mutations that must hold across a remote
   *  round-trip (column split/unsplit). */
  flushLayoutPersist: (opts?: { allowEmpty?: boolean }) => void

  // Pinned system agent tab
  /** Ensure a pinned agent tab exists for this workspace. Creates one if missing.
   *  Returns the tab ID. No-op if tab already exists. */
  ensureSystemAgentTabs: (agentName: string, projectPath: string, title: string) => string
  /** Remove the pinned system agent tab (when agent mode is turned off). */
  removeSystemAgentTab: () => void

  // ── Pinned HTML file tabs (#587) ─────────────────────────────────
  /** Pin an HTML file as a top-level tab. The pinned tab renders the
   *  file in FileViewerPane (html mode, rendered by default) and sits
   *  immediately after the system (Chat/Inbox) tabs, before regular
   *  tabs. Per-workspace (lives in this workspace's tab list, which is
   *  serialized/restored per workspace). No-op if already pinned;
   *  focuses the existing tab instead. */
  pinFileAsTab: (filePath: string) => void
  /** Unpin a pinned HTML file tab (also used as the close=unpin path). */
  unpinFileTab: (filePath: string) => void
  /** True if `filePath` is currently pinned as a top-level tab in the
   *  active workspace. */
  isFilePinned: (filePath: string) => boolean
  /** Pin a tab (any kind, any column): it moves to the end of its column's
   *  pinned group. No-op for system tabs or a tab already pinned. */
  pinTab: (tabId: string) => void
  /** Unpin a tab: it moves to the first slot after the pinned group. */
  unpinTab: (tabId: string) => void
  togglePinTab: (tabId: string) => void
  /** Activate the pinned system agent tab (switches to it). */
  activateSystemAgentTab: () => void
  /** Get the pinned system agent tab if it exists. */
  getSystemAgentTab: () => Tab | undefined

  // 0.38.0 Commit 4 — cross-window tab sync retired. Daemon push via
  // `/cli/sessions/events` is the new source of truth; see
  // `subscribeForActiveWorkspace` in `createTabsStore` (tabs.ts).
}

/** The room-level operations of one tabs store instance that are not store
 *  actions (they used to be module functions bound to THE store). */
export interface TabsRoomApi {
  /** The server this room's requests, sockets and saves go to. */
  readonly scope: ServerScope
  readonly kind: 'primary' | 'pinned'
  /** The one workspace a pinned room holds; null for the primary room. */
  readonly workspace: TabsRoomWorkspace | null
  /** MS67 — may this room call this computer's Tauri commands? */
  readonly localCommands: boolean
  /** Ensure the pinned Chat/Inbox tabs for the room's active workspace. */
  ensurePinnedAgentTabForMode(agentMode: string, projectPath: string): Promise<void>
  /** Spawn 409 `session_owned_elsewhere`: drop the pane, no close. */
  releasePaneOwnedElsewhere(paneId: string): void
  dropTabAfterFailedSidecarRefresh(paneGroupId: string): void
  placeClickedSandboxTab(args: { groupIndex: number; cwd: string; sessionId: string; agentName: string }): void
  adoptApiSandboxSession(event: SessionAddedEvent): boolean
  openApiHostSessionTab(event: SessionAddedEvent): boolean
  minimizeApiSessionsForWorkspace(workspacePath: string): number
  dropApiSpawnedSession(event: SessionRemovedEvent): boolean
  hydrateApiSandboxSessions(): Promise<number>
  /** Wire the room's server's app-bus API-session adoption. */
  initApiSandboxTabAdoption(): UnsubscribeFn
  /** Wire the room's server's app-bus `open_url` → browser tab. */
  initOpenUrlBrowserTabs(): UnsubscribeFn
  /** C5 `k2 changes open`: open (or focus) the Changes tab when the
   *  daemon's `open_changes` names a workspace this room shows. The primary
   *  room is wired from App.tsx; a pinned room subscribes in `open()`. */
  initOpenChangesTabs(): UnsubscribeFn
  /** prd-mobile-dev-v1 M-A10: open (or focus) the Mobile tab when the
   *  daemon's `open_mobile` names a workspace this room shows (`k2 sim
   *  boot`). Wired like `initOpenChangesTabs`. */
  initOpenMobileTabs(): UnsubscribeFn
  /** prd-remote-desktop-tab-v1 §5: open (or focus) the Desktop tab when the
   *  daemon's `open_desktop` names this client (`for`: its login username,
   *  or `owner` for this computer's app). The primary room is wired from
   *  App.tsx. */
  initOpenDesktopTabs(): UnsubscribeFn
  /** 0.47.2 `k5 doc open --for`: the daemon's person-scoped `open_doc`
   *  opens `${workspace}/${rel}` as a tab in the background, never focused
   *  and with no workspace switch (`openFileInBackground`, a short toast).
   *  The primary room is wired from App.tsx. */
  initOpenDocTabs(): UnsubscribeFn
  /** Primary only: add a file tab to another workspace's layout without
   *  showing it (a Thread link's Option/Alt-click). Daemon-first: reads the
   *  stored layout with its revision, appends the tab, saves it with that
   *  base (a 409 re-reads and retries), then updates this window's cached
   *  copy and any stashed live snapshot, so the tab is there on switch.
   *  The open workspace gets `openFileAsTab(path, { activate: false })`.
   *  Rejects when the layout could not be saved. */
  parkFileTab(projectId: string, workspaceId: string, filePath: string): Promise<FileTabOpenResult>
  /** Primary only: the #625 server-switch reset. */
  resetForHostSwitch(): void
  /** Pinned only: load the room's one workspace. */
  open(): Promise<void>
  /** Pinned only: flush the based save, close sockets and timers. */
  dispose(): Promise<void>
  /** Test hooks into the instance's layout-sync bookkeeping. */
  readonly __test: {
    layoutRevisions: Map<string, number>
    ackedLayouts: Map<string, { canonical: string; layout: SerializedLayout }>
    setAckedLayout(key: string, layout: SerializedLayout): void
    hasLoadedWorkspaceSessions(): boolean
    tryReorderTabsInPlace(key: string, layout: SerializedLayout): boolean
    resetLayoutSync(): void
  }
}

/** One room's tabs store: a zustand hook-and-API plus its room operations. */
export type TabsStore = UseBoundStore<StoreApi<TabsState>> & { readonly room: TabsRoomApi }
