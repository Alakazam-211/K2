import { defineConfig } from 'vitest/config'
import { resolve } from 'path'

// Chromium render checks: `*.chromium.wktest.ts` drive Playwright's full Chromium, the
// engine of the Windows app's webview, for what only it draws (corner-shape),
// and read pixels back. `bun run test:chromium`. Needs Playwright's Chromium
// (`npx playwright install chromium`); a missing browser FAILS the run, it
// never skips. Not part of `vitest run`. The headless shell won't do: it never
// draws a backdrop blur.
export default defineConfig({
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src/renderer'),
      '@shared': resolve(__dirname, 'src/shared'),
      // 0.46.5 activity SDK: @k2/activity's core (one copy of the turn words).
      '@k2/activity': resolve(__dirname, 'sdk/activity/src/core.ts'),
    },
  },
  test: {
    include: ['src/**/*.chromium.wktest.ts'],
    environment: 'node',
    testTimeout: 60_000,
    hookTimeout: 120_000,
  },
})
