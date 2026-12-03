// Kessel Steward N1, round 3: until the host pool has registered its rule
// (whoami, read with the token held now, said `owner: false`), every remote
// Home scope counts as not a confirmed login and gets no Home request.
// This file never registers the rule, so it sees the module's default.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { HomeKeyOnlyError, homeProjectScope, homeScopeIsKeyOnly, scopeForHost } from './server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const LOGIN: ConnectHost = {
  id: 'l',
  label: 'Studio',
  hostname: '127.0.0.1',
  port: 59_971,
  secure: false,
  token: 'studio-session',
  username: 'zoe',
  remember: false,
  lastConnectedAt: null,
}

let fetches: string[] = []

beforeEach(() => {
  fetches = []
  useConnectHostStore.setState({ hosts: [LOGIN], activeHost: 'local' } as never)
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
    fetches.push(String(input))
    return new Response('{}', { status: 200 })
  })
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('no rule registered yet', () => {
  it('a remote Home scope with a username and a token is still refused, and nothing is sent', async () => {
    const s = homeProjectScope(scopeForHost(LOGIN))
    expect(homeScopeIsKeyOnly(s)).toBe(true)
    await expect(daemonCliGet(s, 'project-group/list')).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(fetches).toEqual([])
  })
})
