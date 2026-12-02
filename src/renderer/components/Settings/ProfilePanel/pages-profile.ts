// Profile panel → Profile: your account, and your profile on each server.

import { lazy } from 'react'
import type { ProfilePanelPage } from './profile-panel-types'

export const PROFILE_PAGES: ProfilePanelPage[] = [
  { id: 'profile', group: 'profile', label: 'Profile', page: lazy(() => import('./ProfilePage')), layout: 'fill' },
]
