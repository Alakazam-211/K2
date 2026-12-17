// The parity harness's own port and address (parity-port.ts), checked without a browser or a server.
//
// Run: npx playwright test --config tests/parity/parity-port.config.ts
import { defineConfig } from '@playwright/test'

export default defineConfig({
  testDir: __dirname,
  testMatch: /parity-port\.spec\.ts/,
  workers: 1,
  retries: 0,
  forbidOnly: true,
  timeout: 30_000,
  reporter: [['list']],
})
