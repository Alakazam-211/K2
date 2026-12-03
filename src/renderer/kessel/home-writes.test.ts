// Home across servers (prd-home-cross-server-projects-tickets-v1 D4, T5, T6,
// T11): what Home Tickets and Home Projects may write on another server, and
// that every request goes to the row's own server with ONLY that server's
// token.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { HOME_PROJECT_WRITES, HOME_PROJECT_WRITE_ROUTES, HOME_TICKET_WRITES, HOME_TICKET_WRITE_ROUTES } from '@/kessel/home-writes'
import {
  HomeKeyOnlyError,
  HomeWriteRefusedError,
  assertScopeMayWrite,
  homeProjectScope,
  homeTicketScope,
  noteServerVersion,
  primaryScope,
  remoteRoomScope,
  scopeForHost,
  scopeMayWrite,
  setOwnerKeyProbe,
  __resetServerScopesForTests,
} from '@/kessel/server-scope'
import { daemonCliGet, daemonCliPost, daemonCliPostQuery } from '@/lib/daemon-cli'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { commentFeedback, fetchFeedbackShow, fetchMyTickets, resolveFeedback } from '@/components/Feedback/feedback-api'

function host(id: string, port: number, token: string): ConnectHost {
  // Saved with a login (a key-only server gets no Home request: home-tickets-instance.test.ts).
  return { id, label: id.toUpperCase(), hostname: '127.0.0.1', port, secure: false, token, username: `user-${id}`, remember: false, lastConnectedAt: null }
}
const B = host('b', 59_991, 'tok-b')
const C = host('c', 59_992, 'tok-c')

beforeEach(() => {
  __resetServerScopesForTests()
  useConnectHostStore.setState({ hosts: [B, C], activeHost: 'local' } as never)
  // The pool confirmed each login (whoami said owner: false for the token
  // held); an unconfirmed one is refused (server-scope.home-probe.test.ts).
  setOwnerKeyProbe(() => false)
})

afterEach(() => {
  vi.restoreAllMocks()
})

/** Every request: which host:port, which token, which route. */
function captureFetch(answer: (url: URL) => unknown = () => ({ ok: true })): Array<{ hostPort: string; token: string | null; route: string; body: string | null }> {
  const seen: Array<{ hostPort: string; token: string | null; route: string; body: string | null }> = []
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const url = new URL(String(input))
    seen.push({
      hostPort: url.host,
      token: url.searchParams.get('token'),
      route: url.pathname.replace(/^\/cli\//, ''),
      body: typeof init?.body === 'string' ? init.body : null,
    })
    return new Response(JSON.stringify(answer(url)), { status: 200, headers: { 'Content-Type': 'application/json' } })
  })
  return seen
}

describe('the Home allowlists', () => {
  it('every route says why Home sends it', () => {
    for (const [route, why] of [...Object.entries(HOME_TICKET_WRITES), ...Object.entries(HOME_PROJECT_WRITES)]) {
      expect([route, why.length > 10]).toEqual([route, true])
    }
  })

  it('server management is never on either list', () => {
    for (const route of [
      'feedback/create',
      'project-group/create',
      'project-group/delete',
      'project-group/rename',
      'project-group/set-icon',
      'project-group/set-color',
      'project-group/set-default-view',
      'project-group/add-member',
      'project-group/remove-member',
      'project-group/set-poc',
      'project-group/dashboard/delete',
      'projects/delete',
      'sessions/v2/spawn',
      'terminal/send-message',
      'workspace/ensure-pinned-chat',
      'thread/post',
      'users/add',
      'mail/send',
      'api-keys/create',
      'daemon/restart',
    ]) {
      expect([route, HOME_TICKET_WRITE_ROUTES.has(route)]).toEqual([route, false])
      expect([route, HOME_PROJECT_WRITE_ROUTES.has(route)]).toEqual([route, false])
    }
  })

  it('tickets and projects do not borrow each other’s writes', () => {
    expect(HOME_TICKET_WRITE_ROUTES.has('project-group/msg')).toBe(false)
    expect(HOME_PROJECT_WRITE_ROUTES.has('feedback/comment')).toBe(false)
    expect(HOME_PROJECT_WRITE_ROUTES.has('feedback/resolve')).toBe(false)
  })
})

describe('Home view scopes', () => {
  it('are the same server as their base, one twin per base, never the window’s scope or a room’s', () => {
    const b = scopeForHost(B)
    const t = homeTicketScope(b)
    expect(t.id).toBe(b.id)
    expect(t.hostKey).toBe(b.hostKey)
    expect(t.homeView).toBe('tickets')
    expect(homeTicketScope(b)).toBe(t)
    expect(homeTicketScope(t)).toBe(t)
    expect(homeProjectScope(b).homeView).toBe('projects')
    expect(() => homeTicketScope(primaryScope())).toThrow(/pinned to one server/)
    expect(() => homeProjectScope(t)).toThrow(/cannot become/)
    expect(() => homeTicketScope(remoteRoomScope(b))).toThrow(/room scope/)
  })

  it('a ticket view refuses every write that is not on its list, before any request', async () => {
    const seen = captureFetch()
    const t = homeTicketScope(scopeForHost(B))
    for (const route of ['project-group/msg', 'project-group/set-icon', 'feedback/create', 'sessions/v2/spawn', 'thread/post']) {
      expect(scopeMayWrite(t, route)).toBe(false)
      expect(() => assertScopeMayWrite(t, route)).toThrow(HomeWriteRefusedError)
      await expect(daemonCliPost(t, route, {})).rejects.toBeInstanceOf(HomeWriteRefusedError)
      await expect(daemonCliPostQuery(t, route, {})).rejects.toBeInstanceOf(HomeWriteRefusedError)
    }
    expect(seen).toEqual([])
  })

  it('a project view refuses settings, icons, dashboards and deletes (T11)', async () => {
    const seen = captureFetch()
    const p = homeProjectScope(scopeForHost(B))
    for (const route of ['project-group/set-icon', 'project-group/set-color', 'project-group/delete', 'project-group/dashboard/delete', 'feedback/comment']) {
      await expect(daemonCliPost(p, route, {})).rejects.toBeInstanceOf(HomeWriteRefusedError)
    }
    expect(seen).toEqual([])
    expect(scopeMayWrite(p, 'project-group/msg')).toBe(true)
    expect(scopeMayWrite(p, 'project-group/read')).toBe(true)
  })
})

describe('writes go home, with only that server’s token (T5, T6)', () => {
  it('an unconfirmed login is refused at the door: no slot, no credentials read, nothing sent', async () => {
    const seen = captureFetch()
    setOwnerKeyProbe(() => true)
    for (const s of [homeTicketScope(scopeForHost(B)), homeProjectScope(scopeForHost(B))]) {
      const creds = vi.spyOn(s, 'creds')
      await expect(daemonCliGet(s, 'feedback/list-all')).rejects.toBeInstanceOf(HomeKeyOnlyError)
      expect(creds).not.toHaveBeenCalled()
    }
    expect(seen).toEqual([])
  })

  it('the token checked again as it is sent: one swapped in during the wait is refused, nothing sent', async () => {
    const seen = captureFetch()
    // The pool confirmed B's tok-b only.
    setOwnerKeyProbe((_k, token) => token !== 'tok-b')
    const scope = homeTicketScope(scopeForHost(B))
    const sent = daemonCliPost(scope, 'feedback/comment', { id: 't1', body: 'hi' })
    // Before the request leaves (it waits for a slot first), B is signed in
    // again with another token.
    useConnectHostStore.setState({ hosts: [{ ...B, token: 'tok-b2' }, C] } as never)
    await expect(sent).rejects.toBeInstanceOf(HomeKeyOnlyError)
    expect(seen).toEqual([])
  })

  it('answering B’s ticket with the window on this computer: one POST, to B, with B’s token', async () => {
    const seen = captureFetch(() => ({ ok: true, id: 't1', delivered: true }))
    const t = homeTicketScope(scopeForHost(B))
    await commentFeedback('t1', 'yes', { optionPick: true }, t)
    expect(seen).toEqual([{ hostPort: '127.0.0.1:59991', token: 'tok-b', route: 'feedback/comment', body: JSON.stringify({ id: 't1', body: 'yes', optionPick: true }) }])
  })

  it('reads and writes on B and C each carry only their own token', async () => {
    const seen = captureFetch((url) =>
      url.pathname.endsWith('/feedback/show') ? { id: 'x', comments: [] } : { ok: true },
    )
    const tb = homeTicketScope(scopeForHost(B))
    const tc = homeTicketScope(scopeForHost(C))
    await fetchFeedbackShow('x', tb)
    await resolveFeedback('x', 'resolved', undefined, tc)
    await fetchFeedbackShow('x', tc)
    for (const r of seen) {
      const want = r.hostPort === '127.0.0.1:59991' ? 'tok-b' : r.hostPort === '127.0.0.1:59992' ? 'tok-c' : 'unknown host'
      expect([r.hostPort, r.route, r.token]).toEqual([r.hostPort, r.route, want])
    }
    expect(seen.map((r) => r.hostPort)).toEqual(['127.0.0.1:59991', '127.0.0.1:59992', '127.0.0.1:59992'])
    // No token in any body.
    for (const r of seen) expect(r.body ?? '').not.toMatch(/tok-/)
  })
})

describe('fetchMyTickets: who "me" is comes from the server (T3, T9)', () => {
  it('a server with tickets-list-me: list-all?me=1, no name in the request, and its answer must say scope me', async () => {
    noteServerVersion(scopeForHost(B).hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    const seen = captureFetch(() => ({ ok: true, scope: 'me', items: [{ id: 'a', assignees: ['zoe'], status: 'waiting', createdAt: 1, updatedAt: 1, linked: true, projectPath: '/w', projectName: 'w' }] }))
    const t = homeTicketScope(scopeForHost(B))
    const got = await fetchMyTickets(t)
    expect(got.filtered).toBe('server')
    expect(got.rows.map((r) => r.id)).toEqual(['a'])
    expect(seen).toHaveLength(1)
    const url = (globalThis.fetch as unknown as { mock: { calls: unknown[][] } }).mock.calls[0][0] as string
    const keys = [...new URL(url).searchParams.keys()].sort()
    expect(keys).toEqual(['me', 'token'])
  })

  it('a host-wide answer to me=1 is an error, never shown as yours', async () => {
    noteServerVersion(scopeForHost(B).hostKey, '0.47.0', ['tickets-list-all', 'tickets-list-me'])
    captureFetch(() => ({ ok: true, items: [{ id: 'someone-elses', assignees: [], status: 'waiting', createdAt: 1, updatedAt: 1, linked: true }] }))
    await expect(fetchMyTickets(homeTicketScope(scopeForHost(B)))).rejects.toThrow(/did not limit/)
  })

  it('an older server: its own whoami names you and the list is filtered here by the same rule', async () => {
    noteServerVersion(scopeForHost(B).hostKey, '0.46.10', ['tickets-list-all'])
    captureFetch((url) =>
      url.pathname.endsWith('/auth/whoami')
        ? { owner: false, username: 'Zoe' }
        : {
            ok: true,
            items: [
              { id: 'mine', assignees: [' ZOE '], status: 'waiting', createdAt: 2, updatedAt: 2, linked: true },
              { id: 'owners', assignees: ['owner'], status: 'waiting', createdAt: 1, updatedAt: 1, linked: true },
            ],
          },
    )
    const got = await fetchMyTickets(homeTicketScope(scopeForHost(B)))
    expect(got.filtered).toBe('client')
    expect(got.rows.map((r) => r.id)).toEqual(['mine'])
  })

  it('an older server whose whoami names no one: No access, never the owner’s list', async () => {
    noteServerVersion(scopeForHost(B).hostKey, '0.46.10', ['tickets-list-all'])
    const seen = captureFetch((url) => (url.pathname.endsWith('/auth/whoami') ? {} : { ok: true, items: [] }))
    await expect(fetchMyTickets(homeTicketScope(scopeForHost(B)))).rejects.toThrow(/no name/)
    expect(seen.map((r) => r.route)).toEqual(['auth/whoami'])
  })
})
