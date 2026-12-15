// Where the Thread's Jump to bottom pill floats (as on
// mobile: just above the activity bar, and when the
// activity bar is collapsed, just above the message
// box). The column measures its message bar and hands the
// pill two numbers, written on the pill's own element as its `bottom` and
// `translate` (ThreadJumpPill), so nothing else restyles:
//   - box: the list's foot to the message box's top. A growing draft grows
//     the box, and the pill rises with it at once;
//   - above: the box's top to the top of what stands on it (the activity
//     bar, the stash, chips). The pill moves this part with the bar's own
//     slide, so the two travel as one.
// A bar sliding out (its `data-phase="out"`) no longer counts, though it
// keeps its room until the slide ends: the pill starts down with it.

import { THREAD_DOCK_EASE_VAR, THREAD_JUMP_PILL_GAP, type ThreadDockRider } from '@/components/Thread/ThreadJumpPill'
import { FOOTER_FADE_TARGETS } from '@/components/Thread/ThreadZenKit'
import { ZEN_DRAWER_EASE_IN, ZEN_DRAWER_EASE_OUT } from '@/components/Zen/widgets/ZenActivityDrawer'
import { measuredScale } from '@/lib/app-zoom'

export interface ThreadDock {
  /** px from the slot's foot to the message box's top (the slot's height
   *  when it has no box). */
  box: number
  /** px from the box's top to the top of what stands on it (0: nothing). */
  above: number
}

const BOX = '[data-zen-compose-box]'
const CLIP = '[data-zen-drawer-clip]'
/** The activity bar sliding out. */
const LEAVING = '[data-zen-drawer][data-phase="out"]'

/** What stands on the box: the footer fade's targets but the box, and the
 *  bar's own rows (a "waiting" or stash note over the box, the reply chip). */
const STANDING = [...FOOTER_FADE_TARGETS.filter((sel) => sel !== BOX), '[data-compose-bar] > *'].join(', ')

/** The dock of the message bar in `slot` (the column's compose slot), in
 *  CSS px: the rects are window px, which differ under the app zoom. */
export function measureThreadDock(slot: HTMLElement): ThreadDock {
  const scale = measuredScale()
  const css = (windowPx: number): number => Math.max(0, Math.round(windowPx / scale))
  const s = slot.getBoundingClientRect()
  const boxEl = slot.querySelector(BOX)
  if (!boxEl) return { box: css(s.height), above: 0 }
  const boxTop = boxEl.getBoundingClientRect().top
  // A leaving bar's room (still laid out until its slide ends) and its top.
  let leaving = 0
  let leavingTop = Infinity
  for (const clip of Array.from(slot.querySelectorAll(CLIP))) {
    if (!clip.querySelector(LEAVING)) continue
    const r = clip.getBoundingClientRect()
    if (r.height <= 0) continue
    leaving = Math.max(leaving, r.height)
    leavingTop = Math.min(leavingTop, r.top)
  }
  let top = boxTop
  for (const node of Array.from(slot.querySelectorAll(STANDING))) {
    // The leaving bar, and a row that holds it (its room goes with it).
    if (node.querySelector(LEAVING) || node.matches(LEAVING)) continue
    if (!(node instanceof HTMLElement) || !inFlow(node)) continue
    const r = node.getBoundingClientRect()
    if (r.height <= 0) continue
    // What sits over a leaving bar comes down by its room when it goes.
    top = Math.min(top, leaving > 0 && r.bottom <= leavingTop + 1 ? r.top + leaving : r.top)
  }
  return { box: css(s.bottom - boxTop), above: css(boxTop - top) }
}

/** Laid out in the bar (a menu floating over it isn't). */
function inFlow(el: HTMLElement): boolean {
  const pos = getComputedStyle(el).position
  return pos !== 'absolute' && pos !== 'fixed'
}

/** A column's dock and the pill that rides it (ThreadDockContext). The pill
 *  gets it as its own `bottom` and `translate`. */
export interface ThreadDockLine extends ThreadDockRider {
  /** Puts `dock` on the pill. The move's curve is the bar's: its slide in
   *  when what stands on the box grows, its slide out when it shrinks (set
   *  with the new value, so this move takes it). Null clears. A pill that
   *  mounts later gets the latest as it attaches. */
  write: (dock: ThreadDock | null) => void
}

export function createThreadDockLine(): ThreadDockLine {
  const pills = new Set<HTMLElement>()
  let now: ThreadDock | null = null
  let ease: string | null = null
  // Only what changed, so a measure that finds the same dock writes nothing.
  const put = (pill: HTMLElement): void => {
    const set = (name: string, value: string | null): void => {
      if (value === null) pill.style.removeProperty(name)
      else if (pill.style.getPropertyValue(name) !== value) pill.style.setProperty(name, value)
    }
    // The curve first: the move the new place starts takes it.
    set(THREAD_DOCK_EASE_VAR, ease)
    set('bottom', now && `${now.box + THREAD_JUMP_PILL_GAP}px`)
    set('translate', now && now.above !== 0 ? `0px ${-now.above}px` : null)
  }
  return {
    attach: (pill) => {
      pills.add(pill)
      put(pill)
      return () => void pills.delete(pill)
    },
    write: (dock) => {
      if (!dock) ease = null
      else if (now && now.above !== dock.above) ease = dock.above > now.above ? ZEN_DRAWER_EASE_IN : ZEN_DRAWER_EASE_OUT
      now = dock
      pills.forEach(put)
    },
  }
}
