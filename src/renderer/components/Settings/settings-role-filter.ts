// The Settings cog, for your role on the picked server (the Settings split,
// behind `k2.settings.profilePanel`).
//
// With the switch on, a page or part whose lowest role (settings-placement)
// is above yours isn't listed: not in the nav, not in search. It is hidden,
// never greyed. Hiding is only what you see: every page keeps the checks it
// already does, and the server still refuses a write it doesn't allow (the
// page shows that as a plain error).
//
// With the switch off, the nav and search are returned exactly as given.
//
// Pure: no React, no stores. The role is read in settings-cog-role.tsx.

import type { SettingsSection } from '@/stores/settings'
import type { SettingEntry } from './searchManifest'
import { placementOf, roleMeets, type MinRole } from './settings-placement'
import type { HostRoleState } from './sections/host-role'

/** Your role as the cog sees it.
 *  - `on: false`: the switch is off; nothing is hidden.
 *  - `role`: your role on the picked server; null while it is still being
 *    read, or couldn't be read (then only the Member pages show).
 *  - `settled`: the role is known (or it's this computer, where you are the
 *    owner), so a hidden page may be left for one you can see. */
export type CogRole = { on: false } | { on: true; role: MinRole | null; settled: boolean }

export const COG_ROLE_OFF: CogRole = { on: false }

/** The last role read for one server: `local`, or the saved host's id. */
export interface CogRoleRead {
  hostKey: string
  state: HostRoleState
}

/** Your role on the picked server. This computer's own server is yours (the
 *  app holds its owner key). A remote one is what its `auth/whoami` said,
 *  the read the role-gated pages already use (useActiveHostRole). */
export function cogRoleFrom(on: boolean, hostKey: string, read: CogRoleRead | null): CogRole {
  if (!on) return COG_ROLE_OFF
  if (hostKey === 'local') return { on: true, role: 'owner', settled: true }
  if (read && read.hostKey === hostKey && read.state.kind === 'known') {
    return { on: true, role: read.state.role, settled: true }
  }
  return { on: true, role: null, settled: false }
}

/** The nav's shape, as far as this filter needs it. */
type NavLeafLike = { id?: SettingsSection }
type NavBlockLike =
  | { kind: 'item'; id: SettingsSection }
  | { kind: 'group'; items: readonly NavLeafLike[] }

/** Whether a page is listed for `role`. A page with no placement row stays. */
export function sectionShownForRole(id: SettingsSection, role: MinRole | null): boolean {
  const place = placementOf(id)
  return place ? roleMeets(role, place.minRole) : true
}

/** Whether one named part of a page is shown for `role`. A part without its
 *  own lowest role follows its page's. */
export function partShownForRole(id: SettingsSection, part: string, role: MinRole | null): boolean {
  const place = placementOf(id)
  if (!place) return true
  const parts = place.side === 'cog' ? place.parts : undefined
  const min = parts?.find((p) => p.part === part)?.minRole ?? place.minRole
  return roleMeets(role, min)
}

/** The cog's nav for your role. A group left with no pages goes too. */
export function navForRole<B extends NavBlockLike>(nav: B[], cog: CogRole): B[] {
  if (!cog.on) return nav
  const out: B[] = []
  for (const block of nav) {
    const b: NavBlockLike = block
    if (b.kind === 'item') {
      if (sectionShownForRole(b.id, cog.role)) out.push(block)
      continue
    }
    const items = b.items.filter((it) => !it.id || sectionShownForRole(it.id, cog.role))
    if (items.length > 0) out.push({ ...block, items } as B)
  }
  return out
}

/** The part of a page a search entry sits in, when that part has its own
 *  lowest role: General's Advanced tab and Reset all, Multiplayer's Save every
 *  change immediately. */
export function entryPart(entry: SettingEntry): string | null {
  if (entry.id === 'general.reset-all') return 'reset-all'
  if (entry.section === 'general' && entry.group === 'Advanced') return 'server-tab'
  if (entry.id === 'multiplayer.save-immediately') return 'save-immediately'
  return null
}

/** Search follows the nav: an entry shows only when its page, and its part,
 *  show for your role. */
export function entriesForRole(entries: SettingEntry[], cog: CogRole): SettingEntry[] {
  if (!cog.on) return entries
  return entries.filter((e) => {
    if (!sectionShownForRole(e.section, cog.role)) return false
    const part = entryPart(e)
    return part === null || partShownForRole(e.section, part, cog.role)
  })
}

/** The foot line under the cog's nav, for a Member: some pages aren't
 *  listed. No names: there's no read of who the admins are. */
export const COG_FOOT_LINE = 'Your admins manage the rest'

export function cogFootShown(cog: CogRole): boolean {
  return cog.on && cog.settled && cog.role === 'member'
}

/** Where to go when the open page is hidden for your role (a deep link, a
 *  role that changed): null to stay. Only once the role is known, so an
 *  Admin's deep link isn't dropped while the role is still being read.
 *  General is first in every role's nav. */
export function fallbackSection(section: SettingsSection, cog: CogRole): SettingsSection | null {
  if (!cog.on || !cog.settled) return null
  return sectionShownForRole(section, cog.role) ? null : 'general'
}
