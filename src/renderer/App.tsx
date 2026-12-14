import React, { Suspense, useState, useEffect, useMemo } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow as getCurrentTauriWindow } from '@tauri-apps/api/window'
import { useWindowFocusStore } from './stores/window-focus'
import FocusLayout from './components/Layout/FocusLayout'
import { NoTabBarDrawerToggles } from './components/Layout/DrawerTabBarToggle'
import { LeftPanelContent, RightPanelContent } from './components/Layout/WorkspaceDrawers'
import { TerminalArea } from './components/Terminal/TerminalArea'
import Settings from './components/Settings/Settings'
import { openSettingsForMode } from './components/Settings/settings-open-router'
import { useSettingsFocusReturn } from './components/Settings/settings-focus-return'
import { pageOverRoom, useCoveredRoomFocus } from './lib/covered-room-focus'
import GitInitDialog from './components/GitInitDialog/GitInitDialog'
import AddWorkspaceDialog from './components/AddWorkspaceDialog/AddWorkspaceDialog'
import RemoteFolderPicker from './components/RemoteFolderPicker/RemoteFolderPicker'
import { pickWorkspaceFolder } from './lib/pick-workspace-folder'
import RemoveWorkspaceDialog from './components/RemoveWorkspaceDialog/RemoveWorkspaceDialog'
import RenameAgentDialog from './components/RenameAgentDialog/RenameAgentDialog'
import AddToHomeDialog from './components/AddToHomeDialog/AddToHomeDialog'
import CloneToDialog from './components/CloneToDialog/CloneToDialog'
import CommandPalette from './components/CommandPalette/CommandPalette'
import ContextMenu from './components/ContextMenu/ContextMenu'
import TourLayer from './components/Tour/TourLayer'
import ConfirmDialog from './components/ConfirmDialog/ConfirmDialog'
import KesselSheet from './components/KesselSheet/KesselSheet'
import LlmSignInWarning from './components/LlmSignInWarning/LlmSignInWarning'
import CreateAgentSheet from './components/AgentTemplates/CreateAgentSheet'
import WhatsNewModal from './components/WhatsNewModal/WhatsNewModal'
import OwnerAccountPrompt from './components/OwnerAccountPrompt/OwnerAccountPrompt'
import AppsReadyOffer from './components/AppsReadyOffer/AppsReadyOffer'
import { AgentReportsHost } from './components/AgentReports/AgentReportsHost'
import { UnsavedChangesModalHost } from './components/UnsavedChangesModal/UnsavedChangesModal'
import { PresenceConfirmHost } from './components/PresenceConfirm/PresenceConfirmHost'
import { askBeforeBoardFileLoss } from './lib/board-file/board-file-tabs'
import MemoryWatcher from './components/MemoryWatcher/MemoryWatcher'
import HeartbeatScheduleDialog from './components/HeartbeatScheduleDialog/HeartbeatScheduleDialog'
import MergeDialog from './components/MergeDialog/MergeDialog'
import Toast from './components/Toast/Toast'
import { OpenPrivateSitePrompt } from './components/OpenPrivateSitePrompt'
import CallLayer from './components/Voice/CallLayer'
import CallWindow from './components/Voice/CallWindow'
import { isCallWindow } from './lib/voice/call-view'
import { HomeChatCallRings } from './components/HomeChat/HomeChatCallControls'
import TransferProgress from './components/TransferProgress/TransferProgress'
import { useProjectsStore } from './stores/projects'
import GateChrome from './components/TopBar/GateChrome'
import { installPageSelectionMemory } from './lib/page-selection'
import { installRoomPageSwitchFocus, preferredWorkspaceSwitchFocus, roomIsCovered, tryFocusPreferredWorkspaceInput } from './lib/workspace-switch-focus'
// Pinned-chat retention — per-window host that keeps exempt workspaces'
// pinned chats mounted (attached + rendering) while hidden. Rendered as
// the FIRST child of every top-level layout branch below so React's
// index-based reconciliation preserves the instance (and its retained
// panes) across default/focus/settings switches.
import { PinnedChatRetainer } from './components/AgentPane/PinnedChatRetainer'
import { focusVisibleBrowserAddress } from './components/BrowserPane/BrowserPane'
import { k2PageTitle } from './web/page-title'
import { onAppZoomChange, reapplyTrafficLights, reapplyWindowCorners } from './stores/style'
import { mountExternalDropRouter } from './lib/external-drop-router'
import { usePanelsStore } from './stores/panels'
import { useSettingsStore } from './stores/settings'
import { useCommandPaletteStore } from './stores/command-palette'
import { useRunningAgentsStore } from './stores/running-agents'
import RunningAgentsPanel from './components/RunningAgentsPanel/RunningAgentsPanel'
import FeedbackPage from './components/Feedback/FeedbackPage'
import { TicketWindow } from './components/Feedback/TicketWindow'
import { parseTicketWindowId } from './lib/ticket-window'
import { HomeRoomsPortal } from '@/components/Home/room/HomeRoomsHost'
import AgentsShell from './components/Layout/AgentsShell'
import { HomeShellEffects, useHomeRoomSelected } from './components/Home/home-room'
import { useZenShown, zenShownNow } from './lib/zen/zen-view'
import { ensureZenBuiltins } from './components/Zen/widgets/builtins'
import { installAccountDbBaseLoader } from './components/Settings/lib/account-db-daemon'
import ProjectsPage from './components/Projects/ProjectsPage'
import WikiPage from './components/Wiki/WikiPage'
import OrgChartPage from './components/OrgChart/OrgChartPage'
import MailPage from './components/Mail/MailPage'
import { usePageViewStore, isRoomPage, primaryRoomPageLive } from './stores/page-view'
import { initFeedbackEvents } from './stores/feedback'
import { initAppApprovalsEvents } from './stores/app-approvals'
import { initProjectGroupEvents } from './stores/project-groups'
import { startHomesSync } from './lib/homes-sync'
import { startStashSync } from './lib/prompt-stash/sync'
import { startChatCatchup } from './components/SessionView/chatCatchupRun'
import { PageLiveContext } from './contexts/TabVisibilityContext'
import { useTerminalSettingsStore } from './stores/terminal-settings'
import { applyCmdL } from './stores/server-switcher'
import { useTabsStore, initApiSandboxTabAdoption, initOpenUrlBrowserTabs, initOpenChangesTabs, initOpenMobileTabs, initOpenDesktopTabs, initOpenDocTabs } from './stores/tabs'
import { menuNewTab } from './lib/menu-new-tab'
import { listenOwnWindow } from './lib/own-window-listen'
import { commandHeld } from './lib/dialog-keys'
import { primaryRoom } from './stores/room'
import { focusedRoom, installRoomFocusTracking } from './stores/window-room'
import { RoomProvider } from './components/Room/RoomContext'
import { useWorkspaceIndexShortcuts } from './hooks/useWorkspaceIndexShortcuts'
import { useHomeRowStepShortcut } from './hooks/useHomeRowStepShortcut'
import { useSidebarStore } from './stores/sidebar'
import { useActiveAgentsStore, startAgentPolling, stopAgentPolling, type ActiveAgent } from './stores/active-agents'
import AgentCloseDialog from './components/AgentCloseDialog/AgentCloseDialog'
import FocusWorkspaceHeader from './components/FocusWindow/FocusWorkspaceHeader'
import { useGitInfo } from './hooks/useGit'
import { useUpdateChecker } from './hooks/useUpdateChecker'
import { useAppUpdateTrigger } from './hooks/useAppUpdateTrigger'
import { useWindowSync } from './hooks/useWindowSync'
import { useNewWindowShortcut } from './hooks/useNewWindowShortcut'
import { useTimerStore } from './stores/timer'
import MemoDialog from './components/Timer/MemoDialog'
import { useCursorMigrationCheck } from './hooks/useCursorMigrationCheck'
import { prewarmDaemonWs } from './kessel/daemon-ws'
// #672 — app-level canonical Active mirror (daemon-owned Active set).
import { subscribeToActiveState, refreshActiveSnapshot } from './stores/session-events'
import { onActiveHostChange, useConnectHostStore } from './stores/connect-host'
import { isWebClient } from './lib/is-web'
// Style System P3 — terminal color bridge (style store → KesselConfig),
// plus Settings → Terminal → Font.
import { StyledKesselProvider } from './lib/styled-kessel-provider'
import { primaryScope } from '@/kessel/server-scope'
import { SETTINGS_OVERLAY_Z } from '@/lib/overlay-layers'
import { SendFeedbackHost } from './components/SendFeedback/SendFeedbackButton'
import { openSendFeedback } from '@/stores/send-feedback'
import { installBothShifts } from '@/lib/both-shifts'
import { bootAppStores } from './boot-app-stores'
import { appZoomKey, applyAppZoomToDocument } from '@/lib/app-zoom'
import { PRODUCT_NAME } from '@/lib/brand'
import { GETTING_READY_TEXT } from '@/lib/getting-ready'
import { K5BridgeHostLazy } from '@/lib/k5-bridge/entry'
import { applyK2Import } from '@/lib/k5-k2-import-apply'
import { watchForSwitchedNotice } from '@/lib/k5-switched-notice'
import { trashK2WhenRetired } from '@/lib/k5-k2-trash'
import { useHostSwitchPaints } from './hooks/useHostSwitchPaints'

// The first loads of the stores that come in with the app
// (boot-app-stores.ts). They ran while the imports above were evaluated.
bootAppStores()
// TODO(0.39.x): rename src/renderer/kessel/ to a non-Kessel name.
// Only daemon-ws.ts + config-context.tsx + config.ts remain after the
// Kessel renderer deletion; these are shared terminal infrastructure
// used by kessel-term + AgentChatPane + tabs/session-events stores.

/** Parse focus mode project ID. Two sources because URL fragments
 *  are stripped by Tauri's `WebviewUrl::App` in production builds:
 *
 *  1. URL hash `#focus=<id>` — works in dev (external URL,
 *     `http://localhost:5173#focus=...`).
 *  2. Window label `focus-<id>` — survives in production where the
 *     URL fragment doesn't.
 *
 *  Either path produces the same id; we just need to read whichever
 *  one is populated for this window. */
function parseFocusProjectId(): string | null {
  const hash = window.location.hash
  if (hash) {
    const match = hash.match(/^#focus=(.+)$/)
    if (match) return decodeURIComponent(match[1])
  }
  try {
    const label = getCurrentTauriWindow().label
    const match = label.match(/^focus-(.+)$/)
    if (match) return match[1]
  } catch {
    // ignore — we'll just have no focus id, regular window behavior
  }
  return null
}

class FocusErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null }
  static getDerivedStateFromError(error: Error): { error: Error } {
    return { error }
  }
  componentDidCatch(error: Error, info: React.ErrorInfo): void {
    console.error('[FocusModeContent] CRASH:', error, info.componentStack)
  }
  render(): React.ReactNode {
    if (this.state.error) {
      return (
        <div className="flex h-full w-full items-center justify-center bg-[var(--color-bg)] text-[var(--color-status-error-soft)] text-xs p-8">
          <div>
            <p className="font-bold mb-2">Focus window error:</p>
            <pre className="whitespace-pre-wrap">{this.state.error.message}</pre>
            <pre className="whitespace-pre-wrap text-[var(--color-text-muted)] mt-2">{this.state.error.stack}</pre>
          </div>
        </div>
      )
    }
    return this.props.children
  }
}

function FocusModeContent({ activeProject, cwd }: { activeProject: any; cwd: string }): React.JSX.Element {
  const focusHeaderSide = usePanelsStore((s) => s.focusWorkspaceHeaderSide)
  const leftHeader = focusHeaderSide === 'left' ? <FocusWorkspaceHeader side="left" /> : undefined
  const rightHeader = focusHeaderSide === 'right' ? <FocusWorkspaceHeader side="right" /> : undefined
  const { data: gitInfo } = useGitInfo(primaryScope(), activeProject?.path)

  // Home M3 — a Focus window shows the window's primary room (MS13).
  const room = primaryRoom()
  return (
    <FocusErrorBoundary>
      <FocusLayout
        projectName={activeProject?.name}
        branchName={gitInfo?.isRepo ? gitInfo.currentBranch : undefined}
        leftPanel={(
          <RoomProvider room={room}>
            <LeftPanelContent rootPath={cwd} header={leftHeader} />
          </RoomProvider>
        )}
        rightPanel={(
          <RoomProvider room={room}>
            <RightPanelContent rootPath={cwd} header={rightHeader} />
          </RoomProvider>
        )}
      >
        <RoomProvider room={room} shown>
        {activeProject ? (
          <TerminalArea cwd={cwd} />
        ) : (
          <div
            className="relative flex h-full w-full flex-1 items-center justify-center overflow-hidden"
            data-toast-host="workspace"
          >
            <NoTabBarDrawerToggles />
            <div className="text-center">
              <h2 className="text-lg font-medium text-[var(--color-text-muted)]">Loading...</h2>
            </div>
          </div>
        )}
        </RoomProvider>
      </FocusLayout>
    </FocusErrorBoundary>
  )
}

// ── App Zoom ─────────────────────────────────────────────────────────────
// Uses CSS `zoom` on <html> for crisp chrome at any zoom level.
// Native WKWebView zoom is disabled via zoomHotkeysEnabled:false.
// Terminals opt out via [data-k2-exclude-app-zoom] (inverse zoom) so
// cell size stays under Cmd+Shift+=/- only — not Cmd+=/-.
declare global {
  interface Window {
    __k2Zoom?: number
    __k2ApplyPageTitle?: () => void
  }
}

/** Nickname of the server this window is on. Local daemon is `local`. */
function missionControlServerLabel(): string {
  const { activeHost, hosts } = useConnectHostStore.getState()
  if (activeHost === 'local') return 'local'
  const fresh = hosts.find((h) => h.id === activeHost.id)
  return (fresh?.label ?? activeHost.label).trim()
}

let lastWindowTitle = ''

function applyK2Zoom(): void {
  // Hosted web: `zoe | K2`. Desktop Mission Control: `K2 | <server>`.
  // Zoom suffix shared: `… — 125%`.
  const z = window.__k2Zoom ?? 1
  applyAppZoomToDocument(z)
  // macOS: re-center the stoplights on the zoomed top bar and size the
  // spacer to their unscaled width. Runs at startup too (mount effect).
  onAppZoomChange()
  const title = k2PageTitle(z, undefined, isWebClient() ? undefined : missionControlServerLabel())
  document.title = title
  if (isWebClient() || title === lastWindowTitle) return
  lastWindowTitle = title
  // setTitle relayouts the macOS title bar and parks the stoplights at the top.
  // It can also put the system squircle back, so re-apply corners too.
  void getCurrentTauriWindow().setTitle(title).then(() => {
    requestAnimationFrame(() => {
      reapplyTrafficLights()
      reapplyWindowCorners()
    })
  }).catch(() => {})
}

if (typeof window !== 'undefined') {
  window.__k2ApplyPageTitle = applyK2Zoom
}

function BootSplash(): React.JSX.Element {
  const [showReload, setShowReload] = useState(false)
  useEffect(() => {
    const t = window.setTimeout(() => setShowReload(true), 15_000)
    return () => window.clearTimeout(t)
  }, [])
  return (
    <div
      style={{
        width: 'var(--k2-vw)',
        height: 'var(--k2-vh)',
        display: 'flex',
        flexDirection: 'column',
        background: 'var(--color-bg, #0a0a0a)',
        color: 'var(--color-text-primary, #e0e0e0)',
        userSelect: 'none',
      }}
    >
      <GateChrome />
      <div
        style={{
          flex: 1,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          flexDirection: 'column',
          gap: '1.25rem',
          fontFamily: 'var(--font-ui)',
        }}
      >
        <div style={{ fontSize: '1rem', fontWeight: 500 }}>Setting up {PRODUCT_NAME}…</div>
        <div style={{ fontSize: '0.85rem', opacity: 0.7 }}>{GETTING_READY_TEXT}</div>
        {showReload && (
          <button
            type="button"
            onClick={() => window.location.reload()}
            style={{
              fontSize: '0.85rem',
              padding: '0.4rem 0.9rem',
              borderRadius: 'var(--radius-field, 0px)',
              border: '1px solid var(--color-border, #333)',
              background: 'transparent',
              color: 'inherit',
              cursor: 'pointer',
            }}
          >
            Reload
          </button>
        )}
      </div>
    </div>
  )
}

export default function App(): React.JSX.Element {
  return (
    <StyledKesselProvider>
      <AppRoot />
    </StyledKesselProvider>
  )
}

/** prd-zen-mode-v1 Z6/Z60 — Zen's host, mounted by ConnectionGate beside
 *  `HomeRoomsHost` (outside the keyed App), from this chunk. */
export { ZenHost } from './components/Zen/ZenHost'
// S6: the texting template's built-in widgets, controls and data verbs.
ensureZenBuiltins()
// 0.46.6: k2.dev account calls go to the account server the local daemon
// resolved (`connectDbUrl` / K2_CONNECT_DB_URL; default unchanged).
installAccountDbBaseLoader()

/** prd-home-seamless-0432 Z8/Z32 — Home's remote rooms, mounted by
 *  ConnectionGate OUTSIDE the keyed App (first child of every gate branch),
 *  so a top-switcher change keeps them. It lives in the App chunk so its
 *  stores evaluate only after the gate accepted a daemon. KesselConfig is
 *  the only App-level context a room reads; the error boundary is inside
 *  the portal, so a crashing room fails in its own area. */
export function HomeRoomsHost(): React.JSX.Element {
  return (
    <StyledKesselProvider>
      <HomeRoomsPortal />
    </StyledKesselProvider>
  )
}

/** Home DM call rings (prd-home-people-channels-v1 §11a.3), mounted by
 *  ConnectionGate beside `HomeRoomsHost` in every branch: the Home chat
 *  sockets a ring comes on, and the ring cards (Answer, Decline) over
 *  whatever the window shows (Settings, Zen, focus mode, the Voice & Chat
 *  only screen). Not in a popped-out call's window: that window is the call. */
export function CallRingHost(): React.JSX.Element | null {
  const callWindow = useMemo(() => {
    let label: string | null = null
    try {
      label = getCurrentTauriWindow().label
    } catch {
      label = null
    }
    return isCallWindow(window.location.hash, label)
  }, [])
  if (callWindow) return null
  return <HomeChatCallRings />
}

function AppRoot(): React.JSX.Element {
  const settingsLoaded = useSettingsStore((s) => s.loaded)
  const page = usePageViewStore((s) => s.page)
  const homeRoomShown = useHomeRoomSelected()
  // prd-zen-mode-v1 Z4/Z7/Z48: while Zen owns the window, the Home under it
  // is hidden and parked (no terminal grid or WebGL context stays open).
  const zenShown = useZenShown()
  const focusProjectId = useMemo(() => parseFocusProjectId(), [])
  // Tickets "Open in window": this window shows one ticket.
  const ticketWindowId = useMemo(() => {
    let label: string | null = null
    try {
      label = getCurrentTauriWindow().label
    } catch {
      label = null
    }
    return parseTicketWindowId(window.location.hash, label)
  }, [])
  // A voice call in its own window (Pop out): this window shows the call.
  const callWindow = useMemo(() => {
    let label: string | null = null
    try {
      label = getCurrentTauriWindow().label
    } catch {
      label = null
    }
    return isCallWindow(window.location.hash, label)
  }, [])
  const activeProjectId = useProjectsStore((s) => s.activeProjectId)
  const activeWorkspaceId = useProjectsStore((s) => s.activeWorkspaceId)
  const setActiveProject = useProjectsStore((s) => s.setActiveProject)
  const projects = useProjectsStore((s) => s.projects)
  // A server switch: count this mount; its first paint and first content
  // (the roster in) end the switch's timing and its swap curtain.
  useHostSwitchPaints(settingsLoaded && projects.length > 0)
  const [focusInitialized, setFocusInitialized] = useState(false)

  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const openSettings = useSettingsStore((s) => s.openSettings)
  // Closing Settings puts focus back where you were typing.
  useSettingsFocusReturn(settingsOpen)
  const pageOver = !isRoomPage(page)
  useCoveredRoomFocus(settingsOpen || zenShown || pageOver)

  const toggleCommandPalette = useCommandPaletteStore((s) => s.toggle)

  const toggleRunningAgents = useRunningAgentsStore((s) => s.toggle)

  // Prewarm the daemon_ws_url cache at app mount. The underlying
  // Tauri command reads two files from ~/.k2/ on every call; the
  // result is stable for the app session so one fetch is enough.
  // Fire-and-forget — the first Kessel pane would trigger this
  // anyway, but kicking it off at mount hides the ~5-10ms disk I/O
  // behind the rest of the initial render.
  useEffect(() => {
    prewarmDaemonWs()
  }, [])

  // K5's first launch after the switch from K2: the servers that came over
  // join the address book (once each; nothing in any other brand).
  useEffect(() => {
    void applyK2Import().catch((e) => console.warn('[k5] the servers that came over in the switch could not be added:', e))
  }, [])

  // K5 on a Mac after the switch: K2.app to the Trash once K5's daemon
  // removed K2's copies (a no-op when nothing is due; the main window only,
  // so it runs once per start).
  useEffect(() => {
    let main = true
    try {
      main = getCurrentTauriWindow().label === 'main'
    } catch {
      main = false
    }
    if (!main) return
    void trashK2WhenRetired()
    // The first start after the switch: "You're in K5 now", once.
    return watchForSwitchedNotice()
  }, [])

  // Both Shift keys together opens Send feedback.
  useEffect(() => installBothShifts(() => openSendFeedback('Both Shift keys')), [])

  // Mission Control reads the native window title. Restamp it when this
  // window's server changes, including a nickname edit on the active host.
  useEffect(() => {
    applyK2Zoom()
    return useConnectHostStore.subscribe(() => applyK2Zoom())
  }, [])

  // Focus has no PageTabs until an overlay opens, so wire the feedback
  // + project-group buses here (idempotent; first caller wins). Desktop
  // notify stays main-window only — never hardcode false.
  useEffect(() => {
    let notify = true
    try {
      notify = getCurrentTauriWindow().label === 'main'
    } catch {
      /* outside Tauri (tests) — default main */
    }
    initFeedbackEvents(notify)
    initProjectGroupEvents()
    // 0.46.4: held App requests — the App Approvals badge and live reload.
    initAppApprovalsEvents()
  }, [])

  // homes-sync-v1 (0.46.1): sync this computer's Homes with its own daemon
  // (local-first; one runner per app via a Web Lock, every window follows).
  useEffect(() => startHomesSync(), [])
  // stash-sync-v1 (0.46.7): the prompt stash syncs with this computer's
  // daemon too (records only; files stay on the device that saved them).
  useEffect(() => startStashSync(), [])
  // Speed pass P3b: one Thread catch-up per server on launch and focus.
  useEffect(() => startChatCatchup(), [])

  // #672 — open the single app-level Active-state subscription once at
  // boot, and re-run the snapshot + re-subscribe on a real host switch so
  // a remote host's canonical Active set mirrors 1:1 into useActiveStore.
  // (The WS itself is cheap; against a daemon without `canonical-active`
  // the snapshot route 404s and no deltas arrive — the Active bar then
  // uses its local-derivation fallback. See daemon-canonical-active.md.)
  useEffect(() => {
    let unsub = subscribeToActiveState(primaryScope())
    void refreshActiveSnapshot(primaryScope())
    // P3c (D2) — generic API-spawned-sandbox tab adoption rides the SAME
    // app-level session-events socket (via the module-level `onSessionAddedApp`
    // registry, which survives host switches), so a single registration here
    // covers the app lifetime. An externally / API-spawned sandbox cell then
    // surfaces as an orange cockpit tab in this window. Default-OFF: it only
    // acts on events carrying a real `sandbox_backend` (never fired on Mac /
    // feature-off builds, which can't deliver a microVM).
    const offSandboxAdoption = initApiSandboxTabAdoption()
    // Browser-pane arc (0.40.34) — app-level `open_url` consumer: daemon-
    // routed URL opens (the `k2 open` shim / terminal hyperlink clicks)
    // surface as embedded browser tabs. Same module-level-registry deal as
    // the sandbox adoption above: registered once here, survives host
    // switches, and works identically against the LOCAL daemon (this
    // app-level socket is always open, local or remote).
    const offOpenUrl = initOpenUrlBrowserTabs()
    // C5 `k2 changes open`: open the Changes tab when this window shows that
    // workspace (pinned rooms subscribe for their own workspace).
    const offOpenChanges = initOpenChangesTabs()
    // prd-mobile-dev-v1 M-A10 `k2 sim boot`: open the Mobile tab the same way.
    const offOpenMobile = initOpenMobileTabs()
    // prd-remote-desktop-tab-v1 §5 `k2 desktop open`: the client it names
    // opens (or focuses) its Desktop tab.
    const offOpenDesktop = initOpenDesktopTabs()
    // 0.47.2 `k5 doc open --for`: an agent opened a doc for this person: a
    // background tab, never focused.
    const offOpenDoc = initOpenDocTabs()
    const offHostChange = onActiveHostChange(() => {
      // Host flipped: tear down the old host's WS, open one against the
      // new host, and pull its snapshot. onActiveHostChange fires AFTER
      // `activeHost` has flipped, so the host-aware daemon layer targets
      // the new host.
      unsub()
      unsub = subscribeToActiveState(primaryScope())
      void refreshActiveSnapshot(primaryScope())
    })
    return () => {
      offHostChange()
      offSandboxAdoption()
      offOpenUrl()
      offOpenChanges()
      offOpenMobile()
      offOpenDesktop()
      offOpenDoc()
      unsub()
    }
  }, [])

  // Single owner of external OS drag-drop (`tauri://drag-drop`).
  //
  // Hit-tests terminal → Files panel → remote miss ("Save to…") and is the
  // ONLY window-level upload path. FileTree / TerminalPane no longer
  // register their own listeners (leaked async listen() + unstable effect
  // deps produced N copies of one drop). See external-drop-router.ts.
  useEffect(() => mountExternalDropRouter(), [])

  // Home M3 (MS17/MS18) — window-level input acts on the FOCUSED room:
  // pointer-down / focus-in inside a room root focuses it.
  useEffect(() => installRoomFocusTracking(document), [])

  // Cmd+1–9 / Cmd+Opt+1–9 — one window-level handler (MS18). On Home,
  // Cmd+1–9 selects Home row N (answer Q5).
  useWorkspaceIndexShortcuts()

  // ⌥⌘↑ / ⌥⌘↓ (Ctrl+Alt+Up / Down off macOS): the Home nav's row above /
  // below the selected one. Home only; capture phase (lib/home-row-step).
  useHomeRowStepShortcut()

  // New Window. Not inside useTerminalShortcuts — that hook exists
  // only while TerminalArea is mounted.
  useNewWindowShortcut()

  // Cmd+, settings, Cmd+K command palette, Cmd+L server switcher,
  // Cmd+J running agents
  useEffect(() => {
    const handler = (e: KeyboardEvent): void => {
      if (e.metaKey && ',lLpP[]kj'.includes(e.key) && commandHeld(e, 'kj'.includes(e.key) ? 'toggle' : 'open')) return
      if (e.metaKey && e.key === ',') {
        e.preventDefault()
        openSettingsForMode()
      }
      if (e.metaKey && e.key === 'k') {
        e.preventDefault()
        if (!useWindowFocusStore.getState().isFocused) return
        toggleCommandPalette()
      }
      if (e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && (e.key === 'l' || e.key === 'L')) {
        e.preventDefault()
        // Zen Z31/Z56: the switcher hangs off the top bar Zen doesn't draw.
        if (zenShownNow()) return
        applyCmdL({ focusAddress: focusVisibleBrowserAddress })
      }
      if (e.metaKey && e.key === 'j') {
        e.preventDefault()
        if (!useWindowFocusStore.getState().isFocused) return
        toggleRunningAgents()
      }
      if (e.metaKey && !e.shiftKey && !e.altKey && (e.key === 'p' || e.key === 'P')) {
        e.preventDefault()
        useSettingsStore.getState().closeSettings()
        usePageViewStore.getState().setPage('projects')
      }
      // Cmd+[ to go back, Cmd+] to go forward — in the focused room (MS18).
      if (e.metaKey && !e.shiftKey && e.key === '[') {
        e.preventDefault()
        focusedRoom()?.tabs.getState().goBack()
      }
      if (e.metaKey && !e.shiftKey && e.key === ']') {
        e.preventDefault()
        focusedRoom()?.tabs.getState().goForward()
      }
      // Terminal font size ONLY (not app chrome) — Cmd+Shift+= / Cmd+Shift+-
      // Shift+= often reports key "+" ; some platforms still report "=" with shiftKey.
      if (
        e.metaKey &&
        e.shiftKey &&
        (e.key === '+' || e.key === '=' || e.code === 'Equal' || e.key === '±')
      ) {
        e.preventDefault()
        useTerminalSettingsStore.getState().incrementFontSize()
        return
      }
      if (
        e.metaKey &&
        e.shiftKey &&
        (e.key === '-' || e.key === '_' || e.code === 'Minus')
      ) {
        e.preventDefault()
        useTerminalSettingsStore.getState().decrementFontSize()
        return
      }
      // App chrome zoom — does NOT change terminal font settings; terminals
      // counter-scale via CSS so they stay under the Shift shortcuts above.
      const zoomKey = appZoomKey(e)
      if (zoomKey === 'in') {
        e.preventDefault()
        window.__k2Zoom = Math.min(Math.round(((window.__k2Zoom ?? 1) + 0.1) * 10) / 10, 2.0)
        applyK2Zoom()
        return
      }
      if (zoomKey === 'out') {
        e.preventDefault()
        window.__k2Zoom = Math.max(Math.round(((window.__k2Zoom ?? 1) - 0.1) * 10) / 10, 0.5)
        applyK2Zoom()
        return
      }
      if (zoomKey === 'reset') {
        e.preventDefault()
        window.__k2Zoom = 1
        applyK2Zoom()
        return
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [openSettings, toggleCommandPalette, toggleRunningAgents])

  // Refocus last active terminal when clicking dead space (navbar, sidebar padding, etc.)
  // Interactive elements (inputs, textareas, buttons, contenteditable, select) keep their own focus.
  //
  // CRITICAL: also leave focus alone when the user has a live DOM text
  // selection. Message bodies in Tickets / Project chat / FileViewer are
  // plain divs (activeElement stays body). Without this, the capture-phase
  // click handler focuses a terminal on the next rAF and the 200ms poll
  // does the same — both collapse the highlight within a split second.
  // TerminalPane already guards the same way on its own focus path (0.37.11).
  // Home ↔ Agents applies the workspace-switch focus setting (leaving
  // a remote room on Home for Agents left the caret in
  // the parked room).
  useEffect(() => installRoomPageSwitchFocus(), [])
  // Home and Agents each keep their own selected agent.
  useEffect(() => installPageSelectionMemory(), [])

  useEffect(() => {
    const hasLiveTextSelection = (): boolean => {
      const sel = window.getSelection()
      return !!sel && !sel.isCollapsed && (sel.toString().length > 0)
    }

    // Click-drag highlight: until mouseup there is often no range yet.
    // The 200ms poll would focus the terminal and collapse the drag.
    // Double-click already has a range, so it survived. Hold the poll
    // while the primary button is down.
    let primaryPointerDown = false
    const onPointerDownCapture = (e: PointerEvent): void => {
      if (e.button === 0) primaryPointerDown = true
    }
    const onPointerUpCapture = (e: PointerEvent): void => {
      if (e.button === 0) primaryPointerDown = false
    }
    const onBlurClearPointer = (): void => {
      primaryPointerDown = false
    }

    const handleGlobalClick = (e: MouseEvent) => {
      const target = e.target as HTMLElement
      if (!target) return

      // Don't steal focus from interactive elements
      const tag = target.tagName.toLowerCase()
      if (tag === 'input' || tag === 'textarea' || tag === 'select' || tag === 'button') return
      if (target.isContentEditable) return
      if (target.closest('input, textarea, select, button, [contenteditable="true"], [role="textbox"]')) return
      // Thread compose-slot padding is not a textarea; slot mousedown focuses it.
      if (target.closest('[data-testid="agent-session-thread-compose-slot"]')) return
      // Don't steal from elements with tabindex (custom interactive components)
      if (target.tabIndex >= 0 && target.dataset.terminalContainer === undefined) return
      // Opt-in selectable surfaces (Tickets / Project chat / list cards).
      if (target.closest('.selectable-copy, .chat-thread-selectable')) return
      // A focusable viewer whose content (an <img>) isn't: the click target is
      // the child, and focus has to stay on the viewer for its hotkeys.
      if (target.closest('[data-k2-keeps-focus]')) return
      if (roomIsCovered()) return
      // Drag-select just finished: selection exists on mouseup/click.
      if (hasLiveTextSelection()) return

      // Find the last focused terminal container and refocus it
      requestAnimationFrame(() => {
        // Re-check after the browser finalizes the selection range.
        if (hasLiveTextSelection()) return

        const activeEl = document.activeElement as HTMLElement | null
        // If something interactive already grabbed focus, leave it
        if (activeEl && (activeEl.tagName === 'INPUT' || activeEl.tagName === 'TEXTAREA' || activeEl.isContentEditable)) return

        // If a terminal container is already focused (e.g. the
        // user clicked into a specific pane in a split layout),
        // leave it alone. Without this, clicking column 2 in a
        // split would briefly focus it, then the querySelector
        // below would always resolve to column 1 (first match)
        // and steal the focus back.
        if (activeEl && activeEl.dataset && activeEl.dataset.terminalContainer !== undefined) return

        // Honor "auto-select Message agent" — do not yank to the grid.
        if (preferredWorkspaceSwitchFocus() === 'composer') {
          tryFocusPreferredWorkspaceInput()
          return
        }

        // Find the visible terminal container in the active tab
        const terminalContainer = document.querySelector('[data-terminal-container][data-terminal-visible="true"]') as HTMLElement
        if (terminalContainer) {
          terminalContainer.focus()
        }
      })
    }

    // Refocus terminal when nothing has focus (after modal close, Esc, etc.)
    // Polls every 200ms — if activeElement is body or null (nothing focused)
    // and no overlay is open, refocus the terminal.
    //
    // NOTE: the `active !== body` check below is already the
    // split-pane safety net (if a specific pane is focused it's
    // not body/null, so we leave it) — but be explicit about it:
    // never refocus if ANY terminal container currently has
    // focus. Also never refocus over a live text selection.
    const refocusInterval = setInterval(() => {
      const active = document.activeElement as HTMLElement | null
      // Only refocus if nothing meaningful has focus
      if (active && active !== document.body) return
      // Keep ticket/project/file-viewer highlights (activeElement is body
      // while selecting non-focusable DOM text).
      if (hasLiveTextSelection()) return
      if (primaryPointerDown) return
      // Don't refocus if settings is open
      if (useSettingsStore.getState().settingsOpen) return
      // Don't refocus if any overlay is open (command palette, running agents)
      if (useCommandPaletteStore.getState().isOpen) return
      if (useRunningAgentsStore.getState().isOpen) return
      if (roomIsCovered()) return
      // Full-page overlays (Tickets / Projects / Wiki) sit above terminals;
      // stealing focus under them collapses in-overlay text selection.
      // Home is the Agents shell, so its room refocuses the same way.
      if (!isRoomPage(usePageViewStore.getState().page)) return
      // Composer pref: recover the message box, never steal to the grid.
      if (preferredWorkspaceSwitchFocus() === 'composer') {
        tryFocusPreferredWorkspaceInput()
        return
      }
      // Find and focus the visible terminal
      const terminalContainer = document.querySelector('[data-terminal-container][data-terminal-visible="true"]') as HTMLElement
      if (terminalContainer) {
        terminalContainer.focus()
      }
    }, 200)

    document.addEventListener('click', handleGlobalClick, true) // capture phase
    document.addEventListener('pointerdown', onPointerDownCapture, true)
    document.addEventListener('pointerup', onPointerUpCapture, true)
    window.addEventListener('blur', onBlurClearPointer)
    return () => {
      document.removeEventListener('click', handleGlobalClick, true)
      document.removeEventListener('pointerdown', onPointerDownCapture, true)
      document.removeEventListener('pointerup', onPointerUpCapture, true)
      window.removeEventListener('blur', onBlurClearPointer)
      clearInterval(refocusInterval)
    }
  }, [])

  // Listen for menu events from Tauri backend
  useEffect(() => {
    const unlisteners: Array<() => void> = []
    // Async-registration leak guard: `listen()` resolves AFTER this effect
    // may have been torn down (App remounts on host switch via its
    // ConnectionGate key). The old code pushed the unlisten fn into an
    // array the cleanup had ALREADY drained — leaking one live listener
    // per remount, so a single menu event fired N times (an amplifier in
    // the Cmd+Shift+T multi-spawn bug). If we're torn down by the time a
    // listener registers, unlisten it immediately instead of keeping it.
    let torndown = false
    // Unlisten can throw ("listeners[eventId] is undefined") when the
    // Rust-side listener registry was already dropped — a late listen()
    // resolving across a dev full-reload or window teardown. Losing the
    // unlisten there is fine (the registry is gone); losing the whole
    // promise chain to an unhandled rejection is not.
    const safeUnlisten = (fn: () => void) => {
      // The unlisten's failure surfaces ASYNC through the IPC bridge
      // (observed live: unhandled rejection with the throw site inside
      // fn()), so a bare try/catch is not enough — swallow the promise
      // rejection too.
      try {
        void Promise.resolve(fn()).catch(() => {})
      } catch {
        /* listener registry already torn down */
      }
    }
    const track = (fn: () => void) => {
      if (torndown) safeUnlisten(fn)
      else unlisteners.push(fn)
    }
    // Every native menu command below is window-local: menu.rs sends it to
    // the focused window's label only, and each listener here hears only
    // its own window's copy (listenOwnWindow). An untargeted listen() would
    // hear every window's, and ⌘, (or New Tab, ⌘B …) acted in every window.
    import('@tauri-apps/api/event').then(({ listen }) => {
      listenOwnWindow(listen, 'menu:open-settings', () => openSettingsForMode()).then(track)
      listenOwnWindow(listen, 'menu:check-for-updates', () => {
        useSettingsStore.setState({ pendingUpdateCheck: true })
        openSettings('general')
      }).then(track)
      // Send feedback to K2 (PF4): the shell sends it to the window in front
      // only (see listenOwnWindow).
      listenOwnWindow(listen, 'menu:send-feedback', () => {
        openSendFeedback()
      }).then(track)
      // Room-scoped menu items act on the focused room only (MS18); with
      // no focused room they do nothing (MS17).
      listenOwnWindow(listen, 'menu:new-document', () => {
        const room = focusedRoom()
        if (!room) return
        room.tabs.getState().openUntitledDocument(room.cwd())
      }).then(track)
      listenOwnWindow(listen, 'menu:new-tab', () => {
        menuNewTab()
      }).then(track)
      listenOwnWindow(listen, 'menu:launch-agent', async () => {
        const room = focusedRoom()
        if (!room) return
        const cwd = room.cwd()
        const { usePresetsStore: presetsStore } = await import('@/stores/presets')
        const state = presetsStore.getState()
        const defaultPreset = state.presets.find((p: any) => p.enabled)
        if (defaultPreset) {
          state.launchPreset(room.tabs, defaultPreset.id, cwd, 'tab')
        }
      }).then(track)
      listenOwnWindow(listen, 'menu:split-pane', () => {
        const room = focusedRoom()
        if (!room) return
        const tabsState = room.tabs.getState()
        const activeTab = tabsState.tabs.find((t) => t.id === tabsState.activeTabId)
        if (!activeTab) return
        const getLeaf = (t: unknown): string | null => {
          if (!t) return null
          if (typeof t === 'string') return t
          if (typeof t === 'object' && t !== null && 'first' in t) return getLeaf((t as any).first)
          return null
        }
        const firstPaneId = getLeaf(activeTab.mosaicTree)
        if (!firstPaneId) return
        const cwd = room.cwd()
        const newPaneId = crypto.randomUUID()
        tabsState.splitPane(activeTab.id, firstPaneId, newPaneId, { type: 'terminal', terminalId: newPaneId, cwd }, 'column')
      }).then(track)
      listenOwnWindow(listen, 'menu:open-workspace', () => {
        pickWorkspaceFolder().then((path) => {
          if (path) useProjectsStore.getState().addProject(path)
        })
      }).then(track)
      listenOwnWindow(listen, 'menu:close-tab', () => {
        const room = focusedRoom()
        if (!room) return
        const { activeTabId, removeTab } = room.tabs.getState()
        if (activeTabId && !pageOverRoom()) removeTab(activeTabId)
      }).then(track)
      listenOwnWindow(listen, 'menu:command-palette', () => {
        if (!useWindowFocusStore.getState().isFocused) return
        toggleCommandPalette()
      }).then(track)
      // 0.40.31 — the View-menu "Review Queue" item became "Running
      // Agents" (⌘J): the native accelerator consumes the keystroke on
      // macOS, so the menu event is how ⌘J reaches us from the menu path.
      listenOwnWindow(listen, 'menu:running-agents', () => {
        if (!useWindowFocusStore.getState().isFocused) return
        useRunningAgentsStore.getState().toggle()
      }).then(track)
      listenOwnWindow(listen, 'menu:projects', () => {
        useSettingsStore.getState().closeSettings()
        usePageViewStore.getState().setPage('projects')
      }).then(track)
      listenOwnWindow(listen, 'menu:toggle-sidebar', () => {
        if (zenShownNow()) return
        useSidebarStore.getState().toggle()
      }).then(track)
      listenOwnWindow(listen, 'menu:server-switcher', () => {
        if (zenShownNow()) return
        applyCmdL({ focusAddress: focusVisibleBrowserAddress })
      }).then(track)
      listenOwnWindow(listen, 'menu:focus-window', () => {
        if (zenShownNow()) return
        // Home M4 (MS57/MS67): the Focus window looks the project up on
        // THIS computer's daemon. It acts on the focused room, and only
        // when that room may run this computer's commands.
        const room = focusedRoom()
        if (!room || !room.localCommands) return
        const projectId = room.activeProjectId()
        if (projectId) {
          import('@tauri-apps/api/core').then(({ invoke }) => {
            invoke('projects_open_focus_window', { projectId }).catch((e) => console.warn('[app]', e))
          })
        }
      }).then(track)
      // 0.37.9 — there's no `menu:start-dictation` listener.
      // The Edit submenu's title "Edit" makes macOS auto-inject the
      // native `Start Dictation…` item itself (bound to the
      // `startDictation:` selector); adding our own custom item
      // would suppress that auto-inject. The system shortcut
      // (Fn-Fn or Globe) fires `startDictation:` against the first
      // responder, which is the focused shadow textarea inside the
      // active terminal pane. See PRD: .k2/prds/voice-dictation.md.
      // Menu zoom — same CSS path as Cmd+=/- (not native WKWebView zoom,
      // which would also scale terminal cells and fight the terminal-font
      // shortcuts).
      listenOwnWindow(listen, 'app:zoom-in', () => {
        window.__k2Zoom = Math.min(Math.round(((window.__k2Zoom ?? 1) + 0.1) * 10) / 10, 2.0)
        applyK2Zoom()
      }).then(track)
      listenOwnWindow(listen, 'app:zoom-out', () => {
        window.__k2Zoom = Math.max(Math.round(((window.__k2Zoom ?? 1) - 0.1) * 10) / 10, 0.5)
        applyK2Zoom()
      }).then(track)
      listenOwnWindow(listen, 'app:zoom-reset', () => {
        window.__k2Zoom = 1
        applyK2Zoom()
      }).then(track)
    })
    return () => {
      torndown = true
      unlisteners.forEach(safeUnlisten)
    }
  }, [openSettings, toggleCommandPalette])

  // In focus mode, set the active project to the focused project on mount
  useEffect(() => {
    if (focusProjectId && projects.length > 0 && !focusInitialized) {
      const focusProject = projects.find((p) => p.id === focusProjectId)
      if (focusProject) {
        setActiveProject(focusProject.id)
        setFocusInitialized(true)
      }
    }
  }, [focusProjectId, projects, focusInitialized, setActiveProject])

  const [showQuitDialog, setShowQuitDialog] = useState(false)
  const [quitAgents, setQuitAgents] = useState<ActiveAgent[]>([])

  // Agent polling is always on — agentic systems are no longer optional.
  useEffect(() => {
    startAgentPolling()
    return () => { stopAgentPolling() }
  }, [])

  // Check for updates on launch and every 3 hours
  useUpdateChecker()

  // Shape A remote-update driver: when a remote Owner/Admin triggers an
  // update of THIS bundled-app host, the local daemon emits
  // `app:update-trigger`; drive the app's own Tauri updater + relay phases
  // back to the local daemon. No-op on hosts that never receive the event.
  useAppUpdateTrigger()

  // Sync state across all windows (main, focus, new)
  useWindowSync()

  // macOS close-button dot — only lights up for unsaved file edits.
  //
  // Used to also signal "active agents" / "working panes", but the
  // post-daemon architecture makes that misleading: agents and PTY
  // sessions live in k2-daemon and keep running across Tauri
  // window closes. Reopening the app reconnects to whatever was
  // already in flight. Closing isn't destructive for sessions, so
  // there's nothing to warn about.
  //
  // Dirty tabs are different — those are in-memory edits the user
  // (or the AI) made to a file but haven't saved. Those WOULD be
  // lost on close, so the dot still surfaces here.
  const hasDirtyTabs = useTabsStore((s) => s.tabs.some((t) => t.isDirty))
  useEffect(() => {
    invoke('set_document_edited', { edited: hasDirtyTabs }).catch(() => {})
  }, [hasDirtyTabs])

  // Check for unmigrated Cursor IDE conversations
  useCursorMigrationCheck()

  // Save all workspaces (active + background) to DB
  const saveAllWorkspaces = async (): Promise<void> => {
    const tabsStore = useTabsStore.getState()
    const projectsStore = useProjectsStore.getState()
    const activeKey = projectsStore.activeProjectId && projectsStore.activeWorkspaceId
      ? `${projectsStore.activeProjectId}:${projectsStore.activeWorkspaceId}`
      : null
    if (activeKey) {
      await tabsStore.serializeAllWorkspaces(activeKey)
    }
  }

  // Force quit (bypasses agent check)
  const forceQuit = async (): Promise<void> => {
    setShowQuitDialog(false)
    // Auto-stop timer silently
    const timerState = useTimerStore.getState()
    if (timerState.status !== 'idle') {
      await timerState.stopTimerSilently()
    }
    const tabsStore = useTabsStore.getState()
    await tabsStore.detectAndSaveSessionIds()
    await saveAllWorkspaces()
    const { getCurrentWindow } = await import('@tauri-apps/api/window')
    getCurrentWindow().destroy()
  }

  // Before app close: check for active agents, save layout
  useEffect(() => {
    const handleBeforeUnload = (): void => {
      // Auto-stop timer silently on close (no memo prompt)
      const timerState = useTimerStore.getState()
      if (timerState.status !== 'idle') {
        timerState.stopTimerSilently()
      }
      // Best-effort sync save (beforeunload can't await)
      const tabsStore = useTabsStore.getState()
      const projectsStore = useProjectsStore.getState()
      const activeKey = projectsStore.activeProjectId && projectsStore.activeWorkspaceId
        ? `${projectsStore.activeProjectId}:${projectsStore.activeWorkspaceId}`
        : null
      if (activeKey) {
        tabsStore.saveLayoutForWorkspace(projectsStore.activeProjectId!, projectsStore.activeWorkspaceId!)
      }
    }

    window.addEventListener('beforeunload', handleBeforeUnload)

    let unlisten: (() => void) | undefined
    let unlistenBoardQuit: (() => void) | undefined
    import('@tauri-apps/api/event').then(({ listen }) => {
      // Quit K2 while a board file holds an edit that isn't saved: the shell asks here instead of exiting.
      listen('board-file:quit-requested', async () => {
        if (await askBeforeBoardFileLoss('quit')) await invoke('board_file_quit_now')
      }).then((fn) => { unlistenBoardQuit = fn }).catch((e) => console.warn('[app]', e))
      listen('tauri://close-requested', async (event) => {
        // Always prevent default so we can save before closing
        ;(event as any).preventDefault?.()

        // A board file's edit that isn't in the file yet: closing asks first.
        if (!(await askBeforeBoardFileLoss('quit'))) return

        // Auto-stop timer silently before closing
        const timerState = useTimerStore.getState()
        if (timerState.status !== 'idle') {
          await timerState.stopTimerSilently()
        }

        // Check for active agents
        await useActiveAgentsStore.getState().pollOnce()
        const agents = useActiveAgentsStore.getState().getActiveAgentsList()

        if (agents.length > 0) {
          setQuitAgents(agents)
          setShowQuitDialog(true)
          return
        }

        // No agents — save all workspaces (active + background) with session IDs, then close
        const tabsStore = useTabsStore.getState()
        await tabsStore.detectAndSaveSessionIds()
        await saveAllWorkspaces()
        const { getCurrentWindow } = await import('@tauri-apps/api/window')
        getCurrentWindow().destroy()
      }).then((fn) => { unlisten = fn }).catch((e) => console.warn('[app]', e))
    })

    return () => {
      window.removeEventListener('beforeunload', handleBeforeUnload)
      unlisten?.()
      unlistenBoardQuit?.()
    }
  }, [])

  const effectiveProjectId = focusProjectId ?? activeProjectId
  const activeProject = projects.find((p) => p.id === effectiveProjectId)
  const activeWorkspace = activeProject?.workspaces?.find((w) => w.id === activeWorkspaceId)
  const cwd = activeWorkspace?.worktreePath ?? activeProject?.path ?? '~'

  // 0.37.11 A9 Phase 4c — track this window's OS focus.
  // `TerminalPane.sendResize` reads from `useWindowFocusStore` to
  // refuse resize emits while the window is blurred so two
  // windows viewing the same workspace don't fight over the PTY's
  // grid size. On focus-gain, the pane re-emits its current size.
  useEffect(() => {
    const win = getCurrentTauriWindow()
    let unlistenFocus: (() => void) | null = null
    let unlistenBlur: (() => void) | null = null
    win.isFocused()
      .then((focused) => useWindowFocusStore.getState().setFocused(focused))
      .catch(() => { /* default true is fine */ })
    win.listen('tauri://focus', () => {
      useWindowFocusStore.getState().setFocused(true)
    })
      .then((fn) => { unlistenFocus = fn })
      .catch((err) => console.warn('[window-focus] focus listen failed:', err))
    win.listen('tauri://blur', () => {
      useWindowFocusStore.getState().setFocused(false)
    })
      .then((fn) => { unlistenBlur = fn })
      .catch((err) => console.warn('[window-focus] blur listen failed:', err))
    return () => {
      if (unlistenFocus) unlistenFocus()
      if (unlistenBlur) unlistenBlur()
    }
  }, [])

  // Wait for stores to initialize. Never paint an empty bg shell —
  // that's the 0.40.105 post-update black screen (settings_get 503
  // migrating, loaded stays false until reload).
  if (!settingsLoaded) {
    return <BootSplash />
  }

  // Workspace shell stays MOUNTED while Settings is open (display:none).
  // Previously Settings early-returned and unmounted every TerminalPane,
  // so WebGL text-weight / live style knobs could not paint on-demand and
  // felt like they "didn't stick" after leaving Settings (full remount).
  // Settings is a full-viewport overlay on top; terminals keep their
  // WebGL contexts and re-paint when style-store.textGamma changes.
  return (
    <PageLiveContext.Provider value={primaryRoomPageLive(page, homeRoomShown, zenShown)}>
      {/* The retainer portals the primary room's pinned chats (room code). */}
      <RoomProvider room={primaryRoom()}>
        <PinnedChatRetainer />
      </RoomProvider>

      {/* Focus mode: workspace header above sidebar tabs, no primary sidebar */}
      {callWindow ? (
        <div className="h-full w-full" inert={pageOver} style={settingsOpen ? { display: 'none' } : undefined}>
          <CallWindow />
        </div>
      ) : ticketWindowId ? (
        <div className="h-full w-full" inert={pageOver} style={settingsOpen ? { display: 'none' } : undefined}>
          <TicketWindow ticketId={ticketWindowId} />
        </div>
      ) : focusProjectId ? (
        <div
          className="h-full w-full"
          inert={pageOver}
          style={settingsOpen ? { display: 'none' } : undefined}
          aria-hidden={settingsOpen || undefined}
        >
          <FocusModeContent activeProject={activeProject} cwd={cwd} />
        </div>
      ) : (
        <div
          className="h-full w-full"
          inert={pageOver}
          style={settingsOpen || zenShown ? { display: 'none' } : undefined}
          aria-hidden={settingsOpen || zenShown || undefined}
          data-zen-parked={zenShown ? '' : undefined}
        >
          {/* Agents and Home share this one shell (Home = Home roster in
              the sidebar; same top bar, drawers, and room). */}
          <AgentsShell activeProject={activeProject} activeWorkspace={activeWorkspace} cwd={cwd} />
        </div>
      )}

      {/* Settings overlay — covers the (still-mounted) workspace */}
      {settingsOpen && (
        <div
          className="fixed inset-0 flex h-full w-full flex-col overflow-hidden bg-[var(--color-bg-canvas)] p-[var(--inset-window)]"
          style={{ zIndex: SETTINGS_OVERLAY_Z }}
        >
          {/* Settings renders its OWN top-bar (same left cluster as
              other pages: K2 + server picker + ⚙/Agents/Projects/Tickets). */}
          <div className="flex-1 min-h-0">
            <Settings />
          </div>
        </div>
      )}

      <GitInitDialog />
      <AddWorkspaceDialog />
      <RemoteFolderPicker />
      <RemoveWorkspaceDialog />
      <RenameAgentDialog />
      <AddToHomeDialog />
      <CloneToDialog />
      <MergeDialog />
      <CommandPalette />
      {!settingsOpen && <RunningAgentsPanel />}
      {!settingsOpen && page === 'home' && <HomeShellEffects />}
      {/* Kept pages: mounted from their first visit and never unmounted by
          Settings (it sits above them). Hidden and quiet while Settings is
          open, they come back as they were (KeptPageContext). */}
      <FeedbackPage />
      <ProjectsPage />
      <WikiPage />
      {!settingsOpen && <OrgChartPage />}
      {/* OA5 (prd-ocmail-admin-in-k2-v1): the mail reader page. */}
      {!settingsOpen && <MailPage />}
      <ContextMenu />
      <ConfirmDialog />
      {/* Send feedback to K2: one dialog per window, opened by the top-bar
          button or a menu (prd-k2-product-feedback-v1 PF3–PF5). */}
      <SendFeedbackHost />
      {/* button-only while Settings is open so General → "Read what's new"
          still works; full modal elsewhere. */}
      <WhatsNewModal mode={settingsOpen ? 'button-only' : undefined} />
      {/* 0.46.0: ask the local owner once which login is theirs. */}
      <OwnerAccountPrompt />
      {/* "Get this server ready for Apps": the owners' card (the daemon says when). */}
      <AppsReadyOffer />
      {/* The K5 bridge's sheet (brand k2 desktop only): "K2 is becoming K5"
          and the handover's steps. */}
      {K5BridgeHostLazy ? (
        <Suspense fallback={null}>
          <K5BridgeHostLazy />
        </Suspense>
      ) : null}
      {/* May agents report problems: the setup row's card, Settings' Choose
          now, and the one-time offer on a server already in use. */}
      <AgentReportsHost />
      {/* Kessel at first run: opened by the sign-in offer or the setup checklist. */}
      <KesselSheet />
      {/* Before a Claude sign-in ends: the owners' pop-up (the daemon says which). */}
      <LlmSignInWarning />
      {/* Create an agent from a template: opened from the sidebar's add menu. */}
      <CreateAgentSheet />
      <MemoryWatcher />
      <UnsavedChangesModalHost />
      <PresenceConfirmHost />
      <HeartbeatScheduleDialog />
      {/* A call's video: its stage, and full screen. */}
      <CallLayer />
      <Toast />
      {/* Opened from a private site's "Sign in" (`?open=<site>`): offer it. */}
      <OpenPrivateSitePrompt />
      <TransferProgress />
      <MemoDialog />
      {/* A guided tour started in this window: its dim, ring and callout,
          above everything else. */}
      <TourLayer />
      {showQuitDialog && (
        <AgentCloseDialog
          agents={quitAgents}
          mode="app"
          onConfirm={forceQuit}
          onCancel={() => setShowQuitDialog(false)}
        />
      )}
    </PageLiveContext.Provider>
  )
}
