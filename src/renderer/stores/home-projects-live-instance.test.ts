// Home Projects across servers, the real wiring (H4/H5): every request from
// an added project's address goes through THAT server's Home project scope.
// A server saved with only its key (or a username over the owner key) is
// never asked; a chat post and a mark read go to that server only, with its
// own token; a settings route is refused before any request (T11).

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const h = vi.hoisted(() => ({
  checks: [] as string[],
  ownerKeys: new Set<string>(),
  /** Servers whose whoami answers nothing usable (fails, no owner field). */
  unknown: new Set<string>(),
  entries: {} as Record<string, { ownerKey: boolean | null; ownerKeyToken: string; role: string }>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/host-pool-instance', () => ({
  hostPool: {
    check: vi.fn(async (k: string) => {
      h.checks.push(k)
      const { useConnectHostStore } = await import('@/stores/connect-host')
      const { savedHostForKey } = await import('@/lib/home-address')
      const { tokenFingerprint } = await import('@/lib/token-fingerprint')
      const token = savedHostForKey(useConnectHostStore.getState().hosts, k)?.token ?? ''
      const ownerKey = h.unknown.has(k) ? null : h.ownerKeys.has(k)
      h.entries[k] = { ownerKey, ownerKeyToken: tokenFingerprint(token), role: ownerKey ? 'owner' : 'member' }
      return { reach: 'live', auth: 'ok', authNote: null, boot: { view: 'full', instanceId: 'i' }, ...h.entries[k] }
    }),
    // What the pool's own whoami read said (only after a check).
    entry: (k: string) => h.entries[k],
  },
}))

import {
  addedProjectHosts,
  homeProjectScopeFor,
  homeProjectsServerKey,
  onHomeServer,
  pickerServers,
  prepareProjectServer,
  projectServersSignature,
  sameServer,
} from './home-projects-live-instance'
import { useHomeServerStore } from '@/components/Settings/ProfilePanel/home-server'
import { useHomeProjectsStore } from '@/stores/home-projects'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import {
  HomeKeyOnlyError,
  HomeWriteRefusedError,
  noteServerVersion,
  scopeForHost,
  scopeMayWrite,
  setOwnerKeyProbe,
  __resetServerScopesForTests,
} from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'
import { homeLoginUnconfirmed } from '@/lib/host-pool'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { fetchProjectGroups, fetchProjectGroupShow } from '@/components/Projects/projects-api'
import { markReadOnServer } from '@/stores/unread'
import { noteServerId } from '@/lib/server-ids'

const KEY_ONLY: ConnectHost = {
  id: 'k',
  label: 'Legacy',
  hostname: '127.0.0.1',
  port: 59_991,
  secure: false,
  token: 'raw-owner-key',
  remember: false,
  lastConnectedAt: null,
}
const LOGIN: ConnectHost = { ...KEY_ONLY, id: 'l', label: 'Studio', port: 59_992, token: 'studio-session', username: 'zoe' }
const OTHER: ConnectHost = { ...KEY_ONLY, id: 'o', label: 'Lab', port: 59_993, token: 'lab-session', username: 'zoe' }
const KEY_WITH_NAME: ConnectHost = { ...KEY_ONLY, id: 'n', label: 'Named', port: 59_994, username: 'zoe' }

interface Sent {
  url: URL
  method: string
  auth: string | null
  body: string | null
}
let sent: Sent[] = []

beforeEach(() => {
  __resetServerScopesForTests()
  h.checks = []
  h.unknown = new Set()
  h.entries = {}
  h.ownerKeys = new Set([scopeForHost(KEY_WITH_NAME).hostKey])
  sent = []
  useHomeServerStore.setState({ choice: null })
  useHomeProjectsStore.setState({ projects: [] })
  // As lib/host-pool-instance registers it (the real rule).
  setOwnerKeyProbe((k, token) => homeLoginUnconfirmed(hostPool.entry(k), token))
  useConnectHostStore.setState({ hosts: [KEY_ONLY, LOGIN, OTHER, KEY_WITH_NAME], activeHost: 'local' } as never)
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const url = new URL(String(input))
    const headers = new Headers((init?.headers ?? {}) as HeadersInit)
    sent.push({ url, method: init?.method ?? 'GET', auth: headers.get('authorization'), body: (init?.body as string) ?? null })
    if (url.pathname === '/cli/project-group/list') return new Response(JSON.stringify({ ok: true, groups: [] }), { status: 200 })
    if (url.pathname === '/cli/project-group/show') {
      return new Response(JSON.stringify({ id: 'g1', name: 'Launch', members: [], dashboards: [] }), { status: 200 })
    }
    return new Response(JSON.stringify({ ok: true }), { status: 200 })
  })
})

afterEach(() => {
  vi.restoreAllMocks()
})

/** The token a request carried, however the layer sends it. */
function tokenOf(s: Sent): string | null {
  return s.url.searchParams.get('token') ?? s.auth?.replace(/^Bearer\s+/i, '') ?? null
}

describe('a key-only server is never asked for projects', () => {
  it('prepare: no check, no request, says Sign in', async () => {
    expect(await prepareProjectServer(scopeForHost(KEY_ONLY).hostKey)).toEqual({
      state: 'sign-in',
      detail: 'Sign in with your login to see your projects there',
    })
    expect(h.checks).toEqual([])
    expect(sent).toEqual([])
  })

  it('a username over the owner key: refused once the check sees the owner key', async () => {
    const key = scopeForHost(KEY_WITH_NAME).hostKey
    expect((await prepareProjectServer(key))?.state).toBe('sign-in')
    // Every request from its project address is refused before it is sent.
    await expect(fetchProjectGroups(homeProjectScopeFor(key))).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await expect(fetchProjectGroupShow(homeProjectScopeFor(key), 'g1')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(sent).toEqual([])
  })

  it('a read or a post from a key-only project address sends nothing', async () => {
    const s = homeProjectScopeFor(scopeForHost(KEY_ONLY).hostKey)
    await expect(fetchProjectGroups(s)).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await expect(daemonCliPost(s, 'project-group/msg', { group: 'g1', body: 'hi' })).rejects.toThrow()
    expect(sent).toEqual([])
  })

  it('a server with a login is checked and read', async () => {
    const key = scopeForHost(LOGIN).hostKey
    expect(await prepareProjectServer(key)).toBeNull()
    await fetchProjectGroups(homeProjectScopeFor(key))
    expect(sent.map((s) => [s.url.port, s.url.pathname])).toEqual([[String(LOGIN.port), '/cli/project-group/list']])
    expect(tokenOf(sent[0])).toBe('studio-session')
  })
})

describe('T11: a remote project used from Home', () => {
  it('the saved-server signature changes on a sign-in, a new login or an edit; it never holds a token', () => {
    useHomeProjectsStore.setState({ projects: [{ address: `g1::${scopeForHost(LOGIN).hostKey}`, label: 'L' }] })
    useConnectHostStore.setState({ hosts: [{ ...LOGIN, token: '' }] } as never)
    const out = projectServersSignature()
    useConnectHostStore.setState({ hosts: [LOGIN] } as never)
    const signedIn = projectServersSignature()
    expect(signedIn).not.toBe(out)
    useConnectHostStore.setState({ hosts: [{ ...LOGIN, username: 'max' }] } as never)
    expect(projectServersSignature()).not.toBe(signedIn)
    expect(signedIn).not.toContain('studio-session')
  })

  it('a project whose server isn’t saved here is “not saved”, never “removed”; nothing is asked', async () => {
    expect(await prepareProjectServer('elsewhere.example')).toEqual({ state: 'not-saved', detail: 'Not saved on this computer' })
    expect(h.checks).toEqual([])
    expect(sent).toEqual([])
  })

  it('before that server’s whoami has confirmed a login, nothing at all is sent (N1)', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    noteServerVersion(s.hostKey, '0.47.0', ['thread-read-v1'])
    await expect(daemonCliPost(s, 'project-group/msg', { group: 'g1', body: 'hello' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    await expect(daemonCliGet(s, 'project-group/list')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await markReadOnServer(s, 'project', 'g1', 7)
    expect(sent).toEqual([])
  })

  it('a whoami with no usable answer (failed, unparseable, no owner field): Sign in, nothing sent (N1)', async () => {
    const key = scopeForHost(LOGIN).hostKey
    h.unknown = new Set([key])
    const prep = await prepareProjectServer(key)
    expect(prep?.state).toBe('sign-in')
    const s = homeProjectScopeFor(key)
    await expect(daemonCliPost(s, 'project-group/msg', { group: 'g1', body: 'hello' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    await expect(daemonCliGet(s, 'project-group/list')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(sent).toEqual([])
  })

  it('a login confirmed with one token isn’t taken for the next one (N1)', async () => {
    const key = scopeForHost(LOGIN).hostKey
    await hostPool.check(key)
    useConnectHostStore.setState({ hosts: [KEY_ONLY, { ...LOGIN, token: 'swapped-in' }, OTHER, KEY_WITH_NAME] } as never)
    await expect(daemonCliGet(homeProjectScopeFor(key), 'project-group/list')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(sent).toEqual([])
  })

  it('a chat post goes to its server only, with that server’s token', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    await hostPool.check(s.hostKey)
    await daemonCliPost(s, 'project-group/msg', { group: 'g1', body: 'hello' })
    expect(sent).toHaveLength(1)
    expect(sent[0].url.port).toBe(String(LOGIN.port))
    expect(sent[0].url.pathname).toBe('/cli/project-group/msg')
    expect(tokenOf(sent[0])).toBe('studio-session')
  })

  it('mark read updates that server’s read state only (project-group/read)', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    noteServerVersion(s.hostKey, '0.47.0', ['thread-read-v1'])
    await hostPool.check(s.hostKey)
    await markReadOnServer(s, 'project', 'g1', 7)
    expect(sent).toHaveLength(1)
    expect(sent[0].url.port).toBe(String(LOGIN.port))
    expect(sent[0].url.pathname).toBe('/cli/project-group/read')
    expect(JSON.parse(sent[0].body ?? '{}')).toMatchObject({ group: 'g1', seq: 7 })
    expect(tokenOf(sent[0])).toBe('studio-session')
  })

  it('a settings route (set-icon, dashboards, delete) is refused before any request', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    // A confirmed login: the refusal is the route's, not the sign-in's.
    await hostPool.check(s.hostKey)
    expect(scopeMayWrite(s, 'project-group/msg')).toBe(true)
    for (const route of ['project-group/set-icon', 'project-group/dashboard-create', 'project-group/delete', 'project-group/rename']) {
      expect(scopeMayWrite(s, route)).toBe(false)
      await expect(daemonCliPost(s, route, { group: 'g1' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    }
    expect(sent).toEqual([])
  })
})

describe('the Add picker’s servers', () => {
  it('every server once except your home (this computer by default); two addresses of one server are one', () => {
    noteServerId(scopeForHost(LOGIN).hostKey, 'aaaaaaaaaaaaaaaa')
    noteServerId(scopeForHost(OTHER).hostKey, 'aaaaaaaaaaaaaaaa')
    const keys = pickerServers().map((s) => s.hostKey)
    expect(keys).not.toContain('local')
    expect(keys.filter((k) => k === scopeForHost(LOGIN).hostKey || k === scopeForHost(OTHER).hostKey)).toHaveLength(1)
  })

  it('the window on another server changes nothing: home is still left out, the window’s server is offered', () => {
    useConnectHostStore.setState({ activeHost: LOGIN } as never)
    expect(homeProjectsServerKey()).toBe('local')
    const keys = pickerServers().map((s) => s.hostKey)
    expect(keys).not.toContain('local')
    expect(keys).toContain(scopeForHost(LOGIN).hostKey)
  })

  it('a home server chosen in Profile: it is left out, and so is any address of it', () => {
    const studio = scopeForHost(LOGIN).hostKey
    useHomeServerStore.setState({ choice: studio })
    noteServerId(studio, 'bbbbbbbbbbbbbbbb')
    noteServerId(scopeForHost(OTHER).hostKey, 'bbbbbbbbbbbbbbbb')
    expect(homeProjectsServerKey()).toBe(studio)
    const keys = pickerServers().map((s) => s.hostKey)
    expect(keys).toContain('local')
    expect(keys).not.toContain(studio)
    expect(keys).not.toContain(scopeForHost(OTHER).hostKey)
    // A chosen server that is no longer saved falls back to this computer.
    useHomeServerStore.setState({ choice: 'gone.example' })
    expect(homeProjectsServerKey()).toBe('local')
  })
})

describe('home and Added never show one project twice (dedupe by server id)', () => {
  it('a project on the home server, by any of its addresses, is on Home already', () => {
    const studio = scopeForHost(LOGIN).hostKey
    const other = scopeForHost(OTHER).hostKey
    useHomeServerStore.setState({ choice: studio })
    noteServerId(studio, 'cccccccccccccccc')
    noteServerId(other, 'cccccccccccccccc')
    expect(onHomeServer(studio)).toBe(true)
    expect(onHomeServer(other)).toBe(true)
    expect(onHomeServer('local')).toBe(false)
    expect(sameServer(studio, other)).toBe(true)
  })

  it('the window off the home server: Home reads the home server too', () => {
    useConnectHostStore.setState({ activeHost: LOGIN } as never)
    expect(addedProjectHosts()).toEqual(['local'])
    useConnectHostStore.setState({ activeHost: 'local' } as never)
    expect(addedProjectHosts()).toEqual([])
  })
})
