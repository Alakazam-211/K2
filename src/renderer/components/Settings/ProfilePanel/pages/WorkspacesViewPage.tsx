// Profile panel → This computer → Workspaces / Agents: Workspace settings'
// view preferences, kept on this computer (where the cursor goes, the view
// new agents open in, Thread width, link previews, other servers' agents in
// Home). The rest of Workspace settings is saved on the server: the cog.

import { SETTING_ROW_HINT, SettingsGroup } from '../../controls/SettingControls'
import { WorkspaceBehaviorRows } from '../../sections/WorkspaceSettingsPage'
import { CogLink } from './CogLink'

export default function WorkspacesViewPage(): React.JSX.Element {
  return (
    <div className="w-full space-y-6 pb-6" data-testid="panel-workspaces-view">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Workspaces / Agents</h2>
        <p className={SETTING_ROW_HINT}>How agents and Threads open on this computer.</p>
      </header>
      <SettingsGroup title="On this computer" card>
        <WorkspaceBehaviorRows only="local" />
      </SettingsGroup>
      <CogLink section="agent-skills">The Active bar, Focus Groups and the completion sound are in Server settings</CogLink>
    </div>
  )
}
