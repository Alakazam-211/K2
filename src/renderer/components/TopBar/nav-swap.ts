// The Home | Server swap (stores/nav-mode.ts): what it opens, how it moves,
// and its keys.
//
// Motion (K2 Design's variant F): the two cards trade places (the back one
// swings out and forward) while the old page group (and the picker, leaving
// Server) fades out in place and the new group fades in; the page opens once that
// motion is running (nav-swap-motion.ts). The theme's own motion tokens time
// it (`--motion-duration-slow`, `--motion-ease-standard`: Glass 320 ms eased,
// Terminal 300 ms linear). Reduced motion swaps at once.
//
// Keys: Switch Home / Server (⌃⌘0, Ctrl+Alt+0 off macOS; rebindable) swaps
// while a live toggle shows (useWorkspaceIndexShortcuts). ⌘L in Home swaps
// to Server first, then the picker opens (NavLeft).

import { startTransition } from 'react'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { cssTimeMs } from '@/lib/motion-timing'
import { openWikiTab } from '@/lib/wiki-open'
import { exitZen, zenOnNow, zenShownNow } from '@/lib/zen/zen-view'
import {
  homeServerNavOn,
  otherMode,
  swapTarget,
  useNavModeStore,
  type NavAvailability,
  type NavMode,
  type NavSpot,
} from '@/stores/nav-mode'
import {
  CARD_POS,
  afterPaint,
  allToggles,
  endFlight,
  flipFront,
  leaveGhosts,
  nextFrame,
  playBar,
  swingCrossing,
  type NavFlight,
} from './nav-swap-motion'

export { CARD_POS } from './nav-swap-motion'

/** The page (or Settings) on screen in this window. */
function pageSpot(): NavSpot {
  return useSettingsStore.getState().settingsOpen ? 'settings' : usePageViewStore.getState().page
}

/** Where this window is now: mid-swap, where the swap goes (the bar
 *  already shows it). */
export function currentSpot(): NavSpot {
  return useNavModeStore.getState().pending ?? pageSpot()
}

/** Open a spot as its tab does: Settings opens over the page; the Library is
 *  the Wiki tab's click; any other page closes Settings first. */
export function goToSpot(spot: NavSpot): void {
  // A page opened mid-swap wins over the swap's.
  if (useNavModeStore.getState().pending !== null) useNavModeStore.setState({ pending: null })
  const settings = useSettingsStore.getState()
  if (spot === 'settings') {
    if (!settings.settingsOpen) settings.openSettings()
    return
  }
  if (spot === 'wiki') {
    openWikiTab()
    return
  }
  if (settings.settingsOpen) settings.closeSettings()
  usePageViewStore.getState().setPage(spot)
}

// The pages the bar can show right now (Mail, Org). Kept by NavLeft as it
// draws, so a key handler can read it.
let availability: NavAvailability = { mail: false, orgChart: false }
export function setNavAvailability(a: NavAvailability): void {
  availability = a
}

/** A swap whose motion is playing (NavLeft plays it in each bar). */
let flight: NavFlight | null = null
let busy = false
/** Each swap's number: a page change from an older swap never lands. */
let seq = 0

/** NavLeft, after its mode changed (`joining`: it appeared mid-swap): play
 *  the swap in this bar. Without a swap, only stop an old one. */
export function playNavArrival(group: Element | null, { joining = false }: { joining?: boolean } = {}): void {
  playBar(group, flight, joining)
}

function visibleToggle(): HTMLElement | null {
  for (const el of allToggles()) {
    if (el.getClientRects().length > 0) return el
  }
  return null
}

function reducedMotion(): boolean {
  try {
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches
  } catch {
    return false
  }
}

function motion(): { ms: number; easing: string; linear: boolean } {
  const s = getComputedStyle(document.documentElement)
  const ms = cssTimeMs(s.getPropertyValue('--motion-duration-slow')) || 320
  const easing = s.getPropertyValue('--motion-ease-standard').trim() || 'ease'
  return { ms, easing, linear: easing === 'linear' }
}

/** Swap Home and Server. `animate: false` swaps at once (⌘L from Home).
 *
 *  Animated, in this order: the bar changes mode at once and its motion
 *  starts (nav-swap-motion.ts, compositor only); once that motion is
 *  running, the cards have crossed and that frame is on screen, the page
 *  opens, as a transition, so its render can't hold up the bar. */
export function swapNavMode({ animate = true }: { animate?: boolean } = {}): void {
  if (busy || zenShownNow()) return
  const spot = currentSpot()
  const store = useNavModeStore.getState()
  store.note(spot)
  const { mode, last } = useNavModeStore.getState()
  const to: NavMode = otherMode(mode)
  const target = swapTarget(spot, to, last, availability)
  const from = pageSpot()
  const mine = ++seq
  const pending = target !== from ? target : null

  const toggle = animate && !reducedMotion() ? visibleToggle() : null
  if (!toggle || typeof toggle.animate !== 'function') {
    useNavModeStore.setState({ mode: to, pending: null })
    if (pending) goToSpot(pending)
    return
  }
  busy = true
  const { ms, easing, linear } = motion()
  const f: NavFlight = {
    to,
    front: mode,
    dx: to === 'server' ? 1 : -1,
    ms,
    easing: linear ? 'linear' : easing,
    linear,
    pos: CARD_POS[document.documentElement.dataset.style === 'glass' ? 'glass' : 'terminal'],
    t0: performance.now(),
    anims: [],
    ghosts: [],
  }
  // 1. Copies of what leaves, measured before the bars redraw; the old card
  //    stays on top until the cards cross.
  f.ghosts = leaveGhosts(f)
  for (const t of allToggles()) t.setAttribute('data-nav-swap-front', mode)
  flight = f
  // 2. The bar is the new mode's now (each NavLeft plays its motion as it
  //    draws); the page only later.
  useNavModeStore.setState({ mode: to, pending })

  // 3. The page, once and only for the latest swap; never over a page
  //    someone opened meanwhile (goToSpot drops `pending`). A store change
  //    inside startTransition still renders at once (React's rule for
  //    external stores); what keeps the bar smooth is that its motion is on
  //    the compositor by now, and the transition covers React state.
  let paged = false
  const openPage = (): void => {
    if (paged) return
    paged = true
    flipFront(f)
    const go = useNavModeStore.getState().pending
    if (mine !== seq || go === null) return
    startTransition(() => {
      if (pageSpot() === from) goToSpot(go)
      else useNavModeStore.setState({ pending: null })
    })
  }
  let ended = false
  const end = (): void => {
    if (ended) return
    ended = true
    endFlight(f)
    if (flight === f) {
      flight = null
      busy = false
    }
  }
  nextFrame(() => {
    // Every bar has drawn and started; wait until WebKit has them running.
    void Promise.all(f.anims.map((a) => a.ready.catch(() => undefined))).then(() => {
      f.t0 = performance.now()
      setTimeout(end, ms)
      nextFrame(() => {
        setTimeout(() => {
          flipFront(f)
          afterPaint(openPage)
        }, Math.max(0, ms * swingCrossing(linear) - (performance.now() - f.t0)))
      })
    })
  })
  // Never stuck: a window that draws no frames still lands.
  setTimeout(openPage, ms + 120)
  setTimeout(end, ms * 2 + 200)
}

/** The rebindable swap chord (HOTKEYS `toggleNavMode`, ⌃⌘0): a click on
 *  the mode toggle, after leaving Zen (as ⌃⌘5 does) and closing Settings
 *  (as the page chords do). Nothing while the Home | Server bar is off or no
 *  live toggle shows (one server saved, or the pending bar); true when it
 *  acted. */
export function runNavModeShortcut(): boolean {
  if (!navModeShortcutLive()) return false
  if (zenOnNow()) exitZen()
  if (useSettingsStore.getState().settingsOpen) useSettingsStore.getState().closeSettings()
  swapNavMode()
  return true
}

// Live toggles on screen (NavModeToggle, not the pending bar's).
let liveToggles = 0

/** NavModeToggle's mount (not pending): the swap chord works while any live
 *  toggle is on screen. */
export function retainNavToggle(): () => void {
  liveToggles += 1
  let held = true
  return () => {
    if (!held) return
    held = false
    liveToggles -= 1
  }
}

/** May the swap chord act now: the bar on, and a live toggle showing. */
export function navModeShortcutLive(): boolean {
  return homeServerNavOn() && liveToggles > 0
}

/** Tests only. */
export function __resetNavSwapForTests(): void {
  busy = false
  flight = null
  seq += 1
  useNavModeStore.setState({ pending: null })
}
