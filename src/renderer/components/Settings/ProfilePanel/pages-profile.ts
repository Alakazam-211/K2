// Profile panel → Profile, two pages, and Preferences' first:
//   - Home Server: which server is your home, and your profile there (the
//     page the avatar opens on). It takes the cog's Your profile whole, so
//     `openSettings('your-profile')` lands here and the cog no longer lists it.
//   - Server Profiles: your profile on every server, each compared with home
//     and synced from it. (The account that gives a server its address is
//     Tunnel's, in the server's Settings.)
//   - Notifications (the Preferences group's first page): yours on every
//     server (your bell, your phone, and Push and Email per agent), each
//     with your own login there. Takes nothing: the cog keeps its
//     Notifications page whole.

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
  {
    id: 'server-profiles',
    group: 'profile',
    label: 'Server Profiles',
    page: lazy(() => import('./ProfilePage')),
    layout: 'fill',
  },
  { id: 'notifications', group: 'preferences', label: 'Notifications', page: lazy(() => import('./pages/NotificationsPage')) },
]
