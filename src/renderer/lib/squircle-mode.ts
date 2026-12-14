// The squircle gate: which path draws Glass's continuous corners here.
//
// Glass ships with plain round corners. Squircle (Corner shape, Settings →
// Themes) draws them as a superellipse, and only where the engine draws it
// itself: corner-shape (corners-squircle.css), asked of the engine and never
// told by a version. Elsewhere the row isn't shown and every corner is round. A
// Squircle saved there stays saved (stores/style.ts), and comes back by itself
// once the engine can draw it. An engine that draws it wrong can be held back:
// HELD_ENGINES in src/shared/shape-calc.mjs. WebKit is, for now.
//
// The answer is stamped as <html data-squircle>:
//   native    Squircle, and the engine has corner-shape and isn't held back;
//   off       everything else: Round, an engine that can't draw the squircle,
//             or a style with no Corner shape (Terminal's square and cut corners).
// The engine is asked once, when the window starts; the style store restamps the
// attribute whenever the style or the Corner shape pick changes. Every rule
// that reads data-squircle must stop at [data-zen-root].
//
// <html data-plain-corners> keeps WebKit on Round as it has always been. The
// rules in corners-squircle.css are for every engine with corner-shape and for
// Round too, where they change how a blur is cut at a corner. Chromium has
// always drawn those; a WebKit that learns corner-shape by a system update takes
// them only while the squircle is on. The attribute switches the whole block off.
//
// The Corner shape row (Settings → Themes) shows where the engine draws the
// squircle. Anywhere else it would offer a pick that changes nothing.

import type { StyleChoiceMeta, StyleMeta } from '@/styles.generated'
import { APPLE_SIGNS, HELD_ENGINES } from '@shared/shape-calc.mjs'

/** corner-shape in its functional form, the form Glass's tokens use. */
export const SQUIRCLE_NATIVE_CONDITION = 'corner-shape: superellipse(2)'
/** WebKit, by declarations only it knows. Chromium has neither. */
export const SQUIRCLE_APPLE_CONDITION = APPLE_SIGNS

/** Where Corner shape can work: Glass's `requires` for it. An engine held back
 *  is left out on top of it (lib/style-choices.ts). */
export const SQUIRCLE_REQUIRES = `(${SQUIRCLE_NATIVE_CONDITION})`

/** The choice and option that draw plain circular corners. */
export const CORNER_SHAPE_CHOICE_ID = 'corner-shape'
export const CORNER_SHAPE_ROUND_ID = 'round'

export type SquircleEngine = 'native' | 'none'
export type SquircleMode = 'native' | 'off'

function supports(condition: string): boolean {
  if (typeof CSS === 'undefined' || typeof CSS.supports !== 'function') return false
  try {
    return CSS.supports(condition)
  } catch {
    return false
  }
}

/** Ask the engine now. An engine `held` names doesn't count as having
 *  corner-shape; the gate in corners-squircle.css leaves out the same ones. */
export function probeSquircleEngine(held: string = HELD_ENGINES): SquircleEngine {
  return supports(SQUIRCLE_NATIVE_CONDITION) && !(held && supports(held)) ? 'native' : 'none'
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
  return plainCorners || e === 'none' ? 'off' : 'native'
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

/** Whether the rules in corners-squircle.css stand aside: WebKit with
 *  corner-shape, while it draws plain corners. */
export function nativeRulesOff(e: SquircleEngine, plainCorners: boolean): boolean {
  return e === 'native' && plainCorners && supports(SQUIRCLE_APPLE_CONDITION)
}

/** Write the path onto <html data-squircle>, and data-plain-corners (above). */
export function stampSquircleMode(plainCorners: boolean): void {
  if (typeof document === 'undefined') return
  document.documentElement.toggleAttribute('data-plain-corners', nativeRulesOff(squircleEngine(), plainCorners))
  document.documentElement.setAttribute('data-squircle', squircleMode(squircleEngine(), plainCorners))
}
