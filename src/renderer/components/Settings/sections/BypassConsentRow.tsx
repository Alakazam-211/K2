// Workspace settings → Agent: Claude's bypass-permissions question, accepted
// for this agent or not (plan 4b v6). The daemon owns the record
// (`/cli/agent-access/bypass-consent`); this row reads it and asks.
//
//   accepted:     "Claude starts in bypass-permissions mode without asking"
//                 "Accepted on {date} by {who}"      [Ask again]
//   not accepted: "Claude asks before running in bypass-permissions mode"
//                 "It asks once, in its terminal."   [Accept]
//
// Accept first says what the mode does, as the Kessel sheet does (its last
// line names this row), with the same two answers of equal weight (neither
// focused). Shown for an agent that runs
// Claude, or one that has an accept to take back; a daemon without the
// route shows nothing. A person below the floor sees the line without
// buttons (the daemon's `canDecide`).

import { useCallback, useEffect, useId, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { Button } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { daemonErrorText } from '@/lib/daemon-error'
import { harnessLabel } from '@/lib/pinned-harness'
import {
  BYPASS_CONSENT_ACCEPT,
  BYPASS_CONSENT_ASKS_LINE,
  BYPASS_CONSENT_ASK_AGAIN,
  BYPASS_CONSENT_NOT_NOW,
  acceptBypassConsent,
  askBypassConsentAgain,
  bypassConsentAcceptLabel,
  bypassConsentAcceptedLine,
  bypassConsentHeading,
  bypassConsentRowBody,
  bypassConsentRowLabel,
  readBypassConsent,
  type BypassConsentState,
} from '@/lib/bypass-consent'

export function BypassConsentRow({
  scope,
  workspace,
  agentName,
}: {
  scope: ServerScope
  /** The workspace's id (or handle, or path). */
  workspace: string
  /** The agent's name, as the words say it ("Let {agent} work…"). */
  agentName: string
}): React.JSX.Element | null {
  const [state, setState] = useState<BypassConsentState | null>(null)
  const [asking, setAsking] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const headingId = useId()

  useEffect(() => {
    let live = true
    setState(null)
    setAsking(false)
    readBypassConsent(scope, workspace)
      .then((s) => {
        if (live) setState(s)
      })
      .catch(() => {
        // An older daemon (no route) or no answer: no row.
      })
    return () => {
      live = false
    }
  }, [scope, workspace])

  const change = useCallback(
    async (accept: boolean): Promise<void> => {
      if (busy) return
      setBusy(true)
      setError(null)
      try {
        const next = accept ? await acceptBypassConsent(scope, workspace) : await askBypassConsentAgain(scope, workspace)
        if (next) setState(next)
        setAsking(false)
      } catch (e) {
        setError(daemonErrorText(e))
      } finally {
        setBusy(false)
      }
    },
    [busy, scope, workspace],
  )

  if (!state || !(state.applies || state.accepted)) return null
  const tool = harnessLabel(state.tool)
  const line = state.accepted ? bypassConsentAcceptedLine(state.at, state.by) : BYPASS_CONSENT_ASKS_LINE

  return (
    <SettingSwitchRow
      settingId="projects.bypass-consent"
      control={
        state.canDecide && !asking ? (
          state.accepted ? (
            <Button variant="quiet" onClick={() => void change(false)} disabled={busy} data-testid="bypass-consent-ask-again">
              {BYPASS_CONSENT_ASK_AGAIN}
            </Button>
          ) : (
            <Button variant="quiet" onClick={() => setAsking(true)} disabled={busy} data-testid="bypass-consent-accept">
              {BYPASS_CONSENT_ACCEPT}
            </Button>
          )
        ) : null
      }
    >
      <div className={SETTING_ROW_LABEL} data-testid="bypass-consent-title">
        {bypassConsentRowLabel(tool, state.accepted)}
      </div>
      <div className={SETTING_ROW_HINT} data-testid="bypass-consent-line">
        {line}
      </div>
      {asking ? (
        <div role="group" aria-labelledby={headingId} className="mt-2 space-y-2" data-testid="bypass-consent-ask">
          <div id={headingId} className={SETTING_ROW_LABEL}>
            {bypassConsentHeading(agentName)}
          </div>
          <div className={SETTING_ROW_HINT} data-testid="bypass-consent-body">
            {bypassConsentRowBody(tool, agentName)}
          </div>
          <div className="flex flex-wrap gap-1.5">
            <Button variant="quiet" onClick={() => void change(true)} disabled={busy} data-testid="bypass-consent-confirm">
              {bypassConsentAcceptLabel(agentName)}
            </Button>
            <Button variant="quiet" onClick={() => setAsking(false)} disabled={busy} data-testid="bypass-consent-not-now">
              {BYPASS_CONSENT_NOT_NOW}
            </Button>
          </div>
        </div>
      ) : null}
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
          {error}
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
