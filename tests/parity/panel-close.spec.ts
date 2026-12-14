// Where the system always shows its scroll bars, a page's bar ran under the × of Your settings.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim } from './mock-daemon'

async function open(page: Page, style: string, bar: number): Promise<void> {
  await installTauriShim(page)
  await installMockDaemon(page)
  await page.addInitScript((s) => {
    const palette = s === 'glass' ? 'obsidian' : 'charcoal'
    for (const [k, v] of Object.entries({ 'k2.style': s, 'k2.palette': palette, 'k2.palette.dark': palette, 'k2.scheme': 'dark', 'k2.style.migrated': '1', 'k2.style.migrated-0-46-11-glass': '1' })) localStorage.setItem(k, v)
  }, style)
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  // A headless engine hides its bars; one with a width takes that room, as the system's does.
  await page.addStyleTag({ content: `${FREEZE_CSS}${bar ? `::-webkit-scrollbar { width: ${bar}px; height: ${bar}px; }` : ''}` })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
  await expect.poll(() => page.evaluate(async () => (await import('/components/Settings/ProfilePanel/panel-open.ts')).requestProfilePanel())).toBe(true)
  await expect(page.locator('[data-profile-nav]').first()).toBeVisible()
}

/** The bars under the ×, and what its corner lies over. */
const under = (page: Page): Promise<{ bars: string[]; fromRight: number }> => page.evaluate(() => {
  const panel = document.querySelector<HTMLElement>('[data-testid="profile-panel"]')!
  const x = panel.querySelector('[data-testid="profile-panel-close"]')!.getBoundingClientRect()
  const bars = [...panel.querySelectorAll<HTMLElement>('*')].filter((e) => {
    const c = getComputedStyle(e), r = e.getBoundingClientRect(), border = parseFloat(c.borderRightWidth)
    const w = e.offsetWidth - e.clientWidth - border - parseFloat(c.borderLeftWidth)
    if (w < 1 || !/auto|scroll/.test(c.overflowY) || !e.checkVisibility()) return false
    return x.right > r.right - border - w && x.left < r.right - border && x.bottom > r.top && x.top < r.bottom
  })
  return { bars: bars.map((e) => e.className.slice(0, 60)), fromRight: Math.round(panel.getBoundingClientRect().right - x.right) }
})

for (const style of ['glass', 'terminal'])
  test(`guard: ${style}: no page's bar lies under the ×, and it closes the panel; with hidden bars it stays in its corner`, async ({ page }) => {
    await open(page, style, 15)
    await page.setViewportSize({ width: 1440, height: 620 })
    const pages = await page.locator('[data-profile-nav]').all()
    expect(pages.length).toBeGreaterThan(5)
    for (const item of pages) {
      await item.click()
      await page.waitForTimeout(400)
      expect((await under(page)).bars, await item.innerText()).toEqual([])
    }
    const moved = (await under(page)).fromRight
    const x = (await page.getByTestId('profile-panel-close').boundingBox())!
    await page.mouse.click(x.x + x.width / 2, x.y + x.height / 2)
    await expect(page.getByTestId('profile-panel')).toHaveCount(0)

    await page.addStyleTag({ content: '::-webkit-scrollbar { width: 0 !important; height: 0 !important; }' })
    await page.evaluate(async () => (await import('/components/Settings/ProfilePanel/panel-open.ts')).requestProfilePanel())
    await expect(page.getByTestId('profile-panel')).toBeVisible()
    expect(moved - (await under(page)).fromRight).toBeGreaterThanOrEqual(15)
  })
