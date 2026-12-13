import React, { useEffect, useState } from 'react'
import { Tag, Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'
import type { SettingEntry } from '../searchManifest'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { DaemonHttpError, httpStatusOf } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'

// Settings → General → Advanced: "Get beta updates" (the daemon's
// `betaUpdates` setting, k2_client::update_channel). On: this server's
// daemon and its desktop app take test releases (x.y.z-rc.N) as they come
// out, then each release, from the beta feed. Off: releases only, exactly as
// before. Off by default; on by default in a test release (until someone
// turns it off). The truth is the server's: `GET /cli/daemon/update/channel`
// says what the updaters read. Owner or Admin change it (`POST
// /cli/settings/update {"betaUpdates": …}`); everyone else sees it read-only.
// A server without the route (older) or without a beta channel (another
// brand) shows nothing. A package install (apt, dnf, pacman) shows the row
// off and disabled, and says its updates come from the package manager.

export const BETA_UPDATES_LABEL = 'Get beta updates'
export const BETA_UPDATES_HINT = 'Get test releases before everyone else. They may have rough edges.'
export const BETA_UPDATES_RC_DEFAULT = 'On because this is a test release.'
export const BETA_UPDATES_OFF_NOTE = 'Turning it off keeps the version you have until the next release.'
const MANAGERS_ONLY = 'Only the owner or an admin of this server can change this.'
export const BETA_UPDATES_PACKAGE_NOTE =
  "This server was installed with a package manager (apt, dnf or pacman), so its updates come from there. Beta updates don't apply to it."

/** Fired on `window` after a write lands, so the version row's tag follows. */
export const UPDATE_CHANNEL_EVENT = 'k2:update-channel'

export const BETA_UPDATES_MANIFEST: SettingEntry[] = [
  {
    id: 'general.beta-updates',
    section: 'general',
    group: 'Advanced',
    label: BETA_UPDATES_LABEL,
    description: `${BETA_UPDATES_HINT} Off by default. Owner or Admin.`,
    keywords: ['beta', 'test', 'release candidate', 'rc', 'preview', 'early', 'update', 'channel', 'prerelease'],
  },
]

/** `GET /cli/daemon/update/channel`. */
export interface UpdateChannel {
  channel: 'stable' | 'beta'
  beta: boolean
  /** A person chose (the key is in the settings file). */
  set: boolean
  /** The build's default when no one chose (on in a test release). */
  default: boolean
  /** The brand has a beta channel at all. */
  available: boolean
  /** False on a package install (its package manager updates it; always
   *  stable). Absent from an older server: true. */
  appliesHere?: boolean
}

interface Whoami {
  owner?: boolean
  role?: string
}

/** The server's channel, or null: an older server (404), a login that may
 *  not read it (403), or an answer that isn't one. */
export async function readUpdateChannel(scope: ServerScope): Promise<UpdateChannel | null> {
  try {
    const c = await daemonCliGet<UpdateChannel>(scope, 'daemon/update/channel')
    if (!c || typeof c.beta !== 'boolean' || typeof c.available !== 'boolean') return null
    return c
  } catch (e) {
    const st = httpStatusOf(e)
    if (st === 403 || st === 404) return null
    throw e
  }
}

/** The server's own words for a refusal, else the error's. */
function refusalText(err: unknown): string {
  if (err instanceof DaemonHttpError) {
    const body = err.body as { error?: unknown; message?: unknown } | null
    if (typeof body?.error === 'string' && body.error.trim()) return body.error.trim()
    if (typeof body?.message === 'string' && body.message.trim()) return body.message.trim()
  }
  return err instanceof Error ? err.message : String(err)
}

export function BetaUpdatesRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const [channel, setChannel] = useState<UpdateChannel | null>(null)
  const [hidden, setHidden] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [who, setWho] = useState<Whoami | null>(null)
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()

  useEffect(() => {
    let live = true
    void daemonCliGet<Whoami>(scope, 'auth/whoami')
      .then((w) => {
        if (live) setWho(w)
      })
      .catch(() => undefined)
    readUpdateChannel(scope)
      .then((c) => {
        if (!live) return
        if (!c || !c.available) setHidden(true)
        else setChannel(c)
      })
      .catch((e) => {
        if (live) setError(`Couldn't read this setting: ${refusalText(e)}`)
      })
    return () => {
      live = false
    }
  }, [scope])

  if (hidden || (!channel && !error)) return null

  const applies = channel?.appliesHere !== false
  const canChange = applies && !!who && (who.owner === true || who.role === 'owner' || who.role === 'admin')
  const on = channel?.beta ?? false

  const flip = (): void => {
    if (!canChange || busy || !channel) return
    const next = !on
    setBusy(true)
    setError(null)
    save.reset()
    daemonCliPost(scope, 'settings/update', { betaUpdates: next })
      .then(() => readUpdateChannel(scope))
      .then((c) => {
        if (c) setChannel(c)
        save.saved()
        window.dispatchEvent(new Event(UPDATE_CHANNEL_EVENT))
      })
      .catch((e: unknown) => save.failed(new Error(refusalText(e))))
      .finally(() => setBusy(false))
  }

  return (
    <SettingSwitchRow
      settingId="general.beta-updates"
      testId="beta-updates-row"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle checked={on} onChange={flip} disabled={!canChange || busy || !channel} aria-label={BETA_UPDATES_LABEL} />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{BETA_UPDATES_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{BETA_UPDATES_HINT}</div>
      {channel && on && !channel.set && channel.default ? (
        <div className={SETTING_ROW_HINT} data-testid="beta-updates-rc-default">
          {BETA_UPDATES_RC_DEFAULT}
        </div>
      ) : null}
      {channel && on && canChange ? <div className={SETTING_ROW_HINT}>{BETA_UPDATES_OFF_NOTE}</div> : null}
      {channel && !applies ? (
        <div className={SETTING_ROW_HINT} data-testid="beta-updates-package">
          {BETA_UPDATES_PACKAGE_NOTE}
        </div>
      ) : null}
      {channel && applies && who && !canChange ? <div className={SETTING_ROW_HINT}>{MANAGERS_ONLY}</div> : null}
      {error ? (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
          {error}
        </p>
      ) : null}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

/** "Beta" beside the app's version while this computer's updates come
 *  from the beta feed (`scope`: this computer's own server, whose setting
 *  the app's updater reads). Nothing otherwise, and nothing when the server
 *  can't say. Follows a flip of the switch at once. */
export function BetaChannelTag({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const [beta, setBeta] = useState(false)
  useEffect(() => {
    let live = true
    const read = (): void => {
      readUpdateChannel(scope)
        .then((c) => {
          if (live) setBeta(!!c && c.available && c.beta)
        })
        .catch(() => {
          if (live) setBeta(false)
        })
    }
    read()
    window.addEventListener(UPDATE_CHANNEL_EVENT, read)
    return () => {
      live = false
      window.removeEventListener(UPDATE_CHANNEL_EVENT, read)
    }
  }, [scope])
  if (!beta) return null
  return (
    <Tag tone="neutral" title="Test releases come here as they come out, then each release." data-testid="beta-channel-tag">
      Beta updates
    </Tag>
  )
}
