// @vitest-environment jsdom
//
// Corner shape (Settings → Themes, Glass): Round | Squircle, next to the
// Corners dial. It is a style "choice", declared in the style's manifest like
// a dial: each option names the tokens it stamps inline on <html>. Only a
// saved, non-default option is stamped, so with nothing saved (or the default
// saved) the token file shows through. The row shows only where the engine
// supports the choice's `requires` condition.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (pick: (s: { updateStyleSettings: () => Promise<void>; openSettings: () => void }) => unknown) =>
    pick({ updateStyleSettings: async () => undefined, openSettings: () => {} }),
}))

import { SQUIRCLE_FALLBACK_READY } from '@/lib/squircle-mode'
import { useStyleStore } from '@/stores/style'
import { STYLES, getStyle } from '@/styles.generated'
import { STYLES_MANIFEST, StylesSection } from './StylesSection'

const html = document.documentElement
const inline = (name: string): string => html.style.getPropertyValue(name)
const KEY = 'k2.choice.glass.corner-shape'
const ROUND_TOKENS = {
  '--corner-shape-box': 'round',
  '--corner-shape-control': 'round',
  '--corner-shape-avatar': 'round',
  '--corner-comp-squircle': '1',
}
const ROUND_NAMES = Object.keys(ROUND_TOKENS)

/** Every inline custom property on <html> whose name a choice could own. */
const inlineCornerTokens = (): Record<string, string> => {
  const out: Record<string, string> = {}
  for (let i = 0; i < html.style.length; i++) {
    const name = html.style.item(i)
    if (name.startsWith('--corner')) out[name] = html.style.getPropertyValue(name).trim()
  }
  return out
}

/** The engine's answer for the choice's whole condition. */
const supportsCornerShape = (yes: boolean): void => {
  vi.stubGlobal('CSS', { supports: (cond: string, value?: string) => (value === undefined ? yes && /corner-shape/.test(cond) : false) })
}

beforeEach(() => {
  localStorage.clear()
  for (const name of ROUND_NAMES) html.style.removeProperty(name)
  for (const s of STYLES) for (const d of s.dials) html.style.removeProperty(d.token)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const useGlass = (): void => useStyleStore.getState().applyStyle({ styleId: 'glass', paletteId: 'obsidian', schemeMode: 'dark' })
const useTerminal = (): void => useStyleStore.getState().applyStyle({ styleId: 'terminal', paletteId: 'charcoal', schemeMode: 'dark' })

describe('the Corner shape choice: manifest', () => {
  it('guard: Glass declares corner-shape, Round then Squircle, default Squircle, gated on corner-shape support', () => {
    const choice = getStyle('glass')!.choices.find((c) => c.id === 'corner-shape')
    expect(choice).toBeDefined()
    expect(choice!.label).toBe('Corner shape')
    expect(choice!.default).toBe('squircle')
    // Native corner-shape, or the mask fallback (the row waits for the fallback to draw).
    expect(choice!.requires).toBe('(corner-shape: superellipse(2)) or (-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px)')
    expect(choice!.options.map((o) => [o.id, o.label])).toEqual([
      ['round', 'Round'],
      ['squircle', 'Squircle'],
    ])
    expect(choice!.options[0].tokens).toEqual(ROUND_TOKENS)
    expect(choice!.options[1].tokens ?? {}).toEqual({})
  })

  it('guard: Terminal declares no choices, and every style carries a choices list', () => {
    expect(getStyle('terminal')!.choices).toEqual([])
    for (const s of STYLES) expect([s.id, Array.isArray(s.choices)]).toEqual([s.id, true])
  })
})

describe('the Corner shape choice: the store', () => {
  it('guard: a saved Round stamps exactly the four tokens on <html>', () => {
    useGlass()
    localStorage.setItem(KEY, 'round')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
  })

  it('guard: Squircle saved, nothing saved, or an unknown value stamps none of them', () => {
    useGlass()
    expect(inlineCornerTokens()).toEqual({})
    for (const raw of ['squircle', 'blob', '', ' ROUND ']) {
      localStorage.setItem(KEY, raw)
      useStyleStore.getState().applyStyle({})
      expect([raw, inlineCornerTokens()]).toEqual([raw, {}])
    }
  })

  it('guard: switching to Terminal clears them, and back to Glass stamps them again', () => {
    useGlass()
    localStorage.setItem(KEY, 'round')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
    useTerminal()
    expect(inlineCornerTokens()).toEqual({})
    useGlass()
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
  })

  it('guard: a storage failure leaves the default', () => {
    useGlass()
    localStorage.setItem(KEY, 'round')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
    const spy = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('storage off')
    })
    try {
      useStyleStore.getState().applyStyle({})
      expect(inlineCornerTokens()).toEqual({})
    } finally {
      spy.mockRestore()
    }
  })

  it('guard: Reset to defaults clears the saved choice and its tokens', () => {
    useGlass()
    localStorage.setItem(KEY, 'round')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
    useStyleStore.getState().resetToDefaults()
    expect(localStorage.getItem(KEY)).toBeNull()
    expect(inlineCornerTokens()).toEqual({})
  })
})

describe('the Corner shape row', () => {
  it('guard: in Glass, where corner-shape is supported, the row sits directly above Corners', () => {
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    const row = document.querySelector('[data-settings-id="styles.corner-shape"]') as HTMLElement
    expect(row).not.toBeNull()
    expect(row.textContent).toContain('Corner shape')
    expect(row.textContent).toContain('Squircle corners curve smoothly into the sides. Round corners are plain arcs.')
    expect(row.textContent).toContain('Saved for Glass on this computer.')
    const ids = Array.from(document.querySelectorAll('[data-settings-id]'), (el) => el.getAttribute('data-settings-id'))
    expect(ids.indexOf('styles.corners') - ids.indexOf('styles.corner-shape')).toBe(1)
    const group = screen.getByRole('radiogroup', { name: 'Corner shape' })
    const radios = Array.from(group.querySelectorAll('[role="radio"]'), (el) => [el.textContent, el.getAttribute('aria-checked')])
    expect(radios).toEqual([
      ['Round', 'false'],
      ['Squircle', 'true'],
    ])
  })

  it('guard: picking Round applies it live and saves it; Squircle takes the tokens away', () => {
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    fireEvent.click(screen.getByRole('radio', { name: 'Round' }))
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
    expect(localStorage.getItem(KEY)).toBe('round')
    expect(screen.getByRole('radio', { name: 'Round' }).getAttribute('aria-checked')).toBe('true')
    fireEvent.click(screen.getByRole('radio', { name: 'Squircle' }))
    expect(inlineCornerTokens()).toEqual({})
    expect(localStorage.getItem(KEY)).toBe('squircle')
    expect(screen.getByRole('radio', { name: 'Squircle' }).getAttribute('aria-checked')).toBe('true')
  })

  it('guard: a save that fails still applies, and the row says it was not saved', () => {
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('storage full')
    })
    try {
      fireEvent.click(screen.getByRole('radio', { name: 'Round' }))
    } finally {
      spy.mockRestore()
    }
    expect(inlineCornerTokens()).toEqual(ROUND_TOKENS)
    const row = document.querySelector('[data-settings-id="styles.corner-shape"]') as HTMLElement
    expect(row.querySelector('[role="alert"]')?.textContent ?? '').toMatch(/couldn't save it on this computer/)
  })

  it('guard: hidden where corner-shape is not supported, and hidden in Terminal', () => {
    supportsCornerShape(false)
    useGlass()
    render(<StylesSection />)
    expect(document.querySelector('[data-settings-id="styles.corner-shape"]')).toBeNull()
    expect(document.querySelector('[data-settings-id="styles.corners"]')).not.toBeNull()
    cleanup()
    supportsCornerShape(true)
    useTerminal()
    render(<StylesSection />)
    expect(document.querySelector('[data-settings-id="styles.corner-shape"]')).toBeNull()
  })

  it('guard: in WebKit, shown exactly while the matched corners are switched on', () => {
    vi.stubGlobal('CSS', { supports: (cond: string, value?: string) => value === undefined && /^-webkit-mask-box-image:/.test(cond) })
    useGlass()
    render(<StylesSection />)
    expect(document.querySelector('[data-settings-id="styles.corner-shape"]') !== null).toBe(SQUIRCLE_FALLBACK_READY)
    expect(document.querySelector('[data-settings-id="styles.corners"]')).not.toBeNull()
  })

  it('guard: search finds Corner shape, and Reset to defaults names it', () => {
    const entry = STYLES_MANIFEST.find((e) => e.id === 'styles.corner-shape')
    expect(entry).toEqual({
      id: 'styles.corner-shape',
      section: 'styles',
      label: 'Corner shape',
      description: 'Round or Squircle corners in Glass',
      keywords: ['corner', 'corners', 'shape', 'squircle', 'round', 'rounded', 'superellipse', 'continuous', 'smooth', 'glass'],
    })
    const reset = STYLES_MANIFEST.find((e) => e.id === 'styles.reset-defaults')
    expect(reset?.description).toMatch(/Frost, Corners, Corner shape and text weight/)
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    const resetRow = document.querySelector('[data-settings-id="styles.reset-defaults"]') as HTMLElement
    expect(resetRow.textContent).toMatch(/Frost, Corners, Corner shape and text weight/)
  })
})
