// @vitest-environment jsdom
//
// The matched corner: how Glass draws its continuous corners in an engine
// without corner-shape (WebKit). An ordinary circular corner at a fixed share
// of the squircle's radius follows the curve to about a hundredth of that
// radius, so those engines draw plain radii: no mask, no clip, and shadows,
// borders, blur and focus outlines work as they always do. These pin the
// share (derived from the curve), where it applies, what stays untouched, and
// the shared Button's corner, which follows its own line height.

import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import * as svg from '../../../scripts/squircle-svg.mjs'
import * as squircle from './squircle-mode'
import { SQUIRCLE_TOKENS } from '../test-utils/squircle-pick'
import { ZEN_STYLE_SHIELD } from './zen/zen-style-shield'

const repo = join(__dirname, '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const readOr = (p: string): string => {
  try {
    return read(p)
  } catch {
    return ''
  }
}
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const norm = (s: string): string => s.trim().replace(/\s+/g, ' ')

const MATCH = (svg as Record<string, unknown>).SQUIRCLE_MATCH as number
const FILE = 'src/renderer/corners-squircle-match.css'
const css = strip(readOr(FILE))
const generated = strip(read('src/renderer/styles.generated.css'))

/** What every rule starts with: Glass, no corner-shape, and the fallback ready. */
const ROOT = 'html[data-style="glass"][data-squircle="fallback"][data-squircle-ready]'
const ROOT_BLOCK = `${ROOT}:not([data-zen-root])`
/** A Garden, the terminal, the code and text editors and the PDF layers. */
const EXCLUDE = ':not([data-zen-root], :is([data-zen-root], .xterm, .cm-editor, .textLayer, .annotationLayer) *)'
const KEEP_BLOCK = `${ROOT} :is(.xterm, .cm-editor, .textLayer, .annotationLayer):not([data-zen-root], [data-zen-root] *)`
// Beside corner-shape only the share, which draws nothing by itself.
const NATIVE_BLOCK = 'html[data-style="glass"][data-squircle="native"]:not([data-zen-root])'

type Rule = { selector: string; body: string }
const rulesOf = (text: string): Rule[] => Array.from(text.matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => ({ selector: norm(m[1]), body: norm(m[2]) }))
/** Split at top-level commas. */
function selectorsOf(sel: string): string[] {
  const out: string[] = []
  let depth = 0
  let cur = ''
  for (const ch of sel) {
    if (ch === '(' || ch === '[') depth++
    else if (ch === ')' || ch === ']') depth--
    if (ch === ',' && depth === 0) {
      out.push(cur.trim())
      cur = ''
    } else cur += ch
  }
  return [...out, cur.trim()].filter(Boolean)
}
const decls = (body: string): Map<string, string> => new Map(body.split(';').map((d) => d.split(/:(.*)/s)).filter((d) => d.length > 1).map(([k, v]) => [k.trim(), v.trim()]))
const generatedBlock = (selector: string): Map<string, string> => decls(rulesOf(generated).find((r) => r.selector === selector)?.body ?? '')
// A declared property is no rule: it draws nothing.
const matchRules = rulesOf(css.replace(/@supports[^{]*\{/g, '')).filter((r) => !r.selector.startsWith('@property'))
/** One selector as its start and what it names: `html[…] ` (with the marks that
 *  keep its weight), then the subject, without the exclusion. */
const START = /^html\[data-style="glass"\]\[data-squircle="fallback"\](?:\[data-squircle-ready\])+(?: body)? /
const subjectOf = (one: string): string => one.replace(START, '').replace(EXCLUDE, '')
/** Where a selector's last part starts. */
function lastPart(one: string): string {
  let depth = 0
  let at = 0
  for (let i = 0; i < one.length; i++) {
    if ('(['.includes(one[i])) depth++
    else if (')]'.includes(one[i])) depth--
    else if (depth === 0 && ' >+~'.includes(one[i])) at = i + 1
  }
  return one.slice(at)
}
/** A class as a stylesheet writes it: h-3.5 is .h-3\.5. */
const cls = (name: string): string => `.${name.replace(/[^\w-]/g, (c) => `\\${c}`)}`
/** [attributes and classes, element names]: what a selector weighs. */
function weight(sel: string): [number, number] {
  let b = 0
  let c = 0
  let s = sel
  for (let m = /:(is|not|has|where)\(/.exec(s); m; m = /:(is|not|has|where)\(/.exec(s)) {
    let i = m.index + m[0].length
    for (let depth = 1; depth > 0; i++) depth += '(['.includes(s[i]) ? 1 : ')]'.includes(s[i]) ? -1 : 0
    if (m[1] !== 'where') {
      const [x, y] = selectorsOf(s.slice(m.index + m[0].length, i - 1)).map(weight).sort((p, q) => q[0] - p[0] || q[1] - p[1])[0]
      b += x
      c += y
    }
    s = `${s.slice(0, m.index)}!${s.slice(i)}`
  }
  const take = (re: RegExp): number => {
    const n = s.match(re)?.length ?? 0
    s = s.replace(re, '!')
    return n
  }
  b += take(/\[[^\]]*\]/g)
  c += take(/::[a-z-]+/g)
  b += take(/:[a-z-]+/g) + take(/\.(?:\\.|[\w-])+/g)
  return [b, c + take(/[a-z][\w-]*/gi)]
}

/** A px value, with nested calc(), var() and min(). */
function px(expr: string, vars: Map<string, string>, depth = 0): number {
  if (depth > 20) throw new Error(`var() cycle in ${expr}`)
  const flat = expr.replace(/var\((--[a-z0-9-]+)\)/g, (_m, n: string) => {
    const v = vars.get(n)
    if (v === undefined) throw new Error(`${n} is not defined`)
    return `(${px(v, vars, depth + 1)})`
  })
  const js = flat.replace(/calc\(/g, '(').replace(/\bmin\(/g, 'Math.min(').replace(/\bmax\(/g, 'Math.max(').replace(/(\d)px\b/g, '$1')
  if (!/^[\d\s.+\-*/(),Mathinx]*$/.test(js)) throw new Error(`cannot evaluate ${expr}`)
  return Number(new Function(`return (${js})`)())
}
const ROLES: Record<string, number> = { box: 24, panel: 24, dialog: 24, menu: 16, field: 22, 'field-multiline': 18, control: 22, selector: 16, cell: 8, bubble: 18, thread: 14 }
const TODAY: Record<string, number> = { ...ROLES, box: 16, panel: 16, dialog: 16, 'field-multiline': 12 }
const glass = (over: Record<string, string> = {}): Map<string, string> =>
  new Map([...generatedBlock('[data-style="glass"]'), ...generatedBlock(ROOT_BLOCK), ...Object.entries(SQUIRCLE_TOKENS), ...Object.entries(over)])

// ── The share ────────────────────────────────────────────────────────────

/** The largest distance, in corner radii, between the squircle and a circular corner of radius q. */
function gap(q: number): number {
  const n = svg.SQUIRCLE_N
  let worst = 0
  for (let i = 0; i <= 2000; i++) {
    // Dense toward the edge, where the curve leaves it slowly.
    const x = (i / 2000) ** 1.5
    const y = 1 - (1 - (1 - x) ** n) ** (1 / n)
    const d = x < q && y < q ? Math.hypot(q - x, q - y) - q : Math.min(x, y)
    worst = Math.max(worst, Math.abs(d))
  }
  return worst
}

describe('the matched corner', () => {
  it('guard: the share is 0.723, the circle nearest the curve', () => {
    expect(MATCH).toBe(0.723)
    let best = { q: 0, d: 1 }
    for (let q = 0.68; q <= 0.77; q += 0.0005) {
      const d = gap(q)
      if (d < best.d) best = { q, d }
    }
    expect(Math.abs(best.q - MATCH)).toBeLessThanOrEqual(0.0015)
    expect(gap(MATCH) - best.d).toBeLessThan(0.0003)
    // About a quarter of a pixel on a container, well under it on a menu.
    expect(gap(MATCH) * 24).toBeLessThan(0.27)
    expect(gap(MATCH) * 16).toBeLessThan(0.18)
    // Today's fully round pill or picture is ten times further away.
    expect(gap(1)).toBeGreaterThan(10 * gap(MATCH))
  })

  it('guard: it is written once; everything else reads --corner-match', () => {
    expect(generatedBlock(ROOT_BLOCK).get('--corner-match')).toBe('0.723')
    expect(css).not.toMatch(/0?\.723|0?\.3615|36\.15/)
    // Once for the engines that draw by the share, once beside corner-shape, for a cut that must be a round rectangle.
    expect(generated.match(/0\.723/g)).toHaveLength(2)
    expect([...generatedBlock(NATIVE_BLOCK)]).toEqual([['--corner-match', '0.723']])
    // Both from the one constant. Round (data-squircle="off") gets neither, so a cut that reads it falls back to the plain radius.
    expect(read('scripts/build-styles.mjs').match(/--corner-match: \$\{SQUIRCLE_MATCH\};/g)).toHaveLength(2)
    expect(rulesOf(generated).filter((r) => /--corner-match:/.test(r.body)).map((r) => r.selector)).toEqual([ROOT_BLOCK, KEEP_BLOCK, NATIVE_BLOCK])
    const cut = rulesOf(strip(read('src/renderer/corners-squircle.css'))).find((r) => /corner-match/.test(r.body))
    expect(cut?.body.match(/var\(--corner-match[^)]*\)/g)).toEqual(['var(--corner-match, 1)', 'var(--corner-match, 1)'])
    expect(ZEN_STYLE_SHIELD['--corner-match']).toBe('1')
  })
})

// ── The roles ────────────────────────────────────────────────────────────

describe('the corner roles', () => {
  it('guard: each role draws at the share of the radius corner-shape would use', () => {
    const v = glass()
    expect(generatedBlock(ROOT_BLOCK).get('--corner-comp')).toBe('var(--corner-comp-squircle)')
    for (const [role, native] of Object.entries(ROLES)) expect([role, Math.abs(px(`var(--radius-${role})`, v) - native * 0.723) < 1e-6]).toEqual([role, true])
    expect(px('var(--radius-box)', v)).toBeCloseTo(17.352, 6)
    expect(px('var(--radius-menu)', v)).toBeCloseTo(11.568, 6)
  })

  it('guard: they follow the Corners setting, square at 0', () => {
    for (const base of [0, 4, 28]) {
      const v = glass({ '--radius-base': `${base}px` })
      for (const [role, native] of Object.entries(ROLES)) expect([base, role, Math.abs(px(`var(--radius-${role})`, v) - ((native * base) / 16) * 0.723) < 1e-6]).toEqual([base, role, true])
    }
  })

  it('guard: the base and the tab radius stay, so no tab moves; the selected tab takes the share itself', () => {
    const b = generatedBlock(ROOT_BLOCK)
    expect(b.size).toBeGreaterThan(10)
    for (const n of ['--radius-base', '--radius-tab', '--radius-pill', '--radius-badge', '--radius-status', '--radius-avatar']) expect([n, b.has(n)]).toEqual([n, false])
    const tab = matchRules.find((r) => r.selector.includes('[data-tab-id][data-selected]'))
    expect(tab?.body).toMatch(/border-radius: calc\(var\(--k2-wave-r\) \* var\(--corner-match\)\) calc\(var\(--k2-wave-r\) \* var\(--corner-match\)\) 0 0/)
    // Layout measures from these, so no rule may change them.
    expect(css).not.toMatch(/--k2-wave-r\s*:|--k2-tab-lead\s*:|--radius-[a-z-]+\s*:/)
  })

  it('guard: the terminal, the editors and the PDF layers keep the radii they had', () => {
    const keep = generatedBlock(KEEP_BLOCK)
    expect(keep.get('--corner-match')).toBe('1')
    const v = new Map([...glass(), ...keep])
    for (const [role, px0] of Object.entries(TODAY)) expect([role, px(`var(--radius-${role})`, v)]).toEqual([role, px0])
  })
})

// ── Where it applies ─────────────────────────────────────────────────────

describe('where it applies', () => {
  it('guard: every rule needs Glass, the fallback and ready, and what it draws stops at Gardens, terminals, editors and PDF layers', () => {
    expect(matchRules.length).toBeGreaterThan(8)
    for (const r of matchRules) {
      const heightOnly = [...decls(r.body).keys()].join() === '--k2-match-h'
      for (const s of selectorsOf(r.selector)) {
        expect([s, START.test(s)]).toEqual([s, true])
        // The height variable draws nothing: only the rules that read it need to stop.
        expect([s, s.includes(EXCLUDE)]).toEqual([s, !heightOnly])
      }
    }
    for (const r of rulesOf(generated).filter((x) => x.selector.includes('data-squircle'))) expect([ROOT_BLOCK, KEEP_BLOCK, NATIVE_BLOCK]).toContain(r.selector)
    // Imported after the native rules, and only there.
    expect(read('src/renderer/globals.css')).toContain('@import "./corners-squircle-match.css";')
  })

  it('guard: nothing outside this file reads --k2-match-h, so setting it inside a Garden or an editor draws nothing', () => {
    const walk = (dir: string): string[] =>
      readdirSync(join(repo, dir), { withFileTypes: true }).flatMap((e) =>
        e.isDirectory() ? (/^(node_modules|public|zen-lib)$/.test(e.name) ? [] : walk(`${dir}/${e.name}`)) : /\.(css|tsx?)$/.test(e.name) && !/\.(test|wktest)\./.test(e.name) ? [`${dir}/${e.name}`] : [],
      )
    const readers = [...walk('src/renderer'), ...walk('styles')].filter((f) => strip(read(f)).includes('var(--k2-match-h'))
    expect(readers).toEqual([FILE])
  })

  it('guard: plain radii only: no mask, clip, filter, blur, outline, border, shadow or corner-shape', () => {
    expect(css).not.toBe('')
    for (const r of matchRules) {
      for (const p of decls(r.body).keys()) {
        // A segmented track holds no text: it takes its segments' size so 1lh is their line.
        if (p === 'font-size' && /\.k2-segmented:not\(/.test(r.selector)) continue
        expect([r.selector.slice(0, 120), p, /^(border-radius|border-bottom-(?:left|right)-radius|--k2-match-h|--k2-menu-row-radius|--k2-body-r|--zen-drawer-radius|--k2-join-radius)$/.test(p)]).toEqual([r.selector.slice(0, 120), p, true])
      }
    }
  })

  it('guard: no stylesheet masks a corner, and the native rules know nothing of the share', () => {
    const native = strip(read('src/renderer/corners-squircle.css'))
    expect(native).not.toMatch(/data-squircle/)
    // But the bodies' cut, which has to be a round rectangle and takes the one that matches the curve.
    expect(rulesOf(native).filter((r) => /corner-match/.test(r.body)).map((r) => [r.selector.split(',').length, /^\s*clip-path: inset\(0 round [^;]+\);\s*$/.test(r.body), /data-toast-host="workspace"[^,]*,[^,]*data-toast-host="pane"/.test(r.selector)])).toEqual([[2, true, true]])
    const walk = (dir: string): string[] =>
      readdirSync(join(repo, dir), { withFileTypes: true }).flatMap((e) =>
        e.isDirectory() ? (e.name === 'node_modules' ? [] : walk(`${dir}/${e.name}`)) : /\.css$/.test(e.name) ? [`${dir}/${e.name}`] : [],
      )
    for (const f of [...walk('src/renderer'), ...walk('styles')]) expect([f, /--sq-|mask-box-image/.test(strip(read(f)))]).toEqual([f, false])
  })
})

// ── What it costs ────────────────────────────────────────────────────────

describe('what the rules cost WebKit', () => {
  // WebKit looks a rule up by the first class, attribute or element name of its
  // last part. A last part that starts with a list has none, so the rule is
  // tried on every element in the window, exclusion and all: a long Thread took
  // half as long again to restyle. Inside @scope it took three times as long.
  it('guard: every rule starts from a class, an attribute or an element name of its own, never from a list', () => {
    const everywhere: string[] = []
    for (const r of matchRules) {
      for (const s of selectorsOf(r.selector)) {
        const last = lastPart(subjectOf(s))
        // The one row of a short card has no mark: its exclusion is asked of the card.
        if (last === ':only-child' && s.includes(`[data-k2-short]${EXCLUDE} > `)) everywhere.push(last)
        else expect([s, /^(?:[a-z]|\.|\[)/i.test(last)]).toEqual([s, true])
        // [class…] and [style…] name every element that has one.
        if (/^\[(?:class|style)\b/.test(last)) everywhere.push(last)
      }
    }
    expect(everywhere).toEqual([
      '[style*="var(--radius-base) * 0.75"]',
      '[style*="var(--radius-base) * 0.5"]',
      '[style*="var(--radius-base) * 0.25"]',
      '[class*="rounded-[calc(var(--radius-base)*0.25)]"]',
      ':only-child',
    ])
    expect(css).not.toMatch(/@scope|@container|\[class~=/)
  })

  it('guard: one selector per shape still lets the same rule win where two meet', () => {
    const find = (subject: string, prop: string): { at: number; w: [number, number] } => {
      for (const [at, r] of matchRules.entries()) {
        const one = decls(r.body).has(prop) && selectorsOf(r.selector).find((s) => subjectOf(s) === subject)
        if (one) return { at, w: weight(one) }
      }
      throw new Error(`no ${prop} rule for ${subject}`)
    }
    const P = ':is([class*="rounded-[var(--radius-pill)]"], [class*="rounded-[var(--radius-badge)]"], [class*="rounded-[var(--radius-status)]"], .rounded-full):is(button, :not(:empty))'
    const F = ':is([class*="rounded-[var(--radius-field)]"], button.border, button.bg-\\[var\\(--color-accent\\)\\], button.bg-\\[var\\(--color-accent-fill\\)\\], select):not([data-nav-control], [data-nav-picker])'
    const H = '--k2-match-h'
    const R = 'border-radius'
    /** [property, the rule that wins, the rule that loses] */
    const meets: [string, string, string][] = [
      // A field's corner is never more than its role, in the top bar or with a pill's class too.
      [R, `.h-6${F}`, '[data-top-bar-cluster] > button'],
      [R, `.h-6${F}`, '[data-top-bar-cluster] > div:not([data-material], [role="dialog"]) > button'],
      [R, '[data-k2-search]', `.h-9${P}`],
      // A bordered nav button (Add) is capped at its role, though it is a pill.
      [R, '[data-nav-control][data-frost-shape="pill"].border', '[data-nav-control][data-frost-shape="pill"]'],
      // A pill outweighs the round controls and the shared Button.
      [R, 'button[data-nav-picker]', '[data-nav-control][data-frost-shape="round"]'],
      [R, '[data-top-bar-cluster] > button', '[data-k2-button="sm"]:not([data-nav-control], [class*=" h-"])'],
      // A height: the place's, over the class's; the bar's, over the nav's; a nav control's, over a float's or a search field's.
      [H, '[data-nav-control]', '.h-8'],
      [H, '[data-top-bar-cluster] > button', '[data-nav-control]'],
      [H, '[data-top-bar-cluster] > button', '[data-page-tab]'],
      [H, '[data-chrome="bar"]:has(.top-bar-merge) button[data-nav-picker]', '[data-top-bar-cluster] > button'],
      [H, '[data-nav-control]', '[data-k2-float]:not([data-k2-float="name"])'],
      [H, '[data-nav-control]', '[data-k2-search]'],
      [H, '[data-k2-button="md"].min-h-8:not([data-nav-control], [class*=" h-"])', '[data-k2-button="md"]:not([data-nav-control], [class*=" h-"])'],
      [H, '[data-thread-view-identity]:not([data-compact]) > [data-k2-float="name"]:has(> span + span)', '[data-thread-view-identity]:not([data-compact]) > [data-k2-float="name"]'],
    ]
    for (const [prop, winner, loser] of meets) {
      const a = find(winner, prop)
      const b = find(loser, prop)
      const ahead = a.w[0] - b.w[0] || a.w[1] - b.w[1] || a.at - b.at
      expect([prop, winner, a.w, loser, b.w, ahead > 0]).toEqual([prop, winner, a.w, loser, b.w, true])
    }
    // The true curve on a large picture still wins over every picture's matched corner.
    const curve = rulesOf(strip(read('src/renderer/corners-true-curve.css')).replace(/@supports[^{]*\{/g, '')).find((r) => /border-radius: calc\(var\(--corner-match\) \* 45%\)/.test(r.body))
    const [cb, cc] = weight(curve?.selector ?? '')
    const pictures = matchRules.find((r) => r.selector.includes('[data-k2-avatar]'))
    for (const one of selectorsOf(pictures?.selector ?? '')) {
      const [b, c] = weight(one)
      expect([one, cb > b || (cb === b && cc >= c)]).toEqual([one, true])
    }
  })
})

describe('<html data-squircle-ready>', () => {
  const html = document.documentElement
  afterEach(() => html.removeAttribute('data-squircle-ready'))

  it('guard: there while the fallback is ready and gone while it is not, whichever way SQUIRCLE_FALLBACK_READY is set', () => {
    for (const ready of [true, false, true, false]) {
      squircle.stampSquircleMode(false, ready)
      expect([ready, html.hasAttribute('data-squircle-ready')]).toEqual([ready, ready])
    }
    // Left alone, the stamp follows the constant, from either start.
    for (const before of [true, false]) {
      squircle.stampSquircleMode(false, before)
      squircle.stampSquircleMode(false)
      expect([before, html.hasAttribute('data-squircle-ready')]).toEqual([before, squircle.SQUIRCLE_FALLBACK_READY])
    }
  })

  it('guard: Round is off, so no rule matches, ready or not', () => {
    squircle.stampSquircleMode(true, true)
    expect(html.getAttribute('data-squircle')).toBe('off')
  })
})

// ── Shapes a token can't reach ───────────────────────────────────────────

describe('fully round shapes', () => {
  const body = (needle: string): string => matchRules.filter((r) => r.selector.includes(needle)).map((r) => r.body).join(' ; ')

  it('guard: pictures and round square controls take half the share as a percentage', () => {
    for (const n of ['[data-k2-avatar]', '[data-mode-toggle]', '[data-zen-send]']) expect([n, /border-radius: calc\(var\(--corner-match\) \* 50%\)/.test(body(n))]).toEqual([n, true])
  })

  it('guard: one rule draws every picture, and nothing but pictures', () => {
    const rules = matchRules.filter((r) => /\[data-(k2-avatar|avatar|home-chat-avatar|session-avatar|k2-float-picture|presence-chip|presence-more)\]|\.lv-av\b/.test(r.selector))
    expect(rules).toHaveLength(1)
    expect(rules[0].selector).not.toMatch(/button|\[data-page-tab\]|\[data-zen-send\]/)
  })

  it('guard: every picture the native shapes name by hand is in it too: Home chat\'s people and the sessions, not only the shared avatar', () => {
    const picture = matchRules.find((r) => r.selector.includes('[data-k2-avatar]'))?.selector ?? ''
    const native = strip(read('src/renderer/corners-squircle.css'))
    for (const n of ['[data-home-chat-avatar]', '[data-session-avatar]']) expect([n, picture.includes(n), native.includes(n)]).toEqual([n, true, true])
    // The pane's and the tray's one picture, with no class or inline radius to go by.
    expect(read('src/renderer/components/SessionsPane/SessionRow.tsx')).toMatch(/<span data-session-avatar="" [^>]*style=\{\{ background: color \}\}>/)
  })

  it('guard: a page tab, which may carry a label, goes by its height, never by a percentage', () => {
    for (const r of matchRules.filter((x) => x.body.includes('50%'))) expect(r.selector).not.toContain('[data-page-tab]')
    expect(body('[data-page-tab]')).toContain('--k2-match-h: calc(24px * var(--k2-tab-scale, 1))')
  })

  it('guard: a mark with no text (a status, unread, presence or needs-you dot) stays a circle; a badge with a number follows', () => {
    const native = strip(read('src/renderer/corners-squircle.css'))
    const dots = Array.from(new Set(Array.from(native.matchAll(/\[data-[a-z-]*dot\]/g), (m) => m[0])))
    expect(dots.length).toBeGreaterThan(8)
    for (const d of [...dots, '[data-live-square]', 'style*="radius-status"', 'style*="radius-badge"']) expect([d, css.includes(d)]).toEqual([d, false])
    // By class, a dot and a badge read the same roles; only the badge holds
    // anything, so every rule for those roles leaves an empty element alone
    // (but not an empty button: a colour swatch is a control).
    const SWATCH = '[data-k2-chamfer="chip"].h-5[class*="rounded-[var(--radius-pill)]"]:empty'
    const byRole = matchRules.filter((r) => /border-radius/.test(r.body) && /radius-(badge|status|pill)\)/.test(r.selector) && !r.selector.includes(SWATCH))
    // The one exception: a 20px colour swatch, which Terminal cuts as a chip. Windows draws it so too.
    expect(body(SWATCH)).toBe('border-radius: calc(var(--corner-match) * var(--k2-match-h) / 2);')
    for (const f of ['AgentPanel/AgentPanel.tsx', 'Projects/ProjectSettings.tsx']) expect([f, /data-k2-chamfer="chip"[^>]{0,80}className="w-5 h-5 [^"]*rounded-\[var\(--radius-pill\)\]/.test(read(`src/renderer/components/${f}`))]).toEqual([f, true])
    expect(byRole.length).toBeGreaterThan(0)
    for (const r of byRole) {
      for (const role of ['badge', 'status', 'pill']) expect([role, r.selector.includes(`[class*="rounded-[var(--radius-${role})]"]`)]).toEqual([role, true])
      expect(r.selector).toMatch(/\):is\(button, :not\(:empty\)\)/)
    }
    expect(css).toContain(`${cls('h-[14px]')}:is(`)
  })

  it('guard: every corner that reads radius.base, or a role less an inset, takes the share too', () => {
    const files: [string, string][] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
        const p = `${dir}/${e.name}`
        if (e.isDirectory()) {
          if (!/^(node_modules|public|zen-lib|Zen|zen)$/.test(e.name)) walk(p)
        } else if (/\.(css|tsx?)$/.test(e.name) && !/\.(test|wktest)\.|generated/.test(e.name) && p !== FILE) files.push([p, read(p)])
      }
    }
    walk('src/renderer')
    // What each reader is called in the matched-corner file.
    const COVERED: Record<string, string[]> = {
      'src/renderer/components/Home/groups/home-groups.css': ['[data-group-float]'],
      'src/renderer/corners-squircle.css': ['.k2-checkbox'],
      'src/renderer/components/TopBar/nav-home-server.css': ['[data-nav-toggle]', '[data-nav-card]'],
      'src/renderer/components/LiveEditor/theme.ts': ['.mpc-editor .mpc-roster button'],
      'src/renderer/components/Terminal/TerminalComposeBar.tsx': ['[style*="var(--radius-base) * 0.75"]', '[style*="var(--radius-base) * 0.5"]'],
      'src/renderer/components/Mobile/MobilePane.tsx': ['[class*="rounded-[calc(var(--radius-base)*0.25)]"]'],
      'src/renderer/lib/file-drag.ts': ['[style*="var(--radius-base) * 0.25"]'],
      'src/renderer/components/Editor/tools/toolsCss.ts': ['.ed-slash-opt'],
    }
    const readers = files.filter(([, t]) => /[rR]adius[^;\n]*var\(--radius-base\)|rounded-\[calc\(var\(--radius-base\)|border-radius:\s*calc\(var\(--radius-(?:box|menu)\) - [2-9]px\)/.test(t.replace(/\/\*[\s\S]*?\*\//g, ' '))).map(([p]) => p)
    expect(readers.sort()).toEqual(Object.keys(COVERED).sort())
    for (const names of Object.values(COVERED)) for (const n of names) expect([n, css.includes(n)]).toEqual([n, true])
  })

  it('guard: a control of fixed height takes the share of half that height, never more than its role', () => {
    const formula = 'calc(var(--corner-match) * var(--k2-match-h) / 2)'
    const using = matchRules.filter((r) => r.body.includes('var(--k2-match-h)'))
    expect(using.length).toBeGreaterThan(0)
    for (const r of using) expect([r.selector.slice(0, 80), r.body.includes(formula)]).toEqual([r.selector.slice(0, 80), true])
    expect(body('.k2-switch')).toContain('var(--k2-sw-h)')
    expect(body('[data-k2-float')).toContain('var(--k2-float-h)')
  })

  it("guard: the corner under a bubble's tail keeps the circle the tail was drawn for, whatever the engine", () => {
    const native = strip(read('src/renderer/corners-squircle.css'))
    for (const [who, side] of [['mine', 'right'], ['theirs', 'left']]) {
      // The Thread's own corner before the share (radius.thread), never wider than the tail's 14px base.
      expect(body(`[data-zen-tail="${who}"]`)).toBe(`border-bottom-${side}-radius: min(calc(var(--radius-base) * 0.875), 14px) !important;`)
      expect(native).toMatch(new RegExp(`\\[data-zen-tail="${who}"\\][^{]*\\{\\s*corner-bottom-${side}-shape: round;`))
    }
    expect(JSON.parse(read('styles/glass/tokens.json')).radius.thread.$value).toBe('calc(var(--radius-base) * 0.875)')
  })

  it("guard: a split pane's corner runs parallel to the column's, and both engines draw the same pane", () => {
    expect(body('.mosaic-dark')).toBe('border-radius: calc(var(--radius-box) - 8px);')
    expect(body('[data-pane-group-id][data-material="tile"]:not([data-pane-solo])')).toBe('--k2-body-r: calc(var(--radius-box) - 9px);')
    const native = strip(read('src/renderer/corners-squircle.css'))
    const factor = (px: number): number => Number(native.match(new RegExp(`calc\\(var\\(--radius-box\\) - ${px}px \\* \\(1 \\+ \\(var\\(--corner-comp\\) - 1\\) \\* ([\\d.]+)\\)\\)`))?.[1])
    const comp = Number(SQUIRCLE_TOKENS['--corner-comp-squircle'])
    for (const px of [8, 9]) {
      const inset = px * (1 + (comp - 1) * factor(px))
      // The share of the native pane's corner is the plain one drawn here, at any Corners setting.
      for (const base of [16, 28]) expect(Math.abs((base * comp - inset) * MATCH - (base * comp * MATCH - px))).toBeLessThan(0.01)
    }
  })

  it('guard: a radio button has no matched corner, so it stays the circle it is, and a checkbox has one', () => {
    expect(css).not.toContain('k2-radio')
    expect(body('.k2-checkbox')).toContain('calc(var(--corner-match) * 50%)')
    expect(read('src/renderer/globals.css')).toMatch(/\n\.k2-radio \{ border-radius: var\(--radius-pill\); \}/)
  })

  it('guard: the reply bar is a squircle on every engine, and its ×, a file chip\'s ×, Stop and the pickers\' counts follow', () => {
    expect(strip(read('src/renderer/corners-squircle.css'))).toContain('[data-thread-reply-bar]')
    // The heights their own code gives them.
    expect(read('src/renderer/components/Thread/ThreadReplyBar.tsx')).toMatch(/\{ min-height: var\(--k2-jump-h\);/)
    expect(body('[data-thread-reply-bar]')).toContain('--k2-match-h: var(--k2-jump-h)')
    expect(read('src/renderer/components/Zen/widgets/ZenActivityDrawer.tsx')).toMatch(/const ZEN_DRAWER_STOP_H_PX = 20\b/)
    expect(body('[data-zen-drawer-stop]')).toContain('--k2-match-h: 20px')
    expect(read('src/renderer/components/Thread/ThreadSystemNotice.tsx')).toMatch(/\[data-notice-label\] \{[^;]*;[^;]*;[^;]*;[^;]*; padding: 1px 8px 1px 4px;[^}]*line-height: 16px;[^}]*border: 1px solid/)
    expect(body('[data-reply-cancel]')).toBe('border-radius: calc(var(--corner-match) * 50%) !important;')
    expect(body('[data-group-count]')).toContain('--k2-match-h: calc(1lh + 2px)')
  })

  it("guard: the nav's pickers are pills at every Corners setting: the rule that caps a bordered button at its role leaves them out", () => {
    const capped = matchRules.filter((r) => r.selector.includes('button.border'))
    expect(capped).toHaveLength(1)
    expect(capped[0].body).toContain('min(var(--radius-field),')
    expect(capped[0].selector).toContain(':not([data-nav-control], [data-nav-picker])')
    expect(read('src/renderer/components/TopBar/ServerSwitcher.tsx')).toMatch(/data-frost-shape="pill"\s+data-nav-picker=""/)
    // Its neighbour the bordered nav button (Add) is square at 0, as in Round: it has the field role's corner.
    expect(body('[data-nav-control][data-frost-shape="pill"].border')).toBe('border-radius: min(var(--radius-field), calc(var(--corner-match) * var(--k2-match-h) / 2));')
  })

  it("guard: the sessions' round buttons and their count follow; their dots have no rule", () => {
    const pane = read('src/renderer/components/SessionsPane/sessions-pane.css')
    expect(pane).toMatch(/\[data-sessions-count\] \{[^}]*line-height: 16px;\s*padding: 0 6px;/)
    // As wide as they are tall. The first reads the field role, so the Corners setting still squares it.
    expect(body('[data-sessions-icon-button]')).toBe('border-radius: min(var(--radius-field), calc(var(--corner-match) * 50%));')
    expect(body('[data-session-more]')).toBe('border-radius: calc(var(--corner-match) * 50%);')
    expect(body('[data-sessions-count]')).toContain('--k2-match-h: 16px')
    expect(strip(read('src/renderer/corners-squircle.css'))).toContain('[data-sessions-count]')
    for (const n of ['data-session-unread', 'data-sessions-button-ny', 'data-tray-state']) expect([n, css.includes(n)]).toEqual([n, false])
  })

  it("guard: a call's bar goes by its buttons' height and its padding, and the round buttons by their own size", () => {
    const bar = read('src/renderer/components/Voice/CallControls.tsx')
    const full = read('src/renderer/components/Voice/CallExpanded.tsx')
    // The numbers the corner is worked out from.
    expect(bar).toMatch(/export const CALL_BAR_BUTTON = 40\b/)
    expect(bar).toMatch(/data-call-bar=""[\s\S]{0,160}className=\{`flex items-center px-2\.5 py-2 /)
    expect(full).toMatch(/data-call-bar="full" [^>]*className="flex items-center px-2 py-1\.5"/)
    expect(body('[data-call-bar]')).toContain('--k2-match-h: calc(40px + var(--spacing) * 4 + 1px)')
    expect(body('[data-call-bar="full"]')).toContain('--k2-match-h: calc(40px + var(--spacing) * 3 + 1px)')
    // Both kinds of round button, and neither in the top bar (a 24px pill there, matched as one).
    expect(bar.match(/data-call-round=/g)).toHaveLength(2)
    expect(bar).toContain("data-call-round={variant !== 'topbar' ? '' : undefined}")
    expect(body('[data-call-round]')).toContain('min(var(--radius-field), calc(var(--corner-match) * 50%))')
    expect(read('src/renderer/components/LiveView/timeline/monitorCss.ts')).toMatch(/\.lv-tl-tb \{ width: 30px; height: 30px;[^}]*border-radius: var\(--radius-pill\) !important/)
    expect(body('.lv-tl-tb')).toContain('calc(var(--corner-match) * 50%) !important')
  })

  it('guard: pills on one line go by the height their own code gives them', () => {
    // [selector, the height the rule uses, where that height is written]
    const PILLS: [string, string, string, RegExp][] = [
      ['[data-thread-jump-pill]', '--k2-match-h: var(--k2-jump-h)', 'components/Thread/ThreadJumpPill.tsx', /min-height: var\(--k2-jump-h\)/],
      ['[data-pane-tab-bar] > button', '--k2-match-h: var(--k2-pane-tab-h)', 'components/PaneLayout/PaneTabBar.tsx', /height: 'var\(--k2-pane-tab-h, 24px\)'/],
      ['[data-compose-link-preview-offer]', '--k2-match-h: 26px', 'components/Thread/ComposeLinkPreview.tsx', /COMPOSE_LINK_SLOT_PX = 26\b/],
      ['[data-zen-attachment]', '--k2-match-h: 26px', 'components/Thread/ThreadZenKit.tsx', /padding: leading \? '3px 4px 3px 4px'[\s\S]{0,2600}width: 18, height: 18/],
      ['[data-reaction-face]', '--k2-match-h: 22px', 'components/HomeChat/HomeChatReactions.tsx', /REACTION_CHIP_PX = 22\b/],
      ['[data-home-chat-actions] > [role="toolbar"]', '--k2-match-h: 34px', 'components/HomeChat/HomeChatMessageRow.tsx', /const ACTION_PX = 26\nconst BAR_PAD = 3\n/],
    ]
    for (const [sel, height, file, written] of PILLS) {
      expect([sel, body(sel).includes(height)]).toEqual([sel, true])
      expect([sel, written.test(read(`src/renderer/${file}`))]).toEqual([sel, true])
    }
    // Its class gives its height.
    expect(read('src/renderer/components/Home/MachineChip.tsx')).toMatch(/box-border inline-flex h-3\.5 [\s\S]{0,400}data-nav-chip="machine"/)
    expect(body('[data-nav-chip="machine"]')).toContain('border-radius: calc(var(--corner-match) * var(--k2-match-h) / 2)')
    expect(body('.k2-tag[data-chamfer]')).toContain('!important')
    expect(matchRules.find((r) => r.selector.includes('[data-tab-rail]:not([data-selected])'))?.selector).toMatch(/::before$/)
  })

  it("guard: a drawer's toggle with no tab strip goes by its width, and the bars in a message box's place by their least height", () => {
    const toggle = read('src/renderer/components/Layout/DrawerTabBarToggle.tsx')
    expect(toggle.match(/data-no-tabbar-drawer-toggle=/g)).toHaveLength(2)
    expect(body('[data-no-tabbar-drawer-toggle] [data-drawer-tabbar-toggle]')).toBe('--k2-match-h: 32px;')
    expect(read('src/renderer/components/Projects/DashboardAgentTile.tsx')).toMatch(/data-tile-wake=""[\s\S]{0,80}className="[^"]* min-h-9 [^"]*rounded-\[var\(--radius-field\)\]/)
    expect(read('src/renderer/components/Projects/ProjectChatPanel.tsx')).toMatch(/data-testid="project-chat-readonly"[\s\S]{0,80}className="[^"]* min-h-9 [^"]*rounded-\[var\(--radius-field\)\]/)
    expect(body('[data-tile-wake]')).toContain('--k2-match-h: calc(var(--spacing) * 9)')
  })

  it("guard: a small control with the list rows' corner, a one-line tip and the status pill never pass half their height", () => {
    const small = body('[class*="rounded-[var(--radius-selector)]"]')
    expect(small).toContain('border-radius: min(var(--radius-selector), calc(var(--corner-match) * var(--k2-match-h) / 2))')
    expect(read('src/renderer/components/Settings/settings-drill.tsx')).toMatch(/data-drill-back=""[\s\S]{0,160} h-7 [^"]*rounded-\[var\(--radius-selector\)\]/)
    expect(read('src/renderer/components/Projects/ProjectAgentsSection.tsx')).toMatch(/w-6 h-6 [^']*rounded-\[var\(--radius-selector\)\]/)
    // The numbers the tips and the pill are worked out from.
    expect(read('src/renderer/globals.css')).toMatch(/\.k2-segment-tip \{[^}]*padding: 4px 8px;[^}]*border: 1px solid/)
    const unsaved = read('src/renderer/components/TabBar/TabUnsavedDot.tsx')
    expect(unsaved).toContain("padding: '4px 8px'")
    expect(unsaved).toContain("border: '1px solid var(--color-border-strong)'")
    expect(body('[data-tab-unsaved-tip]')).toContain('--k2-match-h: calc(1lh + 10px)')
    expect(body(' .k2-segment-tip')).toContain('min(var(--radius-menu), calc(var(--corner-match) * var(--k2-match-h) / 2)) !important')
    const pill = read('src/renderer/components/StatusPill.tsx')
    expect(pill).toContain("padding: '0.4rem 0.85rem'")
    expect(body('[data-status-pill]')).toContain('--k2-match-h: calc(1lh + 0.8rem + 2px)')
    expect(body('[data-status-pill]:has(> [data-k2-button])')).toContain('--k2-match-h: calc(1lh + 0.8rem + 9px)')
  })

  it("guard: the top bar's right cluster goes by what it holds, 31px, and the picker by the bar's height", () => {
    const glass = read('styles/glass/overrides.css')
    expect(glass).toMatch(/:is\(\[data-top-bar-cluster\], \[data-page-tabs\]\)[^{]*\{[^}]*padding: 3px;/)
    expect(glass).toMatch(/\[data-top-bar-cluster\] > button,[^{]*\{\s*height: 24px;/)
    expect(matchRules.filter((r) => r.body.includes('--k2-match-h: 31px')).map((r) => r.selector)).toEqual([`${ROOT} [data-top-bar-cluster]`])
    expect(matchRules.filter((r) => r.body.includes('var(--k2-topbar-height)')).map((r) => r.selector)).toEqual([`${ROOT} [data-chrome="bar"] button[data-nav-picker]`])
  })

  it('guard: a Button with an icon and no words goes by the icon, which every one of them names', () => {
    const button = read('src/renderer/components/ui/Button.tsx')
    expect(button).toContain("data-k2-icon-only={iconPx === undefined ? undefined : ''}")
    expect(button).toContain("'--k2-icon': `${iconPx}px`")
    for (const [size, n] of [['sm', 2], ['md', 3]]) expect(body(`[data-k2-button="${size}"][data-k2-icon-only]`)).toContain(`--k2-match-h: calc(var(--k2-icon) + var(--spacing) * ${n} + 2px)`)
    // Every "…" menu, and the rest: how many Buttons in each file say it.
    const SAID: Record<string, number> = {
      'ui/OverflowMenu.tsx': 1, 'Projects/ProjectBar.tsx': 2, 'LiveView/shell/SayBar.tsx': 1, 'LiveView/shell/SampleBanner.tsx': 3,
      'LiveView/timeline/TimelineHero.tsx': 3, 'GrokBots/GrokBotChatView.tsx': 1,
    }
    for (const [f, n] of Object.entries(SAID)) expect([f, read(`src/renderer/components/${f}`).match(/\biconPx=\{(?:1[24]|trigger \? triggerIconPx : 14)\}/g)?.length]).toEqual([f, n])
    // Half the padding, over the size's own: Show and Undo on a drawing's change.
    expect(read('src/renderer/components/FileViewerPane/dxf/CadChangeLayer.tsx').match(/!px-2 !py-0\.5"/g)).toHaveLength(2)
    expect(body(`[data-k2-button]${cls('!py-0.5')}`)).toContain('--k2-match-h: calc(1lh + var(--spacing) + 2px)')
  })

  it('guard: the shared Button follows its own line height and padding, only where lh works', () => {
    const at = css.indexOf('@supports (height: 1lh)')
    expect(at).toBeGreaterThan(-1)
    expect(css.slice(0, at)).not.toMatch(/\d\s*lh\b/)
    const button = read('src/renderer/components/ui/Button.tsx')
    expect(button).toMatch(/data-k2-button=\{size\}/)
    // Tailwind's py-1 and py-1.5, twice, and the 1px border, twice.
    // Its class list always starts with k2-focus, so [class^=...] can never match.
    expect(button).toMatch(/className=\{cx\([\s\S]{0,260}'k2-focus /)
    expect(css).not.toContain('[class^="h-"]')
    for (const h of ['h-7', 'h-8', 'h-9', 'h-[30px]', 'h-[34px]', 'min-h-8']) expect([h, css.includes(cls(h))]).toEqual([h, true])
    const pads: Record<string, [string, string]> = { sm: ['py-1', '2'], md: ['py-1.5', '3'] }
    for (const [size, [py, spacing]] of Object.entries(pads)) {
      expect([size, new RegExp(`${size}: '[^']*\\b${py.replace('.', '\\.')}'`).test(button)]).toEqual([size, true])
      expect(body(`[data-k2-button="${size}"]`)).toContain(`--k2-match-h: calc(1lh + var(--spacing) * ${spacing} + 2px)`)
      expect(body(`[data-k2-button="${size}"]${cls('min-h-8')}`)).toContain(`max(calc(1lh + var(--spacing) * ${spacing} + 2px), calc(var(--spacing) * 8))`)
    }
  })
})
