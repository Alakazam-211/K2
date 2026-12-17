// Playwright config for the Style System screenshot PARITY harness
// (prd-style-system-v1 §6, P1 / Checkpoint A).
//
// Deliberately its OWN config file: the repo's vitest setup
// (vitest.config.ts, src/**/*.test.ts) is untouched — this harness is
// invoked only via `bun run parity:capture`.
//
// Engine: WebKit ONLY. The app ships inside a WKWebView; Chromium/Firefox
// rasterize text, shadows, and subpixel geometry differently, which would
// poison a strict 0-pixel diff against what users actually see.
import { defineConfig } from '@playwright/test'
import * as path from 'path'
import { PARITY_HOST, pickPort } from './parity-port'

// The harness's own port and address (parity-port.ts). Workers load this file again, so the first answer is kept
// in PARITY_PORT (their env comes from the runner), and every process agrees on it.
process.env.PARITY_PORT ||= String(pickPort())
export const PARITY_PORT = Number(process.env.PARITY_PORT)
const repoRoot = path.resolve(__dirname, '..', '..')

export default defineConfig({
  testDir: __dirname,
  testMatch: /capture\.spec\.ts/,
  outputDir: path.join(__dirname, 'test-results'),
  // Serial + single worker: one vite server, deterministic capture order.
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: true,
  timeout: 60_000,
  reporter: [['list']],
  use: {
    browserName: 'webkit',
    // Fixed raster geometry — any change here invalidates cross-run diffs.
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 1,
    colorScheme: 'dark',
    reducedMotion: 'reduce',
    baseURL: `http://${PARITY_HOST}:${PARITY_PORT}/`,
  },
  webServer: {
    command: `bun run vite:dev --host ${PARITY_HOST} --port ${PARITY_PORT} --strictPort`,
    cwd: repoRoot,
    url: `http://${PARITY_HOST}:${PARITY_PORT}/`,
    // Never reused: every run starts its own on a port of its own, and a server already on that port is
    // somebody else's (maybe another checkout's), whose pages would be tested in place of this one's.
    reuseExistingServer: false,
    timeout: 60_000,
  },
})
