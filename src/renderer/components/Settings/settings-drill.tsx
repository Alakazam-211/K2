// Settings in a narrow window (the Settings split, behind
// `k2.settings.profilePanel`): below about 720 px, the profile panel and
// the cog each become two steps, like the phone.
//
// - The list: the nav fills the panel, with larger rows, chevrons and
//   badges.
// - A page: picking a row drills in. A back bar ("‹ Your settings" or
//   "‹ Settings") and the page's title sit on top.
// - Esc goes back to the list first, then closes. Focus moves to the back
//   button on the way in, and to the page's row on the way out.
// - The step that comes in slides a little and fades (transform and
//   opacity only), and not at all with reduced motion.
//
// Wide windows keep the nav and the page side by side, as before.

import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import { ChevronLeftIcon, ChevronRightIcon } from '@/components/icons/K2Icons'
import { cssViewport } from '@/lib/app-zoom'
import { mediumMotionTiming } from '@/lib/motion-timing'
import { REDUCED_MOTION_QUERY, zenMediaMatches } from '@/lib/zen/zen-theme'

/** Below this window width (CSS px, at any app zoom) Settings drills in. */
export const NARROW_MAX_PX = 720

export function settingsNarrowNow(): boolean {
  return typeof window !== 'undefined' && cssViewport().width < NARROW_MAX_PX
}

function subscribeResize(cb: () => void): () => void {
  window.addEventListener('resize', cb)
  return () => window.removeEventListener('resize', cb)
}

const never = (): (() => void) => () => undefined
const off = (): boolean => false

/** Whether the window is narrow now; follows resizes. `on` false: never
 *  narrow, and nothing is listened to. */
export function useSettingsNarrow(on: boolean): boolean {
  return useSyncExternalStore(on ? subscribeResize : never, on ? settingsNarrowNow : off, off)
}

/** Marks the two steps, so the drill can move focus and animate them. */
export const DRILL_PANE_ATTR = 'data-drill-pane'

export interface Drill {
  narrow: boolean
  /** Narrow and showing a page (not the list). */
  drilled: boolean
  /** Show the page (a row was picked). Wide: nothing to do. */
  open(): void
  /** Back to the list. */
  back(): void
  /** Esc's first step: back to the list when on a page. True: it went back. */
  escape(): boolean
}

/**
 * The drill for one Settings shell (`rootRef`). `startDrilled`: open on a
 * page rather than the list (a deep link). `navRow`: the selector of the
 * open page's nav row, for focus on the way back.
 */
export function useSettingsDrill(
  on: boolean,
  rootRef: React.RefObject<HTMLElement | null>,
  navRow: () => string,
  startDrilled = false,
): Drill {
  const narrow = useSettingsNarrow(on)
  const [drilled, setDrilled] = useState(startDrilled)
  // A window that turns narrow (or wide) starts again from the list.
  const lastNarrow = useRef(narrow)
  if (lastNarrow.current !== narrow) {
    lastNarrow.current = narrow
    if (drilled) setDrilled(false)
  }
  const moved = useRef(false)
  const navRowRef = useRef(navRow)
  navRowRef.current = navRow

  const open = useCallback(() => {
    moved.current = true
    setDrilled(true)
  }, [])
  const back = useCallback(() => {
    moved.current = true
    setDrilled(false)
  }, [])

  // After a step: focus, then the step coming in slides and fades.
  useLayoutEffect(() => {
    if (!moved.current) return
    moved.current = false
    const root = rootRef.current
    if (!root || !narrow) return
    const pane = root.querySelector<HTMLElement>(`[${DRILL_PANE_ATTR}="${drilled ? 'page' : 'list'}"]`)
    const focus = drilled
      ? root.querySelector<HTMLElement>('[data-drill-back]')
      : root.querySelector<HTMLElement>(navRowRef.current())
    focus?.focus()
    if (!pane || zenMediaMatches(REDUCED_MOTION_QUERY) || typeof pane.animate !== 'function') return
    const from = drilled ? 'translateX(12px)' : 'translateX(-12px)'
    const anim = pane.animate([{ opacity: 0, transform: from }, { opacity: 1, transform: 'none' }], mediumMotionTiming())
    return () => anim.cancel()
  }, [drilled, narrow, rootRef])

  const shown = narrow && drilled
  const escape = useCallback(() => {
    if (!shown) return false
    back()
    return true
  }, [shown, back])

  return { narrow, drilled: shown, open, back, escape }
}

/** The bar over a drilled-in page: "‹ <list>" and the page's title.
 *  `closeRoom`: leave room on the right for the panel's ×. */
export function DrillBackBar({
  backLabel,
  title,
  onBack,
  closeRoom = false,
}: {
  backLabel: string
  title: string
  onBack: () => void
  closeRoom?: boolean
}): React.JSX.Element {
  return (
    <div
      data-drill-bar=""
      className={`flex-shrink-0 flex items-center gap-2 min-h-[52px] py-2 pl-2 ${closeRoom ? 'pr-[52px]' : 'pr-2'} border-b border-[var(--color-border)]`}
    >
      <button
        type="button"
        data-drill-back=""
        data-k2-chamfer="control"
        onClick={onBack}
        className="flex-shrink-0 inline-flex items-center gap-1 h-7 pl-1 pr-2 type-control text-[var(--color-accent-text)] rounded-[var(--radius-selector)] hover:bg-[var(--color-row-hover)] no-drag cursor-pointer"
      >
        <ChevronLeftIcon size={14} />
        {backLabel}
      </button>
      <h2 data-drill-title="" className="flex-1 min-w-0 truncate text-center type-heading text-[var(--color-text-primary)]">
        {title}
      </h2>
      {/* Balances the back button, so the title sits in the middle. */}
      <span aria-hidden="true" className="flex-shrink-0 w-12" />
    </div>
  )
}

/** A narrow list row's chevron. */
export function DrillChevron(): React.JSX.Element {
  return (
    <span aria-hidden="true" data-drill-chevron="" className="flex-shrink-0 ml-1 text-[var(--color-text-muted)]">
      <ChevronRightIcon size={14} />
    </span>
  )
}

/** A nav row's size: larger in the narrow list. */
export function drillRowClass(narrow: boolean): string {
  return narrow ? 'py-2.5 type-heading font-normal' : 'py-1.5 type-control'
}
