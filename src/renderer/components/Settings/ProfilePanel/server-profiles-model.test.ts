// @vitest-environment jsdom
//
// Server Profiles' model: which servers are listed, what each read means,
// what differs from home, and what a sync sends. A sync writes only your
// name, picture and colour, to one server, with that server's own login as
// a person: never the owner key, never someone else's record.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const net = vi.hoisted(() => ({
  who: {} as Record<string, unknown>,
  whoError: null as Error | null,
  gets: [] as Array<{ hostKey: string; route: string }>,
  posts: [] as Array<{ hostKey: string; route: string; body: Record<string, unknown> }>,
  postError: {} as Record<string, Error>,
  /** Find each write's server and login as the request layer does (the
   *  scope's own creds), not by the scope's name. */
  viaCreds: false,
  /** Runs once after whoami answers, or after the first write lands. */
  afterWho: null as null | (() => void),
  afterPost: null as null | (() => void),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string) => {
    net.gets.push({ hostKey: scope.hostKey, route })
    if (route === 'auth/whoami') {
      if (net.whoError) throw net.whoError
      const who = net.who
      const after = net.afterWho
      net.afterWho = null
      after?.()
      return who
    }
    return {}
  }),
  daemonCliPost: vi.fn(async (scope: { hostKey: string; creds: () => Promise<{ host: string; token: string }> }, route: string, body: Record<string, unknown>) => {
    const hostKey = net.viaCreds ? (await scope.creds()).host : scope.hostKey
    net.posts.push({ hostKey, route, body })
    const after = net.afterPost
    net.afterPost = null
    after?.()
    if (net.postError[route]) throw net.postError[route]
    if (route === 'people/picture') return { person: 'sam', imageHash: 'h-new', imageUrl: body.image }
    if (route === 'people/picture/clear') return { person: 'sam', imageHash: null, imageUrl: null }
    return { person: 'sam' }
  }),
}))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { homeOf } from './home-server'
import { __resetWindowPinForTests } from './window-pin'
import {
  SKIP_OWNER,
  WINDOW_MOVED,
  homeValueProblem,
  mayWriteAs,
  outcomeLine,
  profileDiffs,
  profileServers,
  readServerProfile,
  stateForError,
  syncToServer,
  syncWrites,
  type HomeProfile,
  type ProfileField,
  type ProfileServer,
  type ProfileValues,
} from './server-profiles-model'

const scope = (hostKey: string): ServerScope => ({ id: `host:${hostKey}`, hostKey }) as unknown as ServerScope
const beta: ProfileServer = { key: 'h-beta', hostKey: 'beta.example.com', name: 'beta', scope: scope('beta.example.com'), isWindow: false, host: null, local: false }
const local: ProfileServer = { key: 'local', hostKey: 'local', name: 'This computer', scope: scope('local'), isWindow: false, host: null, local: true }
/** An old saved server added with its key: no login (no username). */
const keyOnly: ProfileServer = {
  key: 'h-old',
  hostKey: 'old.example.com',
  name: 'old',
  scope: scope('old.example.com'),
  isWindow: false,
  host: { id: 'h-old', label: 'old', hostname: 'old.example.com', port: 443, secure: true, token: 'owner-key', remember: false, lastConnectedAt: null },
  local: false,
}
const PIC = 'data:image/jpeg;base64,/9j/AAAA'
const values = (o: Partial<ProfileValues> = {}): ProfileValues => ({ firstName: 'Sam', lastName: 'Lee', color: '#2563eb', pictureHash: 'h1', ...o })
const homeProfile = (o: Partial<HomeProfile> = {}): HomeProfile => ({ values: values(), picture: PIC, ...o })

/** Keys a sync body may carry, per route. */
const ALLOWED: Record<string, string[]> = {
  'people/name': ['firstName', 'lastName'],
  'people/color': ['color'],
  'people/picture': ['image'],
  'people/picture/clear': [],
}

beforeEach(() => {
  net.who = { owner: false, username: 'sam', role: 'member' }
  net.whoError = null
  net.gets = []
  net.posts = []
  net.postError = {}
  net.viaCreds = false
  net.afterWho = null
  net.afterPost = null
  __resetWindowPinForTests()
})

describe('the listed servers', () => {
  const host = (id: string, label: string): ConnectHost =>
    ({ id, label, hostname: `${id}.example.com`, port: 443, secure: true, token: 't' }) as ConnectHost
  const windowScope = scope('window')
  const forHost = (ref: 'local' | ConnectHost): ServerScope => scope(ref === 'local' ? 'local' : ref.hostname)

  it('the desktop lists this computer, then saved servers; the window’s own uses the window’s scope', () => {
    const alpha = host('alpha', 'alpha')
    const rows = profileServers([host('beta', 'beta'), alpha], alpha, false, windowScope, 'alpha', forHost)
    expect(rows.map((r) => [r.key, r.hostKey, r.isWindow, r.scope.hostKey, r.local])).toEqual([
      ['local', 'local', false, 'local', true],
      ['alpha', 'alpha.example.com', true, 'window', false],
      ['beta', 'beta.example.com', false, 'beta.example.com', false],
    ])
    // On this computer's own window, its row is still its own pinned scope.
    const own = profileServers([alpha], 'local', false, windowScope, 'This computer', forHost)
    expect([own[0].isWindow, own[0].scope.hostKey, own[0].local]).toEqual([true, 'local', true])
  })

  it('guard: a saved server with the id or host key `local` is never taken for this computer, nor given its key', () => {
    const idLocal = { ...host('gamma', 'gamma'), id: 'local' } as ConnectHost
    const nameLocal = { ...host('delta', 'delta'), hostname: 'local' } as ConnectHost
    const nameLocalUpper = { ...host('eps', 'eps'), hostname: 'LOCAL' } as ConnectHost
    const saved = [idLocal, nameLocal, nameLocalUpper, host('beta', 'beta')]
    for (const web of [false, true]) {
      const rows = profileServers(saved, 'local', web, windowScope, 'x', forHost)
      // Only this computer's own row (desktop) is local, and only it is on the local scope.
      expect(rows.filter((r) => r.local).map((r) => r.key)).toEqual(web ? [] : ['local'])
      expect(rows.filter((r) => r.scope.hostKey === 'local').length).toBe(web ? 0 : 1)
      expect(rows.some((r) => r.host === idLocal || r.host === nameLocal || r.host === nameLocalUpper)).toBe(false)
      expect(rows.filter((r) => r.key === 'local').length).toBe(1)
    }
    // Neither may write with an owner key.
    for (const h of [idLocal, nameLocal]) {
      const posing: ProfileServer = { key: h.id, hostKey: 'local', name: h.label, scope: scope('local'), isWindow: false, host: h, local: false }
      expect(mayWriteAs(posing, 'owner')).toBe(false)
    }
  })

  it('the web client lists its own server first, on the window’s scope', () => {
    const rows = profileServers([host('beta', 'beta')], 'local', true, windowScope, 'team box', forHost)
    expect(rows.map((r) => [r.key, r.name, r.isWindow, r.scope.hostKey])).toEqual([
      ['local', 'team box', true, 'window'],
      ['beta', 'beta', false, 'beta.example.com'],
    ])
    // The web client's server is never "this computer".
    expect(rows.map((r) => r.local)).toEqual([false, false])
  })

  it('home defaults to this computer on the desktop and the window’s server on the web; a stale choice falls back', () => {
    const rows = profileServers([host('beta', 'beta')], 'local', false, windowScope, 'x', forHost)
    expect(homeOf(rows, null, false)?.key).toBe('local')
    expect(homeOf(rows, 'beta.example.com', false)?.key).toBe('beta')
    expect(homeOf(rows, 'gone.example.com', false)?.key).toBe('local')
    const web = profileServers([host('beta', 'beta')], host('beta', 'beta'), true, windowScope, 'x', forHost)
    expect(homeOf(web, null, true)?.key).toBe('beta')
  })
})

describe('what a read means', () => {
  it('a refused login is signed out; a refusal for the role is not; no answer is offline; a missing route is old', () => {
    expect(stateForError(new DaemonHttpError('invalid or missing token', 403, null)).kind).toBe('signed-out')
    expect(stateForError(new DaemonHttpError('expired', 401, null)).kind).toBe('signed-out')
    expect(stateForError(new DaemonHttpError('no', 403, 'role_required'))).toEqual({ kind: 'error', message: 'no' })
    expect(stateForError(new TypeError('Failed to fetch')).kind).toBe('offline')
    expect(stateForError(new DaemonHttpError('route not found', 404, null)).kind).toBe('old')
  })
})

describe('what differs from home', () => {
  it('compares names, colour and picture; blank names and colour case are the same', () => {
    expect(profileDiffs(values(), values({ firstName: ' Sam ', color: '#2563EB' }))).toEqual([])
    expect(profileDiffs(values(), values({ lastName: null, color: null, pictureHash: null }))).toEqual(['name', 'picture', 'colour'])
  })

  it('pictures with different hashes are the same when they look alike', () => {
    expect(profileDiffs(values(), values({ pictureHash: 'h2' }), true)).toEqual([])
    expect(profileDiffs(values(), values({ pictureHash: 'h2' }), false)).toEqual(['picture'])
  })
})

describe('guard: 1 — each write uses your own login on that server, never the owner key or an agent’s', () => {
  it('a remote server that answers as its owner key is skipped, with the plain reason, and nothing is written', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    const out = await syncToServer(beta, homeProfile(), ['name', 'picture', 'colour'])
    expect(out).toEqual({ kind: 'skipped', server: beta, reason: SKIP_OWNER })
    expect(net.posts).toEqual([])
  })

  it('a credential that can’t say who it is (an agent’s passport is refused whoami) writes nothing', async () => {
    net.whoError = new DaemonHttpError('invalid or missing token', 403, null)
    const out = await syncToServer(beta, homeProfile(), ['name'])
    expect(out.kind).toBe('failed')
    expect(net.posts).toEqual([])
    net.whoError = null
    net.who = { owner: false, username: null }
    expect((await syncToServer(beta, homeProfile(), ['name'])).kind).toBe('skipped')
    expect(net.posts).toEqual([])
  })
})

describe('guard: 2 and 4 — your own record only, and only name, picture and colour cross', () => {
  it('a sync writes exactly the differing fields, to that server, with no person, user or anything else in a body', async () => {
    const out = await syncToServer(beta, homeProfile(), ['name', 'picture', 'colour'])
    expect(out).toEqual({ kind: 'written', server: beta, fields: ['name', 'picture', 'colour'] })
    expect(net.posts).toEqual([
      { hostKey: 'beta.example.com', route: 'people/name', body: { firstName: 'Sam', lastName: 'Lee' } },
      { hostKey: 'beta.example.com', route: 'people/picture', body: { image: PIC } },
      { hostKey: 'beta.example.com', route: 'people/color', body: { color: '#2563eb' } },
    ])
    for (const p of net.posts) expect(Object.keys(p.body).filter((k) => !ALLOWED[p.route].includes(k))).toEqual([])
  })

  it('one field differing is one write; no picture at home removes the server’s', async () => {
    await syncToServer(beta, homeProfile({ picture: null, values: values({ pictureHash: null }) }), ['picture'])
    expect(net.posts).toEqual([{ hostKey: 'beta.example.com', route: 'people/picture/clear', body: {} }])
  })
})

describe('guard: 3 — the picture goes as bytes within the limits; the colour is checked', () => {
  it('a picture that is a URL, not bytes, is never sent', async () => {
    const out = await syncToServer(beta, homeProfile({ picture: 'https://example.com/me.jpg' }), ['picture'])
    expect(out.kind).toBe('failed')
    expect(net.posts).toEqual([])
  })

  it('a picture over 2 MB, a bad colour or a too-long name is never sent', () => {
    const big = `data:image/jpeg;base64,${'A'.repeat(3 * 1024 * 1024)}`
    expect(homeValueProblem(homeProfile({ picture: big }), ['picture'])).not.toBeNull()
    expect(homeValueProblem(homeProfile({ values: values({ color: 'red' }) }), ['colour'])).not.toBeNull()
    expect(homeValueProblem(homeProfile({ values: values({ firstName: 'x'.repeat(65) }) }), ['name'])).not.toBeNull()
    expect(homeValueProblem(homeProfile(), ['name', 'picture', 'colour'])).toBeNull()
  })
})

describe('guard: 5 — a refusal is reported for that server', () => {
  it('a refused write says why, and the other fields are still tried', async () => {
    net.postError['people/color'] = new DaemonHttpError('you can change only your own colour', 403, 'role_required')
    const out = await syncToServer(beta, homeProfile(), ['name', 'colour'])
    expect(out).toEqual({ kind: 'failed', server: beta, reason: 'you can change only your own colour', written: ['name'], unsent: ['colour'] })
    expect(net.posts.map((p) => p.route)).toEqual(['people/name', 'people/color'])
  })

  it('a partial sync names what landed and what didn’t', async () => {
    net.postError['people/picture'] = new DaemonHttpError('too big', 413, null)
    const out = await syncToServer(beta, homeProfile(), ['name', 'picture', 'colour'])
    expect(outcomeLine(out)).toBe('Name and colour synced to beta; picture couldn’t be sent: too big')
    // Nothing landed: the plain line.
    net.postError = { 'people/name': new DaemonHttpError('no', 403, 'role_required') }
    expect(outcomeLine(await syncToServer(beta, homeProfile(), ['name']))).toBe('Couldn’t sync to beta: no')
  })
})

describe('guard: local exception — this computer’s own owner key, own record, three fields only', () => {
  it('(1) the local write uses the local key (this computer’s own scope), and no body has a person or user field', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    const out = await syncToServer(local, homeProfile(), ['name', 'picture', 'colour'])
    expect(out).toEqual({ kind: 'written', server: local, fields: ['name', 'picture', 'colour'] })
    expect(net.posts.map((p) => [p.hostKey, p.route])).toEqual([
      ['local', 'people/name'],
      ['local', 'people/picture'],
      ['local', 'people/color'],
    ])
    for (const p of net.posts) {
      expect(p.body).not.toHaveProperty('person')
      expect(p.body).not.toHaveProperty('user')
      expect(Object.keys(p.body).filter((k) => !ALLOWED[p.route].includes(k))).toEqual([])
    }
  })

  it('(2) a key-only server other than the window’s own gets zero requests (the window’s own is edited in place, as before)', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    const out = await syncToServer(keyOnly, homeProfile(), ['name', 'picture', 'colour'])
    expect(out).toEqual({ kind: 'skipped', server: keyOnly, reason: SKIP_OWNER })
    expect(net.gets.filter((g) => g.hostKey === 'old.example.com')).toEqual([])
    expect(net.posts.filter((p) => p.hostKey === 'old.example.com')).toEqual([])
    // Its row is never read either.
    expect(await readServerProfile(keyOnly)).toEqual({ kind: 'skipped', reason: SKIP_OWNER })
    expect(net.gets).toEqual([])
    // A remote row already read as the owner key: skipped with no request.
    const known = { kind: 'ok', credential: 'owner', username: null, role: 'owner', pictureLogin: 'owner', values: values(), soc2: false } as const
    expect((await syncToServer(beta, homeProfile(), ['name'], known)).kind).toBe('skipped')
    expect(net.gets).toEqual([])
    expect(net.posts).toEqual([])
  })

  it('(2) the window’s own server saved with only its key is read in place with the window’s login, as its profile page always was, and never synced to with that key', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    const own: ProfileServer = { ...keyOnly, isWindow: true }
    const read = await readServerProfile(own)
    expect(read).toMatchObject({ kind: 'ok', credential: 'owner' })
    expect(net.gets.map((g) => g.route)).toContain('people/name')
    net.gets = []
    expect((await syncToServer(own, homeProfile(), ['name'])).kind).toBe('skipped')
    expect(net.posts).toEqual([])
  })

  it('(2) a remote server that answers whoami as its owner key is read no further: only whoami is asked', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    expect(await readServerProfile(beta)).toEqual({ kind: 'skipped', reason: SKIP_OWNER })
    expect(net.gets.map((g) => [g.hostKey, g.route])).toEqual([['beta.example.com', 'auth/whoami']])
    expect(net.posts).toEqual([])
  })

  it('(2) the owner key is never accepted on a remote server, even when only whoami says so', async () => {
    net.who = { owner: true, username: null, role: 'owner' }
    expect(mayWriteAs(beta, 'owner')).toBe(false)
    expect(mayWriteAs(keyOnly, 'owner')).toBe(false)
    expect(mayWriteAs(local, 'owner')).toBe(true)
    expect((await syncToServer(beta, homeProfile(), ['name'])).kind).toBe('skipped')
    expect(net.posts).toEqual([])
  })

  it('(3) the body builder never builds a person or user field, whatever home carries', () => {
    // Home with extra fields on it (as if another server's record had leaked in).
    const leaky = {
      values: { ...values(), person: 'bob', user: 'bob', username: 'bob', email: 'b@example.com' },
      picture: PIC,
      person: 'bob',
      user: 'bob',
    } as unknown as HomeProfile
    const fieldSets: ProfileField[][] = [['name'], ['picture'], ['colour'], ['name', 'picture', 'colour']]
    for (const fields of fieldSets) {
      for (const home of [leaky, homeProfile(), homeProfile({ picture: null })]) {
        for (const w of syncWrites(home, fields)) {
          expect(Object.keys(w.body).filter((k) => !ALLOWED[w.route].includes(k))).toEqual([])
          expect(w.body).not.toHaveProperty('person')
          expect(w.body).not.toHaveProperty('user')
        }
      }
    }
    expect(syncWrites(leaky, ['name', 'picture', 'colour']).map((w) => w.body)).toEqual([
      { firstName: 'Sam', lastName: 'Lee' },
      { image: PIC },
      { color: '#2563eb' },
    ])
  })
})


describe('guard: a sync to the window’s own server never lands on the server the window switches to', () => {
  // The window on alpha, with your login; beta saved with its owner key.
  const alpha = { id: 'h-alpha', label: 'alpha', hostname: 'alpha.example.com', port: 443, secure: true, token: 'alpha-login', username: 'sam', remember: false, lastConnectedAt: null } as ConnectHost
  const beta = { id: 'h-beta', label: 'beta', hostname: 'beta.example.com', port: 443, secure: true, token: 'beta-owner-key', remember: false, lastConnectedAt: null } as ConnectHost
  const windowRow = (): ProfileServer => {
    useConnectHostStore.setState({ hosts: [alpha, beta], activeHost: alpha })
    const row = profileServers([alpha, beta], alpha, false, primaryScope(), 'alpha').find((r) => r.isWindow)
    if (!row) throw new Error('no window row')
    return row
  }
  const switchToBeta = (): void => useConnectHostStore.setState({ activeHost: beta })

  it('the window switches between whoami and the second write: zero writes reach the new server, and the row says why', async () => {
    net.viaCreds = true
    const row = windowRow()
    net.afterPost = switchToBeta
    const out = await syncToServer(row, homeProfile(), ['name', 'picture', 'colour'])
    expect(net.posts.filter((p) => p.hostKey === 'beta.example.com')).toEqual([])
    expect(net.posts.map((p) => [p.hostKey, p.route])).toEqual([['alpha.example.com', 'people/name']])
    expect(out.kind).toBe('failed')
    expect(out.kind === 'failed' && out.reason).toContain(WINDOW_MOVED)
    expect(outcomeLine(out)).toBe(`Name synced to alpha; picture and colour couldn’t be sent: ${WINDOW_MOVED}`)
  })

  it('the window switches during whoami: nothing is written anywhere', async () => {
    net.viaCreds = true
    const row = windowRow()
    net.afterWho = switchToBeta
    const out = await syncToServer(row, homeProfile(), ['name', 'picture', 'colour'])
    expect(net.posts).toEqual([])
    expect(out).toMatchObject({ kind: 'failed', reason: WINDOW_MOVED })
  })

  it('the window’s row is pinned when the list is built: after a switch, a request on it never gets the new server or its key', async () => {
    const row = windowRow()
    expect(row.scope.hostKey).toBe('alpha.example.com')
    expect((await row.scope.creds()).token).toBe('alpha-login')
    switchToBeta()
    await expect(row.scope.creds()).rejects.toMatchObject({ name: 'HostSwitchedError' })
    expect(row.scope.hostKey).toBe('alpha.example.com')
    expect(row.scope.isWindowHost()).toBe(false)
  })

  it('a scope that follows the window: the sync notes its connection before whoami and sends nothing once it changes', async () => {
    const follows = { id: 'primary', hostKey: 'alpha.example.com', connectionKey: 'h-alpha:alpha.example.com:443' } as { connectionKey: string } & Record<string, unknown>
    const row: ProfileServer = { key: 'h-alpha', hostKey: 'alpha.example.com', name: 'alpha', scope: follows as unknown as ServerScope, isWindow: true, host: alpha, local: false }
    net.afterWho = () => {
      follows.connectionKey = 'h-beta:beta.example.com:443'
    }
    const out = await syncToServer(row, homeProfile(), ['name', 'colour'])
    expect(net.posts).toEqual([])
    expect(out).toMatchObject({ kind: 'failed', reason: WINDOW_MOVED })
  })
})
