// @vitest-environment jsdom
//
// The Corners dial (Settings → Themes, Glass): one knob, radius.base, that
// moves every corner live. Like Frost, a dial writes its token inline on
// <html> only once the user has set it; until then (and after Reset) the
// token file's value shows through, so an edit to tokens.json shows at once.

import React from 'react'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (pick: (s: { updateStyleSettings: () => Promise<void>; openSettings: () => void }) => unknown) =>
    pick({ updateStyleSettings: async () => undefined, openSettings: () => {} }),
}))

import { useStyleStore } from '@/stores/style'
import { STYLES, getStyle } from '@/styles.generated'
import { STYLES_MANIFEST, StylesSection } from './StylesSection'

const repo = join(__dirname, '..', '..', '..', '..', '..')
const html = document.documentElement
const inline = (name: string): string => html.style.getPropertyValue(name)

beforeEach(() => {
  localStorage.clear()
  for (const s of STYLES) for (const d of s.dials) html.style.removeProperty(d.token)
})
afterEach(() => cleanup())

const useGlass = (): void => useStyleStore.getState().applyStyle({ styleId: 'glass', paletteId: 'obsidian', schemeMode: 'dark' })

describe('the Corners dial', () => {
  it("guard: Glass's manifest has Corners on radius.base, 0 to 28, its default the token's value", () => {
    const corners = getStyle('glass')!.dials.find((d) => d.id === 'corners')
    expect(corners).toEqual({ id: 'corners', label: 'Corners', token: '--radius-base', min: 0, max: 28, step: 1, unit: 'px', default: 16 })
    expect(getStyle('terminal')!.dials.find((d) => d.id === 'corners')).toBeUndefined()
  })

  it("guard: every dial's default is its token's value, so the readout and Reset agree with the token file", () => {
    for (const s of STYLES) {
      const tokens = JSON.parse(readFileSync(join(repo, 'styles', s.id, 'tokens.json'), 'utf8')) as Record<string, Record<string, { $value: string | number }>>
      for (const d of s.dials) {
        const name = d.token.replace(/^--/, '')
        const group = Object.keys(tokens).find((g) => name.startsWith(`${g}-`) && tokens[g][name.slice(g.length + 1)] !== undefined)
        expect([s.id, d.id, group !== undefined]).toEqual([s.id, d.id, true])
        expect([s.id, d.id, String(tokens[group!][name.slice(group!.length + 1)].$value)]).toEqual([s.id, d.id, `${d.default}${d.unit ?? ''}`])
      }
    }
  })

  it('guard: with nothing saved, the store stamps no dial, so the token shows through; a saved value is stamped', () => {
    useGlass()
    expect([inline('--radius-base'), inline('--material-blur')]).toEqual(['', ''])
    localStorage.setItem('k2.dial.glass.corners', '8')
    useStyleStore.getState().applyStyle({})
    expect(inline('--radius-base')).toBe('8px')
    // Switching style clears it: Terminal has no Corners.
    useStyleStore.getState().applyStyle({ styleId: 'terminal', paletteId: 'charcoal' })
    expect(inline('--radius-base')).toBe('')
  })

  it('guard: the dial writes the base live and saves it; Reset takes the inline value away', () => {
    useGlass()
    render(<StylesSection />)
    const row = document.querySelector('[data-settings-id="styles.corners"]') as HTMLElement
    expect(row).not.toBeNull()
    expect(row.textContent).toContain('How round corners are. 0 is square; round buttons, switches and profile pictures stay round.')
    const slider = screen.getByRole('slider', { name: 'Corners' }) as HTMLInputElement
    expect([slider.min, slider.max, slider.value]).toEqual(['0', '28', '16'])
    const reset = screen.getByRole('button', { name: 'Reset Corners' }) as HTMLButtonElement
    expect(reset.disabled).toBe(true)
    fireEvent.change(slider, { target: { value: '8' } })
    expect([inline('--radius-base'), localStorage.getItem('k2.dial.glass.corners')]).toEqual(['8px', '8'])
    expect(row.textContent).toContain('8px')
    expect(reset.disabled).toBe(false)
    fireEvent.click(reset)
    expect([inline('--radius-base'), localStorage.getItem('k2.dial.glass.corners')]).toEqual(['', null])
    expect(row.textContent).toContain('16px')
  })

  it('guard: Frost resets the same way: no inline value left behind', () => {
    useGlass()
    render(<StylesSection />)
    fireEvent.change(screen.getByRole('slider', { name: 'Frost' }), { target: { value: '5' } })
    expect(inline('--material-blur')).toBe('5px')
    fireEvent.click(screen.getByRole('button', { name: 'Reset Frost' }))
    expect(inline('--material-blur')).toBe('')
  })

  it('guard: search finds Corners, and Terminal shows no Corners row', () => {
    const entry = STYLES_MANIFEST.find((e) => e.id === 'styles.corners')
    expect(entry?.label).toBe('Corners')
    expect(entry?.keywords).toEqual(expect.arrayContaining(['corners', 'radius', 'round']))
    useStyleStore.getState().applyStyle({ styleId: 'terminal', paletteId: 'charcoal', schemeMode: 'dark' })
    render(<StylesSection />)
    expect(document.querySelector('[data-settings-id="styles.corners"]')).toBeNull()
  })
})
