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
import { execFileSync } from 'child_process'
import * as path from 'path'

// The harness's own port, so it never collides with (or silently reuses) a
// developer's normal `bun run vite:dev` on 5173, nor another run's server on
// the same machine. --strictPort makes a conflict a loud failure instead of a
// silent drift to another port.
//   1. In a compute job, one of the job's own ports (K2_JOB_PORT_BASE and
//      K2_JOB_PORT_COUNT): the first free one from a place set by this run's
//      process, so two runs in one job don't pick the same;
//   2. otherwise a port the system says is free now;
//   3. 5199 only if neither can be had.
// Workers load this file again, so the first answer is kept in PARITY_PORT
// (their env comes from the runner), and every process agrees on it.
const PROBE = `const net = require('net'); const [from, count, start] = process.argv.slice(1).map(Number)
const order = count > 0 ? Array.from({ length: count }, (_, i) => from + ((start + i) % count)) : [0]
const next = (i) => { if (i >= order.length) return process.exit(1)
  const s = net.createServer(); s.once('error', () => next(i + 1))
  s.listen(order[i], '127.0.0.1', () => { process.stdout.write(String(s.address().port)); s.close() }) }
next(0)`
function freePort(from = 0, count = 0): number | null {
  try {
    const out = execFileSync(process.execPath, ['-e', PROBE, String(from), String(count), String(process.pid % Math.max(count, 1))], { encoding: 'utf8', timeout: 5000 })
    const port = Number(out.trim())
    return Number.isInteger(port) && port > 0 ? port : null
  } catch {
    return null
  }
}
function pickPort(): number {
  const base = Number(process.env.K2_JOB_PORT_BASE)
  const count = Number(process.env.K2_JOB_PORT_COUNT) || 1
  if (Number.isInteger(base) && base > 0) return freePort(base, count) ?? base
  return freePort() ?? 5199
}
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
    baseURL: `http://localhost:${PARITY_PORT}/`,
  },
  webServer: {
    command: `bun run vite:dev --port ${PARITY_PORT} --strictPort`,
    cwd: repoRoot,
    url: `http://localhost:${PARITY_PORT}/`,
    // Reuse a leftover parity server between local runs; CI always cold-starts.
    reuseExistingServer: !process.env.CI,
    timeout: 60_000,
  },
})
