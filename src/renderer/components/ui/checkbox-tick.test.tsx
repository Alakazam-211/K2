// @vitest-environment jsdom
// The checkbox tick (and every mark on a checked checkbox or radio) is the
// on-accent ink: dark on a light accent like Yellow, white on a dark one.
// It was a white SVG, which showed white on Yellow (Send feedback's "What may
// they attach?" list, Rosson 12-01).
import { readFileSync, readdirSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { Checkbox } from '@/components/ui'
import { onAccentFor } from '@/lib/style-accent'

const repo = join(__dirname, '..', '..', '..', '..')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const globals = strip(readFileSync(join(repo, 'src/renderer/globals.css'), 'utf8'))

/** The body of the rule whose selector is exactly `sel`. */
function rule(css: string, sel: string): string {
  const at = css.indexOf(`\n${sel} {`)
  expect(at, `no rule for ${sel}`).toBeGreaterThanOrEqual(0)
  return css.slice(at + 1, css.indexOf('}', at) + 1)
}

afterEach(() => {
  cleanup()
  document.head.innerHTML = ''
  document.documentElement.removeAttribute('style')
})

/** Render a checked Checkbox with the accent on <html>, as the style store
 *  writes it, and return its tick layers and the ink they resolve to. */
function renderTick(accent: string): { image: string; ink: string } {
  const style = document.createElement('style')
  style.textContent = rule(globals, '.k2-checkbox:checked')
  document.head.appendChild(style)
  document.documentElement.style.setProperty('--color-accent', accent)
  document.documentElement.style.setProperty('--color-on-accent', onAccentFor(accent))
  render(<Checkbox checked readOnly data-testid="box" />)
  const box = screen.getByTestId('box')
  const image = getComputedStyle(box).getPropertyValue('background-image')
  const ink = getComputedStyle(document.documentElement).getPropertyValue('--color-on-accent').trim()
  return { image, ink }
}

describe('Checkbox tick', () => {
  it('on the Yellow accent, the tick is the dark on-accent ink', () => {
    const { image, ink } = renderTick('#ffc700')
    expect(ink).toBe('#141414')
    expect(image.match(/var\(--color-on-accent\)/g)).toHaveLength(4)
    expect(image).not.toMatch(/white|#fff\b|#ffffff|url\(/i)
  })

  it('on a dark accent, the same variable gives white', () => {
    const { image, ink } = renderTick('#3b82f6')
    expect(ink).toBe('#ffffff')
    expect(image.match(/var\(--color-on-accent\)/g)).toHaveLength(4)
  })

  it('disabled (Always included) is the same ink, faded by opacity only', () => {
    const disabled = rule(globals, '.k2-radio:disabled,\n.k2-checkbox:disabled')
    expect(disabled).toContain('opacity: 0.45')
    expect(disabled).not.toMatch(/background|color:/)
  })
})

describe('No hard-coded white on a checked checkbox or radio', () => {
  const sheets = [
    'src/renderer/globals.css',
    'src/renderer/styles.generated.css',
    ...readdirSync(join(repo, 'styles'))
      .map((s) => `styles/${s}/overrides.css`)
      .filter((f) => existsSync(join(repo, f))),
  ]
  it.each(sheets)('%s', (file) => {
    const css = strip(readFileSync(join(repo, file), 'utf8'))
    const marks = [...css.matchAll(/([^{}]*)\{([^{}]*)\}/g)].filter(([, sel]) =>
      /\.k2-(checkbox|radio)[^,{]*:(checked|indeterminate)/.test(sel),
    )
    for (const [, sel, body] of marks) {
      expect(body, sel.trim()).not.toMatch(/\bwhite\b|#fff\b|#ffffff\b|text-white/i)
    }
  })
})
