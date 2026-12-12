// The matched corner (lib/squircle-match.test.ts) on the one-line controls that
// sit beside a Button: text fields, tags, segmented controls and the name in
// Thread view's header. Each takes the share of half its own height, worked out
// from its line, padding and edge. These hold the CSS to the components' own
// classes and numbers; squircle-match-fields.wktest.ts measures the result.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const read = (p: string): string => readFileSync(join(__dirname, '..', '..', '..', p), 'utf8')
const css = read('src/renderer/corners-squircle-match.css').replace(/\/\*[\s\S]*?\*\//g, ' ')
const FORMULA = 'calc(var(--corner-match) * var(--k2-match-h) / 2)'

type Rule = { selector: string; body: string; lh: boolean }
/** Every rule, and whether it sits in an @supports (height: 1lh) block. */
const rules: Rule[] = []
{
  let lh = false
  for (const m of css.matchAll(/([^{}]*)([{}])/g)) {
    const text = m[1].trim().replace(/\s+/g, ' ')
    if (m[2] === '{') {
      if (text.startsWith('@supports')) lh = text.includes('1lh')
      else rules.push({ selector: text, body: '', lh })
    } else if (text) rules[rules.length - 1].body = text
    else lh = false
  }
}
const having = (needle: string): Rule[] => rules.filter((r) => r.selector.includes(needle))
const bodies = (needle: string): string => having(needle).map((r) => r.body).join(' ; ')

describe('merged glass joins with round ends', () => {
  it('guard: every piece says its joining end is fully round, at any Corners, and the engines read it', () => {
    const own = rules.filter((r) => r.body.includes('--k2-join-radius') && !r.selector.startsWith('@property'))
    expect(own.map((r) => r.body)).toEqual(['--k2-join-radius: 999px;'])
    for (const piece of ['[data-top-bar-cluster]', 'button[data-nav-picker]', '[data-nav-group]', '[data-nav-people]', '[data-k2-float]']) expect(own[0].selector).toContain(piece)
    expect(own[0].selector.startsWith('html[data-style="glass"][data-squircle="fallback"][data-squircle-ready] ')).toBe(true)
    // Not inherited: a control inside a piece has no join. A length: the engines read px.
    expect(css).toContain('@property --k2-join-radius { syntax: "<length>"; inherits: false; initial-value: 0px; }')
    expect(read('src/renderer/components/ui/merged-glass-engine.ts')).toContain("px(getComputedStyle(el).getPropertyValue('--k2-join-radius'))")
  })
})

describe('one-line controls take the matched corner of their own height', () => {
  it('guard: a one-line field, by its padding class, never more than the field role', () => {
    const input = read('src/renderer/components/ui/Input.tsx')
    expect(input).toMatch(/'k2-focus no-drag border /)
    expect(input).toMatch(/'type-control px-2 py-1 outline-none'/)
    const heights: Record<string, string> = { 'py-0': '1lh + 2px', 'py-0.5': '1lh + var(--spacing) + 2px', 'py-1': '1lh + var(--spacing) * 2 + 2px', 'py-1.5': '1lh + var(--spacing) * 3 + 2px', 'py-2': '1lh + var(--spacing) * 4 + 2px' }
    for (const [pad, h] of Object.entries(heights)) {
      // .py-1, and not .py-1\.5.
      const token = `.${pad.replace('.', '\\.')}`
      const own = rules.filter((r) => r.selector.includes(' input:not(') && r.selector.split(token).slice(1).some((rest) => !/^[\\\w-]/.test(rest)))
      expect([pad, own.some((r) => r.body.includes(`--k2-match-h: calc(${h})`))]).toEqual([pad, true])
      expect([pad, own.some((r) => r.body.includes(`border-radius: min(var(--radius-field), ${FORMULA})`))]).toEqual([pad, true])
    }
    // A multi-line field has a role of its own, a search field its height.
    expect(css).not.toContain('textarea')
    for (const r of having(' input:not(')) expect(r.selector).toContain('[data-k2-search]')
  })

  it('guard: a segmented control, track, thumb and segments, from its segments\' line', () => {
    const globals = read('src/renderer/globals.css')
    const glass = read('styles/glass/overrides.css')
    // The numbers the corner is worked out from.
    expect(globals).toMatch(/\.k2-segment \{[^}]*font-size: var\(--type-sm\);/)
    expect(glass).toMatch(/\.k2-segmented\[data-material="frost"\][^{]*\{\s*padding: 3px;\s*border: 1px solid/)
    expect(glass).toMatch(/\.k2-segment-thumb:not[^{]*\{\s*top: 3px;\s*bottom: 3px;/)
    expect(glass).toMatch(/\.k2-segment:not[^{]*\{\s*padding: 2px 12px;/)
    expect(read('src/renderer/components/Editor/editorCss.ts')).toContain('.ed-tab .ed-modes .k2-segment { font-size: 12.5px; }')
    expect(bodies('.k2-segmented')).toContain('--k2-match-h: calc(1lh + 12px)')
    expect(bodies('.k2-segmented')).toContain('font-size: var(--type-sm)')
    expect(bodies('.ed-modes.k2-segmented')).toContain('font-size: 12.5px')
    for (const n of ['.k2-segment,', '.k2-segment-thumb']) expect([n, bodies(n).includes('--k2-match-h: calc(1lh + 4px)')]).toEqual([n, true])
    for (const n of ['.k2-segmented', '.k2-segment:not(', '.k2-segment-thumb:not(']) expect([n, bodies(n).includes(`border-radius: ${FORMULA}`)]).toEqual([n, true])
  })

  it('guard: a tag, from its tight line', () => {
    expect(read('src/renderer/globals.css')).toMatch(/\.k2-tag \{[^}]*padding: 1px 5px;\s*border: 1px solid[^}]*line-height: 1\.2;/)
    expect(bodies('.k2-tag')).toContain('--k2-match-h: calc(1lh + 4px)')
    expect(bodies('.k2-tag')).toContain(`border-radius: ${FORMULA}`)
  })

  it('guard: nothing measured in lines applies where lh does not work', () => {
    expect(rules.filter((r) => /\dlh\b/.test(r.body)).length).toBeGreaterThan(7)
    for (const r of rules) if (/\dlh\b/.test(r.body)) expect([r.selector.slice(60, 160), r.lh]).toEqual([r.selector.slice(60, 160), true])
    for (const n of ['.k2-segment', '.k2-tag']) for (const r of having(n)) expect([n, r.lh]).toEqual([n, true])
  })

  it("guard: the name in Thread view's header, on one line and with its server's line", () => {
    const identity = read('src/renderer/components/SessionView/ThreadViewIdentity.tsx')
    expect(identity).toContain("style={{ fontSize: 'var(--type-lg)', lineHeight: 1.2 }}")
    expect(identity).toContain("style={{ fontSize: 'var(--type-xs)', lineHeight: 1.2 }}")
    expect(read('src/renderer/globals.css')).toContain('[data-k2-float="name"] { flex-shrink: 1; height: auto; padding: 11px 14px 6px;')
    const name = having('[data-thread-view-identity]:not([data-compact]) > [data-k2-float="name"]')
    expect(name.map((r) => r.body).join(' ; ')).toContain(`border-radius: ${FORMULA}`)
    expect(name.filter((r) => !r.selector.includes('span + span')).map((r) => r.body).join(' ; ')).toContain('--k2-match-h: calc(var(--type-lg) * 1.2 + 18px)')
    expect(name.filter((r) => r.selector.includes(':has(> span + span)')).map((r) => r.body).join(' ; ')).toContain('--k2-match-h: calc((var(--type-lg) + var(--type-xs)) * 1.2 + 18px)')
    // The merged glass takes each object's corner from its computed style.
    expect(read('src/renderer/components/ui/merged-glass-engine.ts')).toContain('px(getComputedStyle(el).borderTopLeftRadius)')
  })
})
