import { useMemo, useCallback, useState, useEffect, useRef } from 'react'
import { showTitleIfCutOff } from '@/lib/cut-off-title'
import { useProjectsStore } from '@/stores/projects'
import { useTabsStore } from '@/stores/tabs'
import { useActiveStore } from '@/stores/active'
import { activityStore, isLiveDisplay, workspaceDisplay } from '@/stores/activity'
import { AgentStatusCluster } from '@/components/AgentStatus/AgentStatusCluster'
import { useAgentStatus } from '@/components/AgentStatus/useAgentStatus'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useTerminalSettingsStore } from '@/stores/terminal-settings'
import { useSettingsStore, clampActiveWindowHours } from '@/stores/settings'
import { emit } from '@tauri-apps/api/event'
// Plan B — project mutations are host-aware daemon data: route through
// the `/cli/projects/*` HTTP layer. `projects_update` re-emits
// `sync:projects` for cross-window refresh; `touch-interaction-clear`
// emitted no sync.
import { daemonCliPost } from '@/lib/daemon-cli'
// #672 — capability gate: when the daemon owns Active (canonical-active)
// the bar reads the canonical mirror; otherwise it falls back to the thin
// local Active-window derivation (display only).
import { serverSupports, useServerSupports } from '@/lib/server-capabilities'
// #625 — clear the local-ID-keyed Active Bar memory on a host switch.
import { onActiveHostChange } from '@/stores/connect-host'
import { showContextMenu } from '@/lib/context-menu'
import ProjectAvatar from './ProjectAvatar'
import { ShortcutRangeHint } from './ShortcutRangeHint'
import { NAV_SECTION_HOVER_CLASS, NavCountTag, NavSectionChevron, NavSectionLabel } from './NavSection'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { primaryScope } from '@/kessel/server-scope'
import { RowDropLine, reorderedZoneIds, useRowDragReorder } from './row-drag-reorder'
import { ACTIVE_ROW_TEXT_INSET, keyboardMoveGap, movedAnnouncement } from './active-pins-reorder'

const TWENTY_FOUR_HOURS = 24 * 60 * 60

/**
 * P1.C — Active-Bar rule 2 predicate, extracted so it's unit-testable and
 * reads the user-configured window. `lastInteractionAt` and `nowSecs` are
 * unix SECONDS (matching the rest of this module); `windowHours` is the
 * configured tenure (default 24, min 1). Returns true while the workspace
 * is still inside its post-interaction Active window.
 */
export function isWithinActiveWindow(
  lastInteractionAt: number | null | undefined,
  nowSecs: number,
  windowHours: number,
): boolean {
  if (!lastInteractionAt) return false
  const windowSecs = clampActiveWindowHours(windowHours) * 60 * 60
  return nowSecs - lastInteractionAt < windowSecs
}

/**
 * EKG (heartbeat) badge predicate for the Active-bar indicator.
 *
 * CONFIG-FLAG semantics (user decision 2026-06-06): the EKG icon means
 * "this workspace has at least one enabled heartbeat" — i.e. it CAN run
 * on its own — NOT "it is self-driving right this second." It's a static
 * capability flag, persistent for as long as a heartbeat is enabled,
 * shown on any Active item. It deliberately does NOT depend on the Active
 * window or on whether a heartbeat recently fired, and it COEXISTS with
 * the braille spinner (EKG = configured to self-drive; spinner = working
 * now). `heartbeatEnabled` is the live aggregate from projects/list (any
 * enabled, non-archived heartbeat).
 *
 * Pure + exported so it's unit-testable without mounting the component.
 */
export function hasEnabledHeartbeat(heartbeatEnabled: number): boolean {
  return heartbeatEnabled !== 0
}

/**
 * Context for whether an Active-bar row offers a working Dismiss action.
 * Live PTY / focused-running-agent / heartbeat are status, not a lock.
 */
export interface ActiveBarDismissContext {
  /** This row is the currently focused (foreground) workspace. */
  isFocused: boolean
  /** The daemon's rollup for this workspace is not idle (S5, A35). */
  agentRunning: boolean
  /** Workspace has ≥1 enabled heartbeat (EKG). */
  heartbeatEnabled: boolean
}

/**
 * Dismiss is always available. A running agent on the focused tile used
 * to replace it with "Dismiss (agent running)"; heartbeat used to mean
 * "cannot dismiss" on the daemon side. Neither is a UI lock
 * (prd-active-window-wake-and-reap-v1 §3.6). Background tiles already
 * dismissed. Membership is the canonical window/pin Active set; the
 * green square is live-session presence, not extra membership.
 */
export function isActiveBarDismissEnabled(_ctx: ActiveBarDismissContext): boolean {
  return true
}

/**
 * In-memory map of project IDs → unix-second timestamp at which they
 * were first observed in the Active bar. Prevents flicker during
 * workspace switches when background/DB state is temporarily
 * inconsistent (rule 5 in `useActiveBarItems`).
 *
 * Each entry has a 24h TTL — older entries are pruned by the same
 * filter pass that reads them, plus a periodic pass on the 60s
 * `tick`. Without the TTL, rule 5 would override every other
 * dismiss path (explicit dismiss, 24h interaction expiry on rule 2)
 * because once a project enters memory it never leaves.
 *
 * Cleared by:
 *   - Explicit dismiss (`Dismiss` context-menu item) → immediate `delete`.
 *   - 24h elapsed since the entry was added → pruned on next read /
 *     periodic tick.
 *   - "Remove from Active Bar" (manual-active toggle off) →
 *     immediate `delete`.
 */
const _activeBarMemory = new Map<string, number>()

function pruneExpiredActiveBarMemory(now: number): void {
  for (const [id, addedAt] of _activeBarMemory) {
    if (now - addedAt >= TWENTY_FOUR_HOURS) {
      _activeBarMemory.delete(id)
    }
  }
}

/**
 * Set of project IDs the user has explicitly dismissed in this
 * session. Used to override the auto-include rules (currently-active
 * workspace, has-background-workspaces, in-memory) so an explicit
 * Dismiss action always takes effect immediately — even when the
 * dismissed project happens to be the workspace the user is
 * currently viewing.
 *
 * Without this, dismissing the active workspace was a no-op
 * visually: DB cleared, _activeBarMemory cleared, but rule 3
 * (`p.id === activeProjectId`) re-added the project on the next
 * render. The user only saw the dismiss after reloading the
 * Tauri page (which reset the in-memory active project id).
 *
 * Cleared by:
 *   - User navigates to a different workspace (the dismiss is
 *     "complete" once they've moved on; coming back re-engages
 *     normal rules).
 *   - Manual re-add ("Keep in Active Bar" sets manuallyActive=1).
 *   - The TTL matches `_activeBarMemory` (24h) for safety, even
 *     though navigation usually clears it well before then.
 */
const _dismissedProjects = new Map<string, number>()

function pruneExpiredDismissedProjects(now: number): void {
  for (const [id, dismissedAt] of _dismissedProjects) {
    if (now - dismissedAt >= TWENTY_FOUR_HOURS) {
      _dismissedProjects.delete(id)
    }
  }
}

/**
 * #625 — clear the Active Bar's local-ID-keyed session memory.
 *
 * `_activeBarMemory` and `_dismissedProjects` are module-level Maps keyed
 * by LOCAL project IDs. As module singletons they survive the
 * `<App key={hostKey}>` remount on a host switch, so after connecting to a
 * REMOTE daemon rule 5 (`_activeBarMemory.has(p.id)`) and the dismiss gate
 * would still reference the previous host's project IDs. Reset both on a
 * real host CHANGE. Exported so a focused test can drive it directly.
 */
export function __resetActiveBarMemoryForHostSwitch(): void {
  _activeBarMemory.clear()
  _dismissedProjects.clear()
}

// Fires only on a real active-host change (never the initial 'local'),
// AFTER `activeHost` has flipped. connect-host.ts imports nothing
// app-side, so this subscription introduces no import cycle.
onActiveHostChange(() => {
  __resetActiveBarMemoryForHostSwitch()
})

/** Test-only inspection of the Active Bar memory maps (#625). */
export function __activeBarMemoryForTests(): {
  memory: Map<string, number>
  dismissed: Map<string, number>
} {
  return { memory: _activeBarMemory, dismissed: _dismissedProjects }
}

/** Compute which projects appear in the Active Bar */
export function useActiveBarItems(): ProjectWithWorkspaces[] {
  const projects = useProjectsStore((s) => s.projects)
  const activeProjectId = useProjectsStore((s) => s.activeProjectId)
  const backgroundWorkspaces = useTabsStore((s) => s.backgroundWorkspaces)
  const activeWindowHours = useSettingsStore((s) => s.activeWindowHours)
  // #672 — PRIMARY path: the canonical daemon-owned Active set, mirrored
  // 1:1 into useActiveStore (snapshot + active_changed deltas). When the
  // active host supports `canonical-active` the bar's membership comes
  // straight from this set (union of all clients' activity, daemon-owned).
  const canonicalActive = useServerSupports('canonical-active')
  const canonicalActiveIds = useActiveStore((s) => s.activeProjectIds)

  // Refresh the 24h check periodically (every 60s) — FALLBACK-path cadence
  // only (the canonical path re-renders on store deltas). Harmless when
  // canonical.
  const [tick, setTick] = useState(0)
  useEffect(() => {
    const interval = setInterval(() => setTick((t) => t + 1), 60000)
    return () => clearInterval(interval)
  }, [])

  // Track the previous activeProjectId so we can detect "navigated
  // away from a dismissed project" → clear that project's dismissed
  // bit so a future return re-engages normal rules. Without this
  // ref, simply checking `if (activeProjectId)` on each render would
  // clear the dismissed entry on the very next render after dismiss
  // (the dismissed project IS still active right then), defeating
  // the dismiss visually.
  const prevActiveProjectIdRef = useRef<string | null>(null)
  useEffect(() => {
    const prev = prevActiveProjectIdRef.current
    if (prev && prev !== activeProjectId && _dismissedProjects.has(prev)) {
      _dismissedProjects.delete(prev)
    }
    prevActiveProjectIdRef.current = activeProjectId
  }, [activeProjectId])

  // #672 — the renderer age-out sweep is GONE. The daemon owns the
  // grace-reap now (daemon-canonical-active.md §4.5). The renderer is a
  // pure consumer of the canonical Active mirror and never closes a v2
  // session for age-out/dismiss.

  return useMemo(() => {
    const now = Math.floor(Date.now() / 1000)

    // ── PRIMARY path (#672): canonical daemon-owned Active ──────────────
    // Membership IS the daemon's set. No local derivation, no window math,
    // no _activeBarMemory / _dismissedProjects heuristics — those existed
    // to paper over the renderer-derived set; the daemon's set is exact.
    if (canonicalActive) {
      // Window/pin only. Live PTY is the green square on the tile
      // (`hasLiveSession`), never extra membership.
      const result = projects.filter((p) => canonicalActiveIds.has(p.id))
      return sortPinnedFirst(result)
    }

    // ── FALLBACK path: un-updated remote daemon (no canonical-active) ────
    // Keep the thin local Active-window derivation so the bar still works
    // against a daemon that doesn't push the canonical mirror. DISPLAY
    // only — the new routes are not called in this mode.

    // Prune both TTL maps before reading. Guarantees explicit-dismiss
    // and 24h-auto-dismiss invariants hold without a separate
    // background sweep.
    pruneExpiredActiveBarMemory(now)
    pruneExpiredDismissedProjects(now)

    // (Dismissed-bit cleanup on activeProjectId change is handled in
    // the prevActiveProjectIdRef effect above. Doing it inline here
    // would clear the dismiss on the very next render after the
    // user dismissed the currently-active project.)

    const result = projects.filter((p) => {
      // 0.37.13 — pinned + agent-mode workspaces are no longer
      // filtered out of Active. They show in both their own
      // section (Agents & Pinned at the top) AND in Active if
      // they meet the activity criteria below. This makes the
      // 1-0 keyboard shortcuts work on the actual workspaces the
      // user is using right now, not just the unpinned ones.

      // 1. Manually active — always included (explicit user signal,
      // wins over a stale dismiss).
      if (p.manuallyActive) return true

      // 2. Recently interacted (within the configurable Active window,
      // set when agent message sent / workspace activated). Also an
      // explicit user signal — wins over dismiss.
      if (isWithinActiveWindow(p.lastInteractionAt, now, activeWindowHours)) return true

      // Explicit dismiss in this session overrides the auto-include
      // rules below. Without this gate, dismissing the workspace the
      // user is currently viewing was a no-op visually — rule 3
      // re-added the project before the next render painted. The
      // dismissed-bit clears when the user navigates away (above)
      // or after 24h.
      if (_dismissedProjects.has(p.id)) return false

      // 3. Is the currently-active workspace. The user is looking at
      // it right now; surfacing it in Active gives them an obvious
      // landing spot when they navigate away and come back. Pre-A
      // this rule additionally required an agent to be working, which
      // meant v2 tabs whose agent-detection
      // hadn't lit up yet would never enter the bar — and once the
      // user navigated away they'd lose any "I was just here" trail.
      // Always-include-when-active matches the legacy Tauri behavior
      // users expect from iTerm-style tabbed shells.
      if (p.id === activeProjectId) return true

      // 4. Has background workspaces (stashed terminals)
      const hasBackground = Object.keys(backgroundWorkspaces).some(
        (key) => key.startsWith(`${p.id}:`)
      )
      if (hasBackground) return true

      // 5. Was previously in the active bar within the last 24h
      // (memory — prevents flicker during workspace switches). The
      // map's TTL is honored by the prune above; entries older than
      // 24h are gone before this read fires.
      if (_activeBarMemory.has(p.id)) return true

      return false
    })

    // Remember items that just entered the active bar. Stamp `now`
    // only on first add — re-adding an existing entry doesn't reset
    // its 24h timer (otherwise an always-on workspace could never
    // fall out of memory by being constantly re-observed). The 24h
    // is from FIRST appearance, not most-recent-render.
    for (const p of result) {
      if (!_activeBarMemory.has(p.id)) {
        _activeBarMemory.set(p.id, now)
      }
    }

    return sortPinnedFirst(result)
  }, [projects, activeProjectId, backgroundWorkspaces, tick, activeWindowHours, canonicalActive, canonicalActiveIds])
}

/** Stable partition: manually-pinned (Active-pinned) workspaces float to the
 *  top, everything else keeps its existing order. The renderer draws a single
 *  separator at the pinned↔rest boundary so the pinned group reads apart
 *  without needing a per-item icon. Applied to BOTH the hook and the
 *  keyboard-shortcut variant so Cmd/⌥⌘ 1-9 follow the visible order. */
function sortPinnedFirst(items: ProjectWithWorkspaces[]): ProjectWithWorkspaces[] {
  const pinned = items.filter((p) => p.manuallyActive)
  if (pinned.length === 0 || pinned.length === items.length) return items
  return [...pinned, ...items.filter((p) => !p.manuallyActive)]
}

/** Exported for tests. */
export function ActiveBarItem({
  project,
  index,
  isCurrentProject,
  onClick,
  onContextMenu,
  onKeyDown,
}: {
  project: ProjectWithWorkspaces
  index: number
  isCurrentProject: boolean
  onClick: () => void
  onContextMenu: (e: React.MouseEvent) => void
  /** Kept rows only: Option+↑/↓ moves the row. */
  onKeyDown?: (e: React.KeyboardEvent) => void
}): React.JSX.Element {
  // plan-agent-status-unify-v1 S3: the same cluster as the nav rows —
  // working | heartbeat | status-or-live | number. Live / reaped is the
  // daemon's rollup `live` (D1), else (an older daemon) the renderer's
  // live-session set; "not viewed" is this client's (RL11).
  const view = useAgentStatus(primaryScope(), {
    projectId: project.id,
    path: project.path,
    heartbeatEnabled: hasEnabledHeartbeat(project.heartbeatEnabled),
  })

  return (
    <button
      onClick={onClick}
      onContextMenu={onContextMenu}
      onKeyDown={onKeyDown}
      data-active-row={project.id}
      // A kept row is its own drag handle (the shared gesture skips buttons
      // that aren't marked).
      data-row-drag-handle={onKeyDown ? '' : undefined}
      className={`no-drag w-full flex items-center gap-2 px-2 py-1 text-left transition-colors cursor-pointer select-none ${
        isCurrentProject
          ? 'bg-white/[0.08] text-[var(--color-text-primary)]'
          : 'text-[var(--color-text-secondary)] hover:bg-white/[0.04] hover:text-[var(--color-text-primary)]'
      }`}
    >
      <ProjectAvatar
        projectPath={project.path}
        projectName={project.name}
        projectColor={project.color}
        projectId={project.id}
        iconUrl={project.iconUrl}
        size={18}
      />
      {/* The full name on hover when it is cut off, tips on or off. */}
      <span className="text-[11px] truncate flex-1" onMouseEnter={showTitleIfCutOff}>{project.name}</span>
      <AgentStatusCluster view={view} index={index} />
    </button>
  )
}

export default function ActiveBar(): React.JSX.Element | null {
  const items = useActiveBarItems()
  const activeProjectId = useProjectsStore((s) => s.activeProjectId)
  const setActiveWorkspace = useProjectsStore((s) => s.setActiveWorkspace)
  const setManuallyActive = useProjectsStore((s) => s.setManuallyActive)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const setActiveFocusGroup = useFocusGroupsStore((s) => s.setActiveFocusGroup)
  const shortcutLayout = useTerminalSettingsStore((s) => s.shortcutLayout)

  const handleClick = useCallback((project: ProjectWithWorkspaces) => {
    const firstWs = project.workspaces[0]
    if (!firstWs) return

    // Switch focus group if needed — WITHOUT its auto-activation:
    // we activate the clicked project explicitly below. The nested
    // activation made this a double workspace switch whose racing
    // pinned-tab resolutions rendered the wrong session (#9/#27
    // family, Active-bar variant).
    if (focusGroupsEnabled && project.focusGroupId) {
      setActiveFocusGroup(project.focusGroupId, { autoActivate: false })
    }

    setActiveWorkspace(project.id, firstWs.id)
  }, [focusGroupsEnabled, setActiveFocusGroup, setActiveWorkspace])

  const handleContextMenu = useCallback(async (e: React.MouseEvent, project: ProjectWithWorkspaces) => {
    e.preventDefault()

    const dismissEnabled = isActiveBarDismissEnabled({
      isFocused: project.id === activeProjectId,
      // A35: the daemon's rollup, not the polled agents map.
      agentRunning:
        project.id === activeProjectId &&
        isLiveDisplay(workspaceDisplay(activityStore(primaryScope()).getState(), { projectId: project.id, path: project.path })),
      heartbeatEnabled: hasEnabledHeartbeat(project.heartbeatEnabled),
    })

    const menuItems: Array<{ id: string; label: string; type?: string }> = []

    if (project.manuallyActive) {
      menuItems.push({ id: 'remove-permanent', label: 'Remove from Active Bar' })
    } else {
      menuItems.push({ id: 'add-active', label: 'Keep in Active Bar' })
    }

    menuItems.push({ id: 'sep', label: '', type: 'separator' })

    if (dismissEnabled) {
      menuItems.push({ id: 'dismiss', label: 'Dismiss' })
    } else {
      menuItems.push({ id: 'dismiss-blocked', label: 'Dismiss (agent running)' })
    }

    const clickedId = await showContextMenu(menuItems)
    if (clickedId === 'remove-permanent') {
      _activeBarMemory.delete(project.id)
      _dismissedProjects.delete(project.id)
      await setManuallyActive(project.id, false)
    } else if (clickedId === 'add-active') {
      // "Keep in Active Bar" is an explicit re-add — clears any
      // stale dismiss state so the manual flag wins immediately.
      // #672 — `setManuallyActive` routes through POST projects/pin on a
      // canonical-active daemon (which keeps it Active + spares it from the
      // daemon reaper); the legacy projects/update write otherwise. The
      // renderer no longer cancels a local reap — there is none.
      _dismissedProjects.delete(project.id)
      await setManuallyActive(project.id, true)
    } else if (clickedId === 'dismiss' && dismissEnabled) {
      // #672 — explicit remove-from-Active. On a canonical-active daemon,
      // POST projects/dismiss: the daemon clears manually_active, marks the
      // chat eligible for the grace-reap NOW (no window wait), and emits the
      // active_changed delta — the mirror updates and the daemon reaps the
      // PTY server-side. The renderer NO LONGER closes the v2 session.
      const now = Math.floor(Date.now() / 1000)
      _activeBarMemory.delete(project.id)
      _dismissedProjects.set(project.id, now)
      if (serverSupports('canonical-active')) {
        // Optimistic echo so the bar drops it immediately; the daemon's
        // delta reconciles.
        useActiveStore.getState().echoInactive(project.id)
        await daemonCliPost(primaryScope(), 'projects/dismiss', { projectId: project.id }).catch((e) => console.warn('[active-bar] dismiss failed:', e))
      } else {
        // Fallback (un-updated daemon): legacy unpin + clear-interaction so
        // the local-derivation bar drops it. No reap happens against an old
        // daemon (the renderer reaper is gone) — accepted transitional
        // degradation per the PRD.
        await daemonCliPost(primaryScope(), 'projects/update', { id: project.id, manuallyActive: 0 })
        void emit('sync:projects').catch(() => {})
        await daemonCliPost(primaryScope(), 'projects/touch-interaction-clear', { id: project.id }).catch((e) => console.warn('[active-bar]', e))
      }
      // Clear background workspaces for this project (stashed terminals keep it visible)
      const tabsStore = useTabsStore.getState()
      for (const key of Object.keys(tabsStore.backgroundWorkspaces)) {
        if (key.startsWith(`${project.id}:`)) {
          tabsStore.clearBackgroundWorkspace(key)
        }
      }
      await useProjectsStore.getState().fetchProjects()
    }
  }, [activeProjectId, setManuallyActive])

  const [collapsed, setCollapsed] = useState(false)

  // Boundary index for the pinned↔rest separator. Items are already sorted
  // pinned-first by sortPinnedFirst, so this is just the pinned count.
  const pinnedCount = items.filter((p) => p.manuallyActive).length
  const pinned = items.slice(0, pinnedCount)
  const rest = items.slice(pinnedCount)

  // ── Reordering the kept agents (their order is the shortcut order) ──
  // The shared drag gesture and drop line; a move writes the canonical
  // workspace order, where the kept agents swap slots among themselves.
  const reorderProjects = useProjectsStore((s) => s.reorderProjects)
  const pinDrag = useRowDragReorder<'pins'>()
  const startPinDrag = pinDrag.onRowMouseDown
  const barRef = useRef<HTMLDivElement>(null)
  const pinsRef = useRef<HTMLDivElement>(null)
  // The kept rows as painted, read at drop time (the closure is from mousedown).
  const pinIdsRef = useRef<string[]>([])
  pinIdsRef.current = pinned.map((p) => p.id)
  const [moveStatus, setMoveStatus] = useState('')

  const movePin = useCallback((project: ProjectWithWorkspaces, gap: number) => {
    const zone = pinIdsRef.current
    const allIds = useProjectsStore.getState().projects.map((p) => p.id)
    const ids = reorderedZoneIds(allIds, zone, project.id, gap)
    if (!ids) return
    void reorderProjects(ids)
    const from = zone.indexOf(project.id)
    const to = gap > from ? gap - 1 : gap
    setMoveStatus(movedAnnouncement(project.name, to, useTerminalSettingsStore.getState().shortcutLayout))
  }, [reorderProjects])

  const handlePinMouseDown = useCallback((e: React.MouseEvent, project: ProjectWithWorkspaces, index: number) => {
    startPinDrag(e, {
      zone: 'pins',
      index,
      container: () => pinsRef.current,
      rowSelector: '[data-active-pin]',
      // The pointer stays in the Active drawer.
      bounds: () => barRef.current,
      onDrop: (_from, gap) => movePin(project, gap),
    })
  }, [startPinDrag, movePin])

  const handlePinKeyDown = useCallback((e: React.KeyboardEvent, project: ProjectWithWorkspaces) => {
    if (!e.altKey || e.metaKey || e.ctrlKey || e.shiftKey) return
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return
    e.preventDefault()
    e.stopPropagation()
    const zone = pinIdsRef.current
    const gap = keyboardMoveGap(zone.indexOf(project.id), zone.length, e.key === 'ArrowUp' ? 'up' : 'down')
    if (gap !== null) movePin(project, gap)
  }, [movePin])

  if (items.length === 0) return null

  return (
    <div ref={barRef} data-active-bar="" className="border-t border-[var(--color-border)] flex flex-col flex-shrink-0 min-h-0 max-h-[min(320px,45%)]">
      {/* Where a moved agent landed, for screen readers. */}
      <div data-active-move-status="" role="status" aria-live="polite" className="sr-only">{moveStatus}</div>
      <button
        className={`no-drag w-full flex items-center gap-1.5 px-3 pt-2 pb-1 text-left cursor-pointer ${NAV_SECTION_HOVER_CLASS} flex-shrink-0`}
        onClick={() => setCollapsed((prev) => !prev)}
      >
        <NavSectionLabel>Active</NavSectionLabel>
        <NavCountTag count={items.length} />
        <ShortcutRangeHint combo={shortcutLayout === 'cmd-active-cmdshift-pinned' ? '⌘ 1-9' : '⌥⌘ 1-9'} />
        <span className="flex-1" />
        <NavSectionChevron collapsed={collapsed} />
      </button>
      <div
        className="min-h-0 flex-1"
        style={{
          // Expand: scroll when the list exceeds the available height.
          // Collapse: clip to 0. Previously overflow:hidden + fixed 320px
          // maxHeight clipped items beyond ~10 with no way to scroll.
          overflowX: 'hidden',
          overflowY: collapsed ? 'hidden' : 'auto',
          maxHeight: collapsed ? 0 : undefined,
          transition: collapsed ? 'max-height 0.2s ease' : undefined,
        }}
      >
        <div className="px-1 pb-1">
        {/* The kept agents (floated to the top): drag or Option+↑/↓ to
            reorder, which reorders their shortcuts. No row moves while
            dragging; the drop line shows where the row will land. */}
        {pinnedCount > 0 && (
          <div ref={pinsRef} className="relative" data-active-pins="">
            <RowDropLine top={pinDrag.dropLineTop('pins')} inset={ACTIVE_ROW_TEXT_INSET} />
            {pinned.map((project, index) => (
              <div
                key={project.id}
                data-active-pin={project.id}
                style={{ opacity: pinDrag.isDragging('pins', index) ? 0.4 : 1 }}
                onMouseDown={(e) => handlePinMouseDown(e, project, index)}
                onClickCapture={pinDrag.onRowClickCapture}
              >
                <ActiveBarItem
                  project={project}
                  index={index}
                  isCurrentProject={project.id === activeProjectId}
                  onClick={() => handleClick(project)}
                  onContextMenu={(e) => handleContextMenu(e, project)}
                  onKeyDown={(e) => handlePinKeyDown(e, project)}
                />
              </div>
            ))}
          </div>
        )}
        {/* Single separator at the pinned↔rest boundary. Only renders when
            both groups are non-empty. */}
        {pinnedCount > 0 && rest.length > 0 && (
          <div className="mx-2 my-1 border-t border-[var(--color-border)]" />
        )}
        {rest.map((project, i) => (
          <ActiveBarItem
            key={project.id}
            project={project}
            index={pinnedCount + i}
            isCurrentProject={project.id === activeProjectId}
            onClick={() => handleClick(project)}
            onContextMenu={(e) => handleContextMenu(e, project)}
          />
        ))}
        </div>
      </div>
    </div>
  )
}

/** Non-hook version for use by keyboard shortcuts — same logic as useActiveBarItems */
export function getActiveBarItems(): ProjectWithWorkspaces[] {
  const projects = useProjectsStore.getState().projects
  const activeProjectId = useProjectsStore.getState().activeProjectId
  const backgroundWorkspaces = useTabsStore.getState().backgroundWorkspaces
  const activeWindowHours = useSettingsStore.getState().activeWindowHours
  const now = Math.floor(Date.now() / 1000)

  // #672 — PRIMARY path: mirror the canonical Active set so Cmd/⌥⌘ 1-9
  // bind to exactly the items the bar shows.
  if (serverSupports('canonical-active')) {
    const ids = useActiveStore.getState().activeProjectIds
    return sortPinnedFirst(projects.filter((p) => ids.has(p.id)))
  }

  // Honor the same 24h TTLs as the hook version. Without these
  // prunes, stale entries would override the dismiss path here too.
  pruneExpiredActiveBarMemory(now)
  pruneExpiredDismissedProjects(now)

  return sortPinnedFirst(projects.filter((p) => {
    // 0.37.13 — keep pinned + agent-mode workspaces eligible for
    // Active. Same rationale as the hook above: 1-0 shortcuts should
    // work on the workspaces the user is actually using.
    if (p.manuallyActive) return true
    if (isWithinActiveWindow(p.lastInteractionAt, now, activeWindowHours)) return true
    if (_dismissedProjects.has(p.id)) return false
    if (p.id === activeProjectId) return true
    if (Object.keys(backgroundWorkspaces).some((k) => k.startsWith(`${p.id}:`))) return true
    if (_activeBarMemory.has(p.id)) return true
    return false
  }))
}

