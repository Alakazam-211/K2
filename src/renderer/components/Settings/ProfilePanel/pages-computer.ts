// Profile panel → Preferences and This Device: what is kept on this device,
// whichever server the window is on. Only these pages (a client without
// Accessibility, Gardens or a server of its own skips them); every other
// page is the Settings cog's, whole. One line per page, in nav order within
// its group (Preferences opens with Notifications, from pages-profile.ts);
// see profile-panel-types.ts.

import { lazy } from 'react'
import { webFeatures } from '@/web/features'
import { zenAvailable } from '@/lib/zen/zen-platform'
import type { ProfilePanelPage } from './profile-panel-types'

export const COMPUTER_PAGES: ProfilePanelPage[] = [
  // Preferences
  { id: 'themes', group: 'preferences', label: 'Themes', page: lazy(() => import('./pages/ThemesPage')), layout: 'fill', takes: [{ section: 'styles' }] },
  { id: 'keybindings', group: 'preferences', label: 'Key Bindings', page: lazy(() => import('./pages/KeybindingsPage')), takes: [{ section: 'keybindings' }] },
  // Voice, plus Voice Rooms' Join muted (this device's; the cog keeps the
  // rooms and recording).
  {
    id: 'voice',
    group: 'preferences',
    label: 'Voice',
    page: lazy(() => import('./pages/VoicePage')),
    takes: [{ section: 'voice' }, { section: 'voice-rooms', part: 'join-muted', settingIds: ['voice-rooms.join-muted'] }],
  },
  {
    id: 'accessibility',
    group: 'preferences',
    label: 'Accessibility',
    page: lazy(() => import('./pages/AccessibilityPage')),
    takes: [{ section: 'permissions' }],
    shown: () => webFeatures.permissions,
  },
  // This Device
  { id: 'home-sync', group: 'device', label: 'Home Sync', page: lazy(() => import('./pages/HomeSyncPage')), takes: [{ section: 'homes-sync' }] },
  // Local Data folds into Gardens (gardens-landing.ts), so it goes with it.
  {
    id: 'gardens',
    group: 'device',
    label: 'Gardens',
    page: lazy(() => import('./pages/GardensPage')),
    layout: 'fill',
    takes: [{ section: 'zen-gardens' }, { section: 'zen-widget-data' }],
    shown: zenAvailable,
  },
  { id: 'background', group: 'device', label: 'Background', page: lazy(() => import('./pages/BackgroundPage')), takes: [{ section: 'general', part: 'keep-running', settingIds: ['general.keep-daemon-on-quit'] }], shown: () => webFeatures.localDaemon },
]
