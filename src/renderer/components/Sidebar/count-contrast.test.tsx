// @vitest-environment jsdom
// Two small counts a new person meets on the first screens, measured in the
// four shipped looks: the number beside Active in the nav, and the work bar's
// counts over the message box (files read, searches, files edited). Colours
// come from the palettes, the mixes from the component's own CSS.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { NavCountTag } from './NavSection'
import { PickerTriggerLabel } from './picker-label'

afterEach(cleanup)

const repo = join(__dirname, '..', '..', '..', '..')
const ZEN_DRAWER_CSS = readFileSync(join(repo, 'src/renderer/components/Zen/widgets/zen-activity-drawer.css'), 'utf8')
type Rgb = [number, number, number]

const LOOKS = [
  ['terminal', 'charcoal', 'dark'],
  ['terminal', 'paper', 'light'],
  ['glass', 'obsidian', 'dark'],
  ['glass', 'veil', 'light'],
] as const

function colour(style: string, palette: string, name: string): string {
  const json = JSON.parse(readFileSync(join(repo, 'styles', style, 'palettes', `${palette}.json`), 'utf8'))
  return json.color[name].$value as string
}
function rgb(value: string): Rgb {
  const m = /^#([0-9a-f]{6})$/i.exec(value)
  if (!m) throw new Error(`not a #rrggbb colour: ${value}`)
  return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as Rgb
}
const mix = (a: Rgb, b: Rgb, share: number): Rgb => a.map((v, i) => v * share + b[i] * (1 - share)) as Rgb
function luminance(c: Rgb): number {
  const [r, g, b] = c.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}
function contrast(a: Rgb, b: Rgb): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (hi + 0.05) / (lo + 0.05)
}
const found = (re: RegExp): string => {
  const m = re.exec(ZEN_DRAWER_CSS)
  if (!m) throw new Error(`no rule for ${re}`)
  return m[1]
}

describe('the nav’s count tag', () => {
  const classes = (el: Element | null): string[] => [...(el?.classList ?? [])]

  it.each(LOOKS)('guard: its number reads at 4.5:1 on its own wash (%s %s)', (style, palette) => {
    const tag = classes(render(<NavCountTag count={3} />).container.querySelector('[data-nav-count-tag]'))
    expect(tag).toEqual(expect.arrayContaining(['text-[var(--color-text-secondary)]', 'bg-white/[0.06]']))
    const wash = mix([255, 255, 255], rgb(colour(style, palette, 'bg-surface')), 0.06)
    expect(contrast(rgb(colour(style, palette, 'text-secondary')), wash)).toBeGreaterThanOrEqual(4.5)
  })

  it('guard: the picker’s count is drawn the same', () => {
    const count = classes(render(<PickerTriggerLabel name="Work" count={3} />).container.querySelector('[data-picker-count]'))
    expect(count).toEqual(expect.arrayContaining(['text-[var(--color-text-secondary)]', 'bg-white/[0.06]']))
  })
})

describe('the work bar’s counts', () => {
  const fill = Number(found(/\.zen-drawer-tag \{[^}]*background: color-mix\(in srgb, var\(--zen-tag-hue\) (\d+)%, transparent\)/)) / 100
  const ink = {
    dark: Number(found(/\.zen-drawer-tag \{[^}]*[^-]color: color-mix\(in srgb, var\(--zen-tag-hue\) (\d+)%, var\(--zen-text\)\)/)) / 100,
    light: Number(found(/html\[data-scheme="light"\] \[data-k2-thread-zen\] \.zen-drawer-count \{ color: color-mix\(in srgb, var\(--zen-tag-hue\) (\d+)%, var\(--zen-text\)\)/)) / 100,
  }
  const fixed = ['read', 'search'].map((k) => [k, found(new RegExp(`\\.zen-drawer-tag-${k} \\{ --zen-tag-hue: (#[0-9a-f]{6})`))] as const)

  it.each(LOOKS)('guard: every count reads at 4.5:1 on its own tint (%s %s)', (style, palette, scheme) => {
    const surface = rgb(colour(style, palette, 'bg-surface'))
    const text = rgb(colour(style, palette, 'text-primary'))
    // Files edited takes the needs-you colour (the dark Terminal's is not a hex).
    const edit = colour(style, palette, 'status-needs-you')
    const hues = [...fixed, ...(edit.startsWith('#') ? [['edit', edit] as const] : [])]
    expect(hues.length).toBeGreaterThanOrEqual(scheme === 'light' ? 3 : 2)
    for (const [kind, hue] of hues) {
      const ratio = contrast(mix(rgb(hue), text, ink[scheme]), mix(rgb(hue), surface, fill))
      expect(ratio, `${kind} ${ratio.toFixed(2)}`).toBeGreaterThanOrEqual(4.5)
    }
  })
})
