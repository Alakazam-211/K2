// The engine behind a merged-glass layer (MergedGlass.tsx): one frosted
// layer and its rim, cut by canvas masks, under a set of glass pieces
// (Glass), or one joined SVG bar round them (Terminal). The geometry is
// SessionView/floatMerge.ts; what the pieces are is the caller's spec:
//
// - Thread view's floats (ThreadFloatMerge): the name's object (the plate)
//   melts into the objects it comes close to.
// - The Home | Server bar (TopBar/top-bar-merge.ts): the server picker
//   melts into the page tabs beside it, and every glass piece in the bar
//   shares the one frosted layer.
//
// Glass masks are drawn only while the pieces are still: while they move
// (a window resize, a pane drag, the spec's own motion) each piece shows its
// own glass, and the masks follow MERGE_SETTLE_MS after it stops. A redraw
// is shown only once its masks are decoded, and only if nothing newer came
// since; the first is shown at once, so a view opens merged. Terminal's bar
// is an SVG path, cheap enough to follow every frame.

import { appZoom } from '@/lib/app-zoom'
import {
  MERGE_K,
  MERGE_SETTLE_MS,
  boundsOf,
  joinBar,
  maskPad,
  renderMergeMasks,
  shapeFromBox,
  type Box,
  type MergeShadow,
} from '@/components/SessionView/floatMerge'

/** On the host while Glass's merged layer is drawn: the merging pieces drop
 *  their own glass (CSS, "merged"). Until then, or with no canvas, each
 *  keeps its own. */
export const MERGED_ATTR = 'data-k2-merged'
/** On the host while Terminal's joined bar is drawn. */
export const JOINED_ATTR = 'data-k2-joined'
/** On each piece drawn by the layer. */
export const PIECE_ATTR = 'data-k2-merge-piece'

export type MergeLook = 'glass' | 'terminal'

export function lookNow(): MergeLook | null {
  const root = document.documentElement
  const style = root.getAttribute('data-style')
  if (style === 'terminal') return 'terminal'
  // Glass's reduced-transparency fallback is a solid tile: nothing to melt.
  if (style === 'glass' && root.getAttribute('data-frost') !== 'tile') return 'glass'
  return null
}

/** On screen: a box and not hidden. */
export function shown(el: HTMLElement, r: DOMRect): boolean {
  return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility === 'visible'
}

/** Resolves once a mask image is decoded. WebKit decodes a data URL set
 *  straight onto mask-image later, and shows the layer unmasked for that
 *  frame (a flash of the whole region). Resolves anyway where decoding isn't
 *  available. */
function decoded(url: string): Promise<void> {
  if (typeof Image === 'undefined') return Promise.resolve()
  const img = new Image()
  img.src = url
  return typeof img.decode === 'function' ? img.decode().catch(() => undefined) : Promise.resolve()
}

export const px = (v: string): number => {
  const n = parseFloat(v)
  return Number.isFinite(n) ? n : 0
}

export type MergePiece = { el: HTMLElement; box: Box }

/** What a spec measures: the plate (the piece that melts into its
 *  neighbours with a smooth neck; none: every piece keeps its own outline)
 *  and the other pieces, in the layer's CSS px. */
export type MergePieces = { plate: MergePiece | null; pieces: MergePiece[] }

export type MergeGeometry = MergePieces & { look: MergeLook; z: number }

export interface MergeSpec {
  /** How close (px) pieces come before they melt (Glass) or join
   *  (Terminal). Default MERGE_K, the phone's. A function is read at every
   *  look (a theme token), so a change shows on the next redraw. */
  k?: number | ((root: HTMLElement) => number)
  /** A window event that asks for a fresh look (a dev tool's redraw). */
  redrawEvent?: string
  /** The element that carries MERGED_ATTR / JOINED_ATTR and holds the
   *  pieces. */
  host(root: HTMLElement): HTMLElement | null
  /** The pieces now (for this look), or null when there's nothing to draw. */
  measure(o: { root: HTMLElement; host: HTMLElement; look: MergeLook; z: number }): MergePieces | null
  /** Glass: which pieces the layer draws (the plate, if any, always is).
   *  None: each keeps its own glass. */
  glassPieces(g: MergeGeometry): number[]
  /** Glass: the most of the layer's box the masks may cover. */
  clip?(g: MergeGeometry, o: { root: HTMLElement; host: HTMLElement }): Box | null
  /** What to watch for size changes. */
  watch(host: HTMLElement): Iterable<Element>
  /** What in the host to watch for changes (objects coming and going). */
  mutations: MutationObserverInit
  /** The pieces are moving in a way no size change shows (a transform
   *  animation): treated as a resize, so masks wait until it stops. */
  moving?(host: HTMLElement): boolean
}

/** Runs the layer under `root` (MergedGlass's DOM). Returns its cleanup. */
export function startMergeLayer(root: HTMLElement, spec: MergeSpec): () => void {
  const host = spec.host(root)
  const kNow = (): number => (typeof spec.k === 'function' ? spec.k(root) : (spec.k ?? MERGE_K))
  if (!host || typeof ResizeObserver === 'undefined') return () => undefined
  const part = (name: string): HTMLElement => root.querySelector<HTMLElement>(`[data-k2-merge="${name}"]`)!
  const glass = part('glass')
  const layers = { fill: part('fill'), edge: part('edge'), sheen: part('sheen'), shadow: part('shadow') }
  const bar = root.querySelector<SVGSVGElement>('[data-k2-merge="bar"]')!
  const barPaths = bar.querySelectorAll('path')
  let frame = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let lastKey = ''
  let drawn = false
  // Bumped by every draw and every clear: a redraw whose masks finish
  // decoding after that is dropped.
  let generation = 0
  let pieces = new Set<HTMLElement>()

  const mark = (next: Set<HTMLElement>): void => {
    for (const el of pieces) if (!next.has(el)) el.removeAttribute(PIECE_ATTR)
    for (const el of next) el.setAttribute(PIECE_ATTR, '')
    pieces = next
  }
  const clear = (): void => {
    generation += 1
    host.removeAttribute(MERGED_ATTR)
    host.removeAttribute(JOINED_ATTR)
    mark(new Set())
  }

  const measure = (): MergeGeometry | null => {
    const look = lookNow()
    if (!look) return null
    const z = appZoom()
    const m = spec.measure({ root, host, look, z })
    return m ? { ...m, look, z } : null
  }

  const keyOf = (g: MergeGeometry | null): string => {
    if (!g) return 'none'
    const q = (b: Box): number[] => [b.x0, b.y0, b.x1, b.y1].map((n) => Math.round(n * 4) / 4)
    const html = document.documentElement
    return JSON.stringify([
      g.look,
      kNow(),
      html.getAttribute('data-palette'),
      g.z,
      window.devicePixelRatio,
      g.plate ? q(g.plate.box) : null,
      g.pieces.map((p) => q(p.box)),
    ])
  }

  const drawTerminal = (g: MergeGeometry): void => {
    host.removeAttribute(MERGED_ATTR)
    if (!g.plate) {
      clear()
      return
    }
    const cut = px(getComputedStyle(root).getPropertyValue('--chamfer-control'))
    const joinedBar = joinBar(
      g.plate.box,
      g.pieces.map((p) => p.box),
      { k: kNow(), cut },
    )
    if (!joinedBar) {
      clear()
      return
    }
    const b = joinedBar.bounds
    bar.style.left = `${b.x0}px`
    bar.style.top = `${b.y0}px`
    bar.setAttribute('width', String(b.x1 - b.x0))
    bar.setAttribute('height', String(b.y1 - b.y0))
    bar.setAttribute('viewBox', `${b.x0} ${b.y0} ${b.x1 - b.x0} ${b.y1 - b.y0}`)
    const dividers = joinedBar.dividers.map((d) => `M${d.x0} ${d.y0}H${d.x1}V${d.y1}H${d.x0}Z`).join('')
    barPaths[0].setAttribute('d', joinedBar.path)
    barPaths[1].setAttribute('d', joinedBar.path)
    barPaths[2].setAttribute('d', dividers)
    mark(new Set([g.plate.el, ...joinedBar.joined.map((i) => g.pieces[i].el)]))
    host.setAttribute(JOINED_ATTR, '')
  }

  const drawGlass = (g: MergeGeometry, first: boolean): void => {
    host.removeAttribute(JOINED_ATTR)
    const near = spec.glassPieces(g)
    if (near.length === 0) {
      clear()
      return
    }
    // The look's own numbers, from the theme: the rim's width and, in Veil,
    // the drop under the glass.
    const cs = getComputedStyle(root)
    const edge = px(cs.getPropertyValue('--k2-merge-edge')) || 0.5
    const blur = px(cs.getPropertyValue('--k2-merge-shadow-blur'))
    const K = kNow()
    const shadow: MergeShadow | null = blur > 0 ? { blur, y: px(cs.getPropertyValue('--k2-merge-shadow-y')) } : null
    const radius = (el: HTMLElement): number => px(getComputedStyle(el).borderTopLeftRadius)
    const drawnPieces = near.map((i) => g.pieces[i])
    const all = [...(g.plate ? [g.plate.box] : []), ...drawnPieces.map((p) => p.box)]
    let region = boundsOf(all, maskPad(K, shadow))
    const clip = spec.clip?.(g, { root, host })
    if (clip) {
      region = {
        x0: Math.max(region.x0, Math.floor(clip.x0)),
        y0: Math.max(region.y0, Math.floor(clip.y0)),
        x1: Math.min(region.x1, Math.ceil(clip.x1)),
        y1: Math.min(region.y1, Math.ceil(clip.y1)),
      }
    }
    const at = (b: Box): Box => ({ x0: b.x0 - region.x0, y0: b.y0 - region.y0, x1: b.x1 - region.x0, y1: b.y1 - region.y0 })
    const masks = renderMergeMasks({
      width: region.x1 - region.x0,
      height: region.y1 - region.y0,
      scale: g.z * (window.devicePixelRatio || 1),
      plate: g.plate ? shapeFromBox(at(g.plate.box), radius(g.plate.el)) : null,
      others: drawnPieces.map((p) => shapeFromBox(at(p.box), radius(p.el))),
      k: K,
      edge,
      shadow,
    })
    if (!masks) {
      clear()
      return
    }
    // A layer with no mask (no shadow in this look) isn't drawn at all: an
    // unmasked layer would cover the whole region.
    const apply = (el: HTMLElement, url: string | null): void => {
      const v = url ? `url(${url})` : 'none'
      el.style.setProperty('-webkit-mask-image', v)
      el.style.setProperty('mask-image', v)
      el.hidden = !url
    }
    const show = (): void => {
      Object.assign(glass.style, {
        left: `${region.x0}px`,
        top: `${region.y0}px`,
        width: `${region.x1 - region.x0}px`,
        height: `${region.y1 - region.y0}px`,
      })
      apply(layers.fill, masks.fill)
      apply(layers.edge, masks.edge)
      apply(layers.sheen, masks.sheen)
      apply(layers.shadow, masks.shadow)
      mark(new Set([...(g.plate ? [g.plate.el] : []), ...drawnPieces.map((p) => p.el)]))
      host.setAttribute(MERGED_ATTR, '')
    }
    if (first) {
      show()
      return
    }
    // Each piece keeps its own glass until the new masks are ready.
    const mine = generation
    const urls = [masks.fill, masks.edge, masks.sheen, masks.shadow].filter((u): u is string => !!u)
    void Promise.all(urls.map(decoded)).then(() => {
      if (mine === generation) show()
    })
  }

  // Moving where no size change shows: own glass, and look again once it
  // has had time to stop. Never a mask meanwhile.
  const MOVING = 'moving'
  const held = (): boolean => {
    if (!spec.moving?.(host)) return false
    clear()
    lastKey = MOVING
    // What's drawn after the motion waits for its masks (no flash).
    drawn = true
    if (timer) clearTimeout(timer)
    timer = setTimeout(draw, MERGE_SETTLE_MS)
    return true
  }

  function draw(): void {
    timer = null
    if (held()) return
    generation += 1
    const g = measure()
    lastKey = keyOf(g)
    const first = !drawn
    drawn = true
    if (!g) clear()
    else if (g.look === 'terminal') drawTerminal(g)
    else drawGlass(g, first)
  }

  const check = (): void => {
    frame = 0
    if (held()) return
    const g = measure()
    const key = keyOf(g)
    if (key === lastKey) return
    // Terminal's path and an empty layer are cheap: now. The first draw
    // too, so a view never opens unmerged.
    if (!g || g.look === 'terminal' || !drawn) {
      if (timer) clearTimeout(timer)
      draw()
      return
    }
    // Glass is moving: each piece shows its own glass until it stops (and
    // masks still decoding from before are dropped).
    clear()
    if (timer) clearTimeout(timer)
    timer = setTimeout(draw, MERGE_SETTLE_MS)
  }
  const schedule = (): void => {
    if (!frame) frame = requestAnimationFrame(check)
  }

  const ro = new ResizeObserver(schedule)
  const watch = (): void => {
    ro.disconnect()
    ro.observe(host)
    for (const el of spec.watch(host)) ro.observe(el)
  }
  watch()
  // Objects come and go (search opens, a menu's label hides).
  const mo = new MutationObserver(() => {
    watch()
    schedule()
  })
  mo.observe(host, spec.mutations)
  // The look, the palette and the app zoom (a style on <html>).
  const themeMo = new MutationObserver(schedule)
  themeMo.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['data-style', 'data-palette', 'data-frost', 'style'],
  })
  if (spec.redrawEvent) window.addEventListener(spec.redrawEvent, schedule)
  schedule()
  return () => {
    if (spec.redrawEvent) window.removeEventListener(spec.redrawEvent, schedule)
    if (frame) cancelAnimationFrame(frame)
    if (timer) clearTimeout(timer)
    ro.disconnect()
    mo.disconnect()
    themeMo.disconnect()
    clear()
  }
}
