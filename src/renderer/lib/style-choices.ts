// Style choices — resolution (pure).
//
// A choice is a set of named options a Style's manifest advertises
// (registry: StyleMeta.choices), e.g. Glass's Corner shape: Round or
// Squircle. The user's pick lives in localStorage
// (`k2.choice.<styleId>.<choiceId>`, an option id); this module turns that
// untrusted raw string into an option. Pure functions, no DOM/storage access:
// the store (stores/style.ts) and Settings own the side effects.

import type { StyleChoiceMeta, StyleChoiceOptionMeta } from '@/styles.generated'
import { SQUIRCLE_FALLBACK_READY, SQUIRCLE_REQUIRES, cornerShapeRowVisible, probeSquircleEngine } from './squircle-mode'

/** localStorage key for a choice's saved option id. */
export function choiceStorageKey(styleId: string, choiceId: string): string {
  return `k2.choice.${styleId}.${choiceId}`
}

/** The option a saved value names, or null (absent, or no such option). */
export function resolveChoiceOption(
  choice: StyleChoiceMeta,
  raw: string | null | undefined,
): StyleChoiceOptionMeta | null {
  if (raw == null) return null
  return choice.options.find((o) => o.id === raw) ?? null
}

/** Whether this engine can show the choice: its `requires` condition, if
 *  any, passes CSS.supports. No CSS.supports at all means no. The squircle
 *  condition (native corner-shape or the mask fallback, lib/squircle-mode)
 *  counts the fallback only once it draws (`fallbackReady`). */
export function choiceSupported(choice: StyleChoiceMeta, fallbackReady: boolean = SQUIRCLE_FALLBACK_READY): boolean {
  if (choice.requires === undefined) return true
  if (typeof CSS === 'undefined' || typeof CSS.supports !== 'function') return false
  if (choice.requires === SQUIRCLE_REQUIRES) return cornerShapeRowVisible(probeSquircleEngine(), fallbackReady)
  try {
    return CSS.supports(choice.requires)
  } catch {
    return false
  }
}
