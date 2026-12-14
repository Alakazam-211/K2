import { useEffect } from 'react'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useTerminalSettingsStore } from '@/stores/terminal-settings'
import { usePageViewStore } from '@/stores/page-view'
import { useHomesStore, selectedHome } from '@/stores/homes'
import { getActiveBarItems } from '@/components/Sidebar/ActiveBar'
import { openHomeRow } from '@/lib/home-open'
import { homeRowOpenableNow } from '@/components/Home/home-room'
import { homeSwitchDigit } from '@/lib/home-shortcuts'
import { shortcutRows } from '@/lib/home-row-order'
import { zenSelectRow, zenShownNow } from '@/lib/zen/zen-view'
import { switchZenGardenByIndex } from '@/lib/zen/zen-gardens'
import { navModeShortcutForEvent, pageShortcutForEvent, runPageShortcut } from '@/lib/page-shortcuts'
import { navModeShortcutLive, runNavModeShortcut } from '@/components/TopBar/nav-swap'
import { useSettingsStore } from '@/stores/settings'
import { commandHeld } from '@/lib/dialog-keys'
import { isMacPlatform } from '@/lib/desktop-chrome'

/**
 * Cmd+1–9 / Cmd+0 and Cmd+Option+1–9 — pick a workspace (or a Home row) by
 * index. ONE window-level handler (Home M3, MS18): these chords choose
 * which room to show, so they are never sent into a room, and two mounted
 * rooms must never both act.
 *
 * - Agents: unchanged. Cmd+N / Cmd+Option+N switch to the Nth pinned or
 *   active workspace (per Settings → shortcut layout).
 * - Home: Cmd+1–9 opens the group's Nth pinned row; a group with no pins
 *   keeps Cmd+1–9 (and Cmd+0 for the tenth) on row N as shown, the same
 *   as clicking it (answer Q5). A row that cannot open (no access, gone,
 *   another server on web) does nothing, as its click does.
 * - Home switcher (0.43.2): on Home, Cmd+Option+1–9 (HOME_SWITCH_BINDING;
 *   see `lib/home-shortcuts.ts` for why not Cmd+Shift) selects the Nth
 *   named Home INSTEAD of the Agents workspace switch. Off Home that chord
 *   is the Agents switch as before; the two never both fire. Like every
 *   chord here it fires with focus in a terminal or text field.
 * - Zen (prd-zen-gardens-v1 G26/G51): checked FIRST, on any page. While
 *   the window shows Zen, Cmd+Option+1–9 switches to Garden N and never
 *   reaches the Home switch or the Agents workspace switch; Cmd+1–9 / Cmd+0
 *   open row N of the Garden's first Agents widget (nothing without one).
 * - Page switch (0.46.0, `lib/page-shortcuts.ts`): checked before all of
 *   the above. ⌃⌘1–4 (Ctrl+Alt+1–4 off macOS; rebindable) show My Home,
 *   Agents, Projects, Tickets, or in Zen that rail view; ⌃⌘5 opens the
 *   Wiki (leaving Zen) and ⌃⌘6 Settings (over Zen, as ⌘, does). The ⌘ row
 *   chords below ignore any keydown with Control held.
 * - Home | Server swap (`toggleNavMode`, ⌃⌘0 / Ctrl+Alt+0): checked with
 *   the page chords, before ⌘0 / ⌥⌘0; only while the bar is on (off, the
 *   chord does nothing and passes on).
 */
export function useWorkspaceIndexShortcuts(): void {
  useEffect(() => {
    const handler = (e: KeyboardEvent): void => {
      const keybindings = useSettingsStore.getState().keybindings
      const pageShortcut = pageShortcutForEvent(e, keybindings, isMacPlatform())
      if (pageShortcut) {
        e.preventDefault()
        if (!e.repeat && !commandHeld()) runPageShortcut(pageShortcut)
        return
      }
      if (navModeShortcutForEvent(e, keybindings, isMacPlatform()) && navModeShortcutLive()) {
        e.preventDefault()
        if (!e.repeat && !commandHeld()) runNavModeShortcut()
        return
      }

      if (e.metaKey && /^Digit\d$/.test(e.code) && commandHeld(e)) return
      const homeN = homeSwitchDigit(e)
      if (homeN !== null && zenShownNow()) {
        e.preventDefault()
        switchZenGardenByIndex(homeN - 1)
        return
      }
      if (homeN !== null && usePageViewStore.getState().page === 'home') {
        e.preventDefault()
        const target = useHomesStore.getState().homes[homeN - 1]
        if (target) useHomesStore.getState().selectHome(target.id)
        return
      }

      // Cmd+Option+1-9, and 0 for the tenth row (the number column's `0`,
      // plan-agent-status-unify-v1 §3.2). e.code: Option modifies e.key on
      // macOS.
      if (e.metaKey && e.altKey && !e.shiftKey && !e.ctrlKey) {
        const digitMatch = e.code.match(/^Digit(\d)$/)
        const num = digitMatch ? parseInt(digitMatch[1], 10) : NaN
        // ⌥⌘0 is the tenth Agents row only: on Home and in Zen, ⌥⌘1–9
        // switch Homes / Gardens (above) and ⌥⌘0 has no Home to pick.
        const switcherPage = zenShownNow() || usePageViewStore.getState().page === 'home'
        if (num === 0 && switcherPage) return
        if (!isNaN(num) && num >= 0 && num <= 9) {
          e.preventDefault()
          const idx = num === 0 ? 9 : num - 1
          const layout = useTerminalSettingsStore.getState().shortcutLayout
          if (layout === 'cmd-active-cmdshift-pinned') {
            switchToPinnedByIndex(idx)
          } else {
            switchToActiveByIndex(idx)
          }
        }
        return
      }

      if (!e.metaKey || e.shiftKey || e.altKey || e.ctrlKey) return
      const num = parseInt(e.key, 10)
      if (isNaN(num) || e.key.length !== 1) return
      e.preventDefault()
      const targetIdx = num === 0 ? 9 : num - 1

      // prd-zen-mode-v1 Z32/Z54, G52: in Zen, conversation N of the
      // Garden's first Agents widget; never a window server switch
      // (`openHomeRow` may switch).
      if (zenShownNow()) {
        zenSelectRow(targetIdx)
        return
      }

      if (usePageViewStore.getState().page === 'home') {
        // The pinned rows in order; a group with no pins: its rows as shown.
        const row = shortcutRows(selectedHome(useHomesStore.getState()))[targetIdx]
        if (row && homeRowOpenableNow(row)) openHomeRow(row)
        return
      }

      const layout = useTerminalSettingsStore.getState().shortcutLayout
      if (layout === 'cmd-active-cmdshift-pinned') {
        switchToActiveByIndex(targetIdx)
      } else {
        switchToPinnedByIndex(targetIdx)
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [])
}

function switchToPinnedByIndex(targetIdx: number): void {
  const projectsState = useProjectsStore.getState()

  // Agent workspaces (top of sidebar) + pinned workspaces
  const agentProjects = projectsState.projects.filter(
    (p) => p.agentMode === 'agent' || p.agentMode === 'custom',
  )
  const pinnedProjects = projectsState.projects.filter(
    (p) => p.pinned && p.agentMode !== 'agent' && p.agentMode !== 'custom'
  )
  const topProjects = [...agentProjects, ...pinnedProjects]

  // Build flat list of all workspaces across top-section projects
  let flatIdx = 0
  for (const project of topProjects) {
    const workspaces = project.worktreeMode === 1 && project.workspaces.length > 0
      ? project.workspaces
      : project.workspaces.slice(0, 1)

    for (const ws of workspaces) {
      if (flatIdx === targetIdx) {
        projectsState.setActiveWorkspace(project.id, ws.id)
        return
      }
      flatIdx++
    }
  }
}

function switchToActiveByIndex(targetIdx: number): void {
  const activeItems = getActiveBarItems()

  if (targetIdx < activeItems.length) {
    const project = activeItems[targetIdx]
    const firstWorkspace = project.workspaces[0]
    if (firstWorkspace) {
      const focusState = useFocusGroupsStore.getState()
      if (focusState.focusGroupsEnabled && project.focusGroupId !== focusState.activeFocusGroupId) {
        // autoActivate: false — the shortcut's target is activated
        // explicitly below (double-switch race otherwise).
        focusState.setActiveFocusGroup(project.focusGroupId, { autoActivate: false })
      }
      useProjectsStore.getState().setActiveWorkspace(project.id, firstWorkspace.id)
    }
  }
}
