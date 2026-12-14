// A call's tiles fit their box at every app zoom, also while the window is resized
// (see cq-zoom.config.ts for the engine that gets it wrong by itself).
import { expect, test } from '@playwright/test'
import { installTauriShim } from './mock-daemon'

test('guard: a call’s tiles fit their box at every zoom, and follow it', async ({ page, browser }) => {
  await installTauriShim(page)
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await expect(page.locator('#root > *').first()).toBeAttached()
  await page.waitForTimeout(1500)
  for (const zoom of [1, 0.5, 0.9, 1.1, 1.2, 1.5, 2, 1]) {
    const got = await page.evaluate(async (z) => {
      const [{ stageTileWidth }, { applyAppZoomToDocument }] = await Promise.all([import('/components/Voice/VideoStage.tsx'), import('/lib/app-zoom.ts')])
      applyAppZoomToDocument(z)
      const host = document.createElement('div')
      host.style.cssText = 'position:fixed;left:0;top:0;z-index:99999'
      host.innerHTML = `<div id="stage" style="container-type:size;padding:16px;box-sizing:border-box"><div style="display:grid;gap:calc(var(--spacing) * 2);height:100%;grid-template-columns:repeat(2, ${stageTileWidth(2, 2)})"><i></i><i></i></div></div>`
      document.body.append(host)
      const stage = host.querySelector<HTMLElement>('#stage')!
      const out: Record<string, number> = {}
      // A wide box, where its height decides, and a narrow one, where its width does.
      for (const [w, h] of [[900, 400], [432, 900]]) {
        Object.assign(stage.style, { width: `${w}px`, height: `${h}px` })
        const tile = stage.querySelector('i')!.getBoundingClientRect(), box = stage.getBoundingClientRect()
        // Against the box: under the zoom an older WebKit reports a rect in CSS px, a newer one in window px.
        out[`tile in ${w}x${h}`] = Math.round(((tile.width * w) / box.width) * 10) / 10
        out[`the tile is inside ${w}x${h}`] = Number(tile.right <= box.right + 0.5)
      }
      host.remove()
      return out
    }, zoom)
    // Across: (432 - 32 - 8) / 2. Down: (400 - 32 - 8) / 2 * 16 / 9.
    const right: Record<string, number> = { 'tile in 900x400': 320, 'the tile is inside 900x400': 1, 'tile in 432x900': 196, 'the tile is inside 432x900': 1 }
    // Within a pixel of the screen: at 50 % that is two of these.
    for (const [what, n] of Object.entries(right)) expect(Math.abs(got[what] - n), `${what} at ${zoom * 100} %, ${browser.version()}: ${got[what]}, not ${n}`).toBeLessThan(Math.max(0.6, 0.6 / zoom))
  }
})
