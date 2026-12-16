// Light Glass (Veil): the top bar's buttons hover with the list rows' wash, which shows on the bar (1.24:1), not the
// elevated fill (#f7f7f8 on #fafafa, about 1.03:1). Only on Veil's bar: the server picker keeps its frost pill's own
// hover, Gardens keep theirs, and every other look keeps the elevated fill.
import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..')
const css = readFileSync(join(repo, 'src/renderer/globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const HOVER_CLASS = '.hover\\:bg-\\[var\\(--color-bg-elevated\\)\\]'
const ENABLED_HOVER_CLASS = '.enabled\\:hover\\:bg-\\[var\\(--color-bg-elevated\\)\\]'

/** Every rule (selector, body) whose selector names the top bar's elevated hover. */
const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
  .map((m) => ({ selector: m[1].trim(), body: m[2] }))
  .filter((r) => r.selector.includes('[data-chrome="bar"]') && r.selector.includes(HOVER_CLASS))

describe('Veil top-bar hover', () => {
  it('guard: in Veil a top-bar button’s hover reads --color-row-hover, on the bar only', () => {
    expect(rules).toHaveLength(1)
    const [r] = rules
    expect(r.selector.startsWith('html[data-style="glass"][data-palette="veil"] [data-chrome="bar"]')).toBe(true)
    // Both forms the buttons use: the icons, Usage and the avatar (hover:) and the page tabs (enabled:hover:).
    expect(r.selector).toContain(HOVER_CLASS)
    expect(r.selector).toContain(ENABLED_HOVER_CLASS)
    expect(r.selector).toMatch(/:hover:not\(:disabled\)$/)
    expect(r.body.trim()).toBe('background-color: var(--color-row-hover);')
  })

  it('guard: the server picker and Gardens keep their own hover', () => {
    const [r] = rules
    const not = /:not\(([^()]*(?:\([^()]*\)[^()]*)*)\)/.exec(r.selector.slice(r.selector.indexOf(ENABLED_HOVER_CLASS)))?.[1] ?? ''
    expect(not.split(',').map((s) => s.trim())).toEqual(['[data-nav-picker]', '[data-zen-root] *'])
  })

  it('guard: no other look, Dark Glass or Terminal, is given the wash', () => {
    for (const r of rules) expect(r.selector).toContain('[data-palette="veil"]')
    expect(css.match(/var\(--color-row-hover\)/g)?.length ?? 0).toBeGreaterThan(0)
    expect(css).not.toMatch(/\[data-style="terminal"\][^{]*\[data-chrome="bar"\][^{]*hover\\:bg-/)
  })
})
