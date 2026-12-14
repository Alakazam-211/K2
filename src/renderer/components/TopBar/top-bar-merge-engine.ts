// The Home | Server bar's merged glass, kept up to date (TopBarMerge.tsx
// mounts it; top-bar-merge.ts says what the pieces are). It runs on the
// Thread's helpers (ui/merged-glass-engine.ts) but moves with the bar:
//
// - It is drawn where the pieces rest, whatever transform is on them
//   (restingRect). A Home | Server swap mounts the new tabs at once and fades
//   them in, in place, so the destination's glass shows from the swap's
//   first frame, joined, and the content fades in on it. The old shape fades
//   out with the old tabs (only the part the new one doesn't cover, and
//   with no blur of its own: a blur must never animate in WebKit). The
//   pieces' own glass stays off throughout.
// - Each stretch of glass (the tabs with what they melt into; a piece alone)
//   is its own small mask, kept by its shape. A stretch that only moves (the
//   right cluster in a window resize) moves its mask with nothing redrawn,
//   and a swap back to a layout already drawn draws nothing.
// - A window resize that changes a stretch's shape shows each piece's own
//   glass until the bar is still (MERGE_SETTLE_MS), as the Thread does.
//   Anything else (first paint, pieces coming and going, the theme) draws at
//   once, shown once its masks are decoded (a data URL set straight onto
//   mask-image flashes the layer unmasked in WebKit); the very first draw
//   shows at once.
// - Never a mask per frame.

import {
  MERGE_SETTLE_MS,
  boundsOf,
  boxGap,
  joinBar,
  maskPad,
  renderLeaveFill,
  renderMergeMasks,
  shapeFromBox,
  type Box,
  type MergeMasks,
  type MergeOutline,
  type MergeShadow,
} from '@/components/SessionView/floatMerge'
import { CORNER_ATTRS, JOINED_ATTR, MERGED_ATTR, PIECE_ATTR, decoded, lookNow, pieceCorner, px, type MergePiece, type MergePieces } from '@/components/ui/merged-glass-engine'
import { appZoom, boxScale } from '@/lib/app-zoom'
import {
  BAR_GROUP,
  BAR_CLUSTER,
  BAR_MERGE_REDRAW_EVENT,
  BAR_PEOPLE,
  BAR_PICKER,
  barBlend,
  barIslands,
  barNeckDepth,
  barSides,
  barSwapping,
  findPiece,
  measureBar,
} from './top-bar-merge'

type Look = 'glass' | 'terminal'
type Geometry = MergePieces & { look: Look; z: number }

/** The look's numbers for one draw. */
type Params = { k: number; gap: number; amount: number; edge: number; shadow: MergeShadow | null; scale: number; palette: string | null }

/** One stretch of glass: its region (layer px), its outline in that region,
 *  and the key its masks are kept under (its shape, wherever it is). */
type Stretch = { key: string; at: Box; outline: MergeOutline; pieces: HTMLElement[] }
type Drawn = Stretch & { masks: MergeMasks }
type Kept = { masks: MergeMasks; ready: boolean; decoding: Promise<void> }
type KeptLeave = { url: string; ready: boolean; decoding: Promise<void> }

/** How many shapes' masks are kept (both modes' stretches, a few sizes). */
const KEEP = 16
const LAYERS = ['shadow', 'fill', 'edge', 'sheen'] as const

const q = (n: number): number => Math.round(n * 4) / 4
const sameBox = (a: Box, b: Box): boolean => q(a.x0) === q(b.x0) && q(a.y0) === q(b.y0) && q(a.x1) === q(b.x1) && q(a.y1) === q(b.y1)

function keep<T>(map: Map<string, T>, key: string, value: T): T {
  map.set(key, value)
  while (map.size > KEEP) map.delete(map.keys().next().value as string)
  return value
}

/** The old tabs' fade out (nav-swap-motion.ts: 45% of the swap). */
function leaveMs(): number {
  const ms = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--motion-duration-slow'))
  return 0.45 * (Number.isFinite(ms) && ms > 0 ? ms : 320)
}

/** Runs the bar's layer under `root` (TopBarMerge's DOM). Returns its cleanup. */
export function startBarMerge(root: HTMLElement): () => void {
  const host = root.closest<HTMLElement>('[data-chrome="bar"]')
  if (!host || typeof ResizeObserver === 'undefined') return () => undefined
  const part = (sel: string): HTMLElement => root.querySelector<HTMLElement>(sel)!
  const glass = part('[data-k2-merge="glass"]')
  const leave = part('[data-k2-merge="leave"]')
  const layersOf = (box: HTMLElement, fill: string): Record<(typeof LAYERS)[number], HTMLElement> => ({
    shadow: box.querySelector<HTMLElement>(':scope > [data-k2-merge="shadow"]')!,
    fill: box.querySelector<HTMLElement>(`:scope > [data-k2-merge="${fill}"]`)!,
    edge: box.querySelector<HTMLElement>(':scope > [data-k2-merge="edge"]')!,
    sheen: box.querySelector<HTMLElement>(':scope > [data-k2-merge="sheen"]')!,
  })
  const glassLayers = layersOf(glass, 'fill')
  const leaveLayers = layersOf(leave, 'leave-fill')
  const bar = root.querySelector<SVGSVGElement>('[data-k2-merge="bar"]')!
  const barPaths = bar.querySelectorAll('path')

  const kept = new Map<string, Kept>()
  const keptLeave = new Map<string, KeptLeave>()
  let shown: Drawn[] = []
  let pieces = new Set<HTMLElement>()
  let frame = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let lastKey = ''
  let drawn = false
  let structural = false
  // Bumped by every draw and every clear: masks that finish decoding after
  // that are dropped.
  let generation = 0
  let fading: Animation | null = null

  const mark = (next: Set<HTMLElement>): void => {
    for (const el of pieces) if (!next.has(el)) el.removeAttribute(PIECE_ATTR)
    for (const el of next) el.setAttribute(PIECE_ATTR, '')
    pieces = next
  }
  const stopLeave = (): void => {
    fading?.cancel()
    fading = null
    leave.hidden = true
  }
  const clear = (): void => {
    generation += 1
    host.removeAttribute(MERGED_ATTR)
    host.removeAttribute(JOINED_ATTR)
    mark(new Set())
    shown = []
    stopLeave()
  }

  const measure = (): Geometry | null => {
    const look = lookNow()
    if (!look) return null
    const z = appZoom()
    const m = measureBar(root, host, look, boxScale(), barBlend(root).k)
    return m ? { ...m, look, z } : null
  }

  const keyOf = (g: Geometry | null): string => {
    if (!g) return 'none'
    // Terminal's bar has its own cut; Glass takes each piece's corner.
    const b = (p: MergePiece): unknown[] => [...[p.box.x0, p.box.y0, p.box.x1, p.box.y1].map(q), g.look === 'glass' ? pieceCorner(p.el) : null]
    const blend = barBlend(root)
    return JSON.stringify([
      g.look,
      document.documentElement.getAttribute('data-palette'),
      g.z,
      window.devicePixelRatio,
      blend.k,
      blend.gap,
      blend.amount,
      g.plate ? b(g.plate) : null,
      g.pieces.map(b),
    ])
  }

  const params = (g: Geometry): Params => {
    const cs = getComputedStyle(root)
    const blur = px(cs.getPropertyValue('--k2-merge-shadow-blur'))
    const blend = barBlend(root)
    return {
      ...blend,
      edge: px(cs.getPropertyValue('--k2-merge-edge')) || 0.5,
      shadow: blur > 0 ? { blur, y: px(cs.getPropertyValue('--k2-merge-shadow-y')) } : null,
      scale: g.z * (window.devicePixelRatio || 1),
      palette: document.documentElement.getAttribute('data-palette'),
    }
  }

  // The stretches for this layout, each in its own region (clipped to the
  // bar's sides) with its outline in that region's px.
  const stretches = (g: Geometry, p: Params): Stretch[] => {
    const sides = barSides(root, host, boxScale())
    return barIslands(g, p.k).map((island) => {
      const all = [...(island.plate ? [island.plate] : []), ...island.pieces]
      const raw = boundsOf(
        all.map((x) => x.box),
        maskPad(p.k, p.shadow),
      )
      const at: Box = { x0: Math.max(raw.x0, Math.floor(sides.x0)), y0: raw.y0, x1: Math.min(raw.x1, Math.ceil(sides.x1)), y1: raw.y1 }
      const rel = (x: MergePiece) =>
        shapeFromBox({ x0: x.box.x0 - at.x0, y0: x.box.y0 - at.y0, x1: x.box.x1 - at.x0, y1: x.box.y1 - at.y0 }, ...pieceCorner(x.el))
      // The neck's depth from the widest gap it bridges here, as measured.
      const plate = island.plate
      const gap = plate ? Math.max(0, ...island.pieces.map((x) => boxGap(x.box, plate.box))) : p.gap
      const depth = barNeckDepth(p.k, gap, p.amount)
      const outline: MergeOutline = { plate: plate ? rel(plate) : null, others: island.pieces.map(rel), k: p.k, depth }
      const shapes = [outline.plate, ...outline.others].map((s) => (s ? [s.cx, s.cy, s.hx, s.hy, s.r, s.join ?? s.r].map(q) : null))
      const key = JSON.stringify([p.palette, p.scale, p.k, q(depth * 25) / 25, p.edge, p.shadow, at.x1 - at.x0, at.y1 - at.y0, shapes])
      return { key, at, outline, pieces: all.map((x) => x.el) }
    })
  }

  const masksFor = (s: Stretch, p: Params): Kept | null => {
    const hit = kept.get(s.key)
    if (hit) return hit
    const masks = renderMergeMasks({
      width: s.at.x1 - s.at.x0,
      height: s.at.y1 - s.at.y0,
      scale: p.scale,
      plate: s.outline.plate,
      others: s.outline.others,
      k: p.k,
      depth: s.outline.depth,
      edge: p.edge,
      shadow: p.shadow,
    })
    if (!masks) return null
    const entry: Kept = { masks, ready: false, decoding: Promise.resolve() }
    const urls = [masks.fill, masks.edge, masks.sheen, masks.shadow].filter((u): u is string => !!u)
    entry.decoding = Promise.all(urls.map(decoded)).then(() => {
      entry.ready = true
    })
    return keep(kept, s.key, entry)
  }

  // Masks onto a layer box: one mask image per stretch, each placed and
  // sized where its stretch is. A layer no stretch has (no drop in this
  // look) isn't drawn: an unmasked layer would cover the whole box.
  const place = (box: HTMLElement, layers: Record<(typeof LAYERS)[number], HTMLElement>, items: { at: Box; masks: Record<(typeof LAYERS)[number], string | null> }[]): void => {
    const all = boundsOf(items.map((i) => i.at))
    Object.assign(box.style, { left: `${all.x0}px`, top: `${all.y0}px`, width: `${all.x1 - all.x0}px`, height: `${all.y1 - all.y0}px` })
    for (const name of LAYERS) {
      const el = layers[name]
      const urls = items.map((i) => i.masks[name])
      const image = urls.map((u) => (u ? `url(${u})` : 'none')).join(', ')
      const position = items.map((i) => `${i.at.x0 - all.x0}px ${i.at.y0 - all.y0}px`).join(', ')
      const size = items.map((i) => `${i.at.x1 - i.at.x0}px ${i.at.y1 - i.at.y0}px`).join(', ')
      for (const [prop, v] of [
        ['mask-image', image],
        ['mask-position', position],
        ['mask-size', size],
      ]) {
        el.style.setProperty(`-webkit-${prop}`, v)
        el.style.setProperty(prop, v)
      }
      el.hidden = urls.every((u) => !u)
    }
  }

  // The old shape's way out: what of it the new one doesn't cover, its rim
  // and drop, fading with the old tabs. No blur of its own.
  const startLeave = (gone: Drawn[], next: Drawn[], p: Params): void => {
    stopLeave()
    if (gone.length === 0 || typeof leave.animate !== 'function') return
    const mine = generation
    const t0 = performance.now()
    const ms = leaveMs()
    const items = gone.map((o) => {
      // The new layout as one outline in the old stretch's px: the tabs'
      // plate melts into what's near it, and everything else is far.
      const shift = (s: MergeOutline['others'][number], at: Box) => ({ ...s, cx: s.cx + at.x0 - o.at.x0, cy: s.cy + at.y0 - o.at.y0 })
      const withPlate = next.find((n) => n.outline.plate)
      const cut: MergeOutline = {
        plate: withPlate?.outline.plate ? shift(withPlate.outline.plate, withPlate.at) : null,
        others: next.flatMap((n) => n.outline.others.map((s) => shift(s, n.at))),
        k: p.k,
        depth: withPlate?.outline.depth,
      }
      const key = JSON.stringify([o.key, next.map((n) => [n.key, q(n.at.x0 - o.at.x0), q(n.at.y0 - o.at.y0)])])
      let fill = keptLeave.get(key)
      if (!fill) {
        const url = renderLeaveFill({ width: o.at.x1 - o.at.x0, height: o.at.y1 - o.at.y0, scale: p.scale, keep: o.outline, cut })
        if (url) {
          const entry: KeptLeave = { url, ready: false, decoding: Promise.resolve() }
          entry.decoding = decoded(url).then(() => {
            entry.ready = true
          })
          fill = keep(keptLeave, key, entry)
        }
      }
      return { o, fill }
    })
    const run = (): void => {
      if (mine !== generation) return
      const left = ms - (performance.now() - t0)
      if (left <= 16) return
      place(
        leave,
        leaveLayers,
        items.map(({ o, fill }) => ({ at: o.at, masks: { shadow: o.masks.shadow, fill: fill?.url ?? null, edge: o.masks.edge, sheen: o.masks.sheen } })),
      )
      leave.hidden = false
      // Compositor only, and nothing fills forwards: it ends hidden.
      const anim = leave.animate([{ opacity: 1 }, { opacity: 0 }], { duration: left, easing: 'ease-in' })
      fading = anim
      anim.onfinish = () => {
        if (fading === anim) stopLeave()
      }
    }
    if (items.every(({ o, fill }) => (fill ? fill.ready : true) && kept.get(o.key)?.ready !== false)) run()
    else void Promise.all(items.map(({ fill }) => fill?.decoding)).then(run)
  }

  /**
   * Glass for this layout. `how`:
   * - first: shown at once (a bar opens merged);
   * - follow: only if every stretch is drawn and decoded already (a resize
   *   that only moves them); false otherwise;
   * - now: drawn now, shown once decoded; the old masks stay meanwhile;
   * - swap: as now, the new pieces' own glass off at once, the old shape
   *   fading out.
   */
  const drawGlass = (g: Geometry, how: 'first' | 'follow' | 'now' | 'swap'): boolean => {
    host.removeAttribute(JOINED_ATTR)
    const p = params(g)
    const list = stretches(g, p)
    const count = list.reduce((n, s) => n + s.pieces.length, 0)
    // Every piece shares the layer, once there are two to share it.
    if (count < 2) {
      clear()
      return true
    }
    if (how === 'follow' && !list.every((s) => kept.get(s.key)?.ready)) return false
    const entries = list.map((s) => masksFor(s, p))
    if (entries.some((e) => !e)) {
      clear()
      return true
    }
    generation += 1
    const mine = generation
    const next: Drawn[] = list.map((s, i) => ({ ...s, masks: entries[i]!.masks }))
    const gone = how === 'swap' ? shown.filter((o) => !next.some((n) => n.key === o.key && sameBox(n.at, o.at))) : []
    const nextPieces = new Set(next.flatMap((s) => s.pieces))
    const show = (): void => {
      if (mine !== generation) return
      place(glass, glassLayers, next)
      shown = next
      mark(nextPieces)
      host.setAttribute(MERGED_ATTR, '')
      startLeave(gone, next, p)
    }
    if (how === 'first' || entries.every((e) => e!.ready)) {
      show()
      return true
    }
    if (how === 'swap' && host.hasAttribute(MERGED_ATTR)) {
      // The glass stays one layer through the swap: what fades in has no
      // glass of its own while its masks decode (it starts invisible).
      mark(new Set([...pieces, ...nextPieces]))
    }
    void Promise.all(entries.map((e) => e!.decoding)).then(show)
    return true
  }

  const drawTerminal = (g: Geometry): void => {
    host.removeAttribute(MERGED_ATTR)
    shown = []
    stopLeave()
    if (!g.plate) {
      clear()
      return
    }
    const cut = px(getComputedStyle(root).getPropertyValue('--chamfer-control'))
    const joined = joinBar(
      g.plate.box,
      g.pieces.map((p) => p.box),
      { k: barBlend(root).k, cut },
    )
    if (!joined) {
      clear()
      return
    }
    const b = joined.bounds
    bar.style.left = `${b.x0}px`
    bar.style.top = `${b.y0}px`
    bar.setAttribute('width', String(b.x1 - b.x0))
    bar.setAttribute('height', String(b.y1 - b.y0))
    bar.setAttribute('viewBox', `${b.x0} ${b.y0} ${b.x1 - b.x0} ${b.y1 - b.y0}`)
    const dividers = joined.dividers.map((d) => `M${d.x0} ${d.y0}H${d.x1}V${d.y1}H${d.x0}Z`).join('')
    barPaths[0].setAttribute('d', joined.path)
    barPaths[1].setAttribute('d', joined.path)
    barPaths[2].setAttribute('d', dividers)
    mark(new Set([g.plate.el, ...joined.joined.map((i) => g.pieces[i].el)]))
    host.setAttribute(JOINED_ATTR, '')
  }

  const settle = (): void => {
    timer = null
    const g = measure()
    lastKey = keyOf(g)
    if (!g) clear()
    else if (g.look === 'terminal') drawTerminal(g)
    else drawGlass(g, 'now')
  }

  const check = (): void => {
    frame = 0
    const swap = barSwapping(host)
    const now = structural || swap || !drawn
    structural = false
    const g = measure()
    const key = keyOf(g)
    if (key === lastKey) return
    lastKey = key
    if (timer) {
      clearTimeout(timer)
      timer = null
    }
    const first = !drawn
    drawn = true
    if (!g) clear()
    else if (g.look === 'terminal') drawTerminal(g)
    else if (first) drawGlass(g, 'first')
    else if (now) drawGlass(g, swap ? 'swap' : 'now')
    // A window resize: follow at once if every stretch only moved, else each
    // piece shows its own glass until the bar is still.
    else if (!drawGlass(g, 'follow')) {
      clear()
      timer = setTimeout(settle, MERGE_SETTLE_MS)
    }
  }
  const schedule = (): void => {
    if (!frame) frame = requestAnimationFrame(check)
  }
  const soon = (): void => {
    structural = true
    schedule()
  }

  const ro = new ResizeObserver(schedule)
  const watch = (): void => {
    ro.disconnect()
    ro.observe(host)
    for (const sel of [BAR_PICKER, BAR_GROUP, BAR_PEOPLE, BAR_CLUSTER]) {
      const el = findPiece(host, sel)
      if (el) ro.observe(el)
    }
  }
  watch()
  // Pieces come and go; a swap starts and ends.
  const mo = new MutationObserver(() => {
    watch()
    soon()
  })
  mo.observe(host, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-nav-swap-front'] })
  // The look, the palette, the app zoom and the bar's tokens (a style on
  // <html>).
  const themeMo = new MutationObserver(soon)
  themeMo.observe(document.documentElement, { attributes: true, attributeFilter: ['data-style', 'data-palette', 'data-frost', 'style', ...CORNER_ATTRS] })
  // Dev only: a stylesheet hot reload (Vite swaps a <style> in <head>) may
  // change the bar's tokens; look again on the next frame (the tokens are in
  // the key, so only a real change redraws). Production watches none of it.
  let headMo: MutationObserver | null = null
  if (import.meta.env.DEV) {
    window.addEventListener(BAR_MERGE_REDRAW_EVENT, soon)
    headMo = new MutationObserver(soon)
    headMo.observe(document.head, { childList: true, subtree: true, characterData: true })
  }
  schedule()
  return () => {
    if (import.meta.env.DEV) window.removeEventListener(BAR_MERGE_REDRAW_EVENT, soon)
    headMo?.disconnect()
    if (frame) cancelAnimationFrame(frame)
    if (timer) clearTimeout(timer)
    ro.disconnect()
    mo.disconnect()
    themeMo.disconnect()
    clear()
  }
}
