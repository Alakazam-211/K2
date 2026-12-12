// What the tours read from the window itself (not the server): which page
// and bar mode it's on, where the drawers are, the person's shortcuts, and
// the readers a step's advance watches. A step's `when` reads these once,
// when the tour starts; an `until` reads them on every tick. Tests mock
// this file.

import type { PanelTab } from '@/stores/panels'
import { usePanelsStore } from '@/stores/panels'
import { usePageViewStore, type AppPage } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { modeForSpot, useNavModeStore, type NavMode, type NavSpot } from '@/stores/nav-mode'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { useAgentTemplatesStore } from '@/stores/agent-templates'
import { primaryScope } from '@/kessel/server-scope'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { effectiveKeybinding, formatKeyCombo } from '@shared/hotkeys'
import { useFirstRunStore } from '@/stores/first-run'
import { daemonCliGet } from '@/lib/daemon-cli'
import { leadAgentOf } from './first-agent'
import { pickTourTarget } from './pick-target'

export type DrawerSide = 'left' | 'right'

/** Where the window is: a page, or Settings over it (NavLeft's spot). */
export function spotNow(): NavSpot {
  const pending = useNavModeStore.getState().pending
  if (pending) return pending
  return useSettingsStore.getState().settingsOpen ? 'settings' : usePageViewStore.getState().page
}

/** The Home | Server bar's mode, as the bar shows it now. */
export function navModeNow(): NavMode {
  return modeForSpot(spotNow(), useNavModeStore.getState().mode)
}

/** The page the window shows (Settings counts as not on it). */
export function onPage(page: AppPage): boolean {
  return spotNow() === page
}

/** The drawer side holding `tab`, or null when neither does. */
export function drawerSideOf(tab: PanelTab): DrawerSide | null {
  const p = usePanelsStore.getState()
  if (p.leftPanelTabs.includes(tab)) return 'left'
  if (p.rightPanelTabs.includes(tab)) return 'right'
  return null
}

export function drawerOpen(side: DrawerSide): boolean {
  const p = usePanelsStore.getState()
  return side === 'left' ? p.leftPanelOpen : p.rightPanelOpen
}

/** `tab`'s drawer is open (and so its tab is drawn). */
export function drawerOpenFor(tab: PanelTab): boolean {
  const side = drawerSideOf(tab)
  return side !== null && drawerOpen(side)
}

/** The Switch Home / Server chord (⌃⌘0 unless rebound), or null. */
export function navToggleChord(): string | null {
  const isMac = isMacPlatform()
  const bound = effectiveKeybinding(useSettingsStore.getState().keybindings ?? {}, 'toggleNavMode', isMac)
  if (!bound) return null
  // As `pageComboLabel` (lib/page-shortcuts) writes it, the toggle's own
  // tooltip; that module pulls in the Wiki and workspace stores, which the
  // tour definitions (listed by the setup list and Settings) must not.
  return isMac ? formatKeyCombo(bound, true) : bound.replace(/Meta\+/g, 'Super+')
}

/** The lead agent's name, when the window's server has one (as the setup
 *  list last heard it). */
export function leadAgentName(): string | null {
  return leadAgentOf(useFirstRunStore.getState().entries[primaryScope().id]?.doc)?.name ?? null
}

/** The window's server's lead agent is an admin agent: the server lists
 *  `admin-agents-v1` (the switch row's own feature, AgentAdminAgentToggle)
 *  and `GET /cli/admin-agent/list` names the lead agent's workspace, the
 *  read the switch row makes. False when there's no lead agent or the read
 *  fails. Read once, when a tour starts (`context.ts`). */
export async function leadIsAdminAgent(): Promise<boolean> {
  try {
    const scope = primaryScope()
    const lead = leadAgentOf(useFirstRunStore.getState().entries[scope.id]?.doc)
    if (!lead || !scope.serverSupports('admin-agents-v1')) return false
    const list = await daemonCliGet<{ agents?: { workspace?: unknown }[] }>(scope, 'admin-agent/list')
    return (list.agents ?? []).some((a) => a.workspace === lead.id)
  } catch {
    return false
  }
}

/** The window's server can run a simulated phone (the pinned Mobile tab). */
export function serverRunsPhones(): boolean {
  try {
    return primaryScope().serverSupports('mobile-sim-v1')
  } catch {
    return false
  }
}

/** The server switcher's list is open. */
export function serverSwitcherOpen(): boolean {
  return useServerSwitcherStore.getState().open
}

/** The Create an agent sheet is open. */
export function createAgentSheetOpen(): boolean {
  return useAgentTemplatesStore.getState().createOpen
}

/** The agents on the window's server, as the app's own list has them (the
 *  projects store, which the server keeps current). Loaded when first used:
 *  the tour definitions don't pull in the workspace stores. */
export interface AgentList {
  /** The agents there now. */
  ids: () => ReadonlySet<string>
  /** `cb` whenever the list changes; the answer stops it. */
  onChange: (cb: () => void) => () => void
  /** Read the list from the server again (the app's own read). */
  refresh: () => Promise<void>
}

export async function agentList(): Promise<AgentList> {
  const { useProjectsStore } = await import('@/stores/projects')
  return {
    ids: () => new Set(useProjectsStore.getState().projects.map((p) => p.id)),
    onChange: (cb) => useProjectsStore.subscribe((s, prev) => {
      if (s.projects !== prev.projects) cb()
    }),
    refresh: () => useProjectsStore.getState().fetchProjects(),
  }
}

/** The view the pinned Chat shows (its view menu's own `data-view`). */
export function pinnedChatView(): string | null {
  const pick = pickTourTarget('session-view-menu')
  if (pick.kind !== 'found') return null
  return pick.element.closest('[data-view]')?.getAttribute('data-view') ?? null
}

/** An element matching `selector` is drawn. */
export function shown(selector: string): boolean {
  return typeof document !== 'undefined' && document.querySelector(selector) !== null
}

/** Open the agent the person just picked in Split view (terminal and
 *  Thread side by side), as the workspace tour's next steps need. Loaded
 *  when called: the tour definitions (and everything that lists them, the
 *  setup list and Settings) don't pull in the workspace stores. */
export function openPickedAgentInSplit(): void {
  void Promise.all([import('@/stores/projects'), import('@/lib/open-workspace-thread')]).then(([projects, open]) => {
    const id = projects.useProjectsStore.getState().activeProjectId
    if (id) void open.openWorkspaceView(id, 'split')
  })
}
