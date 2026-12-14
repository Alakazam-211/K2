// The Glass bands' blur fades out in the real engine: full Chromium, with its
// own corner shapes. Inside a layer that cuts to a curve, Chromium dropped the
// band's mask and the blur ended in a hard line through the text. The computed
// styles were right, so only the pixels tell.
//
// What scrolls under each band is upright stripes: a blur greys them, the fade
// lets them back. Each band in a rounded layer is held to the same band in no
// rounded layer at all.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { chromium, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { createElement as h } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { SQUIRCLE_STYLE } from '../../test-utils/squircle-pick'
import { THREAD_FOOTER_FADE_CSS, ThreadFooterFade } from '../Thread/ThreadZenKit'
import { ProgressiveHeaderBlur } from './ProgressiveHeaderBlur'
import { ScrollEdgeFrame } from './ScrollEdgeFade'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return compiler.build(['relative', 'absolute', 'inset-0', 'h-full', 'overflow-y-auto']).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const STRIPES = '<div style="height:2000px;background:repeating-linear-gradient(90deg,black 0 4px,white 4px 8px)"></div>'
const LIST = `<div data-list style="position:absolute;inset:0;overflow:auto">${STRIPES}</div>`
const FILLS = 'position:relative;width:100%;height:100%'
const PLAIN = 'inset(0)'
const header = renderToStaticMarkup(h(ProgressiveHeaderBlur)).replace('<div ', '<div data-scrolled="1" ')
const foot = `<div data-k2-thread-zen="" style="position:absolute;left:0;right:0;bottom:0;height:40px">${renderToStaticMarkup(h(ThreadFooterFade, {}))}</div>`
const edges = renderToStaticMarkup(h(ScrollEdgeFrame, { className: 'h-full', scrollClassName: 'overflow-y-auto', children: 'ROWS' }))
  .replace('data-scroll-edges=""', 'data-scroll-edges="" data-edge-top="1" data-edge-bottom="1"')
  .replace('>ROWS<', `>${STRIPES}<`)
const THREAD = LIST + header + foot

/** The rounded layers a band sits in, marked up as the app marks them. */
const LAYERS: Record<string, { in: (inner: string) => string; ground: boolean }> = {
  'the body under the tabs': { ground: true, in: (i) => `<div data-tab-group-index="0" data-material="tile" style="${FILLS}"><div data-toast-host="workspace" style="${FILLS};overflow:hidden">${i}</div></div>` },
  'a split pane’s body': { ground: true, in: (i) => `<div data-pane-group-id="p" data-material="tile" style="${FILLS}"><div data-toast-host="pane" style="${FILLS};overflow:hidden">${i}</div></div>` },
  'a tile’s whole content': { ground: true, in: (i) => `<div data-material="tile" data-clip="" style="${FILLS}"><div class="k2-tile-clip" style="${FILLS}">${i}</div></div>` },
  'a tile’s foot': { ground: true, in: (i) => `<div data-material="tile" data-clip="" style="${FILLS}"><div class="k2-tile-foot" style="${FILLS}">${i}</div></div>` },
  // Its header band sits straight in the pane.
  'a Home chat': { ground: false, in: (i) => `<div data-home-chat-tile data-material="tile" data-clip="" style="${FILLS}"><div data-home-chat-pane="" style="${FILLS}">${i}</div></div>` },
  'a dialog': { ground: true, in: (i) => `<div role="dialog" data-material="float" style="${FILLS};overflow:hidden;border-radius:var(--radius-box)">${i}</div>` },
}
/** Each band: what is drawn, the element the blur is on, and the end its bar is at. */
const BANDS = {
  'the header': { html: THREAD, blur: '.k2-header-blur-1', bar: 'top' },
  'the foot': { html: THREAD, blur: '.thread-footer-blur-1', bar: 'bottom' },
  'a list’s top edge': { html: edges, blur: '[data-scroll-edge="top"] > .k2-edge-blur-1', bar: 'top' },
  'a list’s bottom edge': { html: edges, blur: '[data-scroll-edge="bottom"] > .k2-edge-blur-1', bar: 'bottom' },
} as const
type Band = keyof typeof BANDS

/** How far past the plain band a fade may step, of 255. At 2x the plain band's
 *  own largest step is 10 (12 when it was four blurs), and a blur cut off at its
 *  edge steps by over 230. */
const SLACK = 6

describe.each([1, 2])('Glass’s bands fade out in a rounded layer, at a device scale of %s', (scale) => {
  let browser: Browser
  let page: Page

  /** The largest change in how sharp the stripes are, from one row of pixels to
   *  the next, over a band and what is just past it; and how sharp they are at its bar. */
  async function fade(html: string, band: Band, look: 'light' | 'dark', zoom: number, scrollTop: number): Promise<{ step: number; atBar: number; past: number }> {
    const { blur, bar } = BANDS[band]
    const box = await page.evaluate(([html, blur, look, zoom, scrollTop]) => {
      const d = document.documentElement
      d.dataset.scheme = look as string
      d.dataset.palette = look === 'light' ? 'veil' : 'obsidian'
      d.style.setProperty('zoom', String(zoom))
      d.style.setProperty('--z', String(zoom))
      const at = document.getElementById('at')!
      at.innerHTML = html as string
      at.querySelector<HTMLElement>('[data-scroll-edges-list], [data-list]')!.scrollTop = scrollTop as number
      const r = at.querySelector(blur as string)!.getBoundingClientRect()
      return { x: r.x, y: r.y, w: r.width, h: r.height }
    }, [html, blur, look, zoom, scrollTop] as const)
    const img = PNG.sync.read(await page.screenshot({ clip: { x: Math.round(box.x + box.w / 2 - 50), y: Math.round(box.y) - 12, width: 100, height: Math.round(box.h) + 24 } }))
    const rows: number[] = []
    for (let j = 0; j < img.height; j++) {
      const v = Array.from({ length: img.width }, (_, i) => img.data[(j * img.width + i) * 4 + 1]).sort((a, b) => a - b)
      rows.push(v[Math.floor(v.length * 0.9)] - v[Math.floor(v.length * 0.1)])
    }
    if (bar === 'bottom') rows.reverse()
    // From inside the bar, where the blur is whole, to past the fade.
    const from = Math.round(12 * scale + 4 * scale * zoom)
    const run = rows.slice(from)
    return { step: Math.max(...run.slice(1).map((v, i) => Math.abs(v - run[i]))), atBar: rows[from], past: rows[rows.length - 2] }
  }

  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: [`--force-device-scale-factor=${scale}`, '--window-size=1500,1300', '--hide-scrollbars'] })
    page = await (await browser.newContext({ viewport: null })).newPage()
    // Far from the page's top left, in a box that clips to a curve too.
    await page.setContent(`<!doctype html><html data-style="glass" data-squircle="native" style="${SQUIRCLE_STYLE}"><head><style>${await appCss()}</style><style>${THREAD_FOOTER_FADE_CSS}</style><style>body{margin:0!important}</style></head><body><div data-material="tile" data-outer style="position:absolute;left:calc(640px / var(--z, 1));top:calc(380px / var(--z, 1));width:420px;height:320px;overflow:hidden;border-radius:28px"><div id="at" style="position:absolute;inset:8px"></div></div></body></html>`)
    expect(await page.evaluate(() => getComputedStyle(document.querySelector('[data-outer]')!).getPropertyValue('corner-top-left-shape'))).toMatch(/superellipse/)
  }, 120_000)
  afterAll(async () => browser?.close())

  for (const look of ['light', 'dark'] as const)
    for (const zoom of [0.5, 1, 1.25, 2])
      for (const band of Object.keys(BANDS) as Band[])
        it(`guard: ${band} fades in every rounded layer as it does in none, ${look}, at ${zoom * 100}%`, async () => {
          const { html } = BANDS[band]
          const ground = (i: string): string => (html === THREAD ? `<div data-band-ground="" style="${FILLS};overflow:hidden">${i}</div>` : i)
          // No rounded layer but the test's own box, which the plain rectangle takes out of it.
          const alone = await fade(`<div style="${FILLS};clip-path:${PLAIN}">${html}</div>`, band, look, zoom, 100)
          // It is a band at all: greyed at the bar, untouched past its end.
          expect(alone.atBar).toBeLessThan(60)
          expect(alone.past).toBeGreaterThan(150)
          for (const base of [0, 16, 28]) {
            await page.evaluate((b) => document.documentElement.style.setProperty('--radius-base', `${b}px`), base)
            for (const [name, layer] of Object.entries(LAYERS)) {
              const inner = layer.ground || html !== THREAD ? ground(html) : html
              for (const at of [40, 333]) {
                const got = await fade(layer.in(inner), band, look, zoom, at)
                expect([name, `Corners ${base}`, `scrolled ${at}`, got.step > alone.step + SLACK ? `a step of ${got.step}, alone ${alone.step}` : 'fades']).toEqual([name, `Corners ${base}`, `scrolled ${at}`, 'fades'])
                expect([name, 'greyed at the bar', got.atBar < 60]).toEqual([name, 'greyed at the bar', true])
              }
            }
          }
        }, 120_000)
})
