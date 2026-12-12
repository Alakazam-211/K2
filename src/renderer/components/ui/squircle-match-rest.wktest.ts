// The matched corner, measured in WebKit on the shapes no general rule
// reaches: each is named at the end of corners-squircle-match.css. The app's
// globals.css, compiled as the build does, around the app's own components or
// their markup.
//   - Each corner is the share of half the shape's own measured height, or of
//     its role where that is smaller.
//   - The Corners setting still moves the ones that read a role.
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
import { buildSessionsModel } from '@/lib/sessions-model'
import { SHORT_BOX_PX } from '@/lib/short-box'
import { STAGE_CSS } from '../LiveView/scene/stageCss'
import { MONITOR_CSS } from '../LiveView/timeline/monitorCss'
import { SessionsPaneView } from '../SessionsPane/SessionsPane'
import { ThreadAttachmentChip } from '../Thread/ThreadZenKit'
import { CallControlBar, CallPanelButton } from '../Voice/CallControls'
import { MachineChip } from '../Home/MachineChip'
import { StatusPill } from '../StatusPill'
import { Button } from './Button'
import { Callout } from './Callout'
import { floatMaterial } from './float-material'
import { Tag } from './Tag'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const OWN_CSS = [readFileSync(resolve(renderer, 'components/SessionsPane/sessions-pane.css'), 'utf8'), MONITOR_CSS, STAGE_CSS]

async function appCss(classes: string[]): Promise<string> {
  const file = resolve(renderer, 'globals.css')
  const compiler = await compile(readFileSync(file, 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return [compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, ''), ...OWN_CSS].join('\n')
}

const div = (attrs: Record<string, unknown>, ...kids: (ReactElement | string)[]): ReactElement => h('div', attrs, ...kids)
const noop = (): void => {}
const LONG = 'A callout long enough to run over several lines, so it has room for the whole corner of a box. '.repeat(9)
const icon = (px: number): ReactElement => h('svg', { width: px, height: px, className: 'block' })
/** A call button's markup at the bar's size (CallControls.tsx, CallButton). */
const callButton = (px: number): ReactElement =>
  h('button', { 'data-call-round': '', 'data-k2-chamfer': 'control', className: 'flex shrink-0 items-center justify-center rounded-[var(--radius-pill)] border', style: { width: px, height: px } }, icon(18))

const session = (over: Record<string, unknown>): never =>
  ({
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }) as never
const SESSIONS = buildSessionsModel({
  rows: [session({ role: 'main', agentName: 'p-website' }), session({ agentName: 'tab-pg1', handle: 'reviewer', state: 'waiting', conversationId: 'c-reviewer' })],
  ended: [],
  sidecars: { live: 1, cap: 8 },
  activity: { rows: new Map(), unseenDone: new Map() },
  unread: () => ({ unread: 2, muted: false }) as never,
  nowMs: 0,
})

/** [what, its selector, the role that caps it, or null for a pill] */
type Shape = [string, string, string | null]
const SHAPES: Shape[] = [
  ["the sessions pane's +", '[data-sessions-icon-button]', '--radius-field'],
  ["a session row's …", '[data-session-more]', null],
  ['the sessions count', '[data-sessions-count]', null],
  ["the top bar's right cluster", '[data-top-bar-cluster]', null],
  ["a call's bar", '[data-call-bar]', null],
  ["a call's round button", '[data-call-round]', '--radius-field'],
  ["the timeline's transport button", '.lv-tl-tb', null],
  ['a Button with an icon and no words', '[data-k2-icon-only]', '--radius-field'],
  ['a Button with half the padding', '[data-k2-button][class~="!py-0.5"]', '--radius-field'],
  ["a small control with the list rows' corner", '[data-k2-focus].w-6, [data-drill-back]', '--radius-selector'],
  ["a segment's tip", '.k2-segment-tip', '--radius-menu'],
  ["an unsaved tab's tip", '[data-tab-unsaved-tip]', '--radius-field'],
  ['the status pill', '[data-status-pill]', '--radius-box'],
  ['a box marked short', '[data-k2-short]', '--radius-box'],
  ['Jump to bottom', '[data-thread-jump-pill]', null],
  ["a Home row's server chip", '[data-nav-chip="machine"]', null],
  ["a split pane strip's button", '[data-pane-tab-bar] > button', null],
  ['a file chip', '[data-zen-attachment]', null],
  ['Show preview', '[data-compose-link-preview-offer]', null],
  ['a reaction', '[data-reaction-face]', null],
  ["a Home message's actions", '[data-home-chat-actions] > [role="toolbar"], [data-home-chat-actions] button', null],
  ["a permission card's tag", '.k2-tag[data-chamfer]', null],
  ["a closed drawer's toggle", '[data-no-tabbar-drawer-toggle] button', null],
  ["an asleep tile's Wake bar", '[data-tile-wake]', '--radius-field'],
  ['a colour swatch', '.swatch', null],
]
const MARKUP = renderToStaticMarkup(
  div(
    { id: 'lab', style: { display: 'flex', flexDirection: 'column', alignItems: 'flex-start', gap: 8, width: 600, fontSize: 13, lineHeight: 1.5 } },
    div(
      { key: 'sessions', 'data-sessions-pane': '', 'data-material': 'frost', style: { position: 'relative', width: 284 } },
      h(SessionsPaneView, { model: SESSIONS, shownAgent: 'p-website', workspaceName: 'website', onPick: noop, onMenu: noop, onNew: noop, onMinimize: noop }),
    ),
    div({ key: 'cluster', 'data-material': 'frost', 'data-frost-shape': 'pill', 'data-top-bar-cluster': '', className: 'flex items-center gap-1' }, h('button', { key: 1, className: 'h-6 w-6' }, '?'), h('button', { key: 2, className: 'h-6 w-6' }, '!')),
    h(CallControlBar, { key: 'call', children: callButton(40) }),
    // The full view's bar, as CallExpanded draws it.
    div({ key: 'call-full', 'data-call-bar': 'full', 'data-k2-chamfer': 'surface', 'data-material': 'frost', 'data-frost-shape': 'pill', 'data-frost-static': '', className: 'flex items-center px-2 py-1.5' }, callButton(40)),
    h(CallPanelButton, { key: 'call-panel', label: 'Mute', testId: 'mute', onPress: noop, children: icon(18) }),
    ...[{}, { 'data-size': 'sm' }, { 'data-play': '' }].map((size, i) => h(Button, { key: `transport${i}`, className: 'lv-tl-tb', ...size } as never, icon(14))),
    h(Button, { key: 'more', iconPx: 14, className: 'flex-shrink-0 !px-2' }, icon(14)),
    h(Button, { key: 'settings', iconPx: 14, className: '!px-0 w-7 flex items-center justify-center' }, icon(14)),
    h(Button, { key: 'play', iconPx: 12, variant: 'ghost' }, icon(12)),
    h(Button, { key: 'close', iconPx: 14, size: 'md', className: 'inline-flex flex-none items-center' }, icon(14)),
    h(Button, { key: 'show', className: '!px-2 !py-0.5' }, 'Show'),
    h(Button, { key: 'undo', className: 'inline-flex items-center gap-1 !px-2 !py-0.5' }, icon(12), 'Undo'),
    h('button', { key: 'show-file', 'data-k2-focus': '', className: 'relative w-6 h-6 rounded-[var(--radius-selector)]' }, icon(12)),
    h('button', { key: 'back', 'data-drill-back': '', className: 'inline-flex items-center h-7 pl-1 pr-2 type-control rounded-[var(--radius-selector)]' }, 'Back'),
    h('span', { key: 'tip', role: 'tooltip', className: 'k2-segment-tip', ...floatMaterial('popover') }, 'Read only'),
    // TabUnsavedDot's tip, which it shows on hover.
    h('span', { key: 'unsaved', role: 'tooltip', 'data-tab-unsaved-tip': '', style: { position: 'fixed', padding: '4px 8px', whiteSpace: 'nowrap', fontSize: 'var(--type-sm)', border: '1px solid', borderRadius: 'var(--radius-field)' }, ...floatMaterial('popover') }, 'Unsaved changes. Close saves them first.'),
    h('span', { key: 'swatch', 'data-k2-chamfer': 'chip', className: 'swatch w-5 h-5 flex-shrink-0 rounded-[var(--radius-pill)] border-transparent', style: { background: 'var(--color-presence-1)' } }),
    ...['One line.', LONG].map((text) => h(Callout, { key: text, tone: 'info', className: 'box' }, text)),
    div({ key: 'card', 'data-settings-card': '', 'data-material': 'tile', className: 'box rounded-[var(--radius-box)] border' }, div({ className: 'row px-4 py-3 type-row' }, 'One row')),
    // Pills on one line, as their components draw them.
    h('button', { key: 'jump', 'data-thread-jump-pill': '', 'data-material': 'frost', 'data-frost-shape': 'pill', style: { display: 'inline-flex', alignItems: 'center', minHeight: 'var(--k2-jump-h)', padding: '0 var(--k2-jump-pad)', boxSizing: 'border-box' } }, 'Jump to bottom'),
    h(MachineChip, { key: 'machine', place: 'studio' }),
    div({ key: 'strip', 'data-pane-tab-bar': '', className: 'flex' }, h('button', { style: { width: 'var(--k2-pane-tab-h, 24px)', height: 'var(--k2-pane-tab-h, 24px)' } }, '×')),
    // In the Thread, whose border colour it needs: without one it has no border, and is 2px shorter.
    div({ key: 'thread', style: { '--zen-border': 'var(--color-border)', '--zen-surface-raised': 'var(--color-bg-elevated)' } }, h(ThreadAttachmentChip, { name: 'notes.md', onRemove: noop } as never)),
    h('button', { key: 'offer', 'data-compose-link-preview-offer': '', style: { display: 'inline-flex', height: 26, padding: '0 10px 0 8px', borderRadius: 'var(--radius-pill)' } }, 'Show preview'),
    h('span', { key: 'reaction', 'data-reaction-face': '', className: 'rounded-[var(--radius-pill)]', style: { display: 'inline-flex', alignItems: 'center', height: 22, border: '1px solid' } }, '👍 2'),
    div({ key: 'actions', 'data-home-chat-actions': '' }, div({ role: 'toolbar', className: 'flex w-max rounded-[var(--radius-pill)]', style: { padding: 3, border: '1px solid' } }, h('button', { className: 'rounded-[var(--radius-pill)]', style: { width: 26, height: 26 } }))),
    h(Tag, { key: 'card-tag', tone: 'warn', 'data-case': 'as-written', 'data-chamfer': '', style: { borderRadius: 'var(--radius-pill)' } } as never, 'Admin'),
    // DrawerTabBarToggle.tsx in a main area with no tab strip, and DashboardAgentTile.tsx's Wake bar.
    div({ key: 'no-tabs', 'data-no-tabbar-drawer-toggle': 'left', className: 'flex h-9 border-b' }, h('button', { 'data-drawer-tabbar-toggle': '', className: 'relative isolate flex h-full w-8 items-center justify-center' }, icon(16))),
    div({ key: 'wake', 'data-tile-wake': '', className: 'flex items-center gap-3 min-h-9 pl-3.5 pr-1.5 py-1 border border-dashed rounded-[var(--radius-field)] type-control' }, h('span', { key: 1 }, 'Harbor is asleep.'), h(Button, { key: 2, variant: 'accent' }, 'Wake')),
    // The 3D stage, which names the look again for its dark palette (SceneStage.tsx).
    div(
      { key: 'stage', className: 'lv-scene-hero', style: { width: 560, height: 420, flex: 'none' } },
      div(
        { className: 'lv-sstage', 'data-style': 'glass', 'data-palette': 'obsidian', 'data-scheme': 'dark' },
        div({ key: 1, className: 'lv-pop lv-vmenu', style: { height: 120 } }, 'Views'),
        div({ key: 2, className: 'lv-card', style: { height: 120 } }, 'No picture'),
      ),
    ),
    h(StatusPill, { key: 'pill', tone: 'warn', children: h('span', null, 'Reconnecting…') }),
    h(StatusPill, { key: 'pill-button', tone: 'error', interactive: true, children: [h('span', { key: 1 }, 'Sign in again'), h(Button, { key: 2, variant: 'accent' }, 'Sign in')] }),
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
    `<!doctype html><html data-style="glass" data-palette="obsidian" data-scheme="dark" data-squircle="fallback" data-squircle-ready><head><meta charset="utf-8"><style>${css}</style></head><body style="margin:16px">${MARKUP}</body></html>`,
  )
  await markShort()
})
/** What lib/short-box does in the app: mark the boxes that are short. */
const markShort = (): Promise<void> =>
  page.evaluate((limit) => {
    for (const e of document.querySelectorAll<HTMLElement>('.box')) {
      const height = e.getBoundingClientRect().height
      e.toggleAttribute('data-k2-short', height < limit)
      if (height < limit) e.style.setProperty('--k2-match-h', `${height}px`)
    }
  }, SHORT_BOX_PX)
afterAll(async () => {
  await browser?.close()
})

type Row = { w: number; h: number; r: number; role: number }
/** Every drawn element a shape's selector finds, with its corner as drawn. */
async function measure(selector: string, role: string | null): Promise<Row[]> {
  return page.evaluate(
    ([sel, token]) =>
      Array.from(document.querySelectorAll<HTMLElement>(sel as string), (e) => {
        // A row's … shows on hover; it is measured as it shows.
        if (getComputedStyle(e).display === 'none') e.style.display = 'inline-flex'
        const b = e.getBoundingClientRect()
        const s = getComputedStyle(e)
        // A length, a percentage, or both in a min(): WebKit keeps that one as written.
        const px = Math.min(...Array.from(s.borderTopLeftRadius.matchAll(/([\d.]+)(px|%)/g), (m) => (m[2] === '%' ? (parseFloat(m[1]) / 100) * b.width : parseFloat(m[1]))))
        const probe = document.createElement('i')
        probe.style.cssText = `position:absolute;width:${token ? `var(${token})` : '9999px'}`
        document.body.append(probe)
        const cap = parseFloat(getComputedStyle(probe).width)
        probe.remove()
        return { w: b.width, h: b.height, r: Math.min(px, b.width / 2, b.height / 2), role: cap }
      }),
    [selector, role] as const,
  )
}
const setCorners = (base: string | null): Promise<void> =>
  page.evaluate((v) => (v === null ? document.documentElement.style.removeProperty('--radius-base') : document.documentElement.style.setProperty('--radius-base', v)) as void, base)

describe('the shapes named one by one, in WebKit', () => {
  for (const base of [null, '8px', '28px'] as const) {
    it(`guard: each draws the share of half its own size, never more than its role (Corners ${base ?? 'at its default'})`, async () => {
      await setCorners(base)
      try {
        const wrong: string[] = []
        for (const [what, selector, role] of SHAPES) {
          const rows = await measure(selector, role)
          expect([what, rows.length > 0]).toEqual([what, true])
          for (const r of rows) {
            const want = Math.min((SQUIRCLE_MATCH * Math.min(r.w, r.h)) / 2, r.role)
            const line = `${what} at ${base ?? '16px'}: ${r.w.toFixed(1)} x ${r.h.toFixed(1)}, corner ${r.r.toFixed(2)}, share ${want.toFixed(2)}`
            console.log(`CORNER ${line}`)
            // Half a pixel of radius is a sixth of a pixel at the curve.
            if (!(Math.abs(r.r - want) < 0.5)) wrong.push(line)
          }
        }
        expect(wrong).toEqual([])
      } finally {
        await setCorners(null)
      }
    })
  }

  it("guard: a callout on one line is no pill, a longer one keeps a box's corner, and a one-row card's row stays inside the card's", async () => {
    const [one, long, card] = await measure('.box', '--radius-box')
    expect([one.h < 40, one.r < one.h / 2 - 3]).toEqual([true, true])
    expect([long.h > SHORT_BOX_PX, Math.abs(long.r - long.role) < 0.01]).toEqual([true, true])
    const [row] = await measure('.box > .row', null)
    expect([card.r < card.role, row.r < card.r, card.r - row.r < 1]).toEqual([true, true, true])
  })

  it("guard: the 3D stage and everything on it take the page's corners, and follow the Corners setting", async () => {
    for (const base of [null, '8px', '0px']) {
      await setCorners(base)
      const box = base === null ? 24 * SQUIRCLE_MATCH : parseFloat(base) * 1.5 * SQUIRCLE_MATCH
      for (const sel of ['.lv-sstage', '.lv-pop', '.lv-card']) {
        const rows = await measure(sel, '--radius-box')
        expect([sel, rows.length]).toEqual([sel, 1])
        expect([sel, base, rows[0].r, Math.abs(rows[0].r - box) < 0.01]).toEqual([sel, base, rows[0].r, true])
      }
    }
    await setCorners(null)
  })

  it('guard: the empty dots beside them stay circles', async () => {
    const dots = [...(await measure('[data-session-unread]', null)), ...(await measure('[data-status-pill-dot]', null))]
    expect(dots.length).toBeGreaterThan(2)
    for (const d of dots) expect(Math.abs(d.r - d.h / 2)).toBeLessThan(0.01)
  })
})
