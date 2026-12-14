// Thread view's merged objects: the phone's liquid glass (Glass) and the
// joined bar (Terminal). The distance they merge at, which pieces take
// part, and the shapes they make.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { MATCH } from '@shared/shape-calc.mjs'
import {
  MERGE_K,
  MERGE_SETTLE_MS,
  boxGap,
  chamferLoop,
  joinBar,
  mergeNeighbours,
  mergedDistance,
  mergedField,
  renderMergeMasks,
  sdBox,
  shapeFromBox,
  smin,
  sminDepth,
  unionLoops,
  unionPath,
  type Box,
  type GlassShape,
} from './floatMerge'
import { barNeckDepth } from '@/components/TopBar/top-bar-merge'

const circle = (cx: number, cy: number, r: number): GlassShape => ({ cx, cy, hx: r, hy: r, r })
const box = (x0: number, y0: number, x1: number, y1: number): Box => ({ x0, y0, x1, y1 })

describe('the merge distance', () => {
  it('is the phone’s 16px, and the masks wait for the row to be still', () => {
    expect(MERGE_K).toBe(16)
    expect(MERGE_SETTLE_MS).toBeGreaterThanOrEqual(100)
    expect(MERGE_SETTLE_MS).toBeLessThanOrEqual(250)
  })

  it('takes in the neighbours closer than 16px to the name’s object, no others', () => {
    const plate = box(100, 40, 300, 76)
    const others = [
      box(70, 8, 84.5, 39), // 15.5px left of it: in
      box(316, 8, 347, 40), // exactly 16px right of it: out
      box(10, 8, 41, 39), // far: out
      box(150, 8, 181, 41), // over its top edge: in
    ]
    expect(mergeNeighbours(plate, others)).toEqual([0, 3])
    expect(boxGap(plate, others[1])).toBe(16)
  })
})

describe('Glass: the phone’s SDF (src/zen/glassMerge.ts)', () => {
  it('rounded box: negative inside, zero on the edge, distance outside', () => {
    const s = circle(0, 0, 18)
    expect(sdBox(0, 0, s)).toBeCloseTo(-18)
    expect(sdBox(18, 0, s)).toBeCloseTo(0)
    expect(sdBox(30, 0, s)).toBeCloseTo(12)
    const pill: GlassShape = { cx: 0, cy: 0, hx: 100, hy: 25, r: 25 }
    expect(sdBox(0, 25, pill)).toBeCloseTo(0)
    expect(sdBox(110, 0, pill)).toBeCloseTo(10)
  })

  it('smin: a plain min when far apart, a deeper join within k', () => {
    expect(smin(5, 40, MERGE_K)).toBe(5)
    expect(smin(5, 5, MERGE_K)).toBeLessThan(5)
    expect(smin(3, 7, 0)).toBe(3)
  })

  it('the name grows a neck into a neighbour within 16px; neighbours never merge with each other', () => {
    const a = circle(0, 0, 15.5)
    const b = circle(37, 0, 15.5) // 6px apart, as a side's objects
    expect(mergedDistance(18.5, 0, [a, b], null)).toBeCloseTo(3)
    // The name's object 6px below a: the gap is bridged (inside the union).
    const near: GlassShape = { cx: 0, cy: 15.5 + 6 + 18, hx: 120, hy: 18, r: 18 }
    expect(mergedDistance(0, 18.5, [a], near)).toBeLessThan(0)
    // 30px below: no bridge.
    const far: GlassShape = { cx: 0, cy: 15.5 + 30 + 18, hx: 120, hy: 18, r: 18 }
    expect(mergedDistance(0, 30.5, [a], far)).toBeGreaterThan(0)
  })

  it('a shape’s radius comes from its corners: a pill’s 9999px is half its height', () => {
    expect(shapeFromBox(box(10, 20, 110, 51), 9999)).toEqual({ cx: 60, cy: 35.5, hx: 50, hy: 15.5, r: 15.5 })
    expect(shapeFromBox(box(0, 0, 40, 40), 6).r).toBe(6)
  })
})

describe('Glass: joins between matched corners', () => {
  afterEach(() => vi.unstubAllGlobals())
  type Pixels = Uint8ClampedArray
  let drawn: Pixels[] = []
  beforeEach(() => {
    vi.stubGlobal('document', {
      createElement: () => ({
        getContext: () => ({
          createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
          putImageData: (i: { data: Pixels }) => drawn.push(i.data),
        }),
        toDataURL: () => '',
      }),
    })
  })
  const LAYERS = ['fill', 'edge', 'sheen', 'shadow'] as const
  type Draw = { width: number } & Record<(typeof LAYERS)[number], Pixels>
  const draw = (plate: GlassShape, other: GlassShape, o: { width: number; height: number; scale: number; k: number; depth?: number; edge: number; evenEdge?: boolean; shadow: { blur: number; y: number } | null }): Draw => {
    drawn = []
    renderMergeMasks({ plate, others: [other], ...o })
    return { width: Math.round(o.width * o.scale), fill: drawn[0], edge: drawn[1], sheen: drawn[2], shadow: drawn[3] }
  }
  // Two pieces side by side, as the app draws them: 0.47.4's round ones, and
  // matched ones with a round joining end. The bar is 12px apart by its token,
  // a fraction off it at a zoom; the header's one line 4 to 8px, 24 to 31 high.
  const PAD = 20
  const W = 60
  const pair = (gap: number, height: number, own: number | null): [GlassShape, GlassShape] =>
    [box(PAD, PAD, PAD + W, PAD + height), box(PAD + W + gap, PAD, PAD + 2 * W + gap, PAD + height)].map((b) => (own === null ? shapeFromBox(b, 999) : shapeFromBox(b, own, 999))) as [GlassShape, GlassShape]
  const CORNERS = [0, 8, 16, 28]
  const matched = (corners: number, height: number): number => MATCH * Math.min(corners, height / 2)
  const JOINS = [
    ...[12, 11.75, 12.25, 12.5].flatMap((gap) => [24, 31, 32, 37.25].map((height) => ({ gap, height, k: 30, depth: barNeckDepth(30, gap, 0.73) as number | undefined }))),
    ...[4, 5.75, 6, 6.25, 8].flatMap((gap) => [24, 29, 31].map((height) => ({ gap, height, k: MERGE_K, depth: undefined as number | undefined }))),
  ]

  it('guard: from the middle of one piece to the middle of the next, every pixel is 0.47.4’s, at every Corners', () => {
    for (const { gap, height, k, depth } of JOINS) {
      for (const [edge, shadow] of [[0.5, null], [1, { blur: 10, y: 3 }]] as const) {
        // 1x and 2x screens at 100% and 110%, and 2x at 90% (never below 1x).
        for (const scale of [1, 1.1, 1.8, 2, 2.2]) {
          const o = { width: 2 * (PAD + W) + gap, height: height + 2 * PAD, scale, k, depth, edge, shadow }
          const was = draw(...pair(gap, height, null), o)
          for (const corners of CORNERS) {
            const now = draw(...pair(gap, height, matched(corners, height)), o)
            let off = 0
            let ends = 0
            for (const layer of LAYERS) {
              for (let i = 3; i < was[layer].length; i += 4) {
                const x = ((((i - 3) / 4) % was.width) + 0.5) / scale
                const by = Math.abs(was[layer][i] - now[layer][i])
                if (x > PAD + W / 2 && x < PAD + W * 1.5 + gap) off = Math.max(off, by)
                else ends = Math.max(ends, by)
              }
            }
            // The free ends are the piece's own, so there is a difference to miss.
            expect([gap, height, scale, corners, off, ends > 40]).toEqual([gap, height, scale, corners, 0, true])
          }
        }
      }
    }
  }, 120_000)

  it('guard: each slope of a join turns back once, from the straight side to the middle, and nothing swells past the side', () => {
    for (const { gap, height, k, depth } of JOINS) {
      for (const corners of CORNERS) {
        const [plate, other] = pair(gap, height, matched(corners, height))
        const [a, b] = pair(gap, height, null)
        const middle = PAD + height / 2
        const top = (x: number, field = mergedField([other], plate, k, depth)): number => {
          let [lo, hi] = [0, height / 2 + 4]
          if (field(x, middle) > 0) return 0
          for (let i = 0; i < 40; i++) {
            const mid = (lo + hi) / 2
            if (field(x, middle - mid) <= 0) lo = mid
            else hi = mid
          }
          return lo
        }
        const ys = Array.from({ length: 280 }, (_, i) => top(PAD + W / 2 + i / 10)).slice(0, Math.floor((W / 2 + gap / 2) * 10))
        // 0.47.4 itself swells a hair at 24px high.
        const was = mergedField([b], a, k, depth)
        const most = Math.max(height / 2, ...Array.from({ length: 280 }, (_, i) => top(PAD + W / 2 + i / 10, was)))
        expect([gap, height, corners, Math.max(...ys) <= most + 1e-9]).toEqual([gap, height, corners, true])
        const way = ys.slice(1).map((y, i) => (Math.atan2(y - ys[i], 0.1) * 180) / Math.PI)
        let turned = 0
        let going = 0
        let far = way[0]
        for (const a of way) {
          if (going === 0 && Math.abs(a - far) >= 1.5) [going, far] = [Math.sign(a - far), a]
          else if ((a - far) * going > 0) far = a
          else if ((far - a) * going >= 1.5) [turned, going, far] = [turned + 1, -going, a]
        }
        expect([gap, height, corners, turned <= 1]).toEqual([gap, height, corners, true])
      }
    }
  })

  it('guard: pieces that overlap melt by their own corners, square ones not at all', () => {
    const bare = ({ join: _join, ...s }: GlassShape): GlassShape => s
    for (const corners of [0, 16, 28]) {
      const plate = shapeFromBox(box(20, 25.5, 130, 60.5), MATCH * 17.5, 999)
      const other = shapeFromBox(box(90, 0, 121, 31), matched(corners, 31), 999)
      const field = mergedField([other], plate)
      const direct = mergedField([bare(other)], bare(plate))
      for (let x = 0; x < 150; x += 2) for (let y = -8; y < 66; y += 2) {
        const union = Math.min(sdBox(x, y, plate), sdBox(x, y, other))
        expect(field(x, y)).toBe(corners === 0 ? union : direct(x, y))
      }
    }
  })

  it('guard: nothing jumps as a piece comes, goes or grows: an end turns from round to its own corner while the gap opens', () => {
    const own = (b: Box): GlassShape => shapeFromBox(b, (MATCH * (b.y1 - b.y0)) / 2, 999)
    const near = (fields: ((x: number, y: number) => number)[], x0: number, x1: number): void => {
      let last: number[] = []
      fields.forEach((field, n) => {
        const now: number[] = []
        for (let x = x0; x < x1; x += 2) for (let y = -4; y < 66; y += 2) now.push(field(x, y))
        const most = Math.max(0, ...now.map((d, i) => (last.length > 0 && Math.min(Math.abs(d), Math.abs(last[i])) < 2.5 ? Math.abs(d - last[i]) : 0)))
        // Each step moves an edge 0.25px.
        expect([n, most < 1 ? 'smooth' : most]).toEqual([n, 'smooth'])
        last = now
      })
    }
    // Side by side, from touching to 18px apart; and a name growing out under a button.
    near(Array.from({ length: 73 }, (_, i) => mergedField([own(box(80 + i / 4, 0, 140 + i / 4, 31))], own(box(20, 0, 80, 31)))), 50, 130)
    near(Array.from({ length: 280 }, (_, i) => mergedField([own(box(90, 0, 121, 31))], own(box(20, 25.5, 60 + i / 4, 60.5)))), 60, 150)
    // Apart, an end is the piece's own.
    const [a, b] = [own(box(0, 0, 60, 31)), own(box(72, 0, 132, 31))]
    const apart = mergedField([b], a)
    for (let x = 30; x < 100; x += 1) for (let y = -4; y < 36; y += 1) expect(apart(x, y)).toBe(Math.min(sdBox(x, y, a), sdBox(x, y, b)))
  })

  it('guard: round corners are drawn as they always were', () => {
    const [a, b] = [box(0, 0, 100, 31), box(106, 2, 137, 33)]
    expect(shapeFromBox(a, 999, 999)).toEqual(shapeFromBox(a, 999))
    for (const r of [999, 10, 0]) {
      const [p, q] = [shapeFromBox(a, 999), shapeFromBox(b, r)]
      const field = mergedField([q], p)
      for (let x = -10; x < 145; x += 2.5) for (let y = -8; y < 42; y += 2.5) {
        expect(field(x, y)).toBe(smin(sdBox(x, y, p), sdBox(x, y, q), MERGE_K))
        expect(mergedField([q], p, 30, 6.8)(x, y)).toBe(sminDepth(sdBox(x, y, p), sdBox(x, y, q), 30, 6.8))
        expect(mergedField([p, q], null)(x, y)).toBe(Math.min(sdBox(x, y, p), sdBox(x, y, q)))
      }
    }
  })
})

describe('Glass: an even edge', () => {
  afterEach(() => vi.unstubAllGlobals())
  let drawn: Uint8ClampedArray[] = []
  beforeEach(() => {
    vi.stubGlobal('document', {
      createElement: () => ({
        getContext: () => ({
          createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
          putImageData: (i: { data: Uint8ClampedArray }) => drawn.push(i.data),
        }),
        toDataURL: () => '',
      }),
    })
  })
  // Two round ends joined as in Thread view, 20px in from every side.
  const JOINS = [
    ['Thread view', 6, 31, MERGE_K, undefined],
  ] as const
  const SHADOW = { blur: 10, y: 3 }
  const draw = (gap: number, h: number, k: number, depth: number | undefined, scale: number, evenEdge?: boolean): { w: number; fill: Uint8ClampedArray; edge: Uint8ClampedArray; shadow: Uint8ClampedArray } => {
    drawn = []
    const width = 160 + gap
    renderMergeMasks({
      plate: shapeFromBox(box(20, 20, 80, 20 + h), 999),
      others: [shapeFromBox(box(80 + gap, 20, 140 + gap, 20 + h), 999)],
      width, height: h + 40, scale, k, depth, edge: 1, evenEdge, shadow: SHADOW,
    })
    return { w: Math.round(width * scale), fill: drawn[0], edge: drawn[1], shadow: drawn[3] }
  }
  /** px of outline on a line straight down at x. */
  const inkAt = (m: { w: number; edge: Uint8ClampedArray }, x: number, scale: number): number => {
    let sum = 0
    for (let i = Math.floor(x * scale); i * 4 < m.edge.length; i += m.w) sum += m.edge[i * 4 + 3] / 255
    return sum / scale
  }

  it.each(JOINS)('guard: the neck stays open: its outline is 1px top and bottom, as along the sides (%s)', (_name, gap, h, k, depth) => {
    for (const scale of [1, 2]) {
      const middle = 80 + gap / 2
      const even = draw(gap, h, k, depth, scale, true)
      expect(inkAt(even, 50, scale)).toBeCloseTo(2, 1)
      expect(Math.abs(inkAt(even, middle, scale) - 2)).toBeLessThan(0.35)
      // What it mends: without it the outline fills the neck.
      expect(inkAt(draw(gap, h, k, depth, scale), middle, scale)).toBeGreaterThan(6)
      // Nothing of it in the very middle.
      expect(even.edge[(Math.floor((20 + h / 2) * scale) * even.w + Math.floor(middle * scale)) * 4 + 3]).toBe(0)
    }
  })

  it.each(JOINS)('guard: it changes only the outline, only in the neck, and never adds to it (%s)', (_name, gap, h, k, depth) => {
    for (const scale of [1, 2]) {
      const was = draw(gap, h, k, depth, scale)
      const now = draw(gap, h, k, depth, scale, true)
      expect(now.fill).toEqual(was.fill)
      expect(now.shadow).toEqual(was.shadow)
      let added = 0
      let outside = 0
      for (let i = 3; i < was.edge.length; i += 4) {
        added = Math.max(added, now.edge[i] - was.edge[i])
        const x = ((((i - 3) / 4) % was.w) + 0.5) / scale
        if (x < 80 - h / 2 || x > 80 + gap + h / 2) outside = Math.max(outside, Math.abs(now.edge[i] - was.edge[i]))
      }
      expect([added, outside]).toEqual([0, 0])
    }
  })
})

describe('Terminal: the joined bar', () => {
  // The stacked header: the objects' row (y 12–40) over the name's object,
  // which starts on their bottom hairline (y 39).
  const row = (x0: number, x1: number): Box => box(x0, 12, x1, 40)
  const plate = box(200, 39, 440, 76)

  it('joins an object the name comes within 16px of, and snaps the name out under it', () => {
    const others = [row(150, 186), row(20, 144), row(560, 600)]
    const bar = joinBar(plate, others, { cut: 5 })
    expect(bar).not.toBeNull()
    // 14px away: joined. Its neighbour 6px further on joins with it, so a
    // side's objects join as one. The right one, 120px away, stays apart.
    expect(bar!.joined).toEqual([0, 1])
    expect(bar!.plate.x0).toBe(20)
    expect(bar!.plate.x1).toBe(440)
  })

  it('joins closer than 16px, as Glass merges', () => {
    expect(joinBar(plate, [row(150, 184)], { cut: 5 })).toBeNull()
    expect(joinBar(plate, [row(150, 185)], { cut: 5 })?.joined).toEqual([0])
  })

  it('draws one outline, square inside and cut at every outer corner, never rounded', () => {
    const bar = joinBar(plate, [row(150, 186), row(20, 144)], { cut: 5 })!
    expect(bar.path.match(/M/g)).toHaveLength(1)
    expect(bar.path).not.toMatch(/[ACQSTacqst]/)
    const [loop] = unionLoops(bar.rects)
    // An L: the objects' row over the left of the name's object.
    expect(loop).toHaveLength(6)
    const cut = chamferLoop(loop, 5)
    // Five outer corners cut (two points each), one inner corner square.
    expect(cut).toHaveLength(5 * 2 + 1)
  })

  it('one hairline where two pieces meet, not two borders', () => {
    const bar = joinBar(plate, [row(150, 186), row(20, 144)], { cut: 5 })!
    // Between the two objects: the 6px gap filled, a 1px line at its middle.
    const v = bar.dividers.filter((d) => d.x1 - d.x0 === 1)
    expect(v).toHaveLength(1)
    expect((v[0].x0 + v[0].x1) / 2).toBe(147)
    // Along the objects' bottom edge, across the run of them.
    const hz = bar.dividers.filter((d) => d.y1 - d.y0 === 1)
    expect(hz).toEqual([{ x0: 20, y0: 39, x1: 186, y1: 40 }])
    // The gap between them is part of the bar.
    expect(bar.rects).toContainEqual({ x0: 144, y0: 12, x1: 150, y1: 40 })
  })

  it('in one line, joins the objects either side into one segmented bar', () => {
    const name = box(200, 8, 330, 36)
    const left = box(184, 8, 192, 36) // 8px off, as the row's column gap
    const right = box(345, 8, 380, 36) // 15px off
    const bar = joinBar(name, [left, right], { cut: 5 })!
    expect(bar.joined).toEqual([0, 1])
    expect(bar.path.match(/M/g)).toHaveLength(1)
    // A straight bar: four corners, all cut.
    expect(unionLoops(bar.rects)[0]).toHaveLength(4)
    expect(bar.dividers.map((d) => (d.x0 + d.x1) / 2)).toEqual([196, 337.5])
    expect(joinBar(name, [box(347, 8, 380, 36)], { cut: 5 })).toBeNull()
  })

  it('a corner never cuts more than half an edge', () => {
    const path = unionPath([box(0, 0, 6, 40)], 5)
    expect(path).toBe('M0 3L3 0L3 0L6 3L6 37L3 40L3 40L0 37Z')
  })
})
