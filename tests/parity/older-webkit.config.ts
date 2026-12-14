// What an older Mac's WebKit draws differently, in the real app on the mocked daemon (mock-daemon.ts).
//
// Run: npx playwright test --config tests/parity/older-webkit.config.ts
// With the installed Playwright that is a new WebKit, where it has to pass too. For an older one, in a checkout you throw
// away: npm i --no-save @playwright/test@1.50.1 && npx playwright install webkit (WebKit 18.2), then the same command.
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /older-webkit\.spec\.ts/,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
