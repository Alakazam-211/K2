// @vitest-environment jsdom
//
// Settings → Themes → Glass: the Reduce glass row, what it stamps on <html>,
// and that Settings search finds it.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (pick: (s: { updateStyleSettings: () => Promise<void>; openSettings: () => void }) => unknown) =>
    pick({ updateStyleSettings: async () => undefined, openSettings: () => undefined }),
}))

import { REDUCE_GLASS_HINT, ReduceGlassRow } from './ReduceGlassRow'
import { REDUCE_GLASS_KEY } from '@/lib/reduce-glass'
import { setSystemReduceTransparency } from '@/lib/frost-support'
import { STYLES_MANIFEST } from './StylesSection'
import { searchManifest } from '../searchManifest'

const tiled = (): boolean => document.documentElement.getAttribute('data-frost') === 'tile'
const radio = (name: string): HTMLElement =>
  within(screen.getByRole('radiogroup', { name: 'Reduce glass' })).getByRole('radio', { name })

beforeEach(() => {
  // A webview that can blur, and a system that doesn't ask for less.
  vi.stubGlobal('CSS', { supports: vi.fn(() => true) })
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false })))
  localStorage.clear()
  setSystemReduceTransparency(null)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  document.documentElement.removeAttribute('data-frost')
})

describe('the Reduce glass row', () => {
  it('shows its label and plain hint, on Follow system by default, with Frost as today', () => {
    render(<ReduceGlassRow notSaved="not saved" />)
    const row = document.querySelector('[data-settings-id="styles.reduce-glass"]') as HTMLElement
    expect(row).not.toBeNull()
    expect(within(row).getByText('Reduce glass')).toBeTruthy()
    expect(within(row).getByText(REDUCE_GLASS_HINT)).toBeTruthy()
    expect(REDUCE_GLASS_HINT).toBe('Draws glass as solid tiles. Smoother on slower computers.')
    expect(radio('Follow system').getAttribute('aria-checked')).toBe('true')
    expect(tiled()).toBe(false)
  })

  it('On draws tiles and saves on this computer; Off takes them away', () => {
    render(<ReduceGlassRow notSaved="not saved" />)
    fireEvent.click(radio('On'))
    expect(tiled()).toBe(true)
    expect(localStorage.getItem(REDUCE_GLASS_KEY)).toBe('on')
    expect(radio('On').getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText('Saved')).toBeTruthy()

    fireEvent.click(radio('Off'))
    expect(tiled()).toBe(false)
    expect(localStorage.getItem(REDUCE_GLASS_KEY)).toBe('off')
  })

  it('Follow system tiles when the system asks for less transparency', () => {
    localStorage.setItem(REDUCE_GLASS_KEY, 'off')
    render(<ReduceGlassRow notSaved="not saved" />)
    setSystemReduceTransparency(true)
    expect(tiled()).toBe(false)
    fireEvent.click(radio('Follow system'))
    expect(tiled()).toBe(true)
    expect(localStorage.getItem(REDUCE_GLASS_KEY)).toBeNull()
  })

  it('a save that fails says so, and the look still changes for now', () => {
    const failing = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('full')
    })
    render(<ReduceGlassRow notSaved="not saved" />)
    fireEvent.click(radio('On'))
    expect(screen.getByRole('alert').textContent).toBe('not saved')
    expect(tiled()).toBe(true)
    failing.mockRestore()
    // A later save that lands clears the held choice.
    fireEvent.click(radio('Follow system'))
    expect(screen.queryByRole('alert')).toBeNull()
    expect(tiled()).toBe(false)
  })
})

describe('Settings search', () => {
  it('finds Reduce glass, also by reduce transparency', () => {
    expect(searchManifest(STYLES_MANIFEST, 'Reduce glass')[0]?.id).toBe('styles.reduce-glass')
    expect(searchManifest(STYLES_MANIFEST, 'reduce transparency').map((e) => e.id)).toContain('styles.reduce-glass')
  })
})
