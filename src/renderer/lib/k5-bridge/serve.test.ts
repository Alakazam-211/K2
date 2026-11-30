// The handover's renderer half: in a brand-k2 desktop build only, never in
// the web client.
import { afterEach, describe, expect, it, vi } from 'vitest'

afterEach(() => {
  vi.unstubAllEnvs()
  vi.resetModules()
})

describe('where the K5 bridge runs', () => {
  it('a brand-k2 desktop build', async () => {
    const { BRIDGE_BUILT, bridgeServes } = await import('./serve')
    expect(BRIDGE_BUILT).toBe(true)
    expect(bridgeServes()).toBe(true)
  })

  it('never in the web client', async () => {
    vi.stubEnv('VITE_WEB', 'true')
    const { bridgeServes } = await import('./serve')
    expect(bridgeServes()).toBe(false)
  })
})
