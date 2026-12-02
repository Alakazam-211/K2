// What a profile panel page can ask of the panel around it.

import { createContext, useContext } from 'react'

export interface ProfilePanelActions {
  /** The window's own server, by name ("This computer" for this one). */
  serverName: string
  /** Close the panel (focus goes back to the avatar). */
  close(): void
  /** Close the panel and open today's Settings, for the window's server. */
  openServerSettings(): void
  /** Close the panel and open your profile on the window's server. */
  openOwnProfile(): void
}

export const ProfilePanelContext = createContext<ProfilePanelActions | null>(null)

export function useProfilePanel(): ProfilePanelActions {
  const ctx = useContext(ProfilePanelContext)
  if (!ctx) throw new Error('useProfilePanel outside the profile panel')
  return ctx
}
