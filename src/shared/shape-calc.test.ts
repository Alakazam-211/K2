// The shape calculator against its golden numbers (shape-calc.golden.json).
//
// shape-calc.mjs, its types, its golden numbers and this test are one bundle:
// copy all four together and run this test unedited. Curve points compare
// within 0.0001; markup, paths and conditions compare as exact text. The
// golden markup is the approved drawing's own output, so a difference here is
// a change in what people see, never a number to refresh.

import { describe, expect, it, vi } from 'vitest'
import golden from './shape-calc.golden.json'
import * as calc from './shape-calc.mjs'
import type { AvatarOptions, AvatarShape, ShapeFacts } from './shape-calc.mjs'

const TOLERANCE = 0.0001
const SHADOW = '0 1px 3px rgba(0, 0, 0, 0.18)'
const LIGHT = 'inset 0 1px 0 rgba(255, 255, 255, 0.85)'
const base = { id: 'a1', size: 74, fill: '#ff9f0a', rim: { width: 1, color: 'var(--edge)' }, highlight: LIGHT }

type Pt = [number, number]
const RADII = [16, 24, 42] as const
const goldenPoints = (r: 1 | 16 | 24 | 42): Pt[] => golden.curve[r] as Pt[]

/** Points along a path of M, C, L and Z commands, `per` to a curve. */
function points(d: string, per = 400): Pt[] {
  const t = d.match(/[A-Z]|-?[\d.]+/g) ?? []
  const out: Pt[] = []
  let x = 0
  let y = 0
  let i = 0
  const n = (): number => parseFloat(t[i++])
  while (i < t.length) {
    const c = t[i++]
    if (c === 'M' || c === 'L') {
      x = n()
      y = n()
      out.push([x, y])
    } else if (c === 'C') {
      const p = [x, y, n(), n(), n(), n(), n(), n()]
      for (let k = 1; k <= per; k++) {
        const u = k / per
        const v = 1 - u
        const b = [v * v * v, 3 * v * v * u, 3 * v * u * u, u * u * u]
        const at = (j: number): number => b[0] * p[j] + b[1] * p[2 + j] + b[2] * p[4 + j] + b[3] * p[6 + j]
        out.push([at(0), at(1)])
      }
      x = p[6]
      y = p[7]
    } else expect(c).toBe('Z')
  }
  return out
}

/** The distance from a point to a line of joined points. */
function distance([px, py]: Pt, line: Pt[]): number {
  let best = Infinity
  for (let k = 1; k < line.length; k++) {
    const [ax, ay] = line[k - 1]
    const dx = line[k][0] - ax
    const dy = line[k][1] - ay
    const len2 = dx * dx + dy * dy
    const t = len2 ? Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / len2)) : 0
    best = Math.min(best, Math.hypot(px - ax - t * dx, py - ay - t * dy))
  }
  return best
}

describe('constants', () => {
  it.each(Object.entries(golden.constants))('guard: %s', (name, value) => {
    const got = (calc as unknown as Record<string, number>)[name]
    // N and M are worked out; the rest are written down, so they match exactly.
    if (name === 'N' || name === 'M') expect(Math.abs(got - value)).toBeLessThan(1e-9)
    else expect(got).toBe(value)
  })
})

describe('the curve', () => {
  it('guard: the golden points are the true curve, from the constants', () => {
    for (const r of [1, ...RADII] as const) {
      expect(goldenPoints(r)).toHaveLength(9)
      goldenPoints(r).forEach(([gx, gy], i) => {
        const t = (i * Math.PI) / 16
        const x = r * (1 - Math.pow(Math.max(0, Math.cos(t)), 2 / calc.N))
        const y = r * (1 - Math.pow(Math.max(0, Math.sin(t)), 2 / calc.N))
        expect([r, i, Math.abs(x - gx) <= TOLERANCE, Math.abs(y - gy) <= TOLERANCE]).toEqual([r, i, true, true])
      })
    }
  })

  it('guard: both outlines pass within 0.01px of every golden point', () => {
    for (const r of RADII) {
      const corner = points(calc.squirclePath({ size: 2 * r, span: r }), 2000)
      const picture = points(calc.avatarPath(2 * r), 2000)
      for (const p of goldenPoints(r)) {
        expect([r, p, distance(p, corner) <= 0.01, distance(p, picture) <= 0.01]).toEqual([r, p, true, true])
      }
    }
  })

  it.each(golden.path)('guard: the outline, $options', ({ options, d }) => {
    expect(calc.squirclePath(options)).toBe(d)
  })

  it('guard: the outline is a 100 unit box with 48 unit corners unless asked', () => {
    expect(calc.squirclePath()).toBe(calc.squirclePath({ size: 100, span: 48, inset: 0 }))
  })
})

describe('the rule', () => {
  it.each(golden.rule)('guard: $name is $result', ({ shape, result }) => {
    expect(calc.classifyShape(shape as ShapeFacts)).toBe(result)
  })

  it('guard: a size that is not a number is unknown, and a signal dot needs no size', () => {
    for (const width of [undefined, null, NaN, Infinity]) expect(calc.classifyShape({ width, height: 64, fullyRound: true })).toBe('matched')
    expect(calc.classifyShape({ isSignal: true })).toBe('circle')
  })
})

describe('the native condition', () => {
  it('guard: with nobody held and with one engine held, word for word', () => {
    expect(calc.nativeCondition('')).toBe(golden.nativeCondition.nobody)
    expect(calc.nativeCondition(golden.nativeCondition.held)).toBe(golden.nativeCondition.withoutTheHeld)
  })

  it('guard: unasked, it follows HELD_ENGINES', () => {
    expect(calc.nativeCondition()).toBe(calc.nativeCondition(calc.HELD_ENGINES))
  })
})

describe('pictures: golden output', () => {
  it.each(golden.picture)('guard: $name', ({ options, layers, svg }) => {
    expect(calc.avatarLayers(options as AvatarOptions)).toEqual(layers)
    expect(calc.avatarSvg(options as AvatarOptions & { id: string })).toBe(svg)
  })

  it.each(golden.shadowBox)('guard: the shadow box, $shape', ({ shape, shadow, style }) => {
    expect(calc.avatarShadowBox(shape as AvatarShape, shadow)).toEqual(style)
  })
})

describe('pictures: how the drawing behaves', () => {
  it('guard: the outline follows the true curve within 0.01px, at every size and inset', () => {
    const n = Math.pow(2, 1.6)
    for (const size of [48, 50, 64, 72, 74]) {
      for (const inset of [-4, -1, 0, 1]) {
        const r = size / 2 - inset
        let worst = 0
        for (const [px, py] of points(calc.avatarPath(size, 'squircle', inset))) {
          const x = Math.abs(px - size / 2) / r
          const y = Math.abs(py - size / 2) / r
          const f = Math.pow(x, n) + Math.pow(y, n) - 1
          const g = Math.hypot(n * Math.pow(x, n - 1), n * Math.pow(y, n - 1))
          worst = Math.max(worst, (Math.abs(f) / g) * r)
        }
        expect([size, inset, worst < 0.01]).toEqual([size, inset, true])
      }
    }
  })

  it('guard: Round is a true circle', () => {
    expect(calc.avatarPath(74, 'round')).toBe('M 0 37 A 37 37 0 0 1 74 37 A 37 37 0 0 1 0 37 Z')
  })

  it('guard: the highlight is one closed crescent over the top half, as deep as its offset', () => {
    const d = calc.avatarHighlight(74, 'squircle', 1, 1, 0)
    expect(d.match(/M/g)).toHaveLength(1)
    const p = points(d)
    expect(p.every(([, y]) => y <= 38 + 1e-6)).toBe(true)
    const mid = p.filter(([x]) => Math.abs(x - 37) < 1e-6).map(([, y]) => y)
    expect([Math.min(...mid), Math.max(...mid)]).toEqual([1, 2])
  })

  it("guard: the shadow keeps the theme's numbers and grows the spread by 1px", () => {
    expect(calc.avatarShadowBox('squircle', SHADOW).boxShadow).toBe('0 1px 3px 1px rgba(0, 0, 0, 0.18)')
    expect(calc.avatarShadowBox('round', `0 2px 5px 3px var(--a), ${LIGHT}, 0 1px red`).boxShadow).toBe('0 2px 5px 4px var(--a), 0 1px 0 1px red')
    expect(calc.avatarShadowBox('squircle', 'none').boxShadow).toBe('none')
    expect(calc.avatarShadowBox('round', SHADOW).borderRadius).toBe('50%')
  })

  it('guard: markup is safe: one id, escaped values, no way out of a style', () => {
    const s = calc.avatarSvg({ ...base, photo: 'https://example.com/a.png?x=1&y="><script>', fill: 'red;background:url(x)}' })
    expect(s.match(/ id="/g)).toHaveLength(1)
    expect(s).not.toContain('<script>')
    expect(s).not.toContain(';background')
    for (const id of [undefined, '', ':r1:', 'a b', 'a"b']) expect(() => calc.avatarSvg({ ...base, id: id as string })).toThrow(/letters, digits/)
  })

  it('guard: a highlight layer with no vertical offset draws nothing, not an empty path', () => {
    const s = calc.avatarSvg({ ...base, highlight: `inset 0 0 0 1px red, ${LIGHT}` })
    expect(s).not.toContain('d=""')
    expect(s).not.toContain('red')
    expect(s).toContain('rgba(255, 255, 255, 0.85)')
  })

  it('guard: the colour under a photo stays at least 1px inside the edge, rim or not', () => {
    const at = (inset: number): string => `d="${calc.avatarPath(74, 'squircle', inset)}" style="fill:#ff9f0a"`
    const photo = 'data:image/png;base64,AAAA'
    expect(calc.avatarSvg({ ...base, photo })).toContain(at(1))
    expect(calc.avatarSvg({ ...base, photo, rim: undefined })).toContain(at(1))
    expect(calc.avatarSvg({ ...base, photo, rim: { width: 2, color: 'red' } })).toContain(at(2))
  })

  it('guard: an unresolved shadow is an error, not a solid ring', () => {
    expect(() => calc.avatarShadowBox('squircle', 'var(--shadow)')).toThrow(/resolved/)
    expect(() => calc.avatarShadowBox('squircle', `${SHADOW}, var(--shadow)`)).toThrow(/resolved/)
    expect(() => calc.avatarShadowBox('squircle', '0 1px var(--blur) red')).toThrow(/resolved/)
    expect(() => calc.avatarSvg({ ...base, highlight: 'var(--sheen)' })).toThrow(/resolved/)
  })

  it('guard: avatarLayers gives the same pieces avatarSvg draws, and a ring changes only the ring', () => {
    const photo = 'https://example.com/a.png'
    const l = calc.avatarLayers({ ...base, photo })
    const s = calc.avatarSvg({ ...base, photo })
    for (const d of [l.clip, l.body.d, l.rim?.d, ...l.highlights.map((h) => h.d)]) expect(s).toContain(`d="${d}"`)
    expect(l.photo).toBe(photo)
    expect(l.ring).toBeNull()
    const ringed = calc.avatarLayers({ ...base, photo, ring: { color: 'blue' } })
    expect({ ...ringed, ring: null }).toEqual(l)
    expect(ringed.ring?.d).toBe(calc.avatarBand(74, 'squircle', -4, 2))
  })

  it("guard: readAvatarGlass reads a theme's variables, and leaves the rim's colour live", () => {
    const vars: Record<string, string> = { '--sheen': ` ${LIGHT}`, '--shade': SHADOW, '--edge-width': '2px' }
    vi.stubGlobal('getComputedStyle', () => ({ getPropertyValue: (name: string) => vars[name] ?? '' }))
    try {
      const el = {} as Element
      expect(calc.readAvatarGlass(el, { rim: '--edge', highlight: '--sheen', shadow: '--shade', rimWidth: '--edge-width' })).toEqual({
        rim: { width: 2, color: 'var(--edge)' },
        highlight: LIGHT,
        shadow: SHADOW,
      })
      expect(calc.readAvatarGlass(el, { rim: '--edge', highlight: '--none' })).toEqual({ rim: { width: 1, color: 'var(--edge)' }, highlight: '', shadow: 'none' })
    } finally {
      vi.unstubAllGlobals()
    }
  })
})
