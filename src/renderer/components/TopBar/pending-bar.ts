// What the pending Home | Server bar (PendingNavBar) needs from the bar that
// was on screen before a server swap, and what it hands to the bar after.
//
// Before: the room the right cluster gave the new server's own tools (voice,
// usage, timer, Keep awake: everything left of Help). It is measured the
// moment the window's server changes, while the old bar is still drawn, so
// the pending bar holds the same room and Help, Feedback and the profile
// stay where they were.
//
// After: when the real bar arrives, its tabs come up from the pending bar's
// dimmed look with a short fade (opacity only; none with reduced motion).

import { cssTimeMs } from '@/lib/motion-timing'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

/** Marks the pending bar's tools; its Help lets a swap started from it measure too. */
export const PENDING_TOOL_ATTR = 'data-pending-tool'

/** The pending tabs' look: PageTab's disabled opacity. */
const PENDING_TAB_OPACITY = 0.5
/** A bar that arrives this long after the pending bar went still fades in. */
const HANDOFF_MS = 1500

let room: number | null = null
let pendingGoneAt = Number.NEGATIVE_INFINITY

/** The room (CSS px) from the right cluster's left edge to Help's, as last
 *  measured; null before any bar was measured. */
export function lastBarToolsRoom(): number | null {
  return room
}

/** Measure the right cluster on screen now. Keeps the old value when no
 *  visible cluster has Help (jsdom, Zen, a window with no bar). */
export function measureBarToolsRoom(): void {
  if (typeof document === 'undefined') return
  const clusters = document.querySelectorAll<HTMLElement>('[data-chrome="bar"] [data-top-bar-cluster]')
  for (const cluster of Array.from(clusters)) {
    if (cluster.getClientRects().length === 0) continue
    const help = cluster.querySelector(`[data-testid="help-button"], [${PENDING_TOOL_ATTR}="help"]`)
    if (!help) continue
    const lead = help.getBoundingClientRect().left - cluster.getBoundingClientRect().left
    if (lead > 0) {
      room = lead
      return
    }
  }
}

let watching = false
/** Measure whenever the window's server changes or a sign-in page opens
 *  (it draws the pending bar too). The store calls this before React draws
 *  the gate or the sign-in page, so the old bar is still there. */
export function watchServerSwaps(): void {
  if (watching) return
  watching = true
  const start = useConnectHostStore.getState()
  let prev = activeHostKey(start.activeHost)
  let signIn = start.pendingSignIn !== null
  useConnectHostStore.subscribe((s) => {
    const key = activeHostKey(s.activeHost)
    const opened = s.pendingSignIn !== null && !signIn
    signIn = s.pendingSignIn !== null
    if (key === prev && !opened) return
    prev = key
    measureBarToolsRoom()
  })
}

/** The pending bar went (the real bar is replacing it). */
export function notePendingBarGone(): void {
  pendingGoneAt = performance.now()
}

/** The real bar's tabs, just mounted: fade them up from the pending look
 *  when they replace a pending bar. */
export function fadeInAfterPending(group: Element | null): void {
  if (!group || performance.now() - pendingGoneAt > HANDOFF_MS) return
  try {
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return
  } catch {
    /* no matchMedia: animate */
  }
  const css = getComputedStyle(document.documentElement)
  const ms = cssTimeMs(css.getPropertyValue('--motion-duration-fast')) || 150
  const easing = css.getPropertyValue('--motion-ease-standard').trim() || 'ease'
  for (const tab of Array.from(group.querySelectorAll<HTMLElement>('[data-page-tab]'))) {
    if (typeof tab.animate !== 'function') return
    tab.animate([{ opacity: PENDING_TAB_OPACITY }, { opacity: 1 }], { duration: ms, easing })
  }
}

export function __resetPendingBarForTests(): void {
  room = null
  pendingGoneAt = Number.NEGATIVE_INFINITY
}
