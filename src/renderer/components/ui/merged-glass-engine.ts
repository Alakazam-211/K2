// The engine behind a merged-glass layer (MergedGlass.tsx): one frosted
// layer and its rim, cut by canvas masks, under a set of glass pieces
// (Glass), or one joined SVG bar round them (Terminal). The geometry is
// SessionView/floatMerge.ts; what the pieces are is the caller's spec:
//
// - Thread view's floats (ThreadFloatMerge): the name's object (the plate)
//   melts into the objects it comes close to.
// The Home | Server bar has its own engine on the same helpers
// (TopBar/top-bar-merge-engine.ts): its layer follows the bar's swaps.
//
// Glass masks are drawn only while the pieces are still: while they move
// (a window resize, a pane drag) each piece shows its
// own glass, and the masks follow MERGE_SETTLE_MS after it stops. A redraw
// is shown only once its masks are decoded, and only if nothing newer came
// since; the first is shown at once, so a view opens merged. Terminal's bar
// is an SVG path, cheap enough to follow every frame.

import { appZoom, boxScale } from '@/lib/app-zoom'
import {
  MERGE_K,
  MERGE_SETTLE_MS,
  boundsOf,
  joinBar,
  maskPad,
  renderMergeMasks,
  shapeFromBox,
  type Box,
  type GlassShape,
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
export function decoded(url: string): Promise<void> {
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

/** A piece's corner, px. */
export function pieceCorner(el: HTMLElement): number {
  return px(getComputedStyle(el).borderTopLeftRadius)
}
/**
 * The share of a piece's corner the masks draw. They draw circles, and where
 * the engine draws Squircle (corner-shape) the pieces' own corners are
 * continuous: the circle nearest that curve is --corner-match of it, which
 * the style build writes on <html> there and only there. So a pill's end is
 * the squircle a Mac drew before corner-shape, not a half circle. Round, and
 * an engine without corner-shape, have none: 1, the corner as it is.
 */
export function cornerMatch(): number {
  const v = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--corner-match'))
  return Number.isFinite(v) && v > 0 && v < 1 ? v : 1
}
/** What <html> changes when the corners do, for an engine's observer. */
export const CORNER_ATTRS = ['data-squircle']

/** What a spec measures: the plate (the piece that melts into its
 *  neighbours with a smooth neck; none: every piece keeps its own outline)
 *  and the other pieces, in the layer's CSS px. */
export type MergePieces = { plate: MergePiece | null; pieces: MergePiece[] }

export type MergeGeometry = MergePieces & { look: MergeLook; z: number }

export interface MergeSpec {
  /** The element that carries MERGED_ATTR / JOINED_ATTR and holds the
   *  pieces. */
  host(root: HTMLElement): HTMLElement | null
  /** The pieces now (for this look), or null when there's nothing to draw. */
  measure(o: { root: HTMLElement; host: HTMLElement; look: MergeLook; z: number }): MergePieces | null
  /** Glass: which pieces the layer draws (the plate, if any, always is).
   *  None: each keeps its own glass. */
  glassPieces(g: MergeGeometry): number[]
  /** What to watch for size changes. */
  watch(host: HTMLElement): Iterable<Element>
  /** What in the host to watch for changes (objects coming and going). */
  mutations: MutationObserverInit
}

/** Runs the layer under `root` (MergedGlass's DOM). Returns its cleanup. */
export function startMergeLayer(root: HTMLElement, spec: MergeSpec): () => void {
  const host = spec.host(root)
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
    const m = spec.measure({ root, host, look, z: boxScale() })
    return m ? { ...m, look, z } : null
  }

  const keyOf = (g: MergeGeometry | null): string => {
    if (!g) return 'none'
    const q = (b: Box): number[] => [b.x0, b.y0, b.x1, b.y1].map((n) => Math.round(n * 4) / 4)
    const html = document.documentElement
    // Terminal's bar has its own cut; Glass takes each piece's corner.
    const corner = (p: MergePiece): unknown => (g.look === 'glass' ? pieceCorner(p.el) : null)
    return JSON.stringify([
      g.look,
      g.look === 'glass' ? cornerMatch() : null,
      html.getAttribute('data-palette'),
      g.z,
      window.devicePixelRatio,
      g.plate ? [q(g.plate.box), corner(g.plate)] : null,
      g.pieces.map((p) => [q(p.box), corner(p)]),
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
      { k: MERGE_K, cut },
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
    // The look's own numbers, from the theme: the rim's width, that it keeps
    // that width in a neck, and, in Veil, the drop under the glass.
    const cs = getComputedStyle(root)
    const edge = px(cs.getPropertyValue('--k2-merge-edge')) || 0.5
    const blur = px(cs.getPropertyValue('--k2-merge-shadow-blur'))
    const shadow: MergeShadow | null = blur > 0 ? { blur, y: px(cs.getPropertyValue('--k2-merge-shadow-y')) } : null
    const match = cornerMatch()
    const shape = (p: MergePiece): GlassShape => shapeFromBox(at(p.box), pieceCorner(p.el), match)
    const drawnPieces = near.map((i) => g.pieces[i])
    const all = [...(g.plate ? [g.plate.box] : []), ...drawnPieces.map((p) => p.box)]
    const region = boundsOf(all, maskPad(MERGE_K, shadow))
    const at = (b: Box): Box => ({ x0: b.x0 - region.x0, y0: b.y0 - region.y0, x1: b.x1 - region.x0, y1: b.y1 - region.y0 })
    const masks = renderMergeMasks({
      width: region.x1 - region.x0,
      height: region.y1 - region.y0,
      scale: g.z * (window.devicePixelRatio || 1),
      plate: g.plate ? shape(g.plate) : null,
      others: drawnPieces.map(shape),
      k: MERGE_K,
      edge,
      evenEdge: px(cs.getPropertyValue('--k2-merge-edge-even')) === 1,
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

  function draw(): void {
    timer = null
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
    attributeFilter: ['data-style', 'data-palette', 'data-frost', 'style', ...CORNER_ATTRS],
  })
  schedule()
  return () => {
    if (frame) cancelAnimationFrame(frame)
    if (timer) clearTimeout(timer)
    ro.disconnect()
    mo.disconnect()
    themeMo.disconnect()
    clear()
  }
}
