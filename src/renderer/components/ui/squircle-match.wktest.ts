// Matched corners in the real engine: the app's globals.css, compiled as the
// build does, around the app's own components, in headless WebKit (the desktop
// webview's engine).
//   - The percentage rule (corners-squircle-match.css) only suits a square: on
//     anything wider it draws an oval corner. So every selector in it is
//     measured here, in every variant, and a selector with no element fails.
//   - A corner inside another is never the rounder of the two.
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
import { SQUIRCLE_STYLE } from '../../test-utils/squircle-pick'
import { SQUIRCLE_MATCH } from '../../../../scripts/squircle-svg.mjs'
import { ZEN_STYLE_SHIELD } from '../../lib/zen/zen-style-shield'
import { PresenceChip, PresenceMoreChip } from '../Presence/PresenceChip'
import { MONITOR_CSS } from '../LiveView/timeline/monitorCss'
import { SessionAvatar } from '../SessionsPane/SessionRow'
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
  // The top bar's toggle and its ring, the sessions and the timeline's buttons live in their components' own files.
  const own = ['TopBar/nav-home-server.css', 'SessionsPane/sessions-pane.css'].map((f) => readFileSync(resolve(renderer, 'components', f), 'utf8'))
  return [compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own, MONITOR_CSS].join('\n')
}

/** The selectors that draw a corner as a percentage of the box, on the box itself. */
function percentSubjects(): string[] {
  const out: string[] = []
  for (const m of MATCH_CSS.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!/var\(--corner-match\) \* 50%/.test(m[2]) || /::(before|after)/.test(m[1])) continue
    let depth = 0
    let cur = ''
    for (const ch of `${m[1].trim().replace(/\s+/g, ' ')},`) {
      if (ch === '(' || ch === '[') depth++
      else if (ch === ')' || ch === ']') depth--
      if (ch === ',' && depth === 0) {
        out.push(cur.trim().replace(/^html\S* (?:body )?/, '').replace(EXCLUDE, ''))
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
  // A session's picture, in the pane's rows (26px) and the tray's (24px).
  ...[28, 36, 40].map((px) => h('button', { key: `call${px}`, 'data-call-round': '', style: { width: px, height: px } })),
  ...[{}, { 'data-size': 'sm' }, { 'data-play': '' }].map((size, i) => h(Button, { key: `transport${i}`, className: 'lv-tl-tb', ...size } as never)),
  h('button', { key: 'reply-cancel', 'data-reply-cancel': '', className: 'flex flex-shrink-0', style: { width: 24, height: 24, borderRadius: 999 } }),
  h('span', { key: 'file', 'data-zen-attachment': 'notes.md', className: 'inline-flex' }, h('button', { 'data-zen-soft-button': '', className: 'flex flex-shrink-0', style: { width: 18, height: 18, borderRadius: 999 } })),
  h('button', { key: 'sessions-new', 'data-sessions-icon-button': '' }),
  h('button', { key: 'sessions-more', 'data-session-more': '', style: { display: 'inline-flex' } }),
  ...['data-session-row', 'data-tray-row'].map((row) => box({ key: row, [row]: '' }, h(SessionAvatar, { item: { name: 'reviewer' }, color: 'var(--color-presence-1)' } as never))),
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
  // Taller than its minimum: its own padding counts, not the small size's.
  ['min8-tall', { size: 'md', className: 'min-h-8 text-[16px]' }, LABEL],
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
  // Written by hand: a bordered icon button, a filled one, and a colour swatch
  // (an empty button is a control, not a dot).
  h('button', { key: 'hand', id: 'hand', className: 'w-7 h-7 border' }, '+'),
  h('button', { key: 'hand-accent', id: 'hand-accent', className: 'w-6 h-6 bg-[var(--color-accent-fill)]' }, '+'),
  h('button', { key: 'swatch', id: 'swatch', className: 'w-5 h-5 rounded-[var(--radius-pill)]' }),
)
const BY_HAND = ['hand', 'hand-accent', 'swatch']

/** Corners inside corners, as the app nests them. data-outer and data-inner
 *  name each pair; data-ring marks a focus ring drawn by ::after. */
const pair = (name: string, outer: Record<string, unknown>, inner: ReactElement): ReactElement => box({ key: name, 'data-outer': name, ...outer }, inner)
const inner = (name: string, attrs: Record<string, unknown>): ReactElement => box({ 'data-inner': name, ...attrs }, 'x')
const bare = { width: 260, height: 120, boxSizing: 'border-box' }
const NESTED: ReactElement = box(
  { id: 'nested' },
  pair('segmented track and thumb', { className: 'k2-segmented relative', 'data-material': 'frost', 'data-frost-shape': 'pill', style: { width: 160, height: 29 } }, h('span', { 'data-inner': 'segmented track and thumb', className: 'k2-segment-thumb', style: { width: 60 } })),
  pair('menu and its row', { 'data-k2-menu': '', 'data-k2-menu-list': '', 'data-float': 'menu', 'data-material': 'frost', style: bare }, inner('menu and its row', { 'data-k2-menu-row': '', style: { height: 28 } })),
  pair('dialog and a card', { 'data-material': 'tile', 'data-floating': '', style: { ...bare, padding: 16 } }, inner('dialog and a card', { 'data-material': 'tile', style: { height: 60 } })),
  pair('card and a button', { 'data-material': 'tile', style: { ...bare, padding: 12 } }, h(Button, { 'data-inner': 'card and a button' } as never, LABEL)),
  pair('settings card and its first row', { 'data-material': 'tile', 'data-settings-card': '', style: bare }, inner('settings card and its first row', { className: 'k2-row-band' })),
  pair('column and the body under its tabs', { 'data-material': 'tile', 'data-tab-group-index': '0', style: bare }, inner('column and the body under its tabs', { 'data-toast-host': 'workspace' })),
  box({ 'data-k2-thread-zen': '', style: { '--zen-radius': 'var(--radius-thread)' } }, [
    pair('message box and send', { 'data-zen-compose-box': '', style: { ...bare, height: 40, padding: 6, borderRadius: 'calc(var(--zen-radius) + 4px)' } }, h('button', { 'data-inner': 'message box and send', 'data-zen-send': '', style: { width: 26, height: 26, borderRadius: 999 } })),
    pair('stash ear and its row', { style: { ...bare, padding: 4, borderRadius: 'var(--zen-drawer-radius, calc(var(--zen-radius) + 2px))' } }, inner('stash ear and its row', { 'data-stash-row': '', style: { borderRadius: 8 } })),
  ]),
)
/** Controls whose focus ring is drawn inside them. */
const RINGS: [string, ReactElement][] = [
  ['nav toggle', h('button', { 'data-ring': 'nav toggle', 'data-nav-toggle': '', 'data-k2-focus': '' })],
  ['search clear', h('button', { 'data-ring': 'search clear', 'data-k2-focus': '', className: 'w-6 h-6 rounded-[var(--radius-pill)]' }, '×')],
  ['menu row', box({ 'data-k2-menu': '', 'data-float': 'menu', 'data-material': 'frost', style: bare }, h('button', { 'data-ring': 'menu row', 'data-k2-focus': '', 'data-k2-menu-row': '', style: { width: 200, height: 28 } }))],
  ['tile you press', h('button', { 'data-ring': 'tile you press', 'data-k2-focus': '', 'data-material': 'tile', style: { width: 200, height: 60 } })],
]

const markup = renderToStaticMarkup(box({}, box({ id: 'squares' }, SQUARES), labButtons, NESTED, box({ id: 'rings' }, h('input', { id: 'before' }), ...RINGS.map(([, e]) => e))))
const classes = Array.from(new Set(Array.from(markup.matchAll(/class="([^"]*)"/g), (m) => m[1].replace(/&amp;/g, '&').split(/\s+/)).flat()))

let browser: Browser
let css: string
let page: Page
beforeAll(async () => {
  css = await appCss(classes)
  browser = await webkit.launch()
  page = await browser.newPage({ viewport: { width: 900, height: 1600 } })
  await page.setContent(
    `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" data-squircle-ready style="${SQUIRCLE_STYLE}"><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:0">${markup}</body></html>`,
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

  it('guard: a corner inside another is never the rounder of the two', async () => {
    const pairs = await page.evaluate(() => {
      const radius = (e: Element): number => {
        const b = e.getBoundingClientRect()
        const r = getComputedStyle(e).borderTopLeftRadius
        return Math.min(r.endsWith('%') ? (parseFloat(r) / 100) * b.width : parseFloat(r), b.width / 2, b.height / 2)
      }
      return Array.from(document.querySelectorAll('#nested [data-inner]'), (e) => {
        const name = e.getAttribute('data-inner') as string
        const o = document.querySelector(`#nested [data-outer="${name}"]`) as Element
        return { name, outer: radius(o), inner: radius(e), gap: e.getBoundingClientRect().top - o.getBoundingClientRect().top }
      })
    })
    expect(pairs.length).toBeGreaterThan(7)
    for (const p of pairs) {
      console.log(`PAIR ${p.name}: outer ${p.outer.toFixed(2)} inner ${p.inner.toFixed(2)} gap ${p.gap.toFixed(1)}`)
      expect([p.name, p.outer > 0 && p.inner > 0, p.inner <= p.outer + 0.05]).toEqual([p.name, true, true])
    }
  })

  it('guard: a focus ring drawn inside a control is never rounder than the control', async () => {
    for (const [name] of RINGS) {
      await page.evaluate(() => (document.getElementById('before') as HTMLElement).focus())
      await page.keyboard.press('Shift')
      const r = await page.evaluate((n) => {
        const e = document.querySelector(`[data-ring="${n}"]`) as HTMLElement
        e.focus()
        const b = e.getBoundingClientRect()
        const cap = Math.min(b.width, b.height) / 2
        return { on: e.matches(':focus-visible'), host: Math.min(parseFloat(getComputedStyle(e).borderTopLeftRadius), cap), ring: Math.min(parseFloat(getComputedStyle(e, '::after').borderTopLeftRadius), cap) }
      }, name)
      console.log(`RING ${name}: control ${r.host.toFixed(2)} ring ${r.ring.toFixed(2)}`)
      expect([name, r.on, r.ring > 0, r.ring <= r.host + 0.05]).toEqual([name, true, true, true])
    }
  })

  it('guard: the shared Button, and a button with a height class, draws the share of half its height at every size', async () => {
    expect(await page.evaluate(() => CSS.supports('height: 1lh'))).toBe(true)
    const b = await buttons()
    for (const id of [...BUTTONS.map(([x]) => x), ...BY_HAND]) {
      const { h: height, r } = b[id]
      expect([id, height >= 20 && height < 40]).toEqual([id, true])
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

  // What the exclusion protects. Each place holds the same controls, pictures,
  // fields, buttons and Thread as the page beside it.
  it('guard: a Garden, the terminal, the editors and the PDF layers keep every corner, and so does a Thread in a Garden', async () => {
    const places: Record<string, Record<string, string>> = { garden: { 'data-zen-root': '' }, terminal: { class: 'xterm' }, editor: { class: 'cm-editor' }, 'PDF text': { class: 'textLayer' }, 'PDF notes': { class: 'annotationLayer' } }
    const other = await browser.newPage({ viewport: { width: 900, height: 1600 } })
    try {
      const fields = renderToStaticMarkup(
        box(
          {},
          h('input', { key: 1, className: 'border rounded-[var(--radius-field)] px-2 py-1' }),
          h('input', { key: 2, className: 'border h-7 px-2' }),
          h('span', { key: 3, className: 'h-5 px-2 rounded-[var(--radius-pill)]' }, '12'),
          h('label', { key: 4, 'data-k2-search': '', className: 'border' }, h('input', { key: 1 })),
          h('span', { key: 5, className: 'k2-tag' }, 'Beta'),
          h('button', { key: 6, className: 'k2-switch' }, h('span', { className: 'k2-switch-knob' })),
        ),
      )
      const all = `${markup}${fields}`.replace(/ id="[^"]*"/g, '')
      await other.setContent(
        `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" style="${SQUIRCLE_STYLE}"><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:0"><div data-place="app">${all}</div></body></html>`,
      )
      const rows = await other.evaluate(
        ({ where, shield }) => {
          const app = document.querySelector('[data-place="app"]') as HTMLElement
          for (const [name, attrs] of Object.entries(where)) {
            const d = document.createElement('div')
            d.setAttribute('data-place', name)
            for (const [k, v] of Object.entries(attrs)) d.setAttribute(k, v)
            if (name === 'garden') {
              d.style.setProperty('--zen-radius', '18px')
              for (const [k, v] of Object.entries(shield)) d.style.setProperty(k, v)
            }
            d.innerHTML = app.innerHTML
            // Thread view's floating objects sit in none of these places (their
            // corner, --k2-float-radius, is worked out once, at the page's root).
            for (const e of d.querySelectorAll('[data-k2-float]')) e.remove()
            document.body.appendChild(d)
          }
          const read = (): string[][] =>
            Array.from(document.querySelectorAll('[data-place] *'), (e) => {
              const c = getComputedStyle(e)
              return [e.closest('[data-place]')?.getAttribute('data-place') ?? '', `${e.tagName} ${e.className} ${Array.from(e.attributes, (a) => a.name).join(' ')}`, c.borderTopLeftRadius, c.borderBottomRightRadius, getComputedStyle(e, '::after').borderTopLeftRadius]
            })
          const before = read()
          document.documentElement.setAttribute('data-squircle-ready', '')
          const after = read()
          return before.map((b, i) => ({ place: b[0], what: b[1], before: b.slice(2).join(), after: after[i].slice(2).join() }))
        },
        { where: places, shield: ZEN_STYLE_SHIELD },
      )
      const changed = rows.filter((r) => r.before !== r.after)
      // The app's own do change, so the page isn't simply deaf to the rules.
      expect(changed.filter((r) => r.place === 'app').length).toBeGreaterThan(60)
      for (const name of Object.keys(places)) {
        expect([name, rows.filter((r) => r.place === name).length > 100]).toEqual([name, true])
        expect(changed.filter((r) => r.place === name)).toEqual([])
      }
    } finally {
      await other.close()
    }
  })
})
