// The Settings split's local switch: on, the avatar opens a small popover
// and "Settings…" opens the profile panel; off (the default), the avatar
// opens the profile modal exactly as before. Kept on this computer.

import { readLocalFlag } from '@/lib/editor/local-flag'

export const PROFILE_PANEL_FLAG = 'k2.settings.profilePanel'

/** Read when the avatar is pressed, so flipping it needs no reload. */
export function profilePanelOn(): boolean {
  return readLocalFlag(PROFILE_PANEL_FLAG, false)
}
