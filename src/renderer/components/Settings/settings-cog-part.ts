// A page inside the Settings cog asks whether one of its parts shows for
// your role on the picked server (the Settings split, behind
// `k2.settings.profilePanel`; rules in settings-role-filter.ts): General's
// Advanced tab and Reset all, Multiplayer's Save every change immediately.
//
// Settings provides the role (settings-cog-role.tsx). Without it (the
// profile panel, a page's own tests) or with the switch off, every part
// shows. Only what's shown changes: the page's own checks stay.

import { createContext, useContext } from 'react'
import type { SettingsSection } from '@/stores/settings'
import { COG_ROLE_OFF, partShownForRole, type CogRole } from './settings-role-filter'

export const CogRoleContext = createContext<CogRole>(COG_ROLE_OFF)

export function useCogPart(section: SettingsSection, part: string): boolean {
  const cog = useContext(CogRoleContext)
  return !cog.on || partShownForRole(section, part, cog.role)
}
