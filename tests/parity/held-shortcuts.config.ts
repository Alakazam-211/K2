// The app's own shortcuts while a dialog is up, in the real app on the mocked daemon (mock-daemon.ts), in WebKit and Chromium.
//
// Run: npx playwright test --config tests/parity/held-shortcuts.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /held-shortcuts\.spec\.ts/,
  timeout: 60_000,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
