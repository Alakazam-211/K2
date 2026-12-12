// "Sessions in the Thread" (prd-sessions-in-the-thread S1, 0356,
// experimental): per workspace, for everyone on the server. On, the agent
// sessions leave the top bar for the Chat tab's Sessions pane; off (the
// default) is today's tabs. Daemon-owned (`projects.sessions_in_thread`,
// 0/1) and written through `POST /cli/workspace/set`; the daemon's
// `projects_changed` brings every client of the room along. Agents can't
// set it. The writer has the shape of `writePinnedTab`.

import { emit } from '@tauri-apps/api/event'
import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import type { PatchProjects } from '@/components/Settings/pinned-tab-settings'

export const SESSIONS_IN_THREAD_FIELD = 'sessions_in_thread'

/** The Settings row (and its search entry) for the switch. */
export const SESSIONS_IN_THREAD_SETTINGS_ID = 'projects.sessions-in-thread'

/** A daemon Project row's `sessionsInThread` (0/1), or the room index's
 *  boolean. Missing (an older daemon) → off. */
export function isSessionsInThreadOn(project: { sessionsInThread?: number | boolean | null } | null | undefined): boolean {
  const v = project?.sessionsInThread
  if (v === undefined || v === null) return false
  return typeof v === 'boolean' ? v : v === 1
}

/** Write the switch on the workspace's server, then mirror it into the
 *  given projects list right away (the daemon's `projects_changed` refetch
 *  brings every other client along). */
export async function writeSessionsInThread(
  scope: ServerScope,
  project: { id: string; path: string },
  on: boolean,
  patchProjects: PatchProjects | null,
): Promise<void> {
  await daemonCliPost(scope, 'workspace/set', {
    project: project.path,
    fields: { [SESSIONS_IN_THREAD_FIELD]: on ? '1' : '0' },
  })
  patchProjects?.((projects) => projects.map((p) => (p.id === project.id ? { ...p, sessionsInThread: on ? 1 : 0 } : p)))
  // This computer's other windows (`sync:projects` is this daemon's bus).
  if (scope.isPrimary || !scope.isRemote) void emit('sync:projects').catch(() => {})
}
