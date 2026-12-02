// Where an open of Settings lands once Settings splits in two (behind
// `k2.settings.profilePanel`; off, everything here opens the cog exactly as
// before).
//
// - A page the profile panel holds whole (Home Sync, Themes, Voice,
//   Accessibility, Gardens, and the Profile group's) opens the panel there.
//   Read from the panel's pages' `takes`, so a page added there is routed
//   by the same line. Every other page opens the cog, as before the split.
// - A page the panel took one part of (Tunnel's account, Voice Rooms' Join
//   muted) stays in the cog, unless the open names a row the panel took (a
//   search result, or `routeSettingsRow`).
// - ⌘, follows the Home | Server nav: Home opens the panel, Server the cog.
//
// The store's `openSettings` asks first, and callers that name a row use
// `routeSettingsRow` (both in settings-open-route.ts, which imports nothing,
// so callers outside Settings stay light); the panel's host installs these
// rules when it mounts.

import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import { homeServerNavOn, useNavModeStore } from '@/stores/nav-mode'
import { profilePanelPages } from './ProfilePanel/profile-panel-pages'
import { profilePanelOn } from './ProfilePanel/profile-panel-flag'
import type { ProfilePanelPage } from './ProfilePanel/profile-panel-types'
import { requestProfilePanel } from './ProfilePanel/panel-open'
import { setSettingsOpenRoute } from './settings-open-route'

export interface PanelTarget {
  pageId: string
  /** The row to bring into view (a search id). */
  rowId?: string
}

/** The panel page an open of `section` lands on, or null for the cog.
 *  `row`: a row's search id, or a placement part's name (`saved-list`). */
export function panelTargetFor(
  section: SettingsSection,
  row?: string,
  pages: ProfilePanelPage[] = profilePanelPages(),
): PanelTarget | null {
  for (const page of pages) {
    for (const take of page.takes ?? []) {
      if (take.section !== section) continue
      if (!take.part) return row ? { pageId: page.id, rowId: row } : { pageId: page.id }
      if (!row) continue
      if (take.settingIds?.includes(row)) return { pageId: page.id, rowId: row }
      if (take.part === row) return { pageId: page.id }
    }
  }
  return null
}

/** Opens the panel for `section` (and `row`) when its switch is on and it
 *  holds that page. False: the caller opens the cog. */
export function routeToPanel(section: SettingsSection, row?: string): boolean {
  if (!profilePanelOn()) return false
  const target = panelTargetFor(section, row)
  return target !== null && requestProfilePanel(target.pageId, target.rowId)
}

/** The hook the store's `openSettings` (whole pages) and `routeSettingsRow`
 *  (one row) call, in settings-open-route.ts. */
export function installSettingsOpenRoute(): void {
  setSettingsOpenRoute(routeToPanel)
}

/** ⌘, (the key and the app menu): in Home mode of the Home | Server nav,
 *  with the panel's switch on, the profile panel; otherwise the cog. */
export function openSettingsForMode(): void {
  if (profilePanelOn() && homeServerNavOn() && useNavModeStore.getState().mode === 'home' && requestProfilePanel()) return
  useSettingsStore.getState().openSettings()
}
