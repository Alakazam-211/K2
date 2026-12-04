// The vault confirm a person gives before a secret is bound to a source
// (contract-sources-v1 §4.3, §8) [GV43]. Owner: B2.
//
// `vault/confirm/start` names the methods this caller has: on a Mac desktop
// the Mac's own sheet (`local-auth`); over a Connect login the login's
// password; otherwise the vault password. The token is bound to the action
// (`source-secret` / `source-batch`) and to the id (the source id, or the
// batch hash), works once, within 60 seconds. The password lives in the
// field until submit, then it's gone.

import { Input } from '@/components/ui'
import React, { useEffect, useRef, useState } from 'react'
import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { btn, input, muted, danger, sourcesErrorText } from './data-sources-ui'
import { confirmPasswordLabel, LoginUsernameField, readConfirmIdentity, scopeServerName, type ConfirmIdentity } from './confirm-password-ui'
import { NO_CONFIRM_YET, passwordMethodOf } from '@/lib/confirm-methods'

type Step = { step: 'starting' } | { step: 'mac' } | { step: 'password'; method: string; who: ConfirmIdentity } | { step: 'failed'; text: string }

export interface ConfirmStepProps {
  scope: ServerScope
  /** `garden-guests`: a Garden widget's guest-rooms change (RS-A15).
   *  `app-approve` / `node-admin` / `vault-move` / `chat-owner-handoff` / `sew-rollback-data-loss` / `vault-share-service` /
   *  `apps-chat-key` / `sew-space-governance` / `sew-recording-enable` / `apps-recording` /
   *  `voice-recording-start-level` / `voice-recording-dm` / `vault-owner-confirm`: a permission card's
   *  confirm action (the same confirm Settings asks, prd-agent-settings-cards-v1 §17.4).
   *  `app-handover`: giving an App to a workspace (Settings → Apps).
   *  `handoff-send`: letting an agent send a person-given secret to another
   *  server (Settings → Workspaces → Permissions; the secret's id).
   *  `admin-agents` / `admin-agent`: turning a K5 Admin Agent on (Kessel's
   *  setup, the server switch, one agent's): the person's own sign-in
   *  password, never the vault one.
   *  `agents-nopasswd`: turning on "Agents can use sudo without a password"
   *  (Settings → General → Advanced; secretId `agents-nopasswd:on`).
   *  `sudo-run`: a `sudo.run` permission card's Allow (one root command,
   *  once; secretId = the request's display id). */
  action:
    | 'source-secret'
    | 'source-batch'
    | 'garden-guests'
    | 'app-approve'
    | 'node-admin'
    | 'vault-move'
    | 'app-handover'
    | 'chat-owner-handoff'
    | 'sew-rollback-data-loss'
    | 'vault-share-service'
    | 'apps-chat-key'
    | 'sew-space-governance'
    | 'sew-recording-enable'
    | 'apps-recording'
    | 'voice-recording-start-level'
    | 'voice-recording-dm'
    | 'vault-owner-confirm'
    | 'agent-access-on'
    | 'handoff-send'
    | 'admin-agents'
    | 'admin-agent'
    | 'agents-nopasswd'
    | 'sudo-run'
  /** The source id, the batch hash, or the guest-rooms change's id. */
  secretId: string
  /** Shown in the Mac's sheet ("source secret deploys"). */
  label: string
  onToken: (token: string) => void
  onCancel: () => void
  /** Focus the password field when it shows (the "Confirm it's you" sheet,
   *  where typing it is the only thing to do). Enter submits, Esc cancels. */
  autoFocus?: boolean
}

/** Starts on mount; calls `onToken` with a fresh confirm token. */
export function ConfirmStep({ scope, action, secretId, label, onToken, onCancel, autoFocus = false }: ConfirmStepProps): React.JSX.Element {
  const [state, setState] = useState<Step>({ step: 'starting' })
  const [hasPw, setHasPw] = useState(false)
  /** The daemon's own words for what this confirm approves (`confirmText`:
   *  an agent's switches and the agent, a plan), shown before any check. */
  const [approves, setApproves] = useState<string | null>(null)
  const pwRef = useRef<HTMLInputElement>(null)
  const started = useRef(false)

  const finish = async (method: string, password?: string): Promise<void> => {
    const r = await daemonCliPost<{ token: string }>(scope, 'vault/confirm/finish', {
      action,
      secretId,
      method,
      label,
      ...(password !== undefined ? { password } : {}),
    })
    onToken(r.token)
  }

  useEffect(() => {
    if (started.current) return
    started.current = true
    void (async () => {
      try {
        const res = await daemonCliPost<{ methods: string[]; confirmText?: unknown }>(scope, 'vault/confirm/start', { action, secretId })
        const { methods } = res
        if (typeof res.confirmText === 'string' && res.confirmText.trim() !== '') setApproves(res.confirmText.trim())
        if (methods.includes('local-auth')) {
          setState({ step: 'mac' })
          await finish('local-auth')
          return
        }
        const pw = passwordMethodOf(methods)
        if (pw) {
          setState({ step: 'password', method: pw, who: readConfirmIdentity(res) })
          return
        }
        setState({
          step: 'failed',
          text: NO_CONFIRM_YET,
        })
      } catch (e) {
        setState({ step: 'failed', text: sourcesErrorText(e) })
      }
    })()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const showsPassword = state.step === 'password'
  useEffect(() => {
    if (autoFocus && showsPassword) pwRef.current?.focus()
  }, [autoFocus, showsPassword])

  const submit = async (method: string): Promise<void> => {
    const el = pwRef.current
    if (!el) return
    const pw = el.value
    el.value = ''
    setHasPw(false)
    try {
      await finish(method, pw)
    } catch (e) {
      setState({ step: 'failed', text: sourcesErrorText(e) })
    }
  }

  return (
    <div className="space-y-1.5" data-testid="sources-confirm">
      {approves && (
        <p className="type-hint" data-testid="sources-confirm-approves">
          You approve: {approves}
        </p>
      )}
      {state.step === 'starting' && <p className={`type-hint ${muted}`}>Asking the vault…</p>}
      {state.step === 'mac' && <p className={`type-hint ${muted}`}>Confirm on your Mac.</p>}
      {state.step === 'password' && (
        <form
          className="flex flex-col gap-1.5 max-w-sm"
          onSubmit={(e) => {
            e.preventDefault()
            void submit(state.method)
          }}
        >
          <LoginUsernameField method={state.method} who={state.who} testId="sources-confirm-username" />
          <label className={`type-hint ${muted}`}>
            {confirmPasswordLabel(state.method, state.who, scopeServerName(scope))}
            <Input
              ref={pwRef}
              type="password"
              autoComplete="current-password"
              data-testid="sources-confirm-password"
              onChange={(e) => setHasPw(e.currentTarget.value !== '')}
              className={`${input} mt-1`}
            />
          </label>
          <div className="flex gap-1.5">
            <button type="submit" className={btn} disabled={!hasPw}>
              Confirm
            </button>
            <button type="button" className={btn} onClick={onCancel}>
              Cancel
            </button>
          </div>
        </form>
      )}
      {state.step === 'failed' && (
        <div className="space-y-1">
          <p className={`type-hint ${danger}`} role="alert">
            {state.text}
          </p>
          <button type="button" className={btn} onClick={onCancel}>
            Back
          </button>
        </div>
      )}
    </div>
  )
}
