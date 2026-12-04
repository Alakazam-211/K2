// A tour step's callout: one or two sentences on what the circled part is
// for, `2 of 8`, and Stop tour · Back · Next (or Done).
//
// - Non-modal `role="dialog"` (no aria-modal: the profile panel would stand
//   back for a modal one), labelled by its first sentence. The circled
//   control is described by it while the step is open.
// - Focus moves to it on each step. Tab goes to the circled control, then
//   the buttons, and round again; Shift+Tab goes back the same way.
// - Esc is Stop tour, through the dialog-cancel stack, without the press
//   outside (a press on the circled control is outside the callout and must
//   do the real thing). ← and → are Back and Next.
// - Material: `floatMaterial('popover')` (not 'menu', which would give its
//   children menu-row shapes), at most 320 px wide, 10 px off the ring.

import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { floatMaterial } from '@/components/ui/float-material'
import { useDialogCancel } from '@/components/ui/dialog-cancel'
import { Button } from '@/components/ui/Button'
import { cx } from '@/components/ui/cx'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { clientRectToCss, cssViewport } from '@/lib/app-zoom'
import { TOUR_CALLOUT_Z } from '@/lib/overlay-layers'
import { CALLOUT_MAX_WIDTH, CALLOUT_MARGIN, placeCallout, type Box, type CalloutSide } from '@/lib/tours/hole'
import { TOUR_LAYER_ATTR } from '@/lib/tours/pick-target'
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

function isTabbable(el: Element | null): el is HTMLElement {
  return el instanceof HTMLElement && el.matches(TABBABLE) && !el.closest('[inert]')
}

/** Quiet text buttons, as the setup list's Hide and Skip. */
const QUIET_CLASS =
  'k2-focus relative no-drag flex-shrink-0 px-1.5 py-0.5 type-hint text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer'

export interface TourCalloutProps {
  copy: string
  /** 1-based, among the steps this window shows. */
  n: number
  of: number
  /** The step moves on with Next (nothing to click). */
  nextStep: boolean
  /** The ring's outer box, in CSS px. */
  ring: Box
  target: HTMLElement
  stepKey: number
  reduced: boolean
  onNext: () => void
  onBack: () => void
  onStop: () => void
  /** The step's own surface is up (a menu, Help, the profile panel): Esc
   *  is that surface's, so the callout leaves the Esc stack meanwhile. */
  surfaceUp?: boolean
}

export function TourCallout(props: TourCalloutProps): React.JSX.Element {
  const { copy, n, of, nextStep, ring, target, stepKey, reduced, onNext, onBack, onStop, surfaceUp = false } = props
  const ref = useRef<HTMLDivElement>(null)
  const id = useId()
  const calloutId = `tour-callout-${id}`
  const labelId = `tour-callout-label-${id}`
  const [first, rest] = splitFirstSentence(copy)
  const last = n >= of
  const showPrimary = nextStep || last
  const [pos, setPos] = useState<{ left: number; top: number; side: CalloutSide } | null>(null)

  useBrowserOverlay({ active: true, ref, kind: 'popover' })
  // Esc is Stop tour, except while the step's own surface is up: then the
  // surface's Esc closes it and the step moves on as designed.
  const cancel = useDialogCancel(surfaceUp ? undefined : onStop, false, { pressOutside: false })

  // Place it against the ring, once measured (and again as the ring moves).
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const r = clientRectToCss(el.getBoundingClientRect())
    const next = placeCallout(ring, cssViewport(), { width: r.width, height: r.height })
    setPos((prev) =>
      prev && prev.left === next.left && prev.top === next.top && prev.side === next.side ? prev : next,
    )
  }, [ring.left, ring.top, ring.width, ring.height, copy, n, of, showPrimary])

  // Each step: focus the callout, then its arrival.
  const side = pos?.side ?? 'down'
  useLayoutEffect(() => {
    ref.current?.focus({ preventScroll: true })
    calloutArrival(ref.current, side, reduced)
    // Only on a new step; a move of the ring doesn't replay it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stepKey])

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
        const buttons = [...box.querySelectorAll<HTMLElement>('button:not([disabled])')]
        const stops: HTMLElement[] = [...(isTabbable(target) ? [target] : []), ...buttons]
        if (stops.length === 0) return
        let to: HTMLElement
        if (active === box) {
          to = e.shiftKey ? stops[stops.length - 1] : stops[0]
        } else {
          const at = stops.indexOf(active as HTMLElement)
          if (at < 0) return
          to = stops[(at + (e.shiftKey ? -1 : 1) + stops.length) % stops.length]
        }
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
  }, [target, n, showPrimary, onBack, onNext])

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
      onPointerDownCapture={cancel.onPointerDownCapture}
      className="fixed border border-[var(--color-border)] bg-[var(--color-bg)] shadow-lg outline-none"
      style={{
        zIndex: TOUR_CALLOUT_Z,
        left: pos?.left ?? 0,
        top: pos?.top ?? 0,
        visibility: pos ? 'visible' : 'hidden',
        width: 'max-content',
        maxWidth: `min(${CALLOUT_MAX_WIDTH}px, calc(var(--k2-vw) - ${2 * CALLOUT_MARGIN}px))`,
        padding: '12px 14px',
      }}
    >
      <p className="type-row text-[var(--color-text-primary)]" data-testid="tour-copy">
        <span id={labelId}>{first}</span>
        {rest ? ` ${rest}` : null}
      </p>
      <div className="mt-2.5 flex items-center gap-1">
        <span className="type-hint tabular-nums text-[var(--color-text-muted)]" data-testid="tour-count">
          {tourCountText(n, of)}
        </span>
        <span className="flex-1 min-w-3" />
        <button type="button" data-k2-focus="" className={QUIET_CLASS} data-testid="tour-stop" onClick={onStop}>
          {TOUR_UI_COPY.stop}
        </button>
        {n > 1 && (
          <button type="button" data-k2-focus="" className={QUIET_CLASS} data-testid="tour-back" onClick={onBack}>
            {TOUR_UI_COPY.back}
          </button>
        )}
        {showPrimary && (
          <Button variant="accent" size="sm" className={cx('ml-1')} data-testid="tour-next" onClick={onNext}>
            {last ? TOUR_UI_COPY.done : TOUR_UI_COPY.next}
          </Button>
        )}
      </div>
    </div>,
    document.body,
  )
}
