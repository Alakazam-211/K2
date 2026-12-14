// A tour step's callout: one or two sentences on what the circled part is
// for, `2 of 8`, and Stop tour · Back · Next (or Done).
//
// - Non-modal `role="dialog"` (no aria-modal: the profile panel would stand
//   back for a modal one), labelled by its first sentence. The circled
//   control is described by it while the step is open.
// - Focus moves to it on each step. Tab goes to the circled control (or,
//   when a whole panel is circled, through the panel's controls in order),
//   then the buttons, and round again; Shift+Tab goes back the same way.
//   Nothing outside the ring and the callout takes the focus, but a surface
//   the step opened, or a dialog the app puts over the tour, keeps its own
//   Tab.
// - Esc is Stop tour, through the dialog-cancel stack, without the press
//   outside (a press on the circled control is outside the callout and must
//   do the real thing). ← and → are Back and Next.
// - Material: `floatMaterial('popover')` (not 'menu', which would give its
//   children menu-row shapes), at most 320 px wide, 10 px off the ring.
// - It never covers the ring (each piece of it) or the top bar
//   (`placeCallout`): beside a tall panel first, else docked in the free
//   band outside the ring, narrowed to it only when no band holds it whole
//   (its footer then wraps).
// - While the step's own surface is open (a menu, Help, the profile panel)
//   it's one line: `11 of 12`, "Close it to go on.", Stop tour, Back
//   (`placeCompactBar`: below the ring, else beside the surface, else
//   bottom centre over the surface's edge). The switch is heard once,
//   through one polite live region.

import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { floatMaterial } from '@/components/ui/float-material'
import { useDialogCancel } from '@/components/ui/dialog-cancel'
import { Button } from '@/components/ui/Button'
import { cx } from '@/components/ui/cx'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { clientRectToCss, cssViewport } from '@/lib/app-zoom'
import { TOUR_CALLOUT_Z } from '@/lib/overlay-layers'
import {
  CALLOUT_MAX_WIDTH,
  CALLOUT_MARGIN,
  calloutSpotOk,
  placeCallout,
  placeCompactBar,
  type Box,
  type CalloutPlacement,
} from '@/lib/tours/hole'
import { TOUR_LAYER_ATTR, isHiddenElement } from '@/lib/tours/pick-target'
import type { TourStepAction } from '@/lib/tours/types'
import { TOUR_UI_COPY, tourCountText } from '@/lib/tours/copy'
import { calloutArrival } from './tour-motion'

/** The first sentence (the callout's label) and the rest. A dot inside a
 *  word (`name.zone`) doesn't end a sentence. */
export function splitFirstSentence(copy: string): [string, string] {
  const text = copy.trim()
  const m = /^([\s\S]+?[.!?])(?:\s+([\s\S]*))?$/.exec(text)
  return m ? [m[1], m[2] ?? ''] : [text, '']
}

const TABBABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

function isTabbable(el: Element | null): boolean {
  return el instanceof HTMLElement && el.matches(TABBABLE) && el.tabIndex >= 0 && !el.closest('[inert]')
}

/** What Tab goes through inside the ring: the circled control, or every
 *  control of a circled panel that can be used now, in order. A set of
 *  radio buttons is one stop, as in the browser. */
function ringStops(target: HTMLElement): HTMLElement[] {
  if (isTabbable(target)) return [target]
  const groups = new Set<string>()
  return [...target.querySelectorAll<HTMLElement>(TABBABLE)].filter((el) => {
    if (!isTabbable(el) || el.closest('fieldset[disabled]') || isHiddenElement(el)) return false
    if (!(el instanceof HTMLInputElement) || el.type !== 'radio' || !el.name) return true
    const set = [...target.querySelectorAll<HTMLInputElement>('input[type="radio"]')].filter((x) => x.name === el.name)
    const stop = set.find((x) => x.checked) ?? el
    if (stop !== el || groups.has(el.name)) return false
    groups.add(el.name)
    return true
  })
}

/** Somewhere that keeps its own Tab while the tour runs: a dialog or menu
 *  over the app that isn't what the step circles. */
function ownsTab(active: Element | null, target: HTMLElement): boolean {
  const over = active?.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')
  return !!over && !over.contains(target) && !target.contains(over)
}

/** Someone is typing in `box` (the Thread's message field). */
function typingIn(box: HTMLElement): boolean {
  const at = document.activeElement
  if (!(at instanceof HTMLElement) || !box.contains(at)) return false
  return at.isContentEditable || at.matches('textarea, input:not([type="checkbox"]):not([type="radio"]):not([type="button"])')
}

/** The top bar's box: the callout never sits over it (later steps point
 *  at it). Each page draws its own bar (`data-chrome="bar"`; a kept page
 *  that isn't shown has none on screen), so it's the one at the window's
 *  top. None when the window has no bar. */
function topBarBox(): Box[] {
  const out: Box[] = []
  for (const bar of document.querySelectorAll('[data-chrome="bar"]')) {
    const r = clientRectToCss(bar.getBoundingClientRect())
    if (r.width > 0 && r.height > 0 && r.top < TOP_BAR_REACH) out.push({ left: r.left, top: r.top, width: r.width, height: r.height })
  }
  return out
}

const sameBox = (a: Box, b: Box): boolean =>
  Math.abs(a.left - b.left) < 1 && Math.abs(a.top - b.top) < 1 && Math.abs(a.width - b.width) < 1 && Math.abs(a.height - b.height) < 1

/** Narrower than this, the footer is two lines: the count, then the
 *  buttons (K2 Design's look spec). */
export const CALLOUT_FOOTER_SPLIT = 240

/** Whether a callout held to `width` stacks its footer. */
export function calloutFooterStacked(width: number): boolean {
  return width < CALLOUT_FOOTER_SPLIT
}

/** A callout held narrower than this has no room for "Tell us". */
export const TELL_US_MIN_WIDTH = 300

/** A bar starting this near the window's top is the top bar. */
const TOP_BAR_REACH = 24

/** Quiet text buttons, as the setup list's Hide and Skip. */
const QUIET_CLASS =
  'k2-focus relative no-drag flex-shrink-0 whitespace-nowrap px-1.5 py-0.5 type-hint text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer'

export interface TourCalloutProps {
  copy: string
  /** 1-based, among the steps this window shows. */
  n: number
  of: number
  /** Next (Done on the last step) is on the callout. */
  primary: boolean
  /** A button the step offers now ("Sign in"). */
  action?: TourStepAction | null
  /** The step rings what the last one did: someone typing in there keeps
   *  the focus, and hears the new words instead. */
  keepTyping?: boolean
  /** What inside the ring it leaves in view (the newest message, the
   *  message box). */
  keepFree?: Box[]
  /** What else the hole takes in (a selector): its keys are its own. */
  also?: string | null
  /** The ring's outer box, in CSS px. */
  ring: Box
  /** Each piece of the ring (the target's, an opened surface's), when it
   *  has more than one: the callout keeps clear of each. */
  ringPieces?: Box[]
  target: HTMLElement
  stepKey: number
  reduced: boolean
  onNext: () => void
  onBack: () => void
  onStop: () => void
  /** "Tell us", on the tours (not on a row's short guide). */
  onTellUs?: () => void
  /** The step's own surface is up (a menu, Help, the profile panel): Esc
   *  is that surface's, so the callout leaves the Esc stack meanwhile. */
  surfaceUp?: boolean
  /** The one-line bar's sentence for this step (default "Close it to go
   *  on."). */
  compactLine?: string
}

export function TourCallout(props: TourCalloutProps): React.JSX.Element {
  const { copy, n, of, primary: showPrimary, action = null, keepTyping = false, also = null, keepFree, ring, ringPieces, target, stepKey, reduced, onNext, onBack, onStop, onTellUs, surfaceUp = false } = props
  const compactLine = props.compactLine ?? TOUR_UI_COPY.closeToGoOn
  const ref = useRef<HTMLDivElement>(null)
  const id = useId()
  const calloutId = `tour-callout-${id}`
  const labelId = `tour-callout-label-${id}`
  const [first, rest] = splitFirstSentence(copy)
  const last = n >= of
  /** New words to say without moving the focus ('' when none). */
  const [heard, setHeard] = useState('')
  const [pos, setPos] = useState<CalloutPlacement | null>(null)
  /** The target's piece of the ring the current spot was chosen for. */
  const placedFor = useRef<Box | null>(null)
  /** Whether the spot was chosen for the bar or the full callout. */
  const placedMode = useRef<boolean | null>(null)

  // One line while the step's own surface is open ("11 of 12 · Close it to
  // go on. · Stop tour · Back"). When it closes, the full callout comes
  // back, but not under a press on the bar: a press on Back can close a
  // menu on its way down, and the bar must not turn into the callout (and
  // move Back) before the press lands.
  const [compact, setCompact] = useState(surfaceUp)
  const pressing = useRef(false)
  const surfaceNow = useRef(surfaceUp)
  surfaceNow.current = surfaceUp
  useLayoutEffect(() => {
    if (surfaceUp) setCompact(true)
    else if (!pressing.current) setCompact(false)
  }, [surfaceUp])
  useEffect(() => {
    const release = (): void => {
      if (!pressing.current) return
      // After the click this press makes.
      setTimeout(() => {
        pressing.current = false
        if (!surfaceNow.current) setCompact(false)
      }, 0)
    }
    window.addEventListener('pointerup', release, true)
    window.addEventListener('pointercancel', release, true)
    return () => {
      window.removeEventListener('pointerup', release, true)
      window.removeEventListener('pointercancel', release, true)
    }
  }, [])

  useBrowserOverlay({ active: true, ref, kind: 'popover' })
  // Esc is Stop tour, except while the step's own surface is up: then the
  // surface's Esc closes it and the step moves on as designed.
  const cancel = useDialogCancel(surfaceUp ? undefined : onStop, false, { pressOutside: false, keys: 'own' })

  // Place it against the ring, once measured (and again as the ring moves).
  // It's measured at its own width (at most 320) whatever it is held to
  // now, so a narrowed callout doesn't feed its own narrowing back.
  const freeKey = (keepFree ?? []).map((b) => `${b.left},${b.top},${b.width},${b.height}`).join(';')
  const piecesKey = (ringPieces ?? []).map((b) => `${b.left},${b.top},${b.width},${b.height}`).join(';')
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const vp = cssViewport()
    const saved = { maxWidth: el.style.maxWidth, footer: el.getAttribute('data-tour-footer') }
    const sizeAt = (cap: number): { width: number; height: number } => {
      el.style.maxWidth = `${cap}px`
      el.setAttribute('data-tour-footer', calloutFooterStacked(cap) ? 'stacked' : 'row')
      const r = clientRectToCss(el.getBoundingClientRect())
      return { width: r.width, height: r.height }
    }
    const own = sizeAt(compact ? vp.width - 2 * CALLOUT_MARGIN : Math.min(CALLOUT_MAX_WIDTH, vp.width - 2 * CALLOUT_MARGIN))
    const rings = ringPieces && ringPieces.length > 1 ? ringPieces : ring
    const keepClear = [...topBarBox(), ...(keepFree ?? [])]
    // A switch between the bar and the full callout places it afresh.
    if (placedMode.current !== compact) {
      placedMode.current = compact
      placedFor.current = null
    }
    // It stays put while the target does and its spot is still clear: a
    // menu the step opened closing under the press on Next (the hole
    // shrinks back) must not pull Next away before the press lands.
    const targetPiece = ringPieces?.[0] ?? ring
    const held = placedFor.current
    let next: CalloutPlacement | null = null
    if (pos && held && sameBox(held, targetPiece)) {
      const w = pos.width ?? own.width
      const h = pos.width !== undefined ? sizeAt(pos.width).height : own.height
      const spot = { left: pos.left, top: pos.top, width: w, height: h }
      if (calloutSpotOk(spot, rings, vp, keepClear)) next = pos
    }
    if (!next) {
      next = compact
        ? placeCompactBar(rings, vp, own, { keepClear })
        : placeCallout(rings, vp, own, { keepClear, heightAt: (w) => sizeAt(w).height })
      placedFor.current = targetPiece
    }
    el.style.maxWidth = saved.maxWidth
    if (saved.footer === null) el.removeAttribute('data-tour-footer')
    else el.setAttribute('data-tour-footer', saved.footer)
    const placed = next
    setPos((prev) =>
      prev &&
      prev.left === placed.left &&
      prev.top === placed.top &&
      prev.side === placed.side &&
      prev.width === placed.width
        ? prev
        : placed,
    )
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ring.left, ring.top, ring.width, ring.height, piecesKey, freeKey, copy, n, of, showPrimary, action?.label, compact])

  // Each step: focus the callout, then its arrival.
  const side = pos?.side ?? 'down'
  /** The widest the callout may be now: held to a band, or its own cap. */
  const capWidth = pos?.width ?? Math.min(CALLOUT_MAX_WIDTH, cssViewport().width - 2 * CALLOUT_MARGIN)
  useLayoutEffect(() => {
    if (keepTyping && typingIn(target)) setHeard(copy)
    else ref.current?.focus({ preventScroll: true })
    calloutArrival(ref.current, side, reduced)
    // Only on a new step; a move of the ring doesn't replay it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stepKey])

  // The step's words changed while it's open ("is working on your answer",
  // then the answer): said politely, with the focus left where it is.
  const firstCopy = useRef(copy)
  useEffect(() => {
    if (copy !== firstCopy.current) setHeard(copy)
  }, [copy])

  // The circled control is described by the callout while the step is open.
  useEffect(() => {
    const before = target.getAttribute('aria-describedby')
    const ids = (before ?? '').split(/\s+/).filter(Boolean)
    if (!ids.includes(calloutId)) target.setAttribute('aria-describedby', [...ids, calloutId].join(' '))
    return () => {
      const now = (target.getAttribute('aria-describedby') ?? '').split(/\s+/).filter((x) => x && x !== calloutId)
      if (now.length) target.setAttribute('aria-describedby', now.join(' '))
      else target.removeAttribute('aria-describedby')
    }
  }, [target, calloutId])

  // Tab between the circled control and the buttons; ← and →.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      const box = ref.current
      if (!box) return
      const active = document.activeElement
      const inBox = active instanceof Node && box.contains(active)
      if (e.key === 'Tab' && !e.altKey && !e.ctrlKey && !e.metaKey) {
        // The step's own surface, a dialog over the tour, or a list open on
        // a field in the panel (a suggestion Tab takes): theirs.
        if (surfaceUp || (!inBox && ownsTab(active, target)) || (also !== null && active?.closest(also))) return
        if (!inBox && active?.getAttribute('aria-expanded') === 'true' && active.matches('input, textarea, [contenteditable="true"]')) return
        const buttons = [...box.querySelectorAll<HTMLElement>('button:not([disabled])')]
        const stops: HTMLElement[] = [...ringStops(target), ...buttons]
        if (stops.length === 0) return
        const first = stops[0]
        const last = stops[stops.length - 1]
        const at = stops.indexOf(active as HTMLElement)
        let to: HTMLElement
        if (at >= 0) to = stops[(at + (e.shiftKey ? -1 : 1) + stops.length) % stops.length]
        else if (active instanceof Node && target.contains(active)) {
          // On something in the panel Tab doesn't stop at: on from there.
          const after = (el: HTMLElement): boolean => (active.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
          const on = stops.findIndex((el) => box.contains(el) || after(el))
          to = e.shiftKey ? (stops[on - 1] ?? last) : (stops[on] ?? first)
        } else to = e.shiftKey ? last : first
        e.preventDefault()
        to.focus()
        return
      }
      if ((e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
        if (!inBox && active !== document.body) return
        if (e.key === 'ArrowLeft' && n > 1) {
          e.preventDefault()
          onBack()
        } else if (e.key === 'ArrowRight' && showPrimary) {
          e.preventDefault()
          onNext()
        }
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [target, n, showPrimary, surfaceUp, also, onBack, onNext])

  const stopButton = (
    <button type="button" data-k2-focus="" className={QUIET_CLASS} data-testid="tour-stop" onClick={onStop}>
      {TOUR_UI_COPY.stop}
    </button>
  )
  // Beside the count, in the full callout only, while there is room for it
  // on the footer's one line.
  const tellUsButton =
    onTellUs && capWidth >= TELL_US_MIN_WIDTH ? (
      <button type="button" data-k2-focus="" className={cx(QUIET_CLASS, 'ml-1')} data-testid="tour-tell-us" onClick={onTellUs}>
        {TOUR_UI_COPY.tellUs}
      </button>
    ) : null
  const backButton =
    n > 1 ? (
      <button type="button" data-k2-focus="" className={QUIET_CLASS} data-testid="tour-back" onClick={onBack}>
        {TOUR_UI_COPY.back}
      </button>
    ) : null
  // What the step offers now, after Back ("Sign in").
  const actionButton = action ? (
    <Button variant="accent" size="sm" className={cx('ml-1 whitespace-nowrap')} data-testid="tour-action" onClick={action.run}>
      {action.label}
    </Button>
  ) : null
  // Next (Done on the last step), after Back, in both forms. On the bar it
  // does what → does: the step's close shuts the surface and the tour moves
  // on (the bar holds under the press, so Next stays put for the click).
  const nextButton = showPrimary ? (
    <Button variant="accent" size="sm" className={cx('ml-1 whitespace-nowrap')} data-testid="tour-next" onClick={onNext}>
      {last ? TOUR_UI_COPY.done : TOUR_UI_COPY.next}
    </Button>
  ) : null
  // One polite live region, kept in both forms (the same node, by its key),
  // so the switch to the bar is heard once: the step's own line ("Close it
  // to go on.", "Choose Thread to go on."). It's the
  // bar's own visible line. In the full callout it's unseen, and empty
  // until the words change on an open step (the dialog's label gives the
  // first ones).
  const statusLine = (
    <span
      key="status"
      role="status"
      aria-live="polite"
      data-testid="tour-status"
      className={compact ? 'type-row whitespace-nowrap text-[var(--color-text-primary)]' : 'sr-only'}
    >
      {compact ? compactLine : heard}
    </span>
  )

  return createPortal(
    <div
      ref={ref}
      id={calloutId}
      role="dialog"
      aria-labelledby={labelId}
      tabIndex={-1}
      data-testid="tour-callout"
      data-tour-side={side}
      {...{ [TOUR_LAYER_ATTR]: '' }}
      {...floatMaterial('popover')}
      data-k2-chamfer="surface"
      onPointerDownCapture={(e) => {
        pressing.current = true
        cancel.onPointerDownCapture(e)
      }}
      data-tour-footer={compact ? undefined : calloutFooterStacked(capWidth) ? 'stacked' : 'row'}
      data-tour-compact={compact ? '' : undefined}
      className={cx(
        'group/tour fixed border border-[var(--color-border)] bg-[var(--color-bg)] [box-shadow:var(--shadow-3)] outline-none',
        compact && 'flex items-center gap-3 whitespace-nowrap',
      )}
      style={{
        zIndex: TOUR_CALLOUT_Z,
        left: pos?.left ?? 0,
        top: pos?.top ?? 0,
        visibility: pos ? 'visible' : 'hidden',
        width: 'max-content',
        maxWidth: compact
          ? `calc(var(--k2-vw) - ${2 * CALLOUT_MARGIN}px)`
          : pos?.width !== undefined
            ? `${pos.width}px`
            : `min(${CALLOUT_MAX_WIDTH}px, calc(var(--k2-vw) - ${2 * CALLOUT_MARGIN}px))`,
        padding: compact ? '7px 10px 7px 14px' : '12px 14px',
      }}
    >
      {compact ? (
        [
          <span key="label" id={labelId} className="sr-only">
            {first}
          </span>,
          <span key="count" className="type-hint tabular-nums whitespace-nowrap text-[var(--color-text-muted)]" data-testid="tour-count">
            {tourCountText(n, of)}
          </span>,
          statusLine,
          <span key="buttons" className="ml-auto flex flex-shrink-0 items-center gap-1" data-testid="tour-buttons">
            {stopButton}
            {backButton}
            {actionButton}
            {nextButton}
          </span>,
        ]
      ) : (
        [
          <p key="copy" className="type-row text-[var(--color-text-primary)]" data-testid="tour-copy">
            <span id={labelId}>{first}</span>
            {rest ? ` ${rest}` : null}
          </p>,
          statusLine,
          /* One line: count, then the buttons on the right. Narrower than
             CALLOUT_FOOTER_SPLIT (the root's data-tour-footer="stacked"): the
             count alone, then the buttons on one line, right-aligned. The
             layout follows the attribute in CSS (and at any width the
             buttons take a line of their own when one doesn't hold it all), so a measure at a trial
             width (sizeAt) sees the footer it would get. */
          <div
            key="footer"
            className="mt-2.5 flex flex-wrap items-center gap-x-1 gap-y-1.5"
            data-testid="tour-footer"
          >
            <span
              className="type-hint tabular-nums whitespace-nowrap text-[var(--color-text-muted)] group-data-[tour-footer=stacked]/tour:basis-full"
              data-testid="tour-count"
            >
              {tourCountText(n, of)}
            </span>
            {tellUsButton}
            <span className="ml-auto flex flex-shrink-0 items-center gap-1 pl-3 group-data-[tour-footer=stacked]/tour:pl-0" data-testid="tour-buttons">
              {stopButton}
              {backButton}
              {actionButton}
              {nextButton}
            </span>
          </div>,
        ]
      )}
    </div>,
    document.body,
  )
}
