// Settings → Workspaces → a workspace → Agent → Workspace group: the
// "Sessions in the Thread" switch (prd-sessions-in-the-thread S1, 0356).
// Experimental and off by default. It changes the room's layout for
// everyone on the server, so it is a person's switch (agents can't set it).

import { useCallback, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { patchWindowProjects } from '@/components/Settings/PinnedTabSettingRows'
import {
  isSessionsInThreadOn,
  SESSIONS_IN_THREAD_SETTINGS_ID,
  writeSessionsInThread,
} from '@/lib/sessions-in-thread-setting'
import { Tag, Toggle } from '@/components/ui'

export const SESSIONS_IN_THREAD_LABEL = 'Sessions in the Thread'

const HINT_OFF = 'Experimental. Each agent session keeps its own tab in the top bar.'
const HINT_ON =
  'Experimental. Sidecar sessions leave the top bar and are listed in the Chat tab, beside the Thread. Changes the layout for everyone on this server.'

export function SessionsInThreadSettingRow({
  project,
  scope,
}: {
  project: { id: string; path: string; sessionsInThread?: number }
  /** The server the workspace lives on. */
  scope: ServerScope
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const enabled = isSessionsInThreadOn(project)

  const toggle = useCallback(async (): Promise<void> => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await writeSessionsInThread(scope, project, !enabled, scope.isPrimary ? patchWindowProjects : null)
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
          aria-label={SESSIONS_IN_THREAD_LABEL}
          disabled={busy}
          data-settings-id={SESSIONS_IN_THREAD_SETTINGS_ID}
        />
      }
    >
      <div className={`${SETTING_ROW_LABEL} flex items-center gap-2`}>
        {SESSIONS_IN_THREAD_LABEL}
        <Tag tone="muted" data-experimental-tag="">
          Experimental
        </Tag>
      </div>
      <div className={SETTING_ROW_HINT}>{enabled ? HINT_ON : HINT_OFF}</div>
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
          {error}
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
