// The Home | Server bar's glass, merged (TopBarMerge.tsx draws it; the
// engine is top-bar-merge-engine.ts, the geometry SessionView/floatMerge.ts).
//
// Glass: one frosted layer under the bar's glass pieces, left and right
// (the server picker, the page tabs, the people bubble, the right cluster),
// instead of a blur each. The pieces drop their own glass while it's drawn.
// The tabs melt into their neighbours in Server, with a slight neck each:
// the picker before them and the people after them, so the three read as
// one server's controls. Every other pair keeps its own outline (a plain
// union) and only shares the layer. The toggle's cards keep their own glass:
// they overlap on purpose, and melting them would blur the stack into one.
//
// Terminal: the picker, the tabs and the people join into one segmented bar
// (one chamfered outline, one hairline between neighbours). Nothing else
// changes.

import { boxGap, type Box } from '@/components/SessionView/floatMerge'
import { shown, type MergePiece, type MergePieces } from '@/components/ui/merged-glass-engine'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'

/** The bar's own blend (the Thread keeps MERGE_K), live: theme tokens on
 *  the bar's style (styles/glass and styles/terminal overrides.css), so an
 *  agent or a person in the inspector can tune them without a rebuild.
 *  These are the fallbacks where a token is missing.
 *
 *  - --bar-merge-k: pieces closer than this melt (Glass) or join
 *    (Terminal): the range.
 *  - --bar-merge-gap: the gap between the page tabs and the bubble beside
 *    them (the picker before, the people after), set in CSS.
 *  - --bar-merge-amount (0 to 1): how much glass the neck carries, at the
 *    same range (barNeckDepth). At 0.73 the neck is about two fifths of the
 *    pills' height at its narrowest; 1 is the full blend (about half). */
export const BAR_MERGE_K = 30
export const BAR_MERGE_GAP = 12
export const BAR_MERGE_AMOUNT = 0.73
/** Dev builds only: `localStorage['k2.bar.merge'] = 'thinner'` (read once at
 *  load) draws thinner necks still, about a tenth of the pills' height,
 *  for a side-by-side look. */
export const BAR_MERGE_PRESET_KEY = 'k2.bar.merge'
export const BAR_MERGE_THINNER = 0.18

/** The amount a dev preset sets, or null (any other value, or production). */
export function barMergePreset(dev: boolean, stored: string | null): number | null {
  return dev && stored === 'thinner' ? BAR_MERGE_THINNER : null
}
const PRESET: number | null = (() => {
  if (!import.meta.env.DEV) return null
  try {
    return barMergePreset(true, localStorage.getItem(BAR_MERGE_PRESET_KEY))
  } catch {
    return null
  }
})()
export const BAR_MERGE_K_VAR = '--bar-merge-k'
export const BAR_MERGE_GAP_VAR = '--bar-merge-gap'
export const BAR_MERGE_AMOUNT_VAR = '--bar-merge-amount'

function token(el: Element, name: string, fallback: number, ok: (v: number) => boolean): number {
  const v = parseFloat(getComputedStyle(el).getPropertyValue(name))
  return Number.isFinite(v) && ok(v) ? v : fallback
}

/** The bar's blend now, from its tokens (the layer inherits them). */
export function barBlend(el: Element): { k: number; gap: number; amount: number } {
  return {
    k: token(el, BAR_MERGE_K_VAR, BAR_MERGE_K, (v) => v > 0),
    gap: token(el, BAR_MERGE_GAP_VAR, BAR_MERGE_GAP, (v) => v >= 0),
    amount: PRESET ?? Math.min(1, token(el, BAR_MERGE_AMOUNT_VAR, BAR_MERGE_AMOUNT, (v) => v >= 0)),
  }
}

/**
 * The neck's depth (floatMerge's sminDepth) for an amount. Two pills `gap`
 * apart join only where the neck pulls out more than gap / 2, so the depth
 * runs from just that (amount 0: they touch) to smin's own k / 4 (amount 1:
 * the full blend), on the amount's square so the low end is fine-grained.
 * The range (k) never changes: the neck starts where it always did, it only
 * carries less glass. The engine passes the gap it measures, so a thin neck
 * never splits on a fraction of a pixel.
 */
export function barNeckDepth(k: number, gap: number, amount: number): number {
  const full = k / 4
  const lo = Math.min(gap / 2, full)
  const a = Math.max(0, Math.min(1, amount))
  return lo + a * a * (full - lo)
}

/** The piece after a neck: the cluster's own gap, which CSS brings down to
 *  --bar-merge-gap (top-bar-merge.css). The solid fallback (reduced
 *  transparency) keeps today's spacing. */
export const NAV_CLUSTER_GAP_VAR = '--k2-nav-cluster-gap'
export function navNeckStyle(neighbourShown: boolean): React.CSSProperties | undefined {
  if (!neighbourShown) return undefined
  return { [NAV_CLUSTER_GAP_VAR]: `${TRAFFIC_LIGHT_CLUSTER_GAP_PX}px` } as React.CSSProperties
}

/** Dev only: `window.__k2BarMerge.redraw()` redraws every bar's glass. A
 *  token changed on <html>'s own style, or in a stylesheet Vite hot-reloads,
 *  redraws by itself. */
export const BAR_MERGE_REDRAW_EVENT = 'k2-bar-merge-redraw'
if (import.meta.env.DEV && typeof window !== 'undefined') {
  ;(window as Window & { __k2BarMerge?: { redraw: () => void } }).__k2BarMerge = {
    redraw: () => window.dispatchEvent(new Event(BAR_MERGE_REDRAW_EVENT)),
  }
}

/** The bar's pieces, found in the bar. Copies the swap leaves behind
 *  (`data-nav-ghost`) never count; nor does Home's picker while its menu
 *  reveals it (`data-home-reveal`), which keeps its own glass. */
export const BAR_PICKER = '[data-server-switcher] > button[data-nav-picker]:not([data-home-reveal])'
export const BAR_GROUP = '[data-nav-group]'
export const BAR_PEOPLE = '[data-nav-people]'
export const BAR_CLUSTER = '[data-top-bar-cluster]'

export function findPiece(host: HTMLElement, sel: string): HTMLElement | null {
  for (const el of host.querySelectorAll<HTMLElement>(sel)) if (!el.closest('[data-nav-ghost]')) return el
  return null
}

type BarPieces = { picker: MergePiece | null; group: MergePiece | null; people: MergePiece | null; cluster: MergePiece | null }

/** Which pieces melt and which only share the layer (pure, for tests). The
 *  tabs are the plate: the smooth minimum joins them to each neighbour
 *  closer than k, and the rest meet with a plain min. */
export function barMergePlan(look: 'glass' | 'terminal', p: BarPieces, k = BAR_MERGE_K): MergePieces {
  const sides = [p.picker, p.people].filter((x): x is MergePiece => !!x)
  if (look === 'terminal') {
    // Only the tabs and their neighbours: one segmented bar when close.
    return p.group ? { plate: p.group, pieces: sides } : { plate: null, pieces: [] }
  }
  // The tabs melt when a neighbour is close; else every piece keeps its own
  // outline.
  const group = p.group
  const melts = !!group && sides.some((s) => boxGap(s.box, group.box) < k)
  const pieces = [p.picker, melts ? null : group, p.people, p.cluster].filter((x): x is MergePiece => !!x)
  return { plate: melts ? group : null, pieces }
}

/** One stretch of glass drawn on its own: the plate with the pieces it
 *  melts into, or a piece alone. Separate stretches never touch the same
 *  pixels' blend (plain min), so each is its own small mask, placed where
 *  its pieces are: a stretch that only moves (the right cluster in a window
 *  resize) moves its mask, with nothing redrawn. */
export type BarIsland = { plate: MergePiece | null; pieces: MergePiece[] }

export function barIslands(plan: MergePieces, k = BAR_MERGE_K): BarIsland[] {
  const plate = plan.plate
  if (!plate) return plan.pieces.map((p) => ({ plate: null, pieces: [p] }))
  const near = plan.pieces.filter((p) => boxGap(p.box, plate.box) < k)
  const rest = plan.pieces.filter((p) => !near.includes(p))
  return [{ plate, pieces: near }, ...rest.map((p) => ({ plate: null, pieces: [p] }))]
}

/** The translation (CSS px) a transform puts on an element (anything
 *  moving the bar's pieces translates them). */
function translation(t: string): [number, number] {
  if (!t || t === 'none') return [0, 0]
  const m = /matrix\(([^)]+)\)/.exec(t)
  if (m) {
    const v = m[1].split(',').map((n) => parseFloat(n))
    return v.length === 6 ? [v[4] || 0, v[5] || 0] : [0, 0]
  }
  const x = /translateX\(\s*(-?[\d.]+)px\s*\)/.exec(t)
  if (x) return [parseFloat(x[1]), 0]
  const xy = /translate\(\s*(-?[\d.]+)px(?:\s*,\s*(-?[\d.]+)px)?\s*\)/.exec(t)
  if (xy) return [parseFloat(xy[1]), xy[2] ? parseFloat(xy[2]) : 0]
  return [0, 0]
}

/** Where an element's box rests, without the transforms on it and its
 *  ancestors up to `stop`: whatever moves the tabs, their glass
 *  is drawn where they will land, from the first frame. Window px. */
export function restingRect(el: HTMLElement, stop: Element, z: number): DOMRect {
  const r = el.getBoundingClientRect()
  let tx = 0
  let ty = 0
  for (let n: Element | null = el; n && n !== stop; n = n.parentElement) {
    const [x, y] = translation(getComputedStyle(n).transform)
    tx += x
    ty += y
  }
  return tx || ty ? new DOMRect(r.left - tx * z, r.top - ty * z, r.width, r.height) : r
}

/** The bar's pieces now, where they rest, in the layer's CSS px. */
export function measureBar(root: HTMLElement, host: HTMLElement, look: 'glass' | 'terminal', z: number, k: number): MergePieces | null {
  // The layer sits at its containing block's corner; measure from there.
  const base = root.getBoundingClientRect()
  const box = (r: DOMRect): Box => ({
    x0: (r.left - base.left) / z,
    y0: (r.top - base.top) / z,
    x1: (r.right - base.left) / z,
    y1: (r.bottom - base.top) / z,
  })
  const piece = (sel: string): MergePiece | null => {
    const el = findPiece(host, sel)
    if (!el) return null
    const r = el.getBoundingClientRect()
    return shown(el, r) ? { el, box: box(restingRect(el, host, z)) } : null
  }
  const plan = barMergePlan(
    look,
    { picker: piece(BAR_PICKER), group: piece(BAR_GROUP), people: piece(BAR_PEOPLE), cluster: piece(BAR_CLUSTER) },
    k,
  )
  return plan.plate || plan.pieces.length > 0 ? plan : null
}

/** A Home | Server swap is in flight in this bar: its copies are fading
 *  out, or its cards are mid-swing. */
export function barSwapping(host: HTMLElement): boolean {
  return host.querySelector('[data-nav-ghost], [data-nav-swap-front]') !== null
}

/** The bar's box in the layer's CSS px: the masks never reach past its
 *  sides (the window's edge); the drop may fall below. */
export function barSides(root: HTMLElement, host: HTMLElement, z: number): { x0: number; x1: number } {
  const base = root.getBoundingClientRect()
  const r = host.getBoundingClientRect()
  return { x0: (r.left - base.left) / z, x1: (r.right - base.left) / z }
}
