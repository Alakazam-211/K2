// One project row as a room's path index carries it (`ProjectPathEntry`).
// The window's index (projects.ts) and each pinned room's (room.ts) both
// build it here, so a per-workspace switch reaches both the same way.

import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { ProjectPathEntry } from './tabs-room-deps'
import { isDesignModeEnabled } from '@/components/Design/design-mode-setting'
import { mobileTabIndexValue } from '@/lib/workspace-tab-settings'
import { isSessionsInThreadOn } from '@/lib/sessions-in-thread-setting'

export function projectPathEntry(p: ProjectWithWorkspaces): ProjectPathEntry {
  const sorted = [...(p.workspaces ?? [])].sort((a, b) => a.tabOrder - b.tabOrder)
  return {
    id: p.id,
    path: p.path,
    primaryWorkspaceId: sorted[0]?.id ?? null,
    hideApiSessions: (p.hideApiSessions ?? 0) === 1,
    designMode: isDesignModeEnabled(p),
    mobileTab: mobileTabIndexValue(p),
    sessionsInThread: isSessionsInThreadOn(p),
  }
}
