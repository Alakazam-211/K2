// Glass's frost layers in the real engine: full Chromium, the one that draws
// corner-shape. Each layer is put where the app has it, far from the page's top
// left, filled, and read back pixel by pixel against the curve's own equation.
//
// A unit test can't see this: the stylesheet was well formed, and Chromium drew
// its clip with the bottom right corner in the wrong place, which cut a slanted
// piece out of a ticket's discussion and half its Send button.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { chromium, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { SQUIRCLE_STYLE } from '../../test-utils/squircle-pick'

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
  return compiler.build([]).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const OLD = process.env.FROST_LAYERS_OLD_RULE ? '.layer { clip-path: border-box !important }' : ''
const FILL = '<i style="position:absolute;inset:0;background:rgb(255,0,255)"></i>'
// A band as the Thread's: a blur that fades out, over what scrolls under it.
const FROST = '<i style="position:absolute;inset:0;background:rgb(255,0,255)"></i><i style="position:absolute;inset:0;backdrop-filter:blur(12px)"></i>'
// The same in the plain rectangle a Thread keeps its bands in (data-band-ground).
const GROUND = `<div data-band-ground="" style="position:absolute;inset:0;overflow:hidden">${FROST}</div>`
// The two bodies clip their overflow in the app's markup as well.
const APP = ';overflow:hidden'
const layer = (attrs: string, inner: string, style = ''): string => `<div ${attrs.includes('class=') ? attrs.replace('class="', 'class="layer ') : `class="layer" ${attrs}`} data-probe style="position:relative;width:100%;height:100%${style}">${inner}</div>`
// Its tile, with a 1px edge, and a bar over the foot. A material: the app's own rule gives it the corner; its edge isn't drawn, so only the layer is measured.
const CLIPS = (inner: string, bar = 0): string => `<div data-material="tile" style="position:absolute;inset:${-1 - bar}px -1px -1px;overflow:hidden;border-radius:var(--radius-box)"><div style="position:absolute;inset:${1 + bar}px 1px 1px">${inner}</div></div>`
const HOME = (inner: string): string => `<div data-home-chat-tile data-material="tile" data-clip="" style="width:100%;height:100%">${layer('data-home-chat-pane=""', inner)}</div>`
const LAYERS: Record<string, (inner: string) => string> = {
  'a tile’s foot': (i) => layer('class="k2-tile-foot"', i),
  'a tile’s foot, in a tile that clips too': (i) => CLIPS(layer('class="k2-tile-foot"', i), 60),
  'a tile’s whole content': (i) => layer('class="k2-tile-clip"', i),
  'a tile’s whole content, in a tile that clips too': (i) => CLIPS(layer('class="k2-tile-clip"', i)),
  'the body under the tabs': (i) => `<div data-tab-group-index="0" data-material="tile" style="width:100%;height:100%">${layer('data-toast-host="workspace"', i, APP)}</div>`,
  'a split pane’s body': (i) => `<div data-pane-group-id="p" data-material="tile" style="width:100%;height:100%">${layer('data-toast-host="pane"', i, APP)}</div>`,
  // The tile alone cuts a Home chat to its curve, as the app marks it up; and again with the window's own clips round it.
  'a Home chat': (i) => HOME(i),
  'a Home chat, in a box that clips too': (i) => `<div data-material="tile" style="position:absolute;inset:-6px;overflow:hidden;border-radius:calc(var(--radius-box) + 6px)"><div style="position:absolute;inset:6px">${HOME(i)}</div></div>`,
}

describe.each([1, 1.5, 2])('Glass’s frost layers at a device scale of %s', (scale) => {
  let browser: Browser
  let page: Page
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: [`--force-device-scale-factor=${scale}`, '--window-size=1400,1000', '--hide-scrollbars'] })
    page = await (await browser.newContext({ viewport: null })).newPage()
    await page.setContent(`<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="native" style="${SQUIRCLE_STYLE}"><head><style>${await appCss()}</style><style>body{margin:0!important;background:rgb(0,255,0)!important} #at *{box-shadow:none} #at [data-material]{border-color:transparent!important;outline:none!important} #at [data-material]::before,#at [data-material]::after{display:none!important} ${OLD}</style></head><body><div id="at" style="position:absolute;left:940px;top:420px;width:340px;height:300px"></div></body></html>`)
    expect(await page.evaluate(() => CSS.supports('corner-shape', 'superellipse(1.6)'))).toBe(true)
  }, 120_000)
  afterAll(async () => browser?.close())

  for (const base of [0, 16, 28])
    for (const name of Object.keys(LAYERS))
      it(`guard: ${name} is whole, and keeps its blur inside the curve, at Corners ${base}`, async () => {
        for (const inner of [FILL, FROST, GROUND]) {
          const box = await page.evaluate(([html, base]) => {
            document.documentElement.style.setProperty('--radius-base', `${base}px`)
            document.getElementById('at')!.innerHTML = html as string
            const el = document.querySelector<HTMLElement>('[data-probe]')!
            // What is round it stays out of the picture: only the layer is measured.
            for (let p = el.parentElement; p && p.id !== 'at'; p = p.parentElement) p.style.setProperty('background', 'none', 'important')
            el.style.setProperty('background', 'none', 'important')
            const r = el.getBoundingClientRect(), s = getComputedStyle(el)
            return { x: r.x, y: r.y, w: r.width, h: r.height, shape: s.getPropertyValue('corner-bottom-right-shape'), k: parseFloat(s.getPropertyValue('--corner-k')), r: [s.borderTopLeftRadius, s.borderTopRightRadius, s.borderBottomRightRadius, s.borderBottomLeftRadius].map(parseFloat) }
          }, [LAYERS[name](inner), base] as const)
          expect(box.shape).toMatch(/superellipse/)
          if (base === 16) expect(Math.max(...box.r)).toBeGreaterThan(8)
          const clip = { x: box.x - 8, y: box.y - 8, width: box.w + 16, height: box.h + 16 }
          // Read here, not in the page: the picture's pixels, straight from the PNG.
          const img = PNG.sync.read(await page.screenshot({ clip }))
          const px = img.data, per = img.width / clip.width, n = 2 ** box.k
          let missing = 0, past = 0
          for (let j = 0; j < img.height; j++) for (let i = 0; i < img.width; i++) {
            const x = (i + 0.5) / per + clip.x - box.x, y = (j + 0.5) / per + clip.y - box.y
            const left = x < box.w / 2, up = y < box.h / 2, r = box.r[up ? (left ? 0 : 1) : left ? 3 : 2]
            // How far inside the outline, px: from the sides, then from the corner's curve.
            let d = Math.min(x, y, box.w - x, box.h - y)
            const u = r ? 1 - (left ? x : box.w - x) / r : 0, v = r ? 1 - (up ? y : box.h - y) / r : 0
            if (u > 0 && v > 0 && d > 0) d = Math.min(d, (1 - (u ** n + v ** n) ** (1 / n)) * r)
            const at = (j * img.width + i) * 4, bare = px[at] < 40 && px[at + 1] > 215 && px[at + 2] < 40
            if (d > 1.5 && bare) missing++
            if (d < -1.5 && !bare) past++
          }
          const off = { missing, past }
          const as = inner === FILL ? 'filled' : inner === FROST ? 'frosted' : 'frosted, in a band’s group'
          expect([as, off]).toEqual([as, { missing: 0, past: 0 }])
        }
      })
})
