// Glass's scroll-edge bands (the Thread's header and footer, the Home nav's
// edges, every ScrollEdgeFrame): one masked backdrop blur under the tint.
// They were four stacked blurs, the phone's header stack; every auto-scroll
// frame of a streaming chat made WebKit re-sample each of them. The tint
// carries legibility, so one blur reads the same for a quarter of the work.
//
// Dev only: `localStorage['k2.glass.bands'] = 'classic'` (then reload) brings
// the four-layer bands back, to compare. Read once at load; a production
// build never reads it. A leaf: no imports, so anything may read it at load.

export type GlassBandsMode = 'lean' | 'classic'

/** The dev-only comparison switch's localStorage key. */
export const GLASS_BANDS_KEY = 'k2.glass.bands'

/** On <html> while the classic bands are on (dev only): the CSS gate for
 *  the four-layer rules. */
export const GLASS_BANDS_ATTR = 'data-glass-bands'

/** Which bands to draw. Production is always lean, whatever is stored. */
export function readGlassBandsMode(dev: boolean, read: () => string | null): GlassBandsMode {
  if (!dev) return 'lean'
  try {
    return read() === 'classic' ? 'classic' : 'lean'
  } catch {
    return 'lean'
  }
}

/** The mode for this load. */
export const GLASS_BANDS: GlassBandsMode = readGlassBandsMode(import.meta.env.DEV, () =>
  typeof localStorage === 'undefined' ? null : localStorage.getItem(GLASS_BANDS_KEY),
)

/** How many blur layers a band draws: the layer-count token. */
export const bandBlurLayerCount = (mode: GlassBandsMode): number => (mode === 'classic' ? 4 : 1)

/** This load's layer count. */
export const BAND_BLUR_LAYER_COUNT = bandBlurLayerCount(GLASS_BANDS)

/** Marks <html> for the classic CSS, or clears the mark. */
export function applyGlassBands(root: HTMLElement, mode: GlassBandsMode = GLASS_BANDS): void {
  if (mode === 'classic') root.setAttribute(GLASS_BANDS_ATTR, 'classic')
  else root.removeAttribute(GLASS_BANDS_ATTR)
}

// Once, at load, wherever a band is drawn: the CSS gate follows the layer
// count. Lean (production, always) leaves <html> alone.
if (GLASS_BANDS === 'classic' && typeof document !== 'undefined') applyGlassBands(document.documentElement)

// ── The tokens (Glass's, on <html>: globals.css) ─────────────────────────
// Live-tunable in dev: document.documentElement.style.setProperty(
// '--band-blur-size', '8px').

/** The one blur's size (its blur radius; named "size" so the corner-radius lint never reads it as a corner). */
export const BAND_BLUR_SIZE_VAR = '--band-blur-size'
/** Solid from the bar until this far into the band. */
export const BAND_BLUR_SOLID_VAR = '--band-blur-solid'
/** Clear by this far into the band. */
export const BAND_BLUR_CLEAR_VAR = '--band-blur-clear'

/** The tokens' defaults (the fallbacks where a band reads them). */
export const BAND_BLUR_SIZE_PX = 12
export const BAND_BLUR_SOLID_PCT = 40
export const BAND_BLUR_CLEAR_PCT = 100

/** The lean layer's backdrop filter. */
export const BAND_BLUR_FILTER = `blur(var(${BAND_BLUR_SIZE_VAR}, ${BAND_BLUR_SIZE_PX}px))`

/** The lean layer's mask, solid at the bar and clear away from it.
 *  `fromBar`: the gradient's direction from the bar into the band. */
export const bandBlurMask = (fromBar: string, on = 'black'): string =>
  `linear-gradient(${fromBar}, ${on} 0%, ${on} var(${BAND_BLUR_SOLID_VAR}, ${BAND_BLUR_SOLID_PCT}%), transparent var(${BAND_BLUR_CLEAR_VAR}, ${BAND_BLUR_CLEAR_PCT}%))`

/** The selector prefix for the classic rules (Glass with the dev switch on). */
export const GLASS_CLASSIC = `html[data-style="glass"][${GLASS_BANDS_ATTR}="classic"]`
