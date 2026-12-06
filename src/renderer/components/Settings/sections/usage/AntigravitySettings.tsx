// Settings → Language Models → Usage: the server's two Antigravity switches
// (research-antigravity-usage-v1; Rosson 2026-12-05).
//   - "Show Antigravity limits" (on by default; off on a Mac server until a
//     signed-in run shows agy never asks for the Keychain): the daemon runs the
//     person's own `agy usage --json` at most every 15 minutes and the usage
//     bar shows the 5-hour and weekly limits, Gemini and Claude/GPT apart.
//   - "Read Antigravity token history" (off by default): the token ledger
//     reads agy's local history files for this page.
// The daemon owns both switches and what they see (`GET
// /cli/usage/antigravity`); this card renders that and sends the owner's
// flip (`POST /cli/usage/antigravity/set`). Anyone else sees the switches
// read-only. A daemon without the route leaves the card out.

import React, { useCallback, useEffect, useState } from 'react'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { errorMessage } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'
import { Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow, SettingsGroup } from '../../controls/SettingControls'

export const AGY_ROUTE = 'usage/antigravity'
export const AGY_SET_ROUTE = 'usage/antigravity/set'

export interface AntigravityStatus {
  airgap: boolean
  limits: {
    enabled: boolean
    /** The server's default for the switch: false on a Mac for now. */
    defaultOn: boolean
    agy: { found: boolean; version: string | null; supported: boolean | null; minVersion: string }
  }
  tokens: { enabled: boolean; unreadable: { file: string; reason: string }[] }
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v)
}

/** The daemon's body as a status, or null when it isn't that shape. */
export function parseAntigravityStatus(raw: unknown): AntigravityStatus | null {
  if (!isRecord(raw) || !isRecord(raw.limits) || !isRecord(raw.tokens)) return null
  const agy = isRecord(raw.limits.agy) ? raw.limits.agy : {}
  const unreadable = Array.isArray(raw.tokens.unreadable)
    ? raw.tokens.unreadable.filter(isRecord).map((u) => ({ file: String(u.file ?? ''), reason: String(u.reason ?? '') }))
    : []
  return {
    airgap: raw.airgap === true,
    limits: {
      enabled: raw.limits.enabled === true,
      defaultOn: raw.limits.defaultOn !== false,
      agy: {
        found: agy.found === true,
        version: typeof agy.version === 'string' ? agy.version : null,
        supported: typeof agy.supported === 'boolean' ? agy.supported : null,
        minVersion: typeof agy.minVersion === 'string' ? agy.minVersion : '1.5.22',
      },
    },
    tokens: { enabled: raw.tokens.enabled === true, unreadable },
  }
}

/** The line under "Show Antigravity limits": what the server sees now. */
export function limitsNote(s: AntigravityStatus): string {
  if (!s.limits.enabled) return 'Off: agy is never run for limits.'
  if (s.airgap) return 'Air-gap mode is on: limits are not checked.'
  if (!s.limits.agy.found) return 'agy is not installed on this server, so there is nothing to show.'
  if (s.limits.agy.supported === false) return `Needs agy ${s.limits.agy.minVersion} or newer (this server has ${s.limits.agy.version}).`
  return s.limits.agy.version ? `Using agy ${s.limits.agy.version}.` : 'Checked at most every 15 minutes.'
}

/** Under the limits switch when the server starts it off (a Mac, for now). */
export const MAC_DEFAULT_NOTE = 'Off by default on Mac until we’ve confirmed it never asks for your Keychain.'

export function AntigravitySettings({ scope, canEdit }: { scope: ServerScope; canEdit: boolean }): React.JSX.Element | null {
  const [status, setStatus] = useState<AntigravityStatus | null>(null)
  const [missing, setMissing] = useState(false)
  const [busy, setBusy] = useState<'limits' | 'tokens' | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    let live = true
    daemonCliGet<unknown>(scope, AGY_ROUTE)
      .then((raw) => {
        if (live) setStatus(parseAntigravityStatus(raw))
      })
      .catch(() => {
        // An older daemon (no route) or a refusal: no card.
        if (live) setMissing(true)
      })
    return () => {
      live = false
    }
  }, [scope])

  const flip = useCallback(
    async (key: 'limits' | 'tokens', next: boolean) => {
      setBusy(key)
      setError(null)
      try {
        const raw = await daemonCliPost<unknown>(scope, AGY_SET_ROUTE, { [key]: next })
        const parsed = parseAntigravityStatus(raw)
        if (parsed) setStatus(parsed)
      } catch (err) {
        setError(errorMessage(err))
      } finally {
        setBusy(null)
      }
    },
    [scope],
  )

  if (missing || status === null) return null
  const bad = status.tokens.unreadable.length
  return (
    <div data-testid="usage-antigravity">
      <SettingsGroup title="Antigravity" hint="Google Antigravity (agy) on this server: its limits in the usage bar, and its tokens on this page." card>
        <SettingSwitchRow
          testId="usage-antigravity-limits"
          settingId="token-usage.antigravity-limits"
          control={
            <Toggle
              checked={status.limits.enabled}
              disabled={!canEdit || busy !== null}
              aria-label="Show Antigravity limits"
              onChange={(next) => void flip('limits', next)}
            />
          }
        >
          <div className={SETTING_ROW_LABEL}>Show Antigravity limits</div>
          <p className={SETTING_ROW_HINT}>
            Runs your own agy usage on this server, as you and with your own sign-in, at most every 15 minutes and only when something changed. Never
            calls Google itself and never reads agy’s sign-in.
          </p>
          {status.limits.defaultOn ? null : (
            <p className={SETTING_ROW_HINT} data-testid="usage-antigravity-mac-default">
              {MAC_DEFAULT_NOTE}
            </p>
          )}
          <p className={SETTING_ROW_HINT} data-testid="usage-antigravity-limits-note">
            {limitsNote(status)}
          </p>
        </SettingSwitchRow>
        <SettingSwitchRow
          testId="usage-antigravity-tokens"
          settingId="token-usage.antigravity-tokens"
          control={
            <Toggle
              checked={status.tokens.enabled}
              disabled={!canEdit || busy !== null}
              aria-label="Read Antigravity token history"
              onChange={(next) => void flip('tokens', next)}
            />
          }
        >
          <div className={SETTING_ROW_LABEL}>Read Antigravity token history</div>
          <p className={SETTING_ROW_HINT}>
            Reads agy’s own history files on this server, read-only, and counts each request’s tokens per workspace on this page. Nothing leaves
            this server and no message text is kept.
          </p>
          {status.tokens.enabled && bad > 0 ? (
            <p className={SETTING_ROW_HINT} data-testid="usage-antigravity-unreadable">
              Some Antigravity history couldn’t be read ({bad} {bad === 1 ? 'file' : 'files'}, from an agy version this server doesn’t know yet).
            </p>
          ) : null}
        </SettingSwitchRow>
        {!canEdit ? (
          <p className={`${SETTING_ROW_HINT} px-4 pb-3`} data-testid="usage-antigravity-owner-only">
            Only this server’s owner changes these.
          </p>
        ) : null}
        {error ? (
          <p className="type-hint text-[var(--color-status-error-soft)] px-4 pb-3" data-testid="usage-antigravity-error">
            {error}
          </p>
        ) : null}
      </SettingsGroup>
    </div>
  )
}
