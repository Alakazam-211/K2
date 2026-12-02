// The Settings cog, once Settings splits in two: what it leaves out because
// the profile panel has it. Read from the panel's own pages (each page's
// `takes`), so a page added to the panel is hidden here by the same line.
//
// Only while the panel's switch is on (`panelOn`). Off, every function here
// hands back what it was given: the cog is exactly as it was.
//
// Presentation only: a page left out here still renders if something opens
// it by id, and no check it or the daemon does changes.

import type { SettingsSection } from '@/stores/settings'
import type { SettingEntry } from './searchManifest'
import type { SettingsHalf } from './settings-half'
import { profilePanelPages } from './ProfilePanel/profile-panel-pages'
import type { ProfilePanelPage } from './ProfilePanel/profile-panel-types'

/** What the cog is being drawn for. Later slices add to it (the role on
 *  the picked server). */
export interface CogNavOptions {
  /** The profile panel's switch (profile-panel-flag.ts). */
  panelOn: boolean
}

export interface PanelTakes {
  /** Pages the panel has whole: out of the cog's nav and search. */
  whole: ReadonlySet<SettingsSection>
  /** Pages split in two: the cog shows their server half. */
  split: ReadonlySet<SettingsSection>
  /** The moved rows' search ids. */
  settingIds: ReadonlySet<string>
}

export function panelTakes(pages: ProfilePanelPage[] = profilePanelPages()): PanelTakes {
  const whole = new Set<SettingsSection>()
  const split = new Set<SettingsSection>()
  const settingIds = new Set<string>()
  for (const page of pages) {
    for (const take of page.takes ?? []) {
      ;(take.part ? split : whole).add(take.section)
      for (const id of take.settingIds ?? []) settingIds.add(id)
    }
  }
  return { whole, split, settingIds }
}

type NavLeafLike = { id?: SettingsSection }
type NavBlockLike = { kind: 'item'; id: SettingsSection } | { kind: 'group'; items: NavLeafLike[] }

/** The cog's nav, less the pages the panel has whole. A group left with no
 *  pages is dropped by the nav as before (an empty group renders nothing). */
export function visibleSettingsNav<B extends NavBlockLike>(nav: B[], opts: CogNavOptions): B[] {
  if (!opts.panelOn) return nav
  const { whole } = panelTakes()
  if (whole.size === 0) return nav
  const out: B[] = []
  for (const block of nav) {
    const b: NavBlockLike = block
    if (b.kind === 'item') {
      if (!whole.has(b.id)) out.push(block)
      continue
    }
    out.push({ ...block, items: b.items.filter((it) => !it.id || !whole.has(it.id)) } as B)
  }
  return out
}

/** The cog's search, less what the panel has: whole pages and moved rows. */
export function visibleSettingEntries(entries: SettingEntry[], opts: CogNavOptions): SettingEntry[] {
  if (!opts.panelOn) return entries
  const { whole, settingIds } = panelTakes()
  return entries.filter((e) => !whole.has(e.section) && !settingIds.has(e.id))
}

/** The half of a page the cog shows: 'server' for a page the panel took a
 *  part of, else undefined (the whole page). */
export function cogHalf(section: SettingsSection, opts: CogNavOptions): SettingsHalf | undefined {
  if (!opts.panelOn) return undefined
  return panelTakes().split.has(section) ? 'server' : undefined
}
