// Glass's continuous corner: the curve, its path, and the plain radius that
// matches it (no dependencies).
//
// Glass draws continuous corners (a superellipse, k 1.6) with corner-shape
// where the engine has it. Where it doesn't, an ordinary round corner at
// SQUIRCLE_MATCH of the radius stands in (scripts/build-styles.mjs,
// src/renderer/corners-squircle-match.css). squirclePath writes the curve
// itself as an SVG path, for a shape that needs the true outline. Never write
// one of these paths by hand: change a constant here.
//
// The curve, in a unit corner square with the sharp vertex at the origin and
// x and y measured inward along the two edges:
//     |1 − x|^n + |1 − y|^n = 1,   n = 2^k,   k = 1.6
// It runs from (0, 1) to (1, 0) and crosses the diagonal at (m, m), with
// m = 1 − 2^(−1/n). It is drawn as two symmetric cubic Béziers meeting there:
//     (0, 1) (0, a) (0, 2m) (m, m)   then   (m, m) (2m, 0) (a, 0) (1, 0)
// The first and last handles lie on the edges, so the curve is tangent to the
// sides, and (0, 2m), (m, m), (2m, 0) lie on one line, so the two cubics join
// smoothly. a = 0.7211 minimises the largest distance to the true curve: under
// 0.0002 r, 0.0083px at r 42.
//
// squirclePath's outline is 100 × 100 with four 48-unit corners and 4-unit
// straight runs between them, so one unit is r / 48 px.

export const SQUIRCLE_K = 1.6
export const SQUIRCLE_N = 2 ** SQUIRCLE_K
/** The diagonal point (m, m) of the unit corner. */
export const SQUIRCLE_M = 1 - 2 ** (-1 / SQUIRCLE_N)
/** The Bézier handle along each edge, in unit corners. */
export const SQUIRCLE_A = 0.7211
/** The matched corner: a circular corner of this many squircle radii is the
 *  circle nearest the curve, never more than 0.0105 of a radius from it (a
 *  quarter of a pixel at r 24). An engine without corner-shape draws plain
 *  radii at this share of the squircle's: scripts/build-styles.mjs writes it
 *  as --corner-match, and src/renderer/corners-squircle-match.css reads it. */
export const SQUIRCLE_MATCH = 0.723
/** The path's side, and each corner's span in it. */
export const SQUIRCLE_SIZE = 100
export const SQUIRCLE_SLICE = 48

/** A coordinate as the path writes it: at most 3 decimals, no -0. */
function fmt(v) {
  const r = Math.round(v * 1000) / 1000
  return Object.is(r, -0) ? '0' : String(r)
}

/**
 * The outline of a size × size box whose four corners each span `span`
 * units, drawn `inset` units in from the box's edge: the top-left corner is
 * the unit corner scaled by span − inset and moved (inset, inset); the other
 * three are its mirror images, joined by straight lines.
 */
export function squirclePath({ size = SQUIRCLE_SIZE, span = SQUIRCLE_SLICE, inset = 0, a = SQUIRCLE_A, m = SQUIRCLE_M } = {}) {
  const h = inset
  const s = span - inset
  /** The top-left corner, from the left edge to the top edge. */
  const tl = [
    [h, h + s],
    [h, h + s * a],
    [h, h + s * 2 * m],
    [h + s * m, h + s * m],
    [h + s * 2 * m, h],
    [h + s * a, h],
    [h + s, h],
  ]
  const W = size
  const corners = [
    tl,
    tl.map(([x, y]) => [W - x, y]).reverse(),
    tl.map(([x, y]) => [W - x, W - y]),
    tl.map(([x, y]) => [x, W - y]).reverse(),
  ]
  const pt = ([x, y]) => `${fmt(x)} ${fmt(y)}`
  const parts = []
  corners.forEach((c, i) => {
    parts.push(`${i === 0 ? 'M' : 'L'} ${pt(c[0])}`)
    parts.push(`C ${pt(c[1])} ${pt(c[2])} ${pt(c[3])}`)
    parts.push(`C ${pt(c[4])} ${pt(c[5])} ${pt(c[6])}`)
  })
  return `${parts.join(' ')} Z`
}
