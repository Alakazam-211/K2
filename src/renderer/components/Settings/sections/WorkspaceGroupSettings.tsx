// A workspace's settings → Agent → the Workspace group: its focus group,
// folder trust, Claude's bypass-permissions answer, whether messages wait
// while the agent asks something, and the "Sessions in the Thread" switch.
// Its own file so ProjectsSection.tsx (at its size ceiling) only mounts it.

import type { ServerScope } from '@/kessel/server-scope'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useProjectsStore } from '@/stores/projects'
import { SettingDropdown, SettingRow, SettingsGroup } from '../controls/SettingControls'
import { BypassConsentRow } from './BypassConsentRow'
import { FolderTrustRow } from './FolderTrustRow'
import { SessionsInThreadSettingRow } from './SessionsInThreadSettingRow'
import { HoldMessagesSettingRow } from './HoldMessagesSettingRow'

export function WorkspaceGroupSettings({
  project,
  scope,
}: {
  project: { id: string; name: string; path: string; focusGroupId: string | null; sessionsInThread?: number; holdMessagesAtPrompt?: number }
  /** The server the workspace lives on. */
  scope: ServerScope
}): React.JSX.Element {
  const focusGroups = useFocusGroupsStore((s) => s.focusGroups)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const assignProjectToGroup = useFocusGroupsStore((s) => s.assignProjectToGroup)
  const fetchProjects = useProjectsStore((s) => s.fetchProjects)
  return (
    <SettingsGroup title="Workspace" card>
      {focusGroupsEnabled && (
        <SettingRow label="Focus group" field>
          <SettingDropdown
            fullWidth
            value={project.focusGroupId ?? ''}
            options={[
              { value: '', label: 'No group' },
              ...focusGroups.map((g) => ({ value: g.id, label: g.name })),
            ]}
            onChange={async (v) => {
              await assignProjectToGroup(project.id, v || null)
              await fetchProjects()
            }}
          />
        </SettingRow>
      )}
      <FolderTrustRow scope={scope} projectPath={project.path} />
      <BypassConsentRow scope={scope} workspace={project.id} agentName={project.name} />
      <HoldMessagesSettingRow project={project} scope={scope} />
      <SessionsInThreadSettingRow project={project} scope={scope} />
    </SettingsGroup>
  )
}
