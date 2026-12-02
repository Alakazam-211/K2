// The profile panel's pages, in nav order: Profile, Across your servers,
// and the 'computer' group (kept on this computer; COMPUTER_GROUP_LABEL). Each
// group's pages come from its own file, so a slice adds a page with one line
// in that file and never edits this one.

import type { ProfilePanelGroup, ProfilePanelPage } from './profile-panel-types'
import { PROFILE_PAGES } from './pages-profile'
import { ACROSS_PAGES } from './pages-across'
import { COMPUTER_PAGES } from './pages-computer'

export interface ProfilePanelGroupInfo {
  id: ProfilePanelGroup
  /** The nav's group heading. */
  title: string
  /** One short line under the heading. */
  hint?: string
}

/** The 'computer' group's heading and line: what is kept on this computer.
 *  The name is still being chosen, so it lives here alone. */
export const COMPUTER_GROUP_LABEL = { title: 'Personal Preferences', hint: 'Kept on this computer.' } as const

export const PROFILE_PANEL_GROUPS: ReadonlyArray<ProfilePanelGroupInfo> = [
  { id: 'profile', title: 'Profile' },
  { id: 'across', title: 'Across your servers' },
  { id: 'computer', ...COMPUTER_GROUP_LABEL },
]

/** The pages this client has (each page's `shown`, read now). */
export function profilePanelPages(): ProfilePanelPage[] {
  return [...PROFILE_PAGES, ...ACROSS_PAGES, ...COMPUTER_PAGES].filter((p) => !p.shown || p.shown())
}

/** The groups with their pages, in nav order. A group with no pages yet is
 *  left out, heading and all. */
export function profilePanelNav(
  pages: ProfilePanelPage[] = profilePanelPages(),
): Array<ProfilePanelGroupInfo & { pages: ProfilePanelPage[] }> {
  return PROFILE_PANEL_GROUPS.map((g) => ({ ...g, pages: pages.filter((p) => p.group === g.id) })).filter(
    (g) => g.pages.length > 0,
  )
}
