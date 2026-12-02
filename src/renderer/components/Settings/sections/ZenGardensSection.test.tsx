// @vitest-environment jsdom
//
// Settings → Gardens (prd-zen-gardens-v1 item 17) on the desktop client.
// Real Settings, real section, real `zen-settings` store; only the edges are
// faked: the daemon (`daemon-cli`, a small in-memory Gardens daemon), the
// app socket (`session-events`), Tauri and the opener plugin.
//
// Asserted (fail loudly):
//   - the Gardens group (0.45.7: Gardens, then Local Data) shows exactly
//     where the Zen toggle shows (Mac and Windows yes, Focus
//     window no), sits right after Access (Rosson 2026-10-15: "Move
//     Gardens beneath Access"), and hides when this computer's daemon has no Gardens routes
//     (`unknown zen route`, the renderer's `zen-gardens-v1` signal);
//   - Local Data is its own page (the same block that sat under the list),
//     with a pointer to Gardens before setup and a link to External Data;
//   - not set up: one "Set up Gardens" button that POSTs `zen/setup`;
//   - list, rename (the name is the editor, with Save) and delete (asks in
//     K2's confirm dialog; a copy stays in history) hit the LOCAL scope
//     with the right bodies; no ⋯ menu;
//   - reorder is drag and drop on the row's grip (Rosson 2026-10-13): mouse
//     drag and the keyboard (arrows; Space pick / arrows / Space drop /
//     Escape) post one `garden/reorder {garden, to}` with the final spot,
//     paint at once, and roll back with an error toast on a refusal; a
//     locked Garden still moves; no Move up/down left in the ⋯ menu;
//   - prd-garden-lock-and-sync-v1: two checkboxes per row, "Lock garden"
//     (`garden/lock`) and "Keep in sync with future template updates"
//     (`garden/sync`, part both; a dash when mixed); an Undo toast after
//     each; Lock hidden on a daemon without it; none of the removed
//     controls or captions;
//   - + New Garden sends the chosen template (texting / blank);
//   - Advanced (always shown, beside the list): the global theme (names from `theme/list`) and
//     the folder;
//   - a `zen_changed` from the local daemon re-reads the list;
//   - refusals (409 garden_exists, last_garden) show inline.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

type FakeGarden = { id: string; name: string; template: string; theme: string | null }

const h = vi.hoisted(() => ({
  calls: [] as Array<{ method: 'GET' | 'POST'; hostKey: string; route: string; data: unknown }>,
  gardens: [] as FakeGarden[],
  setUp: true,
  outdated: false,
  /** `GET zen/gardens` answers `{}` (no list): the parser refuses it. */
  badList: false,
  global: 'default',
  themes: ['default', 'paper', 'midnight'],
  failNext: null as null | string,
  zenHandlers: [] as Array<{ hostKey: string; fn: () => void }>,
  sockets: [] as string[],
  reveals: [] as string[],
  label: 'main',
  /** `GET templates` rows; null = the daemon has no such route. */
  templates: null as null | Array<Record<string, unknown>>,
  /** Per-Garden sync and lock state (`GET zen/sync`); missing = synced, unlocked. */
  sync: {} as Record<string, { page: 'synced' | 'copy'; theme: 'synced' | 'copy'; locked: boolean }>,
  /** false = an older daemon: its sync rows carry no `locked`. */
  lockSupported: true,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: h.label,
    startDragging: async () => undefined,
    isMaximized: async () => false,
    maximize: async () => undefined,
    unmaximize: async () => undefined,
    minimize: async () => undefined,
    close: async () => undefined,
    listen: async () => () => undefined,
    onResized: async () => () => undefined,
    onFocusChanged: async () => () => undefined,
  }),
}))
// The Local Data block (contract-garden-data-v1, B3) has its own test
// (ZenWidgetData.test.tsx) and its own daemon routes; here it's a marker,
// so this file's fake daemon and call counts stay about Gardens.
vi.mock('./ZenWidgetData', () => ({
  ZenWidgetData: () => <div data-garden-data-stub="" data-settings-id="zen-gardens.data" />,
}))
vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: vi.fn(async () => undefined),
  openPath: vi.fn(async () => undefined),
  revealItemInDir: vi.fn(async (p: string) => {
    h.reveals.push(p)
  }),
}))

function gardenJson(g: FakeGarden, i: number): unknown {
  return { id: g.id, name: g.name, index: i + 1, template: g.template, hasFile: true, createdAt: null, theme: g.theme }
}

function syncOf(id: string): { page: 'synced' | 'copy'; theme: 'synced' | 'copy'; locked: boolean } {
  h.sync[id] ??= { page: 'synced', theme: 'synced', locked: false }
  return h.sync[id]
}

function syncRow(g: FakeGarden, i: number): Record<string, unknown> {
  const st = syncOf(g.id)
  const part = (mode: string): unknown =>
    mode === 'copy' ? { mode, defaults: 'd-3f9a12c0b1e4d7a2', newerDefault: true, k2Version: '0.45.1' } : { mode, newerDefault: false }
  const r: Record<string, unknown> = {
    id: g.id,
    name: g.name,
    index: i + 1,
    page: part(st.page),
    theme: part(st.theme),
    ownChanges: ['layout'],
    undo: null,
    keepPrevious: { page: true, theme: true },
    themeName: 'basic',
    themeLabel: 'Basic',
    themeBuiltin: true,
    themeBase: { name: 'basic', label: 'Basic' },
  }
  if (h.lockSupported) r.locked = st.locked
  return r
}

function fakeGet(route: string): unknown {
  if (h.outdated && route.startsWith('zen/')) throw new Error('unknown zen route')
  if (h.badList && route === 'zen/gardens') return {}
  if (route === 'zen/sync') {
    return { ok: true, liveDefaults: 'd-1111222233334444', k2Version: '0.45.5', previousDefaults: 'd-3f9a12c0b1e4d7a2', gardens: h.gardens.map(syncRow) }
  }
  if (route === 'zen/news') {
    return {
      ok: true,
      items: [{ id: 'catalog:diary', kind: 'catalog', short: 'diary', label: 'Diary', description: 'A journal.', template: 'k2.diary@1', version: 1 }],
      copiesWithNewerDefault: 1,
    }
  }
  if (route === 'zen/gardens') return { ok: true, setUp: h.setUp, gardens: h.setUp ? h.gardens.map(gardenJson) : [] }
  if (route === 'zen/status') return { ok: true, setUp: h.setUp, path: '/Users/r/.k2/zen', gardens: [] }
  if (route === 'zen/theme/list') {
    if (!h.setUp) throw new Error('zen_not_set_up')
    return {
      ok: true,
      active: h.global,
      scope: 'global',
      global: h.global,
      garden: null,
      gardenTheme: null,
      missing: false,
      themes: h.themes.map((name) => ({ name, builtin: true, user: false, summary: '', active: name === h.global })),
    }
  }
  // Rosson 2026-10-08: no widget permissions; Settings never asks for them.
  if (route === 'zen/widget/grants') throw new Error('Settings must not read widget permissions')
  if (route === 'zen/templates') {
    if (h.templates === null) throw new Error('unknown zen route')
    return { ok: true, templates: h.templates }
  }
  throw new Error(`unexpected GET ${route}`)
}

function findGarden(ref: string): FakeGarden {
  const g = h.gardens.find((x) => x.id === ref || x.name.toLowerCase() === ref.toLowerCase())
  if (!g) throw new Error('unknown_garden')
  return g
}

function fakePost(route: string, body: Record<string, unknown>): unknown {
  if (h.failNext) {
    const e = h.failNext
    h.failNext = null
    throw new Error(e)
  }
  switch (route) {
    case 'zen/setup':
      h.setUp = true
      if (h.gardens.length === 0) {
        h.gardens.push(
          { id: 'g-1', name: 'Garden 1', template: 'k2.texting@1', theme: null },
          { id: 'g-2', name: 'Garden 2', template: 'k2.blank@1', theme: null },
        )
      }
      return { ok: true }
    case 'zen/garden/new': {
      const name = String(body.name)
      if (h.gardens.some((g) => g.name.toLowerCase() === name.toLowerCase())) throw new Error('garden_exists')
      const template =
        body.template === 'texting' ? 'k2.texting@1' : body.template === 'diary' ? 'k2.diary@1' : 'k2.blank@1'
      h.gardens.push({ id: `g-new${h.gardens.length}`, name, template, theme: null })
      return { ok: true, garden: gardenJson(h.gardens[h.gardens.length - 1], h.gardens.length - 1) }
    }
    case 'zen/garden/rename': {
      const g = findGarden(String(body.garden))
      const name = String(body.name)
      if (h.gardens.some((x) => x !== g && x.name.toLowerCase() === name.toLowerCase())) throw new Error('garden_exists')
      g.name = name
      return { ok: true }
    }
    case 'zen/garden/reorder': {
      const g = findGarden(String(body.garden))
      h.gardens.splice(h.gardens.indexOf(g), 1)
      h.gardens.splice(Number(body.to) - 1, 0, g)
      return { ok: true }
    }
    case 'zen/garden/delete': {
      if (h.gardens.length === 1) throw new Error('last_garden')
      const g = findGarden(String(body.garden))
      h.gardens.splice(h.gardens.indexOf(g), 1)
      return { ok: true }
    }
    case 'zen/garden/lock': {
      const g = findGarden(String(body.garden))
      syncOf(g.id).locked = body.locked === true
      return { ok: true, locked: body.locked === true, changed: true }
    }
    case 'zen/garden/sync': {
      const g = findGarden(String(body.garden))
      const st = syncOf(g.id)
      if (body.undo === true) {
        st.page = 'synced'
        st.theme = 'synced'
        return { ok: true, changed: true }
      }
      if (body.part !== 'both') throw new Error(`expected part both, got ${String(body.part)}`)
      st.page = body.sync === true ? 'synced' : 'copy'
      st.theme = st.page
      return { ok: true, changed: true }
    }
    case 'zen/theme/set': {
      if (body.clear === true) {
        findGarden(String(body.garden)).theme = null
      } else {
        const name = String(body.name)
        if (!h.themes.includes(name)) throw new Error('unknown_theme')
        if (typeof body.garden === 'string') findGarden(body.garden).theme = name
        else h.global = name
      }
      return { ok: true }
    }
  }
  throw new Error(`unexpected POST ${route}`)
}

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const mod = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...mod,
    daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string, params?: unknown) => {
      h.calls.push({ method: 'GET', hostKey: scope.hostKey, route, data: params })
      if (route.startsWith('zen/')) return fakeGet(route)
      // Everything else Settings' top bar asks for: an empty answer.
      if (route === 'feedback/waiting-count') return { count: 0 }
      return {}
    }),
    daemonCliPost: vi.fn(async (scope: { hostKey: string }, route: string, body?: unknown) => {
      h.calls.push({ method: 'POST', hostKey: scope.hostKey, route, data: body })
      if (route.startsWith('zen/')) return fakePost(route, (body ?? {}) as Record<string, unknown>)
      return {}
    }),
  }
})
vi.mock('@/stores/session-events', async (importOriginal) => {
  const mod = await importOriginal<typeof import('@/stores/session-events')>()
  return {
    ...mod,
    onZenChanged: (scope: { hostKey: string }, fn: () => void) => {
      const entry = { hostKey: scope.hostKey, fn }
      h.zenHandlers.push(entry)
      return () => {
        const i = h.zenHandlers.indexOf(entry)
        if (i >= 0) h.zenHandlers.splice(i, 1)
      }
    },
    subscribeToActiveState: (scope: { hostKey: string }) => {
      h.sockets.push(scope.hostKey)
      return () => undefined
    },
  }
})

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import { __resetZenAvailableForTests, zenAvailable } from '@/lib/zen/zen-platform'
import {
  __resetZenSettingsForTests,
  useZenSettingsStore,
  zenGardensSettingsShown,
  zenGardensSettingsShownFor,
} from '@/lib/zen/zen-settings'
import ZenTopBarToggle from '@/components/TopBar/ZenTopBarToggle'
import Settings, { settingsNav } from '../Settings'
import { PROFILE_PANEL_FLAG } from '../ProfilePanel/profile-panel-flag'
import { ZEN_GARDENS_MANIFEST, ZenGardensSection } from './ZenGardensSection'
import { ZEN_WIDGET_DATA_MANIFEST, ZenWidgetDataSection } from './ZenWidgetDataSection'
import { SECTION_LABELS, searchManifest } from '../searchManifest'
import { DATA_SOURCES_MANIFEST } from './DataSourcesSection'
import { __resetZenTemplatesForTests } from '@/lib/zen/zen-templates'
import { __resetZenSyncForTests } from '@/lib/zen/zen-sync'
import { useHomesStore } from '@/stores/homes'
import { useToastStore } from '@/stores/toast'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { useGardensLandingStore } from '../gardens-landing'

import { readFileSync } from 'node:fs'
import { join } from 'node:path'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

// Settings → LLMs' (AgentsSection) two-column layout, which Gardens copies
// (Rosson 2026-10-13). Checked against LLMs' source below, so the two pages
// can't drift apart. (LLMs' left column adds `space-y-8` for its own stacked
// blocks; that is content spacing, not the column.)
const LLMS_ROW = 'flex h-full min-h-0'
const LLMS_LEFT = 'flex-1 min-w-0 overflow-y-auto p-6 pr-3 [scrollbar-gutter:stable]'
const LLMS_RIGHT = 'flex-1 min-w-0 overflow-y-auto border-l border-[var(--color-border)] p-6 pl-6 pr-3 [scrollbar-gutter:stable]'

function setPlatform(platform: string): void {
  Object.defineProperty(window.navigator, 'platform', { value: platform, configurable: true })
  __resetZenAvailableForTests()
}

function zenCalls(): Array<[string, string, string, unknown]> {
  return h.calls.filter((c) => c.route.startsWith('zen/')).map((c) => [c.method, c.hostKey, c.route, c.data])
}

function zenPosts(): Array<[string, unknown]> {
  return h.calls.filter((c) => c.method === 'POST' && c.route.startsWith('zen/')).map((c) => [c.route, c.data])
}

function navIds(): string[] {
  return [...document.querySelectorAll('[data-settings-nav]')].map((el) => el.getAttribute('data-settings-nav') ?? '')
}

function row(id: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-zen-garden-row="${id}"]`)
  if (!el) throw new Error(`no row for ${id}`)
  return el
}

function rowNames(): string[] {
  return [...document.querySelectorAll('[data-zen-garden-row]')].map((el) => el.getAttribute('data-zen-garden-row') ?? '')
}

/** A row's drag grip. */
function handle(id: string): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>(`[data-zen-garden-handle="${id}"]`)
  if (!el) throw new Error(`no grip for ${id}`)
  return el
}

/** jsdom has no layout: give each row 40 px, in list order, read live. */
function layOutRows(): void {
  for (const el of document.querySelectorAll<HTMLElement>('[data-zen-garden-row]')) {
    el.getBoundingClientRect = () => {
      const i = rowNames().indexOf(el.getAttribute('data-zen-garden-row') ?? '')
      if (i < 0) throw new Error('row left the list')
      return { top: i * 40, bottom: i * 40 + 40, height: 40, left: 0, right: 400, width: 400, x: 0, y: i * 40, toJSON: () => ({}) } as DOMRect
    }
  }
}

/** What the reorder live region last said. */
function announced(): string {
  const el = document.querySelector('[data-zen-gardens-announce]')
  if (!el) throw new Error('no live region')
  expect(el.getAttribute('aria-live')).toBe('polite')
  return el.textContent ?? ''
}

/** The New Garden modal's cards, in order (Rosson 2026-10-08). */
function newGardenCards(): string[] {
  return [...document.querySelectorAll('[data-zen-new-garden-card]')].map((el) => el.getAttribute('data-zen-new-garden-card') ?? '')
}

function newGardenEl(selector: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-testid="zen-new-garden-modal"] ${selector}`)
  if (!el) throw new Error(`no ${selector} in the New Garden modal\n${document.body.innerHTML.slice(0, 1500)}`)
  return el
}

async function settle(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0))
  })
}

async function mountSection(): Promise<void> {
  // K2's shared confirm dialog (App.tsx mounts it once) answers Delete.
  render(
    <>
      <ZenGardensSection />
      <ConfirmDialog />
    </>,
  )
  await waitFor(() => expect(useZenSettingsStore.getState().status).toBe('ready'))
  await settle()
}

/** A row's name field (the name is the editor). */
function nameField(id: string): HTMLInputElement {
  const el = row(id).querySelector<HTMLInputElement>('[data-zen-garden-name]')
  if (!el) throw new Error(`no name field for ${id}`)
  return el
}

function saveButton(id: string): HTMLButtonElement {
  return within(row(id)).getByRole('button', { name: /^Save name of / }) as HTMLButtonElement
}

/** The open confirm dialog's text, or null. */
function dialogText(): string | null {
  const st = useConfirmDialogStore.getState()
  return st.isOpen ? `${st.title} ${st.message}` : null
}

/** Advanced is always shown now (Rosson 2026-10-13): a labelled section, no
 *  toggle. Returns it. */
function advanced(): HTMLElement {
  const sec = screen.getByRole('region', { name: 'Advanced' })
  expect(sec.hasAttribute('data-zen-gardens-advanced')).toBe(true)
  expect(screen.queryByRole('button', { name: /Advanced/ })).toBeNull()
  expect(sec.querySelector('[aria-expanded]')).toBeNull()
  return sec
}

function box(kind: 'lock' | 'sync', id: string): HTMLInputElement {
  const el = document.querySelector<HTMLInputElement>(`[data-zen-garden-${kind}="${id}"] input[type="checkbox"]`)
  if (!el) throw new Error(`no ${kind} checkbox for ${id}\n${document.body.innerHTML.slice(0, 2000)}`)
  return el
}

async function pickDropdown(label: string, option: string): Promise<void> {
  fireEvent.click(screen.getByRole('button', { name: label }))
  const menu = await screen.findByTestId('setting-dropdown-menu')
  fireEvent.click(within(menu).getByText(option))
  await settle()
}

beforeEach(() => {
  // Today's Settings: the profile panel's switch (on by default) off.
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
  h.calls.length = 0
  h.zenHandlers.length = 0
  h.sockets.length = 0
  h.reveals.length = 0
  h.gardens = [
    { id: 'g-1', name: 'Garden 1', template: 'k2.texting@1', theme: null },
    // g-2 came from the catalog; g-3 was made from scratch (the blank start).
    { id: 'g-2', name: 'Garden 2', template: 'k2.diary@1', theme: 'paper' },
    { id: 'g-3', name: 'Mornings', template: 'k2.blank@1', theme: null },
  ]
  h.setUp = true
  h.outdated = false
  h.badList = false
  h.global = 'default'
  h.themes = ['default', 'paper', 'midnight']
  h.failNext = null
  h.label = 'main'
  window.location.hash = ''
  setPlatform('MacIntel')
  __resetZenSettingsForTests()
  __resetZenTemplatesForTests()
  __resetZenSyncForTests()
  useToastStore.setState({ toasts: [] })
  useConfirmDialogStore.getState().close()
  h.templates = null
  h.sync = {}
  h.lockSupported = true
  // A light section underneath, so only the sidebar and Gardens matter.
  useSettingsStore.setState({ settingsOpen: true, activeSection: 'keybindings' })
})

afterEach(() => {
  cleanup()
})

describe('Settings → Gardens: where it shows', () => {
  it('0.46.3 (Rosson 2026-10-23): Gardens is one page beneath Tickets, no Gardens group, no data leaves', () => {
    const nav = settingsNav({ zenGardens: true })
    expect(nav.some((b) => b.kind === 'group' && b.title === 'Gardens')).toBe(false)
    const items = nav.flatMap((b) => (b.kind === 'item' ? [b.id] : []))
    const at = items.indexOf('zen-gardens')
    expect(items[at - 1]).toBe('tickets')
    expect(items[at + 1]).toBe('context-catalog')
    const ids = nav.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.map((i) => i.id)))
    expect(ids).not.toContain('zen-widget-data')
    expect(ids).not.toContain('data-sources')
    // Where Gardens don't show, neither does the page; External Data stays
    // reachable as Network's last leaf.
    const off = settingsNav({ zenGardens: false })
    const offIds = off.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.map((i) => i.id)))
    expect(offIds).not.toContain('zen-gardens')
    expect(offIds).not.toContain('zen-widget-data')
    const network = off.find((b) => b.kind === 'group' && b.title === 'Network')
    expect(network?.kind === 'group' && network.items.at(-1)).toEqual({ id: 'data-sources', label: 'External Data' })
  })

  it('desktop Mac: the rendered sidebar shows Gardens between Tickets and Context Catalog, and the Zen toggle shows too', async () => {
    render(
      <>
        <Settings />
        <ZenTopBarToggle />
      </>,
    )
    await settle()
    const ids = navIds()
    const at = ids.indexOf('zen-gardens')
    expect(ids[at - 1]).toBe('tickets')
    expect(ids[at + 1]).toBe('context-catalog')
    expect(ids).not.toContain('zen-widget-data')
    expect(ids).not.toContain('data-sources')
    const leaf = document.querySelector('[data-settings-nav="zen-gardens"]') as HTMLElement
    expect(leaf.className).not.toContain('pl-7')
    expect(screen.getByRole('button', { name: 'Gardens' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Local Data' })).toBeNull()
    // The same window shows the Zen toggle.
    expect(document.querySelectorAll('[data-zen-enter]').length).toBeGreaterThan(0)
    // The probe went to this computer's daemon only.
    expect(zenCalls().every(([, hostKey]) => hostKey === 'local')).toBe(true)
    expect(zenCalls().some(([m, , r]) => m === 'GET' && r === 'zen/gardens')).toBe(true)
  })

  it('desktop Windows (since the G-Win smoke): the Gardens group and the Zen toggle both show', async () => {
    setPlatform('Win32')
    h.calls.length = 0
    __resetZenSettingsForTests()
    expect(zenAvailable()).toBe(true)
    expect(zenGardensSettingsShown()).toBe(true)
    render(
      <>
        <Settings />
        <ZenTopBarToggle />
      </>,
    )
    await settle()
    expect(navIds()).toContain('zen-gardens')
    expect(navIds()).not.toContain('data-sources')
    expect(document.querySelectorAll('[data-zen-enter]').length).toBeGreaterThan(0)
    expect(zenCalls().every(([, hostKey]) => hostKey === 'local')).toBe(true)
    expect(zenCalls().some(([m, , r]) => m === 'GET' && r === 'zen/gardens')).toBe(true)
  })

  it('matches the Zen toggle: hidden in a Focus window', async () => {
    for (const setup of [
      () => {
        setPlatform('MacIntel')
        window.location.hash = '#focus=abc'
      },
    ]) {
      setup()
      h.calls.length = 0
      __resetZenSettingsForTests()
      expect(zenAvailable()).toBe(false)
      expect(zenGardensSettingsShown()).toBe(false)
      render(
        <>
          <Settings />
          <ZenTopBarToggle />
        </>,
      )
      await settle()
      expect(navIds()).not.toContain('zen-gardens')
      expect(navIds()).not.toContain('zen-widget-data')
      expect(navIds()).toContain('project-groups')
      expect(document.querySelector('[data-zen-enter]')).toBeNull()
      expect(zenCalls()).toEqual([])
      cleanup()
      window.location.hash = ''
    }
  })

  it('the predicate is the Zen toggle predicate, less a daemon without Gardens', () => {
    for (const available of [true, false]) {
      expect(zenGardensSettingsShownFor(available, null)).toBe(available)
      expect(zenGardensSettingsShownFor(available, { kind: 'unreachable', message: 'down' })).toBe(available)
      expect(zenGardensSettingsShownFor(available, { kind: 'outdated', message: 'unknown zen route' })).toBe(false)
    }
  })

  it('hidden when this computer’s daemon has no Gardens routes (zen-gardens-v1 missing)', async () => {
    h.outdated = true
    render(<Settings />)
    await waitFor(() => expect(useZenSettingsStore.getState().failure?.kind).toBe('outdated'))
    await settle()
    expect(navIds()).not.toContain('zen-gardens')
    expect(navIds()).not.toContain('zen-widget-data')
    expect(navIds()).toContain('context-catalog')
  })

  it('a deep link to Gardens or Local Data where Zen does not exist falls back to General', async () => {
    for (const section of ['zen-gardens', 'zen-widget-data'] as const) {
      window.location.hash = '#focus=abc'
      setPlatform('MacIntel')
      useSettingsStore.setState({ activeSection: section })
      render(<Settings />)
      await settle()
      expect(useSettingsStore.getState().activeSection).toBe('general')
      expect(document.querySelector('[data-zen-gardens-section]')).toBeNull()
      expect(document.querySelector('[data-zen-widget-data-section]')).toBeNull()
      cleanup()
      window.location.hash = ''
    }
  })

  it('the old id still opens the Gardens list: openSettings(\'zen-gardens\') (What\'s New, deep links)', async () => {
    useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
    useSettingsStore.getState().openSettings('zen-gardens')
    expect(useSettingsStore.getState().activeSection).toBe('zen-gardens')
    render(<Settings />)
    await waitFor(() => expect(document.querySelector('[data-zen-garden-row="g-1"]')).not.toBeNull())
    expect(document.querySelector('[data-zen-gardens-section]')).not.toBeNull()
    // The sync checkboxes What's New points at are still on this page.
    expect(document.querySelector('[data-zen-garden-sync="g-1"]')).not.toBeNull()
    expect(SECTION_LABELS['zen-gardens']).toBe('Gardens')
    expect(SECTION_LABELS['zen-widget-data']).toBe('Local Data')
  })

  it('gets the same content-area treatment from Settings as Providers / Models', () => {
    // Providers / Models is one column of card groups now (0.46.11), so
    // Gardens no longer copies its old two-column classes; both pages still
    // own their chrome and scroll, with no padding from Settings.
    // (jsdom: `import.meta.url` isn't a file URL; vitest runs from the repo root.)
    const dir = join(process.cwd(), 'src/renderer/components/Settings')
    const settings = readFileSync(join(dir, 'Settings.tsx'), 'utf8')
    const list = settings.slice(settings.indexOf("activeSection === 'general' ||"), settings.indexOf("? 'overflow-hidden p-0'"))
    expect(list).toContain("activeSection === 'agents'")
    expect(list).toContain("activeSection === 'zen-gardens'")
  })

  it('clicking the item opens the section', async () => {
    render(<Settings />)
    await settle()
    fireEvent.click(screen.getByRole('button', { name: 'Gardens' }))
    await settle()
    expect(useSettingsStore.getState().activeSection).toBe('zen-gardens')
    await waitFor(() => expect(document.querySelector('[data-zen-garden-row="g-1"]')).not.toBeNull())
    // Gardens owns its chrome and scroll like the other split pages:
    // Settings' content area gives it no padding and no scroll of its own.
    const page = document.querySelector('[data-zen-gardens-section]') as HTMLElement
    const area = page.closest('.flex-1.min-h-0.relative') as HTMLElement
    expect(area.className.split(/\s+/)).toEqual(expect.arrayContaining(['overflow-hidden', 'p-0']))
    expect(area.className).not.toContain('overflow-y-auto')
  })
})

describe('Settings → Gardens: the section', () => {
  it('not set up: one "Set up Gardens" button that sets Zen up on the local daemon', async () => {
    h.setUp = false
    h.gardens = []
    await mountSection()
    expect(document.querySelector('[data-zen-gardens-setup]')).not.toBeNull()
    expect(document.querySelectorAll('[data-zen-garden-row]').length).toBe(0)
    // Never sets up by itself, and never asks for themes before setup.
    expect(zenPosts()).toEqual([])
    expect(zenCalls().some(([, , r]) => r === 'zen/theme/list')).toBe(false)
    const btn = screen.getByRole('button', { name: 'Set up Gardens' })
    expect(btn.className).toContain('cursor-pointer')
    fireEvent.click(btn)
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-2']))
    expect(zenPosts()).toEqual([['zen/setup', {}]])
    expect(zenCalls().every(([, hostKey]) => hostKey === 'local')).toBe(true)
  })

  it('lists Gardens in order by name only (no template label, no position); the folder is under Advanced', async () => {
    await mountSection()
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
    expect(nameField('g-1').value).toBe('Garden 1')
    // No template label by the name (the only one is the Keep in sync tag).
    expect(nameField('g-1').parentElement?.textContent).toBe('')
    expect(nameField('g-1').parentElement?.children.length).toBe(1)
    expect(row('g-3').textContent).not.toContain('Empty')
    expect(within(row('g-3')).queryByTitle('Position')).toBeNull()
    // Advanced is always shown, beside the list (not inside it): the folder
    // and the global theme with no click.
    const adv = advanced()
    expect(adv.querySelector('[data-zen-gardens-path]')?.textContent).toBe('/Users/r/.k2/zen')
    expect(within(adv).getByRole('button', { name: 'Global Zen theme' })).toBeTruthy()
    const list = document.querySelector('[data-settings-id="zen-gardens.list"]') as HTMLElement
    expect(list.contains(adv)).toBe(false)
    // Settings → LLMs' layout, class for class (Rosson 2026-10-13): the page
    // is the full-height row; two equal columns carry their own padding, so
    // the divider (the right column's border-l) touches the top and bottom
    // of the pane, in the middle. The title sits in the left column.
    const page = document.querySelector('[data-zen-gardens-section]') as HTMLElement
    expect(page.className).toBe(LLMS_ROW)
    const left = document.querySelector('[data-zen-gardens-list-column]') as HTMLElement
    expect(left.className).toBe(LLMS_LEFT)
    expect(adv.className).toBe(LLMS_RIGHT)
    expect([...page.children]).toEqual([left, adv])
    expect(left.querySelector('h2')?.textContent).toBe('Gardens')
    expect(left.contains(list)).toBe(true)
    fireEvent.click(screen.getByRole('button', { name: 'Reveal in Finder' }))
    await settle()
    expect(h.reveals).toEqual(['/Users/r/.k2/zen'])
    // Every request went to this computer's daemon (the Garden sync read,
    // zen/sync (+ zen/news), is ZenGardenSyncControls' own, tested below).
    expect(zenCalls().every(([, k]) => k === 'local')).toBe(true)
    expect(zenCalls().filter(([, , r]) => r !== 'zen/sync' && r !== 'zen/news').map(([m, k, r]) => [m, k, r])).toEqual([
      ['GET', 'local', 'zen/gardens'],
      ['GET', 'local', 'zen/status'],
      ['GET', 'local', 'zen/theme/list'],
      // prd-zen-user-widgets-v2: the Garden catalog (this daemon has no
      // route: quietly absent). No widget permissions (Rosson 2026-10-08).
      ['GET', 'local', 'zen/templates'],
    ])
    expect(document.querySelector('[data-zen-settings-grants]')).toBeNull()
    expect(document.querySelector('[data-zen-settings-catalog]')).toBeNull()
    // Every clickable element is a pointer.
    // (The drag grip is a grab hand instead.)
    for (const b of document.querySelectorAll('[data-zen-gardens-section] button')) {
      const cursor = b.hasAttribute('data-zen-garden-handle') ? 'cursor-grab' : 'cursor-pointer'
      expect(b.className, b.textContent ?? '').toContain(cursor)
    }
  })

  it('each row: the name field, Save and Delete; no ⋯ menu, no Move up / Move down', async () => {
    await mountSection()
    expect(screen.queryByRole('button', { name: /^More for/ })).toBeNull()
    expect(screen.queryByRole('menu')).toBeNull()
    expect(screen.queryByText('Move up')).toBeNull()
    expect(nameField('g-2').value).toBe('Garden 2')
    expect(within(row('g-2')).getByRole('button', { name: 'Delete Garden 2' }).textContent).toBe('Delete')
    expect(saveButton('g-2').textContent).toBe('Save')
  })

  it('Save is disabled while the name is unchanged (trimmed) or empty, enabled once it changes', async () => {
    await mountSection()
    expect(saveButton('g-3').disabled).toBe(true)
    fireEvent.change(nameField('g-3'), { target: { value: '  Mornings ' } })
    expect(saveButton('g-3').disabled).toBe(true)
    fireEvent.change(nameField('g-3'), { target: { value: '   ' } })
    expect(saveButton('g-3').disabled).toBe(true)
    // Enter on an empty or unchanged name posts nothing.
    fireEvent.keyDown(nameField('g-3'), { key: 'Enter' })
    await settle()
    expect(zenPosts()).toEqual([])
    fireEvent.change(nameField('g-3'), { target: { value: 'Evenings' } })
    expect(saveButton('g-3').disabled).toBe(false)
    fireEvent.click(saveButton('g-3'))
    await waitFor(() => expect(nameField('g-3').value).toBe('Evenings'))
    await waitFor(() => expect(saveButton('g-3').disabled).toBe(true))
    expect(zenPosts()).toEqual([['zen/garden/rename', { garden: 'g-3', name: 'Evenings' }]])
    expect(h.gardens.find((g) => g.id === 'g-3')?.name).toBe('Evenings')
  })

  it('Enter saves (trimmed) to the local daemon, painted at once; Escape puts the name back', async () => {
    await mountSection()
    fireEvent.change(nameField('g-3'), { target: { value: '  Evenings  ' } })
    fireEvent.keyDown(nameField('g-3'), { key: 'Enter' })
    // Painted before the daemon answers.
    expect(useZenSettingsStore.getState().gardens.find((g) => g.id === 'g-3')?.name).toBe('Evenings')
    await waitFor(() => expect(zenPosts()).toEqual([['zen/garden/rename', { garden: 'g-3', name: 'Evenings' }]]))
    expect(h.calls.filter((c) => c.method === 'POST').every((c) => c.hostKey === 'local')).toBe(true)
    // Escape: back to the saved name, nothing posted.
    fireEvent.change(nameField('g-1'), { target: { value: 'Something else' } })
    expect(saveButton('g-1').disabled).toBe(false)
    fireEvent.keyDown(nameField('g-1'), { key: 'Escape' })
    expect(nameField('g-1').value).toBe('Garden 1')
    expect(saveButton('g-1').disabled).toBe(true)
    await settle()
    expect(zenPosts()).toHaveLength(1)
  })

  it('rename onto a taken name: caught inline before posting; a daemon refusal rolls back with a toast', async () => {
    await mountSection()
    // Caught before posting (case aside).
    fireEvent.change(nameField('g-3'), { target: { value: 'garden 1' } })
    fireEvent.click(saveButton('g-3'))
    await settle()
    expect(screen.getByTestId('zen-garden-error-g-3').textContent).toBe('You already have a Garden called “garden 1”.')
    expect(zenPosts()).toEqual([])
    // A clash the list didn't know about yet: the daemon's 409.
    h.failNext = 'garden_exists'
    fireEvent.change(nameField('g-3'), { target: { value: 'Launch' } })
    fireEvent.click(saveButton('g-3'))
    await waitFor(() => expect(useToastStore.getState().toasts.at(-1)?.type).toBe('error'))
    expect(useToastStore.getState().toasts.at(-1)?.message).toBe(
      'Couldn’t rename “Mornings”: You already have a Garden called “Launch”.',
    )
    expect(zenPosts()).toEqual([['zen/garden/rename', { garden: 'g-3', name: 'Launch' }]])
    // Rolled back: the old name, in the store and the field.
    await waitFor(() => expect(nameField('g-3').value).toBe('Mornings'))
    expect(useZenSettingsStore.getState().gardens.find((g) => g.id === 'g-3')?.name).toBe('Mornings')
  })

  it('a rename from elsewhere shows in the field (when not mid-edit)', async () => {
    await mountSection()
    h.gardens[0].name = 'Renamed in Zen'
    await act(async () => {
      for (const z of h.zenHandlers) z.fn()
    })
    await waitFor(() => expect(nameField('g-1').value).toBe('Renamed in Zen'))
  })

  it('drag a row by its grip: the drop line shows, one reorder posts the final spot (locked Gardens move too)', async () => {
    // A locked Garden: the person can still reorder it.
    h.sync['g-1'] = { page: 'synced', theme: 'synced', locked: true }
    await mountSection()
    await waitFor(() => expect(box('lock', 'g-1').checked).toBe(true))
    layOutRows()
    const grip = handle('g-1')
    expect(grip.getAttribute('aria-label')).toBe('Reorder Garden 1')
    expect(grip.className).toContain('cursor-grab')
    // Pick Garden 1 (row 0, y 0–40) and drag it below Mornings (row 2, 80–120).
    fireEvent.mouseDown(grip, { button: 0, clientX: 5, clientY: 20 })
    fireEvent.mouseMove(document, { clientX: 5, clientY: 60 })
    fireEvent.mouseMove(document, { clientX: 5, clientY: 110 })
    await settle()
    expect(row('g-1').className).toContain('opacity-30')
    expect(row('g-3').querySelector('[data-zen-garden-drop-line="bottom"]')).not.toBeNull()
    expect(document.querySelectorAll('[data-zen-garden-drop-line]').length).toBe(1)
    fireEvent.mouseUp(document, { clientX: 5, clientY: 110 })
    // Painted at once, before the daemon answers.
    expect(rowNames()).toEqual(['g-2', 'g-3', 'g-1'])
    await settle()
    expect(document.querySelector('[data-zen-garden-drop-line]')).toBeNull()
    expect(zenPosts()).toEqual([['zen/garden/reorder', { garden: 'g-1', to: 3 }]])
    expect(h.gardens.map((g) => g.id)).toEqual(['g-2', 'g-3', 'g-1'])
    await waitFor(() => expect(rowNames()).toEqual(['g-2', 'g-3', 'g-1']))
    expect(h.calls.filter((c) => c.method === 'POST').every((c) => c.hostKey === 'local')).toBe(true)
  })

  it('a drag that lands where it started, or a plain click on the grip, posts nothing', async () => {
    await mountSection()
    layOutRows()
    fireEvent.mouseDown(handle('g-2'), { button: 0, clientX: 5, clientY: 60 })
    fireEvent.mouseMove(document, { clientX: 5, clientY: 70 })
    fireEvent.mouseUp(document, { clientX: 5, clientY: 70 })
    fireEvent.mouseDown(handle('g-3'), { button: 0, clientX: 5, clientY: 100 })
    fireEvent.mouseUp(document, { clientX: 5, clientY: 100 })
    await settle()
    expect(zenPosts()).toEqual([])
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
  })

  it('keyboard: ArrowUp/ArrowDown on the grip moves the Garden one place, keeps focus and announces it', async () => {
    await mountSection()
    handle('g-3').focus()
    fireEvent.keyDown(handle('g-3'), { key: 'ArrowUp' })
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-3', 'g-2']))
    await settle()
    expect(document.activeElement).toBe(handle('g-3'))
    expect(announced()).toBe('Mornings moved to position 2 of 3.')
    // The top Garden can't go higher: nothing posts.
    fireEvent.keyDown(handle('g-1'), { key: 'ArrowUp' })
    fireEvent.keyDown(handle('g-1'), { key: 'ArrowDown' })
    await waitFor(() => expect(rowNames()).toEqual(['g-3', 'g-1', 'g-2']))
    expect(zenPosts()).toEqual([
      ['zen/garden/reorder', { garden: 'g-3', to: 2 }],
      ['zen/garden/reorder', { garden: 'g-1', to: 2 }],
    ])
  })

  it('keyboard: Space picks up, the arrows walk the drop line, Space drops with one post; Escape cancels', async () => {
    await mountSection()
    const grip = handle('g-1')
    grip.focus()
    fireEvent.keyDown(grip, { key: ' ' })
    await settle()
    expect(grip.getAttribute('aria-pressed')).toBe('true')
    expect(announced()).toContain('Picked up Garden 1, position 1 of 3.')
    fireEvent.keyDown(grip, { key: 'ArrowDown' })
    await settle()
    expect(announced()).toBe('Garden 1, position 2 of 3.')
    expect(row('g-3').querySelector('[data-zen-garden-drop-line="top"]')).not.toBeNull()
    fireEvent.keyDown(grip, { key: 'ArrowDown' })
    await settle()
    expect(announced()).toBe('Garden 1, position 3 of 3.')
    expect(row('g-3').querySelector('[data-zen-garden-drop-line="bottom"]')).not.toBeNull()
    // Nothing posts while carrying.
    expect(zenPosts()).toEqual([])
    fireEvent.keyDown(grip, { key: ' ' })
    await waitFor(() => expect(rowNames()).toEqual(['g-2', 'g-3', 'g-1']))
    expect(zenPosts()).toEqual([['zen/garden/reorder', { garden: 'g-1', to: 3 }]])
    expect(announced()).toBe('Garden 1 moved to position 3 of 3.')
    await settle()
    expect(document.activeElement).toBe(handle('g-1'))

    // Escape puts it down where it was.
    fireEvent.keyDown(handle('g-2'), { key: 'Enter' })
    fireEvent.keyDown(handle('g-2'), { key: 'ArrowDown' })
    fireEvent.keyDown(handle('g-2'), { key: 'Escape' })
    await settle()
    expect(handle('g-2').getAttribute('aria-pressed')).toBe('false')
    expect(document.querySelector('[data-zen-garden-drop-line]')).toBeNull()
    expect(announced()).toBe('Move cancelled. Garden 2 stays at position 1 of 3.')
    expect(zenPosts()).toEqual([['zen/garden/reorder', { garden: 'g-1', to: 3 }]])
  })

  it('a refused reorder puts the old order back and says why in a toast', async () => {
    await mountSection()
    layOutRows()
    h.failNext = 'unknown_garden'
    fireEvent.mouseDown(handle('g-3'), { button: 0, clientX: 5, clientY: 100 })
    fireEvent.mouseMove(document, { clientX: 5, clientY: 10 })
    fireEvent.mouseUp(document, { clientX: 5, clientY: 10 })
    // Optimistic first...
    expect(rowNames()).toEqual(['g-3', 'g-1', 'g-2'])
    // ...then back.
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3']))
    expect(zenPosts()).toEqual([['zen/garden/reorder', { garden: 'g-3', to: 1 }]])
    const toast = useToastStore.getState().toasts.at(-1)
    expect(toast?.type).toBe('error')
    expect(toast?.message).toBe('Couldn’t move “Mornings”: That Garden is gone. It may have been deleted somewhere else.')
    expect(announced()).toBe('Couldn’t move Mornings. That Garden is gone. It may have been deleted somewhere else.')
  })

  it('+ New Garden sits above the search, which sits above the list', async () => {
    await mountSection()
    const list = document.querySelector('[data-settings-id="zen-gardens.list"]') as HTMLElement
    const order = [...list.children].map((el) =>
      el.hasAttribute('data-zen-settings-new-garden')
        ? 'new'
        : el.hasAttribute('data-zen-gardens-search')
          ? 'search'
          : el.matches('[data-zen-gardens-list]')
            ? 'list'
            : null,
    )
    expect(order.filter(Boolean).slice(0, 3)).toEqual(['new', 'search', 'list'])
  })

  it('search filters by name, case-insensitive substring, live; × and Escape clear it', async () => {
    await mountSection()
    const search = screen.getByRole('searchbox', { name: 'Search Gardens' }) as HTMLInputElement
    fireEvent.change(search, { target: { value: 'GARDEN' } })
    expect(rowNames()).toEqual(['g-1', 'g-2'])
    fireEvent.change(search, { target: { value: 'orn' } })
    expect(rowNames()).toEqual(['g-3'])
    fireEvent.click(screen.getByRole('button', { name: 'Clear search' }))
    expect(search.value).toBe('')
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
    expect(screen.queryByRole('button', { name: 'Clear search' })).toBeNull()
    fireEvent.change(search, { target: { value: '2' } })
    expect(rowNames()).toEqual(['g-2'])
    fireEvent.keyDown(search, { key: 'Escape' })
    expect(search.value).toBe('')
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
    // Nothing posted: search is local.
    expect(zenPosts()).toEqual([])
  })

  it('search with no match says so', async () => {
    await mountSection()
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search Gardens' }), { target: { value: 'zzz' } })
    expect(rowNames()).toEqual([])
    expect(document.querySelector('[data-zen-gardens-no-match]')?.textContent).toBe('No Gardens match “zzz”')
  })

  it('while searching, reordering is off (dimmed grips, mouse and keys do nothing); rename still works', async () => {
    await mountSection()
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search Gardens' }), { target: { value: 'garden' } })
    expect(rowNames()).toEqual(['g-1', 'g-2'])
    layOutRows()
    const grip = handle('g-1')
    expect(grip.getAttribute('title')).toBe('Clear search to reorder')
    expect(grip.getAttribute('aria-disabled')).toBe('true')
    expect(grip.className).toContain('opacity-30')
    expect(grip.className).not.toContain('cursor-grab')
    fireEvent.mouseDown(grip, { button: 0, clientX: 5, clientY: 20 })
    fireEvent.mouseMove(document, { clientX: 5, clientY: 75 })
    fireEvent.mouseUp(document, { clientX: 5, clientY: 75 })
    fireEvent.keyDown(grip, { key: 'ArrowDown' })
    fireEvent.keyDown(grip, { key: ' ' })
    await settle()
    expect(grip.getAttribute('aria-pressed')).toBe('false')
    expect(document.querySelector('[data-zen-garden-drop-line]')).toBeNull()
    expect(zenPosts()).toEqual([])
    // Rename on a filtered row still works.
    fireEvent.change(nameField('g-2'), { target: { value: 'Garden Two' } })
    fireEvent.keyDown(nameField('g-2'), { key: 'Enter' })
    await waitFor(() => expect(zenPosts()).toEqual([['zen/garden/rename', { garden: 'g-2', name: 'Garden Two' }]]))
    // Cleared: the grip is live again.
    fireEvent.click(screen.getByRole('button', { name: 'Clear search' }))
    expect(handle('g-1').getAttribute('title')).toBe('Drag to reorder')
    expect(handle('g-1').className).toContain('cursor-grab')
  })

  it('Delete opens K2’s confirm dialog (a copy stays in history); Cancel does nothing', async () => {
    await mountSection()
    fireEvent.click(within(row('g-2')).getByRole('button', { name: 'Delete Garden 2' }))
    await settle()
    expect(dialogText()).toBe('Delete Garden 2? Its page moves to history in the Gardens folder, so a copy stays.')
    expect(useConfirmDialogStore.getState().confirmDestructive).toBe(true)
    expect(screen.getByText('Delete Garden 2?')).toBeTruthy()
    // No inline "are you sure" any more.
    expect(document.querySelector('[data-zen-garden-confirm]')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    await settle()
    expect(dialogText()).toBeNull()
    expect(zenPosts()).toEqual([])
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
  })

  it('confirming Delete posts {garden} and the row goes', async () => {
    await mountSection()
    fireEvent.click(within(row('g-2')).getByRole('button', { name: 'Delete Garden 2' }))
    await settle()
    // The dialog's destructive button (the row's own is "Delete Garden 2").
    fireEvent.click(screen.getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-3']))
    expect(zenPosts()).toEqual([['zen/garden/delete', { garden: 'g-2' }]])
    expect(dialogText()).toBeNull()
  })

  it('deleting the last Garden shows the refusal inline', async () => {
    h.gardens = [{ id: 'g-1', name: 'Garden 1', template: 'k2.texting@1', theme: null }]
    await mountSection()
    fireEvent.click(within(row('g-1')).getByRole('button', { name: 'Delete Garden 1' }))
    await settle()
    fireEvent.click(screen.getByRole('button', { name: 'Delete' }))
    await waitFor(() =>
      expect(screen.getByTestId('zen-garden-error-g-1').textContent).toBe('That’s your last Garden. You need at least one.'),
    )
    expect(rowNames()).toEqual(['g-1'])
  })

  it('+ New Garden opens the New Garden modal: “Start with the default” sends texting, “Start empty and ask my agent” sends blank', async () => {
    await mountSection()
    fireEvent.click(screen.getByRole('button', { name: 'New Garden' }))
    // An older daemon (no templates route): the two starts, as cards.
    await waitFor(() => expect(newGardenCards()).toEqual(['texting', 'blank']))
    fireEvent.change(screen.getByRole('textbox', { name: 'New Garden name' }), { target: { value: 'Launch room' } })
    fireEvent.click(newGardenEl('[data-zen-new-garden-create]'))
    await waitFor(() => expect(rowNames()).toHaveLength(4))
    expect(nameField(rowNames()[3]).value).toBe('Launch room')
    await waitFor(() => expect(document.querySelector('[data-testid="zen-new-garden-modal"]')).toBeNull())

    fireEvent.click(screen.getByRole('button', { name: 'New Garden' }))
    fireEvent.click(newGardenEl('[data-zen-new-garden-card="blank"]'))
    // Left unnamed: the first free "Garden N".
    expect((screen.getByRole('textbox', { name: 'New Garden name' }) as HTMLInputElement).value).toBe('Garden 5')
    fireEvent.click(newGardenEl('[data-zen-new-garden-create]'))
    await waitFor(() => expect(rowNames()).toHaveLength(5))
    expect(nameField(rowNames()[4]).value).toBe('Garden 5')

    expect(zenPosts()).toEqual([
      ['zen/garden/new', { name: 'Launch room', template: 'texting' }],
      ['zen/garden/new', { name: 'Garden 5', template: 'blank' }],
    ])
    expect(h.calls.filter((c) => c.method === 'POST').every((c) => c.hostKey === 'local')).toBe(true)
  })

  it('+ New Garden onto a taken name shows the 409 in the modal', async () => {
    await mountSection()
    fireEvent.click(screen.getByRole('button', { name: 'New Garden' }))
    h.failNext = 'garden_exists'
    fireEvent.change(screen.getByRole('textbox', { name: 'New Garden name' }), { target: { value: 'Ideas' } })
    fireEvent.click(newGardenEl('[data-zen-new-garden-card="blank"]'))
    fireEvent.click(newGardenEl('[data-zen-new-garden-create]'))
    await waitFor(() =>
      expect(newGardenEl('[data-zen-new-garden-error]').textContent).toBe('You already have a Garden called “Ideas”.'),
    )
    expect(rowNames()).toHaveLength(3)
  })

  it('Advanced: the global theme, names from theme/list; no per-Garden theme pick in Settings', async () => {
    // A theme the client has never heard of comes straight from the daemon.
    h.themes = ['basic', 'paper', 'midnight', 'sunrise']
    h.global = 'basic'
    await mountSection()
    expect(screen.queryByRole('button', { name: /^Theme for / })).toBeNull()
    advanced()
    expect(screen.queryByRole('button', { name: /^Theme for / })).toBeNull()

    await pickDropdown('Global Zen theme', 'sunrise')
    await waitFor(() => expect(useZenSettingsStore.getState().globalTheme).toBe('sunrise'))

    expect(zenPosts()).toEqual([['zen/theme/set', { name: 'sunrise' }]])
    expect(h.calls.filter((c) => c.method === 'POST').every((c) => c.hostKey === 'local')).toBe(true)
  })

  it('a theme refusal shows inline', async () => {
    await mountSection()
    advanced()
    h.failNext = 'unknown_theme'
    await pickDropdown('Global Zen theme', 'paper')
    await waitFor(() =>
      expect(screen.getByTestId('zen-gardens-theme-error').textContent).toBe('That theme is gone. Pick another one.'),
    )
  })

  it('a local zen_changed (a rename in a Zen window) re-reads the list', async () => {
    await mountSection()
    expect(h.sockets).toContain('local')
    const local = h.zenHandlers.filter((z) => z.hostKey === 'local')
    expect(local).toHaveLength(1)
    expect(h.zenHandlers.every((z) => z.hostKey === 'local')).toBe(true)
    // Renamed somewhere else (the Zen switcher, the CLI, an agent).
    h.gardens[2].name = 'Launch room'
    act(() => local[0].fn())
    await waitFor(() => expect(nameField('g-3').value).toBe('Launch room'))
  })

  it('stops listening when the section closes', async () => {
    await mountSection()
    expect(h.zenHandlers).toHaveLength(1)
    cleanup()
    expect(h.zenHandlers).toHaveLength(0)
  })

  it('a daemon that cannot be reached shows why, inline, with Try again', async () => {
    h.outdated = true
    render(<ZenGardensSection />)
    await waitFor(() => expect(screen.getByTestId('zen-gardens-load-error')).toBeTruthy())
    const card = screen.getByTestId('zen-gardens-load-error')
    expect(card.textContent).toContain('K2 couldn’t read your Gardens from this computer')
    expect(card.textContent).toContain('The server said: K2 on this computer is older than this app. Update it to use Gardens.')
    h.outdated = false
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3']))
    expect(screen.queryByTestId('zen-gardens-load-error')).toBeNull()
  })
})

describe('Settings → Gardens: a reply K2 can’t read', () => {
  it('says so in plain words, never the parser’s own text, with Try again', async () => {
    h.badList = true
    render(<ZenGardensSection />)
    const card = await screen.findByTestId('zen-gardens-load-error')
    expect(card.textContent).toContain('K2 couldn’t read your Gardens from this computer')
    expect(card.textContent).toContain('Its answer wasn’t a Gardens list K2 can read.')
    expect(card.textContent).not.toContain('no gardens in the answer')
    expect(card.textContent).not.toContain('The server said')
    expect(card.getAttribute('role')).toBe('alert')
    h.badList = false
    fireEvent.click(within(card).getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3']))
  })

  it('before the first answer it says it’s loading', async () => {
    render(<ZenGardensSection />)
    expect(screen.getByTestId('zen-gardens-loading').textContent).toContain('Loading your Gardens…')
    await waitFor(() => expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3']))
  })
})

describe('Settings → Gardens: two checkboxes per Garden (prd-garden-lock-and-sync-v1)', () => {
  it('each row has Lock garden and Keep in sync, with one-line tooltips', async () => {
    h.sync['g-2'] = { page: 'copy', theme: 'copy', locked: true }
    await mountSection()
    await waitFor(() => box('lock', 'g-1'))
    for (const id of ['g-1', 'g-2', 'g-3']) {
      expect(row(id).querySelectorAll('input[type="checkbox"]')).toHaveLength(2)
    }
    expect(box('lock', 'g-1').checked).toBe(false)
    expect(box('lock', 'g-2').checked).toBe(true)
    expect(box('sync', 'g-1').checked).toBe(true)
    expect(box('sync', 'g-2').checked).toBe(false)
    expect(box('sync', 'g-1').indeterminate).toBe(false)
    expect(within(row('g-1')).getByLabelText('Lock garden')).toBe(box('lock', 'g-1'))
    expect(within(row('g-1')).getByLabelText('Keep in sync with future template updates')).toBe(box('sync', 'g-1'))
    expect(document.querySelector('[data-zen-garden-lock="g-1"]')?.getAttribute('title')).toBe('Agents can’t change this Garden. You still can, and K2’s own updates still arrive.')
    expect(document.querySelector('[data-zen-garden-sync="g-1"]')?.getAttribute('title')).toBe(
      'Gets K2’s improvements to this Garden’s template and theme.',
    )
  })

  it('Lock posts {garden, locked: true}; the Undo toast unlocks again', async () => {
    await mountSection()
    await waitFor(() => box('lock', 'g-3'))
    fireEvent.click(box('lock', 'g-3'))
    await waitFor(() => expect(box('lock', 'g-3').checked).toBe(true))
    expect(zenPosts()).toEqual([['zen/garden/lock', { garden: 'g-3', locked: true }]])
    const toast = useToastStore.getState().toasts.at(-1) as { message: string; duration?: number; action?: { label: string; onClick(): void } }
    expect(toast.message).toBe('Mornings is locked')
    expect(toast.action?.label).toBe('Undo')
    await act(async () => toast.action?.onClick())
    await waitFor(() => expect(box('lock', 'g-3').checked).toBe(false))
    expect(zenPosts()).toEqual([
      ['zen/garden/lock', { garden: 'g-3', locked: true }],
      ['zen/garden/lock', { garden: 'g-3', locked: false }],
    ])
    expect(h.calls.filter((c) => c.method === 'POST').every((c) => c.hostKey === 'local')).toBe(true)
  })

  it('Keep in sync off / on posts part both; Undo puts the state back', async () => {
    await mountSection()
    await waitFor(() => box('sync', 'g-1'))
    fireEvent.click(box('sync', 'g-1'))
    await waitFor(() => expect(box('sync', 'g-1').checked).toBe(false))
    fireEvent.click(box('sync', 'g-1'))
    await waitFor(() => expect(box('sync', 'g-1').checked).toBe(true))
    expect(zenPosts()).toEqual([
      ['zen/garden/sync', { garden: 'g-1', part: 'both', sync: false }],
      ['zen/garden/sync', { garden: 'g-1', part: 'both', sync: true }],
    ])
    const toast = useToastStore.getState().toasts.at(-1) as { action?: { label: string; onClick(): void } }
    expect(toast.action?.label).toBe('Undo')
    await act(async () => toast.action?.onClick())
    await waitFor(() => expect(zenPosts().at(-1)).toEqual(['zen/garden/sync', { garden: 'g-1', undo: true }]))
  })

  it('mixed (page synced, theme a copy) shows a dash; one click syncs both', async () => {
    h.sync['g-2'] = { page: 'synced', theme: 'copy', locked: false }
    await mountSection()
    await waitFor(() => box('sync', 'g-2'))
    expect(box('sync', 'g-2').indeterminate).toBe(true)
    expect(box('sync', 'g-2').getAttribute('aria-checked')).toBe('mixed')
    fireEvent.click(box('sync', 'g-2'))
    await waitFor(() => expect(box('sync', 'g-2').indeterminate).toBe(false))
    expect(box('sync', 'g-2').checked).toBe(true)
    expect(zenPosts()).toEqual([['zen/garden/sync', { garden: 'g-2', part: 'both', sync: true }]])
  })

  it('Keep in sync checked (or the dash) shows the template it follows in a tag; off shows none', async () => {
    h.sync['g-2'] = { page: 'synced', theme: 'copy', locked: false }
    await mountSection()
    await waitFor(() => box('sync', 'g-1'))
    const tag = (id: string): Element | null => document.querySelector(`[data-zen-garden-sync-template="${id}"]`)
    // Checked: the start's own name, to the right of the label, inside it.
    expect(box('sync', 'g-1').checked).toBe(true)
    expect(tag('g-1')?.textContent).toBe('Default layout')
    const label = document.querySelector('[data-zen-garden-sync="g-1"]')
    expect(label?.contains(tag('g-1'))).toBe(true)
    expect(label?.lastElementChild).toBe(tag('g-1'))
    // The dash: a catalog Garden's tag reads the template id's name (no catalog loaded).
    expect(box('sync', 'g-2').indeterminate).toBe(true)
    expect(tag('g-2')?.textContent).toBe('Diary')
    // Unchecked: no tag.
    fireEvent.click(box('sync', 'g-1'))
    await waitFor(() => expect(box('sync', 'g-1').checked).toBe(false))
    expect(tag('g-1')).toBeNull()
  })

  it('a catalog Garden’s tag uses the catalog’s label once the catalog is read', async () => {
    h.templates = [
      { id: 'k2.texting@1', short: 'texting', label: 'Start with the default', description: 'd', section: 'start', newUsers: true },
      { id: 'k2.diary@1', short: 'diary', label: 'My Diary', description: 'A journal.', section: 'catalog', newUsers: true },
    ]
    await mountSection()
    await waitFor(() => expect(document.querySelector('[data-zen-garden-sync-template="g-2"]')?.textContent).toBe('My Diary'))
  })

  it('a Garden made from scratch: Keep in sync is off and disabled, with the tooltip, and no tag', async () => {
    await mountSection()
    await waitFor(() => box('sync', 'g-3'))
    expect(box('sync', 'g-3').disabled).toBe(true)
    expect(box('sync', 'g-3').checked).toBe(false)
    expect(document.querySelector('[data-zen-garden-sync="g-3"]')?.getAttribute('title')).toBe(
      'Made from scratch, no template to follow',
    )
    expect(document.querySelector('[data-zen-garden-sync-template="g-3"]')).toBeNull()
    fireEvent.click(box('sync', 'g-3'))
    await settle()
    expect(zenPosts()).toEqual([])
    // Lock still works on it.
    expect(box('lock', 'g-3').disabled).toBe(false)
  })

  it('an older daemon (no `locked` in zen/sync): no Lock checkbox, Keep in sync stays', async () => {
    h.lockSupported = false
    await mountSection()
    await waitFor(() => box('sync', 'g-1'))
    expect(document.querySelector('[data-zen-garden-lock]')).toBeNull()
    expect(screen.queryByLabelText('Lock garden')).toBeNull()
  })

  it('none of the removed controls or captions are on the screen', async () => {
    h.sync['g-1'] = { page: 'copy', theme: 'copy', locked: false }
    await mountSection()
    await waitFor(() => box('sync', 'g-1'))
    advanced()
    const text = document.querySelector('[data-zen-gardens-section]')?.textContent ?? ''
    for (const gone of [
      'Follow global',
      'Garden catalog',
      'New for your Gardens',
      'Keep my previous look',
      'Preview in Zen',
      'Preview',
      'Sync with K2’s default',
      'Sync theme with',
      'K2’s default has changed',
      'This release changed',
      'Gets K2’s improvements',
      'Your own copy',
      'They live on this computer',
      'Every Garden uses it unless',
    ]) {
      expect(text, gone).not.toContain(gone)
    }
    expect(document.querySelector('[data-zen-garden-news], [data-zen-sync-keep-previous], [data-zen-sync-newer], [data-zen-sync-confirm]')).toBeNull()
    expect(text).toContain('Your Zen pages on this computer.')
  })
})

describe('Settings → Gardens: the Garden catalog, and no widget permissions (prd-zen-user-widgets-v2)', () => {
  const STARTS = [
    { id: 'k2.texting@1', short: 'texting', label: 'Start with the default', description: 'd', section: 'start', newUsers: true },
    { id: 'k2.blank@1', short: 'blank', label: 'Start empty and ask my agent', description: 'e', section: 'start', newUsers: true },
  ]
  const DIARY = {
    id: 'k2.diary@1',
    short: 'diary',
    label: 'Diary',
    description: 'A haunted journal.',
    section: 'catalog',
    newUsers: false,
  }
  let savedHomes: ReturnType<typeof useHomesStore.getState>['homes']

  beforeEach(() => {
    savedHomes = useHomesStore.getState().homes
    useHomesStore.setState({
      homes: [
        {
          id: 'home-work',
          name: 'Work',
          rows: [
            { address: 'alice::local', workspaceId: 'w1', label: 'Alice' },
            { address: 'julie::box.example.k2.dev', workspaceId: 'w2', label: 'Julie' },
          ],
        },
      ],
      selectedId: 'home-work',
    })
  })
  afterEach(() => {
    useHomesStore.setState({ homes: savedHomes })
  })

  it('Rosson 2026-10-08: the Diary is the first card in + New Garden; Create posts no grant (no permissions)', async () => {
    h.templates = [...STARTS, DIARY]
    await mountSection()
    fireEvent.click(screen.getByRole('button', { name: 'New Garden' }))
    await waitFor(() => expect(newGardenCards()).toEqual(['diary', 'texting', 'blank']))
    expect(newGardenEl('[data-zen-new-garden-card="diary"]').getAttribute('aria-checked')).toBe('true')
    expect(newGardenEl('[data-zen-new-garden-card="diary"] [data-zen-garden-sketch="diary"]')).not.toBeNull()
    // Nothing to agree to: no consent line, no scope picker, no Sending choice.
    expect(document.querySelector('[data-zen-new-garden-consent], [data-testid="zen-new-garden-modal"] select, [data-zen-sending-choice]')).toBeNull()
    fireEvent.change(screen.getByRole('textbox', { name: 'New Garden name' }), { target: { value: 'Notebook' } })
    fireEvent.click(newGardenEl('[data-zen-new-garden-create]'))
    await waitFor(() => expect(rowNames()).toHaveLength(4))
    expect(nameField(rowNames()[3]).value).toBe('Notebook')
    expect(zenPosts()).toEqual([['zen/garden/new', { name: 'Notebook', template: 'diary' }]])
  })

  it('R5: nothing is ever appended; the plain starts post no grant', async () => {
    h.templates = [...STARTS, DIARY]
    await mountSection()
    expect(rowNames()).toEqual(['g-1', 'g-2', 'g-3'])
    fireEvent.click(screen.getByRole('button', { name: 'New Garden' }))
    await waitFor(() => expect(newGardenCards()).toEqual(['diary', 'texting', 'blank']))
    fireEvent.click(newGardenEl('[data-zen-new-garden-card="texting"]'))
    expect(document.querySelector('[data-zen-new-garden-consent]')).toBeNull()
    fireEvent.click(newGardenEl('[data-zen-new-garden-create]'))
    await waitFor(() => expect(rowNames()).toHaveLength(4))
    expect(zenPosts()).toEqual([['zen/garden/new', { name: 'Garden 4', template: 'texting' }]])
  })

  it('prd-garden-lock-and-sync-v1: no Garden catalog area in Settings (New Garden has the cards)', async () => {
    h.templates = [...STARTS, DIARY]
    await mountSection()
    expect(document.querySelector('[data-zen-settings-catalog-area], [data-zen-catalog-card]')).toBeNull()
    expect(ZEN_GARDENS_MANIFEST.map((e) => e.id)).not.toContain('zen-gardens.catalog')
  })

  it('prd-garden-lock-and-sync-v1: every search entry lands on something on the page, Advanced shown', async () => {
    await mountSection()
    advanced()
    // The Advanced entry lands on the section that holds the theme and folder.
    const adv = document.querySelector('[data-settings-id="zen-gardens.advanced"]') as HTMLElement
    expect(adv.querySelector('[data-settings-id="zen-gardens.theme"]')).not.toBeNull()
    expect(adv.querySelector('[data-settings-id="zen-gardens.folder"]')).not.toBeNull()
    for (const e of ZEN_GARDENS_MANIFEST) {
      expect(document.querySelector(`[data-settings-id="${e.id}"]`), e.id).not.toBeNull()
    }
  })

  it('Rosson 2026-10-08: nothing in Settings mentions widget permissions, sending switches or grants', async () => {
    h.templates = [...STARTS, DIARY]
    h.gardens.push({ id: 'g-diary', name: 'Diary', template: 'k2.diary@1', theme: null })
    await mountSection()
    for (const gone of [
      '[data-zen-settings-grants]',
      '[data-zen-settings-grant]',
      '[data-zen-settings-grant-sending]',
      '[data-zen-settings-grant-resume]',
      '[data-zen-settings-grant-revoke]',
      '[data-settings-id="zen-gardens.widgets"]',
    ]) {
      expect(document.querySelector(gone), gone).toBeNull()
    }
    const text = document.querySelector('[data-zen-gardens-section]')?.textContent ?? ''
    expect(text).not.toMatch(/permission|sending on|sending off|turn off|grant/i)
    expect(h.calls.some((c) => String(c.route).startsWith('zen/widget/'))).toBe(false)
    // The search manifest has no widget-permissions entry either. Garden
    // data grants (prd-gardens-local-services-v1 rev 3, Rosson 2026-10-14)
    // are which AGENTS may read a widget's data, not widget permissions;
    // they live on the Local Data page (0.45.7: its own page in the
    // Gardens group, its own entry and test), not on this one.
    expect(document.querySelector('[data-garden-data-stub]')).toBeNull()
    expect(ZEN_GARDENS_MANIFEST.map((e) => e.id)).not.toContain('zen-gardens.widgets')
    expect(ZEN_GARDENS_MANIFEST.map((e) => e.id)).not.toContain('zen-gardens.data')
    expect(JSON.stringify(ZEN_GARDENS_MANIFEST)).not.toMatch(/permission|grant|sending/i)
  })
})

describe('Settings → Gardens → Local Data (0.45.7 page; 0.46.3: inside each Garden)', () => {
  it('0.46.3: there is no Local Data nav row to click any more', async () => {
    render(<Settings />)
    await settle()
    expect(screen.queryByRole('button', { name: 'Local Data' })).toBeNull()
    expect(document.querySelector('[data-settings-nav="zen-widget-data"]')).toBeNull()
  })

  it('0.46.3: the Local Data link and search entry land on Settings → Gardens (Not in a Garden), not a page of their own', async () => {
    expect(ZEN_WIDGET_DATA_MANIFEST).toHaveLength(1)
    const entry = ZEN_WIDGET_DATA_MANIFEST[0]
    expect(entry.id).toBe('zen-gardens.data')
    expect(entry.section).toBe('zen-widget-data')
    useGardensLandingStore.setState({ landing: null })
    useSettingsStore.setState({ activeSection: entry.section })
    render(<Settings />)
    await waitFor(() => expect(useSettingsStore.getState().activeSection).toBe('zen-gardens'))
    expect(useGardensLandingStore.getState().landing).toEqual({ garden: null, part: 'data' })
    expect(document.querySelector('[data-zen-widget-data-section]')).toBeNull()
  })

  it('not set up: a Local Data link lands on Gardens, where setup is, and nothing is posted', async () => {
    h.setUp = false
    h.gardens = []
    useSettingsStore.setState({ activeSection: 'zen-widget-data' })
    render(<Settings />)
    await waitFor(() => expect(document.querySelector('[data-zen-gardens-setup]')).not.toBeNull())
    expect(useSettingsStore.getState().activeSection).toBe('zen-gardens')
    expect(document.querySelector('[data-garden-data-stub]')).toBeNull()
    expect(zenPosts()).toEqual([])
  })

  it('links to External Data, the next page in the Gardens group', async () => {
    // The page alone: the link only routes; External Data itself isn't faked here.
    useSettingsStore.setState({ activeSection: 'zen-widget-data' })
    render(<ZenWidgetDataSection />)
    await waitFor(() => expect(document.querySelector('[data-zen-widget-data-sources-link]')).not.toBeNull())
    fireEvent.click(screen.getByRole('button', { name: 'Open External Data' }))
    expect(useSettingsStore.getState().activeSection).toBe('data-sources')
  })

  it('Rosson 2026-10-15: search finds both pages by the new names and the old ones', () => {
    const entries = [...ZEN_WIDGET_DATA_MANIFEST, ...DATA_SOURCES_MANIFEST]
    const top = (q: string): string => searchManifest(entries, q)[0].section
    expect(ZEN_WIDGET_DATA_MANIFEST[0].label).toBe('Local Data')
    expect(DATA_SOURCES_MANIFEST[0].label).toBe('External Data')
    expect(top('local data')).toBe('zen-widget-data')
    expect(top('widget data')).toBe('zen-widget-data')
    expect(top('external data')).toBe('data-sources')
    expect(top('data sources')).toBe('data-sources')
  })
})
