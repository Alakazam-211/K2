// One radius system. Every corner in a style is a role derived from one knob,
// radius.base: `calc(var(--radius-base) * factor)`, and containers also
// multiply by corner.comp (1, or corner.comp-squircle where the engine draws
// continuous corners). Shape roles (pill, badge, status, avatar) are constants,
// so a circle stays a circle at any base. At the default base every role draws
// what it drew before. These pin the roles, their values, the Garden shield,
// the Thread's roles and the Tailwind names.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { SQUIRCLE_TOKENS, readNativeRules } from '../test-utils/squircle-pick'
import { ZEN_STYLE_SHIELD } from './zen/zen-style-shield'

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')
const REPO = join(RENDERER, '..', '..')
const read = (p: string): string => readFileSync(join(REPO, p), 'utf8')
const generated = read('src/renderer/styles.generated.css')

type Token = { $value: string | number }
const tokens = (style: string): Record<string, Record<string, Token>> => JSON.parse(read(`styles/${style}/tokens.json`))
const STYLE_IDS = readdirSync(join(REPO, 'styles')).filter((f) => statSync(join(REPO, 'styles', f)).isDirectory()).sort()

/** Corner roles: derived from the base. */
const CORNER_ROLES = ['box', 'panel', 'dialog', 'menu', 'field', 'field-multiline', 'control', 'selector', 'tab', 'cell', 'bubble', 'thread'] as const
/** Shape roles: a constant per style. */
const SHAPE_ROLES = ['pill', 'badge', 'status', 'avatar'] as const
const ROLES = [...CORNER_ROLES, ...SHAPE_ROLES]
/** Containers grow with corner.comp where corners are continuous. */
const COMPED = ['box', 'panel', 'dialog', 'field-multiline']

/** Glass at the default base, in an engine without corner-shape: today's values. */
const GLASS_TODAY: Record<string, number> = {
  box: 16, panel: 16, dialog: 16, menu: 16, field: 22, 'field-multiline': 12, control: 22, selector: 16,
  tab: 8, cell: 8, bubble: 18, thread: 14, pill: 999, badge: 9999, status: 9999, avatar: 9999,
}

// ── A small resolver over the generated CSS ─────────────────────────────

/** The declarations of one top-level block, e.g. `[data-style="glass"]`. */
function block(selector: string): Map<string, string> {
  const at = generated.indexOf(`\n${selector} {\n`)
  if (at < 0) throw new Error(`no block ${selector}`)
  const body = generated.slice(at, generated.indexOf('\n}', at + 1))
  const out = new Map<string, string>()
  for (const m of body.matchAll(/^\s+(--[a-z0-9-]+):\s*(.+);$/gm)) out.set(m[1], m[2])
  return out
}

/** Arithmetic over px lengths and plain numbers: calc(), + - * / and parentheses. */
function evaluate(expr: string): number {
  const src = expr.replace(/calc\(/g, '(')
  let i = 0
  const ws = (): void => {
    while (src[i] === ' ') i++
  }
  const atom = (): number => {
    ws()
    if (src[i] === '(') {
      i++
      const v = sum()
      ws()
      if (src[i++] !== ')') throw new Error(`unbalanced: ${expr}`)
      return v
    }
    const m = /^-?\d*\.?\d+(px)?/.exec(src.slice(i))
    if (!m) throw new Error(`cannot evaluate "${expr}" at ${i}`)
    i += m[0].length
    return parseFloat(m[0])
  }
  const product = (): number => {
    let v = atom()
    for (;;) {
      ws()
      if (src[i] === '*') (i++, (v *= atom()))
      else if (src[i] === '/') (i++, (v /= atom()))
      else return v
    }
  }
  const sum = (): number => {
    let v = product()
    for (;;) {
      ws()
      if (src[i] === '+') (i++, (v += product()))
      else if (src[i] === '-' && src[i + 1] === ' ') (i++, (v -= product()))
      else return v
    }
  }
  const v = sum()
  ws()
  if (i !== src.length) throw new Error(`trailing input in "${expr}"`)
  return v
}

/** A variable's px value in a style, with some variables set over it (as the dial
 *  or the squircle block set them on <html>). */
function resolve(style: string, name: string, over: Record<string, string> = {}): number {
  const decls = block(`[data-style="${style}"]`)
  const sub = (value: string, depth: number): string => {
    if (depth > 20) throw new Error(`var() cycle at ${name}`)
    return value.replace(/var\((--[a-z0-9-]+)\)/g, (_m, v: string) => {
      const raw = over[v] ?? decls.get(v)
      if (raw === undefined) throw new Error(`${style}: ${v} is not defined`)
      return `(${sub(raw, depth + 1)})`
    })
  }
  const raw = over[name] ?? decls.get(name)
  if (raw === undefined) throw new Error(`${style}: ${name} is not defined`)
  return evaluate(sub(raw, 0))
}

const roleTable = (style: string, over: Record<string, string> = {}): Record<string, number> =>
  Object.fromEntries(ROLES.map((r) => [r, Math.round(resolve(style, `--radius-${r}`, over) * 1000) / 1000]))

// ── Guards ───────────────────────────────────────────────────────────────

describe('radius roles', () => {
  it('guard: every role, the base and corner.comp exist in every style, and the builder requires them', () => {
    const builder = read('scripts/build-styles.mjs')
    const slots = /const REQUIRED_TOKEN_SLOTS = \{([\s\S]*?)\n\}/.exec(builder)?.[1] ?? ''
    const list = (group: string): string[] => {
      const line = new RegExp(`^\\s+${group}: \\[([^\\]]*)\\]`, 'm').exec(slots)?.[1] ?? ''
      return Array.from(line.matchAll(/'([^']+)'/g), (m) => m[1])
    }
    expect([...list('radius')].sort()).toEqual(['base', ...ROLES].sort())
    expect(list('corner')).toEqual(expect.arrayContaining(['comp', 'comp-squircle']))
    expect(STYLE_IDS.length).toBeGreaterThan(1)
    for (const s of STYLE_IDS) {
      const t = tokens(s)
      const missing = ['base', ...ROLES].filter((r) => t.radius?.[r] === undefined)
      expect([s, missing]).toEqual([s, []])
      expect([s, t.corner?.comp !== undefined, t.corner?.['comp-squircle'] !== undefined]).toEqual([s, true, true])
      const decls = block(`[data-style="${s}"]`)
      for (const r of ['base', ...ROLES]) expect([s, r, decls.has(`--radius-${r}`)]).toEqual([s, r, true])
      expect([s, decls.has('--corner-comp'), decls.has('--corner-comp-squircle')]).toEqual([s, true, true])
    }
  })

  it('guard: in Glass every corner role reads the base, containers also read corner.comp, and shape roles are constants', () => {
    const g = tokens('glass').radius
    expect(g.base.$value).toBe('16px')
    const reads = (role: string, v: string, seen = new Set<string>()): boolean => {
      const val = String(g[role]?.$value ?? '')
      if (val.includes(`var(${v})`)) return true
      for (const m of val.matchAll(/var\(--radius-([a-z-]+)\)/g)) {
        if (seen.has(m[1])) continue
        seen.add(m[1])
        if (reads(m[1], v, seen)) return true
      }
      return false
    }
    for (const r of CORNER_ROLES) {
      expect([r, /\d+px/.test(String(g[r].$value)), reads(r, '--radius-base')]).toEqual([r, false, true])
      expect([r, reads(r, '--corner-comp')]).toEqual([r, COMPED.includes(r)])
    }
    for (const r of SHAPE_ROLES) expect([r, String(g[r].$value)]).toEqual([r, r === 'pill' ? '999px' : '9999px'])
    const c = tokens('glass').corner
    // Round: no growth. Picking Squircle writes 1.5 over it.
    expect([c.comp.$value, c['comp-squircle'].$value, SQUIRCLE_TOKENS['--corner-comp-squircle']]).toEqual([1, 1, '1.5'])
  })

  it('guard: in Terminal the base is 0, every corner role is derived from it (the Thread included), and only the count badge stays round', () => {
    const t = tokens('terminal').radius
    expect(t.base.$value).toBe('0px')
    for (const r of CORNER_ROLES) expect([r, String(t[r].$value).includes('var(--radius-base)')]).toEqual([r, true])
    expect(Object.fromEntries(SHAPE_ROLES.map((r) => [r, String(t[r].$value)]))).toEqual({ pill: '0px', badge: '9999px', status: '0px', avatar: '0px' })
  })

  it('guard: at the default base, Glass and Terminal draw what they drew before', () => {
    expect(roleTable('glass')).toEqual(GLASS_TODAY)
    const terminal = Object.fromEntries(ROLES.map((r) => [r, r === 'badge' ? 9999 : 0]))
    expect(roleTable('terminal')).toEqual(terminal)
    // The retired looks keep their values too.
    expect(roleTable('glass-classic')).toMatchObject({ box: 14, panel: 14, dialog: 14, menu: 14, field: 9, 'field-multiline': 9, control: 9, selector: 9999, cell: 7, tab: 7, bubble: 18, thread: 14, pill: 9999, badge: 9999, status: 0 })
    expect(roleTable('bezel')).toMatchObject({ box: 12, panel: 12, dialog: 12, menu: 12, field: 8, 'field-multiline': 8, control: 8, selector: 6, cell: 3, tab: 6, bubble: 18, thread: 14, pill: 9999, badge: 9999, status: 0 })
  })

  it('guard: changing the base changes every derived role, and no shape role', () => {
    const at16 = roleTable('glass')
    const at8 = roleTable('glass', { '--radius-base': '8px' })
    for (const r of CORNER_ROLES) expect([r, at8[r]]).toEqual([r, at16[r] / 2])
    for (const r of SHAPE_ROLES) expect([r, at8[r]]).toEqual([r, at16[r]])
    const at0 = roleTable('glass', { '--radius-base': '0px' })
    for (const r of CORNER_ROLES) expect([r, at0[r]]).toEqual([r, 0])
    for (const r of SHAPE_ROLES) expect([r, at0[r] >= 999]).toEqual([r, true])
  })

  it('guard: where corners are continuous, containers grow by corner.comp and menus and controls do not', () => {
    // Round, the default, stays as it is there too.
    expect(roleTable('glass', { '--corner-comp': 'var(--corner-comp-squircle)' })).toEqual(GLASS_TODAY)
    const sq = roleTable('glass', { ...SQUIRCLE_TOKENS, '--corner-comp': 'var(--corner-comp-squircle)' })
    expect(sq).toEqual({ ...GLASS_TODAY, box: 24, panel: 24, dialog: 24, 'field-multiline': 18 })
    // The squircle block sets the multiplier, never a radius, so the dial's
    // inline base still moves every corner there.
    const css = readNativeRules(read('src/renderer/corners-squircle.css')).replace(/\/\*[\s\S]*?\*\//g, ' ')
    const root = /html\[data-style="glass"\]\s*\{([^{}]*)\}/.exec(css)?.[1] ?? ''
    expect(root).toMatch(/--corner-comp:\s*var\(--corner-comp-squircle\)/)
    expect(root).not.toMatch(/--radius-/)
    const sq8 = roleTable('glass', { ...SQUIRCLE_TOKENS, '--corner-comp': 'var(--corner-comp-squircle)', '--radius-base': '8px' })
    expect([sq8.box, sq8.menu]).toEqual([12, 8])
  })

  it('guard: the old squircle radii are aliases of the roles, for one release', () => {
    for (const s of STYLE_IDS) {
      const c = tokens(s).corner
      expect([s, c['radius-box']?.$value, c['radius-field-multiline']?.$value]).toEqual([s, 'var(--radius-box)', 'var(--radius-field-multiline)'])
    }
  })

  it('guard: the Garden shield maps every role, the base and corner.comp', () => {
    for (const n of [...['base', ...ROLES].map((r) => `--radius-${r}`), '--corner-comp', '--corner-comp-squircle']) {
      expect([n, n in ZEN_STYLE_SHIELD]).toEqual([n, true])
    }
    expect([ZEN_STYLE_SHIELD['--corner-comp'], ZEN_STYLE_SHIELD['--corner-comp-squircle']]).toEqual(['1', '1'])
  })

  it("guard: the Thread's corners are roles, and Terminal's Thread is square", () => {
    expect([resolve('glass', '--radius-thread'), resolve('glass', '--radius-bubble')]).toEqual([14, 18])
    expect([resolve('terminal', '--radius-thread'), resolve('terminal', '--radius-bubble')]).toEqual([0, 0])
  })

  it('guard: Tailwind knows every role by name (rounded-box and the rest)', () => {
    const css = read('src/renderer/globals.css')
    const theme = /@theme inline reference \{([^}]*)\}/.exec(css)?.[1] ?? ''
    for (const r of ROLES) expect([r, new RegExp(`--radius-${r}:\\s*var\\(--radius-${r}\\);`).test(theme)]).toEqual([r, true])
  })

  it('guard: compiled, each rounded-<role> reads its role, and Tailwind declares no role (no var cycle)', async () => {
    const { compile } = await import('tailwindcss')
    const theme = /@theme inline reference \{[^}]*\}/.exec(read('src/renderer/globals.css'))?.[0] ?? ''
    expect(theme).not.toBe('')
    const compiler = await compile(`${theme}\n@tailwind utilities;\n`)
    const out = compiler.build([...ROLES.map((r) => `rounded-${r}`), 'rounded-t-field', 'rounded-[var(--radius-box)]'])
    for (const r of ROLES) {
      expect([r, new RegExp(`\\.rounded-${r}\\s*\\{\\s*border-radius:\\s*var\\(--radius-${r}\\);`).test(out)]).toEqual([r, true])
    }
    expect(out).toMatch(/\.rounded-t-field\s*\{\s*border-top-left-radius:\s*var\(--radius-field\);/)
    expect(out).not.toMatch(/--radius-[a-z-]+\s*:/)
  })
})
