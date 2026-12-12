import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import { useConnectHostStore } from '@/stores/connect-host'
import { startUsageCachePoll, useSubscriptionUsageStore } from '@/stores/subscription-usage'
import { scopeMayWrite } from '@/kessel/server-scope'
import { roomServerState, usePoolHostStatus, useTopBarScope } from '@/components/TopBar/top-bar-scope'
import {
  buttonChips,
  chipName,
  asOfAgo,
  harnessName,
  isAirgapped,
  isRefreshing,
  limitState,
  limitStateText,
  menuRows,
  needsAttention,
  sourceText,
  updatedAgo,
  type HarnessUsage,
} from '@/lib/subscription-usage'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { LimitBar } from '@/components/Usage/LimitBar'
import { openSettingsPage } from '@/lib/open-settings-page'
import { PRODUCT_NAME } from '@/lib/brand'
import { useHomeServerNav } from '@/stores/nav-mode'
import { useNavServerName } from '@/components/TopBar/nav-server-name'
import { openSubsTokensOn, subsTokensLinkLabel } from './usage-subs-link'
import { useTip } from '@/lib/tip'

/** How often the chip re-draws its countdowns and "updated X ago". */
const CHIP_CLOCK_MS = 30_000

/** Hover text for the chip: whose numbers, and how fresh each row is (P8). */
export function chipTitle(rows: HarnessUsage[], nowMs: number, whose: string | null, failed: string | null): string | undefined {
  const lines: string[] = []
  if (whose) lines.push(`${whose}'s subscription usage`)
  for (const row of rows) {
    const why = needsAttention(row) ? ` · ${limitStateText(row) ?? 'check failed'}` : ''
    const chip = row.chipWindow
    const ago = chip ? asOfAgo(row.asOf ?? chip.observedAt, nowMs) : null
    if (chip && ago) {
      lines.push(`${harnessName(row.harness)}: ${chip.label} ${chip.percent}%, as of ${ago}${why}`)
    } else {
      lines.push(`${harnessName(row.harness)} ${updatedAgo(row.checkedAt, nowMs)}${why}`)
    }
  }
  if (failed) lines.push(`Couldn't read usage: ${failed}`)
  return lines.length > 0 ? lines.join('\n') : undefined
}

/**
 * Subscription allowance. Sibling of TimerButton — not inside it, so the
 * clock hiding itself does not take this button with it.
 *
 * 0.43.2 Z16/Z19: with a remote Home room focused, it shows THAT server's
 * numbers (its CLI logins run the room's agents), read through the room's
 * scope. An offline room or one that needs a sign-in says so; it never
 * shows the window server's numbers instead. The server's name is not
 * drawn here: the centre breadcrumb names it, and the
 * tooltip and menu say whose numbers these are.
 */
export default function UsageButton(): React.JSX.Element {
  const tip = useTip()
  const target = useTopBarScope()
  const entry = useSubscriptionUsageStore((s) => s.entries[target.key])
  const doc = entry?.doc ?? null
  const hasEntry = entry !== undefined
  const load = useSubscriptionUsageStore((s) => s.load)
  const refreshOnOpen = useSubscriptionUsageStore((s) => s.refreshOnOpen)
  const refresh = useSubscriptionUsageStore((s) => s.refresh)
  const windowRemoteName = useConnectHostStore((s) =>
    s.activeHost === 'local' ? null : (s.activeHost.label || s.activeHost.hostname || 'this server'),
  )
  const roomStatus = usePoolHostStatus(target.room ? target.key : null)
  const serverState = target.room ? roomServerState(roomStatus) : 'ok'
  const [open, setOpen] = useState(false)
  const [refreshAsked, setRefreshAsked] = useState(false)
  const [now, setNow] = useState(() => Date.now())
  // The menu floats over the page on the app's popover layer (portalled to
  // <body>), so the top bar's frosted capsule can't trap it under the tiles.
  // In Zen it stays inline: Zen restyles and places it (`ZenUsageTool`).
  const [inZen, setInZen] = useState(false)
  const close = useCallback(() => setOpen(false), [])
  const menu = useAnchoredMenu<HTMLDivElement>({
    open: open && !inZen,
    onClose: close,
    width: 'min',
    minWidth: 240,
    align: 'end',
    gap: 4,
    tabOrder: true,
  })
  const rootRef = menu.anchorRef
  useLayoutEffect(() => {
    setInZen(rootRef.current?.closest('[data-zen-root]') != null)
  }, [rootRef])
  const popoverRef = useRef<HTMLDivElement | null>(null)
  const { menuRef } = menu
  const setPopover = useCallback(
    (el: HTMLDivElement | null) => {
      popoverRef.current = el
      menuRef(el)
    },
    [menuRef],
  )
  const float = (node: React.ReactNode): React.ReactNode => (inZen ? node : menu.portal(node))
  // The anchored menu claims its own box; the inline Zen one claims here.
  useBrowserOverlay({ active: open && inZen, ref: popoverRef, kind: 'menu' })

  // Countdowns, "updated X ago" and windows past their reset stay true
  // without a fetch.
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), CHIP_CLOCK_MS)
    return () => clearInterval(id)
  }, [])

  // Load the shown server's entry when it has none: on mount, when the
  // focused room changes, after a top-switcher change dropped the window's
  // entry (Z11), and when a room's server comes back.
  useEffect(() => {
    if (hasEntry || serverState !== 'ok') return
    void load(target)
  }, [hasEntry, serverState, target, load])

  // Re-read the shown server's cache about once a minute so the daemon's
  // 15-minute background probe reaches the chip without a click. Only the
  // shown server (the window's, or the focused room's) is polled, and only
  // while it is reachable. Paused while the page is hidden.
  useEffect(() => {
    if (serverState !== 'ok') return
    return startUsageCachePoll(target)
  }, [serverState, target])

  useEffect(() => {
    if (open) setNow(Date.now())
  }, [open])

  // Zen's inline menu closes itself; the anchored one closes in its hook.
  useEffect(() => {
    if (!open || !inZen) return
    function onPointer(ev: MouseEvent) {
      if (!rootRef.current?.contains(ev.target as Node)) setOpen(false)
    }
    function onKey(ev: KeyboardEvent) {
      if (ev.key !== 'Escape') return
      // Claimed, like the anchored menu's: only the menu closes.
      ev.preventDefault()
      ev.stopPropagation()
      setOpen(false)
    }
    document.addEventListener('mousedown', onPointer)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('mousedown', onPointer)
      document.removeEventListener('keydown', onKey)
    }
  }, [open, inZen])

  const roomLabel = target.label
  // The Home | Server bar (switch off by default) names the server in the
  // tooltip and offers its Subs / Tokens page at the foot of the menu.
  const homeServerNav = useHomeServerNav()
  const serverName = useNavServerName(roomLabel)
  // The daemon is in air-gap mode: it never checks usage, so say so calmly.
  const airgap = serverState === 'ok' && isAirgapped(doc)
  const chips = serverState === 'ok' ? buttonChips(doc, now) : []
  // P8 / B22: an expired sign-in or a failed check stays listed and says why.
  const rows = doc && serverState === 'ok' && !airgap ? menuRows(doc) : []
  const anySignedIn = rows.length > 0
  // The last read of the cache failed (the numbers shown may be old).
  const readFailed = serverState === 'ok' ? (entry?.error ?? null) : null
  const warn = serverState === 'ok' && !airgap && (readFailed !== null || rows.some(needsAttention))
  // The daemon answers the saved numbers at once and checks behind them
  // (P5); an older daemon answers only after its check (`refreshAsked`).
  const refreshing = refreshAsked || (serverState === 'ok' && isRefreshing(doc))
  // A view-only room (an older server) only reads (Z16).
  const mayRefresh = serverState === 'ok' && scopeMayWrite(target.scope, 'usage/subscriptions/refresh')
  // Whose logins these are, when they aren't this computer's.
  const whose = target.room ? (target.scope.isRemote ? roomLabel : null) : windowRemoteName

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const noDrag = { WebkitAppRegion: 'no-drag' } as any

  return (
    <div className="relative flex items-center no-drag" ref={rootRef}>
      <button
        type="button"
        aria-label="Subscription usage"
        aria-expanded={open}
        aria-haspopup="dialog"
        data-testid="subscription-usage"
        data-tour="topbar-usage"
        className="flex h-6 cursor-pointer items-center gap-[13px] px-1.5 text-[11px] font-mono tabular-nums text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)] transition-colors"
        style={noDrag}
        onClick={() => {
          setOpen((was) => {
            if (!was && serverState === 'ok') void refreshOnOpen(target)
            return !was
          })
        }}
        title={tip(chipTitle(rows, now, serverName, readFailed))}
      >
        {/* No server name here any more; the top bar's
            centre breadcrumb names a remote room's server. The tooltip and
            the menu still say whose usage this is. */}
        {/* A top bar too narrow for its items (top-bar-fit.ts) hides the
            words and percentages: the agent marks, or the gauge, stay. */}
        {serverState === 'offline' ? (
          <span data-testid="usage-server-state" data-top-bar-label="usage">offline</span>
        ) : serverState === 'signin' ? (
          <span data-testid="usage-server-state" data-top-bar-label="usage">Sign in</span>
        ) : airgap ? (
          <span data-testid="usage-airgap" data-top-bar-label="usage">Off (air-gap)</span>
        ) : chips.length > 0 ? (
          chips.map((chip) => {
            // Antigravity: one chip per limit group (Gemini, Claude/GPT).
            const group = chip.label ? `-${chip.label.toLowerCase().replace(/[^a-z0-9]+/g, '-')}` : ''
            return (
              <span
                key={`${chip.harness}${group}`}
                className="flex items-center gap-1"
                data-testid={`usage-chip-${chip.harness}${group}`}
                aria-label={`${chipName(chip)} ${chip.used}%`}
              >
                <AgentIcon agent={chip.harness} size={14} />
                {chip.label ? <span data-top-bar-label="usage">{chip.label}</span> : null}
                <span data-top-bar-label="usage">{chip.used}%</span>
              </span>
            )
          })
        ) : (
          <span data-top-bar-label="usage">Usage</span>
        )}
        {chips.length > 0 && serverState !== 'offline' && serverState !== 'signin' && !airgap ? null : <UsageGauge />}
        {warn ? (
          <span data-testid="usage-warning" aria-label="Usage check needs attention" className="text-[var(--color-status-warn-text)]">
            ⚠
          </span>
        ) : null}
      </button>
      {open && float(
        <div
          ref={setPopover}
          role="dialog"
          aria-label="Subscription usage"
          data-testid="subscription-usage-menu"
          {...floatMaterial('popover')} className={`${inZen ? 'absolute right-0 top-full z-50 mt-1 ' : ''}min-w-[240px] border border-[var(--color-border)] bg-[var(--color-bg)] px-3 py-2 shadow-lg`}
          style={inZen ? noDrag : { ...menu.style, ...noDrag }}
        >
          {whose !== null && (
            <p data-testid="subscription-usage-whose" className="mb-2 text-[11px] text-[var(--color-text-muted)]">
              These numbers are {whose}&apos;s logins, not this computer&apos;s.
            </p>
          )}
          {serverState === 'offline' ? (
            <p className="text-[12px] text-[var(--color-text-secondary)]">{roomLabel} is offline.</p>
          ) : serverState === 'signin' ? (
            <p className="text-[12px] text-[var(--color-text-secondary)]">Sign in to {roomLabel} to see its usage.</p>
          ) : airgap ? (
            <p data-testid="usage-airgap-note" className="text-[12px] text-[var(--color-text-secondary)]">
              Off in air-gap mode. {PRODUCT_NAME} does not check subscription usage while air-gap is on.
            </p>
          ) : rows.length === 0 || !anySignedIn ? (
            <p className="text-[12px] text-[var(--color-text-secondary)]">
              Nothing is signed in
            </p>
          ) : null}
          {readFailed !== null ? (
            <p data-testid="subscription-usage-read-error" className="mb-1 text-[11px] text-[var(--color-status-warn-text)]">
              Couldn&apos;t read usage: {readFailed}
            </p>
          ) : null}
          {rows.map((row, index) => (
            <section
              key={row.harness}
              className={
                index === 0
                  ? ''
                  : 'mt-2 border-t border-[var(--color-border)] -mx-3 px-3 pt-2'
              }
            >
              <header className="text-[12px] text-[var(--color-text-primary)]">
                {harnessName(row.harness)}
                {row.plan ? ` · ${row.plan}` : ''}
              </header>
              <MenuRowState
                row={row}
                now={now}
                canSignIn={!target.room}
                whose={roomLabel}
                onSignIn={() => {
                  setOpen(false)
                  void openSettingsPage('llm-tokens')
                }}
              />
              {row.windows.map((window) => (
                <div key={`${row.harness}:${window.id ?? window.label}`} className="mt-1">
                  <LimitBar window={window} nowMs={now} />
                </div>
              ))}
            </section>
          ))}
          <div className="mt-2 flex justify-end">
            <button
              type="button"
              data-testid="subscription-usage-refresh"
              className="cursor-pointer text-[11px] font-mono text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] disabled:cursor-default disabled:opacity-60"
              disabled={refreshing || !mayRefresh}
              title={
                tip(mayRefresh
                  ? undefined
                  : serverState === 'ok'
                    ? `View only: ${roomLabel ?? 'this server'} runs an older ${PRODUCT_NAME}`
                    : undefined)
              }
              onClick={() => {
                setRefreshAsked(true)
                void refresh(target).finally(() => setRefreshAsked(false))
              }}
            >
              {refreshing ? 'Refreshing…' : 'Refresh'}
            </button>
          </div>
          {homeServerNav && serverName !== null && (
            <div className="-mx-3 mt-2 border-t border-[var(--color-border)] pt-1">
              <button
                type="button"
                data-testid="subscription-usage-open-subs"
                className="w-full cursor-pointer px-3 py-1.5 text-left text-[11px] text-[var(--color-text-secondary)] transition-colors hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)]"
                onClick={() => {
                  setOpen(false)
                  openSubsTokensOn(target)
                }}
              >
                {subsTokensLinkLabel(serverName)}
              </button>
            </div>
          )}
        </div>,
      )}
    </div>
  )
}

/** Under a menu row's name: why there are no (fresh) numbers, how old they
 *  are, and for an expired sign-in the way to fix it (P8, B21, B22). */
function MenuRowState({
  row,
  now,
  canSignIn,
  whose,
  onSignIn,
}: {
  row: HarnessUsage
  now: number
  /** The window's own server: Settings can sign it in again. A room's
   *  server is signed in on that server. */
  canSignIn: boolean
  whose: string | null
  onSignIn: () => void
}): React.JSX.Element {
  const state = limitState(row)
  const why = limitStateText(row)
  const live = sourceText(row.source)
  const attention = needsAttention(row)
  return (
    <div data-testid={`usage-row-state-${row.harness}`}>
      {why ? (
        <p className={`text-[11px] ${attention ? 'text-[var(--color-status-warn-text)]' : 'text-[var(--color-text-muted)]'}`}>
          {attention ? '⚠ ' : ''}
          {why}
        </p>
      ) : null}
      {state === 'expired' ? (
        canSignIn ? (
          <button
            type="button"
            data-testid={`usage-sign-in-again-${row.harness}`}
            className="mt-0.5 cursor-pointer text-[11px] text-[var(--color-accent)] hover:underline"
            onClick={onSignIn}
          >
            Sign in again
          </button>
        ) : (
          <p className="text-[11px] text-[var(--color-text-muted)]">Sign in again on {whose ?? 'that server'}.</p>
        )
      ) : null}
      <p className="text-[10px] text-[var(--color-text-muted)]" data-testid={`usage-row-age-${row.harness}`}>
        {updatedAgo(row.checkedAt, now)}
        {live ? ` · ${live}` : ''}
      </p>
    </div>
  )
}

/** The Usage pill's mark when the top bar is too narrow for its word: three
 *  rising bars, in the text colour. */
function UsageGauge(): React.JSX.Element {
  return (
    <span data-top-bar-glyph="usage" aria-hidden="true" className="items-center">
      <svg width="14" height="14" viewBox="0 0 14 14" fill="currentColor">
        <rect x="1.5" y="8" width="2.5" height="4.5" rx="0.5" />
        <rect x="5.75" y="5" width="2.5" height="7.5" rx="0.5" />
        <rect x="10" y="2" width="2.5" height="10.5" rx="0.5" />
      </svg>
    </span>
  )
}
