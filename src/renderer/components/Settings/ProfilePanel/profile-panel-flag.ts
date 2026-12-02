// The Settings split's local switch: on (the default), the avatar opens
// your settings (the profile panel) and the Settings cog is the server's
// own; off (the key set to '0'), the avatar opens the profile modal and
// Settings is exactly as before. Kept on this computer.

import { readLocalFlag } from '@/lib/editor/local-flag'

export const PROFILE_PANEL_FLAG = 'k2.settings.profilePanel'

/** Read when the avatar is pressed, so flipping it needs no reload. */
export function profilePanelOn(): boolean {
  return readLocalFlag(PROFILE_PANEL_FLAG, true)
}
