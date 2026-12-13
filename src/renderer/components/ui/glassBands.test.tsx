// @vitest-environment jsdom
// Glass's scroll-edge bands draw one backdrop blur each (they were four), so
// a streaming chat re-samples a quarter of the layers. The radius and mask are
// tokens; dev's classic switch brings the four back; Terminal and reduced
// transparency are as before.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { cleanup, render } from '@testing-library/react'
import type { ReactElement } from 'react'
import {
  BAND_BLUR_FILTER,
  BAND_BLUR_LAYER_COUNT,
  BAND_BLUR_SIZE_PX,
  GLASS_BANDS,
  GLASS_BANDS_ATTR,
  GLASS_BANDS_KEY,
  bandBlurLayerCount,
  bandBlurMask,
  readGlassBandsMode,
} from './glassBands'
import { ProgressiveHeaderBlur } from './ProgressiveHeaderBlur'
import { SCROLL_EDGE_CSS, ScrollEdgeFrame } from './ScrollEdgeFade'
import { THREAD_FOOTER_FADE_CSS, ThreadFooterFade } from '@/components/Thread/ThreadZenKit'

const globals = readFileSync(resolve(__dirname, '..', '..', 'globals.css'), 'utf8')
/** globals.css's band section: from the bands' note to the composer's. */
const BAND_CSS = globals.slice(globals.indexOf('/* The bands:'), globals.indexOf("/* The Thread composer's field"))
/** A sheet with its @-blocks taken out (jsdom's reading of them is not a browser's). */
const base = (css: string): string => css.split('\n@media')[0]
const KIT_REDUCED = (() => {
  const at = THREAD_FOOTER_FADE_CSS.indexOf('@media (prefers-reduced-transparency: reduce)')
  const open = THREAD_FOOTER_FADE_CSS.indexOf(' {\n', at)
  return THREAD_FOOTER_FADE_CSS.slice(open + 3, THREAD_FOOTER_FADE_CSS.indexOf('\n}', open))
})()

type Look = { style: 'glass' | 'terminal'; frost?: 'tile'; reduced?: boolean; classic?: boolean }

afterEach(() => {
  cleanup()
  for (const a of ['data-style', 'data-frost', GLASS_BANDS_ATTR]) document.documentElement.removeAttribute(a)
  document.documentElement.removeAttribute('style')
  document.head.querySelectorAll('style[data-test-bands]').forEach((s) => s.remove())
  localStorage.clear()
  vi.unstubAllEnvs()
  vi.resetModules()
})

function stamp(look: Look, sheets: { kit: string; edge: string }): void {
  const html = document.documentElement
  html.setAttribute('data-style', look.style)
  // jsdom has no backdrop-filter, so the app's frost check stamps the tile
  // fallback at import (lib/frost-support.ts): each look says its own.
  if (look.frost) html.setAttribute('data-frost', look.frost)
  else html.removeAttribute('data-frost')
  if (look.classic) html.setAttribute(GLASS_BANDS_ATTR, 'classic')
  const sheet = document.createElement('style')
  sheet.setAttribute('data-test-bands', '')
  sheet.textContent = [BAND_CSS, base(sheets.kit), base(sheets.edge), look.reduced ? KIT_REDUCED : ''].join('\n')
  document.head.appendChild(sheet)
}

/** The blur layers a band actually draws: shown (no display:none up the
 *  tree) and carrying a backdrop filter. Their filters, in order. */
function drawn(band: Element): string[] {
  const shown = (el: Element | null): boolean => {
    for (let e = el; e && e !== document.documentElement; e = e.parentElement) if (getComputedStyle(e).display === 'none') return false
    return true
  }
  return Array.from(band.children)
    .filter((c) => shown(c))
    .map((c) => getComputedStyle(c).getPropertyValue('backdrop-filter'))
    .filter((f) => f !== '' && f !== 'none')
}

type Parts = {
  ProgressiveHeaderBlur: typeof ProgressiveHeaderBlur
  ScrollEdgeFrame: typeof ScrollEdgeFrame
  ThreadFooterFade: typeof ThreadFooterFade
  kit: string
  edge: string
}
const PARTS: Parts = { ProgressiveHeaderBlur, ScrollEdgeFrame, ThreadFooterFade, kit: THREAD_FOOTER_FADE_CSS, edge: SCROLL_EDGE_CSS }

/** Every band, each in its on state (scrolled; both edges with more list). */
function drawAll(look: Look, p: Parts = PARTS): Record<string, string[]> {
  stamp(look, p)
  const mount = (ui: ReactElement): HTMLElement => render(ui).container
  const header = (variant?: 'early' | 'heavy'): string[] => {
    const band = mount(<div><p.ProgressiveHeaderBlur variant={variant} /></div>).querySelector('.k2-header-blur') as HTMLElement
    band.dataset.scrolled = '1'
    return drawn(band)
  }
  const footer = (garden: boolean): string[] => {
    const thread = <div data-k2-thread-zen=""><p.ThreadFooterFade /></div>
    return drawn(mount(garden ? <div data-zen-root="">{thread}</div> : thread).querySelector('[data-thread-footer-fade]') as HTMLElement)
  }
  const edges = (): string[][] => {
    const frame = mount(<p.ScrollEdgeFrame>rows</p.ScrollEdgeFrame>).querySelector('[data-scroll-edges]') as HTMLElement
    // The component's own sheet carries @-blocks jsdom misreads; the stamped one stands in.
    frame.querySelector('style[data-scroll-edge-styles]')?.remove()
    frame.dataset.edgeTop = '1'
    frame.dataset.edgeBottom = '1'
    return Array.from(frame.querySelectorAll(':scope > [data-scroll-edge]')).map(drawn)
  }
  const [top, bottom] = edges()
  return {
    header: header(),
    headerEarly: header('early'),
    headerHeavy: header('heavy'),
    footer: footer(false),
    footerInGarden: footer(true),
    edgeTop: top,
    edgeBottom: bottom,
  }
}

/** jsdom may or may not resolve var(): either way, the token's blur. */
const tokenBlur = (px: number): string[] => [`blur(${px}px)`, BAND_BLUR_FILTER]

describe('Glass: one blur per band', () => {
  it('every band draws at most two layers with a backdrop filter: one blur', () => {
    expect(GLASS_BANDS).toBe('lean')
    expect(BAND_BLUR_LAYER_COUNT).toBe(1)
    const all = drawAll({ style: 'glass' })
    for (const [band, filters] of Object.entries(all)) {
      expect(filters.length, band).toBeLessThanOrEqual(2)
      expect(filters, band).toHaveLength(1)
      expect(tokenBlur(BAND_BLUR_SIZE_PX), band).toContain(filters[0])
    }
    // The header and edge bands render one blur element; the strip keeps its
    // four for Terminal and draws only the first in Glass.
    expect(document.querySelectorAll('[class^="k2-header-blur-"], [class^="k2-edge-blur-"]')).toHaveLength(5)
    const strip = Array.from(document.querySelectorAll<HTMLElement>('[class^="thread-footer-blur-"]'))
    expect(strip.filter((el) => getComputedStyle(el).display !== 'none').map((el) => el.className)).toEqual(['thread-footer-blur-1', 'thread-footer-blur-1'])
  })

  it('the tokens drive the radius and the mask: no band hard-codes a blur', () => {
    // The token, on Glass's root, and its fallback agree.
    expect(BAND_BLUR_FILTER).toBe(`blur(var(--band-blur-size, ${BAND_BLUR_SIZE_PX}px))`)
    expect(BAND_CSS).toMatch(/html\[data-style="glass"\] \{\n {2}--band-blur-size: 12px;\n {2}--band-blur-solid: 40%;\n {2}--band-blur-clear: 100%;\n\}/)
    // Every lean layer rule (none gated by the classic switch) reads the tokens.
    const lean = [BAND_CSS, THREAD_FOOTER_FADE_CSS, SCROLL_EDGE_CSS]
      .join('\n')
      .split(/\n(?=[^\s])/)
      // Not the classic rules, nor the kit's own four (every other Style's: Terminal).
      .filter((r) => !r.startsWith('@') && !r.startsWith('[data-k2-thread-zen]') && /backdrop-filter: blur\(/.test(r) && !/(?<!:not\()\[data-glass-bands="classic"\]/.test(r))
    expect(lean.length).toBe(4) // the header band, the strip, the two scroll edges
    for (const rule of lean) {
      expect(rule).not.toMatch(/blur\(\d/)
      expect(rule).toContain(BAND_BLUR_FILTER)
      expect(rule).toMatch(/mask-image: linear-gradient\([^)]*var\(--band-blur-solid, 40%\), transparent var\(--band-blur-clear, 100%\)\)/)
    }
    expect(bandBlurMask('to top')).toBe('linear-gradient(to top, black 0%, black var(--band-blur-solid, 40%), transparent var(--band-blur-clear, 100%))')
    // The header's tall variants move where the blur is solid, through the token.
    expect(BAND_CSS).toContain('--band-blur-solid: calc((100% - var(--k2-blur-early)) * 0.4);')
    expect(BAND_CSS).toContain('--band-blur-solid: calc(var(--k2-blur-h) * 0.75);')
    // Tuned live on <html>, every band follows.
    stamp({ style: 'glass' }, PARTS)
    document.documentElement.style.setProperty('--band-blur-size', '7px')
    const band = render(<div><ProgressiveHeaderBlur /></div>).container.querySelector('.k2-header-blur') as HTMLElement
    band.dataset.scrolled = '1'
    expect(tokenBlur(7)).toContain(drawn(band)[0])
  })
})

// A blur that fades by a mask loses the fade straight inside a rounded clip in
// Chromium, so each one sits in a box marked for it (corners-squircle.test.ts).
// A new one drawn some other way would slip past that check.
it('guard: every layer that blurs what is behind it and fades by a mask is one of the bands', () => {
  const overrides = readFileSync(resolve(__dirname, '../../../../styles/glass/overrides.css'), 'utf8')
  const fading = [globals, overrides, THREAD_FOOTER_FADE_CSS, SCROLL_EDGE_CSS]
    .flatMap((css) => Array.from(css.replace(/\/\*[\s\S]*?\*\//g, ' ').matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => ({ selector: m[1].trim(), body: m[2] })))
    .filter((r) => /backdrop-filter:\s*(?!none)\S/.test(r.body) && /mask(?:-image)?:\s*(?!none)\S/.test(r.body))
    .map((r) => r.selector)
  expect(fading.length).toBeGreaterThan(4)
  expect(fading.filter((s) => !/\.(?:k2-header-blur|thread-footer-blur|k2-edge-blur)-\d/.test(s))).toEqual([])
})

describe("dev's classic switch", () => {
  it('reads the stored choice in dev only; production never reads it', () => {
    const read = vi.fn(() => 'classic')
    expect(readGlassBandsMode(false, read)).toBe('lean')
    expect(read).not.toHaveBeenCalled()
    expect(readGlassBandsMode(true, read)).toBe('classic')
    expect(readGlassBandsMode(true, () => null)).toBe('lean')
    expect(readGlassBandsMode(true, () => 'nope')).toBe('lean')
    expect(readGlassBandsMode(true, () => { throw new Error('blocked') })).toBe('lean')
    expect(bandBlurLayerCount('classic')).toBe(4)
    expect(bandBlurLayerCount('lean')).toBe(1)
  })

  it('in a dev build, classic brings back the four layers on every band (2/6/12/24, the Garden strip 1/4/10/20)', async () => {
    localStorage.setItem(GLASS_BANDS_KEY, 'classic')
    vi.resetModules()
    const m = await import('./glassBands')
    expect(m.GLASS_BANDS).toBe('classic')
    expect(m.BAND_BLUR_LAYER_COUNT).toBe(4)
    expect(document.documentElement.getAttribute(GLASS_BANDS_ATTR)).toBe('classic')
    const fresh: Parts = {
      ProgressiveHeaderBlur: (await import('./ProgressiveHeaderBlur')).ProgressiveHeaderBlur,
      ScrollEdgeFrame: (await import('./ScrollEdgeFade')).ScrollEdgeFrame,
      ThreadFooterFade: (await import('@/components/Thread/ThreadZenKit')).ThreadFooterFade,
      kit: (await import('@/components/Thread/ThreadZenKit')).THREAD_FOOTER_FADE_CSS,
      edge: (await import('./ScrollEdgeFade')).SCROLL_EDGE_CSS,
    }
    const all = drawAll({ style: 'glass', classic: true }, fresh)
    const phone = ['blur(2px)', 'blur(6px)', 'blur(12px)', 'blur(24px)']
    expect(all).toEqual({
      header: phone,
      headerEarly: phone,
      headerHeavy: phone,
      footer: phone,
      footerInGarden: ['blur(1px)', 'blur(4px)', 'blur(10px)', 'blur(20px)'],
      edgeTop: phone,
      edgeBottom: phone,
    })
  })

  it('a production build ignores it: one blur, and <html> is left alone', async () => {
    localStorage.setItem(GLASS_BANDS_KEY, 'classic')
    vi.stubEnv('DEV', false)
    vi.resetModules()
    const m = await import('./glassBands')
    expect(m.GLASS_BANDS).toBe('lean')
    expect(m.BAND_BLUR_LAYER_COUNT).toBe(1)
    expect(document.documentElement.hasAttribute(GLASS_BANDS_ATTR)).toBe(false)
    const Header = (await import('./ProgressiveHeaderBlur')).ProgressiveHeaderBlur
    const band = render(<div><Header /></div>).container.querySelector('.k2-header-blur') as HTMLElement
    expect(band.querySelectorAll('[class^="k2-header-blur-"]')).toHaveLength(1)
  })
})

describe('Terminal and reduced transparency: as before', () => {
  const none = (all: Record<string, string[]>): void => {
    for (const [band, filters] of Object.entries(all)) expect(filters, band).toEqual([])
  }
  it("Terminal: no blur on the header or the edges; the message box's strip keeps the kit's four", () => {
    const all = drawAll({ style: 'terminal' })
    const kit = ['blur(1px)', 'blur(4px)', 'blur(10px)', 'blur(20px)']
    expect(all.footer).toEqual(kit)
    expect(all.footerInGarden).toEqual(kit)
    delete all.footer
    delete all.footerInGarden
    none(all)
  })
  it("Glass's no-blur fallback (data-frost=\"tile\") draws none outside a Garden", () => {
    // In a Garden the strip follows the kit's own reduced-transparency and
    // no-backdrop-filter blocks (below), as before.
    const all = drawAll({ style: 'glass', frost: 'tile' })
    delete all.footerInGarden
    none(all)
  })
  it('reduced transparency hides the strip\'s blur, in a Garden too', () => {
    const all = drawAll({ style: 'glass', reduced: true })
    expect(all.footer).toEqual([])
    expect(all.footerInGarden).toEqual([])
  })
})
