// The Home | Server swap (stores/nav-mode.ts): what it opens, how it moves,
// and its keys.
//
// Motion (K2 Design's variant F): the two cards trade places (the back one
// swings out and forward), the page group (and the picker, in Server) slides
// out, the mode changes, and the new group slides in. The theme's own motion
// tokens time it (`--motion-duration-slow`, `--motion-ease-standard`: Glass
// 320 ms eased, Terminal 300 ms linear). Reduced motion swaps at once.
//
// Keys: ⌃⌘M (Ctrl+Alt+M off macOS) swaps from anywhere while the toggle shows.
// ⌘L in Home swaps to Server first, then the picker opens (NavLeft).

import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { openWikiTab } from '@/lib/wiki-open'
import { zenShownNow } from '@/lib/zen/zen-view'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { keyEventMatchesCombo, type KeyComboEventLike } from '@shared/hotkeys'
import {
  otherMode,
  swapTarget,
  useNavModeStore,
  type NavAvailability,
  type NavMode,
  type NavSpot,
} from '@/stores/nav-mode'

/** The swap's chord, as matched and as painted. */
export const NAV_SWAP_COMBO = { mac: 'Ctrl+Meta+M', other: 'Ctrl+Alt+M' } as const
export const NAV_SWAP_LABEL = { mac: '⌃⌘M', other: 'Ctrl+Alt+M' } as const
export const NAV_SWAP_ARIA = { mac: 'Control+Meta+M', other: 'Control+Alt+M' } as const

/** Where this window is now. */
export function currentSpot(): NavSpot {
  return useSettingsStore.getState().settingsOpen ? 'settings' : usePageViewStore.getState().page
}

/** Open a spot as its tab does: Settings opens over the page; the Library is
 *  the Wiki tab's click; any other page closes Settings first. */
export function goToSpot(spot: NavSpot): void {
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

/** Where the two cards rest, per theme (top-left origin, inside the button).
 *  The front card sits level with the page group; the back one is smaller,
 *  fainter, and peeks up and to the right. nav-home-server.css draws the same
 *  places; these are for the swing. */
export const CARD_POS = {
  glass: { front: { x: 2, y: 4, s: 1, o: 1 }, back: { x: 16, y: 0, s: 0.8, o: 0.72 } },
  terminal: { front: { x: 2, y: 5, s: 1, o: 1 }, back: { x: 13, y: 0, s: 0.8, o: 0.62 } },
} as const
type Pos = { x: number; y: number; s: number; o: number }
const tf = (p: Pos): string => `translate(${p.x}px, ${p.y}px) scale(${p.s})`

/** A swap waiting for the new group to arrive (NavLeft plays it). */
let arriving: { dx: number; ms: number; easing: string } | null = null
let busy = false

/** NavLeft, after the mode changed: stop what the leaving group was doing in
 *  every bar, and slide the new group in where it shows. */
export function playNavArrival(els: (Element | null)[]): void {
  for (const el of els) for (const a of el?.getAnimations?.() ?? []) a.cancel()
  const a = arriving
  if (!a) return
  for (const el of els) {
    if (!el || el.getClientRects().length === 0 || typeof el.animate !== 'function') continue
    el.animate(
      [
        { transform: `translateX(${18 * a.dx}px)`, opacity: 0 },
        { transform: 'none', opacity: 1 },
      ],
      { duration: a.ms, easing: a.easing },
    )
  }
}

function visibleToggle(): HTMLElement | null {
  for (const el of Array.from(document.querySelectorAll<HTMLElement>('[data-nav-toggle]'))) {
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
  const ms = parseFloat(s.getPropertyValue('--motion-duration-slow')) || 320
  const easing = s.getPropertyValue('--motion-ease-standard').trim() || 'ease'
  return { ms, easing, linear: easing === 'linear' }
}

/** Swap Home and Server. `animate: false` swaps at once (⌘L from Home). */
export function swapNavMode({ animate = true }: { animate?: boolean } = {}): void {
  if (busy || zenShownNow()) return
  const spot = currentSpot()
  const store = useNavModeStore.getState()
  store.note(spot)
  const { mode, last } = useNavModeStore.getState()
  const to: NavMode = otherMode(mode)
  const target = swapTarget(spot, to, last, availability)
  const commit = (): void => {
    useNavModeStore.getState().setMode(to)
    if (target !== spot) goToSpot(target)
  }

  const toggle = animate && !reducedMotion() ? visibleToggle() : null
  if (!toggle || typeof toggle.animate !== 'function') {
    commit()
    return
  }
  busy = true
  const { ms, easing, linear } = motion()
  const pos = CARD_POS[document.documentElement.dataset.style === 'glass' ? 'glass' : 'terminal']

  // 1. The cards trade places over the whole swap.
  for (const card of Array.from(toggle.querySelectorAll<HTMLElement>('[data-nav-card]'))) {
    const rising = card.dataset.navCard === to
    const a = rising ? pos.back : pos.front
    const b = rising ? pos.front : pos.back
    const mid = rising
      ? { x: (a.x + b.x) / 2 + 4, y: (a.y + b.y) / 2 + 5, s: 0.92, o: 1 }
      : { x: (a.x + b.x) / 2 - 5, y: (a.y + b.y) / 2 - 2, s: 0.88, o: 0.8 }
    const swing = card.animate(
      [
        { transform: tf(a), opacity: a.o, zIndex: rising ? 1 : 2 },
        { transform: tf(mid), opacity: mid.o, zIndex: rising ? 2 : 1, offset: 0.5 },
        { transform: tf(b), opacity: b.o, zIndex: rising ? 2 : 1 },
      ],
      { duration: ms, easing: linear ? 'linear' : 'cubic-bezier(.3,.7,.2,1)', fill: 'forwards' },
    )
    // By the end the cards' own styles say the same (the mode changed).
    void swing.finished.then(() => swing.cancel(), () => {})
  }

  // 2. The group (and the picker) leave. They stay hidden (fill) until the
  //    new mode's group arrives; NavLeft cancels this in the same frame.
  const dx = to === 'server' ? 1 : -1
  const cluster = toggle.parentElement
  const leaving = [cluster?.querySelector(':scope > [data-nav-group]'), cluster?.querySelector(':scope > [data-server-switcher]')]
    .filter((el): el is Element => !!el && el.getClientRects().length > 0)
    .map((el) =>
      el.animate(
        [
          { transform: 'none', opacity: 1 },
          { transform: `translateX(${-14 * dx}px)`, opacity: 0 },
        ],
        { duration: ms * 0.45, easing: linear ? 'linear' : 'ease-in', fill: 'forwards' },
      ),
    )

  // 3. Then the mode changes and the new group arrives.
  const done = (): void => {
    arriving = { dx, ms: ms * 0.6, easing: linear ? 'linear' : easing }
    commit()
    // Every bar has drawn its new group by the next task.
    setTimeout(() => {
      arriving = null
      for (const a of leaving) a.cancel()
    }, 0)
    setTimeout(() => {
      busy = false
    }, ms * 0.6)
  }
  if (leaving.length === 0) done()
  else void Promise.all(leaving.map((a) => a.finished)).then(done, done)
}

/** Does this keydown swap the modes? */
export function isNavSwapKey(e: KeyComboEventLike, isMac: boolean): boolean {
  // AltGr types characters; Windows reports it as Ctrl+Alt.
  if (!isMac && typeof e.getModifierState === 'function' && e.getModifierState('AltGraph')) return false
  return keyEventMatchesCombo(e, isMac ? NAV_SWAP_COMBO.mac : NAV_SWAP_COMBO.other)
}

// One window listener for every bar that shows the toggle.
let keyUsers = 0
function onKeyDown(e: KeyboardEvent): void {
  if (!isNavSwapKey(e, isMacPlatform())) return
  e.preventDefault()
  e.stopPropagation()
  swapNavMode()
}

/** NavModeToggle's mount: ⌃⌘M works while any toggle is on screen. */
export function retainNavSwapKey(): () => void {
  if (keyUsers === 0) window.addEventListener('keydown', onKeyDown, true)
  keyUsers += 1
  return () => {
    keyUsers -= 1
    if (keyUsers === 0) window.removeEventListener('keydown', onKeyDown, true)
  }
}

/** Tests only. */
export function __resetNavSwapForTests(): void {
  busy = false
  arriving = null
}
