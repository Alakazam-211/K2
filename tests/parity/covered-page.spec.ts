// A page over the workspace takes the cursor out of what it covers, and going back returns it
// (src/renderer/lib/covered-room-focus.ts): a message box, a terminal. Real keys, in the real app.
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

const PAGES = { Projects: 'projects', Settings: 'settings', Tickets: 'feedback', Wiki: 'wiki' } as const
/** The page opens over the workspace as its shortcut does, and is there before anything is typed. */
async function openPage(page: Page, name: (typeof PAGES)[keyof typeof PAGES]): Promise<void> {
  if (name === 'settings') await page.keyboard.press('Meta+Comma')
  else if (name === 'projects') await page.keyboard.press('Meta+p')
  else {
    const mac = await page.evaluate(async () => (await import('/lib/desktop-chrome.ts')).isMacPlatform())
    await page.keyboard.press(`Control+${mac ? 'Meta' : 'Alt'}+${name === 'feedback' ? 4 : 5}`)
  }
  await expect.poll(() => page.evaluate(async () => {
    const [v, s] = await Promise.all([import('/stores/page-view.ts'), import('/stores/settings.ts')])
    return s.useSettingsStore.getState().settingsOpen ? 'settings' : v.usePageViewStore.getState().page
  })).toBe(name)
  await page.waitForTimeout(600)
}
/** Back to the agent: its shortcut. */
async function back(page: Page): Promise<void> {
  const mac = await page.evaluate(async () => (await import('/lib/desktop-chrome.ts')).isMacPlatform())
  await page.keyboard.press(`Control+${mac ? 'Meta' : 'Alt'}+2`)
  await page.waitForTimeout(900)
}

for (const [label, name] of Object.entries(PAGES)) {
  test(`guard: half a message under ${label}: typing there leaves it alone, and the cursor comes back to its spot`, async ({ page }) => {
    const app = await boot(page)
    await message(page).click()
    await page.keyboard.type('half a thought')
    for (let i = 0; i < 8; i++) await page.keyboard.press('ArrowLeft')
    const box = await message(page).elementHandle()
    await openPage(page, name)
    await page.keyboard.type('word')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(1000)
    expect(await box!.evaluate((e) => (e as HTMLTextAreaElement).value)).toBe('half a thought')
    await back(page)
    expect(app.posted).toEqual([])
    await expect(message(page)).toBeFocused()
    expect(await message(page).evaluate((e) => (e as HTMLTextAreaElement).selectionStart)).toBe(6)
    await page.keyboard.type('!')
    await expect(message(page)).toHaveValue('half a! thought')
  })

  test(`guard: a terminal under ${label}: nothing typed there reaches it, then or later`, async ({ page }) => {
    const app = await boot(page)
    await page.keyboard.press('Meta+t')
    await page.locator('[data-terminal-container][data-terminal-visible="true"]').last().click()
    await page.waitForTimeout(1500)
    await page.keyboard.type('ls')
    await expect.poll(app.terminal).toBe('ls')
    const field = await page.evaluateHandle(() => document.activeElement as HTMLTextAreaElement)
    await openPage(page, name)
    await page.keyboard.type('word')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(1000)
    expect(await field.evaluate((e) => e.value)).toBe('')
    await back(page)
    await page.waitForTimeout(1500)
    expect(app.terminal()).toBe('ls')
    // Text that comes without keys (dictation) is sent as it is, with nothing kept from the page.
    await page.keyboard.insertText('-la')
    await expect.poll(app.terminal).toBe('ls-la')
  })
}

test('guard: the page’s own field takes the typing straight away', async ({ page }) => {
  await boot(page)
  await message(page).click()
  await openPage(page, 'feedback')
  const search = page.getByPlaceholder('Search tickets…').first()
  await search.click()
  await page.keyboard.type('abc')
  await expect(search).toHaveValue('abc')
})

test('guard: Command-W closes no tab that a page covers', async ({ page }) => {
  await boot(page)
  await page.keyboard.press('Meta+t')
  await page.waitForTimeout(1200)
  const tabs = (): Promise<number> => page.evaluate(() => document.querySelectorAll('[data-tab-id]').length)
  const before = await tabs()
  for (const name of Object.values(PAGES)) {
    await openPage(page, name)
    await page.keyboard.press('Meta+w')
    await page.waitForTimeout(300)
    await back(page)
    expect(await tabs(), name).toBe(before)
  }
  await page.keyboard.press('Meta+w')
  await expect.poll(tabs).toBeLessThan(before)
})

// The app's own dialogs: each on top of every page, with its cursor, as a notice's button or another window opens one.
const DIALOGS: Record<string, { text: string; field?: string; busy?: true }> = {
  rename: { text: 'Rename agent', field: 'input[type="text"]' },
  'add to home': { text: 'Pick the groups' },
  clone: { text: 'Clone workspace' },
  merge: { text: 'Merge' },
  heartbeat: { text: 'Heartbeat Schedule' },
  unsaved: { text: 'Unsaved changes' },
  timer: { text: 'Session Complete', field: 'input[type="text"]' },
  'a clone at work': { text: 'Cloning workspace', busy: true },
  'a merge with conflicts': { text: 'Resolve Later', busy: true },
}
async function openDialog(page: Page, which: string): Promise<void> {
  if (/merge/.test(which)) {
    const on = (path: string, json: unknown): Promise<void> => page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/git/${path}**`, (r) => r.fulfill({ json }))
    await on('info', { currentBranch: 'main' })
    await on('diff-between', [{ path: 'a.md', additions: 1, deletions: 0, status: 'modified' }])
    await on('merge-branch', { success: false, conflicts: ['a.md'] })
  }
  await page.evaluate(async (what) => {
    const s = (n: string): Promise<Record<string, never>> => import(`/stores/${n}.ts`)
    if (what === 'rename') (await s('rename-agent-dialog') as any).useRenameAgentDialogStore.getState().open({ projectId: 'p-atlas', projectPath: '/srv/atlas', currentName: 'Atlas', handle: 'atlas' })
    if (what === 'add to home') {
      ;(await s('homes') as any).useHomesStore.setState({ homes: [{ id: 'h1', name: 'Studio', rows: [] }, { id: 'h2', name: 'Client', rows: [] }] })
      ;(await s('add-to-home-dialog') as any).useAddToHomeDialogStore.getState().open({ hostKey: 'local', workspace: { id: 'p-atlas', name: 'Atlas', path: '/srv/atlas', handle: 'atlas' } })
    }
    if (/clone/.test(what)) {
      const c = (await s('clone-to-dialog') as any).useCloneToDialogStore
      c.getState().start({ projectPath: '/srv/atlas', projectName: 'Atlas', host: null, pull: true, onConfirm: () => {} })
      if (what !== 'clone') c.setState({ phase: 'running', stage: 'packing' })
    }
    if (/merge/.test(what)) ((await import('/components/MergeDialog/MergeDialog.tsx')) as any).useMergeDialogStore.getState().show('idea', '/srv/atlas', 'p-atlas', null)
    if (what === 'heartbeat') (await s('heartbeat-schedule') as any).useHeartbeatScheduleStore.getState().open('p-atlas')
    if (what === 'unsaved') void (await s('tabs-room-deps') as any).runLeaveGuard('p-atlas')
    if (what === 'timer') (await s('timer') as any).useTimerStore.setState({ showMemoDialog: true, stoppedElapsed: 60_000 })
  }, which)
  if (which === 'a merge with conflicts') await page.getByRole('button', { name: 'Merge', exact: true }).click()
}
/** What a person sees at the middle of the window: the dialog, or the page over it. */
const atMiddle = (page: Page, text: string): Promise<boolean> => page.evaluate((t) => {
  const box = [...document.querySelectorAll<HTMLElement>('[data-dialog-box]')].find((e) => e.textContent?.includes(t))
  const r = box?.getBoundingClientRect()
  return !!box && !!r && [0.1, 0.5, 0.9].every((y) => box.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height * y)))
}, text)

for (const [which, { text, field, busy }] of Object.entries(DIALOGS)) {
  test(`guard: ${which}: ${busy ? 'a page opens over all of it, and it is there after' : 'on top of every page, with its cursor, until it is answered'}`, async ({ page }) => {
    await boot(page)
    await openDialog(page, which)
    await expect.poll(() => atMiddle(page, text)).toBe(true)
    if (field) await page.keyboard.type('half')
    const typed = field ? await page.locator(`[data-dialog-box] ${field}`).inputValue() : ''
    for (const name of Object.values(PAGES)) {
      await page.evaluate(async (p) => {
        const [v, s] = await Promise.all([import('/stores/page-view.ts'), import('/stores/settings.ts')])
        s.useSettingsStore.getState().closeSettings()
        if (p === 'settings') s.useSettingsStore.getState().openSettings()
        else v.usePageViewStore.getState().setPage(p as never)
      }, name)
      await page.waitForTimeout(700)
      expect(await atMiddle(page, text), name).toBe(!busy)
      if (!field) continue
      await page.keyboard.type('x')
      await expect(page.locator(`[data-dialog-box] ${field}`), name).toBeFocused()
    }
    if (field) expect(await page.locator(`[data-dialog-box] ${field}`).inputValue()).toBe(`${typed}${'x'.repeat(Object.keys(PAGES).length)}`)
    await page.keyboard.press('Escape')
    await page.waitForTimeout(300)
    if (busy) {
      await back(page)
      expect(await atMiddle(page, text)).toBe(true)
    } else await expect(page.locator('[data-dialog-box]')).toHaveCount(0)
  })
}

// A dialog at work that a page covers is inert there: Tab never lands in it and Enter or Space can't press its
// buttons. Back on the workspace it takes the keys again, with the cursor where it had it.
for (const which of ['a clone at work', 'a merge with conflicts'] as const) {
  test(`guard: ${which}: no key reaches it behind a page, and it takes them again after`, async ({ page }) => {
    await boot(page)
    await openDialog(page, which)
    const { text } = DIALOGS[which]
    await expect.poll(() => atMiddle(page, text)).toBe(true)
    const box = page.locator('[data-dialog-box]', { hasText: text }).first()
    const inBox = (): Promise<boolean> => box.evaluate((b) => b.contains(document.activeElement))
    const inert = (): Promise<boolean> => box.evaluate((b) => b.closest('[inert]') !== null)
    // A clone at work has nothing to press (its button says Working…); a merge with conflicts has Abort and Resolve Later.
    const live = box.locator('button:not(:disabled)')
    const buttons = await live.count()
    let was: string | null = null
    if (buttons > 0) {
      await live.last().focus()
      expect(await inBox()).toBe(true)
      was = await live.last().textContent()
    }
    // A page opens over it, as a notice opens one.
    await page.evaluate(async () => (await import('/stores/page-view.ts')).usePageViewStore.getState().setPage('wiki' as never))
    await page.waitForTimeout(700)
    expect(await atMiddle(page, text)).toBe(false)
    expect(await inert()).toBe(true)
    // The button that had the cursor is out of reach: Enter and Space press nothing behind the page.
    expect(await inBox()).toBe(false)
    for (const key of ['Enter', 'Space']) await page.keyboard.press(key)
    await page.waitForTimeout(300)
    for (let i = 0; i < 25; i++) {
      await page.keyboard.press('Tab')
      expect([i, await inBox()]).toEqual([i, false])
    }
    // Still there, unanswered, when the workspace is back, and keys reach it again.
    await back(page)
    await expect.poll(() => atMiddle(page, text)).toBe(true)
    expect(await inert()).toBe(false)
    if (buttons > 0) {
      // With the cursor where it had it.
      expect(await inBox()).toBe(true)
      expect(await page.evaluate(() => document.activeElement?.textContent)).toBe(was)
      await live.first().focus()
      expect(await inBox()).toBe(true)
    }
  })
}

test('guard: a press outside the timer’s note keeps it, half written', async ({ page }) => {
  await boot(page)
  await openDialog(page, 'timer')
  const note = page.getByPlaceholder('What did you work on?')
  await expect(note).toBeFocused()
  await page.keyboard.type('half')
  await page.mouse.click(40, 600)
  await page.waitForTimeout(300)
  await expect(note).toHaveValue('half')
  await page.keyboard.press('Escape')
  await expect(note).toHaveCount(0)
})
