import React, { useEffect, useState } from 'react'
import { Button, Toggle } from '@/components/ui'
import { SettingRow } from '../controls/SettingControls'
import { settingsGet, settingsUpdate } from '@/lib/daemon-settings'

// ── 0.46.20 — "Let other K5-family apps connect" (cross-brand sign-in) ──
// Rosson's name and place: Settings → K2 Connect → Policies, beside
// "Connect agents across servers".
// The daemon owns the switch (`crossBrandClients`, k2-daemon
// cross_brand_clients.rs): Owner only, off by default, audited. On, the
// server's /boot-status tells another brand's app where its own sign-in
// address is, and logins through it from another brand's app are let in.
// Turning it ON needs the person's confirm here: the write carries
// `crossBrandClientsConfirmed`, which the daemon requires (the CLI can't
// turn it on). Turning it OFF signs those apps out; it asks first too.
// Thin client: it reads and writes the daemon setting only (host-aware, so
// on a remote server it changes that server).

export const CROSS_BRAND_KEY = 'crossBrandClients'
export const CROSS_BRAND_CONFIRM_KEY = 'crossBrandClientsConfirmed'
export const CROSS_BRAND_LABEL = 'Let other K5-family apps connect'
export const CROSS_BRAND_HINT =
  'People can add this server in another brand’s app of the same family and sign in with their login here. Your logins and roles still decide what they can do. Off by default.'
export const CROSS_BRAND_CONFIRM_ON =
  'Turn on sign-in from other brands’ apps? Anyone with a login on this server can then sign in to it from those apps, through this server’s own sign-in address.'
export const CROSS_BRAND_CONFIRM_OFF =
  'Turn off sign-in from other brands’ apps? People signed in from those apps are signed out now.'

type Pending = null | 'on' | 'off'

export function CrossBrandClientsRow(): React.JSX.Element {
  const [on, setOn] = useState<boolean | null>(null)
  const [pending, setPending] = useState<Pending>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    let live = true
    settingsGet()
      .then((s) => {
        if (live) setOn((s as unknown as Record<string, unknown>)[CROSS_BRAND_KEY] === true)
      })
      .catch((err: unknown) => {
        if (live) setError(`Couldn’t read this setting: ${String(err)}`)
      })
    return () => {
      live = false
    }
  }, [])

  const apply = async (want: boolean): Promise<void> => {
    setBusy(true)
    setError(null)
    try {
      const body: Record<string, unknown> = { [CROSS_BRAND_KEY]: want }
      if (want) body[CROSS_BRAND_CONFIRM_KEY] = true
      const res = (await settingsUpdate(body)) as unknown as Record<string, unknown>
      if (res[CROSS_BRAND_KEY] !== want) {
        throw new Error(`the server answered ${String(res[CROSS_BRAND_KEY])}`)
      }
      setOn(want)
    } catch (err) {
      setError(`Couldn’t change it: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setBusy(false)
      setPending(null)
    }
  }

  return (
    <SettingRow settingId="k2-connect.cross-brand-clients" label={CROSS_BRAND_LABEL} hint={CROSS_BRAND_HINT}>
      <div className="flex flex-col items-end gap-2" data-cross-brand-row>
        <Toggle
          checked={on === true}
          disabled={on === null || busy}
          onChange={(next) => setPending(next ? 'on' : 'off')}
          aria-label={CROSS_BRAND_LABEL}
        />
        {pending ? (
          <div className="flex max-w-[320px] flex-col items-end gap-2 text-right text-xs" data-cross-brand-confirm={pending}>
            <span className="text-[var(--color-text-primary)]">
              {pending === 'on' ? CROSS_BRAND_CONFIRM_ON : CROSS_BRAND_CONFIRM_OFF}
            </span>
            <div className="flex gap-2">
              <Button size="sm" variant="quiet" onClick={() => setPending(null)} disabled={busy}>
                Cancel
              </Button>
              <Button size="sm" variant="accent" onClick={() => void apply(pending === 'on')} disabled={busy}>
                {pending === 'on' ? 'Turn on' : 'Turn off'}
              </Button>
            </div>
          </div>
        ) : null}
        {error ? (
          <span className="max-w-[320px] text-right text-xs text-[var(--color-status-error-text)]" role="alert">
            {error}
          </span>
        ) : null}
      </div>
    </SettingRow>
  )
}
