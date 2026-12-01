// The one gate for automatic sign-ins with a saved password
// (lib/auto-sign-in.ts). A session ends (an owner reset the password); many
// callers notice at once. Every automatic path — the window's revival, the
// switcher's pickHost, Home's pool — shares ONE try per server, and after a
// failure none follows until the person signs in by hand. The password
// POST itself is sent once, never retried.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

// The coordinator's lease, budget and blocks live in localStorage.
const mem = vi.hoisted(() => {
  const m = new Map<string, string>()
  ;(globalThis as { localStorage?: unknown }).localStorage = {
    getItem: (k: string) => (m.has(k) ? m.get(k)! : null),
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
    clear: () => m.clear(),
  }
  return m
})

const fakeKeychain = new Map<string, string>()
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'connect_hosts_read':
        return '[]'
      case 'connect_hosts_write':
        return undefined
      case 'k2_secret_set':
        fakeKeychain.set(`${args!.service}:${args!.account}`, args!.secret as string)
        return undefined
      case 'k2_secret_get':
        return fakeKeychain.get(`${args!.service}:${args!.account}`) ?? null
      case 'k2_secret_delete':
        fakeKeychain.delete(`${args!.service}:${args!.account}`)
        return undefined
      default:
        throw new Error(`unexpected invoke: ${cmd}`)
    }
  }),
}))

import { invoke } from '@tauri-apps/api/core'
import { autoSignIn, savedPasswordFor, __resetAutoSignInForTests } from './auto-sign-in'
import { reviveRemoteSession, __resetRemoteSessionForTests } from './remote-session'
import { loginCoordinator } from './host-login-coord'
import {
  useConnectHostStore,
  loginToHost,
  __resetConnectHostStoreForTests,
  K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
  type ConnectHost,
} from '@/stores/connect-host'

const LOGIN = 'https://alpha.example.com/cli/auth/login'
const KEY = 'alpha.example.com'

function makeHost(overrides?: Partial<ConnectHost>): ConnectHost {
  return {
    id: 'alpha',
    label: 'alpha',
    hostname: 'alpha.example.com',
    username: 'member',
    port: 443,
    secure: true,
    token: 'revoked-tok',
    remember: true,
    lastConnectedAt: null,
    ...overrides,
  }
}

function res(status: number, body?: unknown, headers: Record<string, string> = {}): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: new Headers(headers),
    text: async () => (body === undefined ? '' : JSON.stringify(body)),
    json: async () => body,
  } as unknown as Response
}

/** A server whose sessions were all revoked: whoami says dead, and the
 *  login answers whatever `login` says. Counts login POSTs. */
function server(login: (password: string) => Response | Promise<Response>) {
  const posts: string[] = []
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    if (url.includes('/cli/auth/whoami')) return res(401, { error: 'invalid or missing token' })
    if (url === LOGIN) {
      const pw = (JSON.parse(init!.body as string) as { password: string }).password
      posts.push(pw)
      return login(pw)
    }
    throw new Error(`unexpected fetch: ${url}`)
  })
  vi.stubGlobal('fetch', fetchMock)
  return { posts, fetchMock }
}

function seedActive(host: ConnectHost, savedPassword: string): void {
  useConnectHostStore.getState().addHost(host)
  useConnectHostStore.getState().selectHost(host)
  fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:${host.id}`, savedPassword)
}

const saved = (): ConnectHost => useConnectHostStore.getState().hosts.find((h) => h.id === 'alpha')!

let clock = Date.now()

beforeEach(() => {
  mem.clear()
  fakeKeychain.clear()
  __resetConnectHostStoreForTests()
  __resetRemoteSessionForTests()
  __resetAutoSignInForTests()
  clock = Date.now()
  vi.spyOn(Date, 'now').mockImplementation(() => clock)
})
afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('one automatic try per server, shared by every caller', () => {
  it('a revoked session with five callers (revivals, the switcher, Home) makes ONE login', async () => {
    seedActive(makeHost(), 'old-password')
    let answer!: (r: Response) => void
    const pending = new Promise<Response>((r) => (answer = r))
    const { posts } = server(() => pending)

    const store = useConnectHostStore.getState()
    const all = Promise.all([
      reviveRemoteSession('alpha'),
      reviveRemoteSession('alpha'),
      autoSignIn(makeHost(), 'old-password', { leased: true }), // Home's pool
      autoSignIn(makeHost(), 'old-password', { leased: true }),
    ])
    store.pickHost(makeHost({ token: '' })) // the switcher, no live token
    await vi.waitFor(() => expect(posts.length).toBe(1))
    answer(res(401, { error: 'invalid username or password' }))
    await all
    await vi.waitFor(() => expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('alpha'))
    expect(posts).toEqual(['old-password'])
  })

  it('after the one try is refused (401), more callers make no try and the sign-in form is asked for', async () => {
    seedActive(makeHost(), 'old-password')
    const { posts } = server(() => res(401, { error: 'invalid username or password' }))

    await expect(reviveRemoteSession('alpha')).resolves.toBe('signin-required')
    expect(posts).toHaveLength(1)
    expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('alpha')

    // More connections hit 401 afterwards: forced past the backoff, still nothing.
    useConnectHostStore.getState().setHostToken('alpha', 'another-revoked-tok')
    for (let i = 0; i < 4; i++) {
      await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('signin-required')
    }
    clock += 10 * 60_000 // long after the per-server budget window
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('signin-required')
    const pool = await autoSignIn(saved(), 'old-password', { leased: true })
    expect(pool).toMatchObject({ ok: false, kind: 'skipped', why: 'blocked', reason: 'alpha refused the saved password. Sign in again.' })
    useConnectHostStore.getState().cancelSignIn()
    useConnectHostStore.getState().pickHost(saved())
    await vi.waitFor(() => expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('alpha'))
    expect(posts).toHaveLength(1)
  })
})

describe('must-change and locked answers stop automatic tries', () => {
  it('must change: the rotation step is shown, and no automatic try follows', async () => {
    seedActive(makeHost(), 'temp-password')
    const { posts } = server(() =>
      res(200, { token: 'restricted', username: 'member', expiresAt: 'x', mustChangePassword: true }),
    )
    await expect(reviveRemoteSession('alpha')).resolves.toBe('signin-required')
    expect(useConnectHostStore.getState().signInRotate).toBe(true)
    expect(posts).toHaveLength(1)

    // The restricted session goes away; Home and the window try again later.
    useConnectHostStore.getState().dropSessionInMemory('alpha')
    clock += 10 * 60_000
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('signin-required')
    expect(await autoSignIn(saved(), 'temp-password', { leased: true })).toMatchObject({
      kind: 'skipped',
      reason: 'alpha needs a new password.',
    })
    expect(posts).toHaveLength(1)
  })

  it('locked (423): says how long, tries nothing during the wait, and nothing after it', async () => {
    seedActive(makeHost(), 'old-password')
    const { posts } = server(() =>
      res(423, { error: 'Too many tries. Try again in 15 minutes.', code: 'signin_locked', retryAfterSecs: 900 }, { 'Retry-After': '900' }),
    )
    const first = await autoSignIn(saved(), 'old-password')
    expect(first).toMatchObject({ ok: false, kind: 'throttled', reason: 'Too many tries. Try again in 15 minutes.' })

    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('unreachable')
    clock += 16 * 60_000 // the lock is over
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('signin-required')
    expect(await autoSignIn(saved(), 'old-password', { leased: true })).toMatchObject({ kind: 'skipped', why: 'blocked' })
    expect(posts).toHaveLength(1)
  })
})

describe('a rate limit (429) stops automatic tries too', () => {
  it('says how long to wait, tries nothing during the wait, and nothing after it', async () => {
    seedActive(makeHost(), 'old-password')
    const { posts } = server(() => res(429, { error: 'slow down' }, { 'Retry-After': '120' }))
    const first = await autoSignIn(saved(), 'old-password')
    expect(first).toMatchObject({ ok: false, kind: 'throttled', reason: 'Too many sign-ins from this network. Try again in 2 min.' })

    // During the wait: the note says how long, and nothing is sent.
    expect(await autoSignIn(saved(), 'old-password', { leased: true })).toMatchObject({
      kind: 'skipped',
      reason: 'Too many sign-ins from this network. Try again in 2 min.',
    })
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('unreachable')

    // After it (and past the per-server budget): still nothing automatic.
    clock += 6 * 60_000
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('signin-required')
    expect(await autoSignIn(saved(), 'old-password', { leased: true })).toMatchObject({
      kind: 'skipped',
      why: 'blocked',
      reason: 'Couldn’t sign in to alpha with the saved password. Sign in again.',
    })
    expect(posts).toHaveLength(1)

    // The person's own click after the wait is always sent.
    await loginToHost(saved(), 'old-password')
    expect(posts).toHaveLength(2)
  })
})

describe('a refused or must-change saved password is not kept, read or sent again', () => {
  /** Reads of this server's saved password from the (fake) keychain. */
  const passwordReads = (): number =>
    vi
      .mocked(invoke)
      .mock.calls.filter(
        ([cmd, args]) =>
          cmd === 'k2_secret_get' &&
          (args as { service?: string; account?: string }).service === K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE &&
          (args as { account?: string }).account === 'alpha',
      ).length

  async function laterPaths(): Promise<void> {
    // The window's revival, Home's pool (its password resolver) and the switcher.
    await reviveRemoteSession('alpha', { force: true })
    expect(await savedPasswordFor(saved())).toBeNull()
    useConnectHostStore.getState().cancelSignIn()
    useConnectHostStore.getState().pickHost({ ...saved(), token: '' })
    await vi.waitFor(() => expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('alpha'))
  }

  it('after a 401: no later path reads or sends it', async () => {
    seedActive(makeHost(), 'old-password')
    const { posts } = server(() => res(401, { error: 'invalid username or password' }))
    await reviveRemoteSession('alpha')
    const reads = passwordReads()
    useConnectHostStore.getState().setHostToken('alpha', 'revoked-again')
    clock += 10 * 60_000
    await laterPaths()
    expect(passwordReads()).toBe(reads)
    expect(posts).toEqual(['old-password'])
  })

  it('after must-change: no later path reads or sends it either', async () => {
    seedActive(makeHost(), 'temp-password')
    const { posts } = server(() =>
      res(200, { token: 'restricted', username: 'member', expiresAt: 'x', mustChangePassword: true }),
    )
    await reviveRemoteSession('alpha')
    const reads = passwordReads()
    useConnectHostStore.getState().dropSessionInMemory('alpha')
    clock += 10 * 60_000
    await laterPaths()
    expect(passwordReads()).toBe(reads)
    expect(posts).toEqual(['temp-password'])
  })
})

describe('a sign-in by hand opens the gate again', () => {
  it('after a refused automatic try, a manual sign-in lands and clears the block', async () => {
    seedActive(makeHost(), 'old-password')
    const { posts } = server((pw) =>
      pw === 'new-password'
        ? res(200, { token: 'fresh', username: 'member', expiresAt: 'x', mustChangePassword: false })
        : res(401, { error: 'invalid username or password' }),
    )
    await reviveRemoteSession('alpha')
    expect(loginCoordinator.block(KEY)?.reason).toBe('refused')

    // The person types the new password (RemoteSignIn's submit).
    const manual = await loginToHost(saved(), 'new-password')
    expect(manual.ok).toBe(true)
    expect(loginCoordinator.block(KEY)).toBeNull()

    // Later the session ends again: one automatic try is allowed.
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`, 'new-password')
    useConnectHostStore.getState().setHostToken('alpha', 'revoked-again')
    clock += 6 * 60_000
    await expect(reviveRemoteSession('alpha', { force: true })).resolves.toBe('revived')
    expect(posts).toEqual(['old-password', 'new-password', 'new-password'])
  })
})

describe('the password POST is sent once', () => {
  it('a 401 or 403 is one request, never retried', async () => {
    for (const status of [401, 403]) {
      const fetchMock = vi.fn(async () => res(status, { error: 'no' }))
      vi.stubGlobal('fetch', fetchMock)
      const r = await loginToHost(makeHost(), 'pw')
      expect(r.ok).toBe(false)
      expect(fetchMock).toHaveBeenCalledTimes(1)
    }
  })

  it('a lost answer ("Load failed") is not retried either: it may have been counted', async () => {
    const fetchMock = vi.fn(async () => {
      throw new TypeError('Load failed')
    })
    vi.stubGlobal('fetch', fetchMock)
    const r = await loginToHost(makeHost(), 'pw')
    expect(r).toMatchObject({ ok: false, kind: 'unreachable' })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})
