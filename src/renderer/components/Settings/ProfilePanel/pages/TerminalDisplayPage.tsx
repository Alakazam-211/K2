// Profile panel → This computer → Terminal display: Settings → Terminal's
// rows kept on this computer (size, spacing, the GPU, links) and Key
// Bindings' Workspace numbers. The font and Mac text shortcuts are saved on
// the server, so they stay in the cog, one link away.

import { TerminalSection } from '../../sections/TerminalSection'
import { KeybindingsSection } from '../../sections/KeybindingsSection'
import { CogLink } from './CogLink'

export default function TerminalDisplayPage(): React.JSX.Element {
  return (
    <div className="space-y-6" data-testid="panel-terminal-display">
      <TerminalSection only="local" />
      <KeybindingsSection only="local" />
      <CogLink section="terminal">The terminal font and Mac text shortcuts are in Server settings</CogLink>
    </div>
  )
}
