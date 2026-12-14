// The matched corner, measured in WebKit on the one-line controls beside a
// Button: text fields, tags, segmented controls and the name in Thread view's
// header, at every size the app draws. The app's globals.css, compiled as the build does, around the app's
// own components (the segmented control's markup is Segmented.tsx's).
//   - Each corner is the share of half the control's own measured height.
//   - Turning the corners on moves and resizes nothing.
//   - The Corners setting still squares a field at 0 and leaves it matched at 28.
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
import { SQUIRCLE_STYLE } from '../../test-utils/squircle-pick'
import { SQUIRCLE_MATCH } from '../../../../scripts/squircle-svg.mjs'
import { EDITOR_CSS } from '../Editor/editorCss'
import { Button } from './Button'
import { Input } from './Input'
import { BetaTag, Tag } from './Tag'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')

async function appCss(classes: string[]): Promise<string> {
  const file = resolve(renderer, 'globals.css')
  const compiler = await compile(readFileSync(file, 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return `${compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, '')}\n${EDITOR_CSS}`
}

const div = (attrs: Record<string, unknown>, ...kids: ReactElement[]): ReactElement => h('div', attrs, ...kids)
/** Names a control for the measurements; its kind is what the id starts with. */
const lab = (id: string): Record<string, string> => ({ 'data-lab': id })

const HAND = 'bg-[var(--color-bg)] border border-[var(--color-border)]'
const FIELDS: ReactElement[] = [
  ['field', {}],
  ['field-filled', { defaultValue: 'Harbor' }],
  ['field-mono', { className: 'w-full type-control font-mono', defaultValue: 'Harbor' }],
  ['field-number', { type: 'number', defaultValue: 12 }],
  ['field-password', { type: 'password', defaultValue: 'secret' }],
  ['field-email', { type: 'email' }],
  ['field-invalid', { 'aria-invalid': true, defaultValue: 'x' }],
  ['field-disabled', { disabled: true, defaultValue: 'x' }],
  ['field-h7', { className: 'h-7' }],
  ['field-h34', { className: '!type-name h-[34px] w-[220px] font-semibold' }],
].map(([id, props]) => h(Input, { key: id as string, ...lab(id as string), placeholder: 'Name', ...(props as object) } as never))
const DATES: ReactElement[] = ['date', 'time', 'datetime-local'].map((type) => h(Input, { key: type, ...lab(`date-${type}`), type, value: '', readOnly: true } as never))
/** Fields written by hand, in the padding and text classes the app uses. */
const BY_HAND: ReactElement[] = [
  ['hand-py-0', 'px-1 py-0 text-[13px] leading-tight'],
  ['hand-py-0.5', 'px-1 py-0.5 type-control'],
  ['hand-py-1', 'w-full px-2 py-1 text-[11px]'],
  ['hand-py-1-xs', 'px-2 py-1 text-xs font-mono'],
  ['hand-py-1.5', 'w-full px-2 py-1.5 type-control'],
  ['hand-py-1.5-xs', 'w-full pl-7 pr-2 py-1.5 text-xs'],
  ['hand-py-2', 'w-full px-3 py-2 text-sm'],
  ['hand-h6', 'h-6 px-2 text-xs'],
  ['hand-h7', 'w-full h-7 px-2 text-[11px]'],
].map(([id, cls]) => h('input', { key: id, ...lab(id), type: 'text', placeholder: 'Name', className: `${cls} ${HAND}` }))
const TAGS: ReactElement[] = [
  ...(['accent', 'muted', 'neutral', 'ok', 'warn', 'danger'] as const).map((tone) => h(Tag, { key: tone, tone, ...lab(`tag-${tone}`) } as never, 'Soon')),
  h(BetaTag, { key: 'beta', ...lab('tag-beta') } as never),
  h(Tag, { key: 'written', 'data-case': 'as-written', ...lab('tag-as-written') } as never, 'Paused'),
]
/** Segmented.tsx's markup, with its thumb placed on the first segment. */
const segmented = (id: string, className = ''): ReactElement =>
  h(
    'div',
    { key: id, ...lab(`track-${id}`), role: 'radiogroup', 'data-k2-chamfer': 'control', 'data-material': 'frost', 'data-frost-shape': 'pill', className: `k2-segmented ${className}` },
    h('span', { ...lab(`thumb-${id}`), 'aria-hidden': 'true', 'data-k2-chamfer': 'chip', className: 'k2-segment-thumb', style: { width: 60, transform: 'translateX(3px)' } }),
    ...['Round', 'Squircle'].map((label, i) =>
      h('button', { key: label, ...lab(`segment-${id}-${i}`), type: 'button', role: 'radio', 'aria-checked': i === 0, 'data-k2-segment': label, className: 'k2-segment no-drag' }, h('span', { className: 'k2-segment-label' }, label)),
    ),
  )
/** ThreadViewIdentity.tsx's markup: the picture over the name's object. */
const line = (text: string, size: string): ReactElement => h('span', { key: text, className: 'min-w-0 max-w-full truncate', style: { fontSize: `var(${size})`, lineHeight: 1.2 } }, text)
const identity = (id: string, ...lines: ReactElement[]): ReactElement =>
  div(
    { key: id, 'data-thread-view-identity': '', className: 'min-w-0 max-w-full flex items-center justify-center text-center flex-col' },
    h('span', { key: 'picture', 'data-k2-float-picture': '', className: 'flex-shrink-0 block', style: { width: 36, height: 36 } }),
    div({ key: 'name', ...lab(id), 'data-k2-float': 'name', 'data-k2-chamfer': 'control', 'data-material': 'frost', 'data-frost-shape': 'pill', className: 'min-w-0 max-w-full flex items-center flex-col' }, ...lines),
  )
const MARKUP = renderToStaticMarkup(
  div(
    { id: 'lab', style: { display: 'flex', flexDirection: 'column', alignItems: 'flex-start', gap: 8, width: 400, fontSize: 13, lineHeight: 1.5 } },
    h('input', { key: 'before', id: 'before' }),
    h(Button, { key: 'b', ...lab('button') } as never, 'Rename'),
    ...FIELDS,
    ...DATES,
    ...BY_HAND,
    // The flex column would stretch a tag's box to a block; a row draws it as it is.
    div({ key: 'tags', className: 'flex items-center gap-2' }, ...TAGS),
    div({ key: 'tag-in-text', className: 'type-row' }, h(BetaTag, { ...lab('tag-in-text') } as never)),
    segmented('plain'),
    div({ key: 'xs', className: 'text-xs' }, segmented('in-small-text')),
    div({ key: 'row', className: 'type-row' }, segmented('in-a-row')),
    div({ key: 'ed', className: 'ed-tab' }, segmented('editor', 'ed-modes')),
    identity('name-one-line', line('Harbor', '--type-lg')),
    identity('name-and-server', line('Harbor', '--type-lg'), line('studio.example.k2.dev', '--type-xs')),
  ),
)
const classes = Array.from(new Set(Array.from(MARKUP.matchAll(/class="([^"]*)"/g), (m) => m[1].replace(/&amp;/g, '&').split(/\s+/)).flat()))

let browser: Browser
let page: Page
beforeAll(async () => {
  const css = await appCss(classes)
  browser = await webkit.launch()
  page = await browser.newPage({ viewport: { width: 900, height: 1600 } })
  await page.setContent(
    `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" data-squircle-ready style="${SQUIRCLE_STYLE}"><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:0">${MARKUP}</body></html>`,
  )
})
afterAll(async () => {
  await browser?.close()
})

type Row = { id: string; x: number; y: number; w: number; h: number; r: number }
const measure = (): Promise<Row[]> =>
  page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLElement>('[data-lab]'), (e) => {
      const b = e.getBoundingClientRect()
      return { id: e.dataset.lab as string, x: b.x, y: b.y, w: b.width, h: b.height, r: Math.min(parseFloat(getComputedStyle(e).borderTopLeftRadius), b.width / 2, b.height / 2) }
    }),
  )
const want = (height: number): number => (SQUIRCLE_MATCH * height) / 2
/** Every control of a kind is matched: never more than half a pixel of radius
 *  out, a sixth of a pixel at the curve. Three kinds get three quarters, a
 *  fifth of a pixel at the curve: WebKit makes a date field, and a field on a
 *  line tighter than its font's own, up to 2px taller than their CSS, and it
 *  reuses the first track's corner for one that inherits another line height. */
const LOOSER = /^(date-|hand-py-0$|track-)/
const expectMatched = (rows: Row[], kind: RegExp, least: number): void => {
  const own = rows.filter((r) => kind.test(r.id))
  expect(own.length).toBeGreaterThanOrEqual(least)
  for (const r of own) console.log(`CORNER ${r.id}: ${r.h.toFixed(2)}px tall, corner ${r.r.toFixed(2)}, share ${want(r.h).toFixed(2)}, round ${(r.h / 2).toFixed(2)}`)
  for (const r of own) expect([r.id, r.h, r.r, Math.abs(r.r - want(r.h)) < (LOOSER.test(r.id) ? 0.75 : 0.5)]).toEqual([r.id, r.h, r.r, true])
}

describe('one-line controls in WebKit', () => {
  it('guard: a one-line field draws the share of half its height, in every type and by hand', async () => {
    expectMatched(await measure(), /^(field|date|hand)/, 20)
  })

  it('guard: a tag draws the share of half its height, in every tone', async () => {
    expectMatched(await measure(), /^tag/, 9)
  })

  it('guard: a segmented control draws it on its track, its thumb and its segments', async () => {
    const rows = await measure()
    expectMatched(rows, /^(track|thumb|segment)/, 16)
    for (const track of rows.filter((r) => r.id.startsWith('track-'))) {
      const name = track.id.slice('track-'.length)
      for (const inner of rows.filter((r) => r.id === `thumb-${name}` || r.id.startsWith(`segment-${name}-`))) {
        // Never the rounder corner, and the same 4px above, below and at the corner's end.
        expect([inner.id, inner.r < track.r]).toEqual([inner.id, true])
        expect([inner.id, Math.abs(inner.y - track.y - 4) < 0.1, Math.abs(track.y + track.h - inner.y - inner.h - 4) < 0.1]).toEqual([inner.id, true, true])
        // At 45 degrees the gap stays within half a pixel of 4.
        const atCorner = 4 * Math.SQRT2 - (track.r - inner.r) * (Math.SQRT2 - 1)
        console.log(`GAP ${inner.id}: sides 4.00, corner ${atCorner.toFixed(2)}`)
        expect([inner.id, Math.abs(atCorner - 4) < 0.55]).toEqual([inner.id, true])
      }
    }
  })

  it("guard: the name in Thread view's header, on one line and with its server's", async () => {
    const rows = await measure()
    expectMatched(rows, /^name/, 2)
    const [one, two] = ['name-one-line', 'name-and-server'].map((id) => rows.find((r) => r.id === id) as Row)
    expect(two.h).toBeGreaterThan(one.h + 10)
    expect(two.r).toBeGreaterThan(one.r + 3)
  })

  it('guard: turning matched corners on moves and resizes nothing', async () => {
    const on = await measure()
    await page.evaluate(() => document.documentElement.removeAttribute('data-squircle-ready'))
    const off = await measure()
    await page.evaluate(() => document.documentElement.setAttribute('data-squircle-ready', ''))
    const boxes = (rows: Row[]): unknown[] => rows.map(({ id, x, y, w, h: height }) => ({ id, x, y, w, height }))
    expect(boxes(on)).toEqual(boxes(off))
    // And off is today's: fully round ends.
    for (const r of off.filter((x) => /^(field|tag|track|thumb|segment|name)/.test(x.id))) expect([r.id, Math.abs(r.r - r.h / 2) < 0.01]).toEqual([r.id, true])
  })

  it('guard: a field and the Button beside it agree, and the Corners setting still works on both', async () => {
    const at = async (base: string | null): Promise<Record<string, Row>> => {
      await page.evaluate((v) => (v === null ? document.documentElement.style.removeProperty('--radius-base') : document.documentElement.style.setProperty('--radius-base', v)), base)
      return Object.fromEntries((await measure()).map((r) => [r.id, r]))
    }
    const square = await at('0px')
    const round = await at('28px')
    const normal = await at(null)
    for (const id of ['button', 'field', 'hand-py-1.5']) {
      expect([id, square[id].r]).toEqual([id, 0])
      expect([id, Math.abs(round[id].r - want(round[id].h)) < 0.5]).toEqual([id, true])
      expect([id, Math.abs(normal[id].r - want(normal[id].h)) < 0.5]).toEqual([id, true])
    }
    for (const id of ['track-plain', 'thumb-plain', 'tag-accent']) for (const v of [square, round]) expect([id, v[id].r]).toEqual([id, normal[id].r])
  })

  it('guard: a focused field keeps its own corner, so its ring follows it', async () => {
    await page.evaluate(() => (document.getElementById('before') as HTMLElement).focus())
    const r = await page.evaluate(() => {
      const e = document.querySelector('[data-lab="field"]') as HTMLElement
      const rest = getComputedStyle(e).borderTopLeftRadius
      e.focus()
      const s = getComputedStyle(e)
      return { rest, focused: s.borderTopLeftRadius, outline: s.outlineStyle }
    })
    expect(r.focused).toBe(r.rest)
    expect(r.outline).toBe('solid')
  })
})
