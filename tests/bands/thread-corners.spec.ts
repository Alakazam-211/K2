// Two things at once, where a Thread meets a rounded corner: its bands fade out,
// and nothing in it paints past the curve. The tab body and the split pane are
// the app's own; in the split pane the Thread is the app's own nodes, moved in.
import { expect, test, type Page } from '@playwright/test'
import { PNG } from 'pngjs'
import { connectToMockDaemon, DEFAULT_SETTINGS, FREEZE_CSS, installMockDaemon, installTauriShim, MOCK_HOST, MOCK_PORT } from '../parity/mock-daemon'

const ROOT = '/home/alex/agents/harbor'
const PROJECT = {
  id: 'p-harbor', name: 'Harbor', handle: 'harbor', path: ROOT, color: '#0f766e', tabOrder: 0, lastOpenedAt: null, worktreeMode: 0, iconUrl: null, focusGroupId: null, pinned: 0, manuallyActive: 0, lastInteractionAt: null, createdAt: 1700000000,
  agentEnabled: 1, heartbeatEnabled: 0, agentMode: 'agent', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null, allowRemoteInstruct: 0, dnsManageEnabled: 0, agentsCanCreateConnections: 0, defaultAgent: 'claude', sessionsInThread: 1,
  workspaces: [{ id: 'w-harbor', projectId: 'p-harbor', sectionId: null, type: 'branch', branch: null, name: 'main', tabOrder: 0, worktreePath: null, navVisible: 1, createdAt: 1700000000 }],
}
const ITEMS = Array.from({ length: 24 }, (_, i) => ({ collection: 'thread', seq: i + 1, id: `m${i}`, doc: { id: `m${i}`, kind: 'text', from: i % 2 ? 'owner' : 'k2', body: `Line ${i}: the cuts are built with this, and the cover is frame thirty one.`, created_at: 1_700_000_000 + i * 60, mine: i % 2 === 1 } }))
const ANSWERS: Record<string, unknown> = {
  '/boot-status': { version: '9.8.3', protocol: 1, phase: 'ready', detail: '', features: ['docs-cores-v1', 'thread-attachments-v1', 'thread-images-v1'] },
  '/cli/projects/list': [PROJECT],
  '/cli/auth/whoami': { username: 'alex', role: 'owner', owner: true },
  '/cli/settings/get': DEFAULT_SETTINGS,
  '/cli/first-run/status': { enabled: false, hidden: true, finished: true, rows: [] },
  '/cli/thread': { conversation_id: 'c', items: ITEMS, has_more: false },
  '/cli/sessions/lookup-by-agent': { sessionAlive: false, sessionId: null },
  '/cli/workspace/ensure-pinned-chat': { sessionId: 's-main', claudeSessionId: 'c-main', resumedExisting: true, command: 'claude', args: [], cols: 100, rows: 30, reused: true, provider: 'claude' },
  '/cli/sessions/v2/spawn': { sessionId: 's-1', agentName: 'harbor', cols: 100, rows: 30, reused: false },
  '/cli/compute/shared': { offers: [], shared: [], offersIn: false, byAssign: false },
}

async function boot(page: Page): Promise<void> {
  await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'reduce' })
  await page.addInitScript(() => {
    for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': 'glass', 'k2.palette': 'obsidian', 'k2.palette.dark': 'obsidian', 'k2.scheme': 'dark', 'k2.choice.glass.corner-shape': 'squircle' })) localStorage.setItem(k, v)
  })
  await installTauriShim(page)
  await installMockDaemon(page)
  await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/**`, (route) => {
    const { pathname, searchParams } = new URL(route.request().url())
    if (pathname === '/cli/fs/read-file') return route.fulfill({ json: { content: `# ${searchParams.get('path')}` } })
    return pathname in ANSWERS ? route.fulfill({ json: ANSWERS[pathname] }) : route.fallback()
  })
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 60_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 60_000 })
  await page.waitForTimeout(1500)
  // The agent's Thread over the whole tab body, both drawers closed.
  await page.evaluate(async () => {
    const load = (f: string): Promise<Record<string, { getState: () => Record<string, (...a: unknown[]) => unknown>; setState: (s: unknown) => void }>> => import(/* @vite-ignore */ f)
    const projects = (await load('/stores/projects.ts')).useProjectsStore
    await projects.getState().fetchProjects()
    ;(await load('/stores/nav-mode.ts')).useNavModeStore.setState({ mode: 'server', pending: null })
    ;(await load('/stores/page-view.ts')).usePageViewStore.getState().setPage('agents')
    projects.getState().setActiveWorkspace('p-harbor', 'w-harbor')
    const request = (await load('/stores/session-view-request.ts')) as unknown as { requestSessionView: (p: string, v: string) => void }
    const fold = async (): Promise<void> => {
      ;(await load('/stores/panels.ts')).usePanelsStore.setState({ leftPanelOpen: false, rightPanelOpen: false })
      ;(await load('/stores/sidebar.ts')).useSidebarStore.setState({ isCollapsed: true })
    }
    await fold()
    await new Promise((r) => setTimeout(r, 1500))
    request.requestSessionView('p-harbor', 'thread')
  })
  // The agent's own chat is the pinned tab. Saved settings can arrive late and open a drawer over it.
  const fold = (): Promise<void> =>
    page.evaluate(async () => {
      const panels = await import(/* @vite-ignore */ '/stores/panels.ts' as string), sidebar = await import(/* @vite-ignore */ '/stores/sidebar.ts' as string)
      panels.usePanelsStore.setState({ leftPanelOpen: false, rightPanelOpen: false })
      sidebar.useSidebarStore.setState({ isCollapsed: true })
    })
  const chat = page.locator('[data-tab-rail]').locator('visible=true').first()
  await chat.waitFor({ timeout: 40_000 })
  await fold()
  await chat.click()
  await page.waitForTimeout(1500)
  await fold()
  await expect(page.locator('[data-zen-bubble]').locator('visible=true').first()).toBeVisible({ timeout: 30_000 })
  expect(await page.evaluate(() => document.documentElement.dataset.squircle)).toBe('native')
}

/** Three panes in the tab on show; the Thread's own nodes go into the last one's body. */
async function split(page: Page): Promise<void> {
  await page.evaluate(() => {
    const host = Array.from(document.querySelectorAll<HTMLElement>('[data-thread-floats-host]')).find((e) => e.getClientRects().length && e.querySelector('[data-band-ground]'))!
    ;(window as unknown as { __thread: Node }).__thread = host.cloneNode(true)
  })
  await page.evaluate(async (root) => {
    const t = await import(/* @vite-ignore */ '/stores/tabs.ts' as string)
    t.useTabsStore.getState().openFileAsTab(`${root}/README.md`)
    await new Promise((r) => setTimeout(r, 1500))
    const { activeTabId, tabs } = t.useTabsStore.getState()
    const item = (n: string): unknown => ({ id: `i-${n}`, type: 'file-viewer', data: { filePath: `${root}/${n}.md` }, pinned: true })
    t.useTabsStore.setState({
      tabs: tabs.map((x: { id: string; paneGroups: Map<string, unknown> }) => {
        if (x.id !== activeTabId) return x
        const g = new Map(x.paneGroups)
        const first = [...g.keys()][0]
        for (const n of ['b', 'c']) g.set(n, { id: n, items: [item(n), item(`${n}2`)], activeItemIndex: 0 })
        return { ...x, paneGroups: g, mosaicTree: { direction: 'row', first, second: { direction: 'row', first: 'b', second: 'c', splitPercentage: 50 }, splitPercentage: 30 } }
      }),
    })
  }, ROOT)
  await page.waitForTimeout(1500)
  await page.evaluate(() => {
    const bodies = Array.from(document.querySelectorAll<HTMLElement>('[data-pane-group-id]:not([data-pane-solo]) > [data-toast-host="pane"]')).filter((e) => e.getClientRects().length)
    const n = (window as unknown as { __thread: HTMLElement }).__thread
    n.style.cssText += ';position:absolute;inset:0;width:auto;height:auto;z-index:50;background:var(--color-bg)'
    bodies[bodies.length - 1].append(n)
  })
}

type Cut = { x: number; y: number; w: number; h: number; r: number[]; n: number }
/** Every rounded box round the Thread that cuts, as its curve. */
const cuts = (page: Page): Promise<{ box: number[]; cuts: Cut[] }> =>
  page.evaluate(() => {
    const host = Array.from(document.querySelectorAll<HTMLElement>('[data-thread-floats-host]')).find((e) => e.getClientRects().length && e.querySelector('[data-band-ground]'))!
    const out = []
    for (let p: HTMLElement | null = host; p && p !== document.body; p = p.parentElement) {
      const c = getComputedStyle(p)
      const r = [c.borderTopLeftRadius, c.borderTopRightRadius, c.borderBottomRightRadius, c.borderBottomLeftRadius].map(parseFloat)
      if (!r.some((v) => v > 0) || (c.overflowX === 'visible' && c.clipPath === 'none')) continue
      const b = p.getBoundingClientRect()
      const e = parseFloat(c.borderTopWidth) || 0
      const k = parseFloat(/superellipse\(([\d.]+)\)/.exec(c.getPropertyValue('corner-top-left-shape'))?.[1] ?? '1')
      out.push({ x: b.left + e, y: b.top + e, w: b.width - 2 * e, h: b.height - 2 * e, r: r.map((v) => Math.max(0, v - e)), n: 2 ** k })
    }
    const b = host.getBoundingClientRect()
    return { box: [b.left, b.top, b.width, b.height], cuts: out }
  })
/** How far (px) a point lies outside the tightest of the curves. */
const outside = (cs: Cut[], X: number, Y: number): number =>
  Math.max(
    ...cs.map((c) => {
      const x = X - c.x, y = Y - c.y, left = x < c.w / 2, up = y < c.h / 2, r = c.r[up ? (left ? 0 : 1) : left ? 3 : 2]
      const u = r ? 1 - (left ? x : c.w - x) / r : 0, v = r ? 1 - (up ? y : c.h - y) / r : 0
      const d = Math.min(x, y, c.w - x, c.h - y)
      return -(u > 0 && v > 0 ? Math.min(d, (1 - (u ** c.n + v ** c.n) ** (1 / c.n)) * r) : d)
    }),
  )

/** What the Thread shows: a sheet over all of it, a sheet under its bands (as a
 *  coloured message is), or upright stripes under them. */
const show = (page: Page, what: 'over' | 'under' | 'stripes'): Promise<void> =>
  page.evaluate((what) => {
    document.querySelectorAll('[data-sheet]').forEach((e) => e.remove())
    const g = Array.from(document.querySelectorAll<HTMLElement>('[data-band-ground]')).find((e) => e.getClientRects().length)!
    const s = document.createElement('i')
    s.dataset.sheet = ''
    s.style.cssText = `position:absolute;inset:0;background:${what === 'stripes' ? 'repeating-linear-gradient(90deg, black 0 4px, white 4px 8px)' : 'magenta'}${what === 'over' ? ';z-index:30' : ''}`
    ;(what === 'over' ? g : g.querySelector('[data-testid="agent-session-thread-list-slot"]')!).append(s)
  }, what)

async function picture(page: Page, box: number[], css = ''): Promise<PNG> {
  const t = await page.addStyleTag({ content: css || ':root{}' })
  // The band draws only once the list has scrolled, and only counts while it blurs.
  const blurs = await page.evaluate(() => {
    const b = Array.from(document.querySelectorAll<HTMLElement>('[data-band-ground] .k2-header-blur')).find((e) => e.getClientRects().length)!
    b.dataset.scrolled = '1'
    return getComputedStyle(b.firstElementChild!).backdropFilter
  })
  expect(blurs).toMatch(/blur\(/)
  await page.waitForTimeout(250)
  const img = PNG.sync.read(await page.screenshot({ clip: { x: Math.floor(box[0]) - 4, y: Math.floor(box[1]) - 4, width: Math.ceil(box[2]) + 8, height: Math.ceil(box[3]) + 4 } }))
  await t.evaluate((e) => (e as Element).remove())
  return img
}

/** The largest change in how sharp the stripes are between two rows, over the header band's fade. */
function headerStep(img: PNG): number {
  const x0 = Math.round(img.width * 0.3), rows: number[] = []
  for (let j = 0; j < 118; j++) {
    const v = Array.from({ length: 48 }, (_, i) => img.data[(j * img.width + x0 + i) * 4 + 1]).sort((a, b) => a - b)
    rows.push(v[43] - v[5])
  }
  return Math.max(...rows.slice(53).map((v, i) => Math.abs(v - rows[i + 52])))
}

const HIDDEN = ['', ' *', ' *::before', ' *::after'].map((s) => `[data-thread-floats-host]${s}`).join(',') + '{visibility:hidden!important}'
/** A band that loses its fade steps by over 230, and a sound one by 18 at most. */
const STEP = 24

for (const [where, go] of [['the tab body', async () => {}], ['a split pane', split]] as [string, (page: Page) => Promise<void>][])
  test(`guard: in ${where} the Thread's bands fade, and nothing paints past the curve`, async ({ page }) => {
    await boot(page)
    await go(page)
    for (const base of [16, 28]) {
      await page.evaluate((b) => document.documentElement.style.setProperty('--radius-base', `${b}px`), base)
      const { box, cuts: cs } = await cuts(page)
      expect(Math.max(...cs.flatMap((c) => c.r))).toBeGreaterThan(8)
      for (const what of ['over', 'under'] as const) {
        await show(page, what)
        const got = await picture(page, box)
        const bare = await picture(page, box, HIDDEN)
        const past = [0, 0, 0, 0]
        for (let j = 0; j < got.height; j++)
          for (let i = 0; i < got.width; i++) {
            const left = i < 56, right = i >= got.width - 56, up = j < 56, down = j >= got.height - 56
            if (!(left || right) || !(up || down)) continue
            if (outside(cs, Math.floor(box[0]) - 4 + i + 0.5, Math.floor(box[1]) - 4 + j + 0.5) <= 1) continue
            const k = (j * got.width + i) * 4
            if ([0, 1, 2].some((c) => Math.abs(got.data[k + c] - bare.data[k + c]) > 10)) past[(down ? 2 : 0) + (right ? 1 : 0)]++
          }
        expect([where, `Corners ${base}`, `a sheet ${what} the bands`, past]).toEqual([where, `Corners ${base}`, `a sheet ${what} the bands`, [0, 0, 0, 0]])
      }
      await show(page, 'stripes')
      expect([where, `Corners ${base}`, headerStep(await picture(page, box)) <= STEP]).toEqual([where, `Corners ${base}`, true])
    }
  })
