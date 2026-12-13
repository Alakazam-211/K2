// The Thread's soft edges in the running app: real Chromium with its own corner
// shapes, over the parity harness's mock daemon. A copy of the markup isn't
// enough here: one held the curve while the app didn't, for want of the frosted
// chips over the Thread.
//
// Run:      bun run bands:test
// Browser:  npx playwright install chromium (the full one: the headless shell
//           never draws a backdrop blur). CHROMIUM_PATH runs another build.
import { defineConfig } from '@playwright/test'
import * as path from 'path'

const PORT = Number(process.env.BANDS_PORT || 5197)
const exe = process.env.CHROMIUM_PATH

export default defineConfig({
  testDir: __dirname,
  testMatch: /\.spec\.ts$/,
  outputDir: path.join(__dirname, 'test-results'),
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: true,
  timeout: 240_000,
  reporter: [['list']],
  use: {
    browserName: 'chromium',
    ...(exe ? {} : { channel: 'chromium' }),
    viewport: null,
    screenshot: 'only-on-failure',
    launchOptions: { ...(exe ? { executablePath: exe } : {}), args: ['--force-device-scale-factor=1', '--window-size=1500,950', '--hide-scrollbars'] },
    baseURL: `http://localhost:${PORT}/`,
  },
  webServer: {
    command: `bun run vite:dev --port ${PORT} --strictPort`,
    cwd: path.resolve(__dirname, '..', '..'),
    url: `http://localhost:${PORT}/`,
    reuseExistingServer: false,
    timeout: 180_000,
  },
})
