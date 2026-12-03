// Home Tickets: a server held by its raw key only (a legacy saved server, no
// username: its token is that server's OWNER key) gets no Home request at
// all, and no socket (Kessel Steward M1). Home asks for a sign-in with a
// login instead. Also: a remote owner from an older server's whoami is no
// identity, and a Home write on a key-only server is refused.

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

import { connectedTicketServers, prepareTicketServer, ticketServersSignature } from './home-tickets-instance'
import { createHomeTicketsEngine } from './home-tickets'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import {
  HomeKeyOnlyError,
  HomeWriteRefusedError,
  homeScopeIsKeyOnly,
  homeTicketScope,
  noteServerVersion,
  scopeForHost,
  setOwnerKeyProbe,
  __resetServerScopesForTests,
} from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'
import { homeLoginUnconfirmed } from '@/lib/host-pool'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { fetchMyTickets, NoTicketIdentityError } from '@/components/Feedback/feedback-api'

const KEY_ONLY: ConnectHost = {
  id: 'k',
  label: 'Legacy',
  hostname: '127.0.0.1',
  port: 59_981,
  secure: false,
  token: 'raw-owner-key',
  remember: false,
  lastConnectedAt: null,
}
const LOGIN: ConnectHost = { ...KEY_ONLY, id: 'l', label: 'Login', port: 59_982, token: 'session', username: 'zoe' }
/** A legacy key-only server edited to add a username, the owner key still
 *  saved as its token (Kessel Steward N1). */
const KEY_WITH_NAME: ConnectHost = { ...KEY_ONLY, id: 'n', label: 'Named', port: 59_983, username: 'zoe' }

let fetches: string[] = []

beforeEach(() => {
  __resetServerScopesForTests()
  h.checks = []
  h.unknown = new Set()
  h.entries = {}
  h.ownerKeys = new Set([scopeForHost(KEY_WITH_NAME).hostKey])
  fetches = []
  // As lib/host-pool-instance registers it.
  // As lib/host-pool-instance registers it (the real rule).
  setOwnerKeyProbe((k, token) => homeLoginUnconfirmed(hostPool.entry(k), token))
  useConnectHostStore.setState({ hosts: [KEY_ONLY, LOGIN, KEY_WITH_NAME], activeHost: 'local' } as never)
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
    fetches.push(String(input))
    return new Response(JSON.stringify({ ok: true, scope: 'me', items: [], owner: true }), { status: 200 })
  })
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('a key-only server (M1)', () => {
  it('prepare asks it for nothing, not even the pool check, and says Sign in', async () => {
    const key = scopeForHost(KEY_ONLY).hostKey
    expect(await prepareTicketServer(key)).toEqual({ state: 'sign-in', detail: 'Sign in with your login to see your tickets there' })
    expect(h.checks).toEqual([])
    expect(fetches).toEqual([])
  })

  it('…even when it is the window’s own server', async () => {
    useConnectHostStore.setState({ hosts: [KEY_ONLY], activeHost: KEY_ONLY } as never)
    expect((await prepareTicketServer(scopeForHost(KEY_ONLY).hostKey))?.state).toBe('sign-in')
    // The window's own settings load on a switch is not Home's: Home asked
    // nothing (no check, no ticket, no whoami).
    expect(h.checks).toEqual([])
    expect(fetches.filter((u) => !new URL(u).pathname.startsWith('/cli/settings/'))).toEqual([])
  })

  it('a server with a login is checked as before', async () => {
    noteServerVersion(scopeForHost(LOGIN).hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    expect(await prepareTicketServer(scopeForHost(LOGIN).hostKey)).toBeNull()
    expect(h.checks).toEqual([scopeForHost(LOGIN).hostKey])
  })

  it('fetchMyTickets sends it nothing; a Home write to it is refused before any request', async () => {
    const t = homeTicketScope(scopeForHost(KEY_ONLY))
    noteServerVersion(t.hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    await expect(fetchMyTickets(t)).rejects.toBeInstanceOf(NoTicketIdentityError)
    await expect(daemonCliPost(t, 'feedback/comment', { id: 'x', body: 'y' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    expect(fetches).toEqual([])
  })

  it('the engine opens no socket and asks no list for it', async () => {
    const subs: string[] = []
    const lists: string[] = []
    const e = createHomeTicketsEngine({
      servers: () => [
        { hostKey: scopeForHost(KEY_ONLY).hostKey, label: 'Legacy' },
        { hostKey: 'other', label: 'Other' },
      ],
      prepare: (k) => (k === 'other' ? Promise.resolve(null) : prepareTicketServer(k)),
      identity: () => ({ serverId: null, instanceId: null }),
      scopeFor: (k) => ({ hostKey: k }) as never,
      fetchMine: async (s) => {
        lists.push(s.hostKey)
        return { rows: [] }
      },
      fetchCount: async () => 0,
      subscribe: (k) => {
        subs.push(k)
        return () => undefined
      },
      now: () => 0,
      setInterval: () => 1,
      clearInterval: () => undefined,
    })
    e.acquire('page')
    await e.refresh()
    await Promise.resolve()
    expect(e.store.getState().servers[scopeForHost(KEY_ONLY).hostKey].state).toBe('sign-in')
    expect(lists).toEqual(expect.not.arrayContaining([scopeForHost(KEY_ONLY).hostKey]))
    expect(subs).toEqual(['other'])
  })
})

describe('an older server’s whoami saying owner on a remote', () => {
  it('is no identity (never the owner’s list)', async () => {
    const t = homeTicketScope(scopeForHost(LOGIN))
    noteServerVersion(t.hostKey, '0.46.10', ['tickets-list-all'])
    await hostPool.check(t.hostKey)
    await expect(fetchMyTickets(t)).rejects.toBeInstanceOf(NoTicketIdentityError)
    expect(fetches.map((u) => new URL(u).pathname)).toEqual(['/cli/auth/whoami'])
  })
})

describe('a username typed in with the owner key still saved (N1)', () => {
  it('prepare: the pool check says owner key, so Sign in and no ticket request', async () => {
    const key = scopeForHost(KEY_WITH_NAME).hostKey
    noteServerVersion(key, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    expect(await prepareTicketServer(key)).toEqual({ state: 'sign-in', detail: 'Sign in with your login to see your tickets there' })
    expect(fetches).toEqual([])
  })

  it('after the check, every Home request to it is refused before it is sent, reads too', async () => {
    const t = homeTicketScope(scopeForHost(KEY_WITH_NAME))
    noteServerVersion(t.hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    await prepareTicketServer(t.hostKey)
    expect(homeScopeIsKeyOnly(t)).toBe(true)
    await expect(fetchMyTickets(t)).rejects.toBeInstanceOf(NoTicketIdentityError)
    await expect(daemonCliGet(t, 'feedback/show', { id: 'x' })).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await expect(daemonCliGet(t, 'auth/whoami')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await expect(daemonCliPost(t, 'feedback/comment', { id: 'x', body: 'y' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    expect(fetches).toEqual([])
  })

  it('the engine opens no socket and asks no list for it', async () => {
    const key = scopeForHost(KEY_WITH_NAME).hostKey
    noteServerVersion(key, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    const subs: string[] = []
    const lists: string[] = []
    const e = createHomeTicketsEngine({
      servers: () => [{ hostKey: key, label: 'Named' }],
      prepare: prepareTicketServer,
      identity: () => ({ serverId: null, instanceId: null }),
      scopeFor: (k) => homeTicketScope(scopeForHost(k)),
      fetchMine: async (sc) => {
        lists.push(sc.hostKey)
        return { rows: [] }
      },
      fetchCount: async () => 0,
      subscribe: (k) => {
        subs.push(k)
        return () => undefined
      },
      now: () => 0,
      setInterval: () => 1,
      clearInterval: () => undefined,
    })
    e.acquire('page')
    await e.refresh()
    await Promise.resolve()
    expect(e.store.getState().servers[key].state).toBe('sign-in')
    expect(lists).toEqual([])
    expect(subs).toEqual([])
    expect(fetches).toEqual([])
  })

  it('a login holding the owner role is not the owner key', async () => {
    const t = homeTicketScope(scopeForHost(LOGIN))
    noteServerVersion(t.hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    expect(await prepareTicketServer(t.hostKey)).toBeNull()
    expect(homeScopeIsKeyOnly(t)).toBe(false)
  })
})

describe('a login Home hasn’t confirmed (N1: unknown is refused, never assumed)', () => {
  it('before any check: every Home request is refused before it is sent', async () => {
    const t = homeTicketScope(scopeForHost(LOGIN))
    noteServerVersion(t.hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    expect(homeScopeIsKeyOnly(t)).toBe(true)
    await expect(daemonCliGet(t, 'feedback/list-all', { me: '1' })).rejects.toBeInstanceOf(HomeKeyOnlyError)
    await expect(daemonCliPost(t, 'feedback/comment', { id: 'x', body: 'y' })).rejects.toBeInstanceOf(HomeWriteRefusedError)
    expect(fetches).toEqual([])
  })

  it('whoami with no usable answer: prepare says Sign in, and no ticket request follows', async () => {
    const t = homeTicketScope(scopeForHost(LOGIN))
    noteServerVersion(t.hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    h.unknown = new Set([t.hostKey])
    expect(await prepareTicketServer(t.hostKey)).toEqual({ state: 'sign-in', detail: 'Sign in to see your tickets there.' })
    await expect(daemonCliGet(t, 'feedback/list-all', { me: '1' })).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(fetches).toEqual([])
  })
})

describe('the servers Home reads', () => {
  it('a saved server called local (on 443) is never taken for this computer (N4)', () => {
    const named: ConnectHost = { ...LOGIN, id: 'x', hostname: 'local', port: 443, secure: true }
    const byId: ConnectHost = { ...LOGIN, id: 'local', hostname: 'other.example', port: 443, secure: true }
    useConnectHostStore.setState({ hosts: [named, byId, LOGIN], activeHost: 'local' } as never)
    const keys = connectedTicketServers().map((r) => r.hostKey)
    expect(keys.filter((k) => k === 'local')).toHaveLength(1)
    expect(keys).not.toContain('other.example')
    expect(keys).toContain(scopeForHost(LOGIN).hostKey)
  })

  it('two saved entries at one address: removing the one with the login changes what Home reads (N3)', () => {
    const twin: ConnectHost = { ...LOGIN, id: 'l2', username: undefined, token: '' }
    useConnectHostStore.setState({ hosts: [LOGIN, twin], activeHost: 'local' } as never)
    const before = ticketServersSignature()
    useConnectHostStore.setState({ hosts: [twin], activeHost: 'local' } as never)
    expect(connectedTicketServers().map((r) => r.hostKey)).toContain(scopeForHost(LOGIN).hostKey)
    expect(ticketServersSignature()).not.toBe(before)
    expect(ticketServersSignature()).not.toContain('session')
  })
})
