// @vitest-environment jsdom
//
// The colour well's shape. Its colour fills the whole control in the field
// shape (`k2-color-well`, the field radius), so Glass shows a pill of
// colour and Terminal a square one, never a square swatch inside a round
// bubble. jsdom draws no pseudo-elements, so the CSS and the two styles'
// field radius are read from their files.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

vi.mock('./person-color-api', () => ({
  fetchPersonColor: vi.fn(async () => ({ palette: [], person: 'sam', color: '#00f900', chosen: '#00f900', colors: {} })),
  setPersonColor: vi.fn(),
}))

import { cleanup, render, screen } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'
import { PersonColorPicker } from './PersonColorPicker'

const dir = dirname(fileURLToPath(import.meta.url))
const css = readFileSync(join(dir, '../../globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const fieldRadius = (style: string): number => {
  const tokens = JSON.parse(readFileSync(join(dir, `../../../../styles/${style}/tokens.json`), 'utf8')) as {
    radius: { base: { $value: string }; field: { $value: string } }
  }
  // The field role is calc(var(--radius-base) * factor), or a literal.
  const m = /^calc\(var\(--radius-base\) \* ([\d.]+)\)$/.exec(tokens.radius.field.$value)
  return m ? parseFloat(tokens.radius.base.$value) * Number(m[1]) : parseFloat(tokens.radius.field.$value)
}
const rule = (selector: string): string => {
  const at = css.indexOf(`${selector} {`)
  expect(at, selector).toBeGreaterThanOrEqual(0)
  return css.slice(at, css.indexOf('}', at))
}

afterEach(cleanup)

describe('the colour well', () => {
  it('is a k2-color-well in the field shape, clipped, so its colour fills the control', async () => {
    render(<PersonColorPicker scope={{ id: 'primary' } as unknown as ServerScope} />)
    const well = await screen.findByTestId('person-color-well')
    const classes = well.className.split(/\s+/)
    expect(classes).toContain('k2-color-well')
    expect(classes).toContain('rounded-[var(--radius-field)]')
    expect(classes).toContain('overflow-hidden')
  })

  it('the swatch has no padding or radius of its own: it takes the control’s shape', () => {
    const wrapper = rule('.k2-color-well::-webkit-color-swatch-wrapper')
    expect(wrapper).toMatch(/padding:\s*0/)
    expect(wrapper).toMatch(/border-radius:\s*inherit/)
    const swatch = rule('.k2-color-well::-webkit-color-swatch')
    expect(swatch).toMatch(/border:\s*none/)
    expect(swatch).toMatch(/border-radius:\s*inherit/)
  })

  it('guard: in Glass the colour takes the well’s curve, so no gap shows inside its corners', () => {
    const squircle = readFileSync(join(dir, '../../corners-squircle.css'), 'utf8')
    for (const part of ['color-swatch-wrapper,', 'color-swatch {\n    corner-shape: var(--corner-shape-control);']) {
      expect(squircle).toMatch(/:where\(\.k2-color-well\)/)
      expect(squircle).toContain(`::-webkit-${part}`)
    }
  })

  it('so Glass draws a pill (the field radius is at least half the 24px well) and Terminal a square', () => {
    expect(fieldRadius('glass')).toBeGreaterThanOrEqual(12)
    expect(fieldRadius('terminal')).toBe(0)
  })
})
