// The squircle gate: which path draws Glass's continuous corners here.
//
// Glass draws its corners as a superellipse. Where the engine knows
// corner-shape, CSS draws them natively (corners-squircle.css). Where it
// doesn't but knows -webkit-mask-box-image (WebKit: macOS, iOS, Linux), a
// 9-slice mask image can draw the same curve; the images are generated
// (scripts/squircle-svg.mjs) and read as var(--sq-*). Elsewhere corners stay
// circular.
//
// The answer is stamped as <html data-squircle>:
//   native    corner-shape works;
//   fallback  no corner-shape, but the mask works;
//   off       neither works, Round is picked in Corner shape, or the style has
//             no Corner shape (Terminal draws square and cut corners).
// Mask rules scope to [data-squircle="fallback"], so Round turns them off as
// it turns the native shapes off, and tests can force each path. The engine is
// asked once, when the window starts; the style store restamps the attribute
// whenever the style or the Corner shape pick changes. A Garden never takes
// the masks: inside one, every --sq-* reads none (lib/zen/zen-style-shield),
// and every rule that reads data-squircle must stop at [data-zen-root].
//
// The Corner shape row (Settings → Themes) shows where its corners can be
// drawn: natively, or by the fallback once the fallback's rules ship
// (SQUIRCLE_FALLBACK_READY). Until then, a fallback-only engine would offer a
// pick that changes nothing.

import type { StyleChoiceMeta, StyleMeta } from '@/styles.generated'

/** corner-shape in its functional form, the form Glass's tokens use. */
export const SQUIRCLE_NATIVE_CONDITION = 'corner-shape: superellipse(2)'
/** A 9-slice mask with a fill slice and a width: what the fallback writes. */
export const SQUIRCLE_FALLBACK_CONDITION = '-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px'
/** Where Corner shape can work at all: Glass's `requires` for it. */
export const SQUIRCLE_REQUIRES = `(${SQUIRCLE_NATIVE_CONDITION}) or (${SQUIRCLE_FALLBACK_CONDITION})`

/** Whether the fallback draws anything yet. While false, the Corner shape row
 *  shows only where corner-shape works natively. Set to true with the rules
 *  that apply the masks. */
export const SQUIRCLE_FALLBACK_READY = false

/** The choice and option that draw plain circular corners. */
export const CORNER_SHAPE_CHOICE_ID = 'corner-shape'
export const CORNER_SHAPE_ROUND_ID = 'round'

export type SquircleEngine = 'native' | 'fallback' | 'none'
export type SquircleMode = 'native' | 'fallback' | 'off'

function supports(condition: string): boolean {
  if (typeof CSS === 'undefined' || CSS === null || typeof CSS.supports !== 'function') return false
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

/** Write the path onto <html data-squircle>. */
export function stampSquircleMode(plainCorners: boolean): void {
  if (typeof document === 'undefined') return
  document.documentElement.setAttribute('data-squircle', squircleMode(squircleEngine(), plainCorners))
}

/** Whether the Corner shape row shows on this engine. */
export function cornerShapeRowVisible(e: SquircleEngine, ready: boolean = SQUIRCLE_FALLBACK_READY): boolean {
  return e === 'native' || (e === 'fallback' && ready)
}
