// The password POST: sent once, never following a redirect, and to the
// edge another brand's server names when it is one (its cross-brand plan).
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => (cmd === 'connect_hosts_read' ? '[]' : null)),
}))

const EDGE = 'https://alpha.app.partner.example/cli/auth/login'
const plan = vi.hoisted(() => ({ calls: [] as string[] }))
vi.mock('@/lib/cross-brand-signin', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/lib/cross-brand-signin')>()
  return {
    ...real,
    resolveCrossBrandLogin: vi.fn(async (base: string) => {
      plan.calls.push(base)
      return base === 'https://alpha.partner.example'
        ? { kind: 'edge', url: EDGE, brand: 'partner', productName: 'Partner' }
        : { kind: 'not-served' }
    }),
  }
})

import { loginToHost, __resetConnectHostStoreForTests, type ConnectHost } from './connect-host'

function host(hostname: string): ConnectHost {
  return {
    id: 'alpha',
    label: 'alpha',
    hostname,
    username: 'member',
    port: 443,
    secure: true,
    token: '',
    remember: false,
    lastConnectedAt: null,
  }
}

function res(status: number): Response {
  return { ok: false, status, headers: new Headers(), text: async () => '', json: async () => ({}) } as unknown as Response
}

beforeEach(() => {
  mem.clear()
  plan.calls.length = 0
  __resetConnectHostStoreForTests()
})
afterEach(() => vi.unstubAllGlobals())

describe('the one password POST', () => {
  it('another brand’s server: one send, to its edge plan’s URL, never following a redirect', async () => {
    const fetchMock = vi.fn(async () => res(401))
    vi.stubGlobal('fetch', fetchMock)
    const r = await loginToHost(host('alpha.partner.example'), 'pw')
    expect(r).toMatchObject({ ok: false, kind: 'auth' })
    expect(plan.calls).toEqual(['https://alpha.partner.example'])
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe(EDGE)
    expect(init.method).toBe('POST')
    expect(init.redirect).toBe('error')
  })

  it('a server that refuses or drops the answer still gets exactly one send', async () => {
    for (const make of [() => res(403), () => res(423), () => res(429)]) {
      const fetchMock = vi.fn(async () => make())
      vi.stubGlobal('fetch', fetchMock)
      await loginToHost(host('alpha.partner.example'), 'pw')
      expect(fetchMock).toHaveBeenCalledTimes(1)
      expect((fetchMock.mock.calls[0] as unknown as [string, RequestInit])[1].redirect).toBe('error')
    }
    const thrown = vi.fn(async () => {
      throw new TypeError('Load failed')
    })
    vi.stubGlobal('fetch', thrown)
    await loginToHost(host('alpha.partner.example'), 'pw')
    expect(thrown).toHaveBeenCalledTimes(1)
  })
})
