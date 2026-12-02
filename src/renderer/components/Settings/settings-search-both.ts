// One search over both halves of Settings (the Settings split, behind
// `k2.settings.profilePanel`). The cog's search and the profile panel's
// (⌘F in either) list the same results:
//
// - the cog's, for your role on the picked server (entriesForRole),
//   labelled with that server's name;
// - the panel's, labelled "Your settings": the rows of the pages its pages
//   take (each page's `takes`), the same rows the cog leaves out.
//
// Picking a panel result opens the panel at that page and row; picking a
// cog result from the panel opens the cog there. With the switch off the
// cog's search is exactly as before.

import { useSettingsStore } from '@/stores/settings'
import { useProjectsStore } from '@/stores/projects'
import { searchPickPage, type SettingEntry } from './searchManifest'
import { visibleSettingEntries } from './settings-nav-filter'
import { entriesForRole, type CogRole } from './settings-role-filter'
import { revealSetting } from './settings-reveal'
import { lastOpenedProject } from './sections/workspace-tabs'
import { gardensLandingFor, requestGardensLanding } from './gardens-landing'
import { profilePanelPages } from './ProfilePanel/profile-panel-pages'
import type { ProfilePanelPage } from './ProfilePanel/profile-panel-types'
import { requestProfilePanel } from './ProfilePanel/panel-open'

/** The panel's results say whose they are. */
export const PANEL_SEARCH_SCOPE = 'Your settings'

/** The panel page that holds an entry's row, or null (the cog's). */
export function panelPageForEntry(entry: SettingEntry, pages: ProfilePanelPage[] = profilePanelPages()): string | null {
  for (const page of pages) {
    for (const take of page.takes ?? []) {
      if (take.section !== entry.section && !take.settingIds?.includes(entry.id)) continue
      if (!take.part || take.settingIds?.includes(entry.id)) return page.id
    }
  }
  return null
}

export interface SearchBothOptions {
  /** The profile panel's switch. */
  panelOn: boolean
  /** Your role on the picked server. */
  cog: CogRole
  /** The picked server's name, on the cog's results. */
  serverName: string
}

/** Every result, the cog's then the panel's. Off: the cog's as before. */
export function searchBoth(
  all: SettingEntry[],
  opts: SearchBothOptions,
  pages: ProfilePanelPage[] = profilePanelPages(),
): SettingEntry[] {
  const cog = entriesForRole(visibleSettingEntries(all, { panelOn: opts.panelOn }), opts.cog)
  if (!opts.panelOn) return cog
  const out: SettingEntry[] = cog.map((e) => ({ ...e, scope: opts.serverName }))
  for (const e of all) {
    const page = panelPageForEntry(e, pages)
    if (page) out.push({ ...e, scope: PANEL_SEARCH_SCOPE, panelPage: page })
  }
  return out
}

/** A panel result: the panel at its page, scrolled to its row. A Gardens
 *  result names its Garden first. False: no avatar here to draw the panel. */
export function pickPanelEntry(entry: SettingEntry): boolean {
  if (!entry.panelPage) return false
  const { landing } = gardensLandingFor(entry.section, entry.garden, true)
  if (landing) requestGardensLanding(landing)
  return requestProfilePanel(entry.panelPage, entry.id)
}

/** A cog result picked in the panel: the cog at its page (and its General
 *  tab, Workspaces / Agents page or workspace tab), scrolled to its row. */
export function pickCogEntry(entry: SettingEntry): void {
  const page = searchPickPage(entry)
  useSettingsStore.getState().openSettings(entry.section)
  if (page.generalSubTab) useSettingsStore.setState({ generalSubTab: page.generalSubTab })
  if (page.projectsPage) useSettingsStore.setState({ projectsPage: page.projectsPage })
  if (page.workspaceTab) {
    const projectId = lastOpenedProject() ?? useProjectsStore.getState().projects[0]?.id ?? null
    useSettingsStore.setState({ initialProjectId: projectId, initialWorkspaceTab: page.workspaceTab })
  }
  revealSetting(entry.id)
}
