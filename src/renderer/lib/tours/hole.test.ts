// The tour's geometry: the dim is one even-odd path (not a mask), the hole
// is the target plus 6 px joined with an opened surface as one outline
// (so their overlap isn't dimmed again), the corners follow the look, and
// the callout goes below, above, beside, or docks.

import { describe, expect, it } from 'vitest'
import {
  CALLOUT_DOCK_BOTTOM,
  CALLOUT_GAP,
  clampHole,
  cornerFor,
  dimPath,
  easingFn,
  grow,
  growCorner,
  holeBoxes,
  outlinePath,
  placeCallout,
  unionLoops,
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

describe('easing', () => {
  it('reads the Style’s curves', () => {
    expect(easingFn('linear')(0.3)).toBeCloseTo(0.3)
    const glass = easingFn('cubic-bezier(0.22, 1, 0.36, 1)')
    expect(glass(0)).toBe(0)
    expect(glass(1)).toBe(1)
    expect(glass(0.5)).toBeGreaterThan(0.8)
  })
})
