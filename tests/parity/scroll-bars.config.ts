// Every scroll bar follows the app's theme, never the system's, in the real app on the mocked daemon (mock-daemon.ts).
//
// Run: npx playwright test --config tests/parity/scroll-bars.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /scroll-bars\.spec\.ts/,
  timeout: 180_000,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    // Playwright hides every bar in Chromium; here they are the point.
    { name: 'chromium', use: { browserName: 'chromium', launchOptions: { ignoreDefaultArgs: ['--hide-scrollbars'] } } },
  ],
})
