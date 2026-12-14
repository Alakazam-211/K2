// The × of Your settings beside a scroll bar that takes room, in the real app on the mocked daemon (mock-daemon.ts).
//
// Run: npx playwright test --config tests/parity/panel-close.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /panel-close\.spec\.ts/,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    // Playwright hides every bar in Chromium; here they are the point.
    { name: 'chromium', use: { browserName: 'chromium', launchOptions: { ignoreDefaultArgs: ['--hide-scrollbars'] } } },
  ],
})
