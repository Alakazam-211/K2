// The harness never tests a server it didn't start: one loopback address throughout, a port of its own in a job's
// range (never one known to be busy), and no reuse of a server already on the port, in CI or not.
import { expect, test } from '@playwright/test'
import * as net from 'net'
import { PARITY_HOST, freePort, pickPort } from './parity-port'

/** Holds `count` ports in a row on PARITY_HOST, the first at the returned base; release frees them. */
async function hold(count: number): Promise<{ base: number; servers: net.Server[]; release: () => Promise<void> }> {
  for (let tries = 0; tries < 50; tries++) {
    const base = 30000 + Math.floor(Math.random() * 20000)
    const servers: net.Server[] = []
    let ok = true
    for (let i = 0; i < count && ok; i++) {
      const s = net.createServer()
      ok = await new Promise<boolean>((done) => { s.once('error', () => done(false)); s.listen(base + i, PARITY_HOST, () => done(true)) })
      if (ok) servers.push(s)
    }
    const release = async (): Promise<void> => { await Promise.all(servers.map((s) => new Promise<void>((done) => s.close(() => done())))) }
    if (ok) return { base, servers, release }
    await release()
  }
  throw new Error('no run of free ports to hold')
}

test('guard: a job whose whole range is taken gets an error, never a busy port', async () => {
  const block = await hold(3)
  try {
    expect(() => pickPort({ K2_JOB_PORT_BASE: String(block.base), K2_JOB_PORT_COUNT: '3' }, 7)).toThrow(/no free port .* range/)
  } finally {
    await block.release()
  }
})

test('guard: with one port of the range free, that one, wherever the run starts in it', async () => {
  const block = await hold(3)
  await new Promise<void>((done) => block.servers[1].close(() => done()))
  try {
    for (const pid of [0, 1, 2, 5]) expect([pid, pickPort({ K2_JOB_PORT_BASE: String(block.base), K2_JOB_PORT_COUNT: '3' }, pid)]).toEqual([pid, block.base + 1])
  } finally {
    await new Promise<void>((done) => block.servers[0].close(() => done()))
    await new Promise<void>((done) => block.servers[2].close(() => done()))
  }
})

test('guard: outside a job, a port the system says is free on the same address', async () => {
  const port = pickPort({}, 0)
  const s = net.createServer()
  await new Promise<void>((done, fail) => { s.once('error', fail); s.listen(port, PARITY_HOST, () => done()) })
  await new Promise<void>((done) => s.close(() => done()))
  expect(freePort(port, 1)).toBe(port)
})

test('guard: the server is never reused, outside CI too, and the probe, the server and the browser share one address', async () => {
  delete process.env.CI
  // Loaded only now, with CI unset. The runner compiles it to CommonJS, so the module may come wrapped once more.
  const mod = (await import('./playwright.config')) as unknown as { default: { default?: unknown; PARITY_PORT?: number }; PARITY_PORT?: number }
  const config = (mod.default.default ?? mod.default) as import('@playwright/test').PlaywrightTestConfig
  const PARITY_PORT = mod.PARITY_PORT ?? mod.default.PARITY_PORT
  expect(PARITY_PORT).toBeGreaterThan(0)
  const server = config.webServer as { command: string; url: string; reuseExistingServer?: boolean }
  expect(server.reuseExistingServer).toBe(false)
  expect(server.command).toContain(`--host ${PARITY_HOST} --port ${PARITY_PORT} --strictPort`)
  expect(server.url).toBe(`http://${PARITY_HOST}:${PARITY_PORT}/`)
  expect(config.use?.baseURL).toBe(`http://${PARITY_HOST}:${PARITY_PORT}/`)
})
