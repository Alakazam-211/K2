// Settings → Workspaces → a workspace → the Workspace group: "Messages wait
// while the agent asks something" (0357, 0.47.5). On by default; off puts
// every message to this workspace straight in, as before 0.47.5. The owner
// or an Admin sets it (the server refuses anyone else, and says why here).

import { useCallback, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { patchWindowProjects } from '@/components/Settings/PinnedTabSettingRows'
import {
  HOLD_MESSAGES_HINT,
  HOLD_MESSAGES_LABEL,
  HOLD_MESSAGES_SETTINGS_ID,
  isHoldMessagesOn,
  writeHoldMessages,
} from '@/lib/hold-messages-setting'
import { Toggle } from '@/components/ui'

export function HoldMessagesSettingRow({
  project,
  scope,
}: {
  project: { id: string; path: string; holdMessagesAtPrompt?: number }
  /** The server the workspace lives on. */
  scope: ServerScope
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const enabled = isHoldMessagesOn(project)

  const toggle = useCallback(async (): Promise<void> => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await writeHoldMessages(scope, project, !enabled, scope.isPrimary ? patchWindowProjects : null)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }, [busy, scope, project, enabled])

  return (
    <SettingSwitchRow
      control={
        <Toggle
          checked={enabled}
          onChange={() => void toggle()}
          aria-label={HOLD_MESSAGES_LABEL}
          disabled={busy}
          data-settings-id={HOLD_MESSAGES_SETTINGS_ID}
        />
      }
    >
      <div className={SETTING_ROW_LABEL}>{HOLD_MESSAGES_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{HOLD_MESSAGES_HINT}</div>
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
          {error}
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
