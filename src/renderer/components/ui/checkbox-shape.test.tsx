// A checkbox is never a circle: a circle is a radio button, where you pick one
// of several. Glass draws it as a small box with soft corners, a share of the
// Corners setting; a radio stays a circle at every setting.
import { readFileSync, readdirSync } from 'node:fs'
import { join, relative } from 'node:path'
import { describe, expect, it } from 'vitest'
import { getStyle } from '@/styles.generated'
import { SQUIRCLE_TOKENS, readNativeRules } from '@/test-utils/squircle-pick'

const repo = join(__dirname, '..', '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
/** The box's side, px. */
const BOX = Number(/"check":\s*\{\s*"\$value":\s*"(\d+)px"/.exec(readFileSync(join(repo, 'styles/glass/tokens.json'), 'utf8'))![1])
/** The radius a sheet gives a rule, worked out for a base and corner.comp. */
const radius = (css: string, selector: string, base: number, comp = 1): number => {
  const at = css.indexOf(selector)
  if (at < 0) throw new Error(`no rule ${selector}`)
  const value = /border-radius:\s*([^;]+);/.exec(css.slice(at, css.indexOf('}', at)))?.[1] ?? ''
  const sum = value.replace(/calc/g, '').replace(/min\(/g, 'Math.min(').replace(/var\(--radius-base\)/g, String(base)).replace(/var\(--corner-comp\)/g, String(comp)).replace(/var\(--control-check\)/g, String(BOX))
  if (!/^[\d\s.,()*+-]+$/.test(sum.replace(/Math\.min/g, ''))) throw new Error(`can't work out ${value}`)
  return Number(new Function(`return ${sum}`)())
}
const glass = read('styles/glass/overrides.css')
const native = readNativeRules(read('src/renderer/corners-squircle.css'))
const corners = getStyle('glass')!.dials.find((d) => d.token === '--radius-base')!

describe('the checkbox', () => {
  it('guard: Round draws it as a soft square, square at 0 and never a circle', () => {
    const at = (base: number): number => radius(glass, '[data-style="glass"] .k2-checkbox:not([data-zen-root] *)', base)
    expect([at(0), at(16), at(corners.max)]).toEqual([0, 4, 5])
    expect(at(corners.max)).toBeLessThan(BOX / 2 - 2)
  })

  it('guard: where the engine draws squircles, Round is the same, and Squircle keeps the whole control’s radius', () => {
    for (const base of [0, 16, corners.max]) {
      const at = (comp: number): number => radius(native, 'html[data-style="glass"] .k2-checkbox:not([data-zen-root] *)', base, comp)
      const round = radius(glass, '[data-style="glass"] .k2-checkbox:not([data-zen-root] *)', base)
      // A control is never rounder than half its box, so from there on the two read the same.
      const full = Math.min(at(Number(SQUIRCLE_TOKENS['--corner-comp-squircle'])), BOX / 2)
      expect([base, at(1), full]).toEqual([base, round, Math.min(base, BOX / 2)])
    }
  })

  it('guard: a radio button takes no radius here, so it stays a circle', () => {
    expect(glass).not.toMatch(/\.k2-radio[^{]*\{[^}]*border-radius/)
    expect(read('src/renderer/globals.css')).toMatch(/\.k2-radio \{[^}]*border-radius: var\(--radius-pill\);/)
  })

  it('guard: every checkbox in the app is the shared one', () => {
    const own: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const p = join(dir, e.name)
        if (e.isDirectory()) {
          // A Garden draws its own controls.
          if (!/^(node_modules|public|zen-lib|vendor|Zen)$/.test(e.name)) walk(p)
        } else if (e.name.endsWith('.tsx') && !e.name.includes('.test.')) {
          for (const m of readFileSync(p, 'utf8').matchAll(/<input\b[^>]*type="checkbox"[^>]*>/g)) if (!/k2-checkbox|CHECKBOX_CLASS/.test(m[0])) own.push(relative(repo, p))
        }
      }
    }
    walk(join(repo, 'src/renderer'))
    expect(own).toEqual([])
  })
})
