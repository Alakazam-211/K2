// connect-host — cross-brand sign-in (0.46.20): a server of another brand,
// in this app's built-in zone list, signs in through its own advertised
// sign-in edge, or not at all. Our own hosts and every other host keep
// today's path. Example zones only (partner.example).

import { describe, it, expect, beforeEach, vi } from 'vitest'

const mem = new Map<string, string>()
const memStorage = {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
}

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    switch (cmd) {
      case 'connect_hosts_read':
        return '[]'
      case 'connect_hosts_write':
      case 'k2_secret_set':
      case 'k2_secret_delete':
        return undefined
      case 'k2_secret_get':
        return null
      default:
        throw new Error(`unexpected invoke: ${cmd}`)
    }
  }),
}))

type Mod = typeof import('./connect-host')
type Signin = typeof import('@/lib/cross-brand-signin')

function fakeRes(status: number, jsonBody?: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => (jsonBody === undefined ? '' : JSON.stringify(jsonBody)),
    json: async () => jsonBody,
  } as unknown as Response
}

/** Load the store with this build's private zone list set to `zones`. */
async function load(zones: string): Promise<{ m: Mod; s: Signin }> {
  vi.resetModules()
  vi.stubEnv('VITE_K2_SERVED_ZONES', zones)
  const m = await import('./connect-host')
  const s = await import('@/lib/cross-brand-signin')
  m.__resetConnectHostStoreForTests()
  return { m, s }
}

function host(hostname: string, extra: Record<string, unknown> = {}) {
  return {
    id: hostname,
    label: hostname,
    hostname,
    username: 'ada',
    port: 443,
    secure: true,
    token: '',
    remember: false,
    lastConnectedAt: null,
    ...extra,
  }
}

const OK_LOGIN = { token: 'partner-session', username: 'ada', expiresAt: 'x', mustChangePassword: false }

beforeEach(() => {
  mem.clear()
  vi.unstubAllGlobals()
  vi.unstubAllEnvs()
  vi.stubGlobal('localStorage', memStorage)
})

describe('loginToHost — a server of another brand', () => {
  it('signs in through the advertised edge of the server reached, carrying only the typed login', async () => {
    const { m } = await load('partner.example')
    const calls: Array<[string, RequestInit | undefined]> = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init?: RequestInit) => {
        calls.push([url, init])
        if (url.endsWith('/boot-status')) {
          return fakeRes(200, { phase: 'ready', signIn: { edge: 'acme.app.partner.example', brand: 'xy', productName: 'Globex Desk' } })
        }
        return fakeRes(200, OK_LOGIN)
      }),
    )
    const h = host('acme.partner.example', { token: 'stale-token-from-before' })
    m.useConnectHostStore.getState().addHost(h)
    const r = await m.loginToHost(h, 'typed-for-acme')
    expect(r).toEqual({ ok: true, token: 'partner-session', mustChangePassword: false })
    expect(calls.map((c) => c[0])).toEqual(['https://acme.partner.example/boot-status', 'https://acme.app.partner.example/cli/auth/login'])
    // The read carries nothing of ours.
    expect(calls[0][1]?.credentials).toBe('omit')
    expect(calls[0][1]?.headers).toBeUndefined()
    // The login carries the typed login and this app's brand, no token.
    const [, init] = calls[1]
    const body = JSON.parse(init?.body as string) as Record<string, unknown>
    expect(Object.keys(body).sort()).toEqual(['app', 'password', 'username'])
    // Steward S1: a 307/308 never carries the password on.
    expect(init?.redirect).toBe('error')
    expect(calls[0][1]?.redirect).toBe('error')
    expect(body.password).toBe('typed-for-acme')
    expect(JSON.stringify(init)).not.toContain('stale-token-from-before')
    expect(calls[1][0]).not.toMatch(/token=/)
    // The session lands on that server only.
    const hosts = m.useConnectHostStore.getState().hosts
    expect(hosts.find((x) => x.id === 'acme.partner.example')?.token).toBe('partner-session')
  })

  it('sends nothing when the server has not turned it on, and says the owner can', async () => {
    const { m, s } = await load('partner.example')
    const fetchMock = vi.fn(async () => fakeRes(200, { phase: 'ready' }))
    vi.stubGlobal('fetch', fetchMock)
    const r = await m.loginToHost(host('acme.partner.example'), 'pw')
    expect(r).toEqual({ ok: false, kind: 'not-found', reason: s.CROSS_BRAND_NOT_ENABLED_MESSAGE })
    expect(fetchMock).toHaveBeenCalledTimes(1) // the read only, never a login
  })

  it('sends nothing when the server names another server’s sign-in or a host off our service', async () => {
    const { m, s } = await load('partner.example')
    for (const edge of ['other.app.partner.example', 'acme.app.evil.example', 'acme.app.partner.example.evil.example']) {
      const fetchMock = vi.fn(async () => fakeRes(200, { signIn: { edge, brand: 'xy', productName: 'Globex Desk' } }))
      vi.stubGlobal('fetch', fetchMock)
      const r = await m.loginToHost(host('acme.partner.example'), 'pw')
      expect(r, edge).toEqual({ ok: false, kind: 'not-found', reason: s.CROSS_BRAND_BAD_EDGE_MESSAGE })
      expect(fetchMock, edge).toHaveBeenCalledTimes(1)
    }
  })

  it('a 403 other_apps_off from the server (turned off meanwhile) reads as not turned on', async () => {
    const { m, s } = await load('partner.example')
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) =>
        url.endsWith('/boot-status')
          ? fakeRes(200, { signIn: { edge: 'acme.app.partner.example', brand: 'xy', productName: 'Globex Desk' } })
          : fakeRes(403, { error: { code: 'other_apps_off', hint: 'x' } }),
      ),
    )
    const r = await m.loginToHost(host('acme.partner.example'), 'pw')
    expect(r).toEqual({ ok: false, kind: 'not-found', reason: s.CROSS_BRAND_NOT_ENABLED_MESSAGE })
  })

  it('a host outside the built-in list keeps today’s path: no read, the login to the host itself', async () => {
    const { m } = await load('partner.example')
    const fetchMock = vi.fn(async () => fakeRes(200, OK_LOGIN))
    vi.stubGlobal('fetch', fetchMock)
    for (const [h, want] of [
      [host('acme.xpartner.example'), 'https://acme.xpartner.example/cli/auth/login'],
      [host('192.168.1.50', { port: 60710, secure: false }), 'http://192.168.1.50:60710/cli/auth/login'],
    ] as const) {
      fetchMock.mockClear()
      await m.loginToHost(h, 'pw')
      expect(fetchMock).toHaveBeenCalledTimes(1)
      expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe(want)
    }
  })

  it('our own zones keep their own rule, whatever the private list says', async () => {
    const { BRAND_IS_OURS, OUR_ZONES, ZONE } = await import('@/lib/hosts')
    const { s } = await load(`partner.example, ${OUR_ZONES.join(' ')}`)
    expect(s.SERVED_ZONES).not.toContain(ZONE)
    if (BRAND_IS_OURS) expect(s.SERVED_ZONES).toEqual(['partner.example'])
  })

  it('without the private list, a partner host is not followed anywhere (today’s path)', async () => {
    const { m } = await load('')
    const fetchMock = vi.fn(async () => fakeRes(200, OK_LOGIN))
    vi.stubGlobal('fetch', fetchMock)
    await m.loginToHost(host('acme.partner.example'), 'pw')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe('https://acme.partner.example/cli/auth/login')
  })
})
