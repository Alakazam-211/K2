import { defineConfig } from 'vitest/config'

// Chromium render checks: `*.chromium.wktest.ts` drive Playwright's full Chromium, the
// engine of the Windows app's webview, for what only it draws (corner-shape),
// and read pixels back. `bun run test:chromium`. Needs Playwright's Chromium
// (`npx playwright install chromium`); a missing browser FAILS the run, it
// never skips. Not part of `vitest run`. The headless shell won't do: it never
// draws a backdrop blur.
export default defineConfig({
  test: {
    include: ['src/**/*.chromium.wktest.ts'],
    environment: 'node',
    testTimeout: 60_000,
    hookTimeout: 120_000,
  },
})
