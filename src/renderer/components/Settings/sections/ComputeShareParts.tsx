// Settings → Compute: share a node by offering it
// (prd-compute-share-by-assign-v1 §5.4, 0.46.20, Beta).
//
// Daemon-first: the daemon builds every card's words from fields, decides
// who may file, accept or leave, and holds every offer for the owner's
// in-person approval (it lands in Waiting for you). This page only sends
// the gestures and shows what the daemon answers.
//
//   - ShareDialog: on a node this server owns (the Servers panel).
//   - OffersList: the node's offers beside its servers, with Withdraw.
//   - SharedWithYou: offers made to this server and nodes shared with it,
//     Accept / Decline / Leave, and the two switches.

import React, { useCallback, useEffect, useState } from 'react'
import { Button, Callout, Input, Radio, Toggle } from '@/components/ui'
import { SettingsGroup, SettingSwitchRow, SETTING_ROW_HINT, SETTING_ROW_LABEL } from '../controls/SettingControls'
import {
  acceptShared,
  computeErrorMessage,
  declineShared,
  fetchShared,
  fetchShareSettings,
  leaveShared,
  setShareSettings,
  turnOnShareSwitch,
  SHARE_PRESETS,
  shareNode,
  withdrawShare,
  type ShareFiled,
  type SharedList,
  type ShareLimitsJson,
  type ShareOfferBrief,
  type ShareSettings,
} from './compute-api'

const muted = 'text-[var(--color-text-muted)]'
const secondary = 'text-[var(--color-text-secondary)]'

type Size = 'small' | 'medium' | 'custom'
type Net = 'no-lan' | 'none' | 'on'
type Length = '7d' | '30d' | 'none'

const LENGTH_SECS: Record<Length, number> = { '7d': 7 * 86400, '30d': 30 * 86400, none: 0 }

/** The dialog's choices as the share body's limits. */
export function shareLimits(size: Size, custom: { jobs: string; cpus: string; mem: string; disk: string }, network: Net): Partial<ShareLimitsJson> {
  const base: Partial<ShareLimitsJson> =
    size === 'custom'
      ? {
          max_running: Number(custom.jobs) || 1,
          max_cpus: Number(custom.cpus) || 1,
          max_mem_gb: Number(custom.mem) || 1,
          disk_gb: Number(custom.disk) || 1,
        }
      : { ...SHARE_PRESETS[size] }
  return { ...base, network: network as ShareLimitsJson['network'] }
}

export function ShareDialog({ node, blocked, onDone }: { node: string; blocked: string | null; onDone: (filed: ShareFiled | null) => void }): React.JSX.Element {
  const [host, setHost] = useState('')
  const [own, setOwn] = useState(false)
  const [size, setSize] = useState<Size>('small')
  const [custom, setCustom] = useState({ jobs: '1', cpus: '4', mem: '8', disk: '40' })
  const [network, setNetwork] = useState<Net>('no-lan')
  const [length, setLength] = useState<Length>('7d')
  const [err, setErr] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const submit = async (): Promise<void> => {
    const h = host.trim().replace(/^https:\/\//, '').replace(/\/+$/, '')
    if (!h) {
      setErr('The server to share with (its address)')
      return
    }
    setErr(null)
    setBusy(true)
    try {
      const filed = await shareNode({ node, with: h, own, forSecs: LENGTH_SECS[length], set: shareLimits(size, custom, network) })
      onDone(filed)
    } catch (e) {
      setErr(computeErrorMessage(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="space-y-2 border border-[var(--color-border)] p-2" data-testid="compute-share-dialog">
      {blocked ? (
        <Callout tone="warn" data-testid="compute-share-blocked">
          {blocked}
        </Callout>
      ) : null}
      <label className={`type-hint ${secondary} flex items-center gap-2`}>
        <span className="w-28">Server</span>
        <Input value={host} onChange={(e) => setHost(e.target.value)} placeholder="its address" aria-label="Server to share with" className="flex-1" />
      </label>
      <div className={`type-hint ${secondary} flex flex-wrap items-center gap-3`}>
        <span className="w-28">Whose server is it?</span>
        <label className="flex items-center gap-1">
          <Radio name="share-whose" checked={!own} onChange={() => setOwn(false)} aria-label="Someone else’s" /> Someone else’s
        </label>
        <label className="flex items-center gap-1">
          <Radio name="share-whose" checked={own} onChange={() => setOwn(true)} aria-label="One of mine" /> One of mine
        </label>
      </div>
      <div className={`type-hint ${secondary} flex flex-wrap items-center gap-3`}>
        <span className="w-28">How much</span>
        <label className="flex items-center gap-1">
          <Radio name="share-size" checked={size === 'small'} onChange={() => setSize('small')} aria-label="Small" /> Small (1 job, 4 CPUs, 8 GB memory, 40 GB disk)
        </label>
        <label className="flex items-center gap-1">
          <Radio name="share-size" checked={size === 'medium'} onChange={() => setSize('medium')} aria-label="Medium" /> Medium (2 jobs, 8 CPUs, 16 GB memory, 80 GB disk)
        </label>
        <label className="flex items-center gap-1">
          <Radio name="share-size" checked={size === 'custom'} onChange={() => setSize('custom')} aria-label="Custom" /> Custom
        </label>
      </div>
      {size === 'custom' ? (
        <div className={`type-hint ${secondary} flex flex-wrap items-center gap-2`} data-testid="compute-share-custom">
          {(['jobs', 'cpus', 'mem', 'disk'] as const).map((k) => (
            <label key={k} className="flex items-center gap-1">
              {k === 'jobs' ? 'Jobs' : k === 'cpus' ? 'CPUs' : k === 'mem' ? 'Memory GB' : 'Disk GB'}
              <Input value={custom[k]} onChange={(e) => setCustom({ ...custom, [k]: e.target.value })} aria-label={k} className="w-16" />
            </label>
          ))}
        </div>
      ) : null}
      <div className={`type-hint ${secondary} flex flex-wrap items-center gap-3`}>
        <span className="w-28">Network</span>
        <label className="flex items-center gap-1">
          <Radio name="share-net" checked={network === 'no-lan'} onChange={() => setNetwork('no-lan')} aria-label="Internet only" /> Internet only, not your local network
        </label>
        <label className="flex items-center gap-1">
          <Radio name="share-net" checked={network === 'none'} onChange={() => setNetwork('none')} aria-label="No network" /> No network
        </label>
        <label className="flex items-center gap-1">
          <Radio name="share-net" checked={network === 'on'} onChange={() => setNetwork('on')} aria-label="Full network" /> Full network
        </label>
      </div>
      {network === 'on' ? <p className={`type-hint ${muted}`}>Full network reaches every device on this machine&apos;s network.</p> : null}
      <div className={`type-hint ${secondary} flex flex-wrap items-center gap-3`}>
        <span className="w-28">For how long</span>
        {(['7d', '30d', 'none'] as const).map((l) => (
          <label key={l} className="flex items-center gap-1">
            <Radio name="share-length" checked={length === l} onChange={() => setLength(l)} aria-label={l} />{' '}
            {l === '7d' ? '7 days' : l === '30d' ? '30 days' : 'No end date'}
          </label>
        ))}
      </div>
      <p className={`type-hint ${muted}`}>
        It waits for your approval (Touch ID or your vault password), then the other server says yes or no. Its jobs get their own user and folders
        and can&apos;t read yours; they share the machine&apos;s CPU and disk.
      </p>
      {err ? <Callout tone="warn">{err}</Callout> : null}
      <div className="flex gap-2">
        <Button variant="accent" disabled={busy || !!blocked} onClick={() => void submit()}>
          Share
        </Button>
        <Button variant="ghost" onClick={() => onDone(null)}>
          Cancel
        </Button>
      </div>
    </div>
  )
}

/** "waiting to accept · offered Nov 29". */
export function offerWords(o: ShareOfferBrief): string {
  const day = new Date(o.createdAt * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
  switch (o.state) {
    case 'waiting_approval':
      return 'waiting for your approval'
    case 'signed':
      return `waiting for ${o.host} to come online`
    case 'sent':
      return `waiting to accept · offered ${day}`
    case 'accepted':
    case 'connecting':
      return 'connecting'
    case 'failed':
      return `failed: ${o.error ?? 'the machine refused it'}`
    default:
      return o.state
  }
}

export function OffersList({ offers, onWithdraw }: { offers: ShareOfferBrief[]; onWithdraw: (id: string) => void }): React.JSX.Element | null {
  if (offers.length === 0) return null
  return (
    <div className="space-y-1" data-testid="compute-share-offers">
      {offers.map((o) => (
        <div key={o.id} className={`type-hint ${secondary} flex items-center gap-2`} data-testid={`compute-share-offer-${o.id}`}>
          <span className="flex-1">
            {o.host} · {offerWords(o)}
          </span>
          {['waiting_approval', 'signed', 'sent', 'accepted'].includes(o.state) ? (
            <Button variant="ghost" onClick={() => onWithdraw(o.id)}>
              Withdraw
            </Button>
          ) : null}
        </div>
      ))}
    </div>
  )
}

export async function withdrawOffer(id: string): Promise<string | null> {
  try {
    await withdrawShare(id)
    return null
  } catch (e) {
    return computeErrorMessage(e)
  }
}

/** Settings → Cores → Compute → Shared with you (§5.4). */
export function SharedWithYou(): React.JSX.Element {
  const [list, setList] = useState<SharedList | null>(null)
  const [settings, setSettings] = useState<ShareSettings | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [choice, setChoice] = useState<Record<string, 'this' | 'all' | 'none'>>({})

  const load = useCallback(async () => {
    try {
      const [l, s] = await Promise.all([fetchShared(), fetchShareSettings()])
      setList(l)
      setSettings(s)
    } catch (e) {
      setError(computeErrorMessage(e))
    }
  }, [])
  useEffect(() => {
    void load()
  }, [load])

  const act = async (fn: () => Promise<string | null>): Promise<void> => {
    setError(null)
    setNotice(null)
    try {
      setNotice(await fn())
    } catch (e) {
      setError(computeErrorMessage(e))
    } finally {
      void load()
    }
  }

  return (
    <SettingsGroup card title="Shared with you" hint="Machines other servers offer this server. Nothing reaches this server until someone here accepts." testId="compute-shared-with-you">
      {error ? <Callout tone="error">{error}</Callout> : null}
      {notice ? (
        <Callout tone="info" data-testid="compute-shared-notice">
          {notice}
        </Callout>
      ) : null}
      {settings ? (
        <>
          <SettingSwitchRow
            control={
              <Toggle
                checked={settings.byAssign}
                onChange={(on) => void act(async () => {
                  await (on ? turnOnShareSwitch('byAssign') : setShareSettings({ byAssign: false }))
                  return null
                })}
                aria-label="Share machines by offering them"
              />
            }
          >
            <div className={SETTING_ROW_LABEL}>Share machines by offering them (Beta)</div>
            <p className={SETTING_ROW_HINT}>
              Offer your machines to servers you&apos;re paired with, and take machines they offer you. While this is on, CI seat requests from
              other servers are off (you can turn them back on).
            </p>
          </SettingSwitchRow>
          <SettingSwitchRow
            control={
              <Toggle
                checked={settings.offersIn}
                onChange={(on) => void act(async () => {
                  await (on ? turnOnShareSwitch('offersIn') : setShareSettings({ offersIn: false }))
                  return null
                })}
                aria-label="Let other servers offer you machines"
              />
            }
          >
            <div className={SETTING_ROW_LABEL}>Let other servers offer you machines</div>
            <p className={SETTING_ROW_HINT}>
              Off by default: offers are refused and nobody here is asked. Only the owner turns it on, in person. Turning it off closes offers
              waiting here; machines already joined stay until you leave them.
            </p>
          </SettingSwitchRow>
        </>
      ) : null}
      {(list?.offers ?? []).map((o) => (
        <div key={o.id} className="space-y-1 border border-[var(--color-border)] p-2" data-testid={`compute-shared-offer-${o.id}`}>
          <div className="type-body font-medium">{o.card.title}</div>
          {o.card.body.split('\n').map((line, i) => (
            <p key={i} className={`type-hint ${secondary}`}>
              {line}
            </p>
          ))}
          {o.workspaces === 'asked' && o.workspaceId ? (
            <p className={`type-hint ${secondary}`} data-testid={`compute-shared-asked-${o.id}`}>
              An agent asked for this machine for its workspace ({o.workspaceId}). Only you accept; its owner&apos;s admins can see that workspace&apos;s jobs there.
            </p>
          ) : null}
          <div className={`type-hint ${secondary} flex flex-wrap items-center gap-3`}>
            <span>Who may use it:</span>
            {o.workspaces === 'asked' && o.workspaceId ? (
              <label className="flex items-center gap-1">
                <Radio name={`who-${o.id}`} checked={(choice[o.id] ?? 'this') === 'this'} onChange={() => setChoice({ ...choice, [o.id]: 'this' })} aria-label="The workspace that asked" /> The
                workspace that asked
              </label>
            ) : null}
            <label className="flex items-center gap-1">
              <Radio name={`who-${o.id}`} checked={(choice[o.id] ?? (o.workspaces === 'asked' ? 'this' : 'none')) === 'all'} onChange={() => setChoice({ ...choice, [o.id]: 'all' })} aria-label="Every workspace that uses compute" /> Every
              workspace that uses compute
            </label>
            <label className="flex items-center gap-1">
              <Radio name={`who-${o.id}`} checked={(choice[o.id] ?? (o.workspaces === 'asked' ? 'this' : 'none')) === 'none'} onChange={() => setChoice({ ...choice, [o.id]: 'none' })} aria-label="Decide later" /> Decide later
            </label>
          </div>
          <div className="flex gap-2">
            <Button
              variant="accent"
              onClick={() => void act(async () => {
                const c = choice[o.id] ?? (o.workspaces === 'asked' ? 'this' : 'none')
                return (await acceptShared(o.id, c, c === 'this' ? (o.workspaceId ?? undefined) : undefined)).note
              })}
            >
              Accept
            </Button>
            <Button variant="ghost" onClick={() => void act(async () => {
                  await declineShared(o.id)
                  return `Declined ${o.node.name}.`
                })}>
              Decline
            </Button>
          </div>
        </div>
      ))}
      {(list?.shared ?? []).map((s) => (
        <div key={s.id} className={`type-hint ${secondary} flex items-center gap-2`} data-testid={`compute-shared-node-${s.id}`}>
          <span className="flex-1">
            {s.node.name} from {s.ownerHost} · {s.state === 'joined' ? 'shared with you' : 'connecting'}
          </span>
          {s.state === 'joined' ? (
            <Button variant="ghost" onClick={() => void act(async () => {
                await leaveShared(s.node.name)
                return `Left ${s.node.name}.`
              })}>
              Leave
            </Button>
          ) : null}
        </div>
      ))}
      {list && list.offers.length === 0 && list.shared.length === 0 ? <p className={`type-hint ${muted}`}>No offers and no shared machines.</p> : null}
    </SettingsGroup>
  )
}
