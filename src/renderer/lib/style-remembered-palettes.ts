// Each style's own palette picks, on this computer. Switching from one style
// to another and back brings back the light and dark palettes chosen for it,
// instead of its defaults. The light/dark/Auto mode is shared by every style,
// so only the palettes are kept per style.
//
// stores/style.ts writes these on every apply (the current style's two
// slots); Settings → Themes reads them when it switches style. They are not
// part of the pre-paint mirror: index.html only reads the current style's
// keys (`k2.palette`, `k2.palette.dark`, `k2.palette.light`), which the store
// keeps in step with whatever is restored here.

import type { StyleMeta, StyleScheme } from '@/styles.generated'
import type { StyleSelection } from '@/lib/style-resolve'

const SCHEMES = ['dark', 'light'] as const

/** `k2.palette.<styleId>.<scheme>`: the palette that style shows for that
 *  appearance (its Auto pick, or the fixed mode's choice on that side). */
export const lsStylePaletteFor = (styleId: string, scheme: StyleScheme): string =>
  `k2.palette.${styleId}.${scheme}`

/** The style's saved picks, keeping only palettes the style still has. */
export function rememberedPalettes(style: StyleMeta): Partial<Record<StyleScheme, string>> {
  const out: Partial<Record<StyleScheme, string>> = {}
  for (const scheme of SCHEMES) {
    let id: string | null = null
    try {
      id = localStorage.getItem(lsStylePaletteFor(style.id, scheme))
    } catch {
      // Storage unavailable: the style's defaults.
    }
    if (id && style.palettes.some((p) => p.id === id)) out[scheme] = id
  }
  return out
}

/** Save the style's two slots. Best-effort: a failure only costs the memory. */
export function rememberPalettes(styleId: string, slots: Record<StyleScheme, string>): void {
  try {
    for (const scheme of SCHEMES) localStorage.setItem(lsStylePaletteFor(styleId, scheme), slots[scheme])
  } catch {
    // The look in use is unaffected.
  }
}

/** The selection for switching to `style`: its own remembered palettes, or
 *  its defaults where none is remembered (or the remembered one is gone).
 *  The scheme mode carries over; so does the density where the style has it. */
export function selectionForStyle(style: StyleMeta, current: StyleSelection): StyleSelection {
  const gapsPreset =
    style.capabilities.gaps && style.gapPresets.includes(current.gapsPreset) ? current.gapsPreset : ''
  if (current.styleId === style.id) {
    return { styleId: style.id, paletteId: current.paletteId, schemeMode: current.schemeMode, gapsPreset }
  }
  // A fixed mode shows its own side; Auto's paletteId is the dark side's.
  const side: StyleScheme = current.schemeMode === 'light' ? 'light' : 'dark'
  const remembered = rememberedPalettes(style)
  return {
    styleId: style.id,
    paletteId: remembered[side] ?? style.defaultPalettes[side] ?? style.defaultPalette,
    schemeMode: current.schemeMode,
    gapsPreset,
    // Always set, even empty: the other style's picks must not carry over.
    autoPalettes: remembered,
  }
}
