// Home M2 — the per-server connection pool (MS23, MS26–MS29, MS31, MS36,
// MS37, MS52 m/n/o, MS61, MS71, MS81), with several "windows" side by side.
//
// Each fake window has its own saved-server list (tokens live in memory per
// window), its own pool and its own cross-window sync. They share what the
// real windows share: localStorage (the login lease, budgets and blocks),
// the keychain, and the Tauri event bus. One fake daemon B answers boot-
// status, whoami, the presence summary and login, and counts login POSTs.

import { describe, it, expect, beforeEach } from 'vitest'
import { createHostPool, nextCheckDelayMs, sameServerPairs, type HostPool, type HostEntry, homeLoginUnconfirmed } from './host-pool'
import { createLoginCoordinator, type CoordStorage } from './host-login-coord'
import { createHostSessionSync, type HostSessionEvent, type HostSessionSync } from './host-session-sync'
import type { ConnectHost, LoginResult } from '@/stores/connect-host'
import type { LoginLanded } from './connect-host-hooks'
import { homeRoomVerdict } from './home-room-floor'

class MemStorage implements CoordStorage {
  map = new Map<string, string>()
  getItem(k: string): string | null {
    return this.map.has(k) ? (this.map.get(k) as string) : null
  }
  setItem(k: string, v: string): void {
    this.map.set(k, v)
  }
  removeItem(k: string): void {
    this.map.delete(k)
  }
}

interface FakeDaemon {
  base: string
  up: boolean
  phase: string
  version: string
  instanceId: string
  /** `/boot-status` `features`; null = an older daemon that sends none. */
  features: string[] | null
  password: string
  role: string
  mustChange: boolean
  tokens: Set<string>
  /** Tokens that are this server's raw owner key (whoami `owner: true`). */
  ownerKeys?: Set<string>
  loginPosts: number
  nextLoginStatus: number | null
  retryAfter: string | null
  minted: number
  /** Extra `/cli/presence/summary` fields (0.43.2 `agentActivity`,
   *  `activeProjectIds`); null = a server before 0.43.2. */
  summaryExtra: Record<string, unknown> | null
  /** PRD boot-status-ghost: a 0.46.3 daemon in ghost mode — a live token
   *  gets `view:"full"`, anyone else the public view. False = an older
   *  daemon (one body for everyone, no `view`). */
  ghost?: boolean
  /** Every `/boot-status` URL the pool requested. */
  bootUrls?: string[]
  /** How whoami misbehaves: throws, a status, a 200 that isn't JSON, or a
   *  200 with no `owner` field. Unset = answers properly. */
  whoamiFault?: 'throw' | number | 'garbage' | 'no-owner'
  /** Every path the pool requested. */
  paths?: string[]
}

function daemon(base: string): FakeDaemon {
  return {
    base,
    up: true,
    phase: 'ready',
    version: '0.41.6',
    instanceId: `inst-${base}`,
    features: null,
    password: 'pw',
    role: 'member',
    mustChange: false,
    tokens: new Set(['tok-0']),
    loginPosts: 0,
    nextLoginStatus: null,
    retryAfter: null,
    minted: 0,
    summaryExtra: null,
  }
}

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers })
}

let now = 1_000_000
let shared: MemStorage
let keychain: Map<string, string>
let passwords: Map<string, string>
let daemons: Map<string, FakeDaemon>
let windows: FakeWindow[]
let noted: Array<{ hostKey: string; version: string | null; features: readonly string[] }>

function serve(url: string, init?: RequestInit): Response {
  const u = new URL(url)
  const d = daemons.get(u.origin)
  if (!d || !d.up) throw new TypeError('Load failed')
  ;(d.paths ??= []).push(u.pathname)
  const token = u.searchParams.get('token') ?? ''
  if (u.pathname === '/boot-status') {
    ;(d.bootUrls ??= []).push(url)
    if (d.ghost && !d.tokens.has(token)) {
      return json(200, { view: 'public', phase: d.phase, protocol: 1, protocolMin: 1, instanceId: d.instanceId })
    }
    return json(200, {
      ...(d.ghost ? { view: 'full', protocolMin: 1 } : {}),
      version: d.version,
      protocol: 1,
      phase: d.phase,
      instanceId: d.instanceId,
      ...(d.features ? { features: d.features } : {}),
    })
  }
  if (u.pathname === '/cli/auth/whoami') {
    if (d.whoamiFault === 'throw') throw new TypeError('Load failed')
    if (typeof d.whoamiFault === 'number') return json(d.whoamiFault, { error: 'nope' })
    if (d.whoamiFault === 'garbage') return new Response('<html>tunnel</html>', { status: 200 })
    if (d.whoamiFault === 'no-owner') return json(200, { username: 'rosita', role: d.role, mustChangePassword: false })
    if (!d.tokens.has(token)) return json(403, { error: 'Invalid or missing auth token' })
    if (d.ownerKeys?.has(token)) return json(200, { owner: true, role: 'owner', mustChangePassword: false })
    return json(200, { username: 'rosita', owner: false, role: d.role, mustChangePassword: d.mustChange })
  }
  if (u.pathname === '/cli/presence/summary') {
    if (!d.tokens.has(token)) return json(403, { error: 'Invalid or missing auth token' })
    return json(200, { online: 1, workspaces: [], ...(d.summaryExtra ?? {}) })
  }
  throw new Error(`unexpected ${init?.method ?? 'GET'} ${url}`)
}

interface FakeWindow {
  id: string
  hosts: ConnectHost[]
  pool: HostPool
  sync: HostSessionSync
  primaryKey: string
  overlays: number
}

function hostFor(base: string, over: Partial<ConnectHost> = {}): ConnectHost {
  const u = new URL(base)
  return {
    id: `id-${u.hostname}`,
    label: u.hostname.split('.')[0]!.toUpperCase(),
    hostname: u.hostname,
    port: 443,
    secure: true,
    username: 'rosita',
    token: 'tok-0',
    remember: true,
    lastConnectedAt: null,
    ...over,
  }
}

interface WindowOpts {
  /** This computer's daemon (a fake at this base, owner token `tok-0`). */
  localBase?: string
  /** The app's keychain hydration gate. */
  loginsReady?: () => Promise<void>
}

function makeWindow(id: string, savedHosts: ConnectHost[], opts: WindowOpts = {}): FakeWindow {
  const w: FakeWindow = {
    id,
    hosts: savedHosts.map((h) => ({ ...h })),
    pool: undefined as unknown as HostPool,
    sync: undefined as unknown as HostSessionSync,
    primaryKey: 'local',
    overlays: 0,
  }
  const coord = createLoginCoordinator({ storage: shared, now: () => now, windowId: id, settle: async () => {} })
  const setToken = (hostId: string, token: string): void => {
    w.hosts = w.hosts.map((h) => (h.id === hostId ? { ...h, token } : h))
  }
  const login = async (host: ConnectHost, password: string): Promise<LoginResult> => {
    const d = daemons.get(new URL(`https://${host.hostname}`).origin)
    if (!d || !d.up) return { ok: false, kind: 'unreachable', reason: 'down' }
    d.loginPosts += 1
    if (d.nextLoginStatus === 429) {
      return { ok: false, kind: 'throttled', reason: 'Too many sign-ins from this network. Try again in 2 min.', retryAfterSec: 120 }
    }
    if (password !== d.password) return { ok: false, kind: 'auth', reason: 'Invalid username or password.' }
    d.minted += 1
    const token = `tok-${d.minted}`
    d.tokens.add(token)
    setToken(host.id, token)
    if (host.remember) keychain.set(host.id, token)
    const landed: LoginLanded = { host: { ...host, token }, token, mustChangePassword: d.mustChange }
    w.sync.loginLanded(landed)
    return { ok: true, token, mustChangePassword: d.mustChange }
  }
  w.pool = createHostPool({
    hosts: () => w.hosts,
    windowHostKey: () => w.primaryKey,
    localCreds: async () => {
      if (opts.localBase) return { base: opts.localBase, token: 'tok-0' }
      throw new Error('no local daemon in this test')
    },
    http: async (_key, url, init) => serve(url, init),
    bootStatus: async (_key, base, token) => {
      try {
        const res = serve(token ? `${base}/boot-status?token=${encodeURIComponent(token)}` : `${base}/boot-status`)
        return (await res.json()) as Record<string, unknown>
      } catch {
        return null
      }
    },
    resolvePassword: async (hostId) => passwords.get(hostId) ?? null,
    login,
    dropSessionInMemory: (hostId) => setToken(hostId, ''),
    ...(opts.loginsReady ? { loginsReady: opts.loginsReady } : {}),
    coord,
    noteVersion: (hostKey, version, features) => void noted.push({ hostKey, version, features }),
    activate: async () => {
      throw new Error('projects/activate is not part of this test')
    },
    now: () => now,
  })
  w.sync = createHostSessionSync({
    windowId: id,
    emit: async (_event, payload) => {
      // The Tauri bus delivers to every window, the sender included.
      await Promise.all(windows.map((x) => x.sync.apply(payload)))
    },
    listen: async () => () => {},
    hosts: () => w.hosts,
    windowHostKey: () => w.primaryKey,
    resolveToken: async (hostId) => keychain.get(hostId) ?? null,
    setHostToken: setToken,
    dropSessionInMemory: (hostId) => setToken(hostId, ''),
    coord,
    pool: w.pool,
  })
  windows.push(w)
  return w
}

const B_BASE = 'https://b.k2.dev'
const C_BASE = 'https://c.k2.dev'

beforeEach(() => {
  noted = []
  now = 1_000_000
  shared = new MemStorage()
  keychain = new Map()
  passwords = new Map()
  daemons = new Map([
    [B_BASE, daemon(B_BASE)],
    [C_BASE, daemon(C_BASE)],
  ])
  windows = []
})

function B(): FakeDaemon {
  return daemons.get(B_BASE) as FakeDaemon
}

function entryOf(w: FakeWindow, key: string): HostEntry {
  const e = w.pool.entry(key)
  if (!e) throw new Error(`no pool entry for ${key}`)
  return e
}

describe('the owner key held as a login', () => {
  it('whoami saying owner: true marks the entry ownerKey; a login with the owner role does not', async () => {
    const d = B()
    d.tokens.add('raw-owner-key')
    d.ownerKeys = new Set(['raw-owner-key'])
    const keyed = makeWindow('w1', [hostFor(B_BASE, { username: 'zoe', token: 'raw-owner-key' })])
    const e = await keyed.pool.check('b.k2.dev')
    expect(e.auth).toBe('ok')
    expect(e.ownerKey).toBe(true)

    d.role = 'owner'
    const login = makeWindow('w2', [hostFor(B_BASE)])
    const e2 = await login.pool.check('b.k2.dev')
    expect(e2.role).toBe('owner')
    expect(e2.ownerKey).toBe(false)
    expect(homeLoginUnconfirmed(e2, 'tok-0')).toBe(false)
  })

  it('owner: true stops the login half: no presence read with the key', async () => {
    const d = B()
    d.tokens.add('raw-owner-key')
    d.ownerKeys = new Set(['raw-owner-key'])
    const keyed = makeWindow('w1', [hostFor(B_BASE, { username: 'zoe', token: 'raw-owner-key' })])
    const e = await keyed.pool.check('b.k2.dev')
    expect(e.ownerKey).toBe(true)
    expect(homeLoginUnconfirmed(e, 'raw-owner-key')).toBe(true)
    expect(d.paths).not.toContain('/cli/presence/summary')
  })

  for (const [name, fault] of [
    ['whoami throws', 'throw'],
    ['whoami answers 500', 500],
    ['whoami answers a tunnel 502', 502],
    ['whoami answers 429', 429],
    ['whoami answers 404', 404],
    ['whoami answers a 200 that isn\u2019t JSON', 'garbage'],
    ['whoami answers with no owner field', 'no-owner'],
  ] as const) {
    it(`${name}: not known to be a login, so Home refuses it and no presence is read`, async () => {
      const d = B()
      d.whoamiFault = fault
      const w = makeWindow('w1', [hostFor(B_BASE)])
      const e = await w.pool.check('b.k2.dev')
      expect(e.ownerKey).toBeNull()
      expect(homeLoginUnconfirmed(e, 'tok-0')).toBe(true)
      expect(d.paths).not.toContain('/cli/presence/summary')
    })
  }

  it('before any check, and with another token than the one checked, Home refuses it', async () => {
    expect(homeLoginUnconfirmed(undefined, 'tok-0')).toBe(true)
    const w = makeWindow('w1', [hostFor(B_BASE)])
    const e = await w.pool.check('b.k2.dev')
    expect(homeLoginUnconfirmed(e, 'tok-0')).toBe(false)
    expect(homeLoginUnconfirmed(e, 'tok-1')).toBe(true)
    expect(homeLoginUnconfirmed(e, '')).toBe(true)
  })

  it('a later whoami that fails forgets an earlier "login"', async () => {
    const d = B()
    const w = makeWindow('w1', [hostFor(B_BASE)])
    expect(homeLoginUnconfirmed(await w.pool.check('b.k2.dev'), 'tok-0')).toBe(false)
    d.whoamiFault = 503
    expect(homeLoginUnconfirmed(await w.pool.check('b.k2.dev'), 'tok-0')).toBe(true)
  })
})

describe('pool state transitions', () => {
  it('ok → live with version, instanceId and role from that server', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    const e = await w.pool.check('b.k2.dev')
    expect(e.reach).toBe('live')
    expect(e.auth).toBe('ok')
    expect(e.role).toBe('member')
    expect(e.boot?.version).toBe('0.41.6')
    expect(e.boot?.instanceId).toBe(`inst-${B_BASE}`)
    expect(e.presence).toEqual([])
    expect(e.hostId).toBe('id-b.k2.dev')
  })

  it('Home 0.43.2 (Z23): reads agentActivity and activeProjectIds from the summary, and drops them with presence', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE)])
    B().summaryExtra = {
      agentActivity: [
        { workspaceId: 'pb', status: 'working' },
        { workspaceId: 'pz', status: 'permission' },
        { workspaceId: 'px', status: 'idle' },
        { status: 'working' },
        'junk',
      ],
      activeProjectIds: ['pb', 7],
    }
    const b = await w.pool.check('b.k2.dev')
    expect(b.activity).toEqual([
      { workspaceId: 'pb', status: 'working' },
      { workspaceId: 'pz', status: 'permission' },
    ])
    expect(b.activeProjectIds).toEqual(['pb'])
    // A server before 0.43.2 sends neither.
    const c = await w.pool.check('c.k2.dev')
    expect(c.presence).toEqual([])
    expect(c.activity).toBe(null)
    expect(c.activeProjectIds).toBe(null)
    // B refuses the login: presence and the activity go together.
    B().tokens.clear()
    const gone = await w.pool.check('b.k2.dev')
    expect(gone.auth).not.toBe('ok')
    expect(gone.presence).toBe(null)
    expect(gone.activity).toBe(null)
    expect(gone.activeProjectIds).toBe(null)
  })

  it('the boot-status features list reaches noteVersion; an older daemon with none notes []', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE)])
    daemons.get(B_BASE)!.features = ['spawn-attach-only', 7 as unknown as string]
    const b = await w.pool.check('b.k2.dev')
    expect(b.boot?.features).toEqual(['spawn-attach-only'])
    const c = await w.pool.check('c.k2.dev')
    expect(c.boot?.features).toEqual([])
    expect(noted).toEqual([
      { hostKey: 'b.k2.dev', version: '0.41.6', features: ['spawn-attach-only'] },
      { hostKey: 'c.k2.dev', version: '0.41.6', features: [] },
    ])
  })

  it('not ready → starting; unreachable → offline with the 5 s / 15 s / 30 s probe backoff', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().phase = 'migrating'
    expect((await w.pool.check('b.k2.dev')).reach).toBe('starting')
    B().up = false
    const delays: number[] = []
    for (let i = 0; i < 4; i++) delays.push(nextCheckDelayMs(await w.pool.check('b.k2.dev')))
    expect(delays).toEqual([5_000, 15_000, 30_000, 30_000])
    B().up = true
    B().phase = 'ready'
    const back = await w.pool.check('b.k2.dev')
    expect(back.reach).toBe('live')
    expect(back.offlineStreak).toBe(0)
    expect(nextCheckDelayMs(back)).toBe(30_000)
  })

  it('MS52 o: a new instanceId fires only that server’s restart listeners', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE)])
    const heard: string[] = []
    w.pool.onRestart((key, prev, next) => heard.push(`${key}:${prev}->${next}`))
    await w.pool.check('b.k2.dev')
    await w.pool.check('c.k2.dev')
    B().instanceId = 'inst-b-2'
    await w.pool.check('b.k2.dev')
    await w.pool.check('c.k2.dev')
    expect(heard).toEqual([`b.k2.dev:inst-${B_BASE}->inst-b-2`])
  })

  it('app start: a boot-only check in flight (voice) does not answer the full check (Home) — a saved login reads ok', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE)])
    // Voice's discovery sweep and Home's first poll start in the same commit.
    const voiceB = w.pool.check('b.k2.dev', { bootOnly: true })
    const voiceC = w.pool.check('c.k2.dev', { bootOnly: true })
    const homeB = w.pool.check('b.k2.dev')
    const homeC = w.pool.check('c.k2.dev')
    const [vb, vc, hb, hc] = await Promise.all([voiceB, voiceC, homeB, homeC])
    expect(vb.reach).toBe('live')
    expect(vc.reach).toBe('live')
    expect(hb.auth).toBe('ok')
    expect(hb.role).toBe('member')
    expect(hc.auth).toBe('ok')
    expect(entryOf(w, 'b.k2.dev').auth).toBe('ok')
    expect(entryOf(w, 'c.k2.dev').auth).toBe('ok')
    // The saved token was enough: no login POST.
    expect(B().loginPosts).toBe(0)
  })

  it('a full check in flight answers a boot-only one (no second request)', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    const full = w.pool.check('b.k2.dev')
    const bootOnly = w.pool.check('b.k2.dev', { bootOnly: true })
    expect(bootOnly).toBe(full)
    expect((await bootOnly).auth).toBe('ok')
    expect(B().bootUrls).toHaveLength(1)
  })

  it('a full check begun with no token does not answer one asked after the token arrived', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE, { token: '' }), hostFor(C_BASE)])
    const before = w.pool.check('b.k2.dev')
    // Another window's login lands here (or the keychain answers).
    w.hosts = w.hosts.map((h) => ({ ...h, token: 'tok-0' }))
    const after = w.pool.check('b.k2.dev')
    await before
    const e = await after
    expect(e.auth).toBe('ok')
    expect(entryOf(w, 'b.k2.dev').auth).toBe('ok')
    expect(B().loginPosts).toBe(0)
  })

  it('app start: no check reads a saved login before the keychain tokens are in memory', async () => {
    let loaded!: () => void
    const ready = new Promise<void>((resolve) => {
      loaded = resolve
    })
    // Boot: the address book is loaded, the keychain hasn't answered yet.
    const w = makeWindow('w1', [hostFor(B_BASE, { token: '' })], { loginsReady: () => ready })
    passwords.set('id-b.k2.dev', 'pw')
    const home = w.pool.check('b.k2.dev')
    await Promise.resolve()
    // hydrateFromDisk lands the remembered token.
    w.hosts = w.hosts.map((h) => ({ ...h, token: 'tok-0' }))
    loaded()
    const e = await home
    expect(e.auth).toBe('ok')
    // The remembered token was enough: no password login at boot.
    expect(B().loginPosts).toBe(0)
  })

  it('a saved login nobody has read yet never reads Sign in: a boot-only check says Signing in', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE, { token: '', remember: false })])
    expect((await w.pool.check('b.k2.dev', { bootOnly: true })).auth).toBe('signing-in')
    // No login held or remembered: that one is Sign in.
    expect((await w.pool.check('c.k2.dev', { bootOnly: true })).auth).toBe('signin-required')
    // A login the server refused stays Sign in through later boot-only checks.
    B().tokens.clear()
    expect((await w.pool.check('b.k2.dev')).auth).toBe('signin-required')
    expect((await w.pool.check('b.k2.dev', { bootOnly: true })).auth).toBe('signin-required')
  })

  it('switching the window away from this computer: its row is signed in at once, never Sign in', async () => {
    const LOCAL_BASE = 'https://local.test'
    daemons.set(LOCAL_BASE, daemon(LOCAL_BASE))
    const w = makeWindow('w1', [hostFor(B_BASE)], { localBase: LOCAL_BASE })
    // The window is on this computer: Home (and voice) read only its boot status.
    expect((await w.pool.check('local', { bootOnly: true })).auth).toBe('signing-in')
    // A boot-only check is still in flight when the window switches to B and
    // Home asks for this computer's full check.
    const stillBootOnly = w.pool.check('local', { bootOnly: true })
    w.primaryKey = 'b.k2.dev'
    const full = w.pool.check('local')
    expect((await stillBootOnly).auth).not.toBe('signin-required')
    const e = await full
    expect(e.auth).toBe('ok')
    expect(e.role).toBe('member')
  })

  it('no login and no remembered password → signin-required, and no login POST', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE, { token: '' })])
    const e = await w.pool.check('b.k2.dev')
    expect(e.reach).toBe('live')
    expect(e.auth).toBe('signin-required')
    expect(B().loginPosts).toBe(0)
  })

  it('a temporary password → rotate-required, never an overlay', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().mustChange = true
    const e = await w.pool.check('b.k2.dev')
    expect(e.auth).toBe('rotate-required')
    expect(e.authNote).toBe('B needs a new password.')
    expect(w.overlays).toBe(0)
  })

  it('MS61: the key resolving to another saved entry resets role and auth', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    await w.pool.check('b.k2.dev')
    expect(entryOf(w, 'b.k2.dev').role).toBe('member')
    // Removed and re-added: same address, a new client id, no login yet.
    w.hosts = [hostFor(B_BASE, { id: 'id-b-readded', token: '' })]
    const e = await w.pool.check('b.k2.dev')
    expect(e.hostId).toBe('id-b-readded')
    expect(e.role).toBeNull()
    expect(e.auth).toBe('signin-required')
  })
})

// PRD boot-status-ghost (0.46.3, R4): the pool sends each remote its own
// token, and a stranger's view never wipes what a full body taught (B3).
describe('boot-status views (R4)', () => {
  it("a signed-in remote's boot-status carries its token; a signed-out one does not", async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE, { token: '' })])
    await w.pool.check('b.k2.dev')
    await w.pool.check('c.k2.dev')
    expect(B().bootUrls).toEqual([`${B_BASE}/boot-status?token=tok-0`])
    expect(daemons.get(C_BASE)!.bootUrls).toEqual([`${C_BASE}/boot-status`])
  })

  it('ghost host: the token earns the full body; a later public body keeps version + features and never notes null', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().ghost = true
    B().features = ['thread-delta-v1', 'boot-status-views-v1']
    const first = await w.pool.check('b.k2.dev')
    expect(first.boot?.view).toBe('full')
    expect(first.boot?.version).toBe('0.41.6')
    expect(first.boot?.features).toEqual(['thread-delta-v1', 'boot-status-views-v1'])
    expect(noted).toEqual([{ hostKey: 'b.k2.dev', version: '0.41.6', features: ['thread-delta-v1', 'boot-status-views-v1'] }])

    // The session dies (no remembered password): the poll now gets the public view.
    B().tokens.clear()
    B().instanceId = 'inst-b-restarted'
    const second = await w.pool.check('b.k2.dev')
    expect(second.reach).toBe('live')
    expect(second.boot?.view).toBe('public')
    expect(second.boot?.instanceId).toBe('inst-b-restarted')
    expect(second.boot?.version).toBe('0.41.6')
    expect(second.boot?.features).toEqual(['thread-delta-v1', 'boot-status-views-v1'])
    expect(noted).toHaveLength(1)
    expect(homeRoomVerdict(second.boot)).toBe(homeRoomVerdict(first.boot))
    expect(homeRoomVerdict(second.boot)).toBe('view-only')
  })

  it('a ghost host we never signed in to reads "unknown" (sign in), not "an older K2"', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE, { token: '' })])
    B().ghost = true
    const e = await w.pool.check('b.k2.dev')
    expect(e.boot?.view).toBe('public')
    expect(e.boot?.version).toBeNull()
    expect(e.auth).toBe('signin-required')
    expect(homeRoomVerdict(e.boot)).toBe('unknown')
    expect(noted).toEqual([])
    // An older daemon without a version is still "switch".
    expect(homeRoomVerdict({ ...e.boot!, view: null })).toBe('switch')
  })
})

describe('automatic login (MS28, MS31, MS36)', () => {
  it('an expired token with a remembered password signs in once and stays ok', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().tokens.clear() // the session expired on B
    const e = await w.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
    expect(e.auth).toBe('ok')
    expect(e.role).toBe('member')
    expect(w.hosts[0]!.token).toBe('tok-1')
    expect(keychain.get('id-b.k2.dev')).toBe('tok-1')
  })

  it('MS52 n: 3 windows × 3 rooms after token expiry → exactly 1 login POST, every window gets the token', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const ws = [makeWindow('w1', [hostFor(B_BASE)]), makeWindow('w2', [hostFor(B_BASE)]), makeWindow('w3', [hostFor(B_BASE)])]
    B().tokens.clear()
    const outcomes = await Promise.all(ws.flatMap((w) => [w.pool.revive('b.k2.dev'), w.pool.revive('b.k2.dev'), w.pool.revive('b.k2.dev')]))
    expect(B().loginPosts).toBe(1)
    expect(outcomes.filter((o) => o === 'revived')).toHaveLength(3) // one window's three rooms share its one revive
    expect(outcomes.filter((o) => o === 'waiting')).toHaveLength(6)
    for (const w of ws) {
      expect([w.id, w.hosts[0]!.token]).toEqual([w.id, 'tok-1'])
      expect([w.id, entryOf(w, 'b.k2.dev').auth]).toEqual([w.id, 'ok'])
    }
    // Later checks in every window find the login alive: still one POST.
    for (const w of ws) await w.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
  })

  it('a refused remembered password is never tried again automatically, in any window', async () => {
    passwords.set('id-b.k2.dev', 'wrong')
    const w1 = makeWindow('w1', [hostFor(B_BASE)])
    const w2 = makeWindow('w2', [hostFor(B_BASE)])
    B().tokens.clear()
    expect(await w1.pool.revive('b.k2.dev')).toBe('signin-required')
    expect(B().loginPosts).toBe(1)
    now += 10 * 60_000 // past every budget window
    expect(await w2.pool.revive('b.k2.dev')).toBe('signin-required')
    await w1.pool.check('b.k2.dev')
    await w2.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
    expect(entryOf(w2, 'b.k2.dev').authNote).toBe('B refused the saved password. Sign in again.')
  })

  it('MS36: background failures never delete the keychain token or the password', async () => {
    passwords.set('id-b.k2.dev', 'wrong')
    keychain.set('id-b.k2.dev', 'tok-0')
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().tokens.clear()
    await w.pool.check('b.k2.dev')
    expect(entryOf(w, 'b.k2.dev').auth).toBe('signin-required')
    expect(keychain.get('id-b.k2.dev')).toBe('tok-0')
    expect(passwords.get('id-b.k2.dev')).toBe('wrong')
    expect(w.hosts[0]!.token).toBe('') // dropped in memory only
  })

  it('a 429 stops automatic logins: the throttle copy through Retry-After, and no try after it', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w = makeWindow('w1', [hostFor(B_BASE)])
    B().tokens.clear()
    B().nextLoginStatus = 429
    expect(await w.pool.revive('b.k2.dev')).toBe('signin-required')
    expect(entryOf(w, 'b.k2.dev').authNote).toBe('Too many sign-ins from this network. Try again in 2 min.')
    B().nextLoginStatus = null
    now += 60_000
    await w.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
    // Still held: the row keeps saying how long.
    expect(entryOf(w, 'b.k2.dev').authNote).toBe('Too many sign-ins from this network. Try again in 1 min.')
    // Past Retry-After and the per-server budget: still no automatic try
    // (every try counts toward the lockout); the person signs in.
    now += 6 * 60_000
    await w.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
    expect(entryOf(w, 'b.k2.dev').auth).toBe('signin-required')
    expect(entryOf(w, 'b.k2.dev').authNote).toBe('Couldn’t sign in to B with the saved password. Sign in again.')
  })

  it('MS31: at most 1 automatic login per server and 3 across servers per 5 min', async () => {
    const bases = ['https://d1.k2.dev', 'https://d2.k2.dev', 'https://d3.k2.dev', 'https://d4.k2.dev']
    for (const b of bases) daemons.set(b, daemon(b))
    const hosts = bases.map((b) => hostFor(b, { token: '' }))
    for (const h of hosts) passwords.set(h.id, 'wrong-then-right')
    for (const b of bases) (daemons.get(b) as FakeDaemon).password = 'wrong-then-right'
    const w = makeWindow('w1', hosts)
    for (const b of bases) {
      const key = new URL(b).hostname
      await w.pool.check(key)
    }
    const posts = bases.map((b) => (daemons.get(b) as FakeDaemon).loginPosts)
    expect(posts).toEqual([1, 1, 1, 0])
    expect(entryOf(w, 'd4.k2.dev').auth).toBe('signin-required')
    // A second check of a server inside the window never posts again.
    w.hosts = w.hosts.map((h) => (h.hostname === 'd1.k2.dev' ? { ...h, token: '' } : h))
    await w.pool.check('d1.k2.dev')
    expect((daemons.get('https://d1.k2.dev') as FakeDaemon).loginPosts).toBe(1)
  })
})

describe('kick (MS37, MS52 m, MS71)', () => {
  it('a 4001 close marks kicked in every window and no login is posted afterwards', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w1 = makeWindow('w1', [hostFor(B_BASE)])
    const w2 = makeWindow('w2', [hostFor(B_BASE)])
    w1.pool.noteSocketClose('b.k2.dev', 4001)
    B().tokens.clear()
    expect(entryOf(w1, 'b.k2.dev').auth).toBe('kicked')
    expect(entryOf(w1, 'b.k2.dev').authNote).toBe('Removed from B. Sign in again.')
    expect(await w2.pool.revive('b.k2.dev')).toBe('kicked')
    now += 30 * 60_000
    await w1.pool.check('b.k2.dev')
    await w2.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(0)
    expect(entryOf(w2, 'b.k2.dev').auth).toBe('kicked')
  })

  it('an older daemon (no close code) is inferred: a close in the last 5 s plus a refused whoami', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w = makeWindow('w1', [hostFor(B_BASE)])
    w.pool.noteSocketClose('b.k2.dev', 1005)
    B().tokens.clear()
    expect(await w.pool.revive('b.k2.dev')).toBe('kicked')
    expect(B().loginPosts).toBe(0)
  })

  it('a 4003 session-revoked close is not a kick: the remembered password signs in', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w = makeWindow('w1', [hostFor(B_BASE)])
    w.pool.noteSocketClose('b.k2.dev', 4003)
    w.pool.noteSocketClose('b.k2.dev', 1005)
    B().tokens.clear()
    expect(await w.pool.revive('b.k2.dev')).toBe('revived')
    expect(B().loginPosts).toBe(1)
  })

  it('a click-in (any login landing) clears the kick for every window', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w1 = makeWindow('w1', [hostFor(B_BASE)])
    const w2 = makeWindow('w2', [hostFor(B_BASE)])
    w1.pool.noteSocketClose('b.k2.dev', 4001)
    // The user signs in by hand in window 2 (RemoteSignIn → loginToHost).
    const landed: LoginLanded = { host: { ...w2.hosts[0]!, token: 'tok-click' }, token: 'tok-click', mustChangePassword: false }
    B().tokens.add('tok-click')
    keychain.set('id-b.k2.dev', 'tok-click')
    w2.hosts = w2.hosts.map((h) => ({ ...h, token: 'tok-click' }))
    w2.sync.loginLanded(landed)
    await Promise.resolve()
    await new Promise((r) => setTimeout(r, 0))
    expect(w1.hosts[0]!.token).toBe('tok-click')
    expect(entryOf(w1, 'b.k2.dev').auth).toBe('ok')
    expect((await w1.pool.check('b.k2.dev')).auth).toBe('ok')
    expect(B().loginPosts).toBe(0)
  })
})

describe('cross-window login broadcast (MS28, MS62)', () => {
  it('one window’s login reaches the others through the keychain, with no login POST of their own', async () => {
    passwords.set('id-b.k2.dev', 'pw')
    const w1 = makeWindow('w1', [hostFor(B_BASE, { token: '' })])
    // Window 2 saved the same server under its own id (map by host key).
    const w2 = makeWindow('w2', [hostFor(B_BASE, { token: '' })])
    const seen: HostSessionEvent[] = []
    const realApply = w2.sync.apply
    w2.sync.apply = async (e) => {
      seen.push(e)
      await realApply(e)
    }
    await w1.pool.check('b.k2.dev')
    expect(B().loginPosts).toBe(1)
    expect(seen).toEqual([{ hostKey: 'b.k2.dev', hostId: 'id-b.k2.dev', kind: 'signed-in', from: 'w1' }])
    expect(w2.hosts[0]!.token).toBe('tok-1')
    expect((await w2.pool.check('b.k2.dev')).auth).toBe('ok')
    expect(B().loginPosts).toBe(1)
  })

  it('a server without “remember” has no keychain token: the others keep Sign in and post nothing', async () => {
    const w1 = makeWindow('w1', [hostFor(B_BASE, { token: '', remember: false })])
    const w2 = makeWindow('w2', [hostFor(B_BASE, { token: '', remember: false })])
    // Window 1 signs in by click (no remembered password). loginToHost
    // writes the keychain even without "remember"; the other windows still
    // must not pick it up (MS28).
    const d = B()
    d.minted += 1
    const res = `tok-${d.minted}`
    d.tokens.add(res)
    keychain.set('id-b.k2.dev', res)
    w1.hosts = w1.hosts.map((h) => ({ ...h, token: res }))
    w1.sync.loginLanded({ host: w1.hosts[0]!, token: res, mustChangePassword: false })
    await new Promise((r) => setTimeout(r, 0))
    expect(res).toBe('tok-1')
    expect(w2.hosts[0]!.token).toBe('')
    expect((await w2.pool.check('b.k2.dev')).auth).toBe('signin-required')
    expect(B().loginPosts).toBe(0)
  })

  it('signing out in one window drops the others’ in-memory token (not the window on that server)', async () => {
    const w1 = makeWindow('w1', [hostFor(B_BASE)])
    const w2 = makeWindow('w2', [hostFor(B_BASE)])
    const w3 = makeWindow('w3', [hostFor(B_BASE)])
    w3.primaryKey = 'b.k2.dev'
    w1.sync.signedOut(w1.hosts[0]!)
    await new Promise((r) => setTimeout(r, 0))
    expect(w2.hosts[0]!.token).toBe('')
    expect(entryOf(w2, 'b.k2.dev').auth).toBe('signin-required')
    expect(w3.hosts[0]!.token).toBe('tok-0')
  })
})

describe('same server at two addresses (MS81, answer Q2(a))', () => {
  it('a later key with the same instanceId gets a note naming the earlier one', () => {
    const boot = (id: string): Pick<HostEntry, 'boot'> => ({
      boot: { phase: 'ready', ready: true, version: '0.41.6', protocol: 1, instanceId: id, features: [], at: 1 },
    })
    const pairs = sameServerPairs(['local', 'rosita.k2.dev', 'b.k2.dev', '192.168.1.20:38471'], {
      local: boot('i-1'),
      'rosita.k2.dev': boot('i-1'),
      'b.k2.dev': boot('i-2'),
      '192.168.1.20:38471': boot('i-1'),
    })
    expect(pairs).toEqual({ 'rosita.k2.dev': 'local', '192.168.1.20:38471': 'local' })
    expect(sameServerPairs(['a', 'b'], { a: boot('x'), b: { boot: null } })).toEqual({})
  })

  it('the pool keeps each address as its own entry', async () => {
    const w = makeWindow('w1', [hostFor(B_BASE), hostFor(C_BASE)])
    daemons.get(C_BASE)!.instanceId = B().instanceId
    await w.pool.check('b.k2.dev')
    await w.pool.check('c.k2.dev')
    expect(entryOf(w, 'b.k2.dev').boot?.instanceId).toBe(entryOf(w, 'c.k2.dev').boot?.instanceId)
    expect(sameServerPairs(['b.k2.dev', 'c.k2.dev'], w.pool.store.getState().entries)).toEqual({ 'c.k2.dev': 'b.k2.dev' })
  })
})
