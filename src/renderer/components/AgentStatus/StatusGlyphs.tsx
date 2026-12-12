// The status glyphs (plan-agent-status-unify-v1 §3.1; mock-up
// `.k2/prds/mockup-activity-status-v1.html`, the AFTER views). A3: a 24
// grid, squared caps, mitred joins. Every glyph's ink sits in the same
// 14-of-24 box (x/y 5–19), so a 4px box gap between 14px slots reads as
// ≈9px between glyphs. Colour backs the shape up; it never carries the
// meaning alone (warning triangle, ×, ✓, hollow square, dashed square, small
// filled square).
//
// The squares' corners read `--radius-status` (globals.css): square in
// Terminal, a full circle in Glass. Same size, colours and motion.
//
// These are the only drawings of agent activity in the app: rows, tabs and
// badges all render through `AgentStatusCluster` / `AgentStatusSlot`.

import { useReducedMotion } from '@/hooks/useReducedMotion'
import type { AgentStatus } from '@/lib/agent-status'

/** The slot every glyph sits in (px). */
export const STATUS_SLOT_PX = 14
/** The live / reaped square's side (px): smaller on purpose, so it never
 *  reads as a status. */
export const LIVE_SQUARE_PX = 6

/** Each state's colour token. Needs-you is the only orange; working is the
 *  theme's accent (`--color-status-working`). */
export const STATUS_COLOR: Record<Exclude<AgentStatus, 'idle'>, string> = {
  'needs-you': 'var(--color-status-needs-you)',
  failed: 'var(--color-status-error)',
  done: 'var(--color-status-ok)',
  monitoring: 'var(--color-text-secondary)',
  'no-update': 'var(--color-text-muted)',
  live: 'var(--color-status-ok)',
  reaped: 'var(--color-text-muted)',
}
export const WORKING_COLOR = 'var(--color-status-working)'
export const HEARTBEAT_COLOR = 'var(--color-text-muted)'

/** Edge cells of the 3×3 grid, clockwise from the top-left. */
const EDGE: ReadonlyArray<readonly [number, number]> = [
  [0, 0],
  [1, 0],
  [2, 0],
  [2, 1],
  [2, 2],
  [1, 2],
  [0, 2],
  [0, 1],
]
/** The narrow 2×3 grid's cells (all edge), clockwise from the top-left. */
const EDGE_NARROW: ReadonlyArray<readonly [number, number]> = [
  [0, 0],
  [1, 0],
  [1, 1],
  [1, 2],
  [0, 2],
  [0, 1],
]

/** The narrow grid's viewBox width: 2 cells + gap (9 units) with the same
 *  5-unit side margins as the 24-unit square. */
export const WORKING_NARROW_VIEW_W = 19

/** `size` scaled by `k`: px, or a simple CSS length (`1.2em`, `14px`). */
function scaleLength(size: number | string, k: number): number | string {
  if (typeof size === 'number') return Number((size * k).toFixed(3))
  const m = /^(\d*\.?\d+)([a-z%]+)$/.exec(size.trim())
  if (!m) throw new Error(`WorkingGrid: cannot scale size ${size}`)
  return `${Number((Number(m[1]) * k).toFixed(3))}${m[2]}`
}

/** Working: a 3×3 grid of 4-unit cells with 1-unit gaps in the needs-you
 *  square's box. A lit head runs clockwise round the 8 edge cells (0.8s a
 *  lap, a 2-cell fading tail); the centre stays dim. Reduced motion: still,
 *  with the top row and right column lit (a part-filled square). `size` is
 *  px, or a CSS length (e.g. `1.2em`) to follow the surrounding text.
 *
 *  `cols={2}`: the narrow loader for tight spots, 2 columns × 3 rows. The
 *  head runs clockwise round its 6 cells at the same 0.1s a cell (0.6s a
 *  lap, the same tail); reduced motion lights the top row and right column.
 *  `size` is its height; its width is 19/24 of that.
 *
 *  Why each cell is its own layer: this grid is on every working agent's
 *  row and tab, so dozens can spin at once. The browser can hand an opacity
 *  animation on an ordinary HTML element to the compositor, which runs it
 *  without touching the page. It can't do that for shapes inside an SVG
 *  (WebKit, which the desktop app runs on, doesn't), so one SVG with
 *  animated rects made the page redo style and paint every frame for every
 *  grid. So each cell is an `<i>` the size of the whole grid, stacked on the
 *  others, holding a still SVG that draws just that cell, and globals.css
 *  fades only the `<i>`'s opacity. The drawing is the same 24-unit SVG as
 *  before, so cells land on the same pixels; placing small HTML boxes
 *  instead rounds them to whole pixels and changes their size and shape.
 *  `data-cell` is the cell's x,y in the drawing. */
export function WorkingGrid({ size = STATUS_SLOT_PX, cols = 3 }: { size?: number | string; cols?: 2 | 3 }): React.JSX.Element {
  const still = useReducedMotion()
  const narrow = cols === 2
  const edge = narrow ? EDGE_NARROW : EDGE
  const lap = edge.length * 0.1
  const lit = narrow ? 4 : 5
  const viewBox = narrow ? `0 0 ${WORKING_NARROW_VIEW_W} 24` : '0 0 24 24'
  const cell = (x: number, y: number): React.JSX.Element => (
    <svg viewBox={viewBox}>
      <rect x={x} y={y} width="4" height="4" />
    </svg>
  )
  return (
    <span
      className={`agent-working${narrow ? ' is-narrow' : ''}${still ? ' is-still' : ''}`}
      data-agent-working={still ? 'still' : 'moving'}
      data-cols={cols}
      aria-hidden="true"
      style={{ width: narrow ? scaleLength(size, WORKING_NARROW_VIEW_W / 24) : size, height: size }}
    >
      {narrow ? null : <i data-cell="10,10">{cell(10, 10)}</i>}
      {edge.map(([cx, cy], i) => (
        <i
          key={i}
          className={i < lit ? 'e p' : 'e'}
          data-cell={`${5 + cx * 5},${5 + cy * 5}`}
          style={{ animationDelay: `${(i * 0.1 - lap).toFixed(1)}s` }}
        >
          {cell(5 + cx * 5, 5 + cy * 5)}
        </i>
      ))}
    </span>
  )
}

/** Needs-you's triangle with the "!" cut out (evenodd): the outline inset
 *  by half its stroke, then the bar and the dot widened by it. */
export const NEEDS_YOU_TRIANGLE = 'M12 6.349 L19.256 18.3 L4.744 18.3 Z M10.2 10.2 h3.6 v4.2 h-3.6 Z M10.2 14.8 h3.6 v3.2 h-3.6 Z'

/** The status glyph for a ranked status (nothing for live/reaped/idle:
 *  those are `LiveSquare` or empty). */
export function StatusGlyph({ status, size = STATUS_SLOT_PX }: { status: AgentStatus; size?: number }): React.JSX.Element | null {
  const common = { width: size, height: size, viewBox: '0 0 24 24', 'aria-hidden': true as const }
  switch (status) {
    case 'needs-you':
      // A warning triangle drawn as the set draws: filled, the "!" cut out,
      // mitred. A triangle fills less of its box than a square, so it is as
      // tall as the check's ink and nearly as wide (x 3.5–20.5, y 5–19),
      // which makes the three read the same size in a row. A 1.4-unit stroke
      // of the same colour reaches that outline and cuts the holes to a
      // 2.2-unit bar and dot; Glass rounds its joins (globals.css).
      return (
        <svg {...common}>
          <path
            data-status-shape="triangle"
            d={NEEDS_YOU_TRIANGLE}
            fillRule="evenodd"
            fill="currentColor"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinejoin="miter"
          />
        </svg>
      )
    case 'monitoring':
      return (
        <svg {...common}>
          <rect data-status-shape="" x="6" y="6" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="2.75" />
        </svg>
      )
    case 'no-update':
      return (
        <svg {...common}>
          {/* pathLength 48 (the square's perimeter): the 8 dashes stay even
              when the corners round into a circle. */}
          <rect data-status-shape="" x="6" y="6" width="12" height="12" pathLength={48} fill="none" stroke="currentColor" strokeWidth="2.25" strokeDasharray="3.5 2.5" />
        </svg>
      )
    case 'done':
      return (
        <svg {...common}>
          <path d="M4.5 12.5 L9.5 17.5 L19.5 6.5" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="square" strokeLinejoin="miter" />
        </svg>
      )
    case 'failed':
      return (
        <svg {...common}>
          <path d="M6.5 6.5 L17.5 17.5 M17.5 6.5 L6.5 17.5" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="square" />
        </svg>
      )
    default:
      return null
  }
}

/** The live-session square: solid green = live (using RAM), solid grey at
 *  50% = reaped. Differs from the grey in value too (colour-blind safe).
 *  Its corners follow `--radius-status` unless a surface sets
 *  `--k2-live-square-radius` (the Home nav's rows: a round dot in Terminal,
 *  K2 Design round mp-4; home-groups.css). */
export function LiveSquare({ live, size = LIVE_SQUARE_PX }: { live: boolean; size?: number }): React.JSX.Element {
  return (
    <i
      aria-hidden
      data-live-square={live ? 'live' : 'reaped'}
      style={{
        display: 'block',
        width: size,
        height: size,
        flex: 'none',
        background: live ? 'var(--color-status-ok)' : 'var(--color-text-muted)',
        borderRadius: 'var(--k2-live-square-radius, var(--radius-status, 0px))',
        opacity: live ? 1 : 0.5,
      }}
    />
  )
}

/** Heartbeat set: the A3 squared EKG, redrawn to x 5.5–18.5 so its ink
 *  shares the status glyphs' box. */
export function HeartbeatGlyph({ size = STATUS_SLOT_PX }: { size?: number }): React.JSX.Element {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden>
      <path
        d="M5.5 12 H8 L10 6.5 L14 17.5 L16 12 H18.5"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.25"
        strokeLinecap="square"
        strokeLinejoin="miter"
      />
    </svg>
  )
}
