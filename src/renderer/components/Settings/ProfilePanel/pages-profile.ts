// Profile panel → Profile, two pages:
//   - Home Server: which server is your home, and your profile there (the
//     page the avatar opens on). It takes the cog's Your profile whole, so
//     `openSettings('your-profile')` lands here and the cog no longer lists it.
//   - Server Profiles: your profile on every server, each compared with home
//     and synced from it, and your account.

import { lazy } from 'react'
import type { ProfilePanelPage } from './profile-panel-types'
import { OWN_PROFILE_PAGE } from './panel-open'

export const PROFILE_PAGES: ProfilePanelPage[] = [
  {
    id: OWN_PROFILE_PAGE,
    group: 'profile',
    label: 'Home Server',
    page: lazy(() => import('./pages/OwnProfilePage')),
    takes: [{ section: 'your-profile' }],
  },
  // The account's sign-in row (search, and a page's "Sign in…"); the cog
  // keeps Tunnel's own rows.
  {
    id: 'server-profiles',
    group: 'profile',
    label: 'Server Profiles',
    page: lazy(() => import('./ProfilePage')),
    layout: 'fill',
    takes: [{ section: 'k2-connect', part: 'account', settingIds: ['k2-connect.account-login'] }],
  },
]
