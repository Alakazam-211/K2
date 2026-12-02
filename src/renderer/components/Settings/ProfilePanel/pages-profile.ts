// Profile panel → Profile: your account, and your profile on each server.

import { lazy } from 'react'
import type { ProfilePanelPage } from './profile-panel-types'

export const PROFILE_PAGES: ProfilePanelPage[] = [
  // The account's sign-in row (search, and a page's "Sign in…"); the cog
  // keeps Tunnel's own rows.
  {
    id: 'profile',
    group: 'profile',
    label: 'Profile',
    page: lazy(() => import('./ProfilePage')),
    layout: 'fill',
    takes: [{ section: 'k2-connect', part: 'account', settingIds: ['k2-connect.account-login'] }],
  },
]
