// A dialog drawn inside a split pane, whole and over its neighbours, in the real app on the mocked daemon (mock-daemon.ts).
//
// Run: npx playwright test --config tests/parity/split-dialogs.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /split-dialogs\.spec\.ts/,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
