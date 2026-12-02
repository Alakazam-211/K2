import type { JSX } from 'react'
import { MergedGlass } from '@/components/ui/MergedGlass'
import { JOINED_ATTR, MERGED_ATTR, PIECE_ATTR, shown, type MergePiece, type MergeSpec } from '@/components/ui/merged-glass-engine'
import { MERGE_K, mergeNeighbours, type Box } from './floatMerge'

/** On the floats' row while Glass's merged layer is drawn: the merging
 *  pieces drop their own glass (globals.css, "merged"). Until then, or with
 *  no canvas, each keeps its own. */
export const FLOAT_MERGED_ATTR = MERGED_ATTR
/** On the floats' row while Terminal's joined bar is drawn. */
export const FLOAT_JOINED_ATTR = JOINED_ATTR
/** On each piece drawn by the layer (the plate and what it merges with). */
export const FLOAT_PIECE_ATTR = PIECE_ATTR

/** Thread view's floats: the row is the layer's own parent, read from its
 *  DOM node (a parent's ref is attached only after its children's layout
 *  effects run). The plate is the name's object; the others are the
 *  objects in the float groups. */
const THREAD_FLOATS: MergeSpec = {
  host: (root) => root.parentElement,
  measure: ({ host, z }) => {
    const plateEl = host.querySelector<HTMLElement>('[data-k2-float="name"]')
    if (!plateEl) return null
    const base = host.getBoundingClientRect()
    const box = (r: DOMRect): Box => ({
      x0: (r.left - base.left) / z - host.clientLeft,
      y0: (r.top - base.top) / z - host.clientTop,
      x1: (r.right - base.left) / z - host.clientLeft,
      y1: (r.bottom - base.top) / z - host.clientTop,
    })
    const pr = plateEl.getBoundingClientRect()
    if (!shown(plateEl, pr)) return null
    const pieces: MergePiece[] = []
    for (const el of host.querySelectorAll<HTMLElement>('.thread-float-group [data-k2-float]')) {
      if (el.parentElement?.closest('[data-k2-float]')) continue
      const r = el.getBoundingClientRect()
      if (!shown(el, r)) continue
      pieces.push({ el, box: box(r) })
    }
    return { plate: { el: plateEl, box: box(pr) }, pieces }
  },
  // Only the neighbours within MERGE_K melt in; the rest keep their glass.
  glassPieces: (g) => (g.plate ? mergeNeighbours(g.plate.box, g.pieces.map((p) => p.box), MERGE_K) : []),
  watch: (host) => host.querySelectorAll('[data-k2-float]'),
  mutations: { childList: true, subtree: true },
}

/**
 * The merged glass (Glass) or the joined bar (Terminal) under Thread view's
 * floating objects (floatMerge.ts, ui/MergedGlass.tsx): first in the floats'
 * row, behind every object. The name's object (the plate) melts into, or
 * joins, the objects it comes close to.
 */
export function ThreadFloatMerge(): JSX.Element {
  return <MergedGlass spec={THREAD_FLOATS} className="thread-float-merge" testId="thread-float-merge" />
}
