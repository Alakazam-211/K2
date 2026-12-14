// What an older Mac's WebKit drew wrong (see older-webkit.config.ts for how to run it in one).
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim } from './mock-daemon'

async function themes(page: Page, style: string): Promise<void> {
  await installTauriShim(page)
  await installMockDaemon(page)
  await page.addInitScript((s) => {
    const palette = s === 'glass' ? 'obsidian' : 'charcoal'
    for (const [k, v] of Object.entries({ 'k2.style': s, 'k2.palette': palette, 'k2.palette.dark': palette, 'k2.scheme': 'dark', 'k2.style.migrated': '1', 'k2.style.migrated-0-46-11-glass': '1' })) localStorage.setItem(k, v)
  }, style)
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
  await expect.poll(() => page.evaluate(async () => (await import('/components/Settings/ProfilePanel/panel-open.ts')).requestProfilePanel())).toBe(true)
  await page.locator('[data-profile-nav]', { hasText: 'Themes' }).click()
  await expect(page.locator('[data-style-row]').first()).toBeVisible()
}

for (const style of ['glass', 'terminal'])
  test(`guard: ${style}: a theme card and a palette card show their colours across the card, the mark at its right edge`, async ({ page, browser }) => {
    await themes(page, style)
    const cards = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>('[data-style-row], [data-palette-id]')].map((card) => {
        const c = getComputedStyle(card), box = card.getBoundingClientRect()
        const inner = box.width - parseFloat(c.paddingLeft) - parseFloat(c.paddingRight) - parseFloat(c.borderLeftWidth) - parseFloat(c.borderRightWidth)
        const right = box.right - parseFloat(c.paddingRight) - parseFloat(c.borderRightWidth)
        const strip = [...card.children].filter((e) => e.getAttribute('aria-hidden') && !e.hasAttribute('data-row-bar'))[0]
        const mark = card.querySelector('[data-style-name], [data-palette-name]')!.nextElementSibling
        return { id: card.dataset.styleRow ?? card.dataset.paletteId, strip: Math.round(inner - strip.getBoundingClientRect().width), mark: mark ? Math.round(right - mark.getBoundingClientRect().right) : 0, marked: !!mark }
      }))
    expect(cards.length, browser.version()).toBeGreaterThan(3)
    expect(cards.filter((c) => c.marked).length).toBe(2)
    for (const c of cards) expect(c, browser.version()).toMatchObject({ strip: 0, mark: 0 })
  })
