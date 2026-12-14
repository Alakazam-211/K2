// A dialog the person asked for takes the cursor and its Enter; one that opened by itself leaves the typing alone
// (src/renderer/lib/dialog-keys.ts). Real keys, in the real app: what the agent's Thread and the terminal received says
// where they went.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim, MOCK_HOST, MOCK_PORT } from './mock-daemon'

const agent = (name: string) => ({
  id: `p-${name}`, name, handle: name, path: `/srv/${name}`, color: '#7c3aed', tabOrder: 0, lastOpenedAt: null, worktreeMode: 0, iconUrl: null, focusGroupId: null, pinned: 0, manuallyActive: 0,
  lastInteractionAt: null, createdAt: 1700000000, agentEnabled: 1, heartbeatEnabled: 0, agentMode: 'agent', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null,
  workspaces: [{ id: `w-${name}`, projectId: `p-${name}`, sectionId: null, type: 'branch', branch: null, name: 'main', tabOrder: 0, worktreePath: null, navVisible: 1, createdAt: 1700000000 }],
})
const SCREEN = JSON.stringify({ event: 'snapshot', payload: { paneId: 'p', cols: 80, rows: 24, grid: [], scrollback: [], cursor: { row: 0, col: 0, visible: true }, version: 1, displayOffset: 0, mouseReport: false, sgrMouse: false, altScreen: false } })

interface App { page: Page; posted: string[]; terminal: () => string }

async function boot(page: Page): Promise<App> {
  const posted: string[] = []
  const keys: string[] = []
  await installTauriShim(page)
  await installMockDaemon(page)
  const on = (path: string, json: unknown): Promise<void> => page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/${path}**`, (r) => r.fulfill({ json }))
  await on('projects/list', [agent('atlas'), agent('briar')])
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
  await page.locator('[data-agent-row]', { hasText: 'atlas' }).first().click()
  return { page, posted, terminal: () => keys.join('') }
}

const message = (page: Page) => page.locator('[data-compose-bar] textarea:visible').first()
const question = (page: Page) => page.getByText('Remove the notes?', { exact: true })
const answer = (page: Page): Promise<string | undefined> => page.evaluate(() => (window as unknown as { __answer?: string }).__answer)

/** The question opens after `ms`, as one does that nobody pressed for (or whose request took that long). */
const ask = (page: Page, ms: number, more: object = {}): Promise<void> =>
  page.evaluate(([wait, opts]) => {
    const w = window as unknown as { __answer?: string }
    w.__answer = 'open'
    setTimeout(() => void import('/stores/confirm-dialog.ts').then(async (m) => {
      const yes = await m.useConfirmDialogStore.getState().confirm({ title: 'Remove the notes?', message: '', confirmLabel: 'Remove', destructive: true, ...(opts as object) })
      w.__answer = yes ? 'removed' : 'kept'
    }), wait as number)
  }, [ms, more] as const)

/** A right-click menu with "Remove…", as a row's own: choosing it asks the question. */
const menu = (page: Page): Promise<void> =>
  page.evaluate(async () => {
    const [{ showContextMenu }, m] = await Promise.all([import('/lib/context-menu.ts'), import('/stores/confirm-dialog.ts')])
    const w = window as unknown as { __answer?: string }
    w.__answer = 'open'
    void showContextMenu([{ id: 'remove', label: 'Remove…' }]).then(async (id: string | null) => {
      if (id !== 'remove') return
      w.__answer = (await m.useConfirmDialogStore.getState().confirm({ title: 'Remove the notes?', message: '', confirmLabel: 'Remove', destructive: true })) ? 'removed' : 'kept'
    })
  })

test('guard: a question that opens by itself while someone types: the message is sent, the question stays', async ({ page }) => {
  const app = await boot(page)
  await message(page).click()
  await ask(page, 400)
  await page.keyboard.type('a message being typed', { delay: 60 })
  await expect(question(page)).toBeVisible()
  await page.keyboard.press('Enter')
  await expect.poll(() => app.posted).toEqual(['a message being typed'])
  await expect(question(page)).toBeVisible()
  expect(await answer(page)).toBe('open')
  // Tab goes into it, and then its keys are its own; closed, the cursor is back in the message box.
  await page.keyboard.press('Tab')
  await page.keyboard.press('Escape')
  await expect(question(page)).toBeHidden()
  expect(await answer(page)).toBe('kept')
  await page.keyboard.type('more')
  await expect(message(page)).toHaveValue('more')
})

test('guard: the same in a terminal: every key reaches it, Enter and Esc too', async ({ page }) => {
  const app = await boot(page)
  await page.keyboard.press('Meta+t')
  const shell = page.locator('[data-terminal-container][data-terminal-visible="true"]').last()
  await shell.click()
  await page.waitForTimeout(1500)
  await ask(page, 300)
  await page.keyboard.type('ls -la', { delay: 80 })
  await expect(question(page)).toBeVisible()
  await page.keyboard.press('Enter')
  await page.keyboard.press('Escape')
  await expect.poll(app.terminal).toBe('ls -la\r\u001b')
  expect(await answer(page)).toBe('open')
})

test('guard: a menu item’s question takes Enter at once, and the words in the message box stay', async ({ page }) => {
  const app = await boot(page)
  await message(page).click()
  await page.keyboard.type('half a thought')
  await menu(page)
  await page.locator('[data-context-menu-item]', { hasText: 'Remove…' }).click()
  await expect(question(page)).toBeVisible()
  await page.keyboard.press('Enter')
  await expect.poll(() => answer(page)).toBe('removed')
  expect(app.posted).toEqual([])
  await page.keyboard.type('!')
  await expect(message(page)).toHaveValue('half a thought!')
})

for (const asked of [false, true])
  test(`guard: a question three seconds after the press ${asked ? 'that says it was asked for answers Enter' : 'leaves Enter alone'}`, async ({ page }) => {
    const app = await boot(page)
    await page.locator('[data-agent-row]', { hasText: 'atlas' }).first().click()
    await ask(page, 3000, { asked })
    await message(page).click()
    await page.keyboard.type('next')
    await expect(question(page)).toBeVisible({ timeout: 8000 })
    await page.waitForTimeout(100)
    await page.keyboard.press('Enter')
    await expect.poll(() => answer(page)).toBe(asked ? 'removed' : 'open')
    await expect.poll(() => app.posted).toEqual(asked ? [] : ['next'])
  })

test('guard: a sheet that asks for a password after a slow save: nothing typed for it reaches the message box', async ({ page }) => {
  const app = await boot(page)
  await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/vault/confirm/start**`, async (r) => {
    await new Promise((done) => setTimeout(done, 600))
    await r.fulfill({ json: { methods: ['owner-login-password'] } })
  })
  await message(page).click()
  await page.evaluate(() => setTimeout(() => void Promise.all([import('/lib/presence-confirm.ts'), import('/kessel/server-scope.ts')]).then(([p, s]) => p.presenceHost()?.(s.primaryScope(), { action: p.AGENT_ACCESS_CONFIRM_ACTION, secretId: 'x' })), 2500))
  await page.keyboard.type('hello')
  await expect(page.getByTestId('presence-confirm-sheet')).toBeVisible({ timeout: 8000 })
  // Still typing as it opens, before its field is there.
  await page.keyboard.type('early ')
  const password = page.locator('[data-testid="presence-confirm-sheet"] input[type="password"]')
  await expect(password).toBeFocused({ timeout: 8000 })
  await page.waitForTimeout(800)
  await page.keyboard.type('pa55word')
  await expect(password).toHaveValue(/pa55word$/)
  await page.keyboard.press('Enter')
  await page.waitForTimeout(500)
  await expect(message(page)).toHaveValue('hello')
  expect(app.posted).toEqual([])
})

for (const [how, close] of [
  ['Esc', (page: Page) => page.keyboard.press('Escape')],
  ['its button', (page: Page) => page.getByRole('button', { name: 'Cancel' }).click()],
  ['a press outside', (page: Page) => page.mouse.click(1300, 850)],
] as const)
  test(`guard: a question closed with ${how} gives the terminal its cursor back`, async ({ page }) => {
    const app = await boot(page)
    await page.keyboard.press('Meta+t')
    await page.locator('[data-terminal-container][data-terminal-visible="true"]').last().click()
    await page.waitForTimeout(1500)
    await ask(page, 0)
    await expect(question(page)).toBeVisible()
    await page.keyboard.press('Tab')
    // A press on its words keeps the cursor in it.
    await question(page).click()
    await page.waitForTimeout(400)
    await close(page)
    await expect(question(page)).toBeHidden()
    await page.keyboard.type('pwd')
    await expect.poll(app.terminal).toBe('pwd')
  })

/** Choose an open right-click menu's item long after the press that opened it: the dialog opens by itself. */
async function chooseLate(page: Page, id: string): Promise<void> {
  await page.locator('[data-context-menu-item]').first().waitFor()
  await page.waitForTimeout(2300)
  await page.evaluate(async (item) => (await import('/stores/context-menu.ts')).useContextMenuStore.getState().selectItem(item), id)
}

test('guard: one that opened by itself and lies behind Settings leaves Settings its Enter, and the terminal its cursor after', async ({ page }) => {
  const app = await boot(page)
  await page.keyboard.press('Meta+t')
  await page.locator('[data-terminal-container][data-terminal-visible="true"]').last().click()
  await page.waitForTimeout(1500)
  await page.locator('[data-agent-row]', { hasText: 'atlas' }).first().click({ button: 'right' })
  await chooseLate(page, 'new-worktree')
  const dialog = page.getByRole('heading', { name: 'New Worktree' }).or(page.getByText('Branch name')).first()
  await expect(dialog).toBeVisible()
  // As the menu bar does it: the page sees no key.
  await page.evaluate(async () => (await import('/stores/settings.ts')).useSettingsStore.getState().openSettings())
  const row = page.locator('[data-settings-shell] button', { hasText: 'Notifications' }).first()
  await expect(row).toBeVisible()
  await expect(dialog).toBeHidden()
  await row.evaluate((e) => e.addEventListener('click', () => e.setAttribute('data-pressed', ''), { once: true }))
  await row.focus()
  await page.keyboard.press('Enter')
  await expect(page.locator('[data-pressed]')).toHaveCount(1)
  await page.evaluate(async () => (await import('/stores/settings.ts')).useSettingsStore.getState().closeSettings())
  await expect(dialog).toBeVisible()
  await page.getByRole('button', { name: 'Cancel' }).first().click()
  await expect(dialog).toBeHidden()
  await page.keyboard.type('pwd')
  await expect.poll(app.terminal).toBe('pwd')
})

for (const where of ['another tab', 'another agent'] as const)
  test(`guard: one left open in ${where} takes no keys from the terminal in sight`, async ({ page }) => {
    const app = await boot(page)
    await page.keyboard.press('Meta+t')
    await page.locator('[data-terminal-container][data-terminal-visible="true"]').last().click()
    await page.waitForTimeout(1500)
    await page.keyboard.press('Meta+d')
    await page.waitForTimeout(2000)
    await page.locator('[data-pane-tab-id]:visible').first().click({ button: 'right' })
    await chooseLate(page, 'pin-dimensions')
    const dialog = page.locator('[data-pin-dimensions-modal]')
    await expect(dialog).toBeVisible()
    if (where === 'another agent') await page.evaluate(async () => (await import('/stores/projects.ts')).useProjectsStore.getState().setActiveWorkspace('p-briar', 'w-briar'))
    // A new tab, as the menu bar opens one: the page sees no key.
    else await page.evaluate(async () => (await import('/lib/menu-new-tab.ts')).menuNewTab())
    await page.waitForTimeout(800)
    if (where === 'another agent') await page.keyboard.press('Meta+t')
    await page.waitForTimeout(1500)
    await expect(dialog).toBeHidden()
    await page.locator('[data-terminal-container][data-terminal-visible="true"]:visible').last().click()
    const before = app.terminal()
    await page.keyboard.type('ls')
    await page.keyboard.press('Tab')
    await page.keyboard.press('Enter')
    await expect.poll(app.terminal).toBe(`${before}ls\t\r`)
  })

test('guard: the tour’s Next takes Enter while the Apps offer is open beside it', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('k2.guidedTours', '1'))
  await boot(page)
  const offer = { trigger: 'upgrade', title: 'Get this server ready for Apps', line: 'One press sets it up.' }
  await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/app/box/ready-offer**`, (r) => r.fulfill({ json: { owner: true, linux: true, ready: false, offer, run: null, restartNeeded: false, restart: null, guests: null, blocking: [] } }))
  await page.evaluate(async () => {
    document.querySelector('[data-agent-row]')!.setAttribute('data-tour', 'sample')
    const { startTour } = await import('/lib/tours/runner.ts')
    const step = (id: string, copy: string) => ({ id, target: 'sample', copy, advance: 'next' as const })
    await startTour({ id: 'sample', steps: [step('one', 'The first step.'), step('two', 'The second step.')] }, { step: 0, track: false })
  })
  await expect(page.getByText('The first step.').first()).toBeVisible()
  await page.waitForTimeout(2300)
  // The offer opens by itself when the window comes back.
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(page.getByText(offer.title).first()).toBeVisible()
  await page.keyboard.press('Enter')
  await expect(page.getByText(offer.title).first()).toBeVisible()
  await expect(page.getByText('The first step.').first()).toBeVisible()
  await page.getByTestId('tour-next').focus()
  await page.keyboard.press('Enter')
  await expect(page.getByText('The second step.').first()).toBeVisible()
  await expect(page.getByText(offer.title).first()).toBeVisible()
})

test('guard: a half-typed name outlives Esc and a click on a page that opens over its dialog', async ({ page }) => {
  await boot(page)
  const name = page.locator('[data-material="tile"][data-floating] input[type="text"]')
  for (const over of ['settings', 'projects', 'feedback', 'wiki']) for (const act of ['Esc', 'a click']) {
    if (!(await name.count())) {
      await page.locator('[data-agent-row]', { hasText: 'atlas' }).first().click({ button: 'right' })
      await page.locator('[data-context-menu-item]', { hasText: 'New Worktree' }).click()
      await name.fill('half')
    }
    // A toast's button or a first-run step opens a page like this, with no key to hold.
    await page.evaluate(async (p) => {
      if (p === 'settings') (await import('/stores/settings.ts')).useSettingsStore.getState().openSettings()
      else (await import('/stores/page-view.ts')).usePageViewStore.getState().setPage(p as never)
    }, over)
    await page.waitForTimeout(700)
    if (act === 'Esc') await page.keyboard.press('Escape')
    else await page.mouse.click(900, 600)
    await page.waitForTimeout(300)
    await page.evaluate(async () => {
      (await import('/stores/settings.ts')).useSettingsStore.getState().closeSettings()
      ;(await import('/stores/page-view.ts')).usePageViewStore.getState().setPage('agents')
    })
    await expect(name, `${act} on ${over}`).toHaveValue('half')
    await expect(name, `${act} on ${over}`).toBeVisible()
  }
  await name.click()
  await page.keyboard.press('Escape')
  await expect(name).toHaveCount(0)
})
