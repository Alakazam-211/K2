// The Home | Server bar's glass, merged (TopBarMerge.tsx draws it; the
// engine is ui/merged-glass-engine.ts, the geometry SessionView/floatMerge.ts).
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
import { shown, type MergePiece, type MergePieces, type MergeSpec } from '@/components/ui/merged-glass-engine'
import { TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import { SWAP_ANIMATION_ID } from './nav-swap-motion'

/** The bar's own blend (the Thread keeps MERGE_K), live: theme tokens on
 *  the bar's style (styles/glass and styles/terminal overrides.css), so an
 *  agent or a person in the inspector can tune them without a rebuild.
 *  These are the fallbacks where a token is missing.
 *
 *  - --bar-merge-k: pieces closer than this melt (Glass) or join
 *    (Terminal); read when the masks are drawn.
 *  - --bar-merge-gap: the gap between the page tabs and the bubble beside
 *    them (the picker before, the people after), set in CSS.
 *
 *  At 30 and 12 the pills' smooth minimum closes into a neck about half the
 *  pills' height at its narrowest (16.4px of 31): a clear waist, not a
 *  hairline and not one solid bar. */
export const BAR_MERGE_K = 30
export const BAR_MERGE_GAP = 12
export const BAR_MERGE_K_VAR = '--bar-merge-k'
export const BAR_MERGE_GAP_VAR = '--bar-merge-gap'

/** The bar's k now (the token on the layer, which inherits it). */
export function barMergeK(el: Element): number {
  const v = parseFloat(getComputedStyle(el).getPropertyValue(BAR_MERGE_K_VAR))
  return Number.isFinite(v) && v > 0 ? v : BAR_MERGE_K
}

/** The piece after a neck: the cluster's own gap, which CSS brings down to
 *  --bar-merge-gap (top-bar-merge.css). The solid fallback (reduced
 *  transparency) keeps today's spacing. */
export const NAV_CLUSTER_GAP_VAR = '--k2-nav-cluster-gap'
export function navNeckStyle(neighbourShown: boolean): React.CSSProperties | undefined {
  if (!neighbourShown) return undefined
  return { [NAV_CLUSTER_GAP_VAR]: `${TRAFFIC_LIGHT_CLUSTER_GAP_PX}px` } as React.CSSProperties
}

/** Dev only: `window.__k2BarMerge.redraw()` redraws every bar's glass, for
 *  a token changed in a stylesheet (a change on <html>'s own style redraws
 *  by itself). */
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

function find(host: HTMLElement, sel: string): HTMLElement | null {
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

/** Any copies or cards of a swap still in flight in this bar. */
function swapping(host: HTMLElement): boolean {
  if (host.querySelector('[data-nav-ghost], [data-nav-swap-front]')) return true
  for (const el of [find(host, BAR_GROUP), host.querySelector<HTMLElement>('[data-server-switcher]')]) {
    const anims = el?.getAnimations?.() ?? []
    if (anims.some((a) => a.id === SWAP_ANIMATION_ID && a.playState !== 'finished')) return true
  }
  return false
}

export const TOP_BAR_MERGE: MergeSpec = {
  k: barMergeK,
  redrawEvent: import.meta.env.DEV ? BAR_MERGE_REDRAW_EVENT : undefined,
  host: (root) => root.closest<HTMLElement>('[data-chrome="bar"]'),
  measure: ({ root, host, look, z }) => {
    // The layer sits at its containing block's corner; measure from there.
    const base = root.getBoundingClientRect()
    const box = (r: DOMRect): Box => ({
      x0: (r.left - base.left) / z,
      y0: (r.top - base.top) / z,
      x1: (r.right - base.left) / z,
      y1: (r.bottom - base.top) / z,
    })
    const piece = (sel: string): MergePiece | null => {
      const el = find(host, sel)
      if (!el) return null
      const r = el.getBoundingClientRect()
      return shown(el, r) ? { el, box: box(r) } : null
    }
    const plan = barMergePlan(look, {
      picker: piece(BAR_PICKER),
      group: piece(BAR_GROUP),
      people: piece(BAR_PEOPLE),
      cluster: piece(BAR_CLUSTER),
    }, barMergeK(root))
    return plan.plate || plan.pieces.length > 0 ? plan : null
  },
  // Every piece shares the layer, once there are two to share it.
  glassPieces: (g) => ((g.plate ? 1 : 0) + g.pieces.length >= 2 ? g.pieces.map((_, i) => i) : []),
  // Never past the bar's sides (the window's edge); the drop may fall below.
  clip: (g, { root, host }) => {
    const base = root.getBoundingClientRect()
    const r = host.getBoundingClientRect()
    return { x0: (r.left - base.left) / g.z, x1: (r.right - base.left) / g.z, y0: -Infinity, y1: Infinity }
  },
  watch: (host) => [BAR_PICKER, BAR_GROUP, BAR_PEOPLE, BAR_CLUSTER].map((s) => find(host, s)).filter((el): el is HTMLElement => !!el),
  mutations: { childList: true, subtree: true, attributes: true, attributeFilter: ['data-nav-swap-front'] },
  moving: swapping,
}
