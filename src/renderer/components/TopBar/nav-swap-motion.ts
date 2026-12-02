// The Home | Server swap's motion (nav-swap.ts runs the swap, NavLeft plays
// this in every bar). The desktop app draws with WebKit, which runs an
// animation on the compositor only when every property in it can go there,
// so every keyframe here is transform and opacity and nothing else. The bar
// then keeps moving while the new page renders on the main thread.
//
// - The cards trade places. Which one is on top is an attribute on the
//   toggle (`data-nav-swap-front`, nav-home-server.css), flipped once by a
//   timer, never a keyframe.
// - The old group (and the picker, going to Home) is a copy laid over where
//   it stood; it slides out and is removed. The real group is already the
//   new mode's and slides in at the same time.
// - Nothing fills forwards: each animation ends on its element's own resting
//   style, so a missed cleanup can never leave the bar hidden.

import type { NavMode } from '@/stores/nav-mode'

/** Every swap animation carries this id, so a swap only cancels its own. */
export const SWAP_ANIMATION_ID = 'k2-nav-swap'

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

/** The swing's own curve when the theme's motion is eased. */
const SWING_EASE = 'cubic-bezier(.3,.7,.2,1)'

/** When the cards cross, as a share of the swing's time: where the swing has
 *  gone a quarter of its way (a quarter of the time when linear; a tenth on
 *  SWING_EASE, which starts fast). The top card changes there. */
export function swingCrossing(linear: boolean): number {
  return linear ? 0.25 : 0.1
}

/** One swap in flight. */
export interface NavFlight {
  to: NavMode
  /** The card on top now: the old mode's until the cards cross. */
  front: NavMode
  /** +1 toward Server (things move right), -1 toward Home. */
  dx: number
  ms: number
  easing: string
  linear: boolean
  pos: { front: Pos; back: Pos }
  /** When the motion began (performance.now), for a bar that joins late. */
  t0: number
  anims: Animation[]
  ghosts: HTMLElement[]
}

function cancelOurs(el: Element): void {
  for (const a of el.getAnimations?.() ?? []) if (a.id === SWAP_ANIMATION_ID) a.cancel()
}

/** The toggles on screen or under a page (a page's bar covers the room's). */
export function allToggles(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-nav-toggle]'))
}

/** Before the bars redraw: a copy of each bar's group (and of the picker,
 *  when it goes), over where it stands, sliding out. */
export function leaveGhosts(f: NavFlight): HTMLElement[] {
  const ghosts: HTMLElement[] = []
  for (const toggle of allToggles()) {
    const cluster = toggle.parentElement
    if (!cluster) continue
    const leaving = [cluster.querySelector<HTMLElement>(':scope > [data-nav-group]')]
    if (f.to === 'home') leaving.push(cluster.querySelector<HTMLElement>(':scope > [data-server-switcher]'))
    for (const el of leaving) {
      if (!el || el.getClientRects().length === 0 || typeof el.animate !== 'function') continue
      const ghost = copyOf(el)
      cluster.insertBefore(ghost, el)
      // Where the copy lands at 0,0, then moved onto the original.
      const at = ghost.getBoundingClientRect()
      const r = el.getBoundingClientRect()
      ghost.style.left = `${r.left - at.left}px`
      ghost.style.top = `${r.top - at.top}px`
      ghost.style.width = `${r.width}px`
      ghost.style.height = `${r.height}px`
      f.anims.push(
        ghost.animate(
          [
            { transform: 'none', opacity: 1 },
            { transform: `translateX(${-14 * f.dx}px)`, opacity: 0 },
          ],
          { id: SWAP_ANIMATION_ID, duration: f.ms * 0.45, easing: f.linear ? 'linear' : 'ease-in' },
        ),
      )
      ghosts.push(ghost)
    }
  }
  return ghosts
}

/** A look-alike that nothing can find, reach or click; at rest it is
 *  invisible, so it only shows while it animates. */
function copyOf(el: HTMLElement): HTMLElement {
  const ghost = el.cloneNode(true) as HTMLElement
  for (const n of [ghost, ...Array.from(ghost.querySelectorAll('*'))]) {
    for (const attr of ['id', 'data-nav-group', 'data-nav-tab', 'data-server-switcher', 'data-testid']) n.removeAttribute(attr)
  }
  ghost.setAttribute('data-nav-ghost', '')
  ghost.setAttribute('aria-hidden', 'true')
  ghost.setAttribute('inert', '')
  Object.assign(ghost.style, { position: 'absolute', left: '0px', top: '0px', margin: '0px', pointerEvents: 'none', opacity: '0' })
  return ghost
}

/** One bar after its mode changed (or a bar that appeared mid-swap): stop
 *  this bar's earlier swap, then swing its cards and slide its new group
 *  (and picker) in. Plays in hidden bars too, so a bar uncovered mid-swap
 *  is already in step. */
export function playBar(group: Element | null, f: NavFlight | null, joining: boolean): void {
  const cluster = group?.parentElement
  if (!group || !cluster) return
  const toggle = cluster.querySelector<HTMLElement>(':scope > [data-nav-toggle]')
  const picker = cluster.querySelector(':scope > [data-server-switcher]')
  const cards = toggle ? Array.from(toggle.querySelectorAll<HTMLElement>('[data-nav-card]')) : []
  for (const el of [group, picker, ...cards]) if (el) cancelOurs(el)
  if (!f) return
  if (toggle) toggle.setAttribute('data-nav-swap-front', f.front)
  const anims: Animation[] = []
  for (const card of cards) {
    if (typeof card.animate !== 'function') continue
    const rising = card.dataset.navCard === f.to
    const a = rising ? f.pos.back : f.pos.front
    const b = rising ? f.pos.front : f.pos.back
    const mid = rising
      ? { x: (a.x + b.x) / 2 + 4, y: (a.y + b.y) / 2 + 5, s: 0.92, o: 1 }
      : { x: (a.x + b.x) / 2 - 5, y: (a.y + b.y) / 2 - 2, s: 0.88, o: 0.8 }
    // Ends where the card's own style already rests (the mode changed).
    anims.push(
      card.animate(
        [
          { transform: tf(a), opacity: a.o },
          { transform: tf(mid), opacity: mid.o, offset: 0.5 },
          { transform: tf(b), opacity: b.o },
        ],
        { id: SWAP_ANIMATION_ID, duration: f.ms, easing: f.linear ? 'linear' : SWING_EASE },
      ),
    )
  }
  // The new group comes in as the copy of the old one goes; both are done
  // when the cards are.
  for (const el of [group, picker]) {
    if (!el || typeof el.animate !== 'function') continue
    anims.push(
      el.animate(
        [
          { transform: `translateX(${18 * f.dx}px)`, opacity: 0 },
          { transform: 'none', opacity: 1 },
        ],
        { id: SWAP_ANIMATION_ID, duration: f.ms * 0.7, delay: f.ms * 0.3, easing: f.linear ? 'linear' : f.easing, fill: 'backwards' },
      ),
    )
  }
  if (joining) {
    const at = Math.max(0, performance.now() - f.t0)
    for (const a of anims) a.currentTime = at
  }
  f.anims.push(...anims)
}

/** The cards have crossed: the rising one goes on top. */
export function flipFront(f: NavFlight): void {
  if (f.front === f.to) return
  f.front = f.to
  for (const t of allToggles()) if (t.hasAttribute('data-nav-swap-front')) t.setAttribute('data-nav-swap-front', f.to)
}

/** The motion is over: the copies go, the stacking is the mode's again. */
export function endFlight(f: NavFlight): void {
  for (const g of f.ghosts) g.remove()
  f.ghosts = []
  for (const t of allToggles()) t.removeAttribute('data-nav-swap-front')
}

/** The next frame (a timer where there are no frames). */
export function nextFrame(fn: () => void): void {
  if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => fn())
  else setTimeout(fn, 16)
}

/** After the next frame is on screen, when the main thread is free (or
 *  soon: WebKit may have no idle callback). */
export function afterPaint(fn: () => void): void {
  nextFrame(() => {
    const w = window as Window & { requestIdleCallback?: (cb: () => void, o?: { timeout: number }) => number }
    if (typeof w.requestIdleCallback === 'function') w.requestIdleCallback(() => fn(), { timeout: 50 })
    else setTimeout(fn, 0)
  })
}
