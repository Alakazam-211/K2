// @vitest-environment jsdom
//
// Each style keeps its own palette picks on this computer: switching from
// Glass to Terminal and back brings Glass's light and dark picks back, not
// its defaults. Against the real store, the switch Settings → Themes makes,
// and index.html's real pre-paint bootstrap.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { getStyle } from '@/styles.generated'
import { lsStylePaletteFor, rememberedPalettes, selectionForStyle } from '@/lib/style-remembered-palettes'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
  key: (i: number) => Array.from(mem.keys())[i] ?? null,
  get length() {
    return mem.size
  },
})

let osLight = false
Object.defineProperty(window, 'matchMedia', {
  configurable: true,
  value: (q: string) => ({
    matches: q.includes('light') ? osLight : !osLight,
    addEventListener: () => {},
  }),
})

const html = document.documentElement
const page = readFileSync(resolve(__dirname, '../index.html'), 'utf8')
const script = page.match(/<script>(\s*\/\/ Stamp Style attributes[\s\S]*?)<\/script>/)
if (!script) throw new Error('the Style bootstrap is not in index.html')
const runBootstrap = new Function(script[1])

function clearHtml(): void {
  for (const a of ['data-style', 'data-palette', 'data-scheme', 'data-gaps', 'style']) html.removeAttribute(a)
}

/** A client past 0.46.11's one-time switch, on Terminal / Charcoal / Dark,
 *  with nothing remembered for Glass yet. */
function seedTerminal(): void {
  mem.set('k2.style.migrated-0-46-11-glass', '1')
  mem.set('k2.style', 'terminal')
  mem.set('k2.palette', 'charcoal')
  mem.set('k2.scheme', 'dark')
}

async function freshStore() {
  vi.resetModules()
  return (await import('./style')).useStyleStore
}

type Store = Awaited<ReturnType<typeof freshStore>>

/** What clicking a style's row in Settings → Themes does. */
function switchTo(store: Store, styleId: string): void {
  store.getState().applyStyle(selectionForStyle(getStyle(styleId)!, store.getState()))
}

const picks = (store: Store) => {
  const s = store.getState()
  return { style: s.styleId, mode: s.schemeMode, dark: s.autoPalettes?.dark, light: s.autoPalettes?.light, shown: s.resolvedPaletteId }
}

beforeEach(() => {
  mem.clear()
  clearHtml()
  osLight = false
})

describe('switching styles keeps each style’s palettes', () => {
  it('Glass under Auto with Obsidian on a light system and Dusk on a dark one comes back after Terminal', async () => {
    osLight = true
    seedTerminal()
    const store = await freshStore()
    switchTo(store, 'glass')
    store.getState().applyStyle({ schemeMode: 'auto', autoPalettes: { light: 'obsidian', dark: 'yellow' } })
    expect(picks(store)).toEqual({ style: 'glass', mode: 'auto', dark: 'yellow', light: 'obsidian', shown: 'obsidian' })

    switchTo(store, 'terminal')
    expect(store.getState().styleId).toBe('terminal')
    switchTo(store, 'glass')
    // Not Veil and Obsidian, Glass's defaults.
    expect(picks(store)).toEqual({ style: 'glass', mode: 'auto', dark: 'yellow', light: 'obsidian', shown: 'obsidian' })
  })

  it('a fixed Dark pick of Dusk on Glass comes back after Terminal', async () => {
    seedTerminal()
    const store = await freshStore()
    switchTo(store, 'glass')
    store.getState().applyStyle({ paletteId: 'yellow', schemeMode: 'dark' })
    switchTo(store, 'terminal')
    switchTo(store, 'glass')
    expect(store.getState().paletteId).toBe('yellow')
    expect(store.getState().resolvedPaletteId).toBe('yellow')
  })

  it('each style keeps its own picks, independently', async () => {
    seedTerminal()
    const store = await freshStore()
    store.getState().applyStyle({ schemeMode: 'auto', autoPalettes: { dark: 'yellow', light: 'charcoal' } })
    switchTo(store, 'glass')
    // Terminal's picks don't leak into Glass: Glass has nothing saved yet.
    expect(picks(store)).toMatchObject({ style: 'glass', dark: 'obsidian', light: 'veil' })
    store.getState().applyStyle({ autoPalettes: { dark: 'yellow', light: 'obsidian' } })

    switchTo(store, 'terminal')
    expect(picks(store)).toEqual({ style: 'terminal', mode: 'auto', dark: 'yellow', light: 'charcoal', shown: 'yellow' })
    switchTo(store, 'glass')
    expect(picks(store)).toEqual({ style: 'glass', mode: 'auto', dark: 'yellow', light: 'obsidian', shown: 'yellow' })
    expect([mem.get(lsStylePaletteFor('terminal', 'dark')), mem.get(lsStylePaletteFor('terminal', 'light'))]).toEqual([
      'yellow',
      'charcoal',
    ])
  })

  it('a remembered palette the style no longer has falls back to the style’s default', async () => {
    seedTerminal()
    mem.set(lsStylePaletteFor('glass', 'dark'), 'graphite')
    mem.set(lsStylePaletteFor('glass', 'light'), 'porcelain')
    expect(rememberedPalettes(getStyle('glass')!)).toEqual({})
    const store = await freshStore()
    store.getState().applyStyle({ schemeMode: 'auto' })
    switchTo(store, 'glass')
    expect(picks(store)).toEqual({ style: 'glass', mode: 'auto', dark: 'obsidian', light: 'veil', shown: 'obsidian' })
    // …and the memory is put right.
    expect(mem.get(lsStylePaletteFor('glass', 'dark'))).toBe('obsidian')
  })

  it('the pre-paint mirror matches the restored look, so a relaunch paints it', async () => {
    osLight = true
    seedTerminal()
    const store = await freshStore()
    switchTo(store, 'glass')
    store.getState().applyStyle({ schemeMode: 'auto', autoPalettes: { light: 'obsidian', dark: 'yellow' } })
    switchTo(store, 'terminal')
    switchTo(store, 'glass')
    expect([mem.get('k2.style'), mem.get('k2.scheme'), mem.get('k2.palette')]).toEqual(['glass', 'auto', 'obsidian'])
    expect([mem.get('k2.palette.dark'), mem.get('k2.palette.light')]).toEqual(['yellow', 'obsidian'])
    for (const light of [true, false]) {
      osLight = light
      clearHtml()
      runBootstrap()
      expect([light, html.getAttribute('data-style'), html.getAttribute('data-palette')]).toEqual([
        light,
        'glass',
        light ? 'obsidian' : 'yellow',
      ])
    }
  })

  it('Reset to defaults forgets every style’s picks', async () => {
    seedTerminal()
    const store = await freshStore()
    store.getState().applyStyle({ schemeMode: 'auto', autoPalettes: { dark: 'yellow', light: 'charcoal' } })
    store.getState().resetToDefaults()
    expect([mem.get(lsStylePaletteFor('terminal', 'dark')), mem.get(lsStylePaletteFor('terminal', 'light'))]).toEqual([
      undefined,
      undefined,
    ])
    switchTo(store, 'terminal')
    expect(picks(store)).toMatchObject({ style: 'terminal', dark: 'charcoal', light: 'paper' })
  })
})
