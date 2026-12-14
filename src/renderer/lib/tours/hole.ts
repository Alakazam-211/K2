// The tour's geometry (pure, in CSS px): the hole in the dim, the ring
// around it, and where the callout goes.
//
// The dim is one SVG path with fill-rule even-odd: the window, then the
// hole's outline. Hit testing follows the fill, so a press inside the hole
// reaches the live app and a press on the dim stops there. (An SVG <mask>
// would draw the same picture but still take every press.)
//
// The hole is the target's box plus 6 px, joined with the box of a surface
// the step opened (a menu, a dialog) while it's up. Two holes can overlap,
// and even-odd would dim the overlap again, so the outline is the union's:
// a rectilinear outline traced on the boxes' grid, with its outer corners
// shaped by the look (rounded in Glass, cut in Terminal).

export interface Box {
  left: number
  top: number
  width: number
  height: number
}

/** How the hole's outer corners are drawn. */
export type CornerShape = { kind: 'round'; r: number } | { kind: 'chamfer'; c: number }

/** The hole's padding around the target, and around an opened surface. */
export const HOLE_PAD = 6
/** The ring: a 1 px canvas gap, then a 2 px accent edge, outside the hole. */
export const RING_GAP = 1
export const RING_EDGE = 2
/** The callout sits this far off the ring's outer edge. */
export const CALLOUT_GAP = 10
/** Docked bottom centre this far up when no side has room. */
export const CALLOUT_DOCK_BOTTOM = 24
/** The callout's widest. */
export const CALLOUT_MAX_WIDTH = 320
/** Kept clear of the window's edges (as anchored menus are). */
export const CALLOUT_MARGIN = 8

export function grow(b: Box, d: number): Box {
  return { left: b.left - d, top: b.top - d, width: b.width + 2 * d, height: b.height + 2 * d }
}

/** The corner shape `d` px further out: a round corner's radius grows by
 *  d; a 45° cut grows by d(2 − √2) along each edge. */
export function growCorner(shape: CornerShape, d: number): CornerShape {
  return shape.kind === 'round'
    ? { kind: 'round', r: Math.max(0, shape.r + d) }
    : { kind: 'chamfer', c: Math.max(0, shape.c + d * (2 - Math.SQRT2)) }
}

export function boundsOf(boxes: Box[]): Box | null {
  if (boxes.length === 0) return null
  let l = Infinity
  let t = Infinity
  let r = -Infinity
  let b = -Infinity
  for (const x of boxes) {
    l = Math.min(l, x.left)
    t = Math.min(t, x.top)
    r = Math.max(r, x.left + x.width)
    b = Math.max(b, x.top + x.height)
  }
  return { left: l, top: t, width: r - l, height: b - t }
}

type Pt = [number, number]

const n = (v: number): string => String(Math.round(v * 100) / 100)

/**
 * The outline loops of the union of `boxes`, clockwise on screen (y down).
 * Traced on the grid of every box edge: each covered cell's side that
 * faces an uncovered cell is a boundary edge; edges chain into loops and
 * straight runs merge.
 */
export function unionLoops(boxes: Box[]): Pt[][] {
  const live = boxes.filter((b) => b.width > 0 && b.height > 0)
  if (live.length === 0) return []
  const xs = [...new Set(live.flatMap((b) => [b.left, b.left + b.width]))].sort((a, b) => a - b)
  const ys = [...new Set(live.flatMap((b) => [b.top, b.top + b.height]))].sort((a, b) => a - b)
  const covered = (i: number, j: number): boolean => {
    if (i < 0 || j < 0 || i >= xs.length - 1 || j >= ys.length - 1) return false
    const cx = (xs[i] + xs[i + 1]) / 2
    const cy = (ys[j] + ys[j + 1]) / 2
    return live.some((b) => cx > b.left && cx < b.left + b.width && cy > b.top && cy < b.top + b.height)
  }
  const key = (p: Pt): string => `${p[0]},${p[1]}`
  const edges = new Map<string, Pt[]>()
  const add = (from: Pt, to: Pt): void => {
    const k = key(from)
    const list = edges.get(k) ?? []
    list.push(to)
    edges.set(k, list)
  }
  for (let i = 0; i < xs.length - 1; i++) {
    for (let j = 0; j < ys.length - 1; j++) {
      if (!covered(i, j)) continue
      const x0 = xs[i]
      const x1 = xs[i + 1]
      const y0 = ys[j]
      const y1 = ys[j + 1]
      if (!covered(i, j - 1)) add([x0, y0], [x1, y0])
      if (!covered(i + 1, j)) add([x1, y0], [x1, y1])
      if (!covered(i, j + 1)) add([x1, y1], [x0, y1])
      if (!covered(i - 1, j)) add([x0, y1], [x0, y0])
    }
  }
  const loops: Pt[][] = []
  for (;;) {
    const startKey = edges.keys().next().value as string | undefined
    if (startKey === undefined) break
    const [sx, sy] = startKey.split(',').map(Number)
    const loop: Pt[] = [[sx, sy]]
    let at: Pt = [sx, sy]
    for (let guard = 0; guard < 10_000; guard++) {
      const k = key(at)
      const outs = edges.get(k)
      if (!outs || outs.length === 0) break
      const next = outs.shift() as Pt
      if (outs.length === 0) edges.delete(k)
      if (next[0] === sx && next[1] === sy) break
      loop.push(next)
      at = next
    }
    loops.push(mergeStraight(loop))
  }
  return loops.filter((l) => l.length >= 4)
}

function mergeStraight(loop: Pt[]): Pt[] {
  const out: Pt[] = []
  const len = loop.length
  for (let i = 0; i < len; i++) {
    const p = loop[(i - 1 + len) % len]
    const c = loop[i]
    const q = loop[(i + 1) % len]
    const cross = (c[0] - p[0]) * (q[1] - c[1]) - (c[1] - p[1]) * (q[0] - c[0])
    if (cross !== 0) out.push(c)
  }
  return out
}

/** One loop as an SVG path, its outer (convex) corners shaped; inner
 *  corners stay square. Each corner's size is held to half its edges. */
export function loopPath(loop: Pt[], shape: CornerShape): string {
  const len = loop.length
  const size = shape.kind === 'round' ? shape.r : shape.c
  const parts: string[] = []
  for (let i = 0; i < len; i++) {
    const p = loop[(i - 1 + len) % len]
    const c = loop[i]
    const q = loop[(i + 1) % len]
    const inLen = Math.hypot(c[0] - p[0], c[1] - p[1])
    const outLen = Math.hypot(q[0] - c[0], q[1] - c[1])
    const cross = (c[0] - p[0]) * (q[1] - c[1]) - (c[1] - p[1]) * (q[0] - c[0])
    const convex = cross > 0
    const s = convex ? Math.max(0, Math.min(size, inLen / 2, outLen / 2)) : 0
    const a: Pt = [c[0] - ((c[0] - p[0]) / inLen) * s, c[1] - ((c[1] - p[1]) / inLen) * s]
    const b: Pt = [c[0] + ((q[0] - c[0]) / outLen) * s, c[1] + ((q[1] - c[1]) / outLen) * s]
    parts.push(`${i === 0 ? 'M' : 'L'}${n(a[0])} ${n(a[1])}`)
    if (s > 0) {
      parts.push(shape.kind === 'round' ? `A${n(s)} ${n(s)} 0 0 1 ${n(b[0])} ${n(b[1])}` : `L${n(b[0])} ${n(b[1])}`)
    }
  }
  return `${parts.join('')}Z`
}

/** The outline of the union of `boxes` as one SVG path. */
export function outlinePath(boxes: Box[], shape: CornerShape): string {
  return unionLoops(boxes)
    .map((l) => loopPath(l, shape))
    .join('')
}

/** The dim: the whole window with the hole cut out (fill-rule even-odd). */
export function dimPath(viewport: { width: number; height: number }, hole: Box[], shape: CornerShape): string {
  const outer = `M0 0H${n(viewport.width)}V${n(viewport.height)}H0Z`
  return hole.length ? `${outer}${outlinePath(hole, shape)}` : outer
}

/** The hole's boxes: the target plus the pad, and the opened surface plus
 *  the pad while it's up. */
export function holeBoxes(target: Box, opened: Box | null): Box[] {
  const out = [grow(target, HOLE_PAD)]
  if (opened && opened.width > 0 && opened.height > 0) out.push(grow(opened, HOLE_PAD))
  return out
}

/** How far outside the hole the ring reaches: its gap and its edge. */
export const RING_OUTSET = RING_GAP + RING_EDGE

/**
 * A hole box pulled in from any window edge it would cross, so the whole
 * ring (gap and edge) outside it stays inside the window. Only the side
 * that crosses pulls in; there the ring hugs the target (or overlaps its
 * outer pixels when the target itself meets the edge). Empty when nothing
 * of it is on screen.
 */
export function clampHole(b: Box, viewport: { width: number; height: number }): Box {
  const e = RING_OUTSET
  const l = Math.max(b.left, e)
  const t = Math.max(b.top, e)
  const r = Math.min(b.left + b.width, viewport.width - e)
  const btm = Math.min(b.top + b.height, viewport.height - e)
  return { left: l, top: t, width: Math.max(0, r - l), height: Math.max(0, btm - t) }
}

/** The look's corner for a target, from what the look draws.
 *  - Terminal: a cut of `--chamfer-control`, or `--chamfer-surface` on a
 *    panel (an element marked `data-k2-chamfer="surface"`, or one taller
 *    than a control row).
 *  - Glass (and anything else): the target's own radius plus the pad. A
 *    pill stays a pill; a square target takes `--radius-selector` (at most
 *    `SQUARE_MAX_RADIUS`) plus the pad. */
export function cornerFor(args: {
  look: 'terminal' | 'glass'
  target: Box
  targetRadius: number
  targetChamfer: string | null
  tokens: { chamferControl: number; chamferSurface: number; radiusSelector: number }
}): CornerShape {
  const { look, target, targetRadius, targetChamfer, tokens } = args
  if (look === 'terminal') {
    const panel = targetChamfer === 'surface' || target.height > PANEL_MIN_HEIGHT
    return { kind: 'chamfer', c: panel ? tokens.chamferSurface : tokens.chamferControl }
  }
  const pill = targetRadius > 0 && targetRadius >= Math.min(target.width, target.height) / 2 - 0.5
  if (pill) return { kind: 'round', r: (Math.min(target.width, target.height) + 2 * HOLE_PAD) / 2 }
  const r = targetRadius > 0 ? targetRadius : Math.min(tokens.radiusSelector, SQUARE_MAX_RADIUS)
  return { kind: 'round', r: r + HOLE_PAD }
}

/** The most a square target's hole is rounded, before the pad: some looks set
 *  `--radius-selector` to a pill's 9999px, which would round a whole panel. */
export const SQUARE_MAX_RADIUS = 16

/** Taller than this is a panel, not a control (Terminal's cut). */
export const PANEL_MIN_HEIGHT = 48

export type CalloutSide = 'down' | 'up' | 'right' | 'left' | 'dock'

/** Where the callout goes, and (only when it had to shrink to fit beside
 *  the ring) the width and height it is held to. */
export interface CalloutPlacement {
  left: number
  top: number
  side: CalloutSide
  /** Narrower than its own width, to fit the free band it docks in. */
  width?: number
}

export interface CalloutPlaceOptions {
  /** Boxes the callout must leave clear as well as the ring (the top bar:
   *  later steps point at it). */
  keepClear?: Box[]
  /** The callout's height when held to `width` (its text wraps more).
   *  Without it, the height is scaled from its own size. */
  heightAt?: (width: number) => number
}

/** The narrowest a callout gets beside the ring (K2 Design's floor): a
 *  band narrower than this (after the 10 px gap) is no place for it. */
export const CALLOUT_MIN_WIDTH = 200
/** A ring taller than this share of the window is a tall panel: the
 *  callout tries beside it before above and below. */
export const TALL_RING = 0.5
/** A ring at least this share of the window wide and tall, below the top
 *  bar (`below` px), takes the room's whole middle: the callout docks at its
 *  top, over it, clear of the sides (the Get started list is where people
 *  see how far they've got). At the top, not the bottom: a chat's newest
 *  message rests at the bottom, above its message box, and a terminal's
 *  newest output too; at the top it covers only older lines. */
export const BIG_RING = { width: 0.4, height: 0.85, below: 48 }
/** Docked over a big ring, this far below its top: clear of the chat's
 *  header (its view menu, picture and name). */
export const BIG_RING_DOCK_TOP = 84

function overlaps(a: Box, b: Box): boolean {
  return a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height
}

function intersect(a: Box, b: Box): Box | null {
  const l = Math.max(a.left, b.left)
  const t = Math.max(a.top, b.top)
  const r = Math.min(a.left + a.width, b.left + b.width)
  const btm = Math.min(a.top + a.height, b.top + b.height)
  return r > l && btm > t ? { left: l, top: t, width: r - l, height: btm - t } : null
}

const clampTo = (v: number, lo: number, hi: number): number => Math.max(lo, Math.min(v, Math.max(lo, hi)))

/** Whether a callout at `b` is a good place: inside the window's margin,
 *  clear of every piece of the ring and of everything kept clear. */
export function calloutSpotOk(
  b: Box,
  ring: Box | Box[],
  viewport: { width: number; height: number },
  keepClear: Box[] = [],
): boolean {
  const m = CALLOUT_MARGIN
  const pieces = Array.isArray(ring) ? ring : [ring]
  return (
    b.left >= m - 0.5 &&
    b.top >= m - 0.5 &&
    b.left + b.width <= viewport.width - m + 0.5 &&
    b.top + b.height <= viewport.height - m + 0.5 &&
    !pieces.some((c) => c.width > 0 && c.height > 0 && overlaps(b, c)) &&
    !keepClear.some((c) => c.width > 0 && c.height > 0 && overlaps(b, c))
  )
}

/**
 * Where the callout goes for a ring whose outer edge is `ring` (CSS px):
 * one box, or each piece of a ring joined from several (a button and the
 * dialog it opened), so the room between the pieces is free.
 * It never covers the ring, nor anything in `keepClear`:
 *  1. Beside the ring at its own size, 10 px off it: below, then above,
 *     then the side with more room. A tall ring (a panel, a column) tries
 *     its sides first, centred on the ring's visible part.
 *  2. Else docked in the free band outside the ring (above, below, left or
 *     right of it) that holds it at its own size, the largest such band.
 *  3. Else narrowed to the band that keeps it widest (never under
 *     CALLOUT_MIN_WIDTH), its height as it wraps.
 * When no band holds it even narrowed to the floor (the ring fills the
 * window, or leaves only slivers), it docks bottom centre, 24 px up, over
 * the ring: the look spec's last resort.
 */
export function placeCallout(
  ring: Box | Box[],
  viewport: { width: number; height: number },
  size: { width: number; height: number },
  opts: CalloutPlaceOptions = {},
): CalloutPlacement {
  const m = CALLOUT_MARGIN
  const g = CALLOUT_GAP
  const { width: vw, height: vh } = viewport
  const { width: w, height: h } = size
  const win: Box = { left: 0, top: 0, width: vw, height: vh }
  const pieces = (Array.isArray(ring) ? ring : [ring]).map((b) => intersect(b, win) ?? b).filter((b) => b.width > 0 && b.height > 0)
  const r = boundsOf(pieces) ?? (Array.isArray(ring) ? (boundsOf(ring) ?? win) : ring)
  const rBottom = r.top + r.height
  const rRight = r.left + r.width
  const clear = (opts.keepClear ?? []).filter((b) => b.width > 0 && b.height > 0)
  const heightAt = (width: number): number =>
    width >= w ? h : Math.ceil(opts.heightAt ? opts.heightAt(width) : (h * w) / Math.max(1, width))

  const fits = (b: Box): boolean => calloutSpotOk(b, pieces, viewport, clear)
  /** The spot, or the spot slid down past a kept-clear box it meets. */
  const settle = (b: Box): Box | null => {
    if (fits(b)) return b
    for (const c of clear) {
      if (!overlaps(b, c)) continue
      const moved = { ...b, top: c.top + c.height + m }
      if (fits(moved)) return moved
    }
    return null
  }

  // 0. A ring over the room's whole middle: docked over it, at its top;
  // else just under something it must leave in view (a short chat's newest
  // message); else at its bottom. Never over what it must leave in view.
  if (r.top >= BIG_RING.below && r.width >= vw * BIG_RING.width && r.height >= vh * BIG_RING.height) {
    const left = clampTo(r.left + r.width / 2 - w / 2, m, vw - m - w)
    const tops = [
      r.top + BIG_RING_DOCK_TOP,
      ...clear.filter((c) => c.top >= r.top).sort((a, b) => a.top - b.top).map((c) => c.top + c.height + g),
      rBottom - CALLOUT_DOCK_BOTTOM - h,
    ]
    for (const t of tops) {
      const spot = { left, top: clampTo(t, m, vh - m - h), width: w, height: h }
      const inRing = spot.top >= r.top && spot.top + h <= rBottom
      if (inRing && !clear.some((c) => overlaps(spot, c))) return { left, top: spot.top, side: 'dock' }
    }
  }

  // 1. Beside the ring.
  const cx = clampTo(r.left + r.width / 2 - w / 2, m, vw - m - w)
  const midY = clampTo(r.top + r.height / 2 - h / 2, m, vh - m - h)
  const spots: Record<'down' | 'up' | 'right' | 'left', Box> = {
    down: { left: cx, top: rBottom + g, width: w, height: h },
    up: { left: cx, top: r.top - g - h, width: w, height: h },
    right: { left: rRight + g, top: midY, width: w, height: h },
    left: { left: r.left - g - w, top: midY, width: w, height: h },
  }
  const sides: ('right' | 'left')[] = vw - rRight >= r.left ? ['right', 'left'] : ['left', 'right']
  const order = r.height > vh * TALL_RING ? [...sides, 'down' as const, 'up' as const] : ['down' as const, 'up' as const, ...sides]
  for (const side of order) {
    const at = settle(spots[side])
    if (at) return { left: at.left, top: at.top, side }
  }

  // 2–4. The free bands outside each piece of the ring, each cut back from
  // the other pieces and from what it must leave clear.
  type Band = Box & { side: 'down' | 'up' | 'right' | 'left' }
  const area = (b: Box): number => b.width * b.height
  /** What's left of `b` beside `c`: the largest of its four sides. */
  const cutBack = (b: Band, c: Box): Band | null => {
    const parts: Box[] = [
      { left: b.left, top: b.top, width: b.width, height: c.top - m - b.top },
      { left: b.left, top: c.top + c.height + m, width: b.width, height: b.top + b.height - (c.top + c.height + m) },
      { left: b.left, top: b.top, width: c.left - m - b.left, height: b.height },
      { left: c.left + c.width + m, top: b.top, width: b.left + b.width - (c.left + c.width + m), height: b.height },
    ].filter((x) => x.width > 0 && x.height > 0)
    const best = parts.sort((x, y) => area(y) - area(x))[0]
    return best ? { ...b, ...best } : null
  }
  const bands: Band[] = []
  for (const p of pieces) {
    const pB = p.top + p.height
    const pR = p.left + p.width
    const raw: Band[] = [
      { side: 'up', left: m, top: m, width: vw - 2 * m, height: p.top - g - m },
      { side: 'down', left: m, top: pB + g, width: vw - 2 * m, height: vh - m - (pB + g) },
      { side: 'left', left: m, top: m, width: p.left - g - m, height: vh - 2 * m },
      { side: 'right', left: pR + g, top: m, width: vw - m - (pR + g), height: vh - 2 * m },
    ]
    for (const b0 of raw) {
      let b: Band | null = b0.width > 0 && b0.height > 0 ? b0 : null
      for (const c of [...pieces.filter((x) => x !== p).map((x) => grow(x, g - m)), ...clear]) {
        if (b && overlaps(b, c)) b = cutBack(b, c)
      }
      if (b) bands.push(b)
    }
  }
  /** The callout of `cw` × `ch` in band `b` (free of the ring, so any spot
   *  in it is clear), as near the ring's centre as the band allows: it
   *  hugs the ring's side and is centred on the ring along it. */
  const inBand = (b: Band, cw: number, ch: number): CalloutPlacement => {
    const left = clampTo(r.left + r.width / 2 - cw / 2, b.left, b.left + b.width - cw)
    const top = clampTo(r.top + r.height / 2 - ch / 2, b.top, b.top + b.height - ch)
    const side: CalloutSide =
      top >= rBottom ? 'down' : top + ch <= r.top ? 'up' : left + cw <= r.left ? 'left' : left >= rRight ? 'right' : b.side
    return { left, top, side }
  }
  // 2. At its own size, in the largest band that holds it.
  const whole = bands.filter((b) => b.width >= w && b.height >= h).sort((a, b) => area(b) - area(a))[0]
  if (whole) return inBand(whole, w, h)
  // 3. Narrowed, as wide as a band lets it be.
  let best: { band: Band; width: number; height: number } | null = null
  for (const b of bands) {
    const cw = Math.min(w, b.width)
    if (cw < CALLOUT_MIN_WIDTH) continue
    const ch = heightAt(cw)
    if (ch > b.height) continue
    if (!best || cw > best.width) best = { band: b, width: cw, height: ch }
  }
  if (best) return { ...inBand(best.band, best.width, best.height), ...(best.width < w ? { width: best.width } : {}) }
  return {
    left: Math.max(m, (vw - w) / 2),
    top: Math.max(m, vh - CALLOUT_DOCK_BOTTOM - h),
    side: 'dock',
  }
}

/**
 * Where the one-line bar goes while the step's own surface is open (K2
 * Design's look spec, 12-03). `ring` is each piece of the ring (the
 * target's, the surface's), and `size` the bar's own size:
 *  a. the band below the ring, when it holds the bar plus the 10 px gap;
 *  b. else beside the surface, when a side band holds it at its own width;
 *  c. else bottom centre, 24 px up, over the surface's bottom edge: the one
 *     place the callout covers the ring, and only as this bar (`dock`).
 * Never in the top bar (`keepClear`).
 */
export function placeCompactBar(
  ring: Box | Box[],
  viewport: { width: number; height: number },
  size: { width: number; height: number },
  opts: { keepClear?: Box[] } = {},
): CalloutPlacement {
  const m = CALLOUT_MARGIN
  const g = CALLOUT_GAP
  const { width: vw, height: vh } = viewport
  const { width: w, height: h } = size
  const win: Box = { left: 0, top: 0, width: vw, height: vh }
  const pieces = (Array.isArray(ring) ? ring : [ring]).map((b) => intersect(b, win) ?? b).filter((b) => b.width > 0 && b.height > 0)
  const r = boundsOf(pieces) ?? (Array.isArray(ring) ? (boundsOf(ring) ?? win) : ring)
  const clear = (opts.keepClear ?? []).filter((b) => b.width > 0 && b.height > 0)
  const ok = (b: Box): boolean => calloutSpotOk(b, pieces, viewport, clear)
  // a. Below the ring.
  const below: Box = { left: clampTo(r.left + r.width / 2 - w / 2, m, vw - m - w), top: r.top + r.height + g, width: w, height: h }
  if (ok(below)) return { left: below.left, top: below.top, side: 'down' }
  // b. Beside the surface (the last piece: what the step opened), centred
  // on it, below anything kept clear; the side with more room first.
  const surface = pieces[pieces.length - 1] ?? r
  const midY = clampTo(surface.top + surface.height / 2 - h / 2, m, vh - m - h)
  const sides: ('right' | 'left')[] = vw - (r.left + r.width) >= r.left ? ['right', 'left'] : ['left', 'right']
  for (const side of sides) {
    const left = side === 'right' ? r.left + r.width + g : r.left - g - w
    const spot: Box = { left, top: midY, width: w, height: h }
    if (ok(spot)) return { left, top: midY, side }
    for (const c of clear) {
      const moved = { ...spot, top: c.top + c.height + m }
      if (overlaps(spot, c) && ok(moved)) return { left, top: moved.top, side }
    }
  }
  // c. Bottom centre, over the surface's bottom edge.
  return { left: Math.max(m, (vw - w) / 2), top: Math.max(m, vh - CALLOUT_DOCK_BOTTOM - h), side: 'dock' }
}

/** A CSS easing (`linear`, `ease-out`, `cubic-bezier(…)`) as a function of
 *  t in [0, 1], for the ring's glide (drawn frame by frame). */
export function easingFn(css: string): (t: number) => number {
  const s = css.trim()
  if (s === 'linear') return (t) => t
  const named: Record<string, [number, number, number, number]> = {
    ease: [0.25, 0.1, 0.25, 1],
    'ease-in': [0.42, 0, 1, 1],
    'ease-out': [0, 0, 0.58, 1],
    'ease-in-out': [0.42, 0, 0.58, 1],
  }
  const m = /^cubic-bezier\(\s*([-\d.]+)\s*,\s*([-\d.]+)\s*,\s*([-\d.]+)\s*,\s*([-\d.]+)\s*\)$/.exec(s)
  const pts = m ? (m.slice(1).map(Number) as [number, number, number, number]) : (named[s] ?? named['ease-out'])
  const [x1, y1, x2, y2] = pts
  const bez = (a: number, b: number, t: number): number => 3 * a * t * (1 - t) ** 2 + 3 * b * t ** 2 * (1 - t) + t ** 3
  return (x) => {
    if (x <= 0) return 0
    if (x >= 1) return 1
    let lo = 0
    let hi = 1
    for (let i = 0; i < 30; i++) {
      const mid = (lo + hi) / 2
      if (bez(x1, x2, mid) < x) lo = mid
      else hi = mid
    }
    return bez(y1, y2, (lo + hi) / 2)
  }
}

export function lerpBox(a: Box, b: Box, t: number): Box {
  const l = (x: number, y: number): number => x + (y - x) * t
  return { left: l(a.left, b.left), top: l(a.top, b.top), width: l(a.width, b.width), height: l(a.height, b.height) }
}
