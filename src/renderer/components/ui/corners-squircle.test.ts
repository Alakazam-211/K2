// Continuous (squircle) corners in Glass. corner-shape draws Glass's rounded
// corners as a superellipse, and the container radius grows with it, but only
// where the engine supports corner-shape: an engine without it must draw
// exactly what it drew before. These pin that boundary, the scope (Glass
// only, never a Garden, a terminal, an editor or a universal selector), the
// tab strip's own lead, the frost layers' clips and the tokens.
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it, vi } from 'vitest'
import { APPLE_SIGNS, HELD_ENGINES, MATCH, nativeCondition } from '../../../shared/shape-calc.mjs'
import * as squircleGate from '../../lib/squircle-mode'
import { ZEN_STYLE_SHIELD } from '../../lib/zen/zen-style-shield'
import { NATIVE_RULES_ON, SQUIRCLE_TOKENS, readNativeRules } from '../../test-utils/squircle-pick'

const repo = join(__dirname, '..', '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const norm = (s: string): string => s.trim().replace(/\s+/g, ' ').replace(/\( /g, '(').replace(/ \)/g, ')')

// The gate: the engine has corner-shape, and isn't held back (see below).
const GATE = nativeCondition(HELD_ENGINES)
const SUPPORTS = `@supports ${GATE}`
const SQUIRCLE_FILE = 'src/renderer/corners-squircle.css'
const readOr = (p: string): string => {
  try {
    return read(p)
  } catch {
    return ''
  }
}
const squircleCss = readNativeRules(strip(readOr(SQUIRCLE_FILE)))
const overrides = strip(read('styles/glass/overrides.css'))
const generated = read('src/renderer/styles.generated.css')

/** The @supports block's body, and everything outside it. */
function splitSupports(css: string): { inside: string; outside: string } {
  const at = css.indexOf(SUPPORTS)
  if (at < 0) return { inside: '', outside: css }
  let i = css.indexOf('{', at)
  const start = i + 1
  let depth = 0
  for (; i < css.length; i++) {
    if (css[i] === '{') depth++
    else if (css[i] === '}' && --depth === 0) break
  }
  return { inside: css.slice(start, i), outside: css.slice(0, at) + css.slice(i + 1) }
}

type Rule = { selector: string; body: string }
const rulesOf = (css: string): Rule[] =>
  Array.from(css.matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => ({ selector: norm(m[1]), body: m[2] }))

/** Split at top-level commas (not inside :is() / :where() / :not() or [..]). */
function topLevel(sel: string, seps: RegExp): string[] {
  const out: string[] = []
  let depth = 0
  let cur = ''
  for (const ch of sel) {
    if (ch === '(' || ch === '[') depth++
    else if (ch === ')' || ch === ']') depth--
    if (depth === 0 && seps.test(ch)) {
      out.push(cur)
      cur = ''
    } else cur += ch
  }
  out.push(cur)
  return out.map((s) => s.trim()).filter(Boolean)
}
/** Evaluate an @supports condition for an engine that has only these declarations. */
function evalSupports(condition: string, has: string[]): boolean {
  let i = 0
  const ws = (): void => {
    while (condition[i] === ' ') i++
  }
  const word = (w: string): boolean => {
    ws()
    if (!condition.startsWith(w, i) || /[\w-]/.test(condition[i + w.length] ?? '')) return false
    i += w.length
    return true
  }
  const group = (): boolean => {
    ws()
    if (condition[i] !== '(') throw new Error(`expected ( at ${i} in ${condition}`)
    let end = i
    for (let depth = 0; end < condition.length; end++) {
      if (condition[end] === '(') depth++
      else if (condition[end] === ')' && --depth === 0) break
    }
    const inner = condition.slice(i + 1, end).trim()
    if (inner.startsWith('(') || inner.startsWith('not ')) {
      i++
      const v = expr()
      ws()
      i++
      return v
    }
    i = end + 1
    return has.includes(inner)
  }
  const expr = (): boolean => {
    if (word('not')) return !group()
    let v = group()
    for (;;) {
      if (word('and')) v = group() && v
      else if (word('or')) v = group() || v
      else return v
    }
  }
  const v = expr()
  ws()
  if (i !== condition.length) throw new Error(`unread: ${condition.slice(i)}`)
  return v
}

const selectorsOf = (sel: string): string[] => topLevel(sel, /,/)

/** Drop every :not(...) group (balanced), so what's left is what a rule targets. */
function dropNots(sel: string): string {
  let out = ''
  for (let i = 0; i < sel.length; i++) {
    if (sel.startsWith(':not(', i)) {
      let depth = 0
      for (let j = i + 4; j < sel.length; j++) {
        if (sel[j] === '(') depth++
        else if (sel[j] === ')' && --depth === 0) {
          i = j
          break
        }
      }
    } else out += sel[i]
  }
  return out
}

const { inside, outside } = splitSupports(squircleCss)
const blockRules = rulesOf(inside)
const shapeRules = blockRules.filter((r) => /corner-shape\s*:/.test(r.body))

// What the rules leave out: a Garden (a Thread inside one included), terminals,
// the code editor and the PDF text layers.
const EXCLUDE = ':where(:not([data-zen-root], :is([data-zen-root], .xterm, .cm-editor, .textLayer, .annotationLayer) *))'

const tokens = (style: string): Record<string, Record<string, { $value: string | number }>> =>
  JSON.parse(read(`styles/${style}/tokens.json`))
const px = (v: string | number): number => {
  const m = /^(-?[\d.]+)px$/.exec(String(v))
  if (!m) throw new Error(`not a px length: ${v}`)
  return Number(m[1])
}
const glass = tokens('glass')
const STYLES = readdirSync(join(repo, 'styles'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name)

/** Every CSS source the renderer ships, Glass's theme files included, and the CSS written in TS. */
function renderCssSources(): { path: string; text: string }[] {
  const out: { path: string; text: string }[] = []
  const walk = (dir: string): void => {
    for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
      const p = `${dir}/${e.name}`
      if (e.isDirectory()) {
        if (e.name !== 'node_modules') walk(p)
      } else if (/\.(css|ts|tsx)$/.test(e.name) && !/\.test\.tsx?$/.test(e.name) && !/styles\.generated\./.test(e.name)) {
        out.push({ path: p, text: strip(read(p)) })
      }
    }
  }
  walk('src/renderer')
  for (const s of STYLES) {
    try {
      out.push({ path: `styles/${s}/overrides.css`, text: strip(read(`styles/${s}/overrides.css`)) })
    } catch {
      /* a style without overrides */
    }
  }
  return out
}

describe('continuous corners only where the engine draws them', () => {
  it('guard: every corner-shape and every radius change sits inside the one @supports gate', () => {
    expect(squircleCss.split(SUPPORTS).length - 1).toBe(1)
    // Nothing outside the block: an engine without corner-shape gets nothing.
    expect(outside.trim()).toBe('')
    // The block grows the containers by one multiplier (corner.comp), never by
    // setting a radius, so the Corners dial's base still moves them there.
    const root = blockRules.find((r) => r.selector === 'html[data-style="glass"]')
    expect(root?.body).toMatch(/--corner-comp:\s*var\(--corner-comp-squircle\)/)
    expect(root?.body).not.toMatch(/--radius-/)
    // No other source sets a corner-shape or reads a corner token.
    for (const { path, text: source } of renderCssSources()) {
      if (path === SQUIRCLE_FILE) continue
      // The squircle gate asks CSS.supports about corner-shape; that string is a
      // condition, not a declaration, and is the only one allowed.
      const text = path === 'src/renderer/lib/squircle-mode.ts' ? source.replace("'corner-shape: superellipse(2)'", "''") : source
      expect([path, /corner-shape\s*:/.test(text)]).toEqual([path, false])
      expect([path, /var\(--corner-[a-z-]+\)/.test(text)]).toEqual([path, false])
    }
    // Glass's own radii are today's at comp 1, so the fallback draws what it drew.
    expect(glass.radius.base.$value).toBe('16px')
    expect(glass.radius.box.$value).toBe('calc(var(--radius-base) * 1 * var(--corner-comp))')
    expect(glass.radius['field-multiline'].$value).toBe('calc(var(--radius-base) * 0.75 * var(--corner-comp))')
    expect(glass.corner.comp.$value).toBe(1)
    expect(read('src/renderer/globals.css')).toContain('@import "./corners-squircle.css";')
  })

  it('guard: the gate tests the functional form the tokens use', () => {
    // An engine that parses the squircle keyword but not superellipse() would
    // pass a keyword gate, take the larger radii and drop the token's shape.
    const fn = /^([a-z-]+)\(/.exec(SQUIRCLE_TOKENS['--corner-shape-box'])?.[1]
    expect(fn).toBe('superellipse')
    const gates = Array.from(squircleCss.matchAll(/@supports\s*([^{]*?)\s*\{/g), (m) => m[1])
    expect(gates).toEqual([GATE])
    expect(gates[0]).toContain(`${fn}(`)
    expect(squircleCss).not.toMatch(/@supports\s*\(\s*corner-shape\s*:\s*squircle\s*\)/)
  })

  // The stylesheet's gate lets the rules in, and squircle-mode stamps the path and
  // shows the Settings row. Two places, one answer: for every engine the gate
  // opens exactly when the script says native, found by what the engine knows.
  const shape = 'corner-shape: superellipse(2)'
  const body = 'font: -apple-system-body'
  const letter = '-webkit-initial-letter: 1'
  const ENGINES: [string, string[], 'native' | 'none'][] = [
    ['Chromium', [shape], 'native'],
    ['Chromium before corner-shape', [], 'none'],
    ['a Mac without corner-shape', [body, letter], 'none'],
    ['a Mac with corner-shape', [shape, body, letter], 'native'],
    ['Linux WebKit without corner-shape (no Apple font keyword)', [letter], 'none'],
    ['Linux WebKit with corner-shape', [shape, letter], 'native'],
  ]
  const gateOf = (css: string): string => /@supports\s*([^{]*?)\s*\{/.exec(css)?.[1] ?? ''
  /** What the script and a gate say, for an engine that has only these declarations. */
  const answers = (has: string[], gate: string, held?: string): [string, boolean] => {
    vi.stubGlobal('CSS', { supports: (c: string) => evalSupports(c.startsWith('(') ? c : `(${c})`, has) })
    try {
      return [squircleGate.probeSquircleEngine(held), evalSupports(gate, has)]
    } finally {
      vi.unstubAllGlobals()
    }
  }

  // Held for now: WebKit with corner-shape goes where WebKit without it goes, until its own corners
  // have been looked at on a Mac. Every other engine with corner-shape draws it.
  it('guard: WebKit is held back, and every other engine with corner-shape draws it; the stylesheet and the script agree', () => {
    expect(HELD_ENGINES).toBe(APPLE_SIGNS)
    const webkit = (has: string[]): boolean => has.includes(body) || has.includes(letter)
    const without = ENGINES.find(([, h]) => webkit(h) && !h.includes(shape))![2]
    for (const [name, has, want] of ENGINES) {
      const held = want === 'native' && webkit(has) ? without : want
      expect([name, ...answers(has, gateOf(squircleCss))]).toEqual([name, held, held === 'native'])
    }
  })

  it('guard: one engine can be held alone, in the script and in the gate, and the others keep the squircle', () => {
    const MAC = '(font: -apple-system-body)'
    const LINUX = '(-webkit-initial-letter: 1) and (not (font: -apple-system-body))'
    for (const [held, names] of [
      [MAC, ['a Mac with corner-shape']],
      [LINUX, ['Linux WebKit with corner-shape']],
      [APPLE_SIGNS, ['a Mac with corner-shape', 'Linux WebKit with corner-shape']],
    ] as const) {
      const off = ENGINES.filter(([, , w]) => w === 'native').flatMap(([name, has]) => {
        const [script, gate] = answers(has, nativeCondition(held), held)
        expect([held, name, script === 'native']).toEqual([held, name, gate])
        return gate ? [] : [name]
      })
      expect([held, off]).toEqual([held, names])
    }
  })

  // The shape calculator owns the condition. CSS and JSON can't import it, so
  // they write it out, and this keeps every copy equal to it.
  it('guard: holding an engine takes the stylesheet and the constant together', () => {
    expect(gateOf(squircleCss)).toBe(nativeCondition(HELD_ENGINES))
    // Each says where the other is.
    expect(read(SQUIRCLE_FILE)).toMatch(/HELD_ENGINES[\s\S]{0,400}@supports/)
    expect(read(SQUIRCLE_FILE)).toContain('src/shared/shape-calc.mjs')
    expect(read('src/renderer/lib/squircle-mode.ts')).toMatch(/corners-squircle\.css[\s\S]{0,1200}shared\/shape-calc\.mjs/)
  })

  it("guard: the script's signs of WebKit are the calculator's own, and Corner shape needs the engine's own corner-shape", () => {
    expect(squircleGate.SQUIRCLE_APPLE_CONDITION).toBe(APPLE_SIGNS)
    expect(`(${squircleGate.SQUIRCLE_NATIVE_CONDITION})`).toBe(nativeCondition(''))
    // Read from the calculator, never written out again.
    const script = strip(read('src/renderer/lib/squircle-mode.ts'))
    expect(script).not.toMatch(/HELD_ENGINES\s*=[^=]|-apple-system-body|-webkit-initial-letter/)
    // Holding an engine is on top of it.
    const choice = JSON.parse(read('styles/glass/style.json')).choices.find((c: { id: string }) => c.id === 'corner-shape')
    expect(choice.requires).toBe(nativeCondition(''))
  })

  // A WebKit that learns corner-shape by a system update must not change on
  // Round. One selector without the condition would reach it there.
  it('guard: every rule stands aside while WebKit draws Round, at no weight, and nothing else reads the mark', () => {
    const raw = rulesOf(splitSupports(strip(read(SQUIRCLE_FILE))).inside)
    expect(raw.length).toBeGreaterThan(15)
    for (const r of raw) for (const sel of selectorsOf(r.selector)) expect([sel, sel.startsWith(`html[data-style="glass"]${NATIVE_RULES_ON}`)]).toEqual([sel, true])
    const readers = renderCssSources().filter(({ text }) => text.includes('data-plain-corners')).map(({ path }) => path)
    expect(readers.sort()).toEqual([SQUIRCLE_FILE, 'src/renderer/lib/squircle-mode.ts', 'src/renderer/test-utils/squircle-pick.ts'])
  })

  it('guard: Terminal and Garden subtrees never get corner-shape', () => {
    expect(shapeRules.length).toBeGreaterThan(4)
    for (const r of shapeRules) {
      for (const sel of selectorsOf(r.selector)) {
        expect([sel, sel.startsWith('html[data-style="glass"] ')]).toEqual([sel, true])
        expect([sel, sel.includes(EXCLUDE)]).toEqual([sel, true])
      }
    }
    // Every other rule in the block is Glass's too, and stops at a Garden.
    for (const r of blockRules) {
      for (const sel of selectorsOf(r.selector)) {
        expect([sel, sel.startsWith('html[data-style="glass"]')]).toEqual([sel, true])
        if (sel !== 'html[data-style="glass"]') expect([sel, sel.includes(EXCLUDE) || sel.includes(':not([data-zen-root] *')]).toEqual([sel, true])
      }
    }
    // Terminal's own values draw plain corners, and a Garden's shield does too.
    const t = tokens('terminal')
    expect(t.corner.k.$value).toBe(1)
    for (const k of ['shape-box', 'shape-control', 'shape-avatar']) {
      expect([k, t.corner[k].$value]).toEqual([k, 'round'])
      expect([k, ZEN_STYLE_SHIELD[`--corner-${k}`]]).toEqual([k, 'round'])
    }
    expect(ZEN_STYLE_SHIELD['--corner-k']).toBe('1')
  })

  it('guard: the scope names what carries a radius, never a universal selector, and leaves editors and terminals alone', () => {
    for (const r of shapeRules) {
      for (const sel of selectorsOf(r.selector)) {
        // [attr*="..."] matches a substring; any other * is a universal selector.
        const rest = sel.split(EXCLUDE).join('').replace(/\*=/g, '=')
        expect([sel, rest.includes('*')]).toEqual([sel, false])
      }
    }
    expect(EXCLUDE).toContain('.xterm')
    expect(EXCLUDE).toContain('.cm-editor')
  })

  it('guard: every rounded Glass rule names a subject the scope covers', () => {
    const scope = shapeRules.filter((r) => !/::(before|after)/.test(r.selector)).map((r) => r.selector).join(' , ')
    const pseudoScope = shapeRules.filter((r) => /::(before|after)/.test(r.selector)).map((r) => r.selector).join(' , ')
    const files = [
      'src/renderer/globals.css',
      'styles/glass/overrides.css',
      ...['TopBar/top-bar-merge.css', 'TopBar/nav-home-server.css', 'Home/groups/home-groups.css'].map((f) => `src/renderer/components/${f}`),
    ]
    const zero = /^(0(px)?|inherit)( !important)?$/
    const missing: string[] = []
    let checked = 0
    for (const f of files) {
      for (const r of rulesOf(strip(read(f)))) {
        const radii = Array.from(r.body.matchAll(/border(?:-(?:top|bottom)-(?:left|right))?-radius\s*:\s*([^;]+)/g), (m) => m[1].trim())
        if (radii.length === 0 || radii.every((v) => zero.test(v))) continue
        for (const sel of selectorsOf(r.selector)) {
          const live = dropNots(sel)
          if (live.includes('[data-style="terminal"]') || /\[data-(zen-root|k2-thread-zen)\]/.test(live)) continue
          if (sel.includes('::-webkit-')) continue
          const pseudo = /::(before|after)/.test(sel)
          const compounds = topLevel(live.replace(/::?(before|after)/g, ''), /[\s>+~]/)
          const subject = compounds[compounds.length - 1] ?? ''
          const names = [
            ...Array.from(subject.matchAll(/\[(data-[a-z0-9-]+|role|class\*?|style\*?)/g), (m) => `[${m[1]}`),
            ...Array.from(subject.matchAll(/\.([a-z][a-z0-9-]*)/g), (m) => `.${m[1]}`),
            ...Array.from(subject.matchAll(/(?:^|[(,\s])([a-z]+)(?=$|[[.:,)\s])/g), (m) => m[1]),
          ]
          const within = pseudo ? pseudoScope : scope
          const covered =
            names.length === 0
              ? within.includes(norm(live.replace(/^(html)?\[data-style="glass"\]\s*/, '')))
              : names.some((n) => (/^[a-z]/.test(n) ? new RegExp(`(^|[\\s,(>])${n}(?=$|[\\s,):.[])`).test(within) : within.includes(n)))
          checked++
          if (!covered) missing.push(`${f}: ${sel}`)
        }
      }
    }
    expect(checked).toBeGreaterThan(40)
    expect(missing).toEqual([])
  })

  it('guard: avatars and status dots read --corner-shape-avatar, after the other shapes', () => {
    const i = shapeRules.findIndex((r) => r.selector.includes('[data-k2-avatar]'))
    expect(i).toBeGreaterThanOrEqual(0)
    const avatar = shapeRules[i]
    expect(avatar.body).toMatch(/corner-shape:\s*var\(--corner-shape-avatar\)/)
    for (const n of ['[data-session-avatar]', '[data-status-dot]', '[class*="radius-badge"]', '[class*="radius-status"]']) expect(avatar.selector).toContain(n)
    const last = (shape: string): number => shapeRules.map((r) => r.body.includes(`var(--corner-shape-${shape})`)).lastIndexOf(true)
    expect(i).toBeGreaterThan(last('control'))
    expect(i).toBeGreaterThan(last('box'))
  })

  it('guard: a mark with no text is a true circle, and only that: a badge with a number, a button and a swatch follow', () => {
    const i = shapeRules.findIndex((r) => /corner-shape:\s*round\b/.test(r.body))
    expect(i).toBeGreaterThanOrEqual(0)
    expect(shapeRules.filter((r) => /corner-shape:\s*round\b/.test(r.body))).toHaveLength(1)
    // Last, so it has the final word over the controls' and the avatars' rules.
    expect(i).toBe(shapeRules.length - 1)
    const dots = shapeRules[i].selector
    // Empty, and not a button.
    expect(dots).toContain(':where(:empty:not(button))')
    const avatar = shapeRules.find((r) => r.selector.includes('[data-k2-avatar]'))!.selector
    const named = Array.from(avatar.matchAll(/\[data-[a-z-]*dot\]|\[(?:class|style)\*="radius-(?:badge|status)"\]/g), (m) => m[0])
    expect(named.length).toBeGreaterThan(12)
    for (const n of named) expect([n, dots.includes(n)]).toEqual([n, true])
    // People, agents and controls are never in it.
    expect(dots).not.toMatch(/avatar|picture|presence|k2-switch|k2-segment|k2-checkbox|data-page-tab/)
    // A radio button is: a circle says "pick one", a checkbox's shape "pick any".
    expect(dots).toContain('input[type="radio"]')
  })

  it("guard: the text editor's slash menu is a menu, and its rows run parallel to it on every engine", () => {
    expect(read('src/renderer/components/Editor/tools/SlashMenu.tsx')).toContain("floatMaterial('menu', 'frost')")
    const tools = read('src/renderer/components/Editor/tools/toolsCss.ts')
    expect(tools).toMatch(/\.ed-slash \{[^}]*padding: 6px;/)
    // The menu's corner less the menu's padding, not a container's.
    expect(tools).toMatch(/\.ed-slash-opt \{[^}]*border-radius: calc\(var\(--radius-menu\) - 6px\);/)
  })

  it("guard: the corner under a bubble's tail keeps the circle the tail was drawn for", () => {
    for (const [who, side] of [['mine', 'right'], ['theirs', 'left']]) {
      expect(squircleCss).toMatch(new RegExp(`\\[data-zen-tail="${who}"\\][^{]*\\{\\s*corner-bottom-${side}-shape: round;`))
    }
    expect(glass.radius.thread.$value).toBe('calc(var(--radius-base) * 0.875)')
  })

  it('guard: the reply bar and the sessions\' count take the shape too', () => {
    for (const n of ['[data-thread-reply-bar]', '[data-sessions-count]']) expect([n, squircleCss.includes(n)]).toEqual([n, true])
  })

  // A round rectangle inside a squircle takes the round corner nearest it: a
  // share of the radius, written once by the build and only where Squircle is
  // drawn. Round has none, so a cut that reads it falls back to the whole radius.
  it('guard: the share of a radius that the nearest circle has is written once, for Squircle only', () => {
    expect(MATCH).toBe(0.723)
    const setting = rulesOf(strip(generated)).filter((r) => /--corner-match:/.test(r.body))
    expect(setting.map((r) => [r.selector, norm(r.body)])).toEqual([['html[data-style="glass"][data-squircle="native"]:not([data-zen-root])', `--corner-match: ${MATCH};`]])
    const reading = blockRules.filter((r) => /corner-match/.test(r.body))
    expect(reading).toHaveLength(1)
    expect(reading[0].body.match(/var\(--corner-match[^)]*\)/g)).toEqual(['var(--corner-match, 1)', 'var(--corner-match, 1)'])
    expect(ZEN_STYLE_SHIELD['--corner-match']).toBe('1')
    // Nothing else reads it, and no other stylesheet writes the number.
    for (const { path, text } of renderCssSources()) if (path !== SQUIRCLE_FILE && /\.css$/.test(path)) expect([path, /corner-match|0?\.723/.test(text)]).toEqual([path, false])
  })

  it("guard: a split pane's corner runs parallel to the column's", () => {
    const factor = (px: number): number => Number(squircleCss.match(new RegExp(`calc\\(var\\(--radius-box\\) - ${px}px \\* \\(1 \\+ \\(var\\(--corner-comp\\) - 1\\) \\* ([\\d.]+)\\)\\)`))?.[1])
    const comp = Number(SQUIRCLE_TOKENS['--corner-comp-squircle'])
    // The inset, seen as the circle nearest the curve sees it, is the gap itself.
    for (const px of [8, 9]) expect([px, Math.abs(px * (1 + (comp - 1) * factor(px)) * MATCH - px) < 0.01]).toEqual([px, true])
  })

  it('guard: menus and small popovers take --radius-menu, and their rows stay concentric', () => {
    const menu = blockRules.find((r) => r.selector.includes('[data-k2-menu]') && /border-radius:\s*var\(--radius-menu\)/.test(r.body))
    expect(menu).toBeDefined()
    for (const n of ['[data-float="menu"]', '[data-float="popover"]', '[data-context-menu]']) expect(menu!.selector).toContain(n)
    const rows = blockRules.find((r) => /--k2-menu-row-radius:/.test(r.body))
    expect(rows?.body).toMatch(/--k2-menu-row-radius:\s*max\(0px, calc\(var\(--radius-menu\) - var\(--inset-menu\)\)\)/)
    // The menu radius is the base itself (no continuous-corner growth): 16px by default.
    expect(glass.radius.menu.$value).toBe('calc(var(--radius-base) * 1)')
    expect(px(glass.radius.base.$value)).toBe(16)
    expect(px(glass.radius.base.$value) - px(glass.inset.menu.$value)).toBe(10)
  })
})

describe('the tab strip keeps its own lead', () => {
  const rules = rulesOf(overrides)
  const body = (sel: string): string => rules.filter((r) => r.selector === sel).map((r) => r.body).join('')

  it('guard: the tab strip padding does not depend on --radius-box', () => {
    for (const sel of ['[data-style="glass"] [data-tab-scroller]:not([data-zen-root] *)', '[data-style="glass"] [data-pane-tab-scroller]:not([data-zen-root] *)']) {
      const pad = /padding:\s*([^;]+);/.exec(body(sel))?.[1] ?? ''
      expect([sel, pad]).toEqual([sel, '4px var(--k2-wave-r) 4px calc(var(--k2-tab-lead) + var(--k2-wave-r))'])
    }
    // Nothing in the strip measures from the body's curve any more.
    expect(overrides).not.toMatch(/var\(--k2-body-r\) \+ var\(--k2-wave-r\)/)
    // The lead is a length of its own, today's: the body's curve at Glass's 16px.
    const lead = (sel: string): number => px(/--k2-tab-lead:\s*([^;]+);/.exec(body(sel))?.[1] ?? '')
    const box = px(glass.radius.base.$value)
    expect(lead('[data-style="glass"] [data-tab-group-index]:not([data-zen-root] *)')).toBe(box - 1)
    expect(lead('[data-style="glass"] [data-pane-group-id][data-material="tile"]:not([data-pane-solo]):not([data-zen-root] *)')).toBe(box - 9)
  })
})

describe('frost inner layers follow the corner', () => {
  const FROST = [
    '.k2-tile-clip:not([data-zen-root] *)',
    '.k2-tile-foot:not([data-zen-root] *)',
    '[data-toast-host="workspace"]:not([data-zen-root] *)',
    '[data-pane-group-id]:not([data-pane-solo]) > [data-toast-host="pane"]:not([data-zen-root] *)',
    '[data-home-chat-tile] > [data-home-chat-pane]:not([data-zen-root] *)',
  ]
  const outer = rulesOf(overrides)

  it("guard: the ticket pane's foot takes its tile's inner corners, and nothing round its frosted bands clips", () => {
    const css = strip(read('src/renderer/globals.css'))
    const rules = rulesOf(css).filter((r) => r.selector.includes('html[data-style="glass"] [data-ticket-thread-pane]'))
    const foot = rules.find((r) => r.body.includes('border-radius'))!
    expect(norm(foot.body)).toBe('border-radius: 0 0 calc(var(--radius-box) - var(--tile-edge-width)) calc(var(--radius-box) - var(--tile-edge-width));')
    for (const n of ['[class^="thread-footer-blur-"]', '.thread-footer-tint']) expect(foot.selector).toContain(n)
    // One ground, the pane's own: a square one over it would cover the rim again.
    expect(rules.some((r) => /background: var\(--color-bg\)/.test(r.body))).toBe(true)
    expect(rules.find((r) => /background: none/.test(r.body))?.selector).toMatch(/\[data-testid="thread-overlay-pane"\], \[data-thread-foot-in-flow\]/)
    for (const r of rules) expect([r.selector, /overflow|clip-path|mask/.test(r.body)]).toEqual([r.selector, false])
    expect(read('src/renderer/components/Feedback/TicketThreadPane.tsx')).not.toMatch(/data-ticket-thread-pane=""[^>]*overflow/)
    expect(rulesOf(squircleCss).find((r) => r.selector.includes('[data-ticket-thread-pane]'))?.body).toMatch(/corner-shape: var\(--corner-shape-box\)/)
  })

  // The bodies under a tab strip: round at the top only.
  const TOP_ONLY = FROST.filter((s) => s.includes('data-toast-host'))

  it('guard: the right clip inside @supports, the rounded inset outside it', () => {
    expect(TOP_ONLY).toHaveLength(2)
    for (const s of FROST) {
      // WebKit's path: it paints a backdrop blur square inside a rounded overflow.
      const fallback = outer.filter((r) => r.selector === `[data-style="glass"] ${s}`).map((r) => r.body).join('')
      expect([s, /clip-path:\s*inset\(0 round [^;]+\)/.test(fallback)]).toEqual([s, true])
      const shaped = norm(blockRules.filter((r) => selectorsOf(r.selector).includes(`html[data-style="glass"] ${s}`)).map((r) => r.body).join(''))
      if (TOP_ONLY.includes(s)) {
        // A round rectangle at the share that matches the curve. Cut by the curve itself, a
        // band's group and the chips beside it paint square into the top corners.
        const top = 'calc(var(--k2-body-r) * var(--corner-match, 1))'
        expect([s, shaped]).toEqual([s, `clip-path: inset(0 round ${top} ${top} 0 0);`])
        // Only their top corners are round.
        expect([s, /border-radius:\s*var\(--k2-body-r\) var\(--k2-body-r\) 0 0;/.test(fallback)]).toEqual([s, true])
      } else if (s.includes('data-home-chat-pane')) {
        // Its tile cuts to the curve. A cut of its own would be straight round its header band (below).
        expect([s, shaped]).toEqual([s, 'border-radius: calc(var(--radius-box) - var(--tile-edge-width)); clip-path: inset(0);'])
        expect(read('src/renderer/components/HomeChat/HomeChatView.tsx')).toMatch(/data-material="tile"\s+data-clip=""\s+data-home-chat-tile=""/)
        expect(outer.find((r) => r.selector === '[data-style="glass"] [data-material="tile"][data-clip]:not([data-zen-root] *)')?.body).toMatch(/overflow: hidden;/)
      } else {
        // Overflow draws the corners; the rectangle holds a blur to them where the container clips too.
        expect([s, /overflow: (hidden|clip);/.test(shaped)]).toEqual([s, true])
        expect([s, /clip-path: inset\(0\);/.test(shaped)]).toEqual([s, true])
      }
    }
  })

  // Straight inside a layer that cuts to a curve, Chromium drops a band's mask:
  // its blur stopped in a hard line through the text. A plain rectangle between
  // the two, too far out to cut anything, keeps the fade (band-fade.chromium.wktest.ts looks at the pixels).
  it('guard: every box that holds a list and its bands is a group that cuts nothing, inside @supports only', () => {
    const ground = blockRules.filter((r) => /data-band-ground/.test(r.selector))
    expect(ground.map((r) => [r.selector, norm(r.body)])).toEqual([
      ['html[data-style="glass"] :is([data-band-ground], [data-scroll-edges]):not([data-zen-root] *)', 'clip-path: inset(-100vmax);'],
    ])
    for (const css of [splitSupports(squircleCss).outside, overrides, strip(read('src/renderer/globals.css'))]) expect(css).not.toContain('data-band-ground')
    // Wherever a band is put, the box round it says so; a Home chat's pane is one by its own rule.
    const holders: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
        const p = `${dir}/${e.name}`
        if (e.isDirectory()) walk(p)
        else if (/\.tsx$/.test(e.name) && !/\.test\.tsx$/.test(e.name)) {
          const src = read(p)
          for (const m of src.matchAll(/<(?:ProgressiveHeaderBlur|ThreadFooterFade)\b/g)) {
            holders.push(e.name)
            expect([p, /data-band-ground=""|data-home-chat-pane=""/.test(src.slice(0, m.index))]).toEqual([p, true])
          }
        }
      }
    }
    walk('src/renderer/components')
    expect([...new Set(holders)].sort()).toEqual(['AgentChatPane.tsx', 'ChatterOverlayPane.tsx', 'HomeChatView.tsx', 'ThreadOverlayColumn.tsx'])
  })

  // clip-path: <geometry-box> follows corner-shape, but Chromium 139 to 154 drew
  // its bottom right corner in the wrong place: a slanted piece of the layer was
  // missing, half a Send button with it. Overflow draws that corner right. And
  // one that follows the curve lets a band's group out at it (above). So no geometry
  // box clips anything, in a stylesheet, a class or a style.
  it('guard: no clip-path is a geometry box', () => {
    const BOX = '(?:border|padding|content|margin|fill|stroke|view)-box'
    const CLIP = new RegExp(`(?:clip-path|clipPath)['"]?\\s*[:=]\\s*['"\`{]*\\s*${BOX}|clip-path['"]\\s*,\\s*['"\`]${BOX}|\\[clip-path:_*${BOX}`, 'i')
    // Never spelled out as a class: Tailwind reads this file too, and would build the rule.
    const asClass = `[clip-path:${'border'}-box]`
    for (const bad of ['clip-path: border-box;', '-webkit-clip-path:padding-box', "clipPath: 'content-box'", 'style={{ clipPath: "border-box" }}', "setProperty('clip-path', 'border-box')", asClass]) expect([bad, CLIP.test(bad)]).toEqual([bad, true])
    for (const good of ['clip-path: inset(0 round 8px)', 'box-sizing: border-box', 'clip-path: none; background-clip: padding-box']) expect([good, CLIP.test(good)]).toEqual([good, false])

    const allowed = rulesOf(inside).filter((r) => CLIP.test(r.body))
    expect(allowed.map((r) => r.selector)).toEqual([])
    const hits: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
        const p = `${dir}/${e.name}`
        if (e.isDirectory()) {
          if (!/^(node_modules|public|zen-lib|vendor)$/.test(e.name)) walk(p)
        } else if (/\.(css|tsx?|mjs|json)$/.test(e.name) && !/\.(test|wktest)\.tsx?$/.test(e.name)) {
          for (const at of strip(read(p)).matchAll(new RegExp(CLIP, 'gi'))) hits.push(`${p}: ${norm(at[0])}`)
        }
      }
    }
    for (const d of ['src/renderer', 'src/shared', 'styles']) walk(d)
    expect(hits).toEqual([])
  })
})

describe('corner tokens', () => {
  it('guard: the tokens exist in the Glass token file and the generated CSS', () => {
    expect(glass.corner.k.$value).toBe(1.6)
    for (const k of ['shape-box', 'shape-control', 'shape-avatar']) expect([k, glass.corner[k].$value]).toEqual([k, 'round'])
    expect(glass.corner['comp-squircle'].$value).toBe(1)
    // Squircle, when picked, writes the curve over them.
    expect(SQUIRCLE_TOKENS).toEqual({
      '--corner-shape-box': 'superellipse(var(--corner-k))',
      '--corner-shape-control': 'superellipse(var(--corner-k))',
      '--corner-shape-avatar': 'superellipse(var(--corner-k))',
      '--corner-comp-squircle': '1.5',
    })
    expect(glass.corner['radius-box'].$value).toBe('var(--radius-box)')
    expect(glass.corner['radius-field-multiline'].$value).toBe('var(--radius-field-multiline)')
    expect(glass.radius.menu.$value).toBe('calc(var(--radius-base) * 1)')

    // Every style carries them (a missing slot fails the build), and the build requires them.
    const build = read('scripts/build-styles.mjs')
    expect(build).toMatch(/corner: \['k', 'shape-box', 'shape-control', 'shape-avatar', 'comp', 'comp-squircle', 'radius-box', 'radius-field-multiline'\]/)
    expect(build).toMatch(/radius: \[[^\]]*'menu'[^\]]*\]/)
    for (const s of STYLES) {
      const t = tokens(s)
      expect([s, Object.keys(t.corner ?? {}).sort()]).toEqual([s, ['comp', 'comp-squircle', 'k', 'radius-box', 'radius-field-multiline', 'shape-avatar', 'shape-box', 'shape-control']])
      expect([s, t.radius.menu !== undefined]).toEqual([s, true])
    }

    // The generated Glass block emits them.
    const at = generated.indexOf('[data-style="glass"] {')
    const block = generated.slice(at, generated.indexOf('}', at))
    for (const decl of [
      '--corner-k: 1.6;',
      '--corner-shape-box: round;',
      '--corner-shape-control: round;',
      '--corner-shape-avatar: round;',
      '--corner-comp: 1;',
      '--corner-comp-squircle: 1;',
      '--corner-radius-box: var(--radius-box);',
      '--corner-radius-field-multiline: var(--radius-field-multiline);',
      '--radius-menu: calc(var(--radius-base) * 1);',
      '--radius-box: calc(var(--radius-base) * 1 * var(--corner-comp));',
    ]) {
      expect([decl, block.includes(decl)]).toEqual([decl, true])
    }
    // A Garden maps each one.
    for (const n of ['--corner-k', '--corner-shape-box', '--corner-shape-control', '--corner-shape-avatar', '--corner-comp', '--corner-comp-squircle', '--corner-radius-box', '--corner-radius-field-multiline', '--radius-menu']) {
      expect([n, n in ZEN_STYLE_SHIELD]).toEqual([n, true])
    }
  })
})
