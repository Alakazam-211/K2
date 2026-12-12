// A drawer's unpicked tab labels in light Glass (Veil): the secondary text,
// which clears 4.5:1 on the strip and on the tab's hover wash.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const repo = join(__dirname, '..', '..', '..', '..')
const css = readFileSync(join(repo, 'src/renderer/globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
const veil = JSON.parse(readFileSync(join(repo, 'styles/glass/palettes/veil.json'), 'utf8')).color as Record<string, { $value: string }>
type Rgb = [number, number, number]
const rgb = (v: string): Rgb => [1, 3, 5].map((i) => parseInt(v.slice(i, i + 2), 16)) as Rgb
const lum = (c: Rgb): number => {
  const [r, g, b] = c.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}
const contrast = (a: Rgb, b: Rgb): number => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05)

describe('a drawer’s unpicked tabs in light Glass', () => {
  it('guard: they take the secondary text', () => {
    const sel = 'html[data-style="glass"][data-palette="veil"] [data-drawer-tab]:not([data-selected]):not([data-zen-root] *) {'
    const at = css.indexOf(sel)
    expect(at).toBeGreaterThanOrEqual(0)
    expect(css.slice(at, css.indexOf('}', at))).toContain('color: var(--color-text-secondary)')
  })

  it('guard: which reads at 4.5:1 on the hover wash (#f0f0f0) and on white', () => {
    const ink = rgb(veil['text-secondary'].$value)
    for (const ground of ['#f0f0f0', '#ffffff']) expect(contrast(ink, rgb(ground))).toBeGreaterThanOrEqual(4.5)
  })
})
