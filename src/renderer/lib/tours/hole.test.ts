// The tour's geometry: the dim is one even-odd path (not a mask), the hole
// is the target plus 6 px joined with an opened surface as one outline
// (so their overlap isn't dimmed again), the corners follow the look, and
// the callout goes below, above, beside, or docks.

import { describe, expect, it } from 'vitest'
import {
  CALLOUT_DOCK_BOTTOM,
  CALLOUT_GAP,
  CALLOUT_MARGIN,
  CALLOUT_MIN_WIDTH,
  clampHole,
  cornerFor,
  dimPath,
  easingFn,
  grow,
  growCorner,
  holeBoxes,
  outlinePath,
  placeCallout,
  placeCompactBar,
  unionLoops,
  SQUARE_MAX_RADIUS,
  type Box,
} from './hole'

const VP = { width: 1000, height: 800 }
const TOKENS = { chamferControl: 5, chamferSurface: 7, radiusSelector: 6 }

describe('the hole', () => {
  it('is the target plus 6 px', () => {
    const [h] = holeBoxes({ left: 100, top: 10, width: 24, height: 24 }, null)
    expect(h).toEqual({ left: 94, top: 4, width: 36, height: 36 })
  })

  it('joins an opened surface into one outline (the overlap is not cut twice)', () => {
    const target: Box = { left: 100, top: 10, width: 24, height: 24 }
    const menu: Box = { left: 90, top: 36, width: 200, height: 120 }
    const hole = holeBoxes(target, menu)
    expect(hole).toHaveLength(2)
    const loops = unionLoops(hole)
    // One loop around both, not two overlapping loops.
    expect(loops).toHaveLength(1)
    // Its corners: the target's top two, the step out to the menu's width
    // (two inner, two outer), and the menu's bottom two.
    expect(loops[0]).toHaveLength(8)
    const xs = loops[0].map((p) => p[0])
    const ys = loops[0].map((p) => p[1])
    expect(Math.min(...xs)).toBe(84)
    expect(Math.max(...xs)).toBe(296)
    expect(Math.min(...ys)).toBe(4)
    expect(Math.max(...ys)).toBe(162)
  })

  it('keeps two separate holes when the surface is apart from the target', () => {
    const hole = holeBoxes({ left: 0, top: 0, width: 20, height: 20 }, { left: 500, top: 500, width: 50, height: 50 })
    expect(unionLoops(hole)).toHaveLength(2)
  })

  it('ignores a surface with no size (not drawn yet)', () => {
    expect(holeBoxes({ left: 0, top: 0, width: 20, height: 20 }, { left: 0, top: 0, width: 0, height: 0 })).toHaveLength(1)
  })

  it('the dim is the window then the hole, for fill-rule even-odd', () => {
    const d = dimPath(VP, holeBoxes({ left: 100, top: 100, width: 50, height: 20 }, null), { kind: 'round', r: 0 })
    expect(d.startsWith('M0 0H1000V800H0Z')).toBe(true)
    expect(d.match(/Z/g)).toHaveLength(2)
    // No hole: the whole window.
    expect(dimPath(VP, [], { kind: 'round', r: 0 })).toBe('M0 0H1000V800H0Z')
  })
})

describe('corners by look', () => {
  const pill: Box = { left: 0, top: 0, width: 60, height: 24 }

  it('Glass: a pill stays a pill', () => {
    const c = cornerFor({ look: 'glass', target: pill, targetRadius: 9999, targetChamfer: null, tokens: TOKENS })
    expect(c).toEqual({ kind: 'round', r: 18 })
    // Each corner is held to half its edges: the outline is a true pill.
    expect(outlinePath([grow(pill, 6)], c)).toContain('A18 18 0 0 1')
  })

  it('Glass: the target’s own radius plus 6; a square target takes the selector radius plus 6', () => {
    const box: Box = { left: 0, top: 0, width: 200, height: 100 }
    expect(cornerFor({ look: 'glass', target: box, targetRadius: 12, targetChamfer: null, tokens: TOKENS })).toEqual({ kind: 'round', r: 18 })
    expect(cornerFor({ look: 'glass', target: box, targetRadius: 0, targetChamfer: null, tokens: TOKENS })).toEqual({ kind: 'round', r: 12 })
  })

  it('guard: Glass: a pill’s token never rounds a square panel past the limit', () => {
    const tokens = { ...TOKENS, radiusSelector: 9999 }
    const panel: Box = { left: 0, top: 0, width: 600, height: 400 }
    expect(cornerFor({ look: 'glass', target: panel, targetRadius: 0, targetChamfer: null, tokens })).toEqual({ kind: 'round', r: SQUARE_MAX_RADIUS + 6 })
    // A target that is round itself keeps its own radius, above the limit too.
    expect(cornerFor({ look: 'glass', target: panel, targetRadius: 40, targetChamfer: null, tokens })).toEqual({ kind: 'round', r: 46 })
  })

  it('Terminal: the control cut on controls, the surface cut on panels', () => {
    expect(cornerFor({ look: 'terminal', target: pill, targetRadius: 0, targetChamfer: null, tokens: TOKENS })).toEqual({ kind: 'chamfer', c: 5 })
    expect(cornerFor({ look: 'terminal', target: pill, targetRadius: 0, targetChamfer: 'surface', tokens: TOKENS })).toEqual({ kind: 'chamfer', c: 7 })
    expect(cornerFor({ look: 'terminal', target: { left: 0, top: 0, width: 300, height: 400 }, targetRadius: 0, targetChamfer: null, tokens: TOKENS })).toEqual({ kind: 'chamfer', c: 7 })
  })

  it('Terminal draws straight cuts (a polygon), Glass draws arcs', () => {
    const box = [grow({ left: 10, top: 10, width: 40, height: 20 }, 6)]
    const cut = outlinePath(box, { kind: 'chamfer', c: 5 })
    expect(cut).not.toContain('A')
    expect(cut.match(/L/g)?.length).toBe(7)
    expect(outlinePath(box, { kind: 'round', r: 8 }).match(/A/g)).toHaveLength(4)
  })

  it('the ring’s corners grow with it: a radius by d, a 45° cut by d(2 − √2)', () => {
    expect(growCorner({ kind: 'round', r: 10 }, 2)).toEqual({ kind: 'round', r: 12 })
    const c = growCorner({ kind: 'chamfer', c: 5 }, 2)
    expect(c.kind).toBe('chamfer')
    expect((c as { c: number }).c).toBeCloseTo(5 + 2 * (2 - Math.SQRT2))
  })
})

describe('a ring over the window’s whole middle', () => {
  it('docks at its top, under the chat’s header, over the older lines, clear of the sides', () => {
    // The Thread and the terminal beside it: 710 × 800 of 1440 × 900.
    const ring = [
      { left: 492, top: 98, width: 360, height: 800 },
      { left: 842, top: 98, width: 360, height: 800 },
    ]
    const p = placeCallout(ring, { width: 1440, height: 900 }, { width: 320, height: 90 })
    expect(p).toEqual({ side: 'dock', left: 492 + 355 - 160, top: 98 + 84 })
  })

  it('never over what it must leave in view: under a short chat’s newest message, else at the bottom, else beside', () => {
    const ring = { left: 492, top: 98, width: 710, height: 800 }
    const vp = { width: 1440, height: 900 }
    const size = { width: 320, height: 90 }
    const compose = { left: 520, top: 820, width: 650, height: 40 }
    // A long chat: the newest message just above the box. The top is free.
    expect(placeCallout(ring, vp, size, { keepClear: [{ left: 520, top: 600, width: 600, height: 200 }, compose] })).toEqual({ side: 'dock', left: 687, top: 182 })
    // A short chat: the newest message near the top: just under it.
    expect(placeCallout(ring, vp, size, { keepClear: [{ left: 520, top: 190, width: 600, height: 60 }, compose] })).toEqual({ side: 'dock', left: 687, top: 260 })
    // Messages all the way down: not over any of them.
    const full = [{ left: 520, top: 150, width: 600, height: 660 }, compose]
    const p = placeCallout(ring, vp, size, { keepClear: full })
    expect(full.some((c) => p.top < c.top + c.height && c.top < p.top + 90 && p.left < c.left + c.width && c.left < p.left + 320)).toBe(false)
  })

  it('not for a tall narrow ring, nor a big dialog that leaves the window’s bottom', () => {
    expect(placeCallout({ left: 492, top: 98, width: 360, height: 800 }, { width: 1440, height: 900 }, { width: 320, height: 90 }).side).not.toBe('dock')
    expect(placeCallout({ left: 270, top: 125, width: 900, height: 650 }, { width: 1440, height: 900 }, { width: 320, height: 90 }).side).not.toBe('dock')
  })
})

describe('the callout’s place', () => {
  const size = { width: 300, height: 100 }

  it('below the ring, 10 px off it, centred', () => {
    const ring: Box = { left: 400, top: 20, width: 40, height: 40 }
    const p = placeCallout(ring, VP, size)
    expect(p.side).toBe('down')
    expect(p.top).toBe(60 + CALLOUT_GAP)
    expect(p.left).toBe(420 - 150)
  })

  it('flips above when there is no room below', () => {
    const ring: Box = { left: 400, top: 700, width: 40, height: 40 }
    const p = placeCallout(ring, VP, size)
    expect(p.side).toBe('up')
    expect(p.top + size.height).toBe(700 - CALLOUT_GAP)
  })

  it('goes to the side with room when neither above nor below fits', () => {
    const ring: Box = { left: 100, top: 50, width: 300, height: 700 }
    const p = placeCallout(ring, VP, size)
    expect(p.side).toBe('right')
    expect(p.left).toBe(400 + CALLOUT_GAP)
  })

  it('docks bottom centre, 24 px up, when no side has room', () => {
    const p = placeCallout({ left: 0, top: 0, width: 1000, height: 800 }, VP, size)
    expect(p).toEqual({ side: 'dock', left: 350, top: 800 - CALLOUT_DOCK_BOTTOM - 100 })
  })

  it('stays inside the window at the edges', () => {
    const p = placeCallout({ left: 0, top: 20, width: 20, height: 20 }, VP, size)
    expect(p.left).toBe(8)
  })
})

describe('the hole at the window’s edges', () => {
  it('pulls in only the side that would put the ring past an edge', () => {
    const vp = { width: 1440, height: 900 }
    // Top: 2 → 3 (the ring's 3 px fit above it); the other sides keep theirs.
    expect(clampHole({ left: 227, top: 2, width: 48, height: 36 }, vp)).toEqual({ left: 227, top: 3, width: 48, height: 35 })
    // Left past the edge, right past the edge, bottom past the edge.
    expect(clampHole({ left: -5, top: 73, width: 270, height: 58 }, vp)).toEqual({ left: 3, top: 73, width: 262, height: 58 })
    expect(clampHole({ left: 1328, top: 30, width: 118, height: 51 }, vp)).toEqual({ left: 1328, top: 30, width: 109, height: 51 })
    expect(clampHole({ left: 1194, top: 68, width: 252, height: 944 }, vp)).toEqual({ left: 1194, top: 68, width: 243, height: 829 })
    // Clear of the edges: unchanged.
    expect(clampHole({ left: 10, top: 10, width: 10, height: 10 }, vp)).toEqual({ left: 10, top: 10, width: 10, height: 10 })
  })
  it('is empty when nothing of it is on screen', () => {
    const b = clampHole({ left: 2000, top: 10, width: 10, height: 10 }, { width: 1440, height: 900 })
    expect(b.width).toBe(0)
  })
})

describe('the callout never covers the ring (1440 × 900)', () => {
  const W = { width: 1440, height: 900 }
  const callout = { width: 320, height: 118 }
  const bar: Box = { left: 0, top: 0, width: 1440, height: 46 }
  const hit = (a: Box, b: Box): boolean =>
    a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height
  const inWindow = (b: Box): boolean =>
    b.left >= CALLOUT_MARGIN - 0.5 && b.top >= CALLOUT_MARGIN - 0.5 && b.left + b.width <= W.width - CALLOUT_MARGIN + 0.5 && b.top + b.height <= W.height - CALLOUT_MARGIN + 0.5
  /** A wrapped height: the same text over fewer px a line. */
  const heightAt = (w: number): number => Math.ceil(52 + (66 * 320) / w)
  function box(p: ReturnType<typeof placeCallout>): Box {
    const width = p.width ?? callout.width
    const height = p.width ? heightAt(width) : callout.height
    return { left: p.left, top: p.top, width, height }
  }

  // Help: its button in the bar's right cluster, joined with the centred
  // dialog (~900 × 650) it opened.
  const helpButton: Box = { left: 1324, top: 0, width: 46, height: 41 }
  const helpDialog: Box = { left: 261, top: 116, width: 918, height: 668 }

  it('a centred dialog (~900 × 650) with Help’s button in the bar: beside the dialog, clear of the bar', () => {
    const p = placeCallout([helpButton, helpDialog], W, callout, { keepClear: [bar], heightAt })
    const b = box(p)
    expect(hit(b, helpButton)).toBe(false)
    expect(hit(b, helpDialog)).toBe(false)
    expect(hit(b, bar)).toBe(false)
    expect(inWindow(b)).toBe(true)
    expect(p.side).not.toBe('dock')
    expect(b.width).toBeGreaterThanOrEqual(CALLOUT_MIN_WIDTH)
    // Beside the dialog, centred on the ring, not up in a corner.
    expect(Math.abs(b.top + b.height / 2 - 784 / 2)).toBeLessThan(2)
  })

  it('the same as one box (the pieces’ bounds) still keeps clear of all of it', () => {
    const ring: Box = { left: 261, top: 0, width: 1109, height: 784 }
    const p = placeCallout(ring, W, callout, { keepClear: [bar], heightAt })
    const b = box(p)
    expect(hit(b, ring)).toBe(false)
    expect(hit(b, bar)).toBe(false)
    expect(inWindow(b)).toBe(true)
  })

  it('a dialog with a free band below it that holds the callout whole docks there at full size', () => {
    const ring: Box = { left: 261, top: 116, width: 918, height: 600 }
    const p = placeCallout(ring, W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('down')
    expect(p.width).toBeUndefined()
    expect(hit(box(p), ring)).toBe(false)
  })


  it('a full-height right panel: to its left, centred on it, at full size', () => {
    const ring: Box = { left: 1040, top: 0, width: 400, height: 900 }
    const p = placeCallout(ring, W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('left')
    expect(p.left + callout.width).toBe(1040 - CALLOUT_GAP)
    expect(p.top).toBe(450 - 59)
    expect(p.width).toBeUndefined()
  })

  it('the Chats list (a tall right drawer under the bar): beside it, never in the bar', () => {
    const ring: Box = { left: 1183, top: 116, width: 254, height: 781 }
    const p = placeCallout(ring, W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('left')
    const b = box(p)
    expect(hit(b, bar)).toBe(false)
    expect(hit(b, ring)).toBe(false)
    // Centred on the visible part of the list.
    expect(p.top + callout.height / 2).toBeCloseTo(116 + 781 / 2, 0)
  })

  it('the small window too (1180 × 640): Chats list beside it, clear of the bar', () => {
    const S = { width: 1180, height: 640 }
    const ring: Box = { left: 923, top: 116, width: 254, height: 521 }
    const p = placeCallout(ring, S, callout, { keepClear: [{ left: 0, top: 0, width: 1180, height: 46 }], heightAt })
    expect(p.side).toBe('left')
    expect(p.top).toBeGreaterThanOrEqual(46)
  })

  it('never narrows under 200 px: a 199 px band beside the ring is no place, a 200 px one is', () => {
    // A dialog leaving exactly 200 px (after the 10 px gap and the 8 px
    // margin) on its left, and nothing anywhere else.
    const at = (left: number): Box => ({ left, top: 0, width: W.width - left, height: W.height })
    const fits = placeCallout(at(8 + 200 + CALLOUT_GAP), W, callout, { heightAt })
    expect(fits.side).toBe('left')
    expect(fits.width).toBe(200)
    const tooNarrow = placeCallout(at(8 + 199 + CALLOUT_GAP), W, callout, { heightAt })
    expect(tooNarrow.side).toBe('dock')
    expect(CALLOUT_MIN_WIDTH).toBe(200)
  })

  it('a band under the floor is not used even as a last resort (it docks instead)', () => {
    const button: Box = { left: 1393, top: 0, width: 46, height: 41 }
    const dialog: Box = { left: 191, top: 89, width: 1058, height: 722 }
    const p = placeCallout([button, dialog], W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('dock')
    expect(p.width).toBeUndefined()
  })

  it('a ring that fills the window leaves only the dock', () => {
    const p = placeCallout({ left: 0, top: 0, width: 1440, height: 900 }, W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('dock')
  })

  it('a top-bar target still gets its callout just below the ring', () => {
    const ring: Box = { left: 224, top: 0, width: 54, height: 41 }
    const p = placeCallout(ring, W, callout, { keepClear: [bar], heightAt })
    expect(p.side).toBe('down')
    expect(p.top).toBeGreaterThanOrEqual(46)
  })
})

describe('the one-line bar while the step’s surface is open', () => {
  const W = { width: 1440, height: 900 }
  const S = { width: 1180, height: 640 }
  const bar = { width: 330, height: 40 }
  const topBar: Box = { left: 0, top: 0, width: 1440, height: 46 }
  const hit = (a: Box, b: Box): boolean =>
    a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height

  it('a. in the band below the ring when it holds the bar and the gap (the profile panel at 1440 × 900)', () => {
    const button: Box = { left: 1395, top: 3, width: 42, height: 42 }
    const dialog: Box = { left: 191, top: 89, width: 1058, height: 722 }
    const p = placeCompactBar([button, dialog], W, bar, { keepClear: [topBar] })
    expect(p.side).toBe('down')
    expect(p.top).toBe(811 + CALLOUT_GAP)
    const b = { ...p, ...bar }
    expect(hit(b, dialog) || hit(b, button)).toBe(false)
    expect(p.top + bar.height).toBeLessThanOrEqual(900 - CALLOUT_MARGIN)
  })

  it('b. else beside the surface, at its own width, centred on it', () => {
    // A tall surface leaving no band below, but 400 px on its left.
    const button: Box = { left: 1395, top: 3, width: 42, height: 42 }
    const panel: Box = { left: 420, top: 60, width: 1000, height: 832 }
    const p = placeCompactBar([button, panel], W, bar, { keepClear: [topBar] })
    expect(p.side).toBe('left')
    expect(p.left + bar.width).toBe(420 - CALLOUT_GAP)
    expect(p.top + bar.height / 2).toBeCloseTo(60 + 832 / 2, 0)
  })

  it('c. else bottom centre, 24 px up, over the surface (Help and the profile at 1180 × 640)', () => {
    const helpButton: Box = { left: 1021, top: 3, width: 42, height: 42 }
    const help: Box = { left: 141, top: 23, width: 898, height: 594 }
    const p = placeCompactBar([helpButton, help], S, bar, { keepClear: [{ left: 0, top: 0, width: 1180, height: 46 }] })
    expect(p).toEqual({ side: 'dock', left: (1180 - 330) / 2, top: 640 - CALLOUT_DOCK_BOTTOM - 40 })
    const profile: Box = { left: 61, top: 23, width: 1058, height: 594 }
    expect(placeCompactBar([{ left: 1135, top: 3, width: 42, height: 42 }, profile], S, bar).side).toBe('dock')
  })

  it('never the bottom-left corner, and never in the top bar', () => {
    const button: Box = { left: 1395, top: 3, width: 42, height: 42 }
    // A menu just under its button: the band below holds it.
    const menu: Box = { left: 1180, top: 40, width: 260, height: 200 }
    const p = placeCompactBar([button, menu], W, bar, { keepClear: [topBar] })
    expect(p.side).toBe('down')
    expect(hit({ ...p, ...bar }, topBar)).toBe(false)
    expect(p.left).toBeGreaterThan(CALLOUT_MARGIN)
  })
})

describe('easing', () => {
  it('reads the Style’s curves', () => {
    expect(easingFn('linear')(0.3)).toBeCloseTo(0.3)
    const glass = easingFn('cubic-bezier(0.22, 1, 0.36, 1)')
    expect(glass(0)).toBe(0)
    expect(glass(1)).toBe(1)
    expect(glass(0.5)).toBeGreaterThan(0.8)
  })
})
