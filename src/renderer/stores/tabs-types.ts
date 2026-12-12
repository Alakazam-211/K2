import type { MosaicNode } from 'react-mosaic-component'
import type { DesignItemData } from '@/components/Design/design-serialize'
import type { MobileItemData } from '@/components/Mobile/mobile-serialize'
import type { DesktopItemData } from '@/components/Desktop/desktop-serialize'

// ── Item Types ────────────────────────────────────────────────────────────

export interface TerminalItemData {
  terminalId: string
  cwd: string
  command?: string
  args?: string[]
  /** Display-only echo of the launching command for the tab agent icon
   *  (0.40.38). Survives restores where `command` is deliberately
   *  dropped (v2 daemon-owned) or the daemon row is gone (dead PTY /
   *  remote re-login). Never sent to spawn. */
  commandHint?: string
  sessionId?: string  // Kessel PTY id after v2 reconcile — not the chat key
  /** Provider conversation uuid (premint / --resume). Never the PTY id. */
  conversationId?: string
  /** performance.now() timestamp captured at the moment the user
   *  pressed Cmd+T / Cmd+Shift+T / Cmd+D to create this terminal.
   *  Terminal view components compare to performance.now() at their
   *  first-content render to report end-to-end spawn→visible time.
   *  Backends can measure themselves against this for an apples-to-
   *  apples comparison between renderers. */
  spawnedAt?: number
  /**
   * Renderer selection — captured at tab creation from the user's
   * terminal settings preference. Each tab remembers its own
   * renderer so toggling the preference doesn't hot-swap existing
   * terminals mid-session. Missing / undefined = alacritty (the
   * historical default for every tab created pre-4.5).
   *
   *   - 'kessel'        — daemon-owned PTY (cli/sessions/v2/close).
   *   - 'alacritty-v2'  — pre-rename working name for 'kessel';
   *                       still dispatches to the Kessel pane.
   *   - 'alacritty'     (Legacy) — Tauri-local PTY (terminal_kill).
   */
  renderer?: 'alacritty' | 'alacritty-v2' | 'kessel'
  /** Set on tabs that are attached to a heartbeat's live PTY.
   *  Closing the tab flips `surfaced=false` instead of killing the
   *  PTY (the heartbeat keeps firing in the background).
   *  See `.k2/prds/heartbeat-active-session-tracking.md`. */
  heartbeatName?: string
  /** Override the v2_session_map agent_name TerminalPane uses on
   *  /cli/sessions/v2/spawn. Necessary for surfaced heartbeat tabs:
   *  the daemon registered the existing PTY under the workspace's
   *  primary agent name, not the renderer's default
   *  `tab-${terminalId}`. Without this we'd spawn a duplicate PTY
   *  instead of attaching. */
  attachAgentName?: string
  /** Workspace path for the heartbeat — needed at tab-close time
   *  to call k2so_session_set_surfaced. Mirror of TerminalItemData.cwd
   *  in most cases, but explicit so tabs that change cwd can't
   *  desync. */
  projectPath?: string
  /** Agent name on the agent_sessions row whose `surfaced` flag is
   *  toggled when this tab opens / closes. */
  surfacedAgentName?: string
  /** D9 — request intent: when true, TerminalPane asks the daemon to
   *  run this session in a sandbox (microVM backend) via the additive
   *  `sandbox` key on /cli/sessions/v2/spawn. Persisted in the
   *  serialized layout so a reattach re-asks. Nothing sets it today
   *  (default-OFF); dormant until the Linux microVM backend ships. */
  sandbox?: boolean
  /** D9 — resolved backend name stamped from the spawn response
   *  (`'microvm' | 'passthrough' | undefined`). THIS drives the
   *  orange tab marker (truthful — a degraded passthrough shows no
   *  orange). Runtime-only; intentionally NOT serialized — it is
   *  re-derived from the next spawn response on reattach. */
  sandboxBackend?: string
  /** API-origin session (`api-…` host-session / sandbox). Close minimizes. */
  fromApi?: boolean
}

export interface FileViewerItemData {
  filePath: string
  /** When 'diff', shows unified diff view instead of editor */
  mode?: 'edit' | 'diff'
  /** Saved scroll position (pixels) — restored on tab re-activation */
  scrollTop?: number
  /** Saved cursor position in the editor (character offset) */
  cursorPos?: number
}

export interface AgentItemData {
  agentName: string
  projectPath: string
  /** Which section of the agent UI this pinned tab renders.
   *  'inbox' = work-queue kanban; 'chat' = persistent Claude chat.
   *  Pre-0.36.0 a single AgentPane held both as sub-tabs; the split
   *  promotes them to two top-level pinned tabs. Optional for
   *  backwards-compat with pre-split serialized rows (defaults to
   *  'inbox' on restore so existing tabs land on the work board). */
  section?: 'inbox' | 'chat'
  /** 0.37.12 — Claude session UUID for the pinned chat tab.
   *  Persisted in the serialized layout so on close→reopen the
   *  AgentChatPane immediately resumes the **same** session
   *  without needing a daemon roundtrip that can race or miss.
   *  Set on `chat` section only — `inbox` tabs don't carry a
   *  Claude session of their own.
   *
   *  Stamped by `AgentChatPane` after it resolves its launch
   *  config (either from a restored hint or from
   *  `k2so_agents_resume_chat_args`). See
   *  `.k2/prds/canonical-lane-restore.md`. */
  sessionId?: string
}

/** Embedded Browser Tab (PRD prd-browser-pane-v1.md). The renderer keeps
 *  the URL, the page title, and a favicon `data:` / `blob:` URL. The page
 *  itself lives in a NATIVE child webview owned by src-tauri
 *  (browser_create / browser-<item id>), so nothing else here is canonical
 *  — no history, no scroll state. `url` is updated from `browser_current_url`
 *  polling so serialize captures where the user actually navigated, and
 *  restore re-creates the view there. `icon` absent on old layouts is the globe. */
export interface BrowserItemData {
  url: string
  title?: string
  /** Paintable favicon (`data:image/…` or `blob:`). Never an https URL. */
  icon?: string
  /** V21 / D3 — bumped only when THIS window asks the pane to navigate
   *  (`openUrlInPane`). BrowserPane navigates its live page on a change of
   *  this, never on a `url` change alone, so another window's navigation
   *  (arriving through the shared layout) does not move this window's page.
   *  Never serialized. */
  navSeq?: number
}

/** Changes tab (prd-changes-tab-v1, C2). One per workspace. The git state
 *  itself is daemon truth (`GET /cli/git/snapshot`, `git_changed`); the item
 *  only keeps what the tab is LOOKING at, so a reload (or another window)
 *  opens on the same file, diff mode and compare base. */
export type ChangesDiffMode = 'inline' | 'split'
export type ChangesView = 'single' | 'all'
export type ChangesListLayout = 'list' | 'tree'
export type ChangesGroup = 'conflicted' | 'staged' | 'unstaged' | 'untracked' | 'base'

export interface ChangesItemData {
  /** Absolute workspace path (project root or worktree checkout) — the
   *  `path` every `/cli/git/*` route takes. */
  workspacePath: string
  /** Repo-relative path of the selected row, or null. */
  selectedPath?: string | null
  /** Which group the selected row is in (a file can be both staged and
   *  unstaged). */
  selectedGroup?: ChangesGroup | null
  /** Diff layout: inline (default) or side-by-side. */
  mode?: ChangesDiffMode
  /** Compare ref; null/absent = HEAD (the normal staged/unstaged view). */
  base?: string | null
  /** One file, or every changed file in one scroll. */
  view?: ChangesView
  /** Flat list or folder tree. */
  listLayout?: ChangesListLayout
}

/** Design tab (prd-browser-design-mode-v1 DD1, D-A2): a Browser page with
 *  the element picker, notes tray and the pinned Chat beside it. Same data
 *  as a Browser item; the notes draft is per viewer and never in here. */
export type { DesignItemData }

/** Mobile tab (prd-mobile-dev-v1 M-A7): the workspace's device beside its
 *  Thread. Saved as an empty Browser item plus a `mobile` marker. The device
 *  is the daemon's (one sim session per workspace), never in here. */
export type { MobileItemData }

/** Desktop tab (prd-remote-desktop-tab-v1 §8): this server machine's
 *  screen (`console`). Saved as an empty Browser item plus a `desktop`
 *  marker. Not per workspace: the tab dials the server that owns the
 *  workspace whose strip holds it (vs-live R22). */
export type { DesktopItemData }

export interface Item {
  id: string
  type: 'terminal' | 'file-viewer' | 'agent' | 'browser' | 'changes' | 'design' | 'mobile' | 'desktop'
  data:
    | TerminalItemData
    | FileViewerItemData
    | AgentItemData
    | BrowserItemData
    | ChangesItemData
    | DesignItemData
    | MobileItemData
    | DesktopItemData
  pinned?: boolean
}

// ── PaneGroup ─────────────────────────────────────────────────────────────

export interface PaneGroup {
  id: string
  items: Item[]
  activeItemIndex: number
}

// ── Legacy compat types (re-exported for consumers) ──────────────────────

export interface TerminalPaneData {
  type: 'terminal'
  terminalId: string
  cwd: string
  command?: string
  args?: string[]
}

export interface FileViewerPaneData {
  type: 'file-viewer'
  filePath: string
  pinned: boolean
}

export type PaneData = TerminalPaneData | FileViewerPaneData | { type: 'agent'; agentName: string; projectPath: string; section?: 'inbox' | 'chat' }

// Keep backward-compat alias
export type TerminalPane = TerminalPaneData

// ── Serialization Types ─────────────────────────────────────────────────

/** 0.38.0 layout schema version stamped on serialize. Readers fall back
 *  to v1 semantics when the field is missing or `< 2`. v1 → v2 migration
 *  happens in-place on read; the daemon also runs a one-shot boot pass
 *  (`workspace_layouts_dedup::run_once`) so disk rows converge eagerly. */
export const LAYOUT_SCHEMA_VERSION = 2

/** Discriminated union for one serialized item inside a paneGroup.
 *
 *  Terminal items split by version:
 *   - v1 (legacy): carried daemon-owned data (cwd / command / args /
 *     sessionId / renderer). Kept readable for migration; never emitted.
 *   - v2 (current): paneGroupId is the canonical key (daemon's
 *     `tab-<paneGroupId>` agent_name). Daemon owns cwd/command/args/
 *     sessionId/renderer — those come back via
 *     `k2_sessions_list_for_workspace` in `reconcileWithDaemon`.
 *
 *  Heartbeat metadata fields (`heartbeatName`, `surfacedAgentName`,
 *  `attachAgentName`, `projectPath`) stay on v2 terminals — the daemon's
 *  list endpoint doesn't currently expose them and they're load-bearing
 *  for close-as-minimize behavior in `closeTerminalForRenderer`.
 *  Removing them is a follow-up once the daemon API grows. */
export interface SerializedTerminalItemV2 {
  id: string
  type: 'terminal'
  /** The canonical key — equals the parent paneGroup id and (modulo
   *  the `tab-` prefix) the daemon's agent_name. Daemon is source of
   *  truth for command/args/cwd/sessionId; reconcile fills them in. */
  paneGroupId: string
  /** Load-bearing for close-as-minimize. See doc comment on the type. */
  heartbeatName?: string
  /** Load-bearing for close-as-minimize. See doc comment on the type. */
  surfacedAgentName?: string
  /** Load-bearing for close-as-minimize. See doc comment on the type. */
  attachAgentName?: string
  /** Load-bearing for close-as-minimize. See doc comment on the type. */
  projectPath?: string
  /** D9 — sandbox REQUEST intent persisted across reattach. Only the
   *  intent is serialized; the resolved `sandboxBackend` is runtime-
   *  only and re-derived from the next spawn response. Optional, so
   *  older layouts missing it deserialize to undefined (default-OFF). */
  sandbox?: boolean
  /** Display-only hint of the launching command (0.40.38) — drives the
   *  tab agent icon across restores (incl. dead-PTY and remote
   *  re-login). NEVER restored into `command` itself: `command` in the
   *  spawn body would re-launch the agent on a cold restore. */
  commandHint?: string
  /** Provider conversation uuid (premint / --resume). Persisted so Chats
   *  can bind to the restored tab before argv is refilled. Never the
   *  Kessel PTY id; never restored into `command`. */
  conversationId?: string
}

/** Legacy v1 terminal shape — read-only, never emitted by 0.38.0+.
 *  Tolerated by readers via the v1→v2 migration in `restoreLayout`. */
export interface SerializedTerminalItemV1 {
  id: string
  type: 'terminal'
  cwd?: string
  command?: string
  args?: string[]
  sessionId?: string
  renderer?: 'alacritty' | 'alacritty-v2'
  heartbeatName?: string
  surfacedAgentName?: string
  attachAgentName?: string
  projectPath?: string
}

export interface SerializedAgentItem {
  id: string
  type: 'agent'
  agentName?: string
  projectPath?: string
  /** Which section the system-pinned agent tab renders.
   *  See AgentItemData.section for semantics. Defaults to 'inbox'
   *  on deserialize when missing (legacy layouts). */
  section?: 'inbox' | 'chat'
  /** 0.37.12 — Claude session UUID for the pinned chat tab.
   *  Persisted so close→reopen resumes the same conversation
   *  without a daemon roundtrip race. Chat section only. */
  sessionId?: string
}

export interface SerializedFileViewerItem {
  id: string
  type: 'file-viewer'
  filePath?: string
  pinned?: boolean
  /** Saved scroll / cursor position (file-viewer only). */
  scrollTop?: number
  cursorPos?: number
}

/** Embedded Browser Tab item (browser-pane arc). ADDITIVE union member —
 *  no LAYOUT_SCHEMA_VERSION bump, following the established pattern for
 *  new optional shapes (SerializedAgentItem.sessionId, terminal
 *  `sandbox`): old layouts simply never contain a `'browser'` item, so
 *  they load unchanged, and readers that predate this type never receive
 *  one from their own saves. URL, display title, and favicon persist —
 *  a missing `icon` on an older save is the globe. The native child
 *  webview is re-created at that URL on restore. */
export interface SerializedBrowserItem {
  id: string
  type: 'browser'
  url?: string
  title?: string
  /** `data:image/…` or `blob:`. Omitted on layouts saved before favicons. */
  icon?: string
}

/** Changes tab item (C2). ADDITIVE union member like the browser item: old
 *  layouts never contain one; an older client reading one shows an empty
 *  file viewer instead of crashing. Only view state is saved. */
export interface SerializedChangesItem {
  id: string
  type: 'changes'
  workspacePath?: string
  selectedPath?: string | null
  selectedGroup?: ChangesGroup | null
  mode?: ChangesDiffMode
  base?: string | null
  view?: ChangesView
  listLayout?: ChangesListLayout
}

/** Union of all serialized item shapes accepted by `restoreLayout`.
 *  Includes the legacy v1 terminal shape so pre-0.38.0 layouts deserialize
 *  cleanly; `restoreLayout` migrates them to v2 before constructing Tab
 *  objects. */
export type SerializedItem =
  | SerializedTerminalItemV2
  | SerializedTerminalItemV1
  | SerializedAgentItem
  | SerializedFileViewerItem
  | SerializedBrowserItem
  | SerializedChangesItem

export interface SerializedPaneGroup {
  id: string
  items: SerializedItem[]
  activeItemIndex: number
}

export interface SerializedTab {
  id: string
  title: string
  mosaicTree: MosaicNode<string> | null
  paneGroups: Record<string, SerializedPaneGroup>
  isSystemAgent?: boolean
  /** Pinned tab (any kind; began as the #587 pinned-HTML flag, the wire
   *  name stays — see `lib/pinned-tabs.ts`). Sits right after the system
   *  (Chat/Inbox) tabs, before regular tabs, in pin order. */
  isPinnedFile?: boolean
  /** The workspace's pinned Design tab (D-A3). Mirrors `Tab.isPinnedDesign`.
   *  An older client drops the flag and shows a Browser tab (Q-F3). */
  isPinnedDesign?: boolean
  /** The workspace's pinned Mobile tab. Mirrors `Tab.isPinnedMobile`. An
   *  older client drops the flag and shows an ordinary Mobile tab. */
  isPinnedMobile?: boolean
  /** Tab-rename stickiness — persists a USER rename across relaunch so a
   *  locked tab stays locked (PTY/session titles still can't clobber it
   *  after restore). Mirrors `Tab.locked`. */
  locked?: boolean
  /** Sessions in the Thread: this agent session's tab stays in the strip
   *  ("Open as a tab"). Mirrors `Tab.asTab`. */
  asTab?: boolean
}

export interface SerializedLayout {
  /** Schema version. Absent / < 2 = v1; readers migrate to v2 in-place. */
  version?: number
  tabs: SerializedTab[]
  /** @deprecated per-client-view-state.md — selected tab is per-client VIEW
   *  state, NOT canonical. No longer written into the shared layout (it was
   *  leaking one client's selection onto peers via `workspace-layouts/save`).
   *  Still typed optional so OLD stored layouts (and older daemons) parse;
   *  readers IGNORE it for selection (selection comes from the per-client
   *  selected-tabs store). */
  activeTabId?: string | null
  extraGroups?: Array<{ tabs: SerializedTab[], activeTabId?: string | null }>
  splitCount?: number
  activeGroupIndex?: number
}

/** What `openFileAsTab` / `parkFileTab` did: added a tab, or found the
 *  file already open (and, with `activate: false`, left it be). */
export type FileTabOpenResult = 'opened' | 'existing'

// ── Background workspace snapshot (live tabs with running PTYs) ─────────

export interface WorkspaceTabSnapshot {
  tabs: Tab[]
  extraGroups: Array<{ tabs: Tab[], activeTabId: string | null }>
  splitCount: number
  activeGroupIndex: number
  activeTabId: string | null
}

// ── Tab ─────────────────────────────────────────────────────────────────

export interface Tab {
  id: string
  title: string
  mosaicTree: MosaicNode<string> | null  // leaf strings = paneGroupIds
  paneGroups: Map<string, PaneGroup>
  isDirty?: boolean
  /** System agent tab — pinned at start of tab bar, can't be closed or reordered */
  isSystemAgent?: boolean
  /** Pinned tab — any tab kind, pinned from the tab strip (right-click or
   *  the tab's pin) or a file viewer's pin. Sits right after the system
   *  (Chat/Inbox) tabs and before regular tabs, in pin order; drags stay
   *  inside the pinned group. The name is the #587 pinned-HTML flag's
   *  (see `lib/pinned-tabs.ts`). */
  isPinnedFile?: boolean
  /** The workspace's pinned Design tab (prd-browser-design-mode-v1 DD3,
   *  D-A3): one per room, right after Chat and Inbox, before the user's
   *  pinned tabs. Fixed like the system tabs (no close, drag or user pin)
   *  but NOT `isSystemAgent` — it holds a `design` item, not an agent.
   *  Present only while the workspace's "Show the Design tab" setting is on
   *  (`ensurePinnedDesignTab`). */
  isPinnedDesign?: boolean
  /** The workspace's pinned Mobile tab: one per room,
   *  after the pinned Design tab. Fixed the same way. Present only while
   *  "Show the Mobile tab" resolves to shown (`ensurePinnedMobileTab`). A
   *  Mobile tab opened from + / ⌘⇧M while it is off is an ordinary tab. */
  isPinnedMobile?: boolean
  /** Tab-rename stickiness — a USER rename sets this true (daemon-canonical
   *  `tab_titles.locked`). Once locked, program-generated PTY/OSC/session
   *  titles (the auto-sync paths in `setTabTitle`) must NOT overwrite the
   *  user's chosen label. Hydrated from the daemon `tab-titles` snapshot /
   *  `tab_title_changed` broadcast and preserved across layout restore. */
  locked?: boolean
  /** Sessions in the Thread: with the workspace's switch on, an agent
   *  session's tab leaves the main strip for the Chat tab's Sessions pane,
   *  unless the person chose "Open as a tab" for it. Saved in the layout,
   *  so every client agrees (`lib/sessions-in-thread.ts`). */
  asTab?: boolean
}
