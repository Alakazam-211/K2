// Profile panel → This computer: what is kept on this computer only.
// One line per page; see profile-panel-types.ts.

import { lazy } from 'react'
import { webFeatures } from '@/web/features'
import { zenAvailable } from '@/lib/zen/zen-platform'
import type { ProfilePanelPage } from './profile-panel-types'
import * as T from './computer-takes'

export const COMPUTER_PAGES: ProfilePanelPage[] = [
  { id: 'computer-general', group: 'computer', label: 'General', page: lazy(() => import('./pages/GeneralPage')), layout: 'fill', takes: T.GENERAL_TAKES },
  { id: 'themes', group: 'computer', label: 'Themes', page: lazy(() => import('./pages/ThemesPage')), layout: 'fill', takes: T.THEMES_TAKES },
  { id: 'terminal-display', group: 'computer', label: 'Terminal display', page: lazy(() => import('./pages/TerminalDisplayPage')), takes: T.TERMINAL_DISPLAY_TAKES },
  { id: 'workspaces-view', group: 'computer', label: 'Workspaces / Agents', page: lazy(() => import('./pages/WorkspacesViewPage')), takes: T.WORKSPACES_VIEW_TAKES },
  { id: 'voice', group: 'computer', label: 'Voice', page: lazy(() => import('./pages/VoicePage')), takes: T.VOICE_TAKES },
  { id: 'accessibility', group: 'computer', label: 'Accessibility', page: lazy(() => import('./pages/AccessibilityPage')), takes: T.ACCESSIBILITY_TAKES, shown: () => webFeatures.permissions },
  { id: 'gardens', group: 'computer', label: 'Gardens', page: lazy(() => import('./pages/GardensPage')), layout: 'fill', takes: T.GARDENS_TAKES, shown: zenAvailable },
  { id: 'compute', group: 'computer', label: 'Compute', page: lazy(() => import('./pages/ComputePage')), takes: T.COMPUTE_TAKES, shown: () => webFeatures.computeLocal },
  { id: 'previews', group: 'computer', label: 'Previews', page: lazy(() => import('./pages/PreviewsPage')), takes: T.PREVIEWS_TAKES },
]
