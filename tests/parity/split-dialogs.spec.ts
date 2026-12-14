// A dialog that a pane draws is the whole window's: its box is never under the next pane, and its dim reaches every edge.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim, MOCK_HOST, MOCK_PORT } from './mock-daemon'

const agent = {
  id: 'p-atlas', name: 'Atlas', handle: 'atlas', path: '/srv/atlas', color: '#7c3aed', tabOrder: 0, lastOpenedAt: null, worktreeMode: 0, iconUrl: null, focusGroupId: null, pinned: 0, manuallyActive: 0,
  lastInteractionAt: null, createdAt: 1700000000, agentEnabled: 1, heartbeatEnabled: 0, agentMode: 'agent', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null,
  workspaces: [{ id: 'w-atlas', projectId: 'p-atlas', sectionId: null, type: 'branch', branch: null, name: 'main', tabOrder: 0, worktreePath: null, navVisible: 1, createdAt: 1700000000 }],
}

async function boot(page: Page, style: string): Promise<void> {
  await installTauriShim(page)
  await installMockDaemon(page)
  const on = (path: string, json: unknown): Promise<void> => page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/${path}**`, (r) => r.fulfill({ json }))
  await on('projects/list', [agent])
  await on('workspace/ensure-pinned-chat', { sessionId: 's-main', claudeSessionId: 'c-main', resumedExisting: true, command: 'claude', args: [], cols: 100, rows: 30, reused: true, provider: 'claude' })
  await on('workspace/handle', { handle: 'atlas' })
  await on('sessions/v2/spawn', { sessionId: 's-atlas', agentName: 'atlas', cols: 100, rows: 30, reused: false })
  await on('inbox/list', [{ id: 'i1', filename: 'i1.md', title: 'Pricing page', from: 'alex', date: '2026-12-13', preview: '', state: 'inbox', priority: 'normal', type: 'note', created: '2026-12-13' }])
  await on('inbox/read', { id: 'i1', content: 'Ready to read.' })
  await on('mail/inboxes', { inboxes: [] })
  await page.addInitScript((s) => {
    const palette = s === 'glass' ? 'obsidian' : 'charcoal'
    for (const [k, v] of Object.entries({ 'k2.style': s, 'k2.palette': palette, 'k2.palette.dark': palette, 'k2.scheme': 'dark', 'k2.style.migrated': '1', 'k2.style.migrated-0-46-11-glass': '1' })) localStorage.setItem(k, v)
  }, style)
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
  await page.evaluate(async () => {
    const [view, nav, projects] = await Promise.all([import('/stores/page-view.ts'), import('/stores/nav-mode.ts'), import('/stores/projects.ts')])
    await projects.useProjectsStore.getState().fetchProjects()
    nav.useNavModeStore.setState({ mode: 'server', pending: null })
    view.usePageViewStore.getState().setPage('agents')
  })
  await page.locator('[data-agent-row]', { hasText: 'Atlas' }).first().click()
  await page.waitForTimeout(800)
}

/** Where a press lands that is neither the dialog nor its dim, and how many boxes say a dim is up in them. */
const reach = (page: Page): Promise<{ past: string[]; marks: number }> => page.evaluate(() => {
  const past = new Set<string>()
  for (let x = 4; x < innerWidth; x += 11) for (let y = 4; y < innerHeight; y += 11) {
    const at = document.elementFromPoint(x, y)
    if (!at?.closest('[data-scrim], [data-dialog-box]')) past.add(`${at?.tagName.toLowerCase()} ${at?.getAttribute('class')?.slice(0, 50) ?? ''} at ${x},${y}`)
  }
  return { past: [...past].slice(0, 5), marks: document.querySelectorAll('[data-dim-in]').length }
})

for (const style of ['glass', 'terminal']) {
  test(`guard: ${style}: Pin Dimensions from the first of two panes covers the window, and leaves no mark`, async ({ page }) => {
    await boot(page, style)
    await page.keyboard.press('Meta+t')
    await page.waitForTimeout(1200)
    await page.keyboard.press('Meta+d')
    await expect(page.locator('[data-pane-tab-id]:visible')).toHaveCount(2)
    expect((await reach(page)).marks).toBe(0)
    await page.locator('[data-pane-tab-id]:visible').first().click({ button: 'right' })
    await page.locator('[data-context-menu-item]', { hasText: 'Pin Dimensions' }).click()
    const box = page.locator('[data-dialog-box]')
    await expect(box).toBeVisible()
    expect((await reach(page)).past).toEqual([])
    // Another tab comes up under it, as a notice opens one: the marks go with the dialog, and come back with it.
    const show = (which: 'first' | 'last'): Promise<void> => page.evaluate(async (w) => {
      const t = (await import('/stores/tabs.ts')).useTabsStore
      const tabs = t.getState().tabs
      t.getState().setActiveTab((w === 'first' ? tabs[0] : tabs[tabs.length - 1]).id)
    }, which)
    await show('first')
    await expect(box).toBeHidden()
    await expect.poll(async () => (await reach(page)).marks).toBe(0)
    await show('last')
    await expect(box).toBeVisible()
    await expect.poll(async () => (await reach(page)).past).toEqual([])
    await page.keyboard.press('Escape')
    await expect(box).toHaveCount(0)
    expect((await reach(page)).marks).toBe(0)
  })

  test(`guard: ${style}: Chat about this covers the window, from one pane and from the first of two`, async ({ page }) => {
    await boot(page, style)
    await page.locator('[data-tab-rail]').nth(1).click()
    for (const panes of [1, 2]) {
      if (panes === 2) {
        await page.keyboard.press('Meta+d')
        await page.waitForTimeout(1500)
      }
      await page.getByText('Pricing page', { exact: true }).first().click()
      await page.getByRole('button', { name: 'Chat about this' }).first().click()
      await expect(page.locator('[data-dialog-box]')).toBeVisible()
      expect((await reach(page)).past, `${panes}`).toEqual([])
      await page.keyboard.press('Escape')
      await expect(page.locator('[data-dialog-box]')).toHaveCount(0)
      expect((await reach(page)).marks).toBe(0)
    }
  })
}
