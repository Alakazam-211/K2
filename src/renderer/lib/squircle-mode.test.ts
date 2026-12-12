// @vitest-environment jsdom
//
// The squircle gate. Glass draws continuous corners natively where the engine
// knows corner-shape; elsewhere a 9-slice mask image can draw them, where the
// engine knows -webkit-mask-box-image. <html data-squircle> says which path is
// live, so mask rules can scope to it and tests can force each one:
//   native    corner-shape works;
//   fallback  no corner-shape, but the mask works;
//   off       neither works, Round is chosen in Corner shape, or the style
//             has no Corner shape (Terminal).
// The engine is asked once, at start. The Corner shape row shows where native
// works, or where the fallback works once it draws (SQUIRCLE_FALLBACK_READY).

import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { useStyleStore } from '@/stores/style'
import { getStyle } from '@/styles.generated'
import { choiceSupported } from './style-choices'
import {
  SQUIRCLE_FALLBACK_CONDITION,
  SQUIRCLE_FALLBACK_READY,
  SQUIRCLE_NATIVE_CONDITION,
  SQUIRCLE_REQUIRES,
  cornerShapeRowVisible,
  forgetSquircleEngine,
  probeSquircleEngine,
  squircleEngine,
  squircleMode,
  type SquircleEngine,
} from './squircle-mode'
import { ZEN_STYLE_SHIELD } from './zen/zen-style-shield'

const html = document.documentElement
const KEY = 'k2.choice.glass.corner-shape'
const repo = join(__dirname, '..', '..', '..')

/** An engine that answers CSS.supports for the native and the fallback conditions. */
function engine(native: boolean, fallback: boolean): void {
  vi.stubGlobal('CSS', {
    supports: (cond: string, value?: string) => {
      if (value !== undefined) return false
      if (cond === SQUIRCLE_NATIVE_CONDITION) return native
      if (cond === SQUIRCLE_FALLBACK_CONDITION) return fallback
      return false
    },
  })
  forgetSquircleEngine()
}

const useGlass = (): void => useStyleStore.getState().applyStyle({ styleId: 'glass', paletteId: 'obsidian', schemeMode: 'dark' })
const useTerminal = (): void => useStyleStore.getState().applyStyle({ styleId: 'terminal', paletteId: 'charcoal', schemeMode: 'dark' })
const mode = (): string | null => html.getAttribute('data-squircle')
const cornerShape = () => getStyle('glass')!.choices.find((c) => c.id === 'corner-shape')!

beforeEach(() => {
  localStorage.clear()
})
afterEach(() => {
  vi.unstubAllGlobals()
  forgetSquircleEngine()
})

describe('the engine probe', () => {
  it('guard: the two conditions, and the requires that joins them', () => {
    expect(SQUIRCLE_NATIVE_CONDITION).toBe('corner-shape: superellipse(2)')
    expect(SQUIRCLE_FALLBACK_CONDITION).toBe('-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px')
    expect(SQUIRCLE_REQUIRES).toBe(`(${SQUIRCLE_NATIVE_CONDITION}) or (${SQUIRCLE_FALLBACK_CONDITION})`)
  })

  it('guard: native wins; the fallback only without it; none without either or without CSS.supports', () => {
    const cases: [boolean, boolean, SquircleEngine][] = [
      [true, true, 'native'],
      [true, false, 'native'],
      [false, true, 'fallback'],
      [false, false, 'none'],
    ]
    for (const [n, f, want] of cases) {
      engine(n, f)
      expect([n, f, probeSquircleEngine()]).toEqual([n, f, want])
    }
    vi.stubGlobal('CSS', undefined)
    expect(probeSquircleEngine()).toBe('none')
    vi.stubGlobal('CSS', {
      supports: () => {
        throw new Error('parse error')
      },
    })
    expect(probeSquircleEngine()).toBe('none')
  })

  it('guard: the engine is asked once, then remembered', () => {
    engine(false, true)
    expect(squircleEngine()).toBe('fallback')
    vi.stubGlobal('CSS', { supports: () => true })
    expect(squircleEngine()).toBe('fallback')
    forgetSquircleEngine()
    expect(squircleEngine()).toBe('native')
  })

  it('guard: the mode is the engine, or off for Round or no support', () => {
    expect(squircleMode('native', false)).toBe('native')
    expect(squircleMode('fallback', false)).toBe('fallback')
    expect(squircleMode('none', false)).toBe('off')
    for (const e of ['native', 'fallback', 'none'] as const) expect([e, squircleMode(e, true)]).toEqual([e, 'off'])
  })
})

describe('<html data-squircle>', () => {
  it('guard: Glass with nothing saved marks the engine path', () => {
    for (const [n, f, want] of [
      [true, false, 'native'],
      [false, true, 'fallback'],
      [false, false, 'off'],
    ] as const) {
      engine(n, f)
      useGlass()
      expect([n, f, mode()]).toEqual([n, f, want])
    }
  })

  it('guard: a saved Round turns it off, on either path', () => {
    for (const [n, f] of [
      [true, false],
      [false, true],
    ] as const) {
      engine(n, f)
      localStorage.setItem(KEY, 'round')
      useGlass()
      expect([n, f, mode()]).toEqual([n, f, 'off'])
      localStorage.setItem(KEY, 'squircle')
      useGlass()
      expect([n, f, mode()]).toEqual([n, f, n ? 'native' : 'fallback'])
    }
  })

  it('guard: picking Round turns it off live, and Squircle back on, even when storage refuses', () => {
    engine(false, true)
    useGlass()
    expect(mode()).toBe('fallback')
    expect(useStyleStore.getState().setChoice('corner-shape', 'round')).toBe(true)
    expect(mode()).toBe('off')
    useStyleStore.getState().setChoice('corner-shape', 'squircle')
    expect(mode()).toBe('fallback')
    const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('storage full')
    })
    try {
      expect(useStyleStore.getState().setChoice('corner-shape', 'round')).toBe(false)
    } finally {
      spy.mockRestore()
    }
    expect(mode()).toBe('off')
  })

  it('guard: Reset to defaults clears Round, back to the engine path', () => {
    engine(true, false)
    localStorage.setItem(KEY, 'round')
    useGlass()
    expect(mode()).toBe('off')
    useStyleStore.getState().resetToDefaults()
    expect(localStorage.getItem(KEY)).toBeNull()
    expect(mode()).toBe('native')
  })

  it('guard: Terminal, which has no Corner shape, is off; Glass comes back on its own pick', () => {
    engine(false, true)
    useTerminal()
    expect(mode()).toBe('off')
    useGlass()
    expect(mode()).toBe('fallback')
    localStorage.setItem(KEY, 'round')
    useGlass()
    expect(mode()).toBe('off')
    useTerminal()
    expect(mode()).toBe('off')
    localStorage.setItem(KEY, 'squircle')
    useGlass()
    expect(mode()).toBe('fallback')
  })

  it('guard: it changes nothing else on <html> (no inline corner token, no radius)', () => {
    engine(false, true)
    useGlass()
    const inline: string[] = []
    for (let i = 0; i < html.style.length; i++) inline.push(html.style.item(i))
    expect(inline.filter((n) => n.startsWith('--corner') || n.startsWith('--radius') || n.startsWith('--sq'))).toEqual([])
  })
})

describe('the Corner shape row', () => {
  it('guard: Glass requires native or the fallback', () => {
    expect(cornerShape().requires).toBe(SQUIRCLE_REQUIRES)
  })

  it('guard: shows where native works, or the fallback works and is ready; every combination', () => {
    const want: Record<SquircleEngine, [boolean, boolean]> = {
      native: [true, true],
      fallback: [false, true],
      none: [false, false],
    }
    for (const e of ['native', 'fallback', 'none'] as const) {
      expect([e, cornerShapeRowVisible(e, false), cornerShapeRowVisible(e, true)]).toEqual([e, ...want[e]])
    }
  })

  it('guard: choiceSupported follows the same rule for each engine and both READY values', () => {
    const cases: [boolean, boolean, boolean, boolean][] = [
      // native, fallback, shown when not ready, shown when ready
      [true, true, true, true],
      [true, false, true, true],
      [false, true, false, true],
      [false, false, false, false],
    ]
    for (const [n, f, notReady, ready] of cases) {
      engine(n, f)
      expect([n, f, choiceSupported(cornerShape(), false), choiceSupported(cornerShape(), true)]).toEqual([n, f, notReady, ready])
    }
  })

  it('guard: the fallback is not ready yet, so the row needs native for now', () => {
    expect(SQUIRCLE_FALLBACK_READY).toBe(false)
    engine(false, true)
    expect(choiceSupported(cornerShape())).toBe(false)
    engine(true, false)
    expect(choiceSupported(cornerShape())).toBe(true)
  })
})

/** A selector list split at its own commas, not those inside :is() or :not(). */
function topLevel(sel: string): string[] {
  const out = ['']
  let depth = 0
  for (const ch of sel) {
    if (ch === '(' || ch === '[') depth++
    else if (ch === ')' || ch === ']') depth--
    if (ch === ',' && depth === 0) out.push('')
    else out[out.length - 1] += ch
  }
  return out
}

describe('Gardens', () => {
  it('guard: the mask images read as none inside a Garden', () => {
    const css = readFileSync(join(repo, 'src/renderer/styles.generated.css'), 'utf8')
    const names = Array.from(css.matchAll(/^\s*(--sq-[a-z0-9-]+)\s*:/gm), (m) => m[1])
    expect(names.length).toBeGreaterThan(5)
    for (const n of names) expect([n, ZEN_STYLE_SHIELD[n]]).toEqual([n, 'none'])
  })

  it('guard: every rule that reads data-squircle stops at a Garden', () => {
    const files: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const p = join(dir, e.name)
        if (e.isDirectory()) {
          if (e.name !== 'node_modules' && e.name !== 'public' && e.name !== 'zen-lib') walk(p)
        } else if (e.name.endsWith('.css')) files.push(p)
      }
    }
    walk(join(repo, 'src/renderer'))
    walk(join(repo, 'styles'))
    expect(files.length).toBeGreaterThan(3)
    for (const f of files) {
      const css = readFileSync(f, 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
      for (const m of css.matchAll(/([^{}]*)\{/g)) {
        const sel = m[1].trim()
        if (!sel.includes('data-squircle')) continue
        for (const one of topLevel(sel)) {
          if (!one.includes('data-squircle')) continue
          expect([f, one.trim(), one.includes('data-zen-root')]).toEqual([f, one.trim(), true])
        }
      }
    }
  })
})
