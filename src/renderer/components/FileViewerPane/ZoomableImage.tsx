import { useLayoutEffect, useRef, useState } from 'react'
import { Button, Surface } from '@/components/ui'
import { clientToCssPx } from '@/stores/context-menu'

/** Gap kept around the image at fit, and past its edges when panning (the
 *  file pane's; a viewer may pass its own). */
const PAD = 16
const MAX_SCALE = 16
const KEY_STEP = 1.25
const WHEEL_ZOOM_RATE = 0.01
/** A mouse wheel notch (with Ctrl) is ~100; a trackpad pinch tick is under 20. */
const WHEEL_ZOOM_MAX_DELTA = 50
const DRAG_SLOP_PX = 3
/** The default size of an image with no size of its own (some SVGs). */
const FALLBACK_NATURAL = { w: 300, h: 150 }
const READOUT_ATTR = 'data-image-zoom-readout'
/** Two taps this close in time (ms) and space (px) are a double-tap. */
const DOUBLE_TAP_MS = 300
const DOUBLE_TAP_PX = 30

interface Size {
  w: number
  h: number
}

/** `s` is image px → CSS px (1 = "100%"); `x`/`y` place its top-left corner. */
interface View {
  s: number
  x: number
  y: number
  /** Follow the pane's size: on when the view is at fit. */
  fit: boolean
}

/** How fit looks: `width` (the file pane, what it always showed) fills the
 *  width and lets a tall image run past the bottom; `contain` (a modal
 *  viewer) shows the whole image. Neither upscales. */
export type ZoomFit = 'width' | 'contain'

interface FitRule {
  fit: ZoomFit
  pad: number
}

function fitScale(nat: Size, vp: Size, f: FitRule): number {
  const byWidth = Math.min(1, Math.max(1, vp.w - f.pad * 2) / nat.w)
  return f.fit === 'width' ? byWidth : Math.min(byWidth, Math.max(1, vp.h - f.pad * 2) / nat.h)
}

/** Zooming out stops once the whole image is on screen. */
function minScale(nat: Size, vp: Size, f: FitRule): number {
  return Math.min(fitScale(nat, vp, f), Math.max(1, vp.h - f.pad * 2) / nat.h)
}

/** Centred when it fits on this axis; otherwise its edges can't pass the pad. */
function clampAxis(offset: number, scaled: number, viewport: number, pad: number): number {
  if (scaled + pad * 2 <= viewport) return (viewport - scaled) / 2
  return Math.min(pad, Math.max(viewport - scaled - pad, offset))
}

function clampView(v: View, nat: Size, vp: Size, f: FitRule): View {
  return { ...v, x: clampAxis(v.x, nat.w * v.s, vp.w, f.pad), y: clampAxis(v.y, nat.h * v.s, vp.h, f.pad) }
}

function fitView(nat: Size, vp: Size, f: FitRule): View {
  return clampView({ s: fitScale(nat, vp, f), x: f.pad, y: f.pad, fit: true }, nat, vp, f)
}

function isPannable(v: View, nat: Size, vp: Size, f: FitRule): boolean {
  return nat.w * v.s + f.pad * 2 > vp.w || nat.h * v.s + f.pad * 2 > vp.h
}

/** Change scale keeping the image point under (px, py) where it is. */
function zoomAbout(v: View, target: number, px: number, py: number, nat: Size, vp: Size, f: FitRule): View {
  const s = Math.min(MAX_SCALE, Math.max(minScale(nat, vp, f), target))
  if (s === v.s) return v
  const ratio = s / v.s
  return clampView(
    { s, x: px - (px - v.x) * ratio, y: py - (py - v.y) * ratio, fit: s === fitScale(nat, vp, f) },
    nat,
    vp,
    f,
  )
}

function wheelPx(delta: number, deltaMode: number, pagePx: number): number {
  if (deltaMode === 1) return delta * 16
  if (deltaMode === 2) return delta * pagePx
  return delta
}

function inReadout(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest(`[${READOUT_ATTR}]`) !== null
}

interface ZoomableImageProps {
  src: string
  alt: string
  onError: () => void
  /** How fit looks (default `width`, the file pane's). */
  fit?: ZoomFit
  /** The gap at fit and past the edges (default 16). */
  pad?: number
  /** Touch: a two-finger pinch zooms about the fingers, a double-tap toggles
   *  fit and 100%, and the page's own touch gestures stop on the viewer (the
   *  web and phone clients). Off by default (the file pane). */
  touch?: boolean
  /** Cmd + wheel zooms as Ctrl + wheel does (a modal viewer, where nothing
   *  else wants it). Off by default (the file pane). */
  cmdWheel?: boolean
  /** The viewer's accessible name (default "Image viewer"). */
  label?: string
  /** Extra attributes on the <img> (data-* markers). */
  imgAttrs?: Record<string, string | undefined>
  /** Classes for the viewport's background (default: the pane's). */
  className?: string
  /** Told when the view leaves fit (true) and comes back to it (false). */
  onZoomedChange?: (zoomed: boolean) => void
}

/**
 * Pinch, pan and keyboard zoom for one loaded image. View state lives here
 * only, so it lasts while the tab is parked (display:none) and is gone with
 * the tab; never sent to the daemon. The file pane's viewer, and the Thread
 * image viewer's (`fit="contain"`, `touch`).
 *
 * The <img> keeps its natural size in layout and is only scaled by a 2D
 * transform, with no compositor layer. The browser draws it from the full
 * bitmap at every zoom, so Retina and huge images stay sharp.
 */
export function ZoomableImage({
  src,
  alt,
  onError,
  fit = 'width',
  pad = PAD,
  touch = false,
  cmdWheel = false,
  label = 'Image viewer',
  imgAttrs,
  className = 'bg-[var(--color-bg)]',
  onZoomedChange,
}: ZoomableImageProps): React.JSX.Element {
  const viewportRef = useRef<HTMLDivElement>(null)
  // Fixed for the life of the viewer (the native listeners read them).
  const frame = useRef<FitRule>({ fit, pad }).current
  const touchOn = useRef(touch).current
  const cmdWheelOn = useRef(cmdWheel).current
  const onZoomedRef = useRef(onZoomedChange)
  onZoomedRef.current = onZoomedChange
  const zoomedRef = useRef(false)
  // Refs for the native listeners, state for painting.
  const natRef = useRef<Size | null>(null)
  const vpRef = useRef<Size | null>(null)
  const viewRef = useRef<View | null>(null)
  const [natural, setNatural] = useState<Size | null>(null)
  const [view, setView] = useState<View | null>(null)
  const [dragging, setDragging] = useState(false)

  function apply(next: View): void {
    viewRef.current = next
    setView(next)
    if (zoomedRef.current !== !next.fit) {
      zoomedRef.current = !next.fit
      onZoomedRef.current?.(!next.fit)
    }
  }

  function reset(): void {
    if (natRef.current && vpRef.current) apply(fitView(natRef.current, vpRef.current, frame))
  }

  useLayoutEffect(() => {
    const el = viewportRef.current
    if (!el) return

    const measure = (): void => {
      const w = el.clientWidth
      const h = el.clientHeight
      // display:none while the tab is parked: keep the view as it was.
      if (w === 0 || h === 0) return
      if (vpRef.current?.w === w && vpRef.current.h === h) return
      const vp = { w, h }
      vpRef.current = vp
      const nat = natRef.current
      const v = viewRef.current
      if (!nat) return
      if (!v || v.fit) {
        apply(fitView(nat, vp, frame))
      } else {
        apply(clampView({ ...v, s: Math.max(minScale(nat, vp, frame), v.s) }, nat, vp, frame))
      }
    }
    measure()
    // Old engines and jsdom have none: measured once.
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure)
    observer?.observe(el)

    const localPoint = (clientX: number, clientY: number): { x: number; y: number } => {
      const r = el.getBoundingClientRect()
      return { x: clientToCssPx(clientX - r.left), y: clientToCssPx(clientY - r.top) }
    }
    const zoomTo = (target: (v: View) => number, px: number, py: number): void => {
      const v = viewRef.current
      const nat = natRef.current
      const vp = vpRef.current
      if (v && nat && vp) apply(zoomAbout(v, target(v), px, py, nat, vp, frame))
    }
    const zoomAtCentre = (factor: number): void => {
      const vp = vpRef.current
      if (vp) zoomTo((v) => v.s * factor, vp.w / 2, vp.h / 2)
    }
    const panBy = (dx: number, dy: number): void => {
      const v = viewRef.current
      const nat = natRef.current
      const vp = vpRef.current
      if (v && nat && vp) apply(clampView({ ...v, x: v.x + dx, y: v.y + dy }, nat, vp, frame))
    }
    const canPan = (): boolean => {
      const v = viewRef.current
      const nat = natRef.current
      const vp = vpRef.current
      return !!v && !!nat && !!vp && isPannable(v, nat, vp, frame)
    }
    /** Fit → 100% about the point; anything else → fit. */
    const toggleAt = (clientX: number, clientY: number): void => {
      const v = viewRef.current
      if (!v) return
      if (!v.fit) {
        reset()
        return
      }
      const p = localPoint(clientX, clientY)
      zoomTo(() => 1, p.x, p.y)
    }

    // Trackpad pinch: Chromium and WebKitGTK send ctrl+wheel, WKWebView sends
    // gesture events. A real Ctrl+wheel lands here too.
    let gesturing = false
    const onWheel = (e: WheelEvent): void => {
      if (e.ctrlKey || (cmdWheelOn && e.metaKey)) {
        e.preventDefault()
        if (gesturing) return
        const raw = wheelPx(e.deltaY, e.deltaMode, el.clientHeight)
        const delta = Math.min(WHEEL_ZOOM_MAX_DELTA, Math.max(-WHEEL_ZOOM_MAX_DELTA, raw))
        const p = localPoint(e.clientX, e.clientY)
        zoomTo((v) => v.s * Math.exp(-delta * WHEEL_ZOOM_RATE), p.x, p.y)
        return
      }
      if (!canPan()) return
      e.preventDefault()
      panBy(
        -clientToCssPx(wheelPx(e.deltaX, e.deltaMode, el.clientWidth)),
        -clientToCssPx(wheelPx(e.deltaY, e.deltaMode, el.clientHeight)),
      )
    }

    type GestureLike = Event & { scale?: number; clientX?: number; clientY?: number }
    let lastScale = 1
    const onGestureStart = (e: Event): void => {
      e.preventDefault()
      gesturing = true
      lastScale = 1
    }
    const onGestureChange = (e: Event): void => {
      e.preventDefault()
      const g = e as GestureLike
      if (typeof g.scale !== 'number' || g.scale <= 0) return
      const factor = g.scale / lastScale
      lastScale = g.scale
      if (typeof g.clientX === 'number' && typeof g.clientY === 'number') {
        const p = localPoint(g.clientX, g.clientY)
        zoomTo((v) => v.s * factor, p.x, p.y)
      } else {
        zoomAtCentre(factor)
      }
    }
    const onGestureEnd = (e: Event): void => {
      e.preventDefault()
      gesturing = false
    }

    // Touch (when on): the fingers down, a two-finger pinch, the last tap.
    const fingers = new Map<number, { x: number; y: number }>()
    let pinch: { dist: number; mid: { x: number; y: number } } | null = null
    let tap: { id: number; x: number; y: number; moved: boolean } | null = null
    let lastTap: { t: number; x: number; y: number } | null = null
    let tappedAt = -Infinity
    const isFinger = (e: PointerEvent): boolean => touchOn && e.pointerType === 'touch'
    const spread = (): { dist: number; mid: { x: number; y: number } } => {
      const [a, b] = Array.from(fingers.values())
      return { dist: Math.hypot(b.x - a.x, b.y - a.y), mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } }
    }

    // Only while there's something to pan, so the image can still be dragged
    // out at fit as before.
    let drag: { id: number; x: number; y: number; moved: boolean } | null = null
    const endDrag = (): void => {
      drag = null
      setDragging(false)
    }

    const fingerDown = (e: PointerEvent): void => {
      fingers.set(e.pointerId, { x: e.clientX, y: e.clientY })
      tap = fingers.size === 1 ? { id: e.pointerId, x: e.clientX, y: e.clientY, moved: false } : null
      if (fingers.size === 2) {
        // A second finger: the one-finger drag becomes a pinch.
        if (drag) endDrag()
        pinch = spread()
      }
    }
    const fingerMove = (e: PointerEvent): void => {
      const at = fingers.get(e.pointerId)
      if (!at) return
      at.x = e.clientX
      at.y = e.clientY
      if (tap && tap.id === e.pointerId && Math.abs(e.clientX - tap.x) + Math.abs(e.clientY - tap.y) >= DRAG_SLOP_PX) {
        tap.moved = true
      }
      if (!pinch || fingers.size < 2) return
      const before = pinch
      const next = spread()
      pinch = next
      // WebKit on iOS also sends gesture events for a touch pinch: those zoom.
      if (gesturing || before.dist <= 0 || next.dist <= 0) return
      const p = localPoint(next.mid.x, next.mid.y)
      zoomTo((v) => v.s * (next.dist / before.dist), p.x, p.y)
      panBy(clientToCssPx(next.mid.x - before.mid.x), clientToCssPx(next.mid.y - before.mid.y))
    }
    const fingerUp = (e: PointerEvent): void => {
      if (!fingers.delete(e.pointerId)) return
      if (fingers.size < 2) pinch = null
      const t = tap
      if (!t || t.id !== e.pointerId) return
      tap = null
      if (t.moved || e.type === 'pointercancel') {
        lastTap = null
        return
      }
      const now = Date.now()
      if (
        lastTap &&
        now - lastTap.t <= DOUBLE_TAP_MS &&
        Math.abs(e.clientX - lastTap.x) + Math.abs(e.clientY - lastTap.y) <= DOUBLE_TAP_PX
      ) {
        lastTap = null
        tappedAt = now
        toggleAt(e.clientX, e.clientY)
        return
      }
      lastTap = { t: now, x: e.clientX, y: e.clientY }
    }

    const onPointerDown = (e: PointerEvent): void => {
      if (inReadout(e.target)) return
      if (isFinger(e)) {
        fingerDown(e)
        if (fingers.size > 1) return
      }
      if (drag || e.button !== 0 || !canPan()) return
      drag = { id: e.pointerId, x: e.clientX, y: e.clientY, moved: false }
      try {
        el.setPointerCapture(e.pointerId)
      } catch {
        // Synthetic events (tests) have no active pointer to capture.
      }
    }
    const onPointerMove = (e: PointerEvent): void => {
      if (isFinger(e)) fingerMove(e)
      if (!drag || e.pointerId !== drag.id) return
      const dx = e.clientX - drag.x
      const dy = e.clientY - drag.y
      if (!drag.moved && Math.abs(dx) + Math.abs(dy) < DRAG_SLOP_PX) return
      if (!drag.moved) setDragging(true)
      drag.moved = true
      panBy(clientToCssPx(dx), clientToCssPx(dy))
      drag.x = e.clientX
      drag.y = e.clientY
    }
    const onPointerUp = (e: PointerEvent): void => {
      if (isFinger(e)) fingerUp(e)
      if (!drag || e.pointerId !== drag.id) return
      endDrag()
    }

    const onDoubleClick = (e: MouseEvent): void => {
      if (inReadout(e.target)) return
      // A double-tap already toggled: this is the browser's echo of it.
      if (Date.now() - tappedAt < 500) return
      toggleAt(e.clientX, e.clientY)
    }

    // On the viewport, not the window: it only runs while focus is inside
    // this viewer, and stopping it here keeps App's Cmd+=/-/0 (whole-window
    // zoom, a bubble listener on window) from firing as well.
    const onKeyDown = (e: KeyboardEvent): void => {
      if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return
      const zoomIn = e.key === '=' || e.key === '+' || e.code === 'Equal'
      const zoomOut = e.key === '-' || e.code === 'Minus'
      const fit = e.key === '0' || e.code === 'Digit0'
      if (!zoomIn && !zoomOut && !fit) return
      e.preventDefault()
      e.stopPropagation()
      if (fit) reset()
      else zoomAtCentre(zoomIn ? KEY_STEP : 1 / KEY_STEP)
    }

    el.addEventListener('wheel', onWheel, { passive: false })
    el.addEventListener('gesturestart', onGestureStart, { passive: false })
    el.addEventListener('gesturechange', onGestureChange, { passive: false })
    el.addEventListener('gestureend', onGestureEnd, { passive: false })
    el.addEventListener('pointerdown', onPointerDown)
    el.addEventListener('pointermove', onPointerMove)
    el.addEventListener('pointerup', onPointerUp)
    el.addEventListener('pointercancel', onPointerUp)
    el.addEventListener('dblclick', onDoubleClick)
    el.addEventListener('keydown', onKeyDown)
    return () => {
      observer?.disconnect()
      el.removeEventListener('wheel', onWheel)
      el.removeEventListener('gesturestart', onGestureStart)
      el.removeEventListener('gesturechange', onGestureChange)
      el.removeEventListener('gestureend', onGestureEnd)
      el.removeEventListener('pointerdown', onPointerDown)
      el.removeEventListener('pointermove', onPointerMove)
      el.removeEventListener('pointerup', onPointerUp)
      el.removeEventListener('pointercancel', onPointerUp)
      el.removeEventListener('dblclick', onDoubleClick)
      el.removeEventListener('keydown', onKeyDown)
    }
    // Everything it touches is a ref or a state setter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  function handleLoad(e: React.SyntheticEvent<HTMLImageElement>): void {
    const img = e.currentTarget
    const nat =
      img.naturalWidth > 0 && img.naturalHeight > 0
        ? { w: img.naturalWidth, h: img.naturalHeight }
        : FALLBACK_NATURAL
    const was = natRef.current
    const v = viewRef.current
    natRef.current = nat
    setNatural(nat)
    // No size yet if the tab is parked: measure() fits it when it's shown.
    const vp = vpRef.current
    if (!vp) return
    if (was && v && !v.fit) {
      // A sharper copy of the same picture took its place (a thumbnail's
      // whole image): the zoom stays where it was.
      apply(clampView({ ...v, s: Math.max(minScale(nat, vp, frame), (v.s * was.w) / nat.w) }, nat, vp, frame))
    } else {
      apply(fitView(nat, vp, frame))
    }
  }

  const pannable = !!view && !!natural && !!vpRef.current && isPannable(view, natural, vpRef.current, frame)
  const imageStyle: React.CSSProperties =
    view && natural
      ? {
          position: 'absolute',
          left: 0,
          top: 0,
          width: natural.w,
          height: natural.h,
          maxWidth: 'none',
          maxHeight: 'none',
          objectFit: 'contain',
          transformOrigin: '0 0',
          // Whole pixels: a half-pixel offset softens the image at 100%.
          transform: `translate(${Math.round(view.x)}px, ${Math.round(view.y)}px) scale(${view.s})`,
        }
      : { position: 'absolute', visibility: 'hidden' }

  return (
    <div
      ref={viewportRef}
      data-testid="image-zoom-viewport"
      data-k2-keeps-focus=""
      tabIndex={0}
      role="group"
      aria-label={label}
      className={`relative h-full w-full overflow-hidden select-none ${className} outline-none focus-visible:outline focus-visible:outline-1 focus-visible:-outline-offset-1 focus-visible:outline-[var(--color-accent-text)]`}
      style={{
        cursor: pannable ? (dragging ? 'grabbing' : 'grab') : undefined,
        // The page never pinch-zooms or scrolls under a touch viewer.
        ...(touch ? { touchAction: 'none' } : {}),
      }}
    >
      <img
        {...imgAttrs}
        src={src}
        alt={alt}
        style={imageStyle}
        draggable={pannable ? false : undefined}
        onLoad={handleLoad}
        onError={onError}
      />
      {view && (
        <Surface
          {...{ [READOUT_ATTR]: '' }}
          role2="elevated"
          className="absolute bottom-2 right-2 flex items-center gap-2 pl-2 pr-1 py-1 text-[10px] font-mono text-[var(--color-text-secondary)]"
          style={{ cursor: 'default' }}
        >
          <span data-testid="image-zoom-percent">{Math.round(view.s * 100)}%</span>
          <Button size="sm" disabled={view.fit} title="Reset to fit" onClick={reset}>
            Reset
          </Button>
        </Surface>
      )}
    </div>
  )
}
