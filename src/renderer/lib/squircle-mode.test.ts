// @vitest-environment jsdom
//
// The squircle gate. Glass ships with Round. Squircle is drawn only where the
// engine draws it itself (corner-shape, WebKit's own too); anywhere
// else the Corner shape row isn't there, every corner is round, and a Squircle
// saved earlier stays saved. <html data-squircle> says which path is live:
//   native    Squircle, drawn by corner-shape;
//   fallback  Squircle in WebKit by matched plain corners, which are switched
//             off (SQUIRCLE_FALLBACK_READY);
//   off       everything else, Terminal too.
// The engine is asked once, at start.

import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import { useStyleStore } from '@/stores/style'
import { getStyle } from '@/styles.generated'
import { choiceSupported } from './style-choices'
import {
  SQUIRCLE_APPLE_CONDITION,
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
import { SQUIRCLE_TOKENS } from '../test-utils/squircle-pick'
import { ZEN_STYLE_SHIELD } from './zen/zen-style-shield'

const html = document.documentElement
const KEY = 'k2.choice.glass.corner-shape'
const repo = join(__dirname, '..', '..', '..')
/** What a picked Squircle is in WebKit: the matched corners while they are switched on, else Round. */
const WEBKIT_SQUIRCLE = SQUIRCLE_FALLBACK_READY ? 'fallback' : 'off'

/** An engine that answers CSS.supports for the native and the fallback
 *  conditions, and whether it is WebKit. */
function engine(native: boolean, fallback: boolean, webkit = false): void {
  vi.stubGlobal('CSS', {
    supports: (cond: string, value?: string) => {
      if (value !== undefined) return false
      if (cond === SQUIRCLE_NATIVE_CONDITION) return native
      if (cond === SQUIRCLE_FALLBACK_CONDITION) return fallback
      if (cond === SQUIRCLE_APPLE_CONDITION) return webkit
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
  it('guard: the two conditions, and Corner shape requires the native one', () => {
    expect(SQUIRCLE_NATIVE_CONDITION).toBe('corner-shape: superellipse(2)')
    expect(SQUIRCLE_FALLBACK_CONDITION).toBe('-webkit-mask-box-image: url("data:image/svg+xml,") 1 fill / 1px')
    expect(SQUIRCLE_REQUIRES).toBe(`(${SQUIRCLE_NATIVE_CONDITION})`)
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
    // A Chromium: everything but the WebKit-only test.
    vi.stubGlobal('CSS', { supports: (cond: string) => cond !== SQUIRCLE_APPLE_CONDITION })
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

describe('WebKit with corner-shape of its own', () => {
  it('guard: held back, it goes where WebKit without it goes, and there is no Corner shape row', () => {
    engine(true, true, true)
    expect(probeSquircleEngine()).toBe('fallback')
    expect(choiceSupported(cornerShape(), false)).toBe(false)
    engine(false, true, true)
    expect(probeSquircleEngine()).toBe('fallback')
    expect([choiceSupported(cornerShape(), false), choiceSupported(cornerShape(), true)]).toEqual([false, true])
  })

  it('guard: an engine that is held back is sent to the matched corners, and only that one', () => {
    engine(true, true, true)
    expect(probeSquircleEngine(SQUIRCLE_APPLE_CONDITION)).toBe('fallback')
    engine(true, true, false)
    expect(probeSquircleEngine(SQUIRCLE_APPLE_CONDITION)).toBe('native')
  })

  // On Round nothing may change the day a Mac learns corner-shape: the native
  // rules stand aside there, and only there.
  it('guard: the native rules stand aside on Round in WebKit, in Terminal too, and never in Chromium', () => {
    const aside = (): boolean => html.hasAttribute('data-plain-corners')
    const seen = (): boolean[] => {
      useGlass()
      const round = aside()
      useStyleStore.getState().setChoice('corner-shape', 'squircle')
      const squircle = aside()
      useStyleStore.getState().setChoice('corner-shape', 'round')
      const back = aside()
      useTerminal()
      const terminal = aside()
      localStorage.clear()
      return [round, squircle, back, terminal]
    }
    // Held back, WebKit never takes the native rules: the mark is never needed.
    engine(true, true, true)
    expect(seen()).toEqual([false, false, false, false])
    engine(true, true, false)
    expect(seen()).toEqual([false, false, false, false])
    engine(false, true, true)
    expect(seen()).toEqual([false, false, false, false])
  })
})

// The mark says when the native rules stand aside, so a page without it would
// give WebKit new corners on Round. Every window, the web client and the first
// screens are one page, and it draws nothing before the mark is on it.
describe('<html data-plain-corners> is there before anything is drawn', () => {
  const read = (f: string): string => readFileSync(join(repo, 'src/renderer', f), 'utf8')
  const sources = (dir = join(repo, 'src/renderer')): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
      e.isDirectory() ? (/^(node_modules|public|zen-lib|test-utils)$/.test(e.name) ? [] : sources(join(dir, e.name))) : /\.(tsx?|css|html)$/.test(e.name) && !/\.(test|wktest)\.|\.generated\./.test(e.name) ? [join(dir, e.name)] : [],
    )
  const having = (re: RegExp): string[] => sources().filter((f) => re.test(readFileSync(f, 'utf8'))).map((f) => f.slice(join(repo, 'src/renderer').length + 1)).sort()

  it('guard: one page loads the stylesheet, and it is empty until its script runs', () => {
    expect(having(/import ['"][^'"]*corners-squircle\.css|@import ["'][^"']*corners-squircle\.css/)).toEqual(['globals.css'])
    expect(having(/import ['"][^'"]*globals\.css['"]|@import ["'][^"']*globals\.css|href=["'][^"']*\.css/)).toEqual(['index.tsx'])
    const body = /<body[^>]*>([\s\S]*)<\/body>/.exec(read('index.html'))?.[1].replace(/\s+/g, ' ').trim()
    expect(body).toBe('<div id="root"></div> <script type="module" src="./index.tsx"></script>')
  })

  it('guard: that script loads the style store before it renders, and the store marks the page as it loads', () => {
    expect(read('index.tsx')).toMatch(/^import \{ bootStores \} from '\.\/boot-stores'$/m)
    expect(read('boot-stores.ts')).toMatch(/^import \{ bootSettings \} from '\.\/stores\/settings'$/m)
    expect(read('stores/settings.ts')).toMatch(/^import \{[^}]*\buseStyleStore\b[^}]*\} from '@\/stores\/style'$/m)
    expect(read('stores/style.ts')).toMatch(/^if \(typeof window !== 'undefined'\) \{\n(?:  \/\/[^\n]*\n)*  useStyleStore\.getState\(\)\.applyStyle\(\{\}\)$/m)
  })

  it('guard: the look is put on the page in one place, and the mark with it', () => {
    expect(having(/(?:html|documentElement)\.(?:setAttribute\(['"]data-style['"]|dataset\.style\s*=[^=])/)).toEqual(['index.html', 'stores/style.ts'])
    const stamp = /export function stampStyleAttributes[\s\S]*?\n\}/.exec(read('stores/style.ts'))?.[0] ?? ''
    expect(stamp).toContain("html.setAttribute('data-style'")
    expect(stamp).toContain('stampChoiceProperties(style)')
    expect(/function stampChoiceProperties[\s\S]*?\n\}/.exec(read('stores/style.ts'))?.[0]).toContain('stampSquircleMode(')
  })
})

describe('<html data-squircle>', () => {
  /** Engines by what they say: native corner-shape, WebKit's mask, and WebKit itself. */
  const ENGINES: [name: string, native: boolean, fallback: boolean, webkit: boolean, squircle: string][] = [
    ['Chromium', true, true, false, 'native'],
    ['a Mac or Linux without corner-shape', false, true, true, WEBKIT_SQUIRCLE],
    ['a Mac with corner-shape (held back)', true, true, true, WEBKIT_SQUIRCLE],
    ['neither', false, false, false, 'off'],
  ]
  /** What picking Squircle puts inline; nothing else may. */
  const inline = (): Record<string, string> => Object.fromEntries(Array.from(html.style).filter((n) => /^--(corner|radius|sq)/.test(n)).map((n) => [n, html.style.getPropertyValue(n).trim()]))

  it('guard: with nothing saved, Glass is Round on every engine, and stamps nothing', () => {
    for (const [name, n, f, w] of ENGINES) {
      engine(n, f, w)
      useGlass()
      expect([name, mode(), inline(), html.hasAttribute('data-squircle-ready')]).toEqual([name, 'off', {}, SQUIRCLE_FALLBACK_READY])
    }
  })

  it('guard: a saved Squircle draws only where the engine draws it, and stays saved everywhere', () => {
    for (const [name, n, f, w, want] of ENGINES) {
      engine(n, f, w)
      localStorage.setItem(KEY, 'squircle')
      useGlass()
      expect([name, mode(), inline()]).toEqual([name, want, want === 'off' ? {} : SQUIRCLE_TOKENS])
      expect([name, localStorage.getItem(KEY)]).toEqual([name, 'squircle'])
    }
  })

  it('guard: a Squircle saved where it can’t be drawn comes back by itself once it can', () => {
    engine(false, false)
    localStorage.setItem(KEY, 'squircle')
    useGlass()
    expect([mode(), inline()]).toEqual(['off', {}])
    engine(true, true)
    useGlass()
    expect([mode(), inline()]).toEqual(['native', SQUIRCLE_TOKENS])
  })

  it('guard: a saved Round is Round on every engine', () => {
    for (const [name, n, f, w] of ENGINES) {
      engine(n, f, w)
      localStorage.setItem(KEY, 'round')
      useGlass()
      expect([name, mode(), inline()]).toEqual([name, 'off', {}])
    }
  })

  it('guard: picking Squircle turns it on live, and Round off again, even when storage refuses', () => {
    engine(true, false)
    useGlass()
    expect(useStyleStore.getState().setChoice('corner-shape', 'squircle')).toBe(true)
    expect(mode()).toBe('native')
    useStyleStore.getState().setChoice('corner-shape', 'round')
    expect(mode()).toBe('off')
    const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('storage full')
    })
    try {
      expect(useStyleStore.getState().setChoice('corner-shape', 'squircle')).toBe(false)
    } finally {
      spy.mockRestore()
    }
    expect(mode()).toBe('native')
  })

  it('guard: Reset to defaults clears Squircle, back to Round', () => {
    engine(true, false)
    localStorage.setItem(KEY, 'squircle')
    useGlass()
    expect(mode()).toBe('native')
    useStyleStore.getState().resetToDefaults()
    expect(localStorage.getItem(KEY)).toBeNull()
    expect([mode(), inline()]).toEqual(['off', {}])
  })

  it('guard: Terminal, which has no Corner shape, is off; Glass comes back on its own pick', () => {
    engine(true, false)
    localStorage.setItem(KEY, 'squircle')
    useTerminal()
    expect([mode(), inline()]).toEqual(['off', {}])
    useGlass()
    expect(mode()).toBe('native')
    localStorage.setItem(KEY, 'round')
    useTerminal()
    useGlass()
    expect(mode()).toBe('off')
  })
})

describe('the Corner shape row', () => {
  it('guard: Glass requires native corner-shape', () => {
    expect(cornerShape().requires).toBe(SQUIRCLE_REQUIRES)
  })

  it('guard: shows where native works, or the fallback while it is switched on; every combination', () => {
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

  it('guard: asked plainly, the row follows SQUIRCLE_FALLBACK_READY, whichever way it is set', () => {
    engine(false, true)
    expect(choiceSupported(cornerShape())).toBe(SQUIRCLE_FALLBACK_READY)
    expect(choiceSupported(cornerShape())).toBe(choiceSupported(cornerShape(), SQUIRCLE_FALLBACK_READY))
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
  // A rule that only sets --k2-match-h draws nothing: the height it holds is read
  // only by the matched-corner rules, which all stop at a Garden
  // (squircle-match.test.ts holds both). Leaving the stop off those is what keeps
  // a long Thread's restyle cheap in WebKit.
  it('guard: every rule that reads data-squircle and draws stops at a Garden', () => {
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
      for (const m of css.matchAll(/([^{}]*)\{(?=([^{}]*))/g)) {
        const sel = m[1].trim()
        if (!sel.includes('data-squircle')) continue
        const props = Array.from(m[2].matchAll(/(?:^|;)\s*(--[\w-]+|[a-z-]+)\s*:/g), (d) => d[1])
        if (props.length > 0 && props.every((p) => p === '--k2-match-h')) continue
        for (const one of topLevel(sel)) {
          if (!one.includes('data-squircle')) continue
          expect([f, one.trim(), one.includes('data-zen-root')]).toEqual([f, one.trim(), true])
        }
      }
    }
  })
})
