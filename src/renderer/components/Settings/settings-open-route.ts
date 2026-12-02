// The one hook the settings store's `openSettings` calls before it opens the
// cog (the Settings split, behind `k2.settings.profilePanel`).
//
// The rules live in settings-open-router.ts, which reads the profile
// panel's pages; this file imports nothing but types, so the store can call
// it without pulling the panel in. The panel's host installs the rules when
// it mounts. Until then (and with no rules at all) every open goes to the
// cog, as before.

import type { SettingsSection } from '@/stores/settings'

/** True when the open was taken (the profile panel opened instead).
 *  `row`: a row's search id, for a page split in two. */
export type SettingsOpenRoute = (section: SettingsSection, row?: string) => boolean

let route: SettingsOpenRoute | null = null
let lastSection: SettingsSection | null = null

export function setSettingsOpenRoute(next: SettingsOpenRoute | null): void {
  route = next
}

/** Called first thing by `openSettings(section)`. True: the open was taken,
 *  so the cog stays as it is. */
export function routeSettingsOpen(section: SettingsSection | undefined): boolean {
  lastSection = section ?? null
  return section !== undefined && route !== null && route(section)
}

/** Settings at one row (a caller outside Settings that knows which row it
 *  wants): true when the profile panel took it. False: open the cog with
 *  `openSettings(section)`, as before. */
export function routeSettingsRow(section: SettingsSection, row: string): boolean {
  return route !== null && route(section, row)
}

/** The page the last `openSettings` asked for, or null when it asked for
 *  none (⌘,, the Settings tab). A narrow cog opens on that page, or on its
 *  list when there is none. */
export function lastOpenedSection(): SettingsSection | null {
  return lastSection
}
