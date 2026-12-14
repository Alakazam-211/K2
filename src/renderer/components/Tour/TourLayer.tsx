// The guided tour's layer: one portal holding the dim with its hole, the
// ring, and the callout (TourCallout). It draws what the runner
// (lib/tours/runner) says, in the window that started the tour.
//
// - The dim is `--color-scrim`, no blur, one even-odd SVG path: presses
//   inside the hole reach the live app, presses on the dim do nothing.
//   While a step is still looking for its target the dim stays up but lets
//   every press through.
// - The hole is the target plus 6 px, joined with the step's opened surface
//   while it's up. Its corners follow the look (`<html data-style>`):
//   rounded in Glass (the target's radius plus 6, a pill stays a pill), cut
//   in Terminal (`--chamfer-control`, `--chamfer-surface` on panels).
// - The ring is a 1 px `--color-bg-canvas` gap and a 2 px `--color-accent`
//   edge just outside the hole. It follows scroll, resize and the app zoom
//   (measured every frame, through `clientRectToCss` / `cssViewport`).
//   Where target + 6 px would cross a window edge, that side of the hole
//   pulls in so the whole ring stays inside the window (`clampHole`); a
//   target its scroller cuts is ringed where it shows (`visibleBox`), and
//   it's scrolled into view when its step arrives (`revealTarget`).
// - Between steps only the drawn ring glides; the hole is cut at the new
//   target at once, so a press on it goes through straight away.
// - Layer: TOUR_DIM_Z, above every dialog, menu, panel and toast. It claims
//   the window in the Browser overlay arbiter, so a native Browser or
//   Design page freezes under it for the length of the tour.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { useTourRunner, currentTourStep, nextStep, backStep, stopTour, tick } from '@/lib/tours/runner'
import { openSendFeedback } from '@/stores/send-feedback'
import { TOURS_GROUP_TITLE, tourFeedbackText } from '@/components/SetupChecklist/tour-rows-copy'
import {
  HOLE_PAD,
  RING_EDGE,
  RING_GAP,
  RING_OUTSET,
  boundsOf,
  clampHole,
  cornerFor,
  dimPath,
  easingFn,
  grow,
  growCorner,
  holeBoxes,
  lerpBox,
  outlinePath,
  type Box,
  type CornerShape,
} from '@/lib/tours/hole'
import { TOUR_LAYER_ATTR, isHiddenElement, targetStillShown } from '@/lib/tours/pick-target'
import { clientRectToCss, cssViewport } from '@/lib/app-zoom'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { mediumMotionTiming } from '@/lib/motion-timing'
import { TOUR_DIM_Z } from '@/lib/overlay-layers'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { useDialogCancel } from '@/components/ui/dialog-cancel'
import { useToursOn } from '@/lib/tours/switch'
import { TourCallout } from './TourCallout'
import { fadeIn, fadeOut, pulseRing } from './tour-motion'

export interface TourFrame {
  viewport: { width: number; height: number }
  /** The target's own box (CSS px): the part of it its scroll containers
   *  show. The hole (what presses go through) is always cut here. */
  target: Box
  /** Where the drawn ring is while it glides from the last step's target;
   *  the hole has already jumped to `target`. */
  ringTarget?: Box
  /** The opened surface's box while it's up. */
  opened: Box | null
  /** What the callout must leave in view (`TourStep.keepFree`). */
  free?: Box[]
  shape: CornerShape
}

function cssBox(el: Element): Box {
  const r = clientRectToCss(el.getBoundingClientRect())
  return { left: r.left, top: r.top, width: r.width, height: r.height }
}

const CLIPS = /^(auto|scroll|overlay|hidden|clip)$/

/** The part of `el` its ancestors show: its box cut by each ancestor that
 *  clips it (a scrolling list, a drawer). The whole box when nothing is
 *  shown (it is scrolled away), so the ring still has somewhere to be. */
export function visibleBox(el: Element): Box {
  const box = cssBox(el)
  let l = box.left
  let t = box.top
  let r = box.left + box.width
  let b = box.top + box.height
  for (let p = el.parentElement; p && p !== document.body && p !== document.documentElement; p = p.parentElement) {
    const cs = getComputedStyle(p)
    const x = CLIPS.test(cs.overflowX)
    const y = CLIPS.test(cs.overflowY)
    if (!x && !y) continue
    const c = cssBox(p)
    if (c.width <= 0 || c.height <= 0) continue
    if (x) {
      l = Math.max(l, c.left)
      r = Math.min(r, c.left + c.width)
    }
    if (y) {
      t = Math.max(t, c.top)
      b = Math.min(b, c.top + c.height)
    }
  }
  return r > l && b > t ? { left: l, top: t, width: r - l, height: b - t } : box
}

/** How far a scroller moves to show a span (`t`) within its view (`v`),
 *  along one axis: none when it's in view; else the nearest edge, and the
 *  span's start when it's longer than the view. */
export function revealDelta(t: { start: number; end: number }, v: { start: number; end: number }): number {
  const fitsIn = t.end - t.start <= v.end - v.start
  if (t.start >= v.start && t.end <= v.end) return 0
  if (!fitsIn || t.start < v.start) return t.start - v.start
  return t.end - v.end
}

/** Scroll the step's target into view in its nearest scrolling ancestor
 *  (only that one: never the window, never a clipped box that isn't a
 *  scroller). A target taller than the scroller shows its top. */
export function revealTarget(el: HTMLElement): void {
  for (let p = el.parentElement; p && p !== document.body && p !== document.documentElement; p = p.parentElement) {
    const cs = getComputedStyle(p)
    const scrolls = /^(auto|scroll|overlay)$/.test(cs.overflowY) && p.scrollHeight > p.clientHeight + 1
    if (!scrolls) continue
    const t = cssBox(el)
    const c = cssBox(p)
    const vp = cssViewport()
    const view = { start: Math.max(c.top, 0), end: Math.min(c.top + c.height, vp.height) }
    const d = revealDelta({ start: t.top, end: t.top + t.height }, view)
    if (Math.abs(d) >= 1) p.scrollTop += d
    return
  }
}

function px(raw: string): number {
  const v = parseFloat(raw)
  return Number.isFinite(v) ? v : 0
}

const tokenPx = new Map<string, number>()

/** A length token in px. A custom property reads back as it was written, so a
 *  `calc()` has to be worked out by the browser: once for each value, on an
 *  element that is never drawn. */
function lengthPx(raw: string): number {
  const value = raw.trim()
  if (value === '' || /^[\d.]+(px)?$/.test(value)) return px(value)
  const known = tokenPx.get(value)
  if (known !== undefined) return known
  const probe = document.createElement('div')
  probe.hidden = true
  probe.style.borderTopLeftRadius = value
  document.body.appendChild(probe)
  const got = px(getComputedStyle(probe).borderTopLeftRadius)
  probe.remove()
  tokenPx.set(value, got)
  return got
}

/** The active look: Terminal cuts corners; everything else rounds them. */
export function activeLook(): 'terminal' | 'glass' {
  return document.documentElement.getAttribute('data-style') === 'terminal' ? 'terminal' : 'glass'
}

/** The opened surface's box, when one matching the selector is drawn. */
function openedBox(selector: string | undefined): Box | null {
  if (!selector) return null
  for (const el of document.querySelectorAll(selector)) {
    if (isHiddenElement(el)) continue
    const b = cssBox(el)
    if (b.width > 0 && b.height > 0) return b
  }
  return null
}

/** Everything the layer draws for `target` right now. */
export function measureFrame(target: HTMLElement, opened: string | undefined, keepFree?: () => Element[]): TourFrame {
  const box = visibleBox(target)
  const cs = getComputedStyle(target)
  const radiusRaw = cs.borderTopLeftRadius ?? ''
  const radius = radiusRaw.trim().endsWith('%') ? Infinity : px(radiusRaw)
  const root = getComputedStyle(document.documentElement)
  const shape = cornerFor({
    look: activeLook(),
    target: box,
    targetRadius: radius,
    targetChamfer: target.getAttribute('data-k2-chamfer'),
    tokens: {
      chamferControl: px(root.getPropertyValue('--chamfer-control')) || 5,
      chamferSurface: px(root.getPropertyValue('--chamfer-surface')) || 7,
      radiusSelector: lengthPx(root.getPropertyValue('--radius-selector')),
    },
  })
  let free: Box[] = []
  try {
    free = (keepFree?.() ?? []).map(cssBox).filter((b) => b.width > 0 && b.height > 0)
  } catch {
    free = []
  }
  return { viewport: cssViewport(), target: box, opened: openedBox(opened), shape, ...(free.length ? { free } : {}) }
}

function frameKey(f: TourFrame | null): string {
  if (!f) return ''
  const b = (x: Box | null): string => (x ? `${x.left},${x.top},${x.width},${x.height}` : '-')
  const s = f.shape.kind === 'round' ? `r${f.shape.r}` : `c${f.shape.c}`
  return `${f.viewport.width}x${f.viewport.height}|${b(f.target)}|${b(f.ringTarget ?? null)}|${b(f.opened)}|${s}|${(f.free ?? []).map(b).join(';')}`
}

function onScreen(b: Box, vp: { width: number; height: number }): boolean {
  return b.left + b.width > 0 && b.top + b.height > 0 && b.left < vp.width && b.top < vp.height
}

/** The hole's boxes for `target`, each pulled in from the window's edges
 *  so its ring is whole (`clampHole`). */
function clampedHole(target: Box, f: TourFrame): Box[] {
  return holeBoxes(target, f.opened)
    .map((b) => clampHole(b, f.viewport))
    .filter((b) => b.width > 0 && b.height > 0)
}

/** The paths for a frame: the dim with its hole, and the ring's two edges.
 *  The hole is the target's at once; while the ring glides, only its two
 *  edges are drawn on the way (`ringTarget`). `ring` is the ring's outer
 *  box where it lands, for the callout. */
export function framePaths(f: TourFrame): { dim: string; gap: string; edge: string; ring: Box; pieces: Box[] } {
  const hole = clampedHole(f.target, f)
  const drawn = f.ringTarget ? clampedHole(f.ringTarget, f) : hole
  const gapAt = RING_GAP / 2
  const edgeAt = RING_GAP + RING_EDGE / 2
  const pieces = hole.map((b) => grow(b, RING_OUTSET))
  const ringOuter = boundsOf(pieces) ?? grow(f.target, HOLE_PAD + RING_OUTSET)
  return {
    dim: dimPath(f.viewport, hole, f.shape),
    gap: outlinePath(
      drawn.map((b) => grow(b, gapAt)),
      growCorner(f.shape, gapAt),
    ),
    edge: outlinePath(
      drawn.map((b) => grow(b, edgeAt)),
      growCorner(f.shape, edgeAt),
    ),
    ring: ringOuter,
    pieces,
  }
}

const swallow = (e: React.SyntheticEvent): void => {
  e.preventDefault()
  e.stopPropagation()
}

/** The layer, only while tours are on (`lib/tours/switch`): off, nothing is
 *  mounted and nothing listens. */
export default function TourLayer(): React.JSX.Element | null {
  return useToursOn() ? <Layer /> : null
}

function Layer(): React.JSX.Element | null {
  const status = useTourRunner((s) => s.status)
  const phase = useTourRunner((s) => s.phase)
  const target = useTourRunner((s) => s.target)
  const stepKey = useTourRunner((s) => s.stepKey)
  const index = useTourRunner((s) => s.index)
  const count = useTourRunner((s) => s.steps.length)
  const step = useTourRunner((s) => currentTourStep(s))
  const surfaceUp = useTourRunner((s) => s.surfaceUp)
  const copy = useTourRunner((s) => s.copy)
  const primary = useTourRunner((s) => s.primary)
  const action = useTourRunner((s) => s.action)
  const sameTarget = useTourRunner((s) => s.sameTarget)
  const also = useTourRunner((s) => s.also)
  const holding = useTourRunner((s) => s.holding)
  const reduced = useReducedMotion()
  const active = status === 'running' && step !== null
  // A moment with nothing drawn, after a step opened a page: the dim and the
  // ring go as at the end of a tour, and come back with the next step.
  const drawing = active && !holding
  const shown = drawing && phase === 'shown' && target !== null

  const [frame, setFrame] = useState<TourFrame | null>(null)
  /** The last frame, kept for the dim's fade-out after the tour ends. */
  const [ghost, setGhost] = useState<TourFrame | null>(null)
  const lastFrame = useRef<TourFrame | null>(null)
  const layerRef = useRef<SVGSVGElement>(null)
  const ringRef = useRef<SVGGElement>(null)
  const glide = useRef<{ from: Box; start: number; duration: number; ease: (t: number) => number } | null>(null)
  const prev = useRef<{ el: HTMLElement; box: Box } | null>(null)

  useBrowserOverlay({ active, fullscreen: true, kind: 'modal', ref: layerRef })

  // A new target for a new step: brought into view in its own scroller,
  // then the ring glides from the last one when both are on screen (and
  // motion is allowed); otherwise it just arrives. The hole never glides:
  // a press on the new target goes through from the step's first frame.
  useLayoutEffect(() => {
    if (!shown || !target) return
    revealTarget(target)
    const before = prev.current
    glide.current = null
    if (!reduced && before && before.el !== target && targetStillShown(before.el) && onScreen(before.box, cssViewport())) {
      const t = mediumMotionTiming()
      glide.current = { from: before.box, start: performance.now(), duration: t.duration, ease: easingFn(t.easing) }
    }
  }, [shown, target, stepKey, reduced])

  // Measure every frame while a step is drawn: scroll, resize, the zoom and
  // a menu opening all move or reshape the hole.
  useEffect(() => {
    if (!shown || !target) return
    let raf = 0
    let key = ''
    const loop = (): void => {
      const measured = measureFrame(target, step?.opened ?? also ?? undefined, step?.keepFree)
      let drawn = measured
      const g = glide.current
      if (g) {
        const t = Math.min(1, (performance.now() - g.start) / Math.max(1, g.duration))
        if (t < 1) drawn = { ...measured, ringTarget: lerpBox(g.from, measured.target, g.ease(t)) }
        else glide.current = null
      }
      prev.current = { el: target, box: measured.target }
      const k = frameKey(drawn)
      if (k !== key) {
        key = k
        lastFrame.current = drawn
        setFrame(drawn)
      }
      raf = requestAnimationFrame(loop)
    }
    loop()
    return () => cancelAnimationFrame(raf)
  }, [shown, target, step?.opened, step?.keepFree, also])

  // Drawn: a step is shown and measured (the ring and dim are in the DOM).
  const ready = shown && frame !== null

  // The ring's pulse on each arrival.
  useLayoutEffect(() => {
    if (!ready) return
    pulseRing(ringRef.current, reduced)
    // Only when a step arrives.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stepKey, ready])

  // The dim fades in once, when the tour first draws.
  const dimUp = useRef(false)
  /** Nothing was drawn for a moment before this step. */
  const held = useRef(false)
  useLayoutEffect(() => {
    if (ready && !dimUp.current) {
      dimUp.current = true
      if (!(reduced && held.current)) fadeIn(layerRef.current, reduced)
      held.current = false
    }
  }, [ready, reduced])

  // Esc while a step is still looking for its target (the callout, which
  // owns Esc otherwise, isn't up then).
  useDialogCancel(active && !ready && !surfaceUp ? stopTour : undefined, false, { pressOutside: false, keys: 'own' })

  // While the step's own surface is up (the Usage menu, Help, the profile
  // panel), Esc is that surface's alone. Menus close on a `document`
  // keydown, and some pages also take a bare Esc on `window` as "leave"
  // (the Library closes back to the last page), so one press would close
  // the menu and change the page under the tour. Stopping it at `document`
  // still lets every `document` listener run (the menu closes), but it
  // never reaches the page's `window` listener.
  useEffect(() => {
    if (!active || !surfaceUp) return
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape' && !e.isComposing) e.stopPropagation()
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [active, surfaceUp])

  // The tour ended (Stop, Done, Zen), or holds for a moment: fade the dim out
  // from its last frame (in a hold under reduced motion it just goes).
  useLayoutEffect(() => {
    if (drawing) return
    held.current = holding
    dimUp.current = false
    prev.current = null
    setFrame(null)
    if (lastFrame.current) {
      if (!(holding && reduced)) setGhost(lastFrame.current)
      lastFrame.current = null
    }
  }, [drawing, holding, reduced])
  const ghostRef = useRef<SVGSVGElement>(null)
  useLayoutEffect(() => {
    if (!ghost) return
    const anim = fadeOut(ghostRef.current, reduced)
    if (!anim) {
      setGhost(null)
      return
    }
    let gone = false
    void anim.finished.then(
      () => !gone && setGhost(null),
      () => !gone && setGhost(null),
    )
    return () => {
      gone = true
    }
  }, [ghost, reduced])

  const onNext = useCallback(() => nextStep(), [])
  const onBack = useCallback(() => backStep(), [])
  const onStop = useCallback(() => stopTour(), [])
  // "Tell us": the app's own feedback box, with the tour and the step in the
  // message. The tour waits while it's open; nothing is sent by itself.
  const tourId = useTourRunner((s) => s.tour?.id ?? null)
  const about = tourId ? tourFeedbackText(tourId, index + 1, count) : null
  const onTellUs = useCallback(() => {
    if (about === null) return
    openSendFeedback(TOURS_GROUP_TITLE, about)
    tick()
  }, [about])

  if (!drawing) {
    if (!ghost) return null
    return createPortal(
      <svg
        ref={ghostRef}
        aria-hidden="true"
        data-testid="tour-ghost"
        {...{ [TOUR_LAYER_ATTR]: '' }}
        width={ghost.viewport.width}
        height={ghost.viewport.height}
        style={{ position: 'fixed', inset: 0, zIndex: TOUR_DIM_Z, pointerEvents: 'none' }}
      >
        <path d={framePaths(ghost).dim} fill="var(--color-scrim)" fillRule="evenodd" />
      </svg>,
      document.body,
    )
  }

  const drawn = shown ? frame : null
  const paths = drawn ? framePaths(drawn) : null
  const vp = drawn?.viewport ?? lastFrame.current?.viewport ?? null
  // Looking for the next target: the dim stays (no hole) but lets presses
  // through; before the first target there is no dim at all.
  if (!paths && !dimUp.current) return null
  const width = vp?.width ?? cssViewport().width
  const height = vp?.height ?? cssViewport().height
  const ringAt = drawn ? (drawn.ringTarget ?? drawn.target) : null
  const centre = ringAt ? { x: ringAt.left + ringAt.width / 2, y: ringAt.top + ringAt.height / 2 } : null

  return (
    <>
      {createPortal(
        <svg
          ref={layerRef}
          aria-hidden="true"
          data-testid="tour-layer"
          data-tour-phase={paths ? 'shown' : 'seeking'}
          {...{ [TOUR_LAYER_ATTR]: '' }}
          width={width}
          height={height}
          viewBox={`0 0 ${width} ${height}`}
          style={{ position: 'fixed', inset: 0, zIndex: TOUR_DIM_Z, pointerEvents: 'none', overflow: 'visible' }}
        >
          <path
            data-testid="tour-dim"
            d={paths ? paths.dim : dimPath({ width, height }, [], { kind: 'round', r: 0 })}
            fill="var(--color-scrim)"
            fillRule="evenodd"
            style={{ pointerEvents: paths ? 'visiblePainted' : 'none' }}
            onPointerDown={swallow}
            onMouseDown={swallow}
            onClick={swallow}
            onContextMenu={swallow}
          />
          {paths && (
            <g
              ref={ringRef}
              data-testid="tour-ring"
              style={{
                pointerEvents: 'none',
                transformBox: 'view-box',
                transformOrigin: centre ? `${centre.x}px ${centre.y}px` : undefined,
              }}
            >
              <path d={paths.gap} fill="none" stroke="var(--color-bg-canvas)" strokeWidth={RING_GAP} />
              <path data-testid="tour-ring-edge" d={paths.edge} fill="none" stroke="var(--color-accent)" strokeWidth={RING_EDGE} />
            </g>
          )}
        </svg>,
        document.body,
      )}
      {paths && step && target && (
        <TourCallout
          key={stepKey}
          copy={copy}
          compactLine={step.compact}
          n={index + 1}
          of={count}
          primary={primary}
          action={action}
          keepTyping={sameTarget}
          also={also}
          ring={paths.ring}
          keepFree={drawn?.free}
          ringPieces={paths.pieces}
          target={target}
          stepKey={stepKey}
          reduced={reduced}
          onNext={onNext}
          onBack={onBack}
          onStop={onStop}
          onTellUs={about === null ? undefined : onTellUs}
          surfaceUp={surfaceUp}
        />
      )}
    </>
  )
}
