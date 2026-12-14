// A dark theme never shows a white scroll bar. The engine draws a bar in the color-scheme its scroller computes to, so on
// every screen everything that scrolls is asked for it: no list of places, so a new scroller is covered by itself.
// Gardens keep their own scheme. WebKit hides its bars here, so this reads the scheme and not the pixels; Chromium shows
// them, and there the last test looks at the track itself.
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
  // Where bars take room the track is see-through, but for a bar the app draws itself (its ::-webkit-scrollbar rules),
  // which needs `auto`. Where they hide, every one is the system's.
  const room = document.documentElement.hasAttribute('data-bars-take-room')
  const own = [...document.styleSheets].flatMap((s) => { try { return [...s.cssRules] } catch { return [] } })
    .flatMap(function rules(r: CSSRule): string[] { return 'cssRules' in r && !('selectorText' in r) ? [...(r as CSSGroupingRule).cssRules].flatMap(rules) : 'selectorText' in r ? [(r as CSSStyleRule).selectorText] : [] })
    .flatMap((t) => t.split(',')).filter((t) => /::-webkit-scrollbar\s*$/.test(t)).map((t) => t.replace(/::-webkit-scrollbar\s*$/, '').trim()).filter((t) => t && !t.includes('\\'))
  const track = (e: HTMLElement): boolean => {
    const c = getComputedStyle(e) as CSSStyleDeclaration & { scrollbarColor?: string }
    if (c.scrollbarColor === undefined || getComputedStyle(e).scrollbarWidth === 'none') return true
    return !room || own.some((t) => e.matches(t)) ? c.scrollbarColor === 'auto' : /(transparent|rgba\(0, 0, 0, 0\))$/.test(c.scrollbarColor)
  }
  return { asked: all.length, wrong: all.filter((e) => getComputedStyle(e).colorScheme !== want || !track(e)).map((e) => `${getComputedStyle(e).colorScheme} ${(getComputedStyle(e) as CSSStyleDeclaration & { scrollbarColor?: string }).scrollbarColor}: ${e.tagName.toLowerCase()} ${e.getAttribute('class')?.slice(0, 80) ?? ''}`) }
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

test('guard: bars that take room are the theme’s, bars that hide the system’s, and a change counts when the window comes back', async ({ page, browserName }) => {
  await boot(page, 'obsidian')
  const says = (): Promise<string> => page.evaluate(() => `${document.documentElement.hasAttribute('data-bars-take-room')} ${(getComputedStyle(document.documentElement) as CSSStyleDeclaration & { scrollbarColor?: string }).scrollbarColor !== 'auto'}`)
  expect(await says()).toBe(browserName === 'chromium' ? 'true true' : 'false false')
  for (const width of [0, 15]) {
    await page.addStyleTag({ content: `::-webkit-scrollbar { width: ${width}px !important; height: ${width}px !important; }` })
    await page.evaluate(() => window.dispatchEvent(new Event('focus')))
    expect(await says(), `${width}px`).toBe(width ? 'true true' : 'false false')
    expect((await wrong(page)).wrong, `${width}px`).toEqual([])
  }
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

for (const palette of Object.keys(THEMES) as (keyof typeof THEMES)[])
  test(`guard: ${palette}: the track is the colour it lies on, and the thumb shows`, async ({ page, browserName }) => {
    test.skip(browserName !== 'chromium', 'a headless WebKit hides its bars')
    await boot(page, palette)
    for (const ground of ['--color-bg', '--color-bg-surface', '--color-bg-elevated']) {
      const bar = await page.evaluate((g) => {
        document.getElementById('probe')?.remove()
        const box = document.createElement('div')
        box.id = 'probe'
        box.style.cssText = `position:fixed;left:40px;top:40px;width:200px;height:300px;overflow-y:scroll;z-index:999999;background:var(${g})`
        box.innerHTML = '<div style="height:900px"></div>'
        document.body.append(box)
        return box.offsetWidth - box.clientWidth
      }, ground)
      expect(bar).toBeGreaterThan(8)
      const shot = (await page.screenshot({ clip: { x: 40, y: 40, width: 200, height: 300 } })).toString('base64')
      const [inside, track, thumb] = await page.evaluate(async ([png, w]) => {
        const im = new Image()
        im.src = `data:image/png;base64,${png}`
        await im.decode()
        const c = document.createElement('canvas')
        c.width = im.width
        c.height = im.height
        const x = c.getContext('2d')!
        x.drawImage(im, 0, 0)
        const at = (X: number, Y: number): string => [...x.getImageData(X, Y, 1, 1).data].slice(0, 3).join()
        const mid = 200 - Math.round(Number(w) / 2)
        return [at(60, 220), at(mid, 220), at(mid, 60)]
      }, [shot, String(bar)])
      expect(track, ground).toBe(inside)
      expect(thumb, ground).not.toBe(inside)
    }
  })
