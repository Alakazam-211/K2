// The true curve on large pictures, measured in WebKit: the app's globals.css,
// compiled as the build does, around the app's own pictures. Their edge is
// traced by hit testing, which follows the clip, so no screenshot is needed.
//   - A picture from the size rule up has the curve's edge, at any app zoom.
//   - A smaller one keeps its matched corner; with the gate off, all are round.
//   - Turning it on moves and resizes nothing.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { webkit, type Browser, type Page } from 'playwright'
import { createElement as h, type ReactElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { MATCH, N, TRUE_CURVE_MIN_PX } from '../../shared/shape-calc.mjs'
import { HomeChatPersonAvatar } from '@/components/HomeChat/HomeChatGlyphs'
import { PresenceChip } from '@/components/Presence/PresenceChip'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { SQUIRCLE_STYLE } from '../test-utils/squircle-pick'
import { takesTrueCurve } from './true-curve'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '..')

async function appCss(classes: string[]): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const PHOTO = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="#7aa"/></svg>')
const SIZES = [40, TRUE_CURVE_MIN_PX, 56, 72]
const avatar = (size: number, iconUrl: string | null): ReactElement =>
  h(ProjectAvatar, { projectPath: '/srv/harbor', projectName: 'Harbor', projectColor: '#0f766e', iconUrl, size, fetchIcon: false })
const KINDS: [string, (size: number) => ReactElement][] = [
  ['agent-letter', (s) => avatar(s, null)],
  ['agent-photo', (s) => avatar(s, PHOTO)],
  ['person-initials', (s) => h(PresenceChip, { name: 'alice', role: 'owner', size: s, imageUrl: null })],
  ['person-photo', (s) => h(PresenceChip, { name: 'alice', role: 'member', size: s, imageUrl: PHOTO })],
  ['chat-person', (s) => h(HomeChatPersonAvatar, { username: 'alice', name: 'Alice', size: s })],
]
const MARKUP = renderToStaticMarkup(
  h(
    'div',
    { id: 'lab', style: { position: 'absolute', left: 12, top: 12, display: 'grid', gridTemplateColumns: `repeat(${SIZES.length}, 90px)`, gap: 10 } },
    ...KINDS.flatMap(([name, at]) => SIZES.map((s) => h('div', { key: `${name}-${s}`, 'data-lab': `${name}-${s}`, style: { width: s, height: s, position: 'relative' } }, at(s)))),
  ),
)
const classes = Array.from(new Set(Array.from(MARKUP.matchAll(/class="([^"]*)"/g), (m) => m[1].replace(/&amp;/g, '&').split(/\s+/)).flat()))

let browser: Browser
let page: Page
beforeAll(async () => {
  const css = await appCss(classes)
  browser = await webkit.launch()
  page = await browser.newPage({ viewport: { width: 900, height: 900 } })
  await page.setContent(
    `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" data-squircle-ready style="${SQUIRCLE_STYLE}"><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:0">${MARKUP}</body></html>`,
  )
})
afterAll(async () => {
  await browser?.close()
})

type Trace = { id: string; size: number; box: number[]; edge: number[]; radius: number; clip: boolean; hidden: boolean }
/** For each picture, how far in from its left side its edge is, in CSS px, at
 *  seven heights down to its middle (found by hit testing, to 0.02px). */
const HEIGHTS = [0.03, 0.06, 0.1, 0.15, 0.22, 0.3, 0.45]
const trace = (zoom = 1): Promise<Trace[]> =>
  page.evaluate(
    ([heights, z]) => {
      document.documentElement.style.zoom = String(z)
      const out = Array.from(document.querySelectorAll<HTMLElement>('#lab > [data-lab]'), (cell) => {
        const pic = cell.querySelector<HTMLElement>('[data-k2-avatar], [data-presence-chip] > span') as HTMLElement
        const b = pic.getBoundingClientRect()
        const on = (x: number, y: number): boolean => {
          const e = document.elementFromPoint(x, y)
          return !!e && (e === pic || pic.contains(e))
        }
        const edge = heights.map((f) => {
          const y = b.top + b.height * f
          let [out, inside] = [b.left - 0.5, b.left + b.width / 2]
          while (inside - out > 0.01 * z) {
            const mid = (out + inside) / 2
            if (on(mid, y)) inside = mid
            else out = mid
          }
          return (inside - b.left) / z
        })
        const s = getComputedStyle(pic)
        const corner = parseFloat(s.borderTopLeftRadius) * (s.borderTopLeftRadius.endsWith('%') ? b.width / 100 : 1)
        return { id: cell.dataset.lab as string, size: b.width / z, box: [b.x / z, b.y / z, b.width / z, b.height / z], edge, radius: Math.min(corner, b.width / 2), clip: s.clipPath !== 'none', hidden: s.overflowX === 'hidden' && s.overflowY === 'hidden' }
      })
      document.documentElement.style.zoom = ''
      return out
    },
    [HEIGHTS, zoom] as const,
  )
/** The same distances on the curve, and on a round corner of radius r. */
const onCurve = (size: number): number[] => HEIGHTS.map((f) => (size / 2) * (1 - (1 - Math.abs(1 - 2 * f) ** N) ** (1 / N)))
const onRound = (size: number, r: number): number[] => HEIGHTS.map((f) => (f * size >= r ? 0 : r - Math.sqrt(r * r - (r - f * size) ** 2)))
const worst = (a: number[], b: number[]): number => Math.max(...a.map((v, i) => Math.abs(v - b[i])))

describe('large pictures in WebKit', () => {
  it('guard: from the size rule up, the edge is the true curve, at 100% and zoomed', async () => {
    for (const zoom of [1, 1.25, 1.5]) {
      const rows = await trace(zoom)
      expect(rows).toHaveLength(KINDS.length * SIZES.length)
      for (const r of rows.filter((x) => takesTrueCurve(Math.round(x.size)))) {
        console.log(`EDGE ${r.id} at ${zoom}: ${worst(r.edge, onCurve(r.size)).toFixed(3)}px off the curve, ${worst(r.edge, onRound(r.size, (MATCH * r.size) / 2)).toFixed(2)}px off the matched corner`)
        expect([r.id, zoom, worst(r.edge, onCurve(r.size)) < 0.12]).toEqual([r.id, zoom, true])
      }
    }
  })

  it('guard: a smaller picture keeps its matched corner', async () => {
    const small = (await trace()).filter((x) => !takesTrueCurve(Math.round(x.size)))
    expect(small).toHaveLength(KINDS.length)
    for (const r of small) expect([r.id, r.clip, Math.abs(r.radius - (MATCH * r.size) / 2) < 0.01]).toEqual([r.id, false, true])
  })

  it('guard: off, every picture is the circle it was, and turning it on moves nothing', async () => {
    const on = await trace()
    for (const set of [(): void => document.documentElement.removeAttribute('data-squircle-ready'), (): void => document.documentElement.setAttribute('data-squircle', 'off')]) {
      await page.evaluate(set)
      const off = await trace()
      for (const r of off) expect([r.id, r.clip, r.radius]).toEqual([r.id, false, r.size / 2])
      expect(on.map((r) => [r.id, r.box])).toEqual(off.map((r) => [r.id, r.box]))
      expect(await page.evaluate(() => Array.from(document.querySelectorAll('[data-k2-true-curve-border]'), (e) => getComputedStyle(e).display))).toEqual(['none', 'none', 'none'])
      await page.evaluate(() => {
        document.documentElement.setAttribute('data-squircle', 'fallback')
        document.documentElement.setAttribute('data-squircle-ready', '')
      })
    }
    expect(await trace()).toEqual(on)
  })

  it('guard: with its clip missing or broken, a large picture is close to its matched corner, never square or gone', async () => {
    for (const bad of ['', 'nonsense(1px)', 'polygon()']) {
      await page.evaluate((v) => {
        for (const e of Array.from(document.querySelectorAll<HTMLElement>('[data-k2-true-curve]'))) {
          e.dataset.kept = e.style.getPropertyValue('--k2-true-curve')
          if (v) e.setAttribute('style', (e.getAttribute('style') as string).replace(/--k2-true-curve:[^;]*/, '--k2-true-curve:' + v))
          else e.style.removeProperty('--k2-true-curve')
        }
      }, bad)
      const rows = await trace()
      await page.evaluate(() => {
        for (const e of Array.from(document.querySelectorAll<HTMLElement>('[data-k2-true-curve]'))) e.style.setProperty('--k2-true-curve', e.dataset.kept as string)
      })
      for (const r of rows.filter((x) => takesTrueCurve(Math.round(x.size)))) {
        // No clip at all, so nothing is cut away; the rounded corner under it is
        // there, and an agent's photo is still held inside that corner.
        expect([bad, r.id, r.clip, Math.abs(r.radius - 0.9 * ((MATCH * r.size) / 2)) < 0.01]).toEqual([bad, r.id, false, true])
        if (r.id.startsWith('agent')) expect([bad, r.id, r.hidden]).toEqual([bad, r.id, true])
      }
    }
    for (const r of (await trace()).filter((x) => takesTrueCurve(Math.round(x.size)))) expect([r.id, worst(r.edge, onCurve(r.size)) < 0.12]).toEqual([r.id, true])
  })

  it("guard: an agent's border is drawn on the curve in its own colour, and its room is kept", async () => {
    const r = await page.evaluate(() => {
      const pic = document.querySelector('[data-lab="agent-photo-72"] [data-k2-avatar]') as HTMLElement
      const line = pic.querySelector('[data-k2-true-curve-border]') as SVGElement
      const [a, b, img] = [pic.getBoundingClientRect(), line.getBoundingClientRect(), (pic.querySelector('img') as HTMLElement).getBoundingClientRect()]
      const s = getComputedStyle(pic)
      return { border: s.borderTopWidth, room: s.paddingTop, shown: getComputedStyle(line).display, fill: getComputedStyle(line.querySelector('path') as Element).fill, same: [b.x - a.x, b.y - a.y, b.width - a.width, b.height - a.height], img: [img.x - a.x, img.width] }
    })
    expect(r).toEqual({ border: '0px', room: '2px', shown: 'block', fill: 'rgb(15, 118, 110)', same: [0, 0, 0, 0], img: [2, 68] })
  })
})
