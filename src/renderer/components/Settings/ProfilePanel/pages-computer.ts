// Profile panel → Client Preferences (COMPUTER_GROUP_LABEL): what is kept on
// this computer, whichever server the window is on. Only these pages (a
// client without Accessibility or Gardens skips them); every other page is
// the Settings cog's, whole. One line per page; see profile-panel-types.ts.

import { lazy } from 'react'
import { webFeatures } from '@/web/features'
import { zenAvailable } from '@/lib/zen/zen-platform'
import type { ProfilePanelPage } from './profile-panel-types'

export const COMPUTER_PAGES: ProfilePanelPage[] = [
  { id: 'home-sync', group: 'computer', label: 'Home Sync', page: lazy(() => import('./pages/HomeSyncPage')), takes: [{ section: 'homes-sync' }] },
  { id: 'themes', group: 'computer', label: 'Themes', page: lazy(() => import('./pages/ThemesPage')), layout: 'fill', takes: [{ section: 'styles' }] },
  // Voice, plus Voice Rooms' Join muted (this computer's; the cog keeps the
  // rooms and recording).
  {
    id: 'voice',
    group: 'computer',
    label: 'Voice',
    page: lazy(() => import('./pages/VoicePage')),
    takes: [{ section: 'voice' }, { section: 'voice-rooms', part: 'join-muted', settingIds: ['voice-rooms.join-muted'] }],
  },
  { id: 'keybindings', group: 'computer', label: 'Key Bindings', page: lazy(() => import('./pages/KeybindingsPage')), takes: [{ section: 'keybindings' }] },
  {
    id: 'accessibility',
    group: 'computer',
    label: 'Accessibility',
    page: lazy(() => import('./pages/AccessibilityPage')),
    takes: [{ section: 'permissions' }],
    shown: () => webFeatures.permissions,
  },
  // Local Data folds into Gardens (gardens-landing.ts), so it goes with it.
  {
    id: 'gardens',
    group: 'computer',
    label: 'Gardens',
    page: lazy(() => import('./pages/GardensPage')),
    layout: 'fill',
    takes: [{ section: 'zen-gardens' }, { section: 'zen-widget-data' }],
    shown: zenAvailable,
  },
  { id: 'background', group: 'computer', label: 'Background', page: lazy(() => import('./pages/BackgroundPage')), takes: [{ section: 'general', part: 'keep-running', settingIds: ['general.keep-daemon-on-quit'] }], shown: () => webFeatures.localDaemon },
]
