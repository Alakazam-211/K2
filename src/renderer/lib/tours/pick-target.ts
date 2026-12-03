// Which element a step circles.
//
// Several elements can carry the same `data-tour` id: Projects, Tickets
// and Wiki are kept pages that stay mounted (hidden) after their first
// visit, each with its own top bar, and Settings draws one too. Those
// pages are fixed overlays over a still-displayed Agents shell, so a
// covered top bar keeps a real box: size alone can't tell which one the
// person sees. The pick is the candidate that is
//   1. not inside `aria-hidden="true"` (kept pages set it when hidden),
//   2. not inside `display:none` or `visibility:hidden`, and
//   3. topmost at its own centre: the first element hit there (ignoring
//      the tour's own layer) is the candidate or inside it.
//
// The centre comes from getBoundingClientRect, which is in the same window
// px that elementsFromPoint takes under the app zoom (both are client
// coordinates); only drawing converts to CSS px (`clientRectToCss`).

/** Marks the tour's own layer, which the hit test looks through. */
export const TOUR_LAYER_ATTR = 'data-tour-layer'

/** The selector for a `data-tour` id. */
export function tourSelector(id: string): string {
  return `[data-tour="${id.replace(/["\\]/g, '\\$&')}"]`
}

/** Hidden by an ancestor (or itself): aria-hidden, display:none or
 *  visibility:hidden. */
export function isHiddenElement(el: Element): boolean {
  if (el.closest('[aria-hidden="true"]')) return true
  if (!el.isConnected) return true
  const view = el.ownerDocument.defaultView
  if (!view) return true
  for (let at: Element | null = el; at; at = at.parentElement) {
    const cs = view.getComputedStyle(at)
    if (cs.display === 'none') return true
    if (at === el && cs.visibility === 'hidden') return true
  }
  return false
}

/** Elements under a window-px point, top first, without the tour's layer. */
function hitsAt(doc: Document, x: number, y: number): Element[] {
  const many = (doc as Document & { elementsFromPoint?: (x: number, y: number) => Element[] }).elementsFromPoint
  let hits: Element[]
  if (typeof many === 'function') {
    hits = many.call(doc, x, y)
  } else if (typeof doc.elementFromPoint === 'function') {
    const one = doc.elementFromPoint(x, y)
    hits = one ? [one] : []
  } else {
    return []
  }
  return hits.filter((h) => !h.closest(`[${TOUR_LAYER_ATTR}]`))
}

/** Whether hit testing is available at all (jsdom has none). */
function canHitTest(doc: Document): boolean {
  const d = doc as Document & { elementsFromPoint?: unknown }
  return typeof d.elementsFromPoint === 'function' || typeof doc.elementFromPoint === 'function'
}

export type PickResult =
  | { kind: 'found'; element: HTMLElement }
  /** A visible candidate sits outside the window (a scrolled list): it was
   *  scrolled into view; look again next time. */
  | { kind: 'offscreen' }
  | { kind: 'none' }

/** Is `el` the topmost thing at its own centre? */
export function isTopmostAtCentre(el: Element): boolean {
  const doc = el.ownerDocument
  if (!canHitTest(doc)) return true
  const r = el.getBoundingClientRect()
  if (!(r.width > 0) || !(r.height > 0)) return false
  const top = hitsAt(doc, r.left + r.width / 2, r.top + r.height / 2)[0]
  return top !== undefined && (top === el || el.contains(top))
}

function onScreen(el: Element): boolean {
  const view = el.ownerDocument.defaultView
  if (!view) return false
  const r = el.getBoundingClientRect()
  const cx = r.left + r.width / 2
  const cy = r.top + r.height / 2
  return cx >= 0 && cy >= 0 && cx <= view.innerWidth && cy <= view.innerHeight
}

/** Pick the element a step with `id` circles, or say why there is none. */
export function pickTourTarget(id: string, doc: Document = document): PickResult {
  const candidates = [...doc.querySelectorAll<HTMLElement>(tourSelector(id))].filter((el) => !isHiddenElement(el))
  if (candidates.length === 0) return { kind: 'none' }
  const top = candidates.find((el) => isTopmostAtCentre(el))
  if (top) return { kind: 'found', element: top }
  // Shown but off the window: bring the first such one into view.
  const away = candidates.find((el) => !onScreen(el))
  if (away && typeof away.scrollIntoView === 'function') {
    away.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    return { kind: 'offscreen' }
  }
  return { kind: 'none' }
}

/** A circled element that is still there for the step that holds it. Looser
 *  than the pick: a dialog the step opened may cover it (Help over its own
 *  button) without the step losing it. */
export function targetStillShown(el: Element | null): boolean {
  return el !== null && el.isConnected && !isHiddenElement(el)
}
