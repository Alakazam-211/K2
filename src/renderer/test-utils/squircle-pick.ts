// What picking Squircle (Glass's Corner shape) puts inline on <html>, for tests
// that draw it without the style store. Round, the default, puts nothing.
import { STYLES } from '../styles.generated'

const squircle = STYLES.find((s) => s.id === 'glass')?.choices.find((c) => c.id === 'corner-shape')?.options.find((o) => o.id === 'squircle')
if (!squircle?.tokens) throw new Error('Glass has no Squircle option with tokens')

/** Its custom properties, by name. */
export const SQUIRCLE_TOKENS: Record<string, string> = { ...squircle.tokens }
/** The same, as a style attribute's text. */
export const SQUIRCLE_STYLE = Object.entries(SQUIRCLE_TOKENS).map(([k, v]) => `${k}: ${v}`).join('; ')

/** What every selector in corners-squircle.css carries on <html>: WebKit on
 *  Round switches the whole block off (lib/squircle-mode). */
export const NATIVE_RULES_ON = ':where(:not([data-plain-corners]))'
/** The stylesheet's text without it, for tests that read the rules by selector. */
export const readNativeRules = (css: string): string => css.split(NATIVE_RULES_ON).join('')
