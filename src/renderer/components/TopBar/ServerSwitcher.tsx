// ServerSwitcher — the top-bar control that picks which
// K2 daemon the app talks to (K2 Connect client UX, build order step #2).
//
// Dropdown contents (PRD §1):
//   - "This computer" (local bundled daemon; "Local" before 0.43.2, Z20) —
//     always first, never needs auth. It is PINNED: it sits under the
//     search box, outside the scrolling list, so a long address book scrolls
//     under it and the way home is always on screen. It stays pinned while
//     searching too, even when the query doesn't match it.
//   - every saved ConnectHost, alphabetical by label (case-insensitive;
//     hostname as tiebreaker so the list is stable).
//   - "Add a server…" — routes to Settings → Connections (the address
//     book). We do NOT add inline in the dropdown (PRD §1).
//
// Selecting a saved host goes through `pickHost` (step #3): a host with a
// remembered/in-memory token switches silently; one without drops into
// the full-screen sign-in (mounted by ConnectionGate).
//
// The active host's label + a status dot (connected / connecting /
// offline) sit in the trigger. The color-coded latency
// readout is step #5 — a clean seam is left (the dot reads the gate's
// connectionStatus today).
//
// When `activeHost === 'local'` this is purely cosmetic — selecting
// "Local" is the no-op default and behaves byte-identically to today.

import { useState, useRef, useEffect, useCallback, useMemo } from 'react'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import {
  useConnectHostStore,
  type ConnectHost,
  type ConnectionStatus,
} from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { useAddServerFocusStore } from '@/stores/add-server-focus'
import { closeServerSwitcherRestoringFocus, useServerSwitcherStore } from '@/stores/server-switcher'
import { reviveRemoteSession } from '@/lib/remote-session'
import type { RemoteRecoveryState } from '@/lib/remote-recovery'
import { webFeatures } from '@/web/features'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { useTopBarScope } from './top-bar-scope'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { K2_ICON_PX, ServerIcon } from '@/components/icons/K2Icons'
import { statusColor } from './server-status'
import { openableHosts } from '@/lib/voice-chat-only'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import { PRODUCT_NAME } from '@/lib/brand'
import { useHomeServerNav } from '@/stores/nav-mode'
import { useTip } from '@/lib/tip'

/** Address shown under a saved host in the dropdown. Omit default
 *  https port 443 (`rosita.k2.dev`, not `rosita.k2.dev:443`). LAN /
 *  non-443 keep the port. Same rule as Connections tiles / RemoteSignIn. */
export function hostDisplayAddress(
  h: Pick<ConnectHost, 'hostname' | 'port' | 'secure'>,
): string {
  return h.secure && h.port === 443 ? h.hostname : `${h.hostname}:${h.port}`
}

export type SwitcherOption = 'local' | ConnectHost

export function serverSwitcherOptions(
  showLocal: boolean,
  hostsSorted: ConnectHost[],
): SwitcherOption[] {
  const out: SwitcherOption[] = []
  if (showLocal) out.push('local')
  out.push(...hostsSorted)
  return out
}

/** Search → first match. Idle open → currently connected host, else 0.
 *  This computer is pinned and always in `options`, so while searching it
 *  is skipped when the query doesn't match it (`localMatches` false) and a
 *  host does — Enter then picks the first matching host, not home. */
export function defaultSwitcherHighlight(
  options: SwitcherOption[],
  activeHost: 'local' | ConnectHost,
  searching: boolean,
  localMatches = true,
): number {
  if (options.length === 0) return 0
  if (searching) {
    if (options[0] === 'local' && !localMatches && options.length > 1) return 1
    return 0
  }
  if (activeHost === 'local') {
    const i = options.findIndex((o) => o === 'local')
    return i >= 0 ? i : 0
  }
  const i = options.findIndex((o) => o !== 'local' && o.id === activeHost.id)
  return i >= 0 ? i : 0
}

/**
 * The host indicator's color + tooltip, folding the ACTIVE remote's
 * three-state recovery surface (lib/remote-recovery.ts) over the plain
 * connection status: 'reconnecting' says the server is restarting/booting
 * (with the boot phase when known), 'reauthenticating' shows the silent
 * re-login, and 'signin-required' goes RED — the one state that needs the
 * user. Exported for tests.
 */
export function hostIndicator(
  status: ConnectionStatus,
  recovery: RemoteRecoveryState,
  isRemoteActive: boolean,
): { color: string; title: string } {
  if (isRemoteActive) {
    switch (recovery.kind) {
      case 'reconnecting':
        return {
          color: '#d29922',
          title:
            recovery.bootPhase !== null
              ? `Server restarting (${recovery.bootPhase})… reconnecting automatically`
              : 'Reconnecting… retrying automatically',
        }
      case 'reauthenticating':
        return { color: '#d29922', title: 'Re-authenticating…' }
      case 'signin-required':
        return { color: '#f85149', title: 'Sign-in required — select this server to sign in' }
      case 'wedged':
        return {
          color: '#f85149',
          title: `Connection is stuck at the system network layer — restart ${PRODUCT_NAME} to clear it`,
        }
      case 'connected':
        break // fall through to the plain connection status
    }
  }
  return { color: statusColor(status), title: `Connection: ${status}` }
}

/** The current server's connection mark in the menu. Its corners read
 *  `--radius-status`, like every status mark: a square in Terminal, a
 *  round dot in Glass. */
function StatusDot({ status }: { status: ConnectionStatus }): React.JSX.Element {
  const tip = useTip()
  return (
    <span
      aria-label={`connection ${status}`}
      title={tip(`Connection: ${status}`)}
      data-server-status={status}
      style={{
        width: 7,
        height: 7,
        borderRadius: 'var(--radius-status, 0px)',
        background: statusColor(status),
        flexShrink: 0,
        display: 'inline-block',
      }}
    />
  )
}

// One document mousedown for every mounted switcher. A display:none copy
// (Settings shell, Wiki, Feedback, Projects after everOpened) stays in the
// tree; any [data-server-switcher] root counts as inside so that copy cannot
// close the menu before the visible row's click. A target outside all of
// them still closes.
const SERVER_SWITCHER_ROOT = '[data-server-switcher]'
let outsideClickUsers = 0

function targetInsideServerSwitcher(target: EventTarget | null): boolean {
  if (!(target instanceof Node)) return false
  const el = target instanceof Element ? target : target.parentElement
  return el?.closest(SERVER_SWITCHER_ROOT) != null
}

function onServerSwitcherOutsideMouseDown(e: MouseEvent): void {
  if (document.querySelector(SERVER_SWITCHER_ROOT) == null) return
  if (targetInsideServerSwitcher(e.target)) return
  useServerSwitcherStore.getState().setOpen(false)
}

function retainServerSwitcherOutsideClick(): () => void {
  if (outsideClickUsers === 0) {
    document.addEventListener('mousedown', onServerSwitcherOutsideMouseDown)
  }
  outsideClickUsers += 1
  return () => {
    outsideClickUsers -= 1
    if (outsideClickUsers === 0) {
      document.removeEventListener('mousedown', onServerSwitcherOutsideMouseDown)
    }
  }
}

/** What the switcher calls this computer's daemon, everywhere (Z20). */
export const THIS_COMPUTER_LABEL = LOCAL_SCOPE_LABEL

/** 0.46.0 experiment: the trigger is one fixed width so
 *  the top bar never shifts when the server changes; a longer name ends in
 *  an ellipsis (the full name is in the tooltip). 140px (two 10px
 *  trims from the first 160) leaves ~90px for the name at 11px after
 *  the icon, chevron and border — `rosita.k2.dev`, `zoe.k2.dev` and
 *  `This computer` fit whole. Exported for tests. */
export const SERVER_SWITCHER_WIDTH_PX = 140
export const SERVER_SWITCHER_WIDTH_CLASS = 'w-[140px] shrink-0'
/** The server icon at the trigger's left (its LEDs are the status light):
 *  A3's one 16px top-bar icon size. */
export const SERVER_ICON_PX = K2_ICON_PX

/** The trigger's chip look (a background or
 *  a wrap-around border): a soft theme wash with a 1px low-contrast border
 *  all round and the theme's field radius (square in the default theme,
 *  rounded where the theme rounds fields). Hover and the open dropdown
 *  lift it a step. Tokens only, so every theme gets its own
 *  shades. Exported for tests. */
export const SERVER_CHIP_BASE_CLASS =
  'border rounded-[var(--radius-field)] transition-colors'
export const SERVER_CHIP_REST_CLASS =
  'bg-[var(--color-overlay-soft-bg)] border-[var(--color-overlay-soft-border)] text-[var(--color-text-secondary)]'
export const SERVER_CHIP_LIFT_CLASS =
  'bg-[var(--color-bg-elevated)] border-[var(--color-border-strong)] text-[var(--color-text-primary)]'
export const SERVER_CHIP_HOVER_CLASS =
  'hover:bg-[var(--color-bg-elevated)] hover:border-[var(--color-border-strong)] hover:text-[var(--color-text-primary)]'

export function serverChipClass({ open }: { open: boolean }): string {
  return `${SERVER_CHIP_BASE_CLASS} ${open ? SERVER_CHIP_LIFT_CLASS : `${SERVER_CHIP_REST_CLASS} ${SERVER_CHIP_HOVER_CLASS}`}`
}

/**
 * `followRoom` (the Agents/Home bar only, Z36): while a remote Home room is
 * focused, the trigger still names and lights the WINDOW's server (the
 * centre breadcrumb names the room's server), and carries
 * `data-follows-room`. The dropdown checks the window's own server and
 * starts with "Looking at {server} (Home room)". Picking a server still
 * switches the window; picking the room's own server promotes the room (Z7).
 *
 * `triggerHidden` (Home): no trigger and no room taken in the bar. The menu
 * still opens from ⌘L and Switch Server; while it is open the trigger shows
 * in its usual spot, naming the current server, with the menu under it
 *. It floats there (absolute, fading in) so nothing in
 * the bar moves, and goes again when the menu closes. The negative margin
 * cancels the bar's gap.
 */
export default function ServerSwitcher({
  navSlot = false,
  standalone = false,
  ...props
}: {
  followRoom?: boolean
  triggerHidden?: boolean
  /** The Home | Server bar's own picker (NavLeft). */
  navSlot?: boolean
  /** A bar with no page tabs (the connecting screen): always shown. */
  standalone?: boolean
} = {}): React.JSX.Element | null {
  // The Home | Server bar (switch off by default) holds the picker in its
  // own left cluster, so the copy each bar puts after its page tabs stands
  // aside. Off, every bar is today's.
  const homeServerNav = useHomeServerNav()
  if (homeServerNav && !navSlot && !standalone) return null
  return <ServerSwitcherBody {...props} navSlot={navSlot} standalone={standalone} />
}

function ServerSwitcherBody({
  followRoom = false,
  triggerHidden = false,
  navSlot = false,
  standalone = false,
}: {
  followRoom?: boolean
  triggerHidden?: boolean
  /** The Home | Server bar's picker: it carries the guided tours' anchors. */
  navSlot?: boolean
  standalone?: boolean
}): React.JSX.Element | null {
  const tip = useTip()
  const followed = useTopBarScope(followRoom)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const hosts = useConnectHostStore((s) => s.hosts)
  const connectionStatus = useConnectHostStore((s) => s.connectionStatus)
  const recovery = useConnectHostStore((s) => s.recovery)
  const pickHost = useConnectHostStore((s) => s.pickHost)
  const openSettings = useSettingsStore((s) => s.openSettings)
  const requestAddServerFocus = useAddServerFocusStore((s) => s.requestAddServerFocus)
  const open = useServerSwitcherStore((s) => s.open)
  const setOpen = useServerSwitcherStore((s) => s.setOpen)
  const toggle = useServerSwitcherStore((s) => s.toggle)

  const [query, setQuery] = useState('')
  const [highlighted, setHighlighted] = useState(0)
  const searchRef = useRef<HTMLInputElement | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  // The dropdown hangs over the room; a Browser page under it freezes.
  const popoverRef = useRef<HTMLDivElement | null>(null)
  useBrowserOverlay({ active: open, ref: popoverRef, kind: 'menu' })

  // Close on Escape per copy (idempotent). Outside click is one shared
  // listener — see retainServerSwitcherOutsideClick.
  useEffect(() => {
    if (!open) return
    const releaseOutsideClick = retainServerSwitcherOutsideClick()
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        // Claimed, so the page under it (Library, Settings) stays open.
        e.preventDefault()
        e.stopPropagation()
        closeServerSwitcherRestoringFocus()
      }
    }
    document.addEventListener('keydown', onKey)
    return () => {
      releaseOutsideClick()
      document.removeEventListener('keydown', onKey)
    }
  }, [open])

  // Open → focus + select the search field so typing replaces immediately.
  useEffect(() => {
    if (!open) {
      setQuery('')
      return
    }
    const el = searchRef.current
    if (!el) return
    el.focus()
    el.select()
  }, [open])

  const activeLabel = activeHost === 'local' ? THIS_COMPUTER_LABEL : activeHost.label
  // Z20: a focused remote room's server, or null (the window's own server).
  const roomServer = followed.room ? followed.label : null

  // Saved remotes only — This computer is pinned above the scroller. Sort by display
  // label so a long address book is scannable; hostname breaks ties. A Voice
  // & Chat only server is never offered (prd-voice-chat-only-members-v1
  // §8.2): its rooms are in the headset.
  const hostsSorted = useMemo(() => {
    const sorted = openableHosts(hosts).sort((a, b) => {
      const byLabel = a.label.localeCompare(b.label, undefined, {
        sensitivity: 'base',
        numeric: true,
      })
      if (byLabel !== 0) return byLabel
      return a.hostname.localeCompare(b.hostname, undefined, {
        sensitivity: 'base',
        numeric: true,
      })
    })
    const q = query.trim().toLowerCase()
    if (!q) return sorted
    return sorted.filter((h) => {
      const hay = `${h.label} ${h.hostname} ${h.port}`.toLowerCase()
      return hay.includes(q)
    })
  }, [hosts, query])

  // Whether the query names This computer. It stays pinned either way (it
  // is the way home); this only decides whether search highlights it.
  const localMatches = useMemo(() => {
    const q = query.trim().toLowerCase()
    return !q || 'local'.includes(q) || THIS_COMPUTER_LABEL.toLowerCase().includes(q)
  }, [query])

  const options = useMemo(() => serverSwitcherOptions(true, hostsSorted), [hostsSorted])
  // Nothing matches at all (This computer still shows, pinned).
  const noMatch = !localMatches && hostsSorted.length === 0

  // Search → always highlight the first match. Empty query → the
  // currently connected host (or the first row).
  useEffect(() => {
    if (!open) {
      setHighlighted(0)
      return
    }
    setHighlighted(
      defaultSwitcherHighlight(options, activeHost, query.trim().length > 0, localMatches),
    )
  }, [open, query, options, activeHost, localMatches])

  // Only rows in the scroller scroll into view; the pinned row is always
  // on screen.
  useEffect(() => {
    if (!open) return
    const el = scrollRef.current?.querySelector('[data-switcher-highlighted="true"]')
    if (el instanceof HTMLElement) {
      el.scrollIntoView({ block: 'nearest' })
    }
  }, [open, highlighted])

  const pick = useCallback(
    (h: 'local' | ConnectHost) => {
      // Re-picking the ALREADY-ACTIVE remote is the user's manual "reconnect"
      // gesture. pickHost would silently selectHost (hostKey unchanged → the
      // gate never re-probes), which is a dead end when the host's session
      // went stale after a remote restart/update. Instead:
      //   - 'signin-required' → route straight to the login surface (the one
      //     state that needs the user; never a dead reconnect).
      //   - otherwise → force a session revival: whoami-confirm + re-login
      //     with the remembered password (raising RemoteSignIn only if that
      //     can't proceed).
      const state = useConnectHostStore.getState()
      const active = state.activeHost
      if (h !== 'local' && active !== 'local' && active.id === h.id) {
        if (state.recovery.kind === 'signin-required') {
          state.requestSignIn(active)
        } else {
          void reviveRemoteSession(h.id, { force: true })
        }
        setOpen(false)
        return
      }
      // pickHost decides silent-switch vs full-screen sign-in (step #3).
      pickHost(h)
      setOpen(false)
    },
    [pickHost],
  )

  // PRD §1: "Add a server…" routes to Settings → Connections (the
  // address book), NOT an inline add form. Beyond opening the section, we
  // ask the Connections "Add a Server" form to reveal itself, scroll into
  // view, and focus its first input — so the user lands ready to type.
  const goToConnections = useCallback(() => {
    setOpen(false)
    openSettings('connections')
    requestAddServerFocus()
  }, [openSettings, requestAddServerFocus])

  const pickOption = useCallback(
    (opt: SwitcherOption): void => {
      if (opt === 'local') pick('local')
      else pick(opt)
    },
    [pick],
  )

  const onSearchKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>): void => {
      if (e.key === 'ArrowDown') {
        e.preventDefault()
        e.stopPropagation()
        if (options.length === 0) return
        setHighlighted((i) => (i + 1) % options.length)
        return
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault()
        e.stopPropagation()
        if (options.length === 0) return
        setHighlighted((i) => (i - 1 + options.length) % options.length)
        return
      }
      if (e.key === 'Enter') {
        e.preventDefault()
        e.stopPropagation()
        const opt = options[highlighted]
        if (opt) pickOption(opt)
      }
    },
    [options, highlighted, pickOption],
  )

  // Hosted web: lock to the single same-origin host — no multi-host
  // switcher, no "Local", no "Add a server…". (After all hooks.)
  if (!webFeatures.multiHost) {
    if (triggerHidden) return null
    const ind = hostIndicator(connectionStatus, recovery, activeHost !== 'local')
    return (
      <div
        className="relative no-drag"
        style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
      >
        <div
          data-server-switcher=""
          className={`${SERVER_SWITCHER_WIDTH_CLASS} ${SERVER_CHIP_BASE_CLASS} ${SERVER_CHIP_REST_CLASS} flex items-center gap-1.5 h-6 px-1.5 text-[11px]`}
          title={tip(`${activeLabel} — ${ind.title}`)}
          aria-label={`Connected host: ${activeLabel} — ${ind.title}`}
        >
          <ServerIcon ledColor={ind.color} size={SERVER_ICON_PX} label={ind.title} />
          <span className="min-w-0 flex-1 truncate" data-top-bar-label="server">{activeLabel}</span>
        </div>
      </div>
    )
  }

  // Recovery-aware status: amber while restarting/re-authenticating, red
  // when sign-in is required (the only user-action state). Shown as the
  // server icon's LEDs; the words are in the tooltip and accessible name.
  const ind = hostIndicator(connectionStatus, recovery, activeHost !== 'local')
  // The trigger always names the WINDOW's server, also
  // while Home shows a room on another server; the top bar's centre
  // breadcrumb (`TopBarTitle`) names the room's server instead.
  const shownServer = activeLabel

  return (
    <div
      data-server-switcher=""
      className="relative no-drag"
      style={
        {
          WebkitAppRegion: 'no-drag',
          ...(triggerHidden ? { width: 0, height: 24, marginRight: -TRAFFIC_LIGHT_CLUSTER_GAP_PX } : null),
        } as React.CSSProperties
      }
    >
      {(!triggerHidden || open) && (
        <button
          onClick={() => toggle()}
          data-testid="server-switcher-trigger"
          data-home-reveal={triggerHidden ? '' : undefined}
          data-material="frost"
          data-frost-shape="pill"
          data-nav-picker=""
          // On its own (the connecting screen) it takes the buttons' cut in
          // Terminal; in the bar, the group it sits in has it.
          data-k2-chamfer={standalone ? 'control' : undefined}
          // Guided tours ring the bar's picker, never Home's hidden one.
          data-tour={navSlot && !triggerHidden ? 'nav-picker' : undefined}
          data-follows-room={roomServer !== null ? 'true' : undefined}
          aria-expanded={open}
          data-server-switcher=""
          className={`${SERVER_SWITCHER_WIDTH_CLASS} ${serverChipClass({ open })} ${triggerHidden ? 'absolute left-0 top-1/2 -translate-y-1/2 ' : ''}flex items-center justify-start gap-1.5 h-6 px-1.5 text-[11px] no-drag`}
          title={tip(`${activeLabel} — ${ind.title} (⌘L)`)}
          aria-label={`${shownServer} — ${ind.title}`}
          aria-keyshortcuts="Meta+L"
        >
          <ServerIcon ledColor={ind.color} size={SERVER_ICON_PX} />
          <span className="min-w-0 flex-1 truncate text-left" data-testid="server-switcher-label" data-top-bar-label="server">
            {shownServer}
          </span>
          <svg className="shrink-0" width="8" height="8" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
            <polyline points="2 4 5 7 8 4" />
          </svg>
        </button>
      )}

      {open && (
        <div
          ref={popoverRef}
          data-tour={navSlot ? 'nav-picker-menu' : undefined}
          {...floatMaterial('menu')} {...MENU_LIST} className="absolute left-0 top-7 z-50 w-[260px] rounded-[var(--radius-box)] border border-[var(--color-border)] bg-[var(--color-bg)] shadow-lg text-[12px] flex flex-col"
        >
          {roomServer !== null && (
            <div
              data-testid="server-switcher-looking-at"
              className="px-3 pt-1 pb-1.5 text-[11px] text-[var(--color-text-muted)] truncate"
            >
              Looking at {roomServer} (Home room)
            </div>
          )}
          <div className="pb-1">
            <input
              ref={searchRef}
              type="text"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value)
                setHighlighted(0)
              }}
              onKeyDown={onSearchKeyDown}
              onFocus={(e) => e.currentTarget.select()}
              placeholder="Search servers…"
              aria-label="Search servers"
              aria-activedescendant={
                options[highlighted]
                  ? `server-switcher-opt-${optionKey(options[highlighted])}`
                  : undefined
              }
              className="w-full h-7 px-2 text-[11px] bg-[var(--color-bg)] border border-[var(--color-border)] text-[var(--color-text-primary)] placeholder-[var(--color-text-muted)] outline-none"
            />
          </div>

          {/* One listbox: the pinned This computer row, then the scroller.
              The pinned row is outside the scroller so the list scrolls under
              it, and ↑/↓ (one `options` array) cross between them. */}
          <div role="listbox" aria-label="Servers" className="flex flex-col min-h-0">
            <div data-testid="server-switcher-pinned" className="shrink-0">
              <SwitcherRow
                id="server-switcher-opt-local"
                label={THIS_COMPUTER_LABEL}
                active={activeHost === 'local'}
                highlighted={options[highlighted] === 'local'}
                statusDot={activeHost === 'local' ? connectionStatus : null}
                onClick={() => pick('local')}
                onHover={() => {
                  const i = options.findIndex((o) => o === 'local')
                  if (i >= 0) setHighlighted(i)
                }}
              />
              {(hostsSorted.length > 0 || noMatch) && (
                <div className="my-1 h-px bg-[var(--color-border)]" />
              )}
            </div>

            <div
              ref={scrollRef}
              data-testid="server-switcher-scroll"
              className="max-h-[min(320px,calc(var(--k2-vh)*0.6))] overflow-y-auto overscroll-contain [scrollbar-gutter:stable]"
            >
              {hostsSorted.map((h) => {
                const isActive = activeHost !== 'local' && activeHost.id === h.id
                const isHi = options[highlighted] !== 'local' && options[highlighted]?.id === h.id
                return (
                  <SwitcherRow
                    key={h.id}
                    id={`server-switcher-opt-${h.id}`}
                    label={h.label}
                    sublabel={hostDisplayAddress(h)}
                    active={isActive}
                    highlighted={isHi}
                    statusDot={isActive ? connectionStatus : null}
                    onClick={() => pick(h)}
                    onHover={() => {
                      const i = options.findIndex((o) => o !== 'local' && o.id === h.id)
                      if (i >= 0) setHighlighted(i)
                    }}
                  />
                )
              })}

              {noMatch && (
                <div className="px-3 py-2 text-[11px] text-[var(--color-text-muted)]">
                  No matching servers
                </div>
              )}
            </div>
          </div>

          <div className="my-1 h-px bg-[var(--color-border)]" />

          {/* PRD §1: routes to Settings → Connections (the address book). */}
          <button
            onClick={goToConnections}
            {...MENU_ROW}
            className="w-full text-left px-3 py-1.5 text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)] transition-colors"
          >
            Add a server…
          </button>
        </div>
      )}
    </div>
  )
}

function optionKey(opt: SwitcherOption): string {
  return opt === 'local' ? 'local' : opt.id
}

function SwitcherRow({
  id,
  label,
  sublabel,
  active,
  highlighted,
  statusDot,
  onClick,
  onHover,
}: {
  id?: string
  label: string
  sublabel?: string
  active: boolean
  highlighted?: boolean
  statusDot: ConnectionStatus | null
  onClick: () => void
  onHover?: () => void
}): React.JSX.Element {
  return (
    <button
      id={id}
      role="option"
      aria-selected={highlighted === true}
      data-switcher-highlighted={highlighted ? 'true' : undefined}
      {...MENU_ROW}
      onClick={onClick}
      onMouseEnter={onHover}
      className={`w-full text-left px-3 py-1.5 flex items-center gap-2 transition-colors ${
        highlighted
          ? 'text-[var(--color-text-primary)] bg-[var(--color-accent)]/15'
          : active
            ? 'text-[var(--color-text-primary)] bg-[var(--color-bg-elevated)]'
            : 'text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)]'
      }`}
    >
      {statusDot !== null ? (
        <StatusDot status={statusDot} />
      ) : (
        <span data-server-status-slot="" style={{ width: 7, flexShrink: 0 }} />
      )}
      <span className="flex flex-col min-w-0">
        <span className="truncate">{label}</span>
        {sublabel && (
          <span className="text-[10px] text-[var(--color-text-muted)] truncate">{sublabel}</span>
        )}
      </span>
      {active && (
        <svg className="ml-auto" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
          <polyline points="2 6 5 9 10 3" />
        </svg>
      )}
    </button>
  )
}
