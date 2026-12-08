// Settings → Compute → Machines: join links (prd-compute-join-links-v1
// §3.3, §4.2, §5; K2 Design's spec `compute-pairing/spec.md`, 2026-12-03).
//
//   Add machines      the owner makes a join link (one secret line to paste
//                     on each machine), sees the live and ended links, and
//                     revokes one. An Admin login sees and revokes; only
//                     the owner makes.
//   Waiting for you   one card per link with machines that used it and wait
//                     for the owner: Approve all sends exactly the ids the
//                     card shows; Reject asks first.
//
//   Limited until you confirm   machines a pre-approved link let in: they
//                     run jobs sent to them by name only (no `*` secrets or
//                     git, no placed jobs) until the owner confirms them.
//
// Thin client: the daemon owns links, uses, refusals, the throttle and the
// pending machines (`/cli/compute/join-links`). The line `create` returns
// holds no code; the code is shown once and lives only in the open sheet's
// state: never a store, storage, log, title attribute or URL. Closing the
// sheet drops it, and a copied code leaves the clipboard after a minute.

import React, { useEffect, useId, useMemo, useRef, useState } from 'react'
import { SettingsGroup, SettingDropdown, SETTING_ROW_HINT, SETTING_ROW_LABEL, SETTING_SERVER_REASON } from '../controls/SettingControls'
import { Button, Callout, Checkbox, Input, Radio, Segmented, Spinner, Surface, Tag, Toggle } from '@/components/ui'
import { AccessSheet, DIALOG_FIELD, DIALOG_LABEL, DIALOG_MUTED, Field } from './AccessDialogs'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useToastStore } from '@/stores/toast'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { useTip } from '@/lib/tip'
import { ActionError, CopyBox, OK_INK, andList, failureFor, osLine, type ActionFailure, type CopyState } from './ComputeBits'
import {
  approveComputeNodes,
  computeErrorInfo,
  createJoinLink,
  formatBytes,
  rejectComputeNodes,
  renameComputeNode,
  revokeJoinLink,
  type JoinExpires,
  type JoinLink,
  type JoinLinkListed,
  type JoinLinkMade,
  type JoinLinksList,
  type JoinRefusalCount,
  type PendingMachine,
} from './compute-api'

/** Rows a join card shows before "Show n more". */
export const JOIN_CARD_ROWS = 8

const WARN_INK = 'text-[var(--color-status-warn-text)]'
const ERROR_INK = 'text-[var(--color-status-error-text)]'
const OS_NOTE = 'Works on Linux and on Macs with Apple silicon. Windows machines and Intel Macs can’t join yet.'
/** How long a copied join code stays on the clipboard. */
export const CLIPBOARD_FORGET_MS = 60_000

/** After `ms`, take `secret` off the clipboard: cleared if the clipboard
 *  still holds it (or can't be read back); anything copied since stays. */
export function forgetFromClipboard(secret: string, ms = CLIPBOARD_FORGET_MS): void {
  window.setTimeout(() => {
    void (async () => {
      let now: string | null = null
      try {
        now = await navigator.clipboard.readText()
      } catch {
        now = null
      }
      if (now !== null && now !== secret) return
      try {
        await navigator.clipboard.writeText('')
      } catch {
        // Nothing more a page can do; the code is good only until the link ends.
      }
    })()
  }, ms)
}

function nowSec(): number {
  return Math.floor(Date.now() / 1000)
}

// ── Words ─────────────────────────────────────────────────────────────

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec']

/** "Dec 3". */
export function dayWords(at: number): string {
  const d = new Date(at * 1000)
  return `${MONTHS[d.getMonth()]} ${d.getDate()}`
}

/** "Dec 9, 14:30". */
export function dayTimeWords(at: number): string {
  const d = new Date(at * 1000)
  const pad = (n: number): string => String(n).padStart(2, '0')
  return `${dayWords(at)}, ${pad(d.getHours())}:${pad(d.getMinutes())}`
}

function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`
}

/** "ends in 23 hours", "ends in 6 days". */
export function endsInWords(at: number, now: number): string {
  const s = at - now
  if (s < 60) return 'ends in under a minute'
  const m = Math.round(s / 60)
  if (m < 60) return `ends in ${plural(m, 'minute')}`
  const h = Math.round(s / 3600)
  if (h < 48) return `ends in ${plural(h, 'hour')}`
  return `ends in ${plural(Math.round(s / 86_400), 'day')}`
}

/** "just now", "2 minutes ago", "3 hours ago", "2 days ago". */
export function agoWords(at: number, now: number): string {
  const s = Math.max(0, now - at)
  if (s < 45) return 'just now'
  const m = Math.max(1, Math.round(s / 60))
  if (m < 60) return `${plural(m, 'minute')} ago`
  const h = Math.round(s / 3600)
  if (h < 24) return `${plural(h, 'hour')} ago`
  return `${plural(Math.round(s / 86_400), 'day')} ago`
}

/** When a refusal (the last 24 h) was: "20 min ago", "today", "yesterday". */
function refusalWhen(at: number, now: number): string {
  const s = Math.max(0, now - at)
  if (s < 60) return 'just now'
  if (s < 3600) return `${Math.round(s / 60)} min ago`
  return new Date(at * 1000).toDateString() === new Date(now * 1000).toDateString() ? 'today' : 'yesterday'
}

/** A link's name: its label, else "Join link jl-…". */
export function linkName(link: { id: string; label: string | null }): string {
  return link.label ? link.label : `Join link ${link.id}`
}

/** One turned-away note (spec §2.5), or null for a reason that has none. */
export function turnedAwayWords(r: JoinRefusalCount, link: JoinLink, now: number): string | null {
  const who = plural(r.count, 'machine')
  const when = refusalWhen(r.lastAt, now)
  switch (r.code) {
    case 'join_link_used_up':
      return `Turned away ${who} ${when}: this link is used up.`
    case 'join_link_expired':
    case 'join_link_revoked':
      return `Turned away ${who} ${when}: this link had ended.`
    case 'join_link_os': {
      const kind = link.os === 'macos' ? 'macOS' : 'Linux'
      const other = link.os === 'macos' ? 'Linux' : 'macOS'
      return `Turned away ${who} ${when}: ${r.count === 1 ? 'it’s' : 'they’re'} ${other}, and this link is for ${kind}.`
    }
    default:
      return null
  }
}

/** Who revoked a link, as the list says it. */
function revokerWords(by: string | null, callerIsOwner: boolean, here: boolean, viewer: string | null): string {
  if (here) return 'you'
  if (by && viewer && by === viewer) return 'you'
  if (!by || by === 'owner') return callerIsOwner ? 'you' : 'the owner'
  if (by.startsWith('login:')) return by.slice('login:'.length)
  if (by.startsWith('agent:')) return `the agent ${by.slice('agent:'.length)}`
  return by
}

/** Why an ended link ended. */
export function endedWords(
  link: JoinLinkListed,
  callerIsOwner: boolean,
  revokedHere: boolean,
  viewer: string | null = null,
): string {
  if (link.state === 'used_up') return `Used up: all ${plural(link.uses, 'machine')} joined`
  if (link.state === 'revoked') {
    return `Revoked by ${revokerWords(link.revokedBy, callerIsOwner, revokedHere, viewer)} on ${dayWords(link.revokedAt ?? link.endedAt ?? link.expiresAt)}`
  }
  return `Ended ${dayWords(link.endedAt ?? link.expiresAt)}`
}

const ROUTE_WORD: Record<string, string> = { relay: 'Relay', lan: 'LAN', loopback: 'This computer', 'app-link': 'App link' }

/** "123456" or "123 456" → "123 456". */
function sasWords(s: string | null | undefined): string {
  const t = (s ?? '').replace(/\s+/g, '')
  return /^\d{6}$/.test(t) ? `${t.slice(0, 3)} ${t.slice(3)}` : (s ?? '')
}

/** A key's first 4 and last 4 hex: "3f9a…c21e". */
export function fingerprintShort(fp: string): string {
  const hex = fp.replace(/^[a-z0-9]+:/i, '').replace(/[^0-9a-f]/gi, '')
  return hex.length > 8 ? `${hex.slice(0, 4)}…${hex.slice(-4)}` : hex || fp
}

function num(v: string | undefined): number | null {
  if (v === undefined || v.trim() === '') return null
  const n = Number(v)
  return Number.isFinite(n) ? n : null
}

/** The hostname the machine reported, when its node name differs from
 *  it (the server made the name from it: lowercase, `_ . space` to `-`). */
export function hostnameWords(m: PendingMachine): string | null {
  const host = (m.says?.hostname ?? '').trim()
  return host && host !== m.name ? `from hostname ${host}` : null
}

/** A node name the server takes: 1–32 of a-z, 0-9 and -, not starting with -. */
export function validNodeName(n: string): boolean {
  return /^[a-z0-9][a-z0-9-]{0,31}$/.test(n)
}

/** What a machine says about itself, in one line (unverified). */
export function saysWords(m: PendingMachine): string {
  const s = m.says ?? {}
  const parts: string[] = []
  const osWords = osLine(s.os ?? null, s.arch ?? null).split(' · ')
  if (s.os_version) parts.push(s.os_version)
  else if (s.os) parts.push(osWords[0])
  if (s.arch) parts.push(osWords[osWords.length - 1])
  const cpus = num(s.cpus)
  if (cpus !== null) parts.push(`${cpus} CPUs`)
  const mem = num(s.mem_mb)
  if (mem !== null) parts.push(`${formatBytes(mem * 2 ** 20)} RAM`)
  const disk = num(s.disk_free_gb)
  if (disk !== null) parts.push(`${formatBytes(disk * 2 ** 30)} free`)
  if (m.nodeVersion) parts.push(`job runner ${m.nodeVersion}`)
  return parts.join(' · ')
}

/** "Missing cmake, cargo and rustc" (warn) or "All 10 build tools found". */
export function toolsWords(m: PendingMachine): { text: string; missing: boolean } | null {
  const missing = (m.says?.tools_missing ?? '')
    .split(',')
    .map((t) => t.trim())
    .filter(Boolean)
  if (missing.length) return { text: `Missing ${andList(missing)}`, missing: true }
  const ok = num(m.says?.tools_ok)
  if (ok !== null && ok > 0) return { text: `All ${ok} build tools found`, missing: false }
  return null
}

/** The plain line and next step for a failed create (spec §3.5). */
export function createFailure(err: unknown, liveMax: number): ActionFailure {
  const { code } = computeErrorInfo(err)
  if (!code && httpStatusOf(err) === null) {
    return { what: 'Couldn’t make the link: this server isn’t answering.', next: 'Nothing was made. Try again once it’s back.', reason: null }
  }
  if (code === 'join_links_full') {
    return { what: `${liveMax} links are live, the most a server can have.`, next: 'Revoke one you no longer need, then try again.', reason: null }
  }
  return failureFor('Couldn’t make the link.', 'make a join link', err)
}

// ── Add machines ─────────────────────────────────────────────────────

export function AddMachinesGroup({
  data,
  loadError,
  onRetry,
  onChanged,
  pairOne,
}: {
  /** null while the first read is in flight or after it failed. */
  data: JoinLinksList | null
  loadError: string | null
  onRetry: () => void
  onChanged: () => Promise<void>
  /** The old one-machine code row(s), always last (spec §7). */
  pairOne: React.ReactNode
}): React.JSX.Element {
  const [sheet, setSheet] = useState(false)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [revokeFailure, setRevokeFailure] = useState<{ id: string; failure: ActionFailure } | null>(null)
  const [revokedHere, setRevokedHere] = useState<Set<string>>(() => new Set())
  const makeRef = useRef<HTMLButtonElement>(null)
  const refocus = useRef(false)

  // Closing the sheet puts focus back on Make join link.
  useEffect(() => {
    if (!sheet && refocus.current) {
      refocus.current = false
      makeRef.current?.focus()
    }
  }, [sheet])

  const now = nowSec()
  const owner = data?.canCreate === true
  const links = data?.links ?? []
  const live = links.filter((l) => l.state === 'live')
  const ended = links.filter((l) => l.state !== 'live')
  const liveMax = data?.limits.liveLinks ?? 20
  const full = !!data && live.length >= liveMax
  const throttled = data?.throttledUntil != null && data.throttledUntil > now

  const revoke = async (link: JoinLinkListed): Promise<void> => {
    const name = linkName(link)
    const ok = await useConfirmDialogStore.getState().confirm({
      title: `Revoke “${name}”?`,
      message: 'Its line stops working at once. Machines that already joined stay, and any still waiting for you stay on your list.',
      confirmLabel: 'Revoke',
      destructive: true,
      safeDefault: true,
    })
    if (!ok) return
    setBusyId(link.id)
    setRevokeFailure(null)
    try {
      await revokeJoinLink(link.id)
      setRevokedHere((s) => new Set(s).add(link.id))
    } catch (err) {
      setRevokeFailure({ id: link.id, failure: failureFor('Couldn’t revoke the link.', 'revoke a join link', err) })
    } finally {
      setBusyId(null)
      void onChanged()
    }
  }

  const notices: React.ReactNode[] = []
  if (throttled) {
    notices.push(
      <Callout key="throttled" tone="warn" role="status" data-testid="compute-join-throttled">
        <span className="font-medium">Machines can’t join for a few minutes.</span> Someone tried too many wrong join codes, so this
        server is turning every join away for now. Your links still work once it clears. If you didn’t expect this, revoke links
        you’ve shared widely.
      </Callout>,
    )
  }
  if (full && owner) {
    notices.push(
      <Callout key="full" tone="warn" data-testid="compute-links-full">
        {liveMax} links are live, the most a server can have. Revoke one to make another.
      </Callout>,
    )
  }

  return (
    <SettingsGroup
      card
      title="Add machines"
      hint={
        <>
          Make a join link, then paste its one line on each machine. Machines wait for your OK before they get jobs.
          {data && !owner ? (
            <span className="block mt-0.5" data-testid="compute-links-owner-only">
              Only the server’s owner can make join links. You can see them and revoke them. An agent can ask the owner with a
              permission card; the owner gets the line on their own screen.
            </span>
          ) : null}
        </>
      }
      action={
        owner ? (
          <Button ref={makeRef} variant="accent" disabled={full} onClick={() => setSheet(true)} data-testid="compute-join-make">
            Make join link
          </Button>
        ) : undefined
      }
      notice={notices.length ? <div className="space-y-2">{notices}</div> : undefined}
      settingId="compute.add-node"
      testId="compute-add-machines"
    >
      {!data && loadError ? (
        <div className="px-4 py-3 flex items-start justify-between gap-6" role="alert" data-testid="compute-links-error" data-settings-id="compute.join-links">
          <div className="min-w-0">
            <p className={`type-row ${ERROR_INK}`}>Couldn’t load your join links</p>
            <p className={SETTING_ROW_HINT}>Your links and the machines that used them are as they were.</p>
            <p className={SETTING_SERVER_REASON}>The server said: {loadError.replace(/[.\s]+$/, '')}.</p>
          </div>
          <Button onClick={onRetry}>Try again</Button>
        </div>
      ) : !data ? (
        <div className="px-4 py-3 flex items-center gap-2" role="status" aria-busy="true" data-settings-id="compute.join-links">
          <Spinner />
          <span className="type-hint text-[var(--color-text-secondary)]">Loading join links…</span>
        </div>
      ) : links.length === 0 ? (
        <div className="px-4 py-3" data-testid="compute-links-empty" data-settings-id="compute.join-links">
          <p className={SETTING_ROW_LABEL}>No join links yet</p>
          <p className={SETTING_ROW_HINT}>
            One link adds as many machines as you like: paste its line on each one, then approve them together.
          </p>
        </div>
      ) : null}
      {live.map((l, i) => (
        <LiveLinkRow
          key={l.id}
          link={l}
          now={now}
          busy={busyId === l.id}
          failure={revokeFailure?.id === l.id ? revokeFailure.failure : null}
          onRevoke={() => void revoke(l)}
          first={i === 0}
        />
      ))}
      {ended.length ? (
        <div
          className="px-4 pt-2 pb-1.5 type-section uppercase tracking-wider text-[var(--color-text-muted)]"
          data-settings-id={live.length === 0 ? 'compute.join-links' : undefined}
        >
          Ended
        </div>
      ) : null}
      {ended.map((l) => (
        <EndedLinkRow key={l.id} link={l} now={now} callerIsOwner={owner} revokedHere={revokedHere.has(l.id)} viewer={data?.viewer ?? null} />
      ))}
      {pairOne}
      {sheet && data ? (
        <JoinLinkSheet
          maxUses={data.limits.maxUses}
          liveMax={liveMax}
          onMade={() => void onChanged()}
          onClose={() => {
            refocus.current = true
            setSheet(false)
            void onChanged()
          }}
        />
      ) : null}
    </SettingsGroup>
  )
}

function LiveLinkRow({
  link,
  now,
  busy,
  failure,
  onRevoke,
  first,
}: {
  link: JoinLinkListed
  now: number
  busy: boolean
  failure: ActionFailure | null
  onRevoke: () => void
  first: boolean
}): React.JSX.Element {
  const tip = useTip()
  const left = Math.max(0, link.uses - link.used)
  const notes = (link.refused ?? []).map((r) => turnedAwayWords(r, link, now)).filter((n): n is string => !!n)
  return (
    <div className="px-4 py-3" data-testid={`compute-link-${link.id}`} data-settings-id={first ? 'compute.join-links' : undefined}>
      <div className="flex items-start justify-between gap-6">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <span className="type-name text-[var(--color-text-primary)]">{linkName(link)}</span>
            {link.preApprove ? <Tag tone="warn">Auto-approve</Tag> : null}
          </div>
          <p className={SETTING_ROW_HINT}>
            {left} of {link.uses} left · <span title={tip(`Ends ${dayTimeWords(link.expiresAt)}`)}>{endsInWords(link.expiresAt, now)}</span>
            {link.os === 'linux' ? ' · Linux only' : link.os === 'macos' ? ' · macOS only' : ''}
            {link.home === 'leave' ? ' · home folders left as they are' : ' · home folders private'}
          </p>
          {link.preApprove ? (
            <p className={`type-hint ${WARN_INK}`}>
              {link.autoApproveMax
                ? `The first ${link.autoApproveMax === 1 ? 'machine' : `${link.autoApproveMax} machines`} with this line get jobs without asking you (${link.autoApproved ?? 0} so far); the rest wait for you.`
                : 'Machines with this line get jobs without asking you.'}
            </p>
          ) : null}
          {notes.map((n) => (
            <p key={n} className={`type-hint ${WARN_INK}`} data-testid="compute-link-refused">
              {n}
            </p>
          ))}
          <ActionError failure={failure} />
        </div>
        <Button variant="danger-quiet" disabled={busy} onClick={onRevoke} aria-label={`Revoke ${linkName(link)}`}>
          Revoke…
        </Button>
      </div>
    </div>
  )
}

function EndedLinkRow({
  link,
  now,
  callerIsOwner,
  revokedHere,
  viewer,
}: {
  link: JoinLinkListed
  now: number
  callerIsOwner: boolean
  revokedHere: boolean
  viewer: string | null
}): React.JSX.Element {
  const notes = (link.refused ?? []).map((r) => turnedAwayWords(r, link, now)).filter((n): n is string => !!n)
  return (
    <div className="px-4 py-3" data-testid={`compute-link-${link.id}`} data-ended="">
      <p className="type-name font-normal text-[var(--color-text-secondary)]">{linkName(link)}</p>
      <p className={SETTING_ROW_HINT}>{endedWords(link, callerIsOwner, revokedHere, viewer)}</p>
      {notes.map((n) => (
        <p key={n} className={`type-hint ${WARN_INK}`} data-testid="compute-link-refused">
          {n}
        </p>
      ))}
    </div>
  )
}

// ── The link sheet, then the line shown once ─────────────────────────

const EXPIRES: { value: JoinExpires; label: string }[] = [
  { value: '30m', label: '30 minutes' },
  { value: '1h', label: '1 hour' },
  { value: '24h', label: '24 hours' },
  { value: '7d', label: '7 days' },
  { value: '30d', label: '30 days' },
]

type Kind = 'any' | 'linux' | 'macos'

export function JoinLinkSheet({
  maxUses,
  liveMax,
  onMade,
  onClose,
}: {
  maxUses: number
  liveMax: number
  /** A link was made (re-read the list). */
  onMade: () => void
  onClose: () => void
}): React.JSX.Element {
  const [made, setMade] = useState<JoinLinkMade | null>(null)
  const [label, setLabel] = useState('')
  const [uses, setUses] = useState('10')
  const [expires, setExpires] = useState<JoinExpires>('7d')
  const [kind, setKind] = useState<Kind>('any')
  const [home, setHome] = useState<'private' | 'leave'>('private')
  const [auto, setAuto] = useState(false)
  // An optional cap on automatic approval: off by default (the owner, to rule).
  const [capOn, setCapOn] = useState(false)
  const [cap, setCap] = useState('')
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<ActionFailure | null>(null)
  const ids = { form: useId(), name: useId(), uses: useId(), usesHint: useId(), ends: useId(), kind: useId(), home: useId(), homeName: useId(), auto: useId(), cap: useId(), capHint: useId() }
  const usesRef = useRef<HTMLInputElement>(null)
  const capRef = useRef<HTMLInputElement>(null)

  const usesText = uses.trim()
  const usesNum = /^\d+$/.test(usesText) ? Number(usesText) : NaN
  const usesOk = Number.isInteger(usesNum) && usesNum >= 1 && usesNum <= maxUses
  const capping = auto && capOn
  const capNum = /^\d+$/.test(cap.trim()) ? Number(cap.trim()) : NaN
  const capOk = !capping || (Number.isInteger(capNum) && capNum >= 1 && (!usesOk || capNum <= usesNum))

  const make = async (): Promise<void> => {
    if (busy) return
    if (!usesOk) {
      usesRef.current?.focus()
      return
    }
    if (!capOk) {
      capRef.current?.focus()
      return
    }
    // Printable text only, trimmed.
    const clean = label.replace(/\p{Cc}/gu, '').trim()
    setBusy(true)
    setFailure(null)
    try {
      const out = await createJoinLink({
        uses: usesNum,
        expires,
        ...(clean ? { label: clean } : {}),
        ...(kind !== 'any' ? { os: kind } : {}),
        home,
        preApprove: auto,
        ...(capping ? { autoApproveMax: capNum } : {}),
      })
      setMade(out)
      onMade()
    } catch (err) {
      setFailure(createFailure(err, liveMax))
    } finally {
      setBusy(false)
    }
  }

  if (made) return <MadeLine made={made} onClose={onClose} />

  return (
    <AccessSheet
      title="Make a join link"
      intro="One line to paste on each machine you want to add. Machines wait for your OK, unless you turn on automatic approval."
      onClose={onClose}
      busy={busy}
      testId="compute-join-sheet"
      footer={
        <>
          <Button variant="ghost" size="md" disabled={busy} onClick={onClose}>
            Cancel
          </Button>
          <Button variant="accent" size="md" type="submit" form={ids.form} disabled={busy}>
            {busy ? 'Making…' : 'Make link'}
          </Button>
        </>
      }
    >
      <form
        id={ids.form}
        className="space-y-4"
        onSubmit={(e) => {
          e.preventDefault()
          void make()
        }}
        onKeyDown={(e) => {
          // Enter in any field makes the link (a text field submits by itself;
          // a checkbox or radio doesn't).
          const t = e.target as HTMLElement
          if (e.key === 'Enter' && t instanceof HTMLInputElement && (t.type === 'checkbox' || t.type === 'radio')) {
            e.preventDefault()
            void make()
          }
        }}
      >
        <div className="grid grid-cols-2 gap-4">
          <Field label="Name" htmlFor={ids.name} hint="Optional. Shows on the approval card and in the list.">
            <Input
              id={ids.name}
              autoFocus
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="ci pool"
              maxLength={64}
              className={DIALOG_FIELD}
            />
          </Field>
          <Field
            label="Machines it can add"
            htmlFor={ids.uses}
            hint={
              <span id={ids.usesHint} className={usesOk ? undefined : ERROR_INK} data-testid="compute-join-uses-hint">
                {usesOk
                  ? `1 to ${maxUses}. Each machine that joins uses one, even one you reject.`
                  : `Use a number from 1 to ${maxUses}.`}
              </span>
            }
          >
            <Input
              ref={usesRef}
              id={ids.uses}
              inputMode="numeric"
              value={uses}
              onChange={(e) => setUses(e.target.value)}
              aria-invalid={usesOk ? undefined : true}
              aria-describedby={ids.usesHint}
              className="w-24 type-control"
            />
          </Field>
        </div>
        <div className="grid grid-cols-2 gap-4">
          <div>
            <span id={ids.ends} className={DIALOG_LABEL}>
              Ends after
            </span>
            <SettingDropdown
              value={expires}
              options={EXPIRES}
              onChange={(v) => setExpires(v as JoinExpires)}
              ariaLabel="Ends after"
              menuAlign="left"
            />
            <p className={`${DIALOG_MUTED} mt-1`}>Then the line stops working. Machines that joined stay.</p>
          </div>
          <div>
            <span id={ids.kind} className={DIALOG_LABEL}>
              Kind of machine
            </span>
            <Segmented<Kind>
              value={kind}
              onChange={setKind}
              aria-label="Kind of machine"
              options={[
                { value: 'any', label: 'Any' },
                { value: 'linux', label: 'Linux' },
                { value: 'macos', label: 'macOS' },
              ]}
              data-testid="compute-join-kind"
            />
            <p className={`${DIALOG_MUTED} mt-1`} data-testid="compute-join-kind-hint">
              The line is the same for both. Pick one to turn the other kind away, by what the machine says it runs.
            </p>
          </div>
        </div>
        <div role="radiogroup" aria-labelledby={ids.home}>
          <span id={ids.home} className={DIALOG_LABEL}>
            Home folders on the machine
          </span>
          <div className="space-y-2">
            <label className="flex items-start gap-2 cursor-pointer">
              <Radio name={ids.homeName} checked={home === 'private'} onChange={() => setHome('private')} className="mt-0.5" />
              <span>
                <span className="type-row text-[var(--color-text-primary)]">Make them private</span>
                <span className={`block ${DIALOG_MUTED}`}>Jobs run as a separate user that can’t read the folders of people on that machine.</span>
              </span>
            </label>
            <label className="flex items-start gap-2 cursor-pointer">
              <Radio name={ids.homeName} checked={home === 'leave'} onChange={() => setHome('leave')} className="mt-0.5" />
              <span className="type-row text-[var(--color-text-primary)]">Leave them as they are</span>
            </label>
          </div>
        </div>
        <div>
          <div className="flex items-start justify-between gap-6">
            <span>
              <span id={ids.auto} className="type-row text-[var(--color-text-primary)]">
                Approve machines automatically
              </span>
              <span className={`block ${DIALOG_MUTED}`}>
                Machines join with no approval card. Until you confirm each one, it runs only jobs sent to it by name: no secrets
                or GitHub access meant for every machine.
              </span>
            </span>
            <Toggle checked={auto} onChange={setAuto} aria-labelledby={ids.auto} className="flex-shrink-0" />
          </div>
          {auto ? (
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <label className="flex items-center gap-2 cursor-pointer">
                <Checkbox checked={capOn} onChange={(e) => setCapOn(e.target.checked)} />
                <span className="type-row text-[var(--color-text-primary)]">Only the first</span>
              </label>
              <Input
                ref={capRef}
                id={ids.cap}
                aria-label="Machines approved automatically, at most"
                aria-describedby={ids.capHint}
                aria-invalid={!capOk || undefined}
                inputMode="numeric"
                className="w-16"
                disabled={!capOn}
                value={cap}
                placeholder={usesOk ? String(Math.min(3, usesNum)) : '3'}
                onChange={(e) => setCap(e.target.value)}
              />
              <span className="type-row text-[var(--color-text-primary)]">machines</span>
              <span id={ids.capHint} className={`basis-full ${capOk ? DIALOG_MUTED : `type-hint ${ERROR_INK}`}`}>
                {capOk
                  ? 'Optional. The rest join and wait for your approval.'
                  : `Use a number from 1 to ${usesOk ? usesNum : 'the machines it can add'}.`}
              </span>
            </div>
          ) : null}
          <div role="status">
            {auto ? (
              <Callout tone="warn" className="mt-2 type-hint" data-testid="compute-link-auto-warning">
                <span className="font-medium">
                  Anyone with this line and its code can add a machine that receives jobs sent to it, their code and their secrets.
                </span>{' '}
                Keep the link short and its uses few.
              </Callout>
            ) : null}
          </div>
        </div>
        <ActionError failure={failure} />
      </form>
    </AccessSheet>
  )
}

/** The line, shown once (spec §5). Held here only: closing drops it. */
function MadeLine({ made, onClose }: { made: JoinLinkMade; onClose: () => void }): React.JSX.Element {
  const [copy, setCopy] = useState<CopyState>('idle')
  const [codeCopy, setCodeCopy] = useState<CopyState>('idle')
  const [showTerm, setShowTerm] = useState(false)
  const copyRef = useRef<HTMLButtonElement>(null)
  const link = made.link
  const auto = link.preApprove
  const server = made.server.replace(/^https?:\/\//, '').replace(/\/+$/, '')

  useEffect(() => {
    copyRef.current?.focus()
  }, [])

  const copiedCode = (state: Exclude<CopyState, 'idle'>): void => {
    setCodeCopy(state)
    if (state === 'copied') forgetFromClipboard(made.code)
  }

  const close = async (): Promise<void> => {
    if (copy === 'copied' && codeCopy === 'copied') {
      onClose()
      return
    }
    const ok = await useConfirmDialogStore.getState().confirm({
      title: codeCopy === 'copied' ? 'Close without copying the line?' : 'Close without copying the code?',
      message: 'The code won’t be shown again. To add machines later, you’d revoke this link and make a new one.',
      confirmLabel: 'Close',
      cancelLabel: 'Go back',
      safeDefault: true,
    })
    if (ok) onClose()
    else copyRef.current?.focus()
  }

  // The sample's first line is the real command (it holds no code); the
  // code is typed at a prompt that hides it.
  const sample = [
    `$ ${made.line}`,
    'Join code (from the Compute page; it stays hidden as you paste):',
    `Checking this machine: ${link.os === 'macos' ? 'macOS, arm64' : 'Linux, x86_64'}`,
    `Getting the job runner from ${server}… checksum matches`,
    'Asking to join…',
    ...(auto
      ? [`Joined ${server} as build-01. It can take jobs now.`]
      : [`Joined ${server} as build-01 (waiting for the owner’s approval)`, 'Code on this machine: 482 913']),
  ].join('\n')

  return (
    <AccessSheet
      title={link.label ? `Join link for “${link.label}”` : 'Your join link'}
      onClose={() => void close()}
      pressOutside={false}
      testId="compute-join-made"
      footer={
        <Button variant="accent" size="md" onClick={() => void close()}>
          Done
        </Button>
      }
    >
      <p className={DIALOG_MUTED}>
        Paste this line in a terminal on each machine. It uses sudo, so it may ask for that machine’s password, then it asks for the
        join code below. The line holds no secret.
      </p>
      <div>
        <CopyBox
          text={made.line}
          label="Join line"
          variant="accent"
          ariaLabel="Copy the join line"
          sticky
          selectOnFail
          onCopy={setCopy}
          buttonRef={copyRef}
          testId="compute-join-line"
        />
        <div role="status" className="type-hint mt-1.5 space-y-0.5" data-testid="compute-join-copy-status">
          {copy === 'copied' ? <p className={OK_INK}>Copied. Paste it on each machine.</p> : null}
          {copy === 'failed' ? (
            <p className={ERROR_INK}>Couldn’t copy. The line is selected: press {isMacPlatform() ? '⌘C' : 'Ctrl+C'} to copy it.</p>
          ) : null}
          <p className="text-[var(--color-text-secondary)]">{OS_NOTE}</p>
        </div>
      </div>
      <div>
        <CopyBox
          text={made.code}
          label="Join code"
          ariaLabel="Copy the join code"
          sticky
          selectOnFail
          onCopy={copiedCode}
          testId="compute-join-code"
        />
        <div role="status" className="type-hint mt-1.5 space-y-0.5" data-testid="compute-join-code-status">
          {codeCopy === 'copied' ? (
            <p className={OK_INK}>Copied. Paste it when the machine asks; it leaves the clipboard in a minute.</p>
          ) : null}
          {codeCopy === 'failed' ? (
            <p className={ERROR_INK}>Couldn’t copy. The code is selected: press {isMacPlatform() ? '⌘C' : 'Ctrl+C'} to copy it.</p>
          ) : null}
          {made.codeNote ? <p className="text-[var(--color-text-secondary)]">{made.codeNote}</p> : null}
        </div>
      </div>
      <Surface role2="inset" chamfer className="px-3 py-2.5" data-testid="compute-join-key-note">
        <div className="flex items-center gap-2">
          <p className="type-row font-medium text-[var(--color-text-primary)]">Shown only this once</p>
          {auto ? <Tag tone="warn">Auto-approve</Tag> : null}
        </div>
        <p className={SETTING_ROW_HINT}>
          Treat the code like a password.{' '}
          {auto
            ? `Anyone with it can add a machine that runs jobs sent to it at once, until ${dayTimeWords(link.expiresAt)}, up to ${plural(link.uses, 'machine')}. Each one is limited until you confirm it.`
            : `Anyone with it can ask to add a machine until ${dayTimeWords(link.expiresAt)}, up to ${plural(link.uses, 'machine')}. Each one waits for your approval.`}{' '}
          If it gets out, revoke it in the list.
        </p>
      </Surface>
      <div>
        <button
          type="button"
          data-k2-focus=""
          aria-expanded={showTerm}
          onClick={() => setShowTerm((v) => !v)}
          className="relative px-0.5 -mx-0.5 type-hint text-[var(--color-accent-text)] underline underline-offset-2 no-drag cursor-pointer"
        >
          What the machine shows
        </button>
        {showTerm ? (
          <pre
            className="mt-2 type-hint [font-family:var(--font-code)] bg-[var(--term-bg)] text-[var(--term-fg)] rounded-[var(--radius-field-multiline)] px-3 py-2 whitespace-pre-wrap break-all"
            data-testid="compute-join-sample"
          >
            {sample}
          </pre>
        ) : null}
      </div>
    </AccessSheet>
  )
}

// ── Waiting for you: the join cards ──────────────────────────────────

export function WaitingForJoins({
  data,
  onChanged,
  onApproved,
}: {
  data: JoinLinksList
  onChanged: () => Promise<void>
  /** Names the owner just approved (Machines says they're added). */
  onApproved: (names: string[]) => void
}): React.JSX.Element | null {
  // One card per link, newest arrival first.
  const cards = useMemo(() => {
    const by = new Map<string, PendingMachine[]>()
    for (const m of data.pending) {
      const list = by.get(m.linkId) ?? []
      list.push(m)
      by.set(m.linkId, list)
    }
    return [...by.entries()]
      .map(([linkId, ms]) => ({ linkId, machines: [...ms].sort((a, b) => b.joinedAt - a.joinedAt) }))
      .sort((a, b) => b.machines[0].joinedAt - a.machines[0].joinedAt)
  }, [data.pending])
  if (cards.length === 0) return null
  const full = data.pending.length >= data.limits.pendingByLink
  return (
    <SettingsGroup
      card
      title="Waiting for you"
      hint="Machines that used a join link. They get no jobs until you approve them."
      testId="compute-join-waiting"
    >
      {cards.map((c, i) => (
        <div key={c.linkId} className="px-4 py-3">
          <JoinCard
            linkId={c.linkId}
            machines={c.machines}
            canApprove={data.canApprove}
            full={full && i === 0}
            onChanged={onChanged}
            onApproved={onApproved}
          />
        </div>
      ))}
    </SettingsGroup>
  )
}

function JoinCard({
  linkId,
  machines,
  canApprove,
  full,
  onChanged,
  onApproved,
}: {
  linkId: string
  machines: PendingMachine[]
  canApprove: boolean
  full: boolean
  onChanged: () => Promise<void>
  onApproved: (names: string[]) => void
}): React.JSX.Element {
  const [picks, setPicks] = useState<Set<string>>(() => new Set())
  const [showAll, setShowAll] = useState(false)
  const [busy, setBusy] = useState<'all' | 'some' | 'reject' | null>(null)
  const [failure, setFailure] = useState<ActionFailure | null>(null)
  // The machines on the card when it first drew (or after the last
  // decision): any other is New.
  const [seen, setSeen] = useState<Set<string>>(() => new Set(machines.map((m) => m.id)))
  const allRef = useRef<HTMLInputElement>(null)
  const headId = useId()

  const n = machines.length
  const picked = machines.filter((m) => picks.has(m.id))
  const k = picked.length
  const shown = showAll ? machines : machines.slice(0, JOIN_CARD_ROWS)
  const more = n - shown.length

  useEffect(() => {
    if (allRef.current) allRef.current.indeterminate = k > 0 && k < n
  }, [k, n])

  const link = machines[0]?.link ?? null
  const label = link?.label ?? machines[0]?.linkLabel ?? null
  const name = label ?? `join link ${linkId}`
  const via = label ? `“${label}”` : `join link ${linkId}`
  const now = nowSec()
  const facts =
    link && link.state === 'live'
      ? `via ${via} · ${link.usesLeft} of ${link.uses} left · ${endsInWords(link.expiresAt, now)}`
      : link
        ? `via ${via} · the link has ended`
        : `via ${via}`
  const count = n === 1 ? '1 machine wants to join' : `${n} machines want to join`

  const decided = (): void => {
    setSeen(new Set(machines.map((m) => m.id)))
    setPicks(new Set())
  }

  const approve = async (ids: string[], which: 'all' | 'some'): Promise<void> => {
    setBusy(which)
    setFailure(null)
    try {
      const out = await approveComputeNodes(ids)
      decided()
      if (out.approved.length) onApproved(out.approved)
      if (out.skipped.length) {
        const ok = out.approved.length ? `${andList(out.approved)} ${out.approved.length === 1 ? 'is' : 'are'} approved. ` : ''
        const not = out.skipped
          .map((s) => {
            const why =
              s.reason === 'removed'
                ? 'it was removed after you opened the card'
                : s.reason === 'approved'
                  ? 'it was approved already'
                  : s.why.replace(/[.\s]+$/, '')
            return `${s.name} wasn’t: ${why}.`
          })
          .join(' ')
        useToastStore.getState().addToast(`${ok}${not}`, 'warning')
      }
    } catch (err) {
      setFailure(failureFor('Couldn’t approve these machines.', 'approve a machine', err))
    } finally {
      setBusy(null)
      void onChanged()
    }
  }

  const reject = async (ms: PendingMachine[]): Promise<void> => {
    if (ms.length === 0) return
    const one = ms.length === 1
    const live = link?.state === 'live'
    const answer = await useConfirmDialogStore.getState().choose({
      title: one ? `Reject ${ms[0].name}?` : `Reject ${ms.length} machines?`,
      message: one
        ? `It’s removed from this server and gets no jobs. The use it took from “${name}” isn’t given back.`
        : `${andList(ms.map((m) => m.name))} are removed from this server and get no jobs. The uses they took from “${name}” aren’t given back.`,
      choices: [
        { id: 'reject', label: 'Reject', hint: 'The link keeps working for other machines.' },
        ...(live ? [{ id: 'reject-revoke', label: 'Reject and turn off the link', hint: 'If the line and code got out: no other machine can join with them.' }] : []),
      ],
    })
    if (answer !== 'reject' && answer !== 'reject-revoke') return
    setBusy('reject')
    setFailure(null)
    try {
      await rejectComputeNodes(
        ms.map((m) => m.id),
        answer === 'reject-revoke',
      )
      decided()
    } catch (err) {
      setFailure(failureFor('Couldn’t reject.', 'reject a machine', err))
    } finally {
      setBusy(null)
      void onChanged()
    }
  }

  const toggle = (id: string, on: boolean): void => {
    setPicks((s) => {
      const next = new Set(s)
      if (on) next.add(id)
      else next.delete(id)
      return next
    })
  }

  return (
    <Surface role2="inset" chamfer className="p-3 space-y-2" role="group" aria-label={`${count}, via ${name}`} data-testid={`compute-join-card-${linkId}`}>
      <div className="flex items-start gap-2.5">
        {canApprove ? (
          <Checkbox
            ref={allRef}
            aria-label="Pick every machine"
            checked={n > 0 && k === n}
            disabled={busy !== null}
            onChange={() => setPicks(k === n ? new Set() : new Set(machines.map((m) => m.id)))}
            className="mt-0.5"
          />
        ) : null}
        <div className="min-w-0">
          <p id={headId} className="type-row font-medium text-[var(--color-text-primary)]" aria-live="polite">
            {count}
          </p>
          <p className={SETTING_ROW_HINT}>{facts}</p>
          {full ? (
            <p className={`type-hint mt-1 ${WARN_INK}`} data-testid="compute-join-pending-full">
              That’s as many as can wait. New machines are turned away until you approve or reject some.
            </p>
          ) : null}
        </div>
      </div>
      <div className="divide-y divide-[var(--color-border)]">
        {shown.map((m) => (
          <JoinRow
            key={m.id}
            m={m}
            canPick={canApprove}
            picked={picks.has(m.id)}
            isNew={!seen.has(m.id)}
            busy={busy !== null}
            onPick={(on) => toggle(m.id, on)}
            onReject={() => void reject([m])}
            onRenamed={() => void onChanged()}
          />
        ))}
        {more > 0 ? (
          <div className="py-2.5">
            <Button variant="quiet" onClick={() => setShowAll(true)}>
              Show {more} more
            </Button>
          </div>
        ) : null}
      </div>
      <p className="type-hint text-[var(--color-text-secondary)] border-t border-[var(--color-border)] pt-2 leading-relaxed" data-testid="compute-join-legend">
        <Tag tone="muted">Says</Tag> marks what a machine reports about itself. It isn’t checked until you approve it. To be sure a
        machine is yours, compare its code with the one it printed.
      </p>
      <div className="flex flex-wrap items-center gap-2">
        {!canApprove ? (
          <span className="type-hint text-[var(--color-text-secondary)]" data-testid="compute-join-owner-only">
            Only the server’s owner approves. You can reject a machine you don’t know.
          </span>
        ) : k === 0 ? (
          <Button variant="accent" disabled={busy !== null} onClick={() => void approve(machines.map((m) => m.id), 'all')}>
            {busy === 'all' ? 'Approving…' : `Approve all (${n})`}
          </Button>
        ) : (
          <>
            <Button variant="accent" disabled={busy !== null} onClick={() => void approve(picked.map((m) => m.id), 'some')}>
              {busy === 'some' ? 'Approving…' : `Approve ${k}`}
            </Button>
            <Button variant="danger-quiet" disabled={busy !== null} onClick={() => void reject(picked)}>
              {busy === 'reject' ? 'Rejecting…' : `Reject ${k}…`}
            </Button>
            <Button variant="quiet" disabled={busy !== null} onClick={() => setPicks(new Set())}>
              Clear
            </Button>
          </>
        )}
      </div>
      <ActionError failure={failure} />
    </Surface>
  )
}

function JoinRow({
  m,
  canPick,
  picked,
  isNew,
  busy,
  onPick,
  onReject,
  onRenamed,
}: {
  m: PendingMachine
  canPick: boolean
  picked: boolean
  isNew: boolean
  busy: boolean
  onPick: (on: boolean) => void
  onReject: () => void
  /** After a rename here (the owner picks the name before approving). */
  onRenamed: () => void
}): React.JSX.Element {
  const tip = useTip()
  const [naming, setNaming] = useState<string | null>(null)
  const [nameBusy, setNameBusy] = useState(false)
  const [nameError, setNameError] = useState<string | null>(null)
  const host = hostnameWords(m)
  const saveName = async (): Promise<void> => {
    const want = (naming ?? '').trim()
    if (want === m.name) {
      setNaming(null)
      return
    }
    if (!validNodeName(want)) {
      setNameError('Use 1 to 32 of a–z, 0–9 and -, starting with a letter or digit.')
      return
    }
    setNameBusy(true)
    setNameError(null)
    try {
      await renameComputeNode(m.id, want)
      setNaming(null)
      onRenamed()
    } catch (err) {
      const info = computeErrorInfo(err)
      setNameError(info.code === 'name_taken' ? `${want} is taken by another machine.` : `Couldn’t rename ${m.name}${info.hint ? `: ${info.hint}` : '.'}`)
    } finally {
      setNameBusy(false)
    }
  }
  const seenId = useId()
  const saysId = useId()
  const toolsId = useId()
  const now = nowSec()
  const route = m.route ? ROUTE_WORD[m.route] ?? m.route : null
  const says = saysWords(m)
  const tools = toolsWords(m)
  const seenParts = [`joined ${agoWords(m.joinedAt, now)}`, ...(route ? [route] : [])]
  return (
    <div className="py-2.5 flex items-start gap-2.5" data-testid={`compute-join-row-${m.name}`}>
      {canPick ? (
        <Checkbox
          aria-label={`Pick ${m.name}`}
          aria-describedby={[seenId, says ? saysId : null, tools ? toolsId : null].filter(Boolean).join(' ')}
          checked={picked}
          disabled={busy}
          onChange={(e) => onPick(e.target.checked)}
          className="mt-0.5"
        />
      ) : null}
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
          {naming === null ? (
            <span className="type-name text-[var(--color-text-primary)]">{m.name}</span>
          ) : (
            <span className="flex items-center gap-1.5">
              <Input
                aria-label={`New name for ${m.name}`}
                value={naming}
                disabled={nameBusy}
                autoFocus
                maxLength={32}
                className="w-48"
                onChange={(e) => setNaming(e.target.value.toLowerCase())}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void saveName()
                  if (e.key === 'Escape') {
                    setNaming(null)
                    setNameError(null)
                  }
                }}
              />
              <Button disabled={nameBusy} onClick={() => void saveName()}>
                Save
              </Button>
              <Button
                variant="ghost"
                disabled={nameBusy}
                onClick={() => {
                  setNaming(null)
                  setNameError(null)
                }}
              >
                Cancel
              </Button>
            </span>
          )}
          {host ? (
            <span className="type-hint text-[var(--color-text-secondary)]" data-testid="compute-join-host">
              {host}
            </span>
          ) : null}
          {canPick && naming === null ? (
            <Button variant="quiet" disabled={busy} onClick={() => setNaming(m.name)} aria-label={`Rename ${m.name}`}>
              Rename
            </Button>
          ) : null}
          {m.askedName && m.askedName !== m.name ? (
            <span className="type-hint text-[var(--color-text-secondary)]">{m.askedName} was taken</span>
          ) : null}
          {isNew ? <Tag tone="accent">New</Tag> : null}
          <span id={seenId} className="type-hint text-[var(--color-text-secondary)]" data-testid="compute-join-seen">
            {seenParts.join(' · ')} · key{' '}
            <span className="tabular-nums" title={tip(m.fingerprint)}>
              {fingerprintShort(m.fingerprint)}
            </span>
            {m.sas ? (
              <>
                {' '}
                · code <span className="tabular-nums text-[var(--color-text-primary)]">{sasWords(m.sas)}</span>
              </>
            ) : null}
          </span>
        </div>
        {nameError ? (
          <p className={`type-hint ${ERROR_INK} mt-0.5`} role="alert" data-testid="compute-join-rename-error">
            {nameError}
          </p>
        ) : null}
        {says ? (
          <div className="mt-1 flex items-baseline gap-2">
            <Tag tone="muted">Says</Tag>
            <span id={saysId} className="type-hint text-[var(--color-text-secondary)]" data-testid="compute-join-says">
              {says}
            </span>
          </div>
        ) : null}
        {tools ? (
          <div className="mt-0.5 flex items-baseline gap-2">
            <Tag tone="muted" aria-hidden="true" className="invisible">
              Says
            </Tag>
            <span id={toolsId} className={`type-hint ${tools.missing ? WARN_INK : 'text-[var(--color-text-secondary)]'}`} data-testid="compute-join-tools">
              {tools.text}
            </span>
          </div>
        ) : null}
      </div>
      <Button variant="danger-quiet" disabled={busy} onClick={onReject} aria-label={`Reject ${m.name}`}>
        Reject…
      </Button>
    </div>
  )
}

// ── Limited until you confirm ────────────────────────────────────────

/** Machines a pre-approved link let in: they run only jobs sent to them by
 *  name until the owner confirms them (Approve). */
export function UnconfirmedMachines({
  data,
  onChanged,
}: {
  data: JoinLinksList
  onChanged: () => Promise<void>
}): React.JSX.Element | null {
  const [busy, setBusy] = useState<string | null>(null)
  const [failure, setFailure] = useState<ActionFailure | null>(null)
  if (data.unconfirmed.length === 0) return null
  const confirmOne = async (m: PendingMachine): Promise<void> => {
    setBusy(m.id)
    setFailure(null)
    try {
      const out = await approveComputeNodes([m.id])
      if (out.skipped.length) useToastStore.getState().addToast(`${m.name} wasn’t confirmed: ${out.skipped[0].why.replace(/[.\s]+$/, '')}.`, 'warning')
    } catch (err) {
      setFailure(failureFor(`Couldn’t confirm ${m.name}.`, 'approve a machine', err))
    } finally {
      setBusy(null)
      void onChanged()
    }
  }
  return (
    <SettingsGroup
      card
      title="Limited until you confirm"
      hint={
        data.unconfirmedNote ??
        'Added by a pre-approved link: it runs jobs sent to it by name, but gets no secrets or GitHub access meant for every machine, and no automatically placed jobs, until you confirm it.'
      }
      testId="compute-join-unconfirmed"
    >
      <div className="divide-y divide-[var(--color-border)]">
        {data.unconfirmed.map((m) => (
          <div key={m.id} className="px-4 py-2.5 flex items-center justify-between gap-4" data-testid={`compute-join-unconfirmed-${m.id}`}>
            <div className="min-w-0">
              <p className="type-row font-medium text-[var(--color-text-primary)] truncate">{m.name}</p>
              <p className={SETTING_ROW_HINT}>
                via {m.linkLabel ? `“${m.linkLabel}”` : `join link ${m.linkId}`} · joined {agoWords(m.joinedAt, nowSec())}
              </p>
            </div>
            {data.canApprove ? (
              <Button variant="accent" disabled={busy !== null} onClick={() => void confirmOne(m)} aria-label={`Confirm ${m.name}`}>
                {busy === m.id ? 'Confirming…' : 'Confirm'}
              </Button>
            ) : (
              <span className="type-hint text-[var(--color-text-secondary)]">The owner confirms</span>
            )}
          </div>
        ))}
      </div>
      <div className="px-4 pb-2">
        <ActionError failure={failure} />
      </div>
    </SettingsGroup>
  )
}
