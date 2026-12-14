// While a question is up, the app's own shortcuts open no page, tab or other agent over it; a search, a list or a guide
// closes for them (src/renderer/lib/dialog-keys.ts, commandHeld). Real keys, in the real app.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim, MOCK_HOST, MOCK_PORT } from './mock-daemon'

const agent = {
  id: 'p-atlas', name: 'Atlas', handle: 'atlas', path: '/srv/atlas', color: '#7c3aed', tabOrder: 0, lastOpenedAt: null, worktreeMode: 0, iconUrl: null, focusGroupId: null, pinned: 0, manuallyActive: 0,
  lastInteractionAt: null, createdAt: 1700000000, agentEnabled: 1, heartbeatEnabled: 0, agentMode: 'agent', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null,
  workspaces: [{ id: 'w-atlas', projectId: 'p-atlas', sectionId: null, type: 'branch', branch: null, name: 'main', tabOrder: 0, worktreePath: null, navVisible: 1, createdAt: 1700000000 }],
}
const SCREEN = JSON.stringify({ event: 'snapshot', payload: { paneId: 'p', cols: 80, rows: 24, grid: [], scrollback: [], cursor: { row: 0, col: 0, visible: true }, version: 1, displayOffset: 0, mouseReport: false, sgrMouse: false, altScreen: false } })

interface App { page: Page; posted: string[]; terminal: () => string }

async function boot(page: Page): Promise<App> {
  const posted: string[] = []
  const keys: string[] = []
  await installTauriShim(page)
  await installMockDaemon(page)
  const on = (path: string, json: unknown): Promise<void> => page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/${path}**`, (r) => r.fulfill({ json }))
  await on('projects/list', [agent])
  await on('workspace/ensure-pinned-chat', { sessionId: 's-main', claudeSessionId: 'c-main', resumedExisting: true, command: 'claude', args: [], cols: 100, rows: 30, reused: true, provider: 'claude' })
  await on('workspace/handle', { handle: 'atlas' })
  await on('sessions/v2/spawn', { sessionId: 's-atlas', agentName: 'atlas', cols: 100, rows: 30, reused: false })
  // The agent's message box sends to its Thread, or to its terminal.
  for (const path of ['thread**', 'terminal/send-message**'])
    await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/${path}`, (r) => {
      if (/thread\/post|send-message/.test(r.request().url())) posted.push((r.request().postDataJSON() as { text: string }).text)
      return r.fulfill({ json: { ok: true, success: true, conversation_id: 'c', items: [], has_more: false } })
    })
  // A terminal that answers with a screen, as a live one does.
  await page.routeWebSocket(new RegExp(`^ws://${MOCK_HOST}:${MOCK_PORT}/`), (ws) => {
    if (/grid/.test(ws.url())) setTimeout(() => ws.send(SCREEN), 50)
    ws.onMessage((m) => {
      const said = JSON.parse(String(m)) as { action?: string; text?: string }
      if (said.action === 'input') keys.push(said.text ?? '')
    })
  })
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
  return { page, posted, terminal: () => keys.join('') }
}

const message = (page: Page) => page.locator('[data-compose-bar] textarea:visible').first()


const chord = async (page: Page, n: number): Promise<string> =>
  `Control+${(await page.evaluate(async () => (await import('/lib/desktop-chrome.ts')).isMacPlatform())) ? 'Meta' : 'Alt'}+${n}`
/** The page, the tabs and the agent on screen. */
const where = (page: Page): Promise<string> => page.evaluate(async () => {
  const [v, s, p] = await Promise.all([import('/stores/page-view.ts'), import('/stores/settings.ts'), import('/stores/projects.ts')])
  return `${s.useSettingsStore.getState().settingsOpen ? 'settings' : v.usePageViewStore.getState().page}, ${document.querySelectorAll('[data-tab-id]').length} tabs, ${p.useProjectsStore.getState().activeProjectId}`
})

test('guard: with a name half typed in a dialog, no shortcut opens anything or types its letter', async ({ page }) => {
  await boot(page)
  await page.keyboard.press('Meta+t')
  await page.waitForTimeout(1200)
  await page.locator('[data-agent-row]').first().click({ button: 'right' })
  await page.locator('[data-context-menu-item]', { hasText: 'New Worktree' }).click()
  const name = page.locator('[data-material="tile"][data-floating] input[type="text"]')
  await name.fill('half')
  const before = await where(page)
  for (const key of ['Meta+p', 'Meta+Comma', await chord(page, 4), await chord(page, 5), 'Meta+t', 'Meta+w', 'Meta+k', 'Meta+j', 'Meta+1', 'Meta+Alt+ArrowLeft', 'Meta+d']) {
    await page.keyboard.press(key)
    await page.waitForTimeout(250)
    expect(await where(page), key).toBe(before)
    await expect(name, key).toHaveValue('half')
    await expect(name, key).toBeFocused()
  }
  // Copy, paste, undo and select all stay the field's: the app leaves the key alone.
  await page.evaluate(() => {
    const w = window as unknown as { __kept: string[] }
    w.__kept = []
    window.addEventListener('keydown', (e) => { if (e.defaultPrevented) w.__kept.push(e.key) })
  })
  for (const key of ['a', 'c', 'x', 'z']) await name.evaluate((el, k) => el.dispatchEvent(new KeyboardEvent('keydown', { key: k, metaKey: true, bubbles: true, cancelable: true })), key)
  expect(await page.evaluate(() => (window as unknown as { __kept: string[] }).__kept)).toEqual([])
  await page.keyboard.type(' a name')
  await expect(name).toHaveValue('half a name')
  await page.keyboard.press('Escape')
  await page.keyboard.press('Meta+p')
  await expect.poll(() => where(page)).toMatch(/^projects/)
})

test('guard: the palette closes for a page, and Command-W closes it alone', async ({ page }) => {
  await boot(page)
  await page.keyboard.press('Meta+t')
  await page.waitForTimeout(1200)
  const before = await where(page)
  const open = (): Promise<boolean> => page.evaluate(async () => (await import('/stores/command-palette.ts')).useCommandPaletteStore.getState().isOpen)
  await page.keyboard.press('Meta+k')
  await expect.poll(open).toBe(true)
  await page.keyboard.press('Meta+k')
  await expect.poll(open).toBe(false)
  await page.keyboard.press('Meta+k')
  await expect.poll(open).toBe(true)
  await page.keyboard.press('Meta+w')
  await expect.poll(open).toBe(false)
  expect(await where(page)).toBe(before)
  await page.keyboard.press('Meta+k')
  await expect.poll(open).toBe(true)
  await page.keyboard.press('Meta+p')
  await expect.poll(open).toBe(false)
  await expect.poll(() => where(page)).toMatch(/^projects/)
})

test('guard: a dialog’s own link still opens its page', async ({ page }) => {
  await boot(page)
  await page.locator('[data-agent-row]').first().click({ button: 'right' })
  await page.locator('[data-context-menu-item]', { hasText: /rename/i }).first().click()
  await page.getByRole('dialog').getByRole('button', { name: /settings/i }).first().click()
  await expect.poll(() => where(page)).toMatch(/^settings/)
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

// A clone takes minutes and can't be closed: the way to the rest of the app stays open meanwhile.
const clone = (page: Page, to: 'running' | 'done' | 'error'): Promise<void> => page.evaluate(async (state) => {
  const s = (await import('/stores/clone-to-dialog.ts')).useCloneToDialogStore
  if (state === 'done') return s.getState().setDone({ dest_path: '/srv/copy-of-atlas', project: null } as never)
  if (state === 'error') return s.getState().setError('The other server went away')
  s.getState().start({ projectPath: '/srv/atlas', projectName: 'Atlas', host: null, pull: true, onConfirm: () => {} })
  s.setState({ phase: 'running', stage: 'packing' })
}, to)

test('guard: while a clone runs, Settings, Projects and another page open over it, and it is still there after', async ({ page }) => {
  await boot(page)
  await page.keyboard.press('Meta+t')
  await page.waitForTimeout(1200)
  const before = await where(page)
  await clone(page, 'running')
  const dialog = page.locator('[data-testid="clone-dialog"]')
  await expect(dialog).toBeVisible()
  await page.keyboard.press('Meta+w')
  await page.waitForTimeout(300)
  expect(await where(page)).toBe(before)
  for (const [key, at] of [['Meta+Comma', /^settings/], ['Meta+p', /^projects/], [await chord(page, 5), /^wiki/]] as const) {
    await page.keyboard.press(key)
    await expect.poll(() => where(page), key).toMatch(at)
    await page.keyboard.press(await chord(page, 2))
    await expect.poll(() => where(page), key).toBe(before)
    await expect(dialog).toContainText('Cloning workspace')
  }
  await page.keyboard.press('Escape')
  await expect(dialog).toContainText('Cloning workspace')
})

for (const [end, says] of [['done', '/srv/copy-of-atlas'], ['error', 'The other server went away']] as const)
  for (const [key, at] of [['Meta+Comma', /^settings/], ['Meta+p', /^projects/]] as const)
    test(`guard: a clone that ends (${end}) with ${key}'s page open says so when they come back, and no key or press there answers it`, async ({ page }) => {
      await boot(page)
      const before = await where(page)
      await clone(page, 'running')
      const dialog = page.locator('[data-testid="clone-dialog"]')
      await expect(dialog).toBeVisible()
      await page.keyboard.press(key)
      await expect.poll(() => where(page)).toMatch(at)
      await clone(page, end)
      for (const k of ['Enter', 'Space', 'y', 'Escape']) {
        await page.keyboard.press(k)
        await page.waitForTimeout(150)
      }
      // Esc may have left the page: a press, on it again.
      if (!at.test(await where(page))) {
        await expect(dialog).toContainText(says)
        await page.evaluate(async (settings) => {
          if (settings) (await import('/stores/settings.ts')).useSettingsStore.getState().openSettings()
          else (await import('/stores/page-view.ts')).usePageViewStore.getState().setPage('projects')
        }, key === 'Meta+Comma')
        await expect.poll(() => where(page)).toMatch(at)
      }
      await page.mouse.click(60, 900)
      await page.waitForTimeout(150)
      // Nothing is held there by a dialog that waits elsewhere.
      await page.keyboard.press(key === 'Meta+p' ? 'Meta+Comma' : 'Meta+p')
      await expect.poll(() => where(page)).not.toMatch(at)
      await page.keyboard.press(await chord(page, 2))
      await expect.poll(() => where(page)).toBe(before)
      await expect(dialog).toContainText(says)
      // Back in sight it is a dialog like any other: it holds the shortcuts, and Esc closes it.
      await page.keyboard.press('Meta+p')
      await page.waitForTimeout(300)
      expect(await where(page)).toBe(before)
      await page.keyboard.press('Escape')
      await expect(dialog).toHaveCount(0)
    })
