// The squircle mask images: a continuous corner (superellipse, k 1.6) drawn as
// two cubic Béziers per corner, for engines without corner-shape. One
// generator (scripts/squircle-svg.mjs) writes them, and the style build emits
// them as custom properties, so no path is ever written by hand.
//
// The reference: the true curve |1 − x|^n + |1 − y|^n = 1 with n = 2^1.6,
// sampled as x = 1 − cos(t)^(2/n), y = 1 − sin(t)^(2/n) at t = i·π/16. The
// drawn path must pass within 0.01px of every sampled point at r 16, 24 and
// 42 (measured to the curve, not to the point at the same parameter).

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import {
  SQUIRCLE_A,
  SQUIRCLE_K,
  SQUIRCLE_M,
  SQUIRCLE_RING_ROLES,
  SQUIRCLE_SLICE,
  squircleCustomProperties,
  squircleFillSvg,
  squirclePath,
  squircleRingSvg,
  svgDataUrl,
} from '../../../scripts/squircle-svg.mjs'

const repo = join(__dirname, '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')

// ── The golden points (unit corner, r = 1, then scaled) ───────────────────

const UNIT: [number, number][] = [
  [0, 1],
  [0.0127187865, 0.6598032091],
  [0.050894285, 0.4693883073],
  [0.1146431879, 0.3214364537],
  [0.2043956759, 0.2043956759],
  [0.3214364537, 0.1146431879],
  [0.4693883073, 0.050894285],
  [0.6598032091, 0.0127187865],
  [1, 0],
]
const SCALED: Record<number, [number, number][]> = {
  16: [
    [0, 16], [0.2035, 10.5569], [0.8143, 7.5102], [1.8343, 5.143], [3.2703, 3.2703],
    [5.143, 1.8343], [7.5102, 0.8143], [10.5569, 0.2035], [16, 0],
  ],
  24: [
    [0, 24], [0.3053, 15.8353], [1.2215, 11.2653], [2.7514, 7.7145], [4.9055, 4.9055],
    [7.7145, 2.7514], [11.2653, 1.2215], [15.8353, 0.3053], [24, 0],
  ],
  42: [
    [0, 42], [0.5342, 27.7117], [2.1376, 19.7143], [4.815, 13.5003], [8.5846, 8.5846],
    [13.5003, 4.815], [19.7143, 2.1376], [27.7117, 0.5342], [42, 0],
  ],
}

// ── Path reading and geometry ─────────────────────────────────────────────

type Pt = [number, number]
type Seg = { kind: 'C'; pts: [Pt, Pt, Pt, Pt] } | { kind: 'L'; pts: [Pt, Pt] }

/** The segments of a path written as "M x y C … L … Z", spaces between numbers. */
function segments(d: string): Seg[] {
  const tok = d.trim().split(/\s+/)
  const out: Seg[] = []
  let i = 0
  let at: Pt = [0, 0]
  let start: Pt = [0, 0]
  const num = (): number => {
    const v = Number(tok[i++])
    if (!Number.isFinite(v)) throw new Error(`not a number at ${i - 1}: ${tok[i - 1]}`)
    return v
  }
  while (i < tok.length) {
    const cmd = tok[i++]
    if (cmd === 'M') {
      at = [num(), num()]
      start = at
    } else if (cmd === 'C') {
      const p1: Pt = [num(), num()]
      const p2: Pt = [num(), num()]
      const p3: Pt = [num(), num()]
      out.push({ kind: 'C', pts: [at, p1, p2, p3] })
      at = p3
    } else if (cmd === 'L') {
      const p: Pt = [num(), num()]
      out.push({ kind: 'L', pts: [at, p] })
      at = p
    } else if (cmd === 'Z') {
      out.push({ kind: 'L', pts: [at, start] })
      at = start
    } else throw new Error(`unexpected command ${cmd}`)
  }
  return out
}

function cubicAt([p0, p1, p2, p3]: [Pt, Pt, Pt, Pt], t: number): Pt {
  const u = 1 - t
  const a = u * u * u
  const b = 3 * u * u * t
  const c = 3 * u * t * t
  const e = t * t * t
  return [a * p0[0] + b * p1[0] + c * p2[0] + e * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + e * p3[1]]
}

/** Each cubic sampled at `n` + 1 even parameter values, joined. */
function polyline(cubics: [Pt, Pt, Pt, Pt][], n = 2000): Pt[] {
  const pts: Pt[] = []
  for (const c of cubics) for (let k = 0; k <= n; k++) pts.push(cubicAt(c, k / n))
  return pts
}

function distToSegment(p: Pt, a: Pt, b: Pt): number {
  const dx = b[0] - a[0]
  const dy = b[1] - a[1]
  const len2 = dx * dx + dy * dy
  const t = len2 === 0 ? 0 : Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2))
  return Math.hypot(p[0] - (a[0] + t * dx), p[1] - (a[1] + t * dy))
}

function distToPolyline(p: Pt, line: Pt[]): number {
  let best = Infinity
  for (let k = 1; k < line.length; k++) best = Math.min(best, distToSegment(p, line[k - 1], line[k]))
  return best
}

const scale = (c: [Pt, Pt, Pt, Pt], s: number): [Pt, Pt, Pt, Pt] => c.map(([x, y]) => [x * s, y * s]) as [Pt, Pt, Pt, Pt]

/** The path inside an SVG document's d attribute. */
const dOf = (svg: string): string => {
  const m = /\sd='([^']+)'/.exec(svg)
  if (!m) throw new Error(`no d in ${svg}`)
  return m[1]
}
const decode = (url: string): string => {
  const m = /^url\("data:image\/svg\+xml,(.*)"\)$/.exec(url)
  if (!m) throw new Error(`not an svg data url: ${url.slice(0, 60)}`)
  return decodeURIComponent(m[1])
}

// ── The constants ─────────────────────────────────────────────────────────

describe('the curve constants', () => {
  it('guard: k 1.6, the 45° point m, and the final handle a = 0.7211', () => {
    expect(SQUIRCLE_K).toBe(1.6)
    expect(SQUIRCLE_A).toBe(0.7211)
    expect(SQUIRCLE_M).toBeCloseTo(0.2043956759, 9)
    expect(SQUIRCLE_SLICE).toBe(48)
  })

  it('guard: the golden points are the true curve (recomputed in double precision, ±0.0001)', () => {
    const n = 2 ** 1.6
    UNIT.forEach(([gx, gy], i) => {
      const t = (i * Math.PI) / 16
      const x = 1 - Math.max(0, Math.cos(t)) ** (2 / n)
      const y = 1 - Math.max(0, Math.sin(t)) ** (2 / n)
      // Exactness of the curve: (1 − x)^n + (1 − y)^n = 1.
      expect(Math.abs((1 - x) ** n + (1 - y) ** n - 1)).toBeLessThan(1e-9)
      expect([i, Math.abs(x - gx) < 1e-6, Math.abs(y - gy) < 1e-6]).toEqual([i, true, true])
      for (const r of [16, 24, 42]) {
        const [sx, sy] = SCALED[r][i]
        expect([r, i, Math.abs(x * r - sx) <= 1e-4, Math.abs(y * r - sy) <= 1e-4]).toEqual([r, i, true, true])
      }
    })
  })
})

// ── The fill image ────────────────────────────────────────────────────────

describe('the fill image (100 × 100, slice 48)', () => {
  const FILL =
    'M 0 48 C 0 34.613 0 19.622 9.811 9.811 C 19.622 0 34.613 0 48 0 L 52 0 ' +
    'C 65.387 0 80.378 0 90.189 9.811 C 100 19.622 100 34.613 100 48 L 100 52 ' +
    'C 100 65.387 100 80.378 90.189 90.189 C 80.378 100 65.387 100 52 100 L 48 100 ' +
    'C 34.613 100 19.622 100 9.811 90.189 C 0 80.378 0 65.387 0 52 Z'

  it('guard: is the published path, written from a = 0.7211 (48a = 34.613)', () => {
    expect(squirclePath()).toBe(FILL)
    expect(dOf(squircleFillSvg())).toBe(FILL)
    // Starts at the left edge, and the 45° point is (48m, 48m).
    expect(FILL.startsWith('M 0 48')).toBe(true)
    const tl = (segments(FILL)[0].pts as [Pt, Pt, Pt, Pt])[3]
    expect(Math.abs(tl[0] - 48 * SQUIRCLE_M)).toBeLessThan(0.001)
    expect(Math.abs(tl[1] - 48 * SQUIRCLE_M)).toBeLessThan(0.001)
  })

  it('guard: its corner passes within 0.01px of every golden point at r 16, 24 and 42', () => {
    const segs = segments(squirclePath())
    const corner = segs.slice(0, 2).map((s) => {
      expect(s.kind).toBe('C')
      return s.pts as [Pt, Pt, Pt, Pt]
    })
    for (const r of [16, 24, 42]) {
      // One slice unit is r / 48 px.
      const line = polyline(corner.map((c) => scale(c, r / SQUIRCLE_SLICE)))
      const worst = Math.max(...SCALED[r].map((p) => distToPolyline(p, line)))
      expect([r, worst <= 0.01]).toEqual([r, true])
    }
  })

  it('guard: all four corners are the same curve, mirrored', () => {
    const segs = segments(squirclePath())
    const cubics = segs.filter((s) => s.kind === 'C').map((s) => s.pts as [Pt, Pt, Pt, Pt])
    expect(cubics).toHaveLength(8)
    const tl = polyline(cubics.slice(0, 2), 400)
    const mirrors: [string, (p: Pt) => Pt, [Pt, Pt, Pt, Pt][]][] = [
      ['tr', ([x, y]) => [100 - x, y], cubics.slice(2, 4)],
      ['br', ([x, y]) => [100 - x, 100 - y], cubics.slice(4, 6)],
      ['bl', ([x, y]) => [x, 100 - y], cubics.slice(6, 8)],
    ]
    for (const [name, flip, cs] of mirrors) {
      const line = polyline(cs, 400)
      const worst = Math.max(...tl.filter((_, k) => k % 50 === 0).map((p) => distToPolyline(flip(p), line)))
      expect([name, worst < 0.002]).toEqual([name, true])
    }
  })
})

// ── The rings ─────────────────────────────────────────────────────────────

describe('the edge rings: one per radius role', () => {
  it('guard: the roles and their default radii (comp already applied)', () => {
    expect(SQUIRCLE_RING_ROLES.map((r) => [r.role, r.radius])).toEqual([
      ['box', 24],
      ['multiline', 18],
      ['menu', 16],
      ['control', 10],
      ['cell', 8],
    ])
  })

  it('guard: each ring draws a 1px edge at its role radius (±0.05px), inset by half its stroke', () => {
    for (const { role, radius } of SQUIRCLE_RING_ROLES) {
      const svg = squircleRingSvg(radius)
      const w = Number(/stroke-width='([0-9.]+)'/.exec(svg)?.[1])
      expect([role, /fill='none'/.test(svg)]).toEqual([role, true])
      const px = (w * radius) / SQUIRCLE_SLICE
      expect([role, Math.abs(px - 1) <= 0.05]).toEqual([role, true])
      // The centreline sits w / 2 in, so the stroke's outer edge is the box edge.
      const first = segments(dOf(svg))[0].pts[0]
      expect([role, Math.abs(first[0] - w / 2) < 0.002, first[1]]).toEqual([role, true, 48])
    }
  })

  it('guard: the box ring is the published path', () => {
    expect(dOf(squircleRingSvg(24))).toBe(
      'M 1 48 C 1 34.892 1 20.213 10.607 10.607 C 20.213 1 34.892 1 48 1 L 52 1 ' +
        'C 65.108 1 79.787 1 89.393 10.607 C 99 20.213 99 34.892 99 48 L 99 52 ' +
        'C 99 65.108 99 79.787 89.393 89.393 C 79.787 99 65.108 99 52 99 L 48 99 ' +
        'C 34.892 99 20.213 99 10.607 89.393 C 1 79.787 1 65.108 1 52 Z',
    )
    expect(/stroke-width='2'/.test(squircleRingSvg(24))).toBe(true)
  })
})

// ── The custom properties the build emits ────────────────────────────────

describe('the generated custom properties', () => {
  const generated = read('src/renderer/styles.generated.css')

  it('guard: the generator names --sq-fill and one --sq-ring-<role> per role', () => {
    const props = squircleCustomProperties()
    expect(props.map(([name]) => name)).toEqual([
      '--sq-fill',
      '--sq-ring-box',
      '--sq-ring-multiline',
      '--sq-ring-menu',
      '--sq-ring-control',
      '--sq-ring-cell',
    ])
    expect(decode(props[0][1])).toBe(squircleFillSvg())
    SQUIRCLE_RING_ROLES.forEach(({ radius }, i) => expect(decode(props[i + 1][1])).toBe(squircleRingSvg(radius)))
  })

  it('guard: the data URLs are safe inside url("…") and decode back', () => {
    for (const [name, value] of squircleCustomProperties()) {
      const body = value.slice('url("'.length, -'")'.length)
      expect([name, /["<>#\s]/.test(body.replace(/%20/g, ''))]).toEqual([name, false])
      expect(svgDataUrl(decode(value))).toBe(body)
    }
  })

  it('guard: the generated styles carry each one exactly as the generator writes it, on :root', () => {
    for (const [name, value] of squircleCustomProperties()) {
      const decls = generated.split('\n').filter((l) => l.trim().startsWith(`${name}:`))
      expect([name, decls.map((l) => l.trim())]).toEqual([name, [`${name}: ${value};`]])
    }
    const at = generated.indexOf('  --sq-fill:')
    const open = generated.lastIndexOf('{', at)
    expect(generated.slice(generated.lastIndexOf('\n', open) + 1, open).trim()).toBe(':root')
    expect(read('scripts/build-styles.mjs')).toMatch(/from '\.\/squircle-svg\.mjs'/)
  })

  it('guard: no source writes a squircle path by hand', () => {
    for (const p of ['src/renderer/corners-squircle.css', 'src/renderer/globals.css', 'styles/glass/overrides.css']) {
      const text = read(p)
      expect([p, /data:image\/svg\+xml/.test(text) && /9\.811|34\.613/.test(text)]).toEqual([p, false])
    }
  })
})
