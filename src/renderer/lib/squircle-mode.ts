// The squircle gate: which path draws Glass's continuous corners here.
//
// Glass draws its corners as a superellipse. Where the engine knows
// corner-shape, CSS draws them natively (corners-squircle.css). Where it
// doesn't (WebKit: macOS, iOS, Linux), plain circular corners matched to the
// curve stand in: --corner-match of the squircle's radius
// (corners-squircle-match.css). Elsewhere corners stay as they were.
//
// The answer is stamped as <html data-squircle>:
//   native    corner-shape works;
//   fallback  no corner-shape, in WebKit (told by -webkit-mask-box-image);
//   off       neither, Round is picked in Corner shape, or the style has
//             no Corner shape (Terminal draws square and cut corners).
// The matched corners scope to [data-squircle="fallback"], so Round turns them
// off as it turns the native shapes off, and tests can force each path. They
// also need <html data-squircle-ready>, stamped only once
// SQUIRCLE_FALLBACK_READY is true: until then a fallback engine draws what it
// always drew. The engine is asked once, when the window starts; the style
// store restamps the attribute whenever the style or the Corner shape pick
// changes. Every rule that reads data-squircle must stop at [data-zen-root].
//
// The Corner shape row (Settings → Themes) shows where its corners can be
// drawn: natively, or by the fallback once the fallback's rules ship
// (SQUIRCLE_FALLBACK_READY). Until then, a fallback-only engine would offer a
// pick that changes nothing.

import type { StyleChoiceMeta, StyleMeta } from '@/styles.generated'

/** corner-shape in its functional form, the form Glass's tokens use. */
export const SQUIRCLE_NATIVE_CONDITION = 'corner-shape: superellipse(2)'
/** The WebKit engines the matched corners are for: they know this 9-slice mask. */
export const SQUIRCLE_FALLBACK_CONDITION = '-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px'
/** Where Corner shape can work at all: Glass's `requires` for it. */
export const SQUIRCLE_REQUIRES = `(${SQUIRCLE_NATIVE_CONDITION}) or (${SQUIRCLE_FALLBACK_CONDITION})`

/** Whether the fallback draws anything yet. While false, the Corner shape row
 *  shows only where corner-shape works natively, and <html> never gets
 *  data-squircle-ready, which every matched-corner rule needs. */
export const SQUIRCLE_FALLBACK_READY = false

/** The choice and option that draw plain circular corners. */
export const CORNER_SHAPE_CHOICE_ID = 'corner-shape'
export const CORNER_SHAPE_ROUND_ID = 'round'

export type SquircleEngine = 'native' | 'fallback' | 'none'
export type SquircleMode = 'native' | 'fallback' | 'off'

function supports(condition: string): boolean {
  if (typeof CSS === 'undefined' || typeof CSS.supports !== 'function') return false
  try {
    return CSS.supports(condition)
  } catch {
    return false
  }
}

/** Ask the engine now. */
export function probeSquircleEngine(): SquircleEngine {
  if (supports(SQUIRCLE_NATIVE_CONDITION)) return 'native'
  if (supports(SQUIRCLE_FALLBACK_CONDITION)) return 'fallback'
  return 'none'
}

let engine: SquircleEngine | null = null

/** The engine's answer, asked once per window. */
export function squircleEngine(): SquircleEngine {
  if (engine === null) engine = probeSquircleEngine()
  return engine
}

/** Forget the remembered answer, so the next squircleEngine() asks again (tests). */
export function forgetSquircleEngine(): void {
  engine = null
}

/** The path that draws the corners, given the engine and whether the look
 *  asks for plain corners. */
export function squircleMode(e: SquircleEngine, plainCorners: boolean): SquircleMode {
  if (plainCorners || e === 'none') return 'off'
  return e
}

/** Whether `style` draws plain corners with `pick` (a choice id to option id,
 *  raw from storage or a click): a style without Corner shape does, and so
 *  does Round. An unknown or missing pick is the default, Squircle. */
export function stylePlainCorners(style: StyleMeta, pick: (choice: StyleChoiceMeta) => string | null): boolean {
  const choice = style.choices.find((c) => c.id === CORNER_SHAPE_CHOICE_ID)
  if (!choice) return true
  const raw = pick(choice)
  const option = choice.options.find((o) => o.id === raw) ?? choice.options.find((o) => o.id === choice.default)
  return option?.id === CORNER_SHAPE_ROUND_ID
}

/** Write the path onto <html data-squircle>, and data-squircle-ready once the
 *  fallback's rules may apply. */
export function stampSquircleMode(plainCorners: boolean, ready: boolean = SQUIRCLE_FALLBACK_READY): void {
  if (typeof document === 'undefined') return
  if (ready) document.documentElement.setAttribute('data-squircle-ready', '')
  document.documentElement.setAttribute('data-squircle', squircleMode(squircleEngine(), plainCorners))
}

/** Whether the Corner shape row shows on this engine. */
export function cornerShapeRowVisible(e: SquircleEngine, ready: boolean = SQUIRCLE_FALLBACK_READY): boolean {
  return e === 'native' || (e === 'fallback' && ready)
}
