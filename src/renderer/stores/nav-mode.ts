// The Home | Server top bar (variant F), on by default.
//
// The switch: `k2.nav.homeServer` in this computer's storage, through the
// per-computer flag helper: missing (or '1') is on, '0' is off. Settings →
// General → Troubleshooting → "Home and Server top bar" sets it. It only
// applies in a window that shows pages (not Focus or ticket windows, not the
// hosted web client), which is where Zen exists too. Off, or where it doesn't
// apply, every bar is the earlier one.
//
// The mode: Home is you across your servers (Chats, Projects, Tickets, Mail,
// and Gardens, which enters Zen); Server is one server (Agents, Projects,
// Tickets, Library, Org, Settings). Page ids stay today's (stores/page-view):
// only the bar's lists and names change. Per window, like the page itself.
//
// Memory: Projects and Tickets are in both modes, so a swap keeps them. Any
// other page is remembered for its own mode, and a swap lands on the other
// mode's last page (Agents, then Chats, the first time).

import { create } from 'zustand'
import type { AppPage } from '@/stores/page-view'
import { readLocalFlag, useLocalFlag } from '@/lib/editor/local-flag'
import { zenAvailable } from '@/lib/zen/zen-platform'

export const NAV_HOME_SERVER_KEY = 'k2.nav.homeServer'
/** The bar's default: on (an unset switch is on; '0' turns it off). */
export const NAV_HOME_SERVER_DEFAULT = true

/** Is the Home | Server bar on in this window? Follows the switch live. */
export function useHomeServerNav(): boolean {
  const [on] = useLocalFlag(NAV_HOME_SERVER_KEY, NAV_HOME_SERVER_DEFAULT)
  return on && zenAvailable()
}

/** The switch itself (Settings), whether or not this window can show the bar. */
export function useHomeServerNavSwitch(): [boolean, (on: boolean) => void] {
  return useLocalFlag(NAV_HOME_SERVER_KEY, NAV_HOME_SERVER_DEFAULT)
}

/** Non-reactive read, for key and click handlers. */
export function homeServerNavOn(): boolean {
  return readLocalFlag(NAV_HOME_SERVER_KEY, NAV_HOME_SERVER_DEFAULT) && zenAvailable()
}

export type NavMode = 'home' | 'server'

/** Where the window is: a page, or Settings (open over a page). */
export type NavSpot = AppPage | 'settings'

/** Each mode's pages, in bar order. Gardens is not a page (it enters Zen). */
export const NAV_SPOTS: Readonly<Record<NavMode, readonly NavSpot[]>> = {
  home: ['home', 'projects', 'feedback', 'mail'],
  server: ['agents', 'projects', 'feedback', 'wiki', 'orgChart', 'settings'],
}

/** Each mode's first page: where a swap lands the first time. */
export const NAV_FIRST: Readonly<Record<NavMode, NavSpot>> = { home: 'home', server: 'agents' }

export const otherMode = (m: NavMode): NavMode => (m === 'home' ? 'server' : 'home')

/** The mode a spot belongs to: its own when only one mode has it, else the
 *  mode the window is in (Projects and Tickets are in both). */
export function modeForSpot(spot: NavSpot, current: NavMode): NavMode {
  const home = NAV_SPOTS.home.includes(spot)
  const server = NAV_SPOTS.server.includes(spot)
  if (home && server) return current
  if (home) return 'home'
  if (server) return 'server'
  return current
}

/** The pages that can be shown now (Mail by login, Org by the server's switch). */
export interface NavAvailability {
  mail: boolean
  orgChart: boolean
}

function available(spot: NavSpot, avail: NavAvailability): boolean {
  if (spot === 'mail') return avail.mail
  if (spot === 'orgChart') return avail.orgChart
  return true
}

/** Where a swap to `to` lands: the same page when `to` has it, else `to`'s
 *  last page, else its first. */
export function swapTarget(
  spot: NavSpot,
  to: NavMode,
  last: Readonly<Record<NavMode, NavSpot | null>>,
  avail: NavAvailability,
): NavSpot {
  if (NAV_SPOTS[to].includes(spot) && available(spot, avail)) return spot
  const remembered = last[to]
  if (remembered && NAV_SPOTS[to].includes(remembered) && available(remembered, avail)) return remembered
  return NAV_FIRST[to]
}

interface NavModeState {
  mode: NavMode
  /** Each mode's last page in this window. */
  last: Record<NavMode, NavSpot | null>
  /** A swap's page while the bar already shows it: the page itself opens
   *  a moment later, once the bar's motion is under way (nav-swap.ts). */
  pending: NavSpot | null
  /** The window is on `spot`: keep the mode in step and remember it. */
  note: (spot: NavSpot) => void
  setMode: (mode: NavMode) => void
}

export const useNavModeStore = create<NavModeState>((set, get) => ({
  mode: 'server',
  last: { home: null, server: null },
  pending: null,
  note: (spot) => {
    const { mode, last } = get()
    const next = modeForSpot(spot, mode)
    if (next === mode && last[next] === spot) return
    set({ mode: next, last: NAV_SPOTS[next].includes(spot) ? { ...last, [next]: spot } : last })
  },
  setMode: (mode) => {
    if (get().mode !== mode) set({ mode })
  },
}))
