// "Messages wait while the agent asks something" (0357, 0.47.5): per
// workspace, for every message to it. On (the default), a message waits
// while a permission prompt or a question is open on the agent's screen and
// goes in once it is answered; off, every message goes straight in, as
// before 0.47.5. Daemon-owned (`projects.hold_messages_at_prompt`, 0/1) and
// written through `POST /cli/workspace/set` by the owner or an Admin; the
// daemon's `projects_changed` brings every client along. Agents can't set it.

import { emit } from '@tauri-apps/api/event'
import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import type { PatchProjects } from '@/components/Settings/pinned-tab-settings'

export const HOLD_MESSAGES_FIELD = 'hold_messages_at_prompt'

/** The Settings row (and its search entry) for the switch. */
export const HOLD_MESSAGES_SETTINGS_ID = 'projects.hold-messages'

export const HOLD_MESSAGES_LABEL = 'Messages wait while the agent asks something'
export const HOLD_MESSAGES_HINT =
  'Off: messages go in right away, as before 0.47.5. A message could then answer the agent’s question.'

/** A daemon Project row's `holdMessagesAtPrompt` (0/1). Missing (an older
 *  daemon) → on. */
export function isHoldMessagesOn(project: { holdMessagesAtPrompt?: number | boolean | null } | null | undefined): boolean {
  const v = project?.holdMessagesAtPrompt
  if (v === undefined || v === null) return true
  return typeof v === 'boolean' ? v : v !== 0
}

/** Write the switch on the workspace's server, then mirror it into the
 *  given projects list right away. */
export async function writeHoldMessages(
  scope: ServerScope,
  project: { id: string; path: string },
  on: boolean,
  patchProjects: PatchProjects | null,
): Promise<void> {
  await daemonCliPost(scope, 'workspace/set', {
    project: project.path,
    fields: { [HOLD_MESSAGES_FIELD]: on ? '1' : '0' },
  })
  patchProjects?.((projects) => projects.map((p) => (p.id === project.id ? { ...p, holdMessagesAtPrompt: on ? 1 : 0 } : p)))
  if (scope.isPrimary || !scope.isRemote) void emit('sync:projects').catch(() => {})
}
