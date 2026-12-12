// prd-zen-mode-v1 Z20 — the Styles shield: Zen never shows a Styles value.
//
// Zen reuses a few app components (the Thread's markdown body, its choice
// and secret cards, the app menu, the window buttons). Those read the
// Styles variables (`--color-*`, `--font-ui`, `--radius-*`, `--term-*`,
// `--shadow-*`, `--inset-*`, `--material-*` and every other token group the
// style builder emits),
// so inside Zen they used to paint with the user's Style: with a dark
// Style, `.chat-markdown p { color: var(--color-text-primary) }` drew
// near-white text on Zen's light agent bubble.
//
// The fix is one mapping, not per-component patches: the Zen root re-points
// every Styles variable at a Zen token (`ZEN_STYLE_SHIELD`), and each
// message bubble re-points the text ones again at that bubble's own text
// colour (`zenBubbleShield`). Whatever a reused component reads inside the
// Zen subtree is then a Zen value, in both Zen schemes and under any Style.
//
// `zen-text-contrast.test.tsx` holds every `:root` variable of
// `styles.generated.css` to this table, so a new Styles token can't leak.

import { ZEN_TERMINAL_ANSI_KEYS, zenTerminalVar } from './zen-tokens'

const zen = (token: string): string => `var(--zen-${token})`
const mix = (token: string, pct: number): string => `color-mix(in srgb, var(--zen-${token}) ${pct}%, transparent)`

const TERM_VARS: Record<string, string> = {
  '--term-fg': `var(${zenTerminalVar('foreground')})`,
  '--term-bg': `var(${zenTerminalVar('background')})`,
  '--term-cursor': `var(${zenTerminalVar('cursor')})`,
  '--term-selection': `var(${zenTerminalVar('selection')})`,
  ...Object.fromEntries(ZEN_TERMINAL_ANSI_KEYS.map((k, i) => [`--term-ansi-${i}`, `var(${zenTerminalVar(k)})`])),
}

/**
 * Every Styles variable, as a Zen value. Set on the Zen root, under the
 * theme's own `--zen-*` values.
 */
export const ZEN_STYLE_SHIELD: Readonly<Record<string, string>> = {
  // Surfaces
  '--color-bg': zen('canvas'),
  '--color-bg-canvas': zen('canvas'),
  '--color-bg-surface': zen('surface'),
  '--color-bg-elevated': zen('surface-raised'),
  '--color-bg-inset': zen('surface'),
  '--color-bg-stripe': mix('text', 4),
  '--color-bg-hover': zen('surface-raised'),
  '--color-border': zen('border'),
  '--color-border-strong': mix('text', 25),
  '--color-control-edge': zen('border'),
  // A Button's hover in a Garden stays what it was: the default Button's
  // border step, the quiet Button's raised fill.
  '--color-control-hover': zen('border'),
  '--color-control-hover-quiet': zen('surface-raised'),
  '--color-divider': zen('border'),
  // The selected tab and the header row under it: a Garden draws its own.
  '--color-tab-active': zen('surface'),
  // Text
  '--color-text': zen('text'),
  '--color-text-primary': zen('text'),
  '--color-text-secondary': zen('text'),
  '--color-text-muted': zen('text-muted'),
  '--color-code-inline': zen('text'),
  // Accent
  '--color-accent': zen('accent'),
  '--color-accent-hover': zen('accent'),
  '--color-accent-soft': zen('accent'),
  '--color-accent-active': zen('accent'),
  '--color-accent-text': zen('accent'),
  '--color-accent-fill': zen('accent'),
  '--color-accent-fill-hover': zen('accent'),
  '--color-accent-edge': zen('accent'),
  '--color-on-accent': zen('accent-text'),
  '--color-on-danger': zen('accent-text'),
  '--color-on-warn': zen('canvas'),
  // Status
  '--color-status-working': zen('working'),
  '--color-status-working-soft': zen('working'),
  '--color-status-ok': zen('ok'),
  '--color-status-ok-soft': zen('ok'),
  '--color-status-ok-hover': zen('ok'),
  '--color-status-success': zen('ok'),
  '--color-status-success-soft': zen('ok'),
  '--color-success': zen('ok'),
  '--color-good': zen('ok'),
  '--color-status-warn': zen('needs-you'),
  '--color-status-warn-soft': zen('needs-you'),
  '--color-status-warn-text': zen('needs-you'),
  '--color-status-warn-amber': zen('needs-you'),
  '--color-status-needs-you': zen('needs-you'),
  '--color-status-warn-amber-soft': zen('needs-you'),
  '--color-status-warn-amber-bright': zen('needs-you'),
  '--color-status-warning-soft': zen('needs-you'),
  '--color-status-error': zen('danger'),
  '--color-status-error-soft': zen('danger'),
  '--color-status-error-bright': zen('danger'),
  '--color-status-error-text': zen('danger'),
  '--color-danger': zen('danger'),
  '--color-danger-hover': zen('danger'),
  '--color-danger-active': zen('danger'),
  '--color-danger-muted': zen('danger'),
  '--color-bad': zen('danger'),
  '--color-neutral': zen('idle'),
  '--color-control-track-off': zen('border'),
  // Chart series (Usage): Gardens chart with their own palette.
  '--color-chart-1': zen('accent'),
  '--color-chart-2': zen('working'),
  '--color-chart-3': zen('needs-you'),
  '--color-chart-4': zen('ok'),
  '--color-chart-other': zen('idle'),
  '--color-diff-add-text': zen('working'),
  '--color-diff-remove-text': zen('danger'),
  '--color-diff-modified-border': zen('working'),
  // Editors: a Garden colours its own code; reused editors read as text.
  '--color-syntax-keyword': zen('accent'),
  '--color-syntax-string': zen('text'),
  '--color-syntax-number': zen('text'),
  '--color-syntax-comment': zen('text-muted'),
  '--color-syntax-function': zen('text'),
  '--color-syntax-type': zen('text'),
  '--color-syntax-property': zen('text'),
  '--color-syntax-punctuation': zen('text'),
  '--color-presence-1': zen('accent'),
  '--color-presence-2': zen('working'),
  '--color-presence-3': zen('needs-you'),
  '--color-presence-4': zen('idle'),
  '--color-find-match': mix('needs-you', 24),
  '--color-find-match-current': mix('needs-you', 36),
  '--color-selection': mix('accent', 25),
  // The live 3D picture's stage: a Garden's own inset surface.
  '--color-stage': zen('surface'),
  // The CAD viewer's drawing area: a Garden's own inset surface, as the stage.
  '--color-cad-sheet': zen('surface'),
  // Washes, overlays, scrollbars
  '--color-wash-1': mix('text', 5),
  '--color-wash-2': mix('text', 10),
  '--color-wash-3': mix('text', 20),
  '--color-row-hover': mix('text', 8),
  '--color-overlay-soft-bg': mix('text', 6),
  '--color-overlay-soft-border': mix('text', 8),
  '--color-scrim': 'rgba(0, 0, 0, 0.32)',
  // Labels on video: the picture is the call's, never the theme's.
  '--color-media-label-bg': 'rgba(0, 0, 0, 0.62)',
  '--color-media-label-text': '#ffffff',
  // Around a picture that doesn't fill its box: black, as every palette has it.
  '--color-media-letterbox': 'rgb(0, 0, 0)',
  '--color-scrollbar-thumb': mix('text-muted', 30),
  '--color-scrollbar-thumb-hover': mix('text-muted', 50),
  '--color-scrollbar-thumb-strong': mix('text-muted', 45),
  '--color-scrollbar-thumb-strong-hover': mix('text-muted', 65),
  // Rings (Bezel's edge lines)
  '--color-ring-edge': zen('border'),
  '--color-ring-edge-strong': zen('border'),
  '--color-ring-gap': zen('canvas'),
  '--color-ring-hairline': zen('border'),
  '--color-ring-hairline-soft': zen('border'),
  '--color-ring-hairline-outer': zen('border'),
  '--color-ring-key-line': zen('border'),
  '--color-ring-key-shade': 'transparent',
  '--color-ring-shadow': 'transparent',
  '--divider-color': zen('border'),
  // Type and shape
  '--font-ui': zen('font-family'),
  '--font-display': zen('font-family'),
  // Every radius role, and the base the Corners setting moves: a Garden keeps
  // its own corners at any setting.
  '--radius-base': 'calc(var(--zen-radius) / 2)',
  '--radius-box': 'calc(var(--zen-radius) / 2)',
  '--radius-panel': 'calc(var(--zen-radius) / 2)',
  '--radius-dialog': 'calc(var(--zen-radius) / 2)',
  '--radius-control': 'calc(var(--zen-radius) / 2)',
  '--radius-tab': 'calc(var(--zen-radius) / 2)',
  '--radius-bubble': 'calc(var(--zen-radius) / 2)',
  '--radius-thread': 'calc(var(--zen-radius) / 2)',
  '--radius-avatar': 'calc(var(--zen-radius) / 2)',
  '--radius-field': 'calc(var(--zen-radius) / 2)',
  '--radius-field-multiline': 'calc(var(--zen-radius) / 2)',
  '--radius-selector': 'calc(var(--zen-radius) / 2)',
  '--radius-pill': 'calc(var(--zen-radius) / 2)',
  '--radius-badge': 'calc(var(--zen-radius) / 2)',
  // Gardens draw their own status marks; the nav's stay square inside Zen.
  '--radius-status': '0px',
  '--radius-menu': 'calc(var(--zen-radius) / 2)',
  '--radius-cell': 'calc(var(--zen-radius) / 2)',
  // Continuous corners are Glass's: a Garden keeps plain circular ones.
  '--corner-k': '1',
  '--corner-shape-box': 'round',
  '--corner-shape-control': 'round',
  '--corner-shape-avatar': 'round',
  '--corner-comp': '1',
  '--corner-comp-squircle': '1',
  '--corner-match': '1',
  '--corner-radius-box': 'calc(var(--zen-radius) / 2)',
  '--corner-radius-field-multiline': 'calc(var(--zen-radius) / 2)',
  // The squircle mask images (scripts/squircle-svg.mjs): none, so a mask
  // rule that reached into a Garden would draw nothing.
  '--sq-fill': 'none',
  '--sq-ring-box': 'none',
  '--sq-ring-multiline': 'none',
  '--sq-ring-menu': 'none',
  '--sq-ring-control': 'none',
  '--sq-ring-cell': 'none',
  '--font-code': zen('terminal-font-family'),
  '--chamfer-surface': '0px',
  '--chamfer-control': '0px',
  '--chamfer-chip': '0px',
  '--chamfer-send': '0px',
  '--control-check': '14px',
  '--control-switch-width': '36px',
  '--control-switch-height': '20px',
  '--control-switch-knob': '16px',
  '--control-switch-sm-width': '28px',
  '--control-switch-sm-height': '14px',
  '--control-switch-sm-knob': '10px',
  '--control-slider-track': '3.5px',
  '--control-slider-thumb': '10px',
  '--control-search-height': '36px',
  '--control-search-icon': '16px',
  '--type-micro': '9px',
  '--type-xs': '10px',
  '--type-sm': '11px',
  '--type-md': '12px',
  '--type-lg': '13px',
  '--type-xl': '15px',
  // Tiles and material edges
  '--tile-fill': zen('surface'),
  '--tile-raised': zen('surface-raised'),
  '--tile-edge': zen('border'),
  '--tile-edge-width': '1px',
  '--tile-sheen': '0 0 #0000',
  '--tile-shadow': '0 0 #0000',
  '--material-edge': 'transparent',
  '--color-frost-fill': mix('text', 10),
  '--color-frost-edge': mix('text', 22),
  '--color-frost-sheen': mix('text', 28),
  '--color-bubble-agent': zen('bubble-agent'),
  '--color-thread-raised': zen('surface-raised'),
  '--color-shadow': 'transparent',
  '--color-shadow-soft': 'transparent',
  '--material-sheen': '0 0 #0000',
  // Frost: a Garden draws no blur or tint of the Style's.
  '--material-blur': '0px',
  '--material-saturate': '100%',
  '--material-tint': 'transparent',
  '--material-tint-opacity': '0',
  // Elevation. In-page levels stay flat, as a Garden's tiles are
  // (--tile-shadow). Floats keep a shadow, or a menu drawn on the Garden's
  // canvas reads as part of the page: level 3 is menus, pickers and toasts,
  // 4 a raised popover, 5 a dialog. Neutral black at low alpha, the Glass
  // float geometry, so it reads as lift on a light or a dark Garden and
  // never carries a Style's colour.
  '--shadow-1': '0 0 #0000',
  '--shadow-2': '0 0 #0000',
  '--shadow-3': '0 8px 24px rgba(0, 0, 0, 0.22), 0 1px 3px rgba(0, 0, 0, 0.16)',
  '--shadow-4': '0 16px 40px rgba(0, 0, 0, 0.24), 0 2px 6px rgba(0, 0, 0, 0.16)',
  '--shadow-5': '0 24px 64px rgba(0, 0, 0, 0.28), 0 4px 16px rgba(0, 0, 0, 0.18)',
  // Rings: flat, as a Garden's tiles are.
  '--ring-surface': '0 0 #0000',
  '--ring-field': '0 0 #0000',
  '--ring-focus': '0 0 0 2px var(--zen-accent)',
  // Layout: the Garden's own gap, no window inset, a small menu inset.
  '--gap-pane': zen('gap'),
  '--gap-tile': 'calc(var(--zen-gap) / 2)',
  '--gap-section': zen('gap'),
  '--inset-window': '0px',
  '--inset-menu': '4px',
  '--divider-width': '6px',
  // Motion
  '--motion-ease-out-soft': 'ease-out',
  '--motion-ease-standard': 'ease-out',
  '--motion-duration-fast': '120ms',
  '--motion-duration-medium': '180ms',
  '--motion-duration-slow': '300ms',
  '--motion-duration-pulse': '2s',
  '--motion-press-scale': '1',
  // Density. Both rows are needed: --spacing computes on :root and children
  // inherit the result, so re-pointing --density-scale here can't reach it.
  '--density-scale': '1',
  '--spacing': '0.25rem',
  // Terminals
  ...TERM_VARS,
}

/** Which side of the conversation a bubble is on. */
export type ZenBubbleSide = 'me' | 'agent'

/**
 * The text variables again, for one message bubble: its own text colour
 * (`bubble-me-text` / `bubble-agent-text`) for body, headings, code and
 * table text; a softer mix of it for quotes; links in the agent's accent
 * (on my bubble, which is the accent, links take my text colour). Fills
 * (code, quotes, tables) are washes of the text colour so they read on
 * either bubble.
 */
export function zenBubbleShield(side: ZenBubbleSide): Record<string, string> {
  const text = side === 'me' ? 'bubble-me-text' : 'bubble-agent-text'
  return {
    '--color-text': zen(text),
    '--color-text-primary': zen(text),
    '--color-text-secondary': zen(text),
    '--color-text-muted': `color-mix(in srgb, var(--zen-${text}) 72%, transparent)`,
    '--color-code-inline': zen(text),
    '--color-accent': side === 'me' ? zen(text) : zen('accent'),
    // My bubble IS the accent. The agent's inherits: the Zen root's value in
    // a Garden, the Style's readable text colour in the desktop Thread.
    ...(side === 'me' ? { '--color-accent-text': zen(text) } : {}),
    '--color-bg': 'transparent',
    '--color-bg-elevated': mix(text, 10),
    '--color-bg-inset': mix(text, 8),
    '--color-bg-stripe': mix(text, 6),
    '--color-border': mix(text, 22),
    '--color-control-edge': mix(text, 22),
  }
}

/**
 * Rules a variable can't carry, under the Zen root: placeholders, and the
 * text selection inside bubbles (the app's rule mixes the accent, which on
 * my bubble is the bubble itself).
 */
export const ZEN_SHIELD_CSS = `
[data-zen-root] ::placeholder { color: var(--zen-text-muted); opacity: 1; }
[data-zen-root] :is(.k2-checkbox, .k2-radio, .k2-switch) { --color-control-edge: var(--color-border-strong); }
[data-zen-root] [data-zen-bubble="agent"] *::selection,
[data-zen-root] [data-zen-bubble="agent"]::selection { background: color-mix(in srgb, var(--zen-accent) 30%, transparent); color: var(--zen-bubble-agent-text); }
[data-zen-root] [data-zen-bubble="me"] *::selection,
[data-zen-root] [data-zen-bubble="me"]::selection { background: color-mix(in srgb, var(--zen-bubble-me-text) 35%, transparent); color: var(--zen-bubble-me-text); }
`
