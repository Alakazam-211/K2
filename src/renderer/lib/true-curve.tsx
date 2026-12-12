// Large pictures take the squircle's true curve where the engine can't draw it.
//
// Below the shared size rule (classifyShape) a matched round corner passes for
// the curve; from it up, a picture's sides read as flat. So a picture that big
// carries its curve with it, as a clip, and corners-true-curve.css puts the clip
// on exactly where matched corners show. Everywhere else (Round, Terminal, an
// engine with corner-shape, a Garden) nothing reads it and the picture is drawn
// as it always was.
//
// The clip is in percentages, so one polygon fits every size and follows the
// app's zoom. It is the picture's own edge: the colour, the photo, the initials
// and anything that hangs outside it stay ordinary HTML.

import type { CSSProperties } from 'react'
import { N, avatarLayers, classifyShape } from '@shared/shape-calc.mjs'

/** Points per quarter: no chord is more than 0.02px off the curve at 72px. */
const STEPS = 36

function curvePolygon(): string {
  const points: string[] = []
  for (let i = 0; i < 4 * STEPS; i++) {
    const t = (i / (4 * STEPS)) * 2 * Math.PI
    const [x, y] = [Math.sin(t), -Math.cos(t)]
    // |x|^n + |y|^n = 1, along this ray from the middle.
    const r = (Math.abs(x) ** N + Math.abs(y) ** N) ** (-1 / N)
    points.push(`${(50 + 50 * r * x).toFixed(2)}% ${(50 + 50 * r * y).toFixed(2)}%`)
  }
  return `polygon(${points.join(', ')})`
}
const CURVE = curvePolygon()

/** Whether a fully round picture this big is drawn with the true curve. */
export function takesTrueCurve(size: number): boolean {
  return classifyShape({ width: size, height: size, fullyRound: true, hasText: true }) === 'true-curve'
}

/** The mark and the clip for a round picture `size` px across; nothing for a
 *  smaller one. Spread `attrs` on the element that has the picture's edge, and
 *  `style` into its style. `border`: the width of its CSS border, px; it draws
 *  a <TrueCurveBorder> inside it. */
export function trueCurve(size: number, border = 0): { attrs: { 'data-k2-true-curve'?: string }; style: CSSProperties } {
  if (!takesTrueCurve(size)) return { attrs: {}, style: {} }
  if (border === 0) return { attrs: { 'data-k2-true-curve': '' }, style: { '--k2-true-curve': CURVE } as CSSProperties }
  return { attrs: { 'data-k2-true-curve': 'border' }, style: { '--k2-true-curve': CURVE, '--k2-true-curve-border': `${border}px` } as CSSProperties }
}

/** The picture's own border on the true curve, drawn inside it. A CSS border
 *  can't follow the clip, so where the clip is on this stands in for it, and
 *  padding holds the border's room. Hidden until then. */
export function TrueCurveBorder({ size, width, color }: { size: number; width: number; color: string }): React.JSX.Element | null {
  if (!takesTrueCurve(size)) return null
  const rim = avatarLayers({ size, fill: color, rim: { width, color } }).rim
  if (!rim) return null
  return (
    <svg
      data-k2-true-curve-border=""
      aria-hidden="true"
      focusable="false"
      width={size}
      height={size}
      viewBox={`0 0 ${size} ${size}`}
      style={{ display: 'none', position: 'absolute', top: 0, left: 0, pointerEvents: 'none' }}
    >
      <path d={rim.d} fillRule="evenodd" style={{ fill: rim.fill }} />
    </svg>
  )
}
