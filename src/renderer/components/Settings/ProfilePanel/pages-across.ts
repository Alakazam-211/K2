// Profile panel → Across your servers: what follows you to every server.
// One line per page; see profile-panel-types.ts.

import { lazy } from 'react'
import type { PanelTake, ProfilePanelPage } from './profile-panel-types'
import { useApprovalSummaryBadge } from './approvals-summary'

// The saved list's rows (search, and "Add a server…" in the server picker).
// The cog keeps the window's server's peers.
const SAVED_SERVERS_TAKE: PanelTake = {
  section: 'connections',
  part: 'saved-list',
  settingIds: ['connections.add', 'connections.list', 'connections.remember-password'],
}

export const ACROSS_PAGES: ProfilePanelPage[] = [
  { id: 'home-sync', group: 'across', label: 'Home Sync', page: lazy(() => import('./pages/HomeSyncPage')), takes: [{ section: 'homes-sync' }] },
  { id: 'connected-servers', group: 'across', label: 'Connected Servers', page: lazy(() => import('./pages/ConnectedServersPage')), takes: [SAVED_SERVERS_TAKE] },
  { id: 'app-approvals', group: 'across', label: 'App Approvals', page: lazy(() => import('./pages/AppApprovalsSummaryPage')), useBadge: useApprovalSummaryBadge },
  { id: 'your-computers', group: 'across', label: 'Your computers', page: lazy(() => import('./pages/YourComputersPage')) },
]
