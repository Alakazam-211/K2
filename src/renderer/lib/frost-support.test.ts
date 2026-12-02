// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  TILE_ONLY_PLATFORMS,
  frostIsTileOnly,
  installFrostSupport,
  setReduceGlass,
  setSystemReduceTransparency,
  stampFrostSupport,
} from './frost-support'
import { REDUCE_GLASS_KEY, readReduceGlass } from './reduce-glass'

function setup({ supports = true, reduced = false }: { supports?: boolean; reduced?: boolean }): void {
  vi.stubGlobal('CSS', { supports: vi.fn(() => supports) })
  vi.stubGlobal('matchMedia', vi.fn((q: string) => ({ matches: reduced && q.includes('reduced-transparency') })))
}

describe('frost support', () => {
  beforeEach(() => {
    document.documentElement.removeAttribute('data-frost')
    localStorage.clear()
    setSystemReduceTransparency(null)
  })
  afterEach(() => vi.unstubAllGlobals())

  it('keeps Frost when the webview can draw it', () => {
    setup({})
    expect(frostIsTileOnly()).toBe(false)
  })

  it('falls back when backdrop-filter is not supported', () => {
    setup({ supports: false })
    expect(frostIsTileOnly()).toBe(true)
  })

  it('falls back for reduced transparency', () => {
    setup({ reduced: true })
    expect(frostIsTileOnly()).toBe(true)
  })

  it('forces tile-only by the one switch, from the platform the webview runs on', () => {
    setup({})
    vi.stubGlobal('navigator', { platform: 'Linux x86_64', userAgent: '' })
    expect(frostIsTileOnly(['linux'])).toBe(true)
    expect(frostIsTileOnly(['windows'])).toBe(false)
  })

  it('ships with no platform forced', () => {
    expect(TILE_ONLY_PLATFORMS).toEqual([])
  })

  it('stamps and clears the attribute as the answer changes', () => {
    setup({ reduced: true })
    stampFrostSupport()
    expect(document.documentElement.getAttribute('data-frost')).toBe('tile')
    setup({})
    stampFrostSupport()
    expect(document.documentElement.hasAttribute('data-frost')).toBe(false)
  })

  describe('Reduce glass', () => {
    const tiled = (): boolean => document.documentElement.getAttribute('data-frost') === 'tile'

    it('defaults to following the system, and a system that does not reduce keeps Frost (today)', () => {
      setup({})
      expect(readReduceGlass()).toBe('system')
      stampFrostSupport()
      expect(tiled()).toBe(false)
      setSystemReduceTransparency(false)
      expect(tiled()).toBe(false)
    })

    it('On draws tiles, Off takes them away, and Follow system goes back to the system', () => {
      setup({})
      expect(setReduceGlass('on')).toBe(true)
      expect(localStorage.getItem(REDUCE_GLASS_KEY)).toBe('on')
      expect(tiled()).toBe(true)
      expect(setReduceGlass('off')).toBe(true)
      expect(tiled()).toBe(false)
      expect(setReduceGlass('system')).toBe(true)
      expect(localStorage.getItem(REDUCE_GLASS_KEY)).toBeNull()
      expect(tiled()).toBe(false)
    })

    it('Off keeps Frost even when the system asks for less transparency', () => {
      setup({ reduced: true })
      setSystemReduceTransparency(true)
      setReduceGlass('off')
      expect(tiled()).toBe(false)
    })

    it('a webview that cannot blur gets tiles even with Off', () => {
      setup({ supports: false })
      expect(frostIsTileOnly(TILE_ONLY_PLATFORMS, 'off')).toBe(true)
    })

    it('Follow system follows the native reading when the media query says nothing', () => {
      setup({})
      setSystemReduceTransparency(true)
      expect(tiled()).toBe(true)
      setSystemReduceTransparency(false)
      expect(tiled()).toBe(false)
    })

    it('Follow system still follows the media query with no native reading', () => {
      setup({ reduced: true })
      setSystemReduceTransparency(null)
      expect(tiled()).toBe(true)
    })
  })

  describe('install', () => {
    const tiled = (): boolean => document.documentElement.getAttribute('data-frost') === 'tile'
    const flush = async (): Promise<void> => {
      await Promise.resolve()
      await Promise.resolve()
    }

    it('reads the system natively at start and again when the window gains focus', async () => {
      setup({})
      let answer: boolean | null = true
      const read = vi.fn(async () => answer)
      const uninstall = installFrostSupport(read)
      await flush()
      expect(read).toHaveBeenCalledTimes(1)
      expect(tiled()).toBe(true)
      answer = false
      window.dispatchEvent(new Event('focus'))
      await flush()
      expect(read).toHaveBeenCalledTimes(2)
      expect(tiled()).toBe(false)
      uninstall()
    })

    it('a reader that fails (the browser client) leaves the media query in charge', async () => {
      setup({})
      const uninstall = installFrostSupport(() => Promise.reject(new Error('no native side')))
      await flush()
      expect(tiled()).toBe(false)
      uninstall()
    })

    it('another window changing the choice restamps this one', async () => {
      setup({})
      const uninstall = installFrostSupport(async () => null)
      await flush()
      localStorage.setItem(REDUCE_GLASS_KEY, 'on')
      window.dispatchEvent(new StorageEvent('storage', { key: REDUCE_GLASS_KEY }))
      expect(tiled()).toBe(true)
      uninstall()
    })
  })
})
