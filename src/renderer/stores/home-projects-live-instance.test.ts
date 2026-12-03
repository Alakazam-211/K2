// Home Projects across servers, the real wiring (H4/H5): every request from
// an added project's address goes through THAT server's Home project scope.
// A server saved with only its key (or a username over the owner key) is
// never asked; a chat post and a mark read go to that server only, with its
// own token; a settings route is refused before any request (T11).

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const h = vi.hoisted(() => ({ checks: [] as string[], ownerKeys: new Set<string>() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/host-pool-instance', () => ({
  hostPool: {
    check: vi.fn(async (k: string) => {
      h.checks.push(k)
      const ownerKey = h.ownerKeys.has(k)
      return { reach: 'live', auth: 'ok', role: ownerKey ? 'owner' : 'member', ownerKey, authNote: null, boot: { view: 'full', instanceId: 'i' } }
    }),
    entry: (k: string) => (h.checks.includes(k) ? { ownerKey: h.ownerKeys.has(k), role: 'member' } : undefined),
  },
}))

import { homeProjectScopeFor, pickerServers, prepareProjectServer } from './home-projects-live-instance'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import {
  HomeKeyOnlyError,
  HomeWriteRefusedError,
  noteServerVersion,
  scopeForHost,
  setOwnerKeyProbe,
  __resetServerScopesForTests,
} from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'
import { daemonCliPost } from '@/lib/daemon-cli'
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
  h.ownerKeys = new Set([scopeForHost(KEY_WITH_NAME).hostKey])
  sent = []
  setOwnerKeyProbe((k) => hostPool.entry(k)?.ownerKey === true)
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
  it('a chat post goes to its server only, with that server’s token', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    await daemonCliPost(s, 'project-group/msg', { group: 'g1', body: 'hello' })
    expect(sent).toHaveLength(1)
    expect(sent[0].url.port).toBe(String(LOGIN.port))
    expect(sent[0].url.pathname).toBe('/cli/project-group/msg')
    expect(tokenOf(sent[0])).toBe('studio-session')
  })

  it('mark read updates that server’s read state only (project-group/read)', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    noteServerVersion(s.hostKey, '0.47.0', ['thread-read-v1'])
    await markReadOnServer(s, 'project', 'g1', 7)
    expect(sent).toHaveLength(1)
    expect(sent[0].url.port).toBe(String(LOGIN.port))
    expect(sent[0].url.pathname).toBe('/cli/project-group/read')
    expect(JSON.parse(sent[0].body ?? '{}')).toMatchObject({ group: 'g1', seq: 7 })
    expect(tokenOf(sent[0])).toBe('studio-session')
  })

  it('a settings route (set-icon, dashboards, delete) is refused before any request', async () => {
    const s = homeProjectScopeFor(scopeForHost(LOGIN).hostKey)
    for (const route of ['project-group/set-icon', 'project-group/dashboard-create', 'project-group/delete', 'project-group/rename']) {
      await expect(daemonCliPost(s, route, { group: 'g1' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    }
    expect(sent).toEqual([])
  })
})

describe('the Add picker’s servers', () => {
  it('every other server once: not the window’s own, and two addresses of one server are one', () => {
    noteServerId(scopeForHost(LOGIN).hostKey, 'aaaaaaaaaaaaaaaa')
    noteServerId(scopeForHost(OTHER).hostKey, 'aaaaaaaaaaaaaaaa')
    const keys = pickerServers().map((s) => s.hostKey)
    expect(keys).not.toContain('local')
    expect(keys.filter((k) => k === scopeForHost(LOGIN).hostKey || k === scopeForHost(OTHER).hostKey)).toHaveLength(1)
  })

  it('the window on a saved server: that server is left out, this computer is offered', () => {
    useConnectHostStore.setState({ activeHost: LOGIN } as never)
    const keys = pickerServers().map((s) => s.hostKey)
    expect(keys).not.toContain(scopeForHost(LOGIN).hostKey)
    expect(keys).toContain('local')
  })
})
