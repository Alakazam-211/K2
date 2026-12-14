// MIT License
//
// Copyright (c) 2025-2026 Alakazam Labs
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
// Shape calculator, version 1.1.0
//
// The maths for continuous ("squircle") corners, in one file with no
// dependencies: the curve and its constants, the plain corner that matches it,
// which shapes take the true curve, the curve as an SVG path, a picture drawn
// with it, and the condition for an engine that draws the curve itself.
//
// One bundle: shape-calc.mjs, shape-calc.d.mts, shape-calc.golden.json and
// shape-calc.test.ts. Copy all four together, unedited; the test needs only
// vitest. Change a number here and the golden numbers must change with it, in
// every copy.
//
// The curve, in a unit corner square with the sharp vertex at the origin and
// x and y measured inward along the two edges:
//     |1 - x|^n + |1 - y|^n = 1,   n = 2^k,   k = 1.6
// which is CSS `corner-shape: superellipse(1.6)`. It runs from (0, 1) to
// (1, 0) and crosses the diagonal at (m, m), with m = 1 - 2^(-1/n). It is
// drawn as two mirrored cubic Beziers meeting there:
//     (0, 1) (0, a) (0, 2m) (m, m)   then   (m, m) (2m, 0) (a, 0) (1, 0)
// The first and last handles lie on the edges, so the curve is tangent to the
// sides, and (0, 2m), (m, m), (2m, 0) lie on one line, so the two join
// smoothly. a = 0.7211 gives the least distance to the true curve: under
// 0.0002 of the corner's radius, 0.0083px at a radius of 42.

// -- Constants ---------------------------------------------------------------

/** The superellipse() parameter: 1 is a circular arc, 2 a full squircle. */
export const K = 1.6
/** The curve's exponent. */
export const N = Math.pow(2, K)
/** The 45 degree point of a unit corner is (M, M). */
export const M = 1 - Math.pow(2, -1 / N)
/** The Bezier handle along each edge of a unit corner. */
export const A = 0.7211
/** The matched corner: a plain round corner of this many curve radii is the
 *  circle nearest the curve, never more than 0.0105 of a radius from it (a
 *  quarter of a pixel at a radius of 24). */
export const MATCH = 0.723

// -- The rule: which shapes take the true curve ------------------------------

/** The shorter side, px, from which a fully round shape takes the true curve.
 *  Below it the matched corner is close enough to pass for the curve. */
export const TRUE_CURVE_MIN_PX = 48

/**
 * How a shape's corners are drawn where the engine can't draw the curve:
 *   'circle'      a signal dot with no text (status, unread, presence) stays a
 *                 circle at any size: matched, it reads as a small square;
 *   'true-curve'  fully round, and its shorter side is TRUE_CURVE_MIN_PX or
 *                 more;
 *   'matched'     everything else, a shape whose width or height isn't known
 *                 included.
 * Only a classification: it draws nothing.
 */
export function classifyShape({ width, height, fullyRound, hasText, isSignal }) {
  if (isSignal && !hasText) return 'circle'
  const known = Number.isFinite(width) && Number.isFinite(height)
  return fullyRound && known && Math.min(width, height) >= TRUE_CURVE_MIN_PX ? 'true-curve' : 'matched'
}

// -- Engines that draw the curve themselves ----------------------------------

/** WebKit, told by two declarations only it knows: Apple's font keyword, and a
 *  prefix it alone kept (its Linux builds have only that one). Either is
 *  enough. */
export const APPLE_SIGNS = '(font: -apple-system-body) or (-webkit-initial-letter: 1)'

/** The one place to hold an engine back: an engine that says it has corner-shape
 *  but draws it wrong keeps plain round corners, and nobody is offered the curve
 *  there. Empty: nobody is held, and corner-shape alone decides. Held today:
 *  all of WebKit, until its own corners have been looked at in the app on a
 *  Mac whose WebKit has corner-shape (macOS 27.3).
 *
 *  To hold one, write here an @supports condition that only that engine meets.
 *  Never a version number: an engine is told by what it knows.
 *    the Mac and iOS:   '(font: -apple-system-body)'
 *    WebKit on Linux:   '(-webkit-initial-letter: 1) and (not (font: -apple-system-body))'
 *    all of WebKit:     APPLE_SIGNS
 *  A stylesheet can't read this line, so every stylesheet that asks for
 *  corner-shape writes out what nativeCondition() then returns. Both in one
 *  change: the tests fail until they agree. */
export const HELD_ENGINES = APPLE_SIGNS

/** The @supports condition for drawing with the engine's own corner-shape,
 *  without the engines `held` names. It asks for the functional form: an engine
 *  that knew only the `squircle` keyword would drop superellipse(). */
export function nativeCondition(held = HELD_ENGINES) {
  const native = '(corner-shape: superellipse(2))'
  return held ? `${native} and (not (${held}))` : native
}

// -- The outline of a box, as an SVG path ------------------------------------

/** squirclePath's box and corner unless told otherwise: four 48 unit corners
 *  with 4 unit straight runs between them, so one unit is radius / 48 px. */
export const PATH_SIZE = 100
export const PATH_SPAN = 48

/** A coordinate as the path writes it: at most 3 decimals, no -0. */
function fmt(v) {
  const r = Math.round(v * 1000) / 1000
  return Object.is(r, -0) ? '0' : String(r)
}

/**
 * The outline of a size x size box whose four corners each span `span`
 * units, drawn `inset` units in from the box's edge: the top-left corner is
 * the unit corner scaled by span - inset and moved (inset, inset); the other
 * three are its mirror images, joined by straight lines.
 */
export function squirclePath({ size = PATH_SIZE, span = PATH_SPAN, inset = 0, a = A, m = M } = {}) {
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

// -- A picture ----------------------------------------------------------------
//
// A profile picture drawn as one inline SVG: a continuous corner (or a true
// circle) with a glass edge. No masks, no filters.
//
//   <span style="position: relative; width: 74px; height: 74px">
//     <span style={avatarShadowBox(shape, shadow)}></span>
//     ...the SVG from avatarSvg()...
//     initials, status dot: positioned, or they end up under the SVG
//   </span>
//
// Back to front:
//   1. the shadow     an ordinary box-shadow on an empty box behind the SVG.
//                     Not in the SVG: SVG and CSS blurs paint and scroll far
//                     slower, and a filter can stop a frosted parent's blur;
//   2. the body       a colour, with a photo over it, cropped to fill. The
//                     colour shows while a photo loads. Under a photo it
//                     stops at the rim's inner edge, so none of it shows
//                     through the photo's soft edge;
//   3. the highlight  the outline inset by the rim, minus itself moved down by
//                     the highlight's offset: what `inset 0 1px 0` covers. It
//                     fades out down the sides by itself;
//   4. the rim        everything between the outline and the outline inset by
//                     the rim's width: what a border over the picture covers.
// 2 to 4 share one clip, the outline, so they share one soft outer edge. The
// rim and the highlight are see-through and lie on top of the body.
//
// Colours are any CSS colour, var(--x) included, written as CSS, so a theme
// change repaints them with no redraw. Sizes are numbers in the paths: draw
// again when those change. The host must not clip (no overflow: hidden).
//
// If a photo fails to load, draw again without it: an engine may cover the
// colour with its broken-image mark. The <image> gets an `error` event, which
// doesn't bubble, so listen on the element itself.
//
// Two ways to use it: avatarSvg() returns markup; avatarLayers() returns the
// pieces, for an app that renders its own elements and wants to change one (a
// ring on select) without rebuilding the photo.
//
// Old engines: colours must be ones the engine can read. Safari before 16.2
// has no color-mix(), and before 15.4 no oklch() or oklab(); a colour it can't
// read paints nothing. A <base href> on the page breaks url(#id) in Safari.

/** A number as the drawing writes it: at most 4 decimals. */
const num = (v) => String(Math.round(v * 10000) / 10000)

/** How far the highlight runs under the rim, px. They share an edge, and an
 *  engine may soften each side of it separately, so without an overlap a
 *  hairline of the picture can show between them. */
export const SEAM = 0.1

/** The shadow box's border-radius: the matched corner (a percentage of the
 *  box's side, so half of MATCH), or a circle. */
const RADIUS = { squircle: `${num(MATCH * 50)}%`, round: '50%' }
/** The shadow box sits this far inside the picture, px, so its plain corner
 *  never shows past the curve; its shadow spreads by the same to make up. */
export const TUCK = 1

const esc = (v) => String(v).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
/** A colour going into a style attribute can't end it or start another rule. */
const css = (v) => esc(String(v).replace(/[;{}]/g, ''))

/** Half an outline: from the left side over the top (or under the bottom, with
 *  `down`) to the right side, for a size x size box, `inset` px in from its
 *  edge and moved down by `dy`. `back` runs it right to left. The caller
 *  writes the start point. */
function half(size, round, inset, dy, down, back) {
  const c = size / 2
  const r = c - inset
  const X = (v) => num(back ? size - v : v)
  const Y = (v) => num((down ? size - v : v) + dy)
  if (round) return `A ${num(r)} ${num(r)} 0 0 ${down === back ? 1 : 0} ${X(size - inset)} ${num(c + dy)}`
  const at = (u) => inset + r * u
  const far = (u) => size - at(u)
  const p = (x, y) => `${X(x)} ${Y(y)}`
  return [
    `C ${p(inset, at(A))} ${p(inset, at(2 * M))} ${p(at(M), at(M))}`,
    `C ${p(at(2 * M), inset)} ${p(at(A), inset)} ${p(c, inset)}`,
    `C ${p(far(A), inset)} ${p(far(2 * M), inset)} ${p(far(M), at(M))}`,
    `C ${p(size - inset, at(2 * M))} ${p(size - inset, at(A))} ${p(size - inset, c)}`,
  ].join(' ')
}

/** The whole outline, `inset` px in from the edge (negative: outside it). */
export function avatarPath(size, shape = 'squircle', inset = 0) {
  const round = shape === 'round'
  return `M ${num(inset)} ${num(size / 2)} ${half(size, round, inset, 0, false, false)} ${half(size, round, inset, 0, true, true)} Z`
}

/** A hollow band from `inset` to `inset + width` px in. Fill it evenodd.
 *  Negative insets sit outside the picture. */
export function avatarBand(size, shape, inset, width) {
  return `${avatarPath(size, shape, inset)} ${avatarPath(size, shape, inset + width)}`
}

/** The highlight of an inset shadow moved `dy` px down (up, if negative):
 *  one closed crescent over the top half, from the outline `inset` px in to
 *  the same outline moved by dy. The two cross at the widest point, so it
 *  needs no clip. Its outer side sits `seam` px further out, under the rim. */
export function avatarHighlight(size, shape, inset, dy, seam = SEAM) {
  if (!dy) return ''
  const round = shape === 'round'
  const c = size / 2
  const down = dy < 0
  const out = Math.max(0, inset - seam)
  return `M ${num(out)} ${num(c)} ${half(size, round, out, 0, down, false)} L ${num(size - inset)} ${num(c + dy)} ${half(size, round, inset, dy, down, true)} Z`
}

/** Split at the top level: not inside brackets. */
function split(text, sep) {
  const out = []
  let depth = 0
  let cur = ''
  for (const ch of String(text).trim()) {
    if (ch === '(') depth++
    if (ch === ')') depth--
    if (!depth && sep.test(ch)) {
      out.push(cur.trim())
      cur = ''
    } else cur += ch
  }
  out.push(cur.trim())
  return out.filter(Boolean)
}

const isLength = (w) => /^[-+]?(\d+\.?\d*|\.\d+)(px)?$/.test(w)
/** CSS box-shadow text as layers of lengths (px) and a colour, front one
 *  first. The text must be resolved: a var() is fine as the colour, but one
 *  that stands for lengths or a whole shadow can't be read here. */
function parse(text) {
  const all = split(text || '', /,/).map((layer) => split(layer, /\s/)).filter((words) => words[0] !== 'none')
  return all.map((words) => {
    const len = words.filter(isLength)
    const rest = words.filter((w) => w !== 'inset' && !isLength(w))
    if (len.length < 2 || rest.length > 1) {
      throw new Error(`avatar-glass: can't read the shadow "${words.join(' ')}". Pass resolved box-shadow text with px lengths, e.g. "0 1px 3px rgba(0, 0, 0, 0.18)"; readAvatarGlass() resolves a theme's var()s.`)
    }
    return { inset: words.indexOf('inset') >= 0, len, color: rest[0] || 'currentColor' }
  })
}

/** The style of the empty box behind the SVG that casts the shadow. `shadow`
 *  is the theme's box-shadow text (its outer layers are used): everything in
 *  it is kept, and each layer's spread grows by what the box is tucked in. */
export function avatarShadowBox(shape, shadow) {
  const grown = parse(shadow).filter((l) => !l.inset).map(({ len, color }) =>
    `${len[0]} ${len[1]} ${len[2] || '0'} ${num(parseFloat(len[3] || '0') + TUCK)}px ${color}`)
  const at = `${TUCK}px`
  return { position: 'absolute', top: at, right: at, bottom: at, left: at, borderRadius: RADIUS[shape || 'squircle'], boxShadow: grown.join(', ') || 'none', pointerEvents: 'none' }
}

/**
 * The drawing's pieces, back to front. Every `d` is path data for a size x
 * size box and every `fill` a CSS colour. `body`, `photo`, `highlights` and
 * `rim` go in one group clipped to `clip`; `ring` goes after it, unclipped.
 *
 * @param {object} o
 * @param {number} o.size            px, 48 and up
 * @param {'squircle'|'round'} [o.shape]
 * @param {string} o.fill            CSS colour, also painted under a photo: pass
 *                                   `transparent` for a see-through photo
 * @param {string} [o.photo]         data: or http(s) URL, cropped to fill
 *                                   (preserveAspectRatio="xMidYMid slice")
 * @param {{width: number, color: string}} [o.rim]
 * @param {string} [o.highlight]     box-shadow text, e.g. `inset 0 1px 0 var(--x)`:
 *                                   its inset layers' vertical offset and colour.
 *                                   Blur, spread and a sideways offset aren't drawn
 * @param {{color: string, gap?: number, width?: number}} [o.ring]
 *                                   a selected or focus ring outside the picture (2px, 2px out)
 * @param {number} [o.seam]          the highlight's overlap with the rim, px
 * @returns {{size: number, clip: string, body: {d: string, fill: string},
 *   photo: string|null, highlights: {d: string, fill: string}[],
 *   rim: {d: string, fill: string}|null, ring: {d: string, fill: string}|null}}
 *   `rim` and `ring` need fill-rule="evenodd".
 */
export function avatarLayers({ size, shape = 'squircle', fill, photo, rim, highlight, ring, seam }) {
  const width = (rim && rim.width) || 0
  const ringWidth = (ring && ring.width) || 2
  const gap = ring && ring.gap !== undefined ? ring.gap : 2
  return {
    size,
    clip: avatarPath(size, shape),
    // Past the clip, so the clip alone cuts its edge. Under a photo it stops
    // short of the edge instead, at the rim or 1px in.
    body: { d: avatarPath(size, shape, photo ? Math.max(1, width) : -1), fill },
    photo: photo || null,
    highlights: parse(highlight)
      .filter((l) => l.inset && parseFloat(l.len[1]))
      .reverse()
      .map((l) => ({ d: avatarHighlight(size, shape, width, parseFloat(l.len[1]), seam), fill: l.color })),
    rim: width > 0 ? { d: avatarBand(size, shape, -1, width + 1), fill: rim.color } : null,
    ring: ring ? { d: avatarBand(size, shape, -(gap + ringWidth), ringWidth), fill: ring.color } : null,
  }
}

/**
 * The drawing, as SVG markup of size x size px. Takes what avatarLayers()
 * takes, and `id`: unique on the page; letters, digits, - and _ only.
 */
export function avatarSvg(o) {
  const id = o.id
  if (!id || /[^\w-]/.test(id)) throw new Error(`avatar-glass: the id may hold only letters, digits, - and _ (got ${JSON.stringify(id)})`)
  const l = avatarLayers(o)
  const s = num(l.size)
  const path = (p, evenodd) => (p ? `<path d="${p.d}"${evenodd ? ' fill-rule="evenodd"' : ''} style="fill:${css(p.fill)}"/>` : '')
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${s}" height="${s}" viewBox="0 0 ${s} ${s}" aria-hidden="true" focusable="false" style="position:absolute;top:0;left:0;overflow:visible;pointer-events:none">` +
    `<clipPath id="${id}"><path d="${l.clip}"/></clipPath>` +
    `<g clip-path="url(#${id})">${path(l.body)}` +
    (l.photo ? `<image href="${esc(l.photo)}" width="${s}" height="${s}" preserveAspectRatio="xMidYMid slice"/>` : '') +
    `${l.highlights.map((h) => path(h)).join('')}${path(l.rim, true)}</g>${path(l.ring, true)}</svg>`
  )
}

/**
 * The glass a theme gives `el`, from its own CSS variables, ready to spread
 * into avatarLayers() or avatarSvg(), with the shadow for avatarShadowBox().
 * The rim's colour stays a live var(); the rest is read once (nested var()s
 * resolved).
 *
 * Call it once per theme, and again when the theme changes, and pass the
 * result down. Never once per avatar in a list: each call makes the browser
 * work out styles on the spot.
 *
 * @param {Element} el
 * @param {{rim: string, highlight: string, shadow?: string, rimWidth?: string|number}} names
 *   Variable names. `rimWidth` is a variable holding a px length, or a number.
 */
export function readAvatarGlass(el, names) {
  const cs = getComputedStyle(el)
  const read = (name) => cs.getPropertyValue(name).trim()
  const w = typeof names.rimWidth === 'string' ? parseFloat(read(names.rimWidth)) : names.rimWidth
  return { rim: { width: w >= 0 ? w : 1, color: `var(${names.rim})` }, highlight: read(names.highlight), shadow: names.shadow ? read(names.shadow) : 'none' }
}
