import React, { useEffect, useState } from 'react'

import { Button, DialogCloseButton, DialogScrim, Tag, Toggle, useDialogCancel } from '@/components/ui'
import { floatMaterial } from '@/components/ui/float-material'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'
import { ConfirmStep } from './DataSourceConfirm'
import type { SettingEntry } from '../searchManifest'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { DaemonHttpError, httpStatusOf } from '@/lib/daemon-http-error'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'

// Settings → General → Advanced: "Agents can use sudo without a password"
// (prd-agent-toolchains-v1 §2.7). The truth is the server's: `GET
// /cli/server-login/status` (`nopasswd`: off, on, or on-outside when a
// sudoers.d file the server didn't write already gives the user
// NOPASSWD:ALL). Owner only: everyone else sees it read-only, and a login
// that may not read it (403), an older server (404) or a server with no
// root helper (macOS) shows nothing. Turning it on shows the warning first;
// the owner check (ConfirmStep) follows when the server asks for it. Off
// removes only the server's own file; a file it didn't write stays, and
// the row says so.

export const SUDO_NOPASSWD_LABEL = 'Agents can use sudo without a password'
export const SUDO_NOPASSWD_HINT = "Agents that aren't fenced can run any command as root, with no card."
export const SUDO_NOPASSWD_WARNING = `Agents will have full control of this server: they can change anything, read any file and turn off ${PRODUCT_NAME}'s protections. Fenced agents still have no root.`
export const SUDO_NOPASSWD_OUTSIDE = `On (set outside ${PRODUCT_NAME})`
const OWNER_ONLY = 'Only the owner of this server can change this.'

export const SUDO_NOPASSWD_MANIFEST: SettingEntry[] = [
  { id: 'general.agents-sudo-nopasswd', section: 'general', group: 'Advanced', label: SUDO_NOPASSWD_LABEL, description: `${SUDO_NOPASSWD_HINT} Off by default. Owner only. Linux.`, keywords: ['sudo', 'root', 'password', 'nopasswd', 'agents', 'install', 'apt', 'admin', 'fence', 'fenced'] },
]

export interface ServerLoginStatus {
  user?: string | null
  nopasswd?: string
  nopasswdOutside?: string[]
  helper?: boolean
}

interface Whoami {
  owner?: boolean
  role?: string
}

/** The files that give sudo with no password and aren't the server's own. */
function outsideFiles(s: ServerLoginStatus | null): string[] {
  return Array.isArray(s?.nopasswdOutside) ? s.nopasswdOutside.filter((f): f is string => typeof f === 'string' && f !== '') : []
}

/** The line after turning the switch off while another file still grants it. */
export function stillOnLine(files: string[], user: string | null | undefined): string {
  const who = user && user.trim() ? user.trim() : 'this server’s user'
  return `Still on: ${files.join(' and ')} ${files.length === 1 ? 'gives' : 'give'} ${who} sudo without a password. ${PRODUCT_NAME} didn't write ${files.length === 1 ? 'it' : 'them'} and won't change ${files.length === 1 ? 'it' : 'them'}; remove ${files.length === 1 ? 'it' : 'them'} yourself if you want sudo to ask for the password.`
}

/** The owner check the server asked for, or null for any other refusal. */
function presenceAsk(err: unknown): { action: string; secretId: string } | null {
  if (!(err instanceof DaemonHttpError)) return null
  if (err.code !== 'vault_presence_required' && err.code !== 'vault_confirm_required') return null
  const body = err.body as { confirm?: { action?: unknown; secretId?: unknown } } | null
  const c = body?.confirm
  if (c?.action !== 'agents-nopasswd' || typeof c.secretId !== 'string' || c.secretId === '') return null
  return { action: c.action, secretId: c.secretId }
}

/** The server's own words for a refusal (`message`), else the error's. */
function refusalText(err: unknown): string {
  if (err instanceof DaemonHttpError) {
    const body = err.body as { message?: unknown } | null
    if (typeof body?.message === 'string' && body.message.trim()) return body.message.trim()
  }
  return err instanceof Error ? err.message : String(err)
}

type Sheet = { step: 'warn' } | { step: 'confirm'; secretId: string } | null

function TurnOnSheet({
  scope,
  sheet,
  busy,
  error,
  onYes,
  onToken,
  onCancel,
}: {
  scope: ServerScope
  sheet: Exclude<Sheet, null>
  busy: boolean
  error: string | null
  onYes: () => void
  onToken: (token: string) => void
  onCancel: () => void
}): React.JSX.Element {
  const cancel = useDialogCancel(onCancel)
  return (
    <DialogScrim zIndex={70} className="flex items-center justify-center no-drag">
      <div
        role="dialog"
        aria-modal="true"
        aria-label={SUDO_NOPASSWD_LABEL}
        data-testid="sudo-nopasswd-sheet"
        {...floatMaterial('dialog')}
        className="w-[440px] max-w-[calc(var(--k2-vw)*0.92)] border border-[var(--color-border)] bg-[var(--color-bg-surface)] [box-shadow:var(--shadow-5)]"
        {...cancel}
      >
        <div className="px-5 pt-5 pb-4 space-y-3">
          <div className="flex items-start justify-between gap-2">
            <h2 className="text-sm font-medium text-[var(--color-text-primary)]">Turn on sudo without a password?</h2>
            <DialogCloseButton className="-mt-3 -mr-3" onClick={onCancel} />
          </div>
          <p className="text-xs text-[var(--color-text-secondary)] leading-relaxed" data-testid="sudo-nopasswd-warning">
            {SUDO_NOPASSWD_WARNING}
          </p>
          {error ? (
            <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
              {error}
            </p>
          ) : null}
          {sheet.step === 'warn' ? (
            <div className="flex justify-end gap-2 pt-1">
              <Button variant="quiet" onClick={onCancel} disabled={busy}>
                Cancel
              </Button>
              <Button variant="danger" onClick={onYes} disabled={busy} data-testid="sudo-nopasswd-yes">
                Turn on
              </Button>
            </div>
          ) : (
            <ConfirmStep scope={scope} action="agents-nopasswd" secretId={sheet.secretId} label="sudo without a password for agents" onToken={onToken} onCancel={onCancel} />
          )}
        </div>
      </div>
    </DialogScrim>
  )
}

/** `scope` = the focused server (General passes its primary scope). */
export function AgentsSudoNoPasswordRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const [status, setStatus] = useState<ServerLoginStatus | null>(null)
  const [hidden, setHidden] = useState(false)
  const [who, setWho] = useState<Whoami | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [stillOn, setStillOn] = useState<string | null>(null)
  const [sheet, setSheet] = useState<Sheet>(null)
  const [sheetError, setSheetError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()

  useEffect(() => {
    let live = true
    void daemonCliGet<Whoami>(scope, 'auth/whoami')
      .then((w) => {
        if (live) setWho(w)
      })
      .catch(() => undefined)
    daemonCliGet<ServerLoginStatus>(scope, 'server-login/status')
      .then((s) => {
        if (!live) return
        // No root helper (macOS, or not installed) and nothing on: nothing to set here.
        if (s.helper === false && (s.nopasswd ?? 'off') === 'off') setHidden(true)
        else setStatus(s)
      })
      .catch((e) => {
        if (!live) return
        const st = httpStatusOf(e)
        if (st === 403 || st === 404) setHidden(true)
        else setError(`Couldn't read this setting: ${refusalText(e)}`)
      })
    return () => {
      live = false
    }
  }, [scope])

  if (hidden || (!status && !error)) return null

  const isOwner = !!who && (who.owner === true || who.role === 'owner')
  const word = status?.nopasswd ?? 'off'
  const files = outsideFiles(status)
  const outside = word === 'on-outside'
  const on = word === 'on'

  const send = async (body: Record<string, unknown>): Promise<ServerLoginStatus> =>
    daemonCliPost<ServerLoginStatus & { stillGrantedBy?: string[] }>(scope, 'server-login/agents-nopasswd', body)

  const landed = (s: ServerLoginStatus & { stillGrantedBy?: string[] }): void => {
    setStatus(s)
    const still = Array.isArray(s.stillGrantedBy) ? s.stillGrantedBy.filter((f) => typeof f === 'string' && f !== '') : []
    setStillOn(still.length > 0 ? stillOnLine(still, s.user) : null)
    save.saved()
  }

  const turnOn = async (body: Record<string, unknown>): Promise<void> => {
    setBusy(true)
    setSheetError(null)
    try {
      landed(await send(body))
      setSheet(null)
    } catch (e) {
      const ask = presenceAsk(e)
      if (ask && !('confirmToken' in body)) setSheet({ step: 'confirm', secretId: ask.secretId })
      else setSheetError(`Nothing changed: ${refusalText(e)}`)
    } finally {
      setBusy(false)
    }
  }

  const turnOff = async (): Promise<void> => {
    setBusy(true)
    setError(null)
    save.reset()
    try {
      landed(await send({ on: false }))
    } catch (e) {
      save.failed(new Error(refusalText(e)))
    } finally {
      setBusy(false)
    }
  }

  const flip = (): void => {
    if (!isOwner || busy || outside) return
    setStillOn(null)
    if (on) void turnOff()
    else {
      setSheetError(null)
      setSheet({ step: 'warn' })
    }
  }

  const control = outside ? (
    <Tag tone="warn" data-testid="sudo-nopasswd-outside">{SUDO_NOPASSWD_OUTSIDE}</Tag>
  ) : (
    <>
      <SaveNote state={save.state} />
      <Toggle checked={on} onChange={flip} disabled={!isOwner || busy || !status} aria-label={SUDO_NOPASSWD_LABEL} />
    </>
  )

  return (
    <>
      <SettingSwitchRow settingId="general.agents-sudo-nopasswd" testId="sudo-nopasswd-row" control={control}>
        <div className={SETTING_ROW_LABEL}>{SUDO_NOPASSWD_LABEL}</div>
        <div className={SETTING_ROW_HINT}>{SUDO_NOPASSWD_HINT}</div>
        {outside ? (
          <div className={SETTING_ROW_HINT} data-testid="sudo-nopasswd-files">
            Set by {files.join(' and ')}. {PRODUCT_NAME} didn&rsquo;t write {files.length === 1 ? 'it' : 'them'} and won&rsquo;t change {files.length === 1 ? 'it' : 'them'}.
          </div>
        ) : null}
        {status && !isOwner && !outside ? <div className={SETTING_ROW_HINT}>{OWNER_ONLY}</div> : null}
        {stillOn ? (
          <p role="status" className="type-hint text-[var(--color-status-warn-text)] mt-1 leading-relaxed max-w-[75ch]" data-testid="sudo-nopasswd-still-on">
            {stillOn}
          </p>
        ) : null}
        {error ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
            {error}
          </p>
        ) : null}
        {typeof save.state === 'object' ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
            Couldn&rsquo;t change it: {save.state.error.replace(/[.\s]+$/, '')}. Nothing changed.
          </p>
        ) : null}
      </SettingSwitchRow>
      {sheet ? (
        <TurnOnSheet
          scope={scope}
          sheet={sheet}
          busy={busy}
          error={sheetError}
          onYes={() => void turnOn({ on: true, confirm: 'yes' })}
          onToken={(t) => void turnOn({ on: true, confirm: 'yes', confirmToken: t })}
          onCancel={() => {
            setSheet(null)
            setSheetError(null)
          }}
        />
      ) : null}
    </>
  )
}
