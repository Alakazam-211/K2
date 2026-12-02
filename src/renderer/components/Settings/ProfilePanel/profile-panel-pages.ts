// The profile panel's pages, in nav order, in three groups:
//   - Profile: Home Server, Server Profiles (pages-profile.ts);
//   - Preferences: Notifications (pages-profile.ts), then Themes, Key
//     Bindings, Voice and Accessibility (pages-computer.ts);
//   - This Device: Home Sync, Gardens and Background (pages-computer.ts).
// A group's pages show in the order the two lists give them. No line under
// any heading (the owner's call). A slice adds a page with one line in its
// file and never edits this one.

import type { ProfilePanelGroup, ProfilePanelPage } from './profile-panel-types'
import { PROFILE_PAGES } from './pages-profile'
import { COMPUTER_PAGES } from './pages-computer'

export interface ProfilePanelGroupInfo {
  id: ProfilePanelGroup
  /** The nav's group heading. */
  title: string
}

/** Each group's heading. The names live here alone. */
export const PANEL_GROUP_TITLES: Readonly<Record<ProfilePanelGroup, string>> = {
  profile: 'Profile',
  preferences: 'Preferences',
  device: 'This Device',
}

export const PROFILE_PANEL_GROUPS: ReadonlyArray<ProfilePanelGroupInfo> = (['profile', 'preferences', 'device'] as const).map(
  (id) => ({ id, title: PANEL_GROUP_TITLES[id] }),
)

/** The pages this client has (each page's `shown`, read now). */
export function profilePanelPages(): ProfilePanelPage[] {
  return [...PROFILE_PAGES, ...COMPUTER_PAGES].filter((p) => !p.shown || p.shown())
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
