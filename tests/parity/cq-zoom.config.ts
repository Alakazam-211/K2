// A call's tiles, whose columns are written in container units, under the app's zoom, on the app's own page.
//
// Run: npx playwright test --config tests/parity/cq-zoom.config.ts   (npx playwright install webkit chromium first)
// The installed Playwright's engines get these columns right, so it has to pass there anyway. WebKit 27 counts the zoom twice;
// for that one, in a checkout you throw away: npm i --no-save @playwright/test@1.66.0 && npx playwright install webkit.
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /cq-zoom\.spec\.ts/,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
