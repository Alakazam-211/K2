// A dark theme never shows a white scroll bar. The engine draws a bar in the color-scheme its scroller computes to, so on
// every screen everything that scrolls is asked for it: no list of places, so a new scroller is covered by itself.
// Gardens keep their own scheme. A headless engine hides its bars, so this reads the scheme and not the pixels.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim } from './mock-daemon'

const THEMES = {
  obsidian: ['glass', 'dark'],
  yellow: ['glass', 'dark'],
  veil: ['glass', 'light'],
  charcoal: ['terminal', 'dark'],
  paper: ['terminal', 'light'],
} as const

async function boot(page: Page, palette: keyof typeof THEMES): Promise<void> {
  const [style, scheme] = THEMES[palette]
  await installTauriShim(page)
  await installMockDaemon(page)
  await page.addInitScript(([s, p, c]) => {
    for (const [k, v] of Object.entries({ 'k2.style': s, 'k2.palette': p, [`k2.palette.${c}`]: p, 'k2.scheme': c, 'k2.style.migrated': '1', 'k2.style.migrated-0-46-11-glass': '1' })) localStorage.setItem(k, v)
  }, [style, palette, scheme])
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
}

/** Everything on screen that can scroll and whose bar isn't the app's, named; and how many were asked. */
const wrong = (page: Page): Promise<{ asked: number; wrong: string[] }> => page.evaluate(() => {
  const want = document.documentElement.dataset.scheme!
  const all = [...document.querySelectorAll<HTMLElement>('*')].filter((e) => {
    const c = getComputedStyle(e)
    return /auto|scroll/.test(c.overflowX + c.overflowY) && !e.closest('[data-zen-root]') && e.checkVisibility()
  })
  return { asked: all.length, wrong: all.filter((e) => getComputedStyle(e).colorScheme !== want).map((e) => `${getComputedStyle(e).colorScheme}: ${e.tagName.toLowerCase()} ${e.getAttribute('class')?.slice(0, 80) ?? ''}`) }
})

const go = (page: Page, where: string): Promise<void> => page.evaluate(async (to) => {
  const [v, s, p] = await Promise.all([import('/stores/page-view.ts'), import('/stores/settings.ts'), import('/components/Settings/ProfilePanel/panel-open.ts')])
  if (to === 'settings') return s.useSettingsStore.getState().openSettings()
  s.useSettingsStore.getState().closeSettings()
  if (to === 'panel') return void p.requestProfilePanel()
  v.usePageViewStore.getState().setPage(to as never)
}, where)

for (const palette of Object.keys(THEMES) as (keyof typeof THEMES)[])
  test(`guard: ${palette}: every bar follows the theme, with the system light and dark`, async ({ page }) => {
    await boot(page, palette)
    const bad: string[] = []
    let asked = 0, screens = 0
    const look = async (screen: string): Promise<void> => {
      await page.waitForTimeout(350)
      for (const system of ['light', 'dark'] as const) {
        await page.emulateMedia({ colorScheme: system })
        const r = await wrong(page)
        asked += r.asked
        bad.push(...r.wrong.map((w) => `${screen}, system ${system}: ${w}`))
      }
    }
    for (const at of ['agents', 'home', 'projects', 'feedback', 'wiki']) {
      await go(page, at)
      await look(at)
    }
    await go(page, 'agents')
    await go(page, 'panel')
    await expect(page.locator('[data-profile-nav]').first()).toBeVisible()
    for (const item of await page.locator('[data-profile-nav]').all()) {
      await item.click()
      screens++
      await look(`your settings, ${(await item.innerText()).trim()}`)
    }
    await page.keyboard.press('Escape')
    await go(page, 'settings')
    await expect(page.locator('[data-settings-nav]').first()).toBeVisible()
    for (const item of await page.locator('[data-settings-nav]:visible').all()) {
      const name = (await item.innerText().catch(() => '')).trim()
      if (!name) continue
      await item.click({ timeout: 2000 }).catch(() => {})
      screens++
      await look(`settings, ${name}`)
    }
    expect(bad).toEqual([])
    expect(screens).toBeGreaterThan(25)
    expect(asked).toBeGreaterThan(100)
  })

test('guard: switching the theme moves every bar with it, and Auto follows the system', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark' })
  await boot(page, 'obsidian')
  for (const scheme of ['light', 'dark', 'light'] as const) {
    await page.evaluate(async (s) => (await import('/stores/style.ts')).useStyleStore.getState().applyStyle({ schemeMode: s } as never), scheme)
    await expect.poll(() => page.evaluate(() => document.documentElement.dataset.scheme)).toBe(scheme)
    expect((await wrong(page)).wrong).toEqual([])
  }
  await page.evaluate(async () => (await import('/stores/style.ts')).useStyleStore.getState().applyStyle({ schemeMode: 'auto' } as never))
  for (const system of ['light', 'dark', 'light'] as const) {
    await page.emulateMedia({ colorScheme: system })
    await page.waitForTimeout(400)
    expect((await wrong(page)).wrong, system).toEqual([])
  }
})
