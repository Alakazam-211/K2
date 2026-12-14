// The squircle gate: which path draws Glass's continuous corners here.
//
// Glass ships with plain round corners. Squircle (Corner shape, Settings →
// Themes) draws them as a superellipse, and only where the engine draws it
// itself: corner-shape (corners-squircle.css). Elsewhere, and in WebKit while
// it is held (HOLD_APPLE_NATIVE), the row isn't shown and every corner is
// round. A Squircle saved there stays saved (stores/style.ts), and comes back
// by itself once the engine can draw it.
//
// Plain corners matched to the curve (corners-squircle-match.css) can stand in
// for it in WebKit. They are switched off: SQUIRCLE_FALLBACK_READY.
//
// The answer is stamped as <html data-squircle>:
//   native    corner-shape works, and isn't held off (HOLD_APPLE_NATIVE);
//   fallback  WebKit, with the matched corners switched on;
//   off       everything else: Round, an engine that can't draw the squircle,
//             or a style with no Corner shape (Terminal's square and cut corners).
// The matched corners scope to [data-squircle="fallback"], so Round turns them
// off as it turns the native shapes off, and tests can force each path. They
// also need <html data-squircle-ready>, stamped only while
// SQUIRCLE_FALLBACK_READY is true. The engine is asked once, when the window starts; the style
// store restamps the attribute whenever the style or the Corner shape pick
// changes. Every rule that reads data-squircle and draws must stop at
// [data-zen-root]; one that only sets --k2-match-h (a height nothing else reads)
// leaves the stop out, which keeps a long Thread's restyle cheap.
//
// The Corner shape row (Settings → Themes) shows where its corners can be
// drawn: natively, or by the fallback while it is switched on. Otherwise an
// engine would offer a pick that changes nothing.

import type { StyleChoiceMeta, StyleMeta } from '@/styles.generated'
import { APPLE_SIGNS, HOLD_APPLE_NATIVE } from '@shared/shape-calc.mjs'

/** corner-shape in its functional form, the form Glass's tokens use. */
export const SQUIRCLE_NATIVE_CONDITION = 'corner-shape: superellipse(2)'
/** The WebKit engines the matched corners are for: they know this 9-slice mask. */
export const SQUIRCLE_FALLBACK_CONDITION = '-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px'
/** WebKit, by declarations only it knows. Chromium has neither. */
export const SQUIRCLE_APPLE_CONDITION = APPLE_SIGNS

/** HOLD: WebKit draws no squircles even where it says it has corner-shape
 *  (round corners, or the matched ones while they are switched on).
 *
 *  macOS and iOS 27.3 give the Mac's web view corner-shape, so without this a
 *  system update would switch every Mac to the native rules, which only
 *  Chromium has ever drawn. The hold is in TWO places, which a test keeps
 *  equal (corners-squircle.test.ts):
 *    1. the `and (not ...)` in the @supports gate of corners-squircle.css,
 *       which keeps the native rules out of WebKit;
 *    2. HOLD_APPLE_NATIVE in src/shared/shape-calc.mjs, read here, which sends
 *       WebKit to 'fallback' instead of 'native'.
 *  To lift it, drop the first and set the second to false, in one change. First look,
 *  in the app on a Mac whose WebKit has corner-shape, at: borders, shadows, the
 *  top sheen and focus rings on the curve; blur that stays inside it (menus,
 *  toasts, the header bands); the merged glass against its buttons; a long
 *  Thread and a window resize for smoothness. The phone app has the same hold
 *  under the same name. */
export { HOLD_APPLE_NATIVE }

/** Where Corner shape can work: Glass's `requires` for it. The hold is on top
 *  of it (lib/style-choices.ts). */
export const SQUIRCLE_REQUIRES = `(${SQUIRCLE_NATIVE_CONDITION})`

/** The one switch for matched corners: true draws them in WebKit for someone who picked Squircle. While
 *  false, the Corner shape row shows only where corner-shape works natively,
 *  WebKit draws Round, and <html> never gets data-squircle-ready, which every
 *  matched-corner rule needs. */
export const SQUIRCLE_FALLBACK_READY: boolean = false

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

/** Ask the engine now. `hold` keeps WebKit on matched corners (above). */
export function probeSquircleEngine(hold: boolean = HOLD_APPLE_NATIVE): SquircleEngine {
  if (supports(SQUIRCLE_NATIVE_CONDITION)) return hold && supports(SQUIRCLE_APPLE_CONDITION) ? 'fallback' : 'native'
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
 *  does Round. An unknown or missing pick is the default, Round. */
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
  document.documentElement.toggleAttribute('data-squircle-ready', ready)
  document.documentElement.setAttribute('data-squircle', squircleMode(squircleEngine(), plainCorners))
}

/** Whether the Corner shape row shows on this engine. */
export function cornerShapeRowVisible(e: SquircleEngine, ready: boolean = SQUIRCLE_FALLBACK_READY): boolean {
  return e === 'native' || (e === 'fallback' && ready)
}
