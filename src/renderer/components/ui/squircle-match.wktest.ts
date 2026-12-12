// Matched corners in the real engine: the app's globals.css, compiled as the
// build does, around the app's own components, in headless WebKit (the desktop
// webview's engine).
//   - The percentage rule (corners-squircle-match.css) only suits a square: on
//     anything wider it draws an oval corner. So every selector in it is
//     measured here, in every variant, and a selector with no element fails.
//   - The shared Button's corner follows its own height at every size, and a
//     label on two lines keeps a one-line button's corner.
// Computed sizes only: headless WebKit on the build Macs returns empty
// screenshots.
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
import { SQUIRCLE_MATCH } from '../../../../scripts/squircle-svg.mjs'
import { PresenceChip, PresenceMoreChip } from '../Presence/PresenceChip'
import { PageTab } from '../TopBar/PageTab'
import { Button } from './Button'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, ' ')
const MATCH_CSS = strip(readFileSync(resolve(renderer, 'corners-squircle-match.css'), 'utf8'))
const EXCLUDE = ':not([data-zen-root], :is([data-zen-root], .xterm, .cm-editor, .textLayer, .annotationLayer) *)'

async function appCss(classes: string[]): Promise<string> {
  const file = resolve(renderer, 'globals.css')
  const compiler = await compile(readFileSync(file, 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, '')
}

/** The selectors that draw a corner as a percentage of the box, on the box itself. */
function percentSubjects(): string[] {
  const out: string[] = []
  for (const m of MATCH_CSS.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!/var\(--corner-match\) \* 50%/.test(m[2]) || /::(before|after)/.test(m[1])) continue
    const body = m[1].trim().replace(/\s+/g, ' ').replace('html[data-style="glass"][data-squircle="fallback"][data-squircle-ready] ', '').replace(EXCLUDE, '').trim()
    const list = body.startsWith(':is(') ? body.slice(4, -1) : body
    let depth = 0
    let cur = ''
    for (const ch of `${list},`) {
      if (ch === '(' || ch === '[') depth++
      else if (ch === ')' || ch === ']') depth--
      if (ch === ',' && depth === 0) {
        out.push(cur.trim())
        cur = ''
      } else cur += ch
    }
  }
  return out
}

const tab = (extra: Record<string, unknown> = {}, kids: unknown = 'Workspaces'): ReactElement =>
  h(PageTab, { selected: false, onSelect: () => {}, title: 'Workspaces', children: kids, ...extra } as never)
const box = (attrs: Record<string, unknown>, ...kids: unknown[]): ReactElement => h('div', attrs, ...(kids as ReactElement[]))

/** One of everything the percentage rule names, in each variant the app draws. */
const SQUARES: ReactElement = box(
  {},
  // Page tabs: an icon, a label, a count, selected; loose, in the top bar's
  // capsule, in Thread view's floating capsule and in a tile's small picker.
  tab(),
  tab({ selected: true, badge: 12 }),
  box({ 'data-page-tabs': '', 'data-nav-group': '' }, tab({ key: 1 }), tab({ key: 2, selected: true })),
  box({ 'data-page-tabs': '', 'data-k2-float': 'capsule' }, tab({ key: 1 }), tab({ key: 2, selected: true })),
  box({ 'data-page-tabs': '', 'data-tab-mode': 'switch' }, tab({ key: 1 })),
  box({ 'data-page-tabs': '', 'data-tab-mode': 'switch', 'data-tab-size': 'sm' }, tab({ key: 1 })),
  // The pencil and eye; the tab strip's buttons (a strip is 36px tall).
  box({ 'data-mode-toggle': 'viewer' }, h('button', { key: 1, className: 'flex h-5 w-5 items-center justify-center', 'aria-pressed': true })),
  box({ 'data-top-bar-cluster': '' }, box({ key: 1, 'data-mode-toggle': 'viewer' }, h('button', { key: 1, className: 'flex h-5 w-5 items-center justify-center' }))),
  box(
    { 'data-room-tab-bar': '', className: 'flex h-9 items-center' },
    h('button', { key: 1, 'data-tab-add': '', className: 'flex h-full w-9 flex-shrink-0 items-center justify-center border-x' }),
    h('button', { key: 2, className: 'flex h-full w-9 flex-shrink-0 items-center justify-center' }),
  ),
  // The message bar's send and +. Its + is 26px tall and narrower by itself.
  box(
    { 'data-k2-thread-zen': '' },
    h('button', { key: 1, 'data-zen-send': '', className: 'flex flex-shrink-0', style: { width: 26, height: 26, borderRadius: 999 } }),
    h('button', { key: 2, 'data-thread-plus': '', 'data-compose-attach': '', className: 'flex flex-shrink-0', style: { width: 26, height: 26, borderRadius: 7 } }),
  ),
  // Pictures.
  ...[16, 20, 32, 48, 72].flatMap((px) => [
    h('span', { key: `a${px}`, 'data-k2-avatar': '', className: 'flex flex-shrink-0', style: { width: px, height: px } }),
    h('span', { key: `h${px}`, 'data-home-chat-avatar': 'initials', className: 'flex flex-shrink-0', style: { width: px, height: px } }),
    h('span', { key: `f${px}`, 'data-k2-float-picture': '', className: 'flex-shrink-0 block', style: { width: px, height: px } }),
    h(PresenceChip, { key: `p${px}`, name: 'alice', role: 'member', size: px, you: px === 20 }),
    h(PresenceMoreChip, { key: `m${px}`, count: 12, size: px }),
  ]),
  h('span', { className: 'lv-av', style: { display: 'inline-flex', width: 20, height: 20 } }, 'A'),
  h('input', { type: 'checkbox', className: 'k2-checkbox' }),
  h('input', { type: 'radio', className: 'k2-radio' }),
)

const LABEL = 'Rename'
const LONG = 'A label long enough to wrap on to a second line'
/** [id, the Button's props, its label, its height when that isn't one line + padding] */
const BUTTONS: [string, Record<string, unknown>, string][] = [
  ['sm', {}, LABEL],
  ['sm-accent', { variant: 'accent' }, LABEL],
  ['sm-danger', { variant: 'danger' }, LABEL],
  ['sm-tall-type', { className: 'leading-[1.8]' }, LABEL],
  ['md', { size: 'md' }, LABEL],
  ['md-accent', { size: 'md', variant: 'accent' }, LABEL],
  ['md-tight', { size: 'md', className: 'leading-[1.4]' }, LABEL],
  ['h7', { className: 'h-7 py-0 text-[12px]' }, LABEL],
  ['h8', { className: 'h-8' }, LABEL],
  ['h9', { className: 'h-9' }, LABEL],
  ['h30', { className: 'h-[30px] text-[13px]' }, LABEL],
  ['h34', { className: 'h-[34px]' }, LABEL],
  ['min8', { size: 'md', className: 'min-h-8' }, LABEL],
  ['square', { className: 'h-8 w-8 p-0!' }, '+'],
]
const wrap = { whiteSpace: 'normal', width: 150 }
const TWO_LINES: [string, string, Record<string, unknown>][] = [
  ['sm-two', 'sm', { style: wrap }],
  ['md-two', 'md', { size: 'md', style: wrap }],
]
const labButtons = box(
  { id: 'buttons', style: { display: 'flex', flexDirection: 'column', alignItems: 'flex-start', gap: 8, fontSize: 13, lineHeight: 1.5 } },
  ...BUTTONS.map(([id, props, label]) => h(Button, { key: id, id, ...props }, label)),
  ...TWO_LINES.map(([id, , props]) => h(Button, { key: id, id, ...props }, LONG)),
)

const markup = renderToStaticMarkup(box({}, box({ id: 'squares' }, SQUARES), labButtons))
const classes = Array.from(new Set(Array.from(markup.matchAll(/class="([^"]*)"/g), (m) => m[1].replace(/&amp;/g, '&').split(/\s+/)).flat()))

let browser: Browser
let css: string
let page: Page
beforeAll(async () => {
  css = await appCss(classes)
  browser = await webkit.launch()
  page = await browser.newPage({ viewport: { width: 900, height: 1600 } })
  await page.setContent(
    `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" data-squircle-ready><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:0">${markup}</body></html>`,
  )
})
afterAll(async () => {
  await browser?.close()
})

type Box = { id: string; w: number; h: number; r: string }
const buttons = (): Promise<Record<string, Box>> =>
  page.evaluate(() =>
    Object.fromEntries(
      Array.from(document.querySelectorAll<HTMLElement>('#buttons button'), (b) => [b.id, { id: b.id, w: b.offsetWidth, h: b.getBoundingClientRect().height, r: getComputedStyle(b).borderTopLeftRadius }]),
    ),
  )

describe('matched corners in WebKit', () => {
  it('guard: everything the percentage rule names is as wide as it is tall, in every variant', async () => {
    const subjects = percentSubjects()
    expect(subjects.length).toBeGreaterThan(6)
    const rows = await page.evaluate(
      (list) =>
        list.map((sel) => ({
          sel,
          sizes: Array.from(document.querySelectorAll<HTMLElement>(`#squares :is(${sel})`), (e) => {
            const b = e.getBoundingClientRect()
            return [Math.round(b.width * 100) / 100, Math.round(b.height * 100) / 100, getComputedStyle(e).borderTopLeftRadius] as [number, number, string]
          }),
        })),
      subjects,
    )
    for (const { sel, sizes } of rows) {
      expect([sel, sizes.length > 0]).toEqual([sel, true])
      for (const [w, height, r] of sizes) {
        expect([sel, w, height, w > 0 && Math.abs(w - height) < 0.51]).toEqual([sel, w, height, true])
        expect([sel, r]).not.toEqual([sel, '0px'])
      }
    }
  })

  it('guard: a page tab with a label is the same 24px circle in Glass as one with an icon', async () => {
    const sizes = await page.evaluate(() => Array.from(document.querySelectorAll<HTMLElement>('#squares [data-page-tab]'), (e) => [e.textContent, e.offsetWidth, e.offsetHeight]))
    expect(sizes.length).toBeGreaterThan(6)
    for (const [text, w, height] of sizes) expect([text, w, height === w]).toEqual([text, w, true])
  })

  it('guard: the shared Button draws the share of half its height at every size', async () => {
    expect(await page.evaluate(() => CSS.supports('height: 1lh'))).toBe(true)
    const b = await buttons()
    for (const [id] of BUTTONS) {
      const { h: height, r } = b[id]
      expect([id, height > 20 && height < 40]).toEqual([id, true])
      // Never more than half a pixel of radius out: a sixth of a pixel at the curve.
      expect([id, height, r, Math.abs(parseFloat(r) - (SQUIRCLE_MATCH * height) / 2) < 0.5]).toEqual([id, height, r, true])
    }
  })

  it('guard: a label on two lines keeps the corner of a one-line button', async () => {
    const b = await buttons()
    for (const [id, one] of TWO_LINES) {
      expect([id, b[id].h > b[one].h + 10]).toEqual([id, true])
      expect([id, b[id].r]).toEqual([id, b[one].r])
    }
  })
})
