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

import {
  HOLD_APPLE_NATIVE,
  SQUIRCLE_APPLE_CONDITION,
  SQUIRCLE_FALLBACK_CONDITION,
  SQUIRCLE_FALLBACK_READY,
  SQUIRCLE_NATIVE_CONDITION,
  forgetSquircleEngine,
} from '@/lib/squircle-mode'
import { useStyleStore } from '@/stores/style'
import { STYLES, getStyle } from '@/styles.generated'
import { CORNER_SHAPE_MANIFEST, STYLES_MANIFEST, StylesSection, cornerShapeShown } from './StylesSection'

const html = document.documentElement
const inline = (name: string): string => html.style.getPropertyValue(name)
const KEY = 'k2.choice.glass.corner-shape'
const SQUIRCLE_TOKENS = {
  '--corner-shape-box': 'superellipse(var(--corner-k))',
  '--corner-shape-control': 'superellipse(var(--corner-k))',
  '--corner-shape-avatar': 'superellipse(var(--corner-k))',
  '--corner-comp-squircle': '1.5',
}
const SQUIRCLE_NAMES = Object.keys(SQUIRCLE_TOKENS)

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
  // The store draws a pick only where the engine can.
  supportsCornerShape(true)
  for (const name of SQUIRCLE_NAMES) html.style.removeProperty(name)
  for (const s of STYLES) for (const d of s.dials) html.style.removeProperty(d.token)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const useGlass = (): void => useStyleStore.getState().applyStyle({ styleId: 'glass', paletteId: 'obsidian', schemeMode: 'dark' })
const useTerminal = (): void => useStyleStore.getState().applyStyle({ styleId: 'terminal', paletteId: 'charcoal', schemeMode: 'dark' })

describe('the Corner shape choice: manifest', () => {
  it('guard: Glass declares corner-shape, Round then Squircle, default Round, gated on the engine’s own corner-shape', () => {
    const choice = getStyle('glass')!.choices.find((c) => c.id === 'corner-shape')
    expect(choice).toBeDefined()
    expect(choice!.label).toBe('Corner shape')
    expect(choice!.default).toBe('round')
    expect(choice!.requires).toBe('(corner-shape: superellipse(2))')
    expect(choice!.options.map((o) => [o.id, o.label])).toEqual([
      ['round', 'Round'],
      ['squircle', 'Squircle'],
    ])
    expect(choice!.options[0].tokens ?? {}).toEqual({})
    expect(choice!.options[1].tokens).toEqual(SQUIRCLE_TOKENS)
  })

  it('guard: Terminal declares no choices, and every style carries a choices list', () => {
    expect(getStyle('terminal')!.choices).toEqual([])
    for (const s of STYLES) expect([s.id, Array.isArray(s.choices)]).toEqual([s.id, true])
  })
})

describe('the Corner shape choice: the store', () => {
  it('guard: a saved Squircle stamps exactly the four tokens on <html>', () => {
    useGlass()
    localStorage.setItem(KEY, 'squircle')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
  })

  it('guard: Round saved, nothing saved, or an unknown value stamps none of them', () => {
    useGlass()
    expect(inlineCornerTokens()).toEqual({})
    for (const raw of ['round', 'blob', '', ' SQUIRCLE ']) {
      localStorage.setItem(KEY, raw)
      useStyleStore.getState().applyStyle({})
      expect([raw, inlineCornerTokens()]).toEqual([raw, {}])
    }
  })

  it('guard: switching to Terminal clears them, and back to Glass stamps them again', () => {
    useGlass()
    localStorage.setItem(KEY, 'squircle')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
    useTerminal()
    expect(inlineCornerTokens()).toEqual({})
    useGlass()
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
  })

  it('guard: a storage failure leaves the default', () => {
    useGlass()
    localStorage.setItem(KEY, 'squircle')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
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
    localStorage.setItem(KEY, 'squircle')
    useStyleStore.getState().applyStyle({})
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
    useStyleStore.getState().resetToDefaults()
    expect(localStorage.getItem(KEY)).toBeNull()
    expect(inlineCornerTokens()).toEqual({})
  })
})

describe('every machine: nothing saved, Squircle saved, and Reset to defaults', () => {
  const MACHINES: [name: string, conditions: string[], drawsSquircle: boolean][] = [
    ['a Mac or Linux without corner-shape', [SQUIRCLE_FALLBACK_CONDITION, SQUIRCLE_APPLE_CONDITION], false],
    ['a Mac whose system has corner-shape, held', [SQUIRCLE_NATIVE_CONDITION, SQUIRCLE_FALLBACK_CONDITION, SQUIRCLE_APPLE_CONDITION], !HOLD_APPLE_NATIVE],
    ['Windows and the web', [SQUIRCLE_NATIVE_CONDITION, SQUIRCLE_FALLBACK_CONDITION], true],
  ]
  const on = (conditions: string[]): void => {
    vi.stubGlobal('CSS', { supports: (cond: string, value?: string) => value === undefined && conditions.includes(cond) })
    forgetSquircleEngine()
    useGlass()
  }
  /** What the page draws and shows. The matched corners and the large pictures' exact curve need
   *  data-squircle="fallback" and data-squircle-ready, both (squircle-match.test.ts, true-curve.test.tsx). */
  const now = () => {
    render(<StylesSection />)
    const row = document.querySelector('[data-settings-id="styles.corner-shape"]')
    const out = {
      row: row ? (row.querySelector('[role="radio"][aria-checked="true"]')?.textContent ?? '') : 'hidden',
      draws: Object.keys(inlineCornerTokens()).length > 0 ? 'Squircle' : 'Round',
      path: `${html.getAttribute('data-squircle')}${html.hasAttribute('data-squircle-ready') ? ' ready' : ''}`,
      saved: localStorage.getItem(KEY),
    }
    cleanup()
    return out
  }
  afterEach(() => forgetSquircleEngine())

  it('guard: the matched corners are switched off', () => {
    expect(SQUIRCLE_FALLBACK_READY).toBe(false)
  })

  it.each(MACHINES)('guard: %s', (_name, conditions, draws) => {
    const round = { row: draws ? 'Round' : 'hidden', draws: 'Round', path: 'off', saved: null }
    on(conditions)
    expect(now()).toEqual(round)
    localStorage.setItem(KEY, 'squircle')
    on(conditions)
    expect(now()).toEqual(draws ? { row: 'Squircle', draws: 'Squircle', path: 'native', saved: 'squircle' } : { ...round, saved: 'squircle' })
    useStyleStore.getState().resetToDefaults()
    expect(now()).toEqual(round)
  })

  it('guard: a Squircle saved on such a Mac comes back by itself once its system can draw it', () => {
    localStorage.setItem(KEY, 'squircle')
    on(MACHINES[0][1])
    expect(now()).toEqual({ row: 'hidden', draws: 'Round', path: 'off', saved: 'squircle' })
    on(MACHINES[2][1])
    expect(now()).toEqual({ row: 'Squircle', draws: 'Squircle', path: 'native', saved: 'squircle' })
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
      ['Round', 'true'],
      ['Squircle', 'false'],
    ])
  })

  it('guard: picking Squircle applies it live and saves it; Round takes the tokens away', () => {
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    fireEvent.click(screen.getByRole('radio', { name: 'Squircle' }))
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
    expect(localStorage.getItem(KEY)).toBe('squircle')
    expect(screen.getByRole('radio', { name: 'Squircle' }).getAttribute('aria-checked')).toBe('true')
    fireEvent.click(screen.getByRole('radio', { name: 'Round' }))
    expect(inlineCornerTokens()).toEqual({})
    expect(localStorage.getItem(KEY)).toBe('round')
    expect(screen.getByRole('radio', { name: 'Round' }).getAttribute('aria-checked')).toBe('true')
  })

  it('guard: a save that fails still applies, and the row says it was not saved', () => {
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('storage full')
    })
    try {
      fireEvent.click(screen.getByRole('radio', { name: 'Squircle' }))
    } finally {
      spy.mockRestore()
    }
    expect(inlineCornerTokens()).toEqual(SQUIRCLE_TOKENS)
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

  it('guard: in WebKit, shown only while the matched corners are switched on', () => {
    vi.stubGlobal('CSS', { supports: (cond: string, value?: string) => value === undefined && /^-webkit-mask-box-image:/.test(cond) })
    useGlass()
    render(<StylesSection />)
    expect(document.querySelector('[data-settings-id="styles.corner-shape"]') !== null).toBe(SQUIRCLE_FALLBACK_READY)
    expect(document.querySelector('[data-settings-id="styles.corners"]')).not.toBeNull()
  })

  it('guard: search finds Corner shape and Reset to defaults names it, only where the row is', () => {
    expect(CORNER_SHAPE_MANIFEST).toEqual([{
      id: 'styles.corner-shape',
      section: 'styles',
      label: 'Corner shape',
      description: 'Round or Squircle corners in Glass',
      keywords: ['corner', 'corners', 'shape', 'squircle', 'round', 'rounded', 'superellipse', 'continuous', 'smooth', 'glass'],
    }])
    const reset = STYLES_MANIFEST.find((e) => e.id === 'styles.reset-defaults')
    expect(reset?.description).toMatch(/Frost, Corners and text weight/)
    supportsCornerShape(true)
    useGlass()
    render(<StylesSection />)
    const resetRow = (): string => document.querySelector('[data-settings-id="styles.reset-defaults"]')?.textContent ?? ''
    expect(resetRow()).toMatch(/Frost, Corners, Corner shape and text weight/)
    expect(cornerShapeShown()).toBe(true)
    cleanup()
    supportsCornerShape(false)
    render(<StylesSection />)
    expect(resetRow()).toMatch(/Frost, Corners and text weight/)
    expect(cornerShapeShown()).toBe(false)
  })
})
