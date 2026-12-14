// A page over the workspace and the cursor under it, in the real app on the mocked daemon (mock-daemon.ts), in WebKit and Chromium.
//
// Run: npx playwright test --config tests/parity/covered-page.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /covered-page\.spec\.ts/,
  timeout: 60_000,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
