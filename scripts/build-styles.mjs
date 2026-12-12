#!/usr/bin/env node
// Compiles Style packages (styles/<id>/) into src/renderer/styles.generated.css.
//
//   node scripts/build-styles.mjs          # build
//   node scripts/build-styles.mjs --check  # verify the committed output is current (CI)
//   node scripts/build-styles.mjs --watch  # rebuild on styles/ changes (live style
//                                          # authoring: vite dev hot-reloads the output)
//
// Emits, in order:
//   :root                                → the default style's default palette (pre-stamp fallback)
//   [data-style="<id>"]                  → the style's non-color tokens
//   [data-style="<id>"][data-palette=…]  → each palette's color + terminal slots
//   html[data-style="<id>"][data-squircle="fallback"][data-squircle-ready]
//                                        → the corner roles as plain radii
//                                          matched to the squircle, for an
//                                          engine without corner-shape
//   :root (last)                         → the squircle mask images (--sq-*,
//                                          scripts/squircle-svg.mjs), the same
//                                          in every style
//
// Every slot below is REQUIRED in every style/palette — a missing slot is a
// hard build failure, never a silent fallback.

import { readdirSync, readFileSync, writeFileSync, statSync, watch } from 'node:fs'
import { join, dirname, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawnSync } from 'node:child_process'
import { choiceErrors } from './style-choices.mjs'
import { SQUIRCLE_MATCH, squircleCustomProperties } from './squircle-svg.mjs'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
const STYLES_DIR = join(ROOT, 'styles')
const OUT_FILE = join(ROOT, 'src', 'renderer', 'styles.generated.css')
const OUT_TS_FILE = join(ROOT, 'src', 'renderer', 'styles.generated.ts')
const DEFAULT_STYLE = 'terminal'

const REQUIRED_TOKEN_SLOTS = {
  // One knob (base) and the corner roles derived from it, then the shape
  // roles (pill, badge, status, avatar), which are constants: a circle stays a
  // circle at any base.
  radius: [
    'base', 'box', 'panel', 'dialog', 'menu', 'field', 'field-multiline', 'control', 'selector', 'tab', 'cell',
    'bubble', 'thread', 'pill', 'badge', 'status', 'avatar',
  ],
  // Continuous corners: corner-shape's superellipse() parameter, the shapes
  // containers, controls and avatars read, and comp, how much bigger a
  // container corner is drawn where the engine draws corner-shape (a
  // continuous corner at the same radius reads smaller): 1, and comp-squircle
  // inside the @supports block. radius-box and radius-field-multiline are the
  // old names of the roles, kept for one release.
  corner: ['k', 'shape-box', 'shape-control', 'shape-avatar', 'comp', 'comp-squircle', 'radius-box', 'radius-field-multiline'],
  chamfer: ['surface', 'control', 'chip', 'send'],
  control: ['check', 'switch-width', 'switch-height', 'switch-knob', 'switch-sm-width', 'switch-sm-height', 'switch-sm-knob', 'slider-track', 'slider-thumb', 'search-height', 'search-icon'],
  gap: ['pane', 'tile', 'section'],
  inset: ['window', 'menu'],
  divider: ['width', 'color'],
  ring: ['surface', 'field', 'focus'],
  shadow: ['1', '2', '3', '4', '5'],
  material: ['blur', 'saturate', 'tint', 'tint-opacity', 'edge', 'sheen'],
  tile: ['fill', 'raised', 'edge', 'sheen', 'shadow'],
  density: ['scale'],
  motion: ['duration-fast', 'duration-medium', 'duration-slow', 'ease-standard', 'ease-out-soft', 'press-scale'],
  // `code`, not `mono`: Tailwind v4 owns --font-mono (every font-mono utility reads it).
  font: ['ui', 'display', 'code'],
  // `type`, not `text`: Tailwind v4 owns --text-* (--text-xs would resize every text-xs utility).
  type: ['micro', 'xs', 'sm', 'md', 'lg', 'xl'],
}

const REQUIRED_COLOR_SLOTS = [
  'bg', 'bg-surface', 'bg-elevated', 'bg-inset', 'bg-stripe', 'bg-canvas', 'bg-hover',
  'border', 'border-strong', 'control-edge', 'divider',
  'text-primary', 'text-secondary', 'text-muted',
  'accent', 'accent-hover', 'accent-soft', 'on-accent',
  'status-working', 'status-error', 'status-ok', 'status-warn',
  'status-ok-soft', 'status-warn-soft', 'status-error-soft', 'neutral', 'control-track-off',
  'status-error-bright', 'status-error-text', 'status-working-soft',
  'status-warn-text', 'status-needs-you', 'status-warn-amber', 'status-warn-amber-soft', 'status-warn-amber-bright',
  'status-ok-hover', 'danger', 'danger-active', 'on-danger', 'on-warn',
  'wash-1', 'wash-2', 'wash-3', 'scrim', 'danger-muted', 'row-hover',
  // A name or time drawn on video (the call's tiles): readable on any picture.
  'media-label-bg', 'media-label-text',
  // Around a picture that doesn't fill its frame: black, as players keep it.
  'media-letterbox',
  'diff-add-text', 'diff-remove-text', 'diff-modified-border',
  'code-inline', 'danger-hover',
  'overlay-soft-bg', 'overlay-soft-border',
  'scrollbar-thumb', 'scrollbar-thumb-hover', 'scrollbar-thumb-strong', 'scrollbar-thumb-strong-hover',
  // The editors (build-editors.md E1a): code colours, live presence, find and
  // the selection. A custom look must carry them too, so restoring a default
  // look always brings them back.
  'syntax-keyword', 'syntax-string', 'syntax-number', 'syntax-comment',
  'syntax-function', 'syntax-type', 'syntax-property', 'syntax-punctuation',
  'presence-1', 'presence-2', 'presence-3', 'presence-4',
  'find-match', 'find-match-current', 'selection',
  // The live 3D picture's stage (build-live-scene.md): dark in every look.
  'stage',
  // The CAD viewer's drawing area: dark in every look (a dark look's own background).
  'cad-sheet',
  // The selected tab's fill, which the header row under it (a file tab's
  // header, the old viewer's toolbar) shares, so the tab runs into its header.
  'tab-active',
]

const REQUIRED_TERMINAL_SLOTS = ['fg', 'bg', 'cursor', 'selection', 'ansi']

function fail(msg) {
  console.error(`build-styles: ERROR: ${msg}`)
  process.exit(1)
}

function readJson(path) {
  let raw
  try {
    raw = readFileSync(path, 'utf8')
  } catch (e) {
    fail(`cannot read ${relative(ROOT, path)}: ${e.message}`)
  }
  try {
    return JSON.parse(raw)
  } catch (e) {
    fail(`${relative(ROOT, path)} is not valid JSON: ${e.message}`)
  }
}

function tokenValue(file, group, key, token) {
  if (token === undefined) fail(`${file}: missing required slot ${group}.${key}`)
  if (typeof token !== 'object' || token.$value === undefined)
    fail(`${file}: slot ${group}.${key} must be a { "$value": ... } token`)
  return token.$value
}

function emitDecl(lines, name, value) {
  lines.push(`  ${name}: ${value};`)
}

// Gap presets may only override layout-domain slots — a preset is a spacing
// variant, not a whole sub-style.
const GAP_PRESET_ALLOWED = ['gap.pane', 'gap.tile', 'gap.section', 'inset.window', 'divider.width', 'divider.color']

function buildGapPresets(file, tokens) {
  const presets = {}
  for (const [name, overrides] of Object.entries(tokens.gapPresets ?? {})) {
    if (!/^[a-z][a-z0-9-]*$/.test(name)) fail(`${file}: gap preset name "${name}" must be kebab-case`)
    const lines = []
    for (const [path, value] of Object.entries(overrides)) {
      if (!GAP_PRESET_ALLOWED.includes(path))
        fail(`${file}: gap preset "${name}" overrides "${path}" — only ${GAP_PRESET_ALLOWED.join(', ')} are allowed`)
      if (typeof value !== 'string') fail(`${file}: gap preset "${name}"."${path}" must be a string value`)
      emitDecl(lines, `--${path.replace('.', '-')}`, value)
    }
    if (lines.length === 0) fail(`${file}: gap preset "${name}" is empty`)
    presets[name] = lines
  }
  return presets
}

function buildTokenDecls(file, tokens) {
  const lines = []
  for (const [group, keys] of Object.entries(REQUIRED_TOKEN_SLOTS)) {
    if (!tokens[group]) fail(`${file}: missing required token group "${group}"`)
    for (const key of keys) {
      emitDecl(lines, `--${group}-${key}`, tokenValue(file, group, key, tokens[group][key]))
    }
    for (const extra of Object.keys(tokens[group])) {
      if (extra.startsWith('$')) continue
      if (!keys.includes(extra)) emitDecl(lines, `--${group}-${extra}`, tokenValue(file, group, extra, tokens[group][extra]))
    }
  }
  return lines
}

function buildPaletteDecls(file, palette) {
  const lines = []
  if (!palette.color) fail(`${file}: missing "color" group`)
  for (const key of REQUIRED_COLOR_SLOTS) {
    emitDecl(lines, `--color-${key}`, tokenValue(file, 'color', key, palette.color[key]))
  }
  for (const extra of Object.keys(palette.color)) {
    if (extra.startsWith('$')) continue
    if (!REQUIRED_COLOR_SLOTS.includes(extra)) emitDecl(lines, `--color-${extra}`, tokenValue(file, 'color', extra, palette.color[extra]))
  }
  if (!palette.terminal) fail(`${file}: missing "terminal" group`)
  for (const key of REQUIRED_TERMINAL_SLOTS) {
    if (palette.terminal[key] === undefined) fail(`${file}: missing required slot terminal.${key}`)
  }
  for (const key of ['fg', 'bg', 'cursor', 'selection']) {
    if (!/^#[0-9a-fA-F]{6}$/.test(palette.terminal[key].$value))
      fail(`${file}: terminal.${key} must be #rrggbb (Kessel needs integer colors)`)
  }
  emitDecl(lines, '--term-fg', palette.terminal.fg.$value)
  emitDecl(lines, '--term-bg', palette.terminal.bg.$value)
  emitDecl(lines, '--term-cursor', palette.terminal.cursor.$value)
  emitDecl(lines, '--term-selection', palette.terminal.selection.$value)
  const ansi = palette.terminal.ansi
  if (!Array.isArray(ansi) || ansi.length !== 16) fail(`${file}: terminal.ansi must be exactly 16 colors`)
  ansi.forEach((hex, i) => {
    if (!/^#[0-9a-fA-F]{6}$/.test(hex)) fail(`${file}: terminal.ansi[${i}] "${hex}" is not #rrggbb`)
    emitDecl(lines, `--term-ansi-${i}`, hex)
  })
  return lines
}

// Dials: user-adjustable knobs a manifest advertises (Settings→Styles).
// Each dial writes one CSS custom property; values live in localStorage
// (`k2.dial.<styleId>.<dialId>`) client-side, so the generator only has
// to validate the METADATA — loudly, like every other contract slot.
function buildDials(file, manifest) {
  const dials = manifest.dials ?? []
  if (!Array.isArray(dials)) fail(`${file}: "dials" must be an array`)
  const seen = new Set()
  for (const dial of dials) {
    if (typeof dial !== 'object' || dial === null) fail(`${file}: each dial must be an object`)
    for (const key of ['id', 'label', 'token', 'min', 'max']) {
      if (dial[key] === undefined) fail(`${file}: dial is missing required field "${key}"`)
    }
    if (!/^[a-z][a-z0-9-]*$/.test(dial.id)) fail(`${file}: dial id "${dial.id}" must be kebab-case`)
    if (seen.has(dial.id)) fail(`${file}: duplicate dial id "${dial.id}"`)
    seen.add(dial.id)
    if (typeof dial.token !== 'string' || !dial.token.startsWith('--'))
      fail(`${file}: dial "${dial.id}" token "${dial.token}" must be a CSS custom property (start with --)`)
    if (typeof dial.min !== 'number' || typeof dial.max !== 'number' || !(dial.min < dial.max))
      fail(`${file}: dial "${dial.id}" needs numeric min < max (got min=${dial.min}, max=${dial.max})`)
    if (dial.step !== undefined && (typeof dial.step !== 'number' || dial.step <= 0))
      fail(`${file}: dial "${dial.id}" step must be a positive number`)
    if (dial.unit !== undefined && typeof dial.unit !== 'string')
      fail(`${file}: dial "${dial.id}" unit must be a string`)
    if (dial.default !== undefined) {
      if (typeof dial.default !== 'number' || dial.default < dial.min || dial.default > dial.max)
        fail(`${file}: dial "${dial.id}" default ${dial.default} must lie within [${dial.min}, ${dial.max}]`)
    }
  }
  return dials
}

function loadStyle(id) {
  const dir = join(STYLES_DIR, id)
  const manifestFile = relative(ROOT, join(dir, 'style.json'))
  const manifest = readJson(join(dir, 'style.json'))
  for (const key of ['id', 'name', 'author', 'version', 'schemaVersion', 'defaultPalette', 'capabilities']) {
    if (manifest[key] === undefined) fail(`${manifestFile}: missing required field "${key}"`)
  }
  if (manifest.id !== id) fail(`${manifestFile}: id "${manifest.id}" must match folder name "${id}"`)
  if (manifest.schemaVersion !== 1) fail(`${manifestFile}: unsupported schemaVersion ${manifest.schemaVersion}`)
  if (manifest.hidden !== undefined && typeof manifest.hidden !== 'boolean')
    fail(`${manifestFile}: "hidden" must be a boolean`)
  if (manifest.hidden === true && id === DEFAULT_STYLE) fail(`${manifestFile}: the default style cannot be hidden`)
  const dials = buildDials(manifestFile, manifest)
  // Choices (Settings → Themes, e.g. Glass's Corner shape): see style-choices.mjs.
  const choiceProblems = choiceErrors(manifestFile, manifest)
  if (choiceProblems.length > 0) fail(choiceProblems[0])
  const choices = manifest.choices ?? []

  const tokensFile = relative(ROOT, join(dir, 'tokens.json'))
  const tokensJson = readJson(join(dir, 'tokens.json'))
  const tokenDecls = buildTokenDecls(tokensFile, tokensJson)
  const gapPresets = buildGapPresets(tokensFile, tokensJson)
  if (manifest.capabilities.gaps && Object.keys(gapPresets).length === 0)
    fail(`${manifestFile}: capabilities.gaps is true but tokens.json defines no gapPresets`)
  if (!manifest.capabilities.gaps && Object.keys(gapPresets).length > 0)
    fail(`${manifestFile}: tokens.json defines gapPresets but capabilities.gaps is false`)

  const palettesDir = join(dir, 'palettes')
  let paletteFiles
  try {
    paletteFiles = readdirSync(palettesDir).filter((f) => f.endsWith('.json')).sort()
  } catch {
    fail(`${relative(ROOT, palettesDir)}: style "${id}" has no palettes/ directory`)
  }
  if (paletteFiles.length === 0) fail(`style "${id}" has no palettes`)

  const palettes = paletteFiles.map((f) => {
    const file = relative(ROOT, join(palettesDir, f))
    const palette = readJson(join(palettesDir, f))
    for (const key of ['id', 'name', 'schemes']) {
      if (palette[key] === undefined) fail(`${file}: missing required field "${key}"`)
    }
    if (`${palette.id}.json` !== f) fail(`${file}: palette id "${palette.id}" must match filename`)
    return { ...palette, decls: buildPaletteDecls(file, palette) }
  })

  // Optional bounded overrides.css — the ONLY escape hatch beyond tokens.
  // Policy (community contract): scoped under [data-style="<id>"], no
  // remote assets, no imports, no !important.
  let overridesCss = null
  try {
    overridesCss = readFileSync(join(dir, 'overrides.css'), 'utf8')
  } catch {
    /* optional */
  }
  if (overridesCss !== null) {
    const oFile = relative(ROOT, join(dir, 'overrides.css'))
    const code = overridesCss.replace(/\/\*[\s\S]*?\*\//g, '') // policy applies to code, not comments
    if (/!important/.test(code)) fail(`${oFile}: !important is not allowed in style overrides`)
    if (/@import/.test(code)) fail(`${oFile}: @import is not allowed in style overrides`)
    if (/url\s*\(/i.test(code)) fail(`${oFile}: url() (remote/local assets) is not allowed in style overrides`)
    if (!code.includes(`[data-style="${id}"]`))
      fail(`${oFile}: overrides must be scoped under [data-style="${id}"]`)
  }

  if (!palettes.some((p) => p.id === manifest.defaultPalette))
    fail(`${manifestFile}: defaultPalette "${manifest.defaultPalette}" not found in palettes/`)

  for (const [scheme, paletteId] of Object.entries(manifest.defaultPalettes ?? {})) {
    if (!['dark', 'light'].includes(scheme)) fail(`${manifestFile}: defaultPalettes key "${scheme}" must be dark|light`)
    const palette = palettes.find((p) => p.id === paletteId)
    if (!palette) fail(`${manifestFile}: defaultPalettes.${scheme} "${paletteId}" not found in palettes/`)
    if (!palette.schemes.includes(scheme))
      fail(`${manifestFile}: defaultPalettes.${scheme} "${paletteId}" does not support scheme "${scheme}"`)
    if (!manifest.capabilities.schemes.includes(scheme))
      fail(`${manifestFile}: defaultPalettes.${scheme} set but capabilities.schemes lacks "${scheme}"`)
  }

  return { manifest, dials, choices, tokenDecls, matchedCorners: matchedCornerDecls(tokensFile, tokensJson), gapPresets, palettes, overridesCss }
}

/** The corner roles for an engine without corner-shape, or null for a style
 *  whose corners aren't squircles (corner.comp-squircle 1). Each role is drawn
 *  at --corner-match of the radius corner-shape would use; `keep` gives the
 *  text editors, the terminal and the PDF layers the style's own radii back.
 *  radius.tab stays: the tab strip measures its spacing from it. */
function matchedCornerDecls(file, json) {
  if (json.corner['comp-squircle'].$value === 1) return null
  const match = [`  --corner-match: ${SQUIRCLE_MATCH};`, '  --corner-comp: var(--corner-comp-squircle);']
  const keep = ['  --corner-match: 1;', `  --corner-comp: ${json.corner.comp.$value};`]
  for (const [role, { $value }] of Object.entries(json.radius)) {
    const value = String($value)
    if (role === 'base' || role === 'tab' || !value.includes('var(')) continue
    if (/var\(--radius-(?!base\b)/.test(value)) fail(`${file}: radius.${role} reads another role; read radius.base, or its matched corner is scaled twice`)
    match.push(`  --radius-${role}: calc(${value} * var(--corner-match));`)
    keep.push(`  --radius-${role}: ${value};`)
  }
  return { match, keep }
}

// ── Build ────────────────────────────────────────────────────────────

const styleIds = readdirSync(STYLES_DIR)
  .filter((f) => statSync(join(STYLES_DIR, f)).isDirectory())
  .sort()
if (!styleIds.includes(DEFAULT_STYLE)) fail(`default style "${DEFAULT_STYLE}" not found in styles/`)

const styles = styleIds.map(loadStyle)
const out = []

out.push('/* AUTO-GENERATED by scripts/build-styles.mjs — DO NOT EDIT BY HAND.')
out.push(' * Source of truth: styles/<id>/{style.json,tokens.json,palettes/*.json}.')
out.push(' * Rebuild with: bun run styles:build (and commit the result). */')
out.push('')

// :root fallback = default style + its default palette, so everything renders
// correctly even before (or without) the data-style stamp on <html>.
const def = styles.find((s) => s.manifest.id === DEFAULT_STYLE)
const defPalette = def.palettes.find((p) => p.id === def.manifest.defaultPalette)
out.push(`/* Fallback: ${def.manifest.name} / ${defPalette.name} */`)
out.push(':root {')
out.push(...def.tokenDecls, ...defPalette.decls)
out.push('}')

for (const style of styles) {
  out.push('')
  out.push(`/* ── Style: ${style.manifest.name} (${style.manifest.id}) v${style.manifest.version} ── */`)
  out.push(`[data-style="${style.manifest.id}"] {`)
  out.push(...style.tokenDecls)
  out.push('}')
  for (const [preset, decls] of Object.entries(style.gapPresets)) {
    out.push(`[data-style="${style.manifest.id}"][data-gaps="${preset}"] {`)
    out.push(...decls)
    out.push('}')
  }
  for (const palette of style.palettes) {
    out.push(`[data-style="${style.manifest.id}"][data-palette="${palette.id}"] {`)
    out.push(...palette.decls)
    out.push('}')
  }
  if (style.matchedCorners) {
    const root = `html[data-style="${style.manifest.id}"][data-squircle="fallback"][data-squircle-ready]`
    out.push('/* Squircle corners without corner-shape: each role as a plain radius matched to the curve (corners-squircle-match.css). */')
    out.push(`${root}:not([data-zen-root]) {`, ...style.matchedCorners.match, '}')
    out.push(`${root} :is(.xterm, .cm-editor, .textLayer, .annotationLayer):not([data-zen-root], [data-zen-root] *) {`, ...style.matchedCorners.keep, '}')
  }
  if (style.overridesCss) {
    out.push(`/* ── ${style.manifest.id}/overrides.css (policy-checked: scoped, no !important/url/@import) ── */`)
    out.push(style.overridesCss.trimEnd())
  }
}

// The squircle mask images (scripts/squircle-svg.mjs): continuous corners
// for engines without corner-shape, read as var(--sq-*). Not tokens, so no
// style overrides them; a Garden reads them as none (lib/zen/zen-style-shield).
out.push('')
out.push('/* ── Squircle masks: generated by scripts/squircle-svg.mjs, never edited by hand ── */')
out.push(':root {')
for (const [name, value] of squircleCustomProperties()) emitDecl(out, name, value)
out.push('}')
out.push('')

const css = out.join('\n')

// ── Typed registry (styles.generated.ts) ────────────────────────────
// Style metadata for the picker UI + the Kessel terminal bridge, so the
// renderer never parses style packages at runtime. Terminal colors are
// pre-converted to 0xRRGGBB integers in KesselColorsConfig shape.

const hexToInt = (hex) => parseInt(hex.slice(1), 16)

function paletteMeta(palette) {
  const c = (key) => palette.color[key].$value
  return {
    id: palette.id,
    name: palette.name,
    schemes: palette.schemes,
    swatch: {
      bg: c('bg'),
      surface: c('bg-surface'),
      elevated: c('bg-elevated'),
      accent: c('accent'),
      textPrimary: c('text-primary'),
      border: c('border'),
    },
    terminal: {
      foreground: hexToInt(palette.terminal.fg.$value),
      background: hexToInt(palette.terminal.bg.$value),
      palette: palette.terminal.ansi.map(hexToInt),
      cursor: { text: null, cursor: hexToInt(palette.terminal.cursor.$value) },
      selection: { text: null, background: hexToInt(palette.terminal.selection.$value) },
    },
  }
}

const registry = styles.map((s) => {
  const entry = {
    id: s.manifest.id,
    name: s.manifest.name,
    author: s.manifest.author,
    description: s.manifest.description ?? '',
    defaultPalette: s.manifest.defaultPalette,
    defaultPalettes: s.manifest.defaultPalettes ?? {},
    capabilities: s.manifest.capabilities,
    gapPresets: Object.keys(s.gapPresets),
    dials: s.dials,
    choices: s.choices,
    palettes: s.palettes.map(paletteMeta),
  }
  // Optional WebGL text-weight override from style.json. Omitted when
  // unset so the runtime derives from terminal bg luminance.
  if (typeof s.manifest.terminalTextGamma === 'number' && Number.isFinite(s.manifest.terminalTextGamma)) {
    entry.terminalTextGamma = s.manifest.terminalTextGamma
  }
  // Retired look: still compiled, left out of the Settings picker.
  if (s.manifest.hidden === true) entry.hidden = true
  return entry
})

const ts = `/* AUTO-GENERATED by scripts/build-styles.mjs — DO NOT EDIT BY HAND.
 * Source of truth: styles/<id>/{style.json,tokens.json,palettes/*.json}.
 * Rebuild with: bun run styles:build (and commit the result). */

export type StyleScheme = 'dark' | 'light'

/** Matches KesselColorsConfig (src/renderer/kessel/config.ts). */
export interface StyleTerminalColors {
  foreground: number
  background: number
  palette: readonly number[]
  cursor: { text: number | null; cursor: number }
  selection: { text: number | null; background: number }
}

export interface StylePaletteMeta {
  id: string
  name: string
  schemes: readonly StyleScheme[]
  swatch: { bg: string; surface: string; elevated: string; accent: string; textPrimary: string; border: string }
  terminal: StyleTerminalColors
}

/** A user-adjustable knob the style's manifest advertises. The dial
 *  writes \`token\` as an inline custom property on <html>; values are
 *  per-user (localStorage \`k2.dial.<styleId>.<dialId>\`). */
export interface StyleDialMeta {
  id: string
  label: string
  /** CSS custom property the dial writes, e.g. --material-blur. */
  token: string
  min: number
  max: number
  step?: number
  /** Unit appended when writing the token, e.g. 'px'. */
  unit?: string
  /** Resting value when the user hasn't adjusted the dial. */
  default?: number
}

/** One option of a style choice. \`tokens\` are the CSS custom properties
 *  it writes inline on <html> when chosen (none for the default). */
export interface StyleChoiceOptionMeta {
  id: string
  label: string
  tokens?: Readonly<Record<string, string>>
}

/** A set of named options the style's manifest advertises (Settings →
 *  Themes), e.g. Glass's Corner shape. The pick is per-user (localStorage
 *  \`k2.choice.<styleId>.<choiceId>\`); only a saved option other than the
 *  default is stamped, so with none the token file shows through. */
export interface StyleChoiceMeta {
  id: string
  label: string
  /** The option in use when nothing is saved. It stamps nothing. */
  default: string
  /** A CSS @supports condition: the choice is offered only where
   *  CSS.supports(requires) is true. */
  requires?: string
  options: readonly StyleChoiceOptionMeta[]
}

export interface StyleMeta {
  id: string
  name: string
  author: string
  description: string
  defaultPalette: string
  defaultPalettes: Partial<Record<StyleScheme, string>>
  capabilities: { gaps: boolean; backdrop: boolean; schemes: readonly StyleScheme[] }
  gapPresets: readonly string[]
  dials: readonly StyleDialMeta[]
  choices: readonly StyleChoiceMeta[]
  palettes: readonly StylePaletteMeta[]
  /** Optional WebGL text-weight gamma override. When absent, derived
   *  from the resolved palette's terminal background luminance
   *  (dark → 0.7, light → 1.05). See src/renderer/lib/text-gamma.ts. */
  terminalTextGamma?: number
  /** Compiled but left out of the Settings picker (a retired look). */
  hidden?: boolean
}

export const DEFAULT_STYLE_ID = ${JSON.stringify(DEFAULT_STYLE)}

export const STYLES: readonly StyleMeta[] = ${JSON.stringify(registry, null, 2)}

export function getStyle(id: string): StyleMeta | undefined {
  return STYLES.find((s) => s.id === id)
}

export function getPalette(styleId: string, paletteId: string): StylePaletteMeta | undefined {
  return getStyle(styleId)?.palettes.find((p) => p.id === paletteId)
}
`

if (process.argv.includes('--check')) {
  for (const [file, content] of [[OUT_FILE, css], [OUT_TS_FILE, ts]]) {
    let current = ''
    try {
      current = readFileSync(file, 'utf8')
    } catch {
      fail(`${relative(ROOT, file)} does not exist — run: bun run styles:build`)
    }
    if (current !== content) fail(`${relative(ROOT, file)} is stale — run: bun run styles:build and commit`)
  }
  console.log(`build-styles: generated outputs are current (${styles.length} style(s))`)
} else {
  writeFileSync(OUT_FILE, css)
  writeFileSync(OUT_TS_FILE, ts)
  const paletteCount = styles.reduce((n, s) => n + s.palettes.length, 0)
  console.log(`build-styles: wrote ${relative(ROOT, OUT_FILE)} + .ts registry (${styles.length} style(s), ${paletteCount} palette(s))`)
}

// Live style authoring: rebuild on every styles/ change. Each rebuild runs
// in a child process so a validation failure prints its error and the watch
// survives (fail() calls process.exit). Pair with `bun run vite:dev` (or
// `bun run dev`) — vite hot-reloads the regenerated outputs into the app.
if (process.argv.includes('--watch')) {
  console.log('build-styles: watching styles/ for changes… (ctrl-c to stop)')
  let timer = null
  watch(STYLES_DIR, { recursive: true }, (_event, filename) => {
    clearTimeout(timer)
    timer = setTimeout(() => {
      console.log(`build-styles: ${filename ?? 'styles/'} changed — rebuilding`)
      const r = spawnSync(process.execPath, [fileURLToPath(import.meta.url)], { stdio: 'inherit' })
      if (r.status !== 0) console.error('build-styles: fix the error above — still watching')
    }, 150)
  })
}
