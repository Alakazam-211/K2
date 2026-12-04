// Home M5 — the room write allowlist (kessel/room-writes.ts) and the usable
// remote-room scope. A remote room writes ONLY to its own server and ONLY the
// routes on the list; this computer's commands stay off in it (MS57/MS67).

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { ROOM_WRITES, ROOM_WRITE_ROUTES } from '@/kessel/room-writes'
import {
  RoomWriteRefusedError,
  ViewOnlyWriteError,
  assertScopeMayWrite,
  primaryScope,
  remoteRoomScope,
  scopeForHost,
  scopeMayWrite,
  viewOnlyScope,
  __resetServerScopesForTests,
} from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { fetchTier0Versions, postTier0Decision, postTier0Lease, postTier0Restore } from '@/lib/docs-tier0'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { LOCAL_ONLY_ACTIONS, mayRunLocalActions, roomMayRun } from '@/lib/local-only-actions'
import { createPinnedRoom } from '@/stores/room'
import { createStore } from 'zustand/vanilla'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { RoomProjectsStore } from '@/stores/room'

const HERE = dirname(fileURLToPath(import.meta.url))
const REPO = join(HERE, '..', '..', '..')
const RENDERER = join(HERE, '..')

const B: ConnectHost = {
  id: 'id-b',
  label: 'B',
  hostname: '127.0.0.1',
  port: 59_998,
  secure: false,
  token: 'tok-b',
  remember: false,
  lastConnectedAt: null,
}

beforeEach(() => {
  __resetServerScopesForTests()
  useConnectHostStore.setState({ hosts: [B], activeHost: 'local' } as never)
})

/** `/cli/<route>` → [method kind, floor] from the daemon's route policy table. */
function routePolicy(): Map<string, { kind: string; floor: string }> {
  // The rows are in route_policy.rs, or in routes/policy/*.rs once the
  // table is split by area.
  const routes = join(REPO, 'crates/k2-daemon/src/routes')
  const policy = join(routes, 'policy')
  const files = [join(routes, 'route_policy.rs'), ...(existsSync(policy) ? readdirSync(policy).map((f) => join(policy, f)) : [])]
  const src = files.map((f) => readFileSync(f, 'utf8')).join('\n')
  const out = new Map<string, { kind: string; floor: string }>()
  for (const m of src.matchAll(/^\s*(get|post|both)\("\/cli\/([^"]+)",\s*(\w+)\)/gm)) {
    out.set(m[2], { kind: m[1], floor: m[3] })
  }
  if (out.size < 100) throw new Error(`route policy table parse found only ${out.size} routes`)
  return out
}

/** Writes the daemon takes as a GET (older verb routes). */
// 0.44.4: the old GET-shaped verbs (heartbeat/launch, heartbeat/enable,
// workspace/set-chat-session, agents/lock) are POST-only now; every room
// write is a POST (or a `both` row).

/** Room writes whose daemon floor is above Member. The room lists them, and
 *  the client sends them only for a login that clears the floor (0.43.2 Q3:
 *  Keep awake changes the host's power, so Admin and up). */
const ABOVE_MEMBER_ROOM_WRITES = new Map([
  ['power/keep-awake', 'Admin'],
  // Permission cards: Turn off again is at the card's floor (Admin and up).
  ['thread/permission-undo', 'Admin'],
  // A confirm card's Allow: the confirm Settings takes, on B (0.46.6).
  ['vault/confirm/start', 'Admin'],
  ['vault/confirm/finish', 'Admin'],
  // Moving a pinned chat to another harness (0.46.6): owner or Admin.
  ['agent/harness', 'Admin'],
  // Ask at the Mac on a Desktop tab: the switch's floor (Owner) on B.
  ['desktop/ask', 'Owner'],
  // A Postal friend request's Accept with the code (0.47.0): the Owner, or
  // Admins when the Owner allows it; B checks it (postal_routes.rs).
  ['postal/decide', 'Admin'],
])

describe('the room write allowlist', () => {
  it('every route is a real daemon route; all but the listed Admin ones are open to a Member (route_policy.rs)', () => {
    const policy = routePolicy()
    for (const route of ROOM_WRITE_ROUTES) {
      const p = policy.get(route)
      if (!p) throw new Error(`${route} is on the room allowlist but not in route_policy.rs`)
      const want = ['post', 'both']
      expect([route, want.includes(p.kind)]).toEqual([route, true])
      const floor = ABOVE_MEMBER_ROOM_WRITES.has(route) ? ABOVE_MEMBER_ROOM_WRITES.get(route) : 'Member'
      expect([route, p.floor]).toEqual([route, floor])
    }
    for (const route of ABOVE_MEMBER_ROOM_WRITES.keys()) {
      expect([route, ROOM_WRITE_ROUTES.has(route)]).toEqual([route, true])
    }
  })

  it('every route says why a room sends it', () => {
    for (const [route, why] of Object.entries(ROOM_WRITES)) expect([route, why.length > 10]).toEqual([route, true])
  })

  it('server management never comes from a room', () => {
    for (const route of [
      'projects/delete',
      'projects/update',
      'projects/reorder',
      'workspace-layouts/delete',
      'presets/create',
      'presets/reset',
      'fs/open-finder',
      'fs/open-external',
      'daemon/restart',
      'daemon/update/apply',
      'presence/kick',
      'publish/run',
      'api-keys/create',
      'skills/create',
      'mail/server/enable',
      'project-group/create',
      'focus-groups/create',
      'themes/delete',
      'agents/save-agent-md',
      'sandbox/open',
      // A doc's sharing and erasure are server management (Admin floor on B).
      'docs/share',
      'docs/unshare',
      'docs/comments/purge',
      'docs/erase',
      // Remote desktop's switch, policy and grants are done at B itself.
      'desktop/enable',
      'desktop/disable',
      'desktop/policy',
      'desktop/grant',
      'desktop/revoke',
      'desktop/kick',
    ]) {
      expect([route, ROOM_WRITE_ROUTES.has(route)]).toEqual([route, false])
    }
  })

  it('a Thread card in a room answers on its server; the settings routes those cards touch stay refused (0.47.0)', () => {
    const room = remoteRoomScope(scopeForHost(B))
    // Every answer a card in a room sends to the person's own login on B.
    for (const route of [
      'postal/decide',
      'thread/answer',
      'thread/void',
      'thread/permission-note',
      'thread/permission-undo',
      'vault/confirm/start',
      'vault/confirm/finish',
      'vault/incoming/decide',
    ]) {
      expect([route, ROOM_WRITE_ROUTES.has(route)]).toEqual([route, true])
      expect(() => assertScopeMayWrite(room, route)).not.toThrow()
      expect([route, scopeMayWrite(room, route)]).toEqual([route, true])
    }
    // Not card answers: server management, Postal's own settings, and the
    // two card steps that post a server setting (the PIN card's site
    // visibility, the GitHub access card's vault credential).
    for (const route of [
      'projects/delete',
      'postal/settings',
      'postal/invite',
      'postal/claim',
      'postal/block',
      'postal/remove',
      'publish/visibility',
      'compute/git-access/setup',
      'vault/accept-from',
      'vault/send-allow',
      'feedback/resolve',
      'mail/approvals/approve',
      'app/approve',
    ]) {
      expect([route, ROOM_WRITE_ROUTES.has(route)]).toEqual([route, false])
      expect(() => assertScopeMayWrite(room, route)).toThrow(RoomWriteRefusedError)
    }
  })

  it('a Desktop tab in a room asks at the Mac and watches, but never turns sharing on', () => {
    expect(ROOM_WRITE_ROUTES.has('desktop/ask')).toBe(true)
    expect(ROOM_WRITE_ROUTES.has('desktop/ticket')).toBe(true)
    expect(ROOM_WRITE_ROUTES.has('desktop/enable')).toBe(false)
    const room = remoteRoomScope(scopeForHost(B))
    expect(() => assertScopeMayWrite(room, 'desktop/ask')).not.toThrow()
    expect(() => assertScopeMayWrite(room, 'desktop/enable')).toThrow(RoomWriteRefusedError)
  })
})

describe('the usable remote-room scope', () => {
  it('is the same server as its base: same id, host key and creds; one twin per scope', async () => {
    const base = scopeForHost(B)
    const room = remoteRoomScope(base)
    expect(room.remoteRoom).toBe(true)
    expect(base.remoteRoom).toBe(undefined)
    expect(room.id).toBe(base.id)
    expect(room.hostKey).toBe(base.hostKey)
    expect(room.isRemote).toBe(true)
    expect(await room.creds()).toEqual(await base.creds())
    expect(remoteRoomScope(base)).toBe(room)
    expect(remoteRoomScope(room)).toBe(room)
  })

  it('is never the window’s scope, and a view-only scope never becomes usable', () => {
    expect(() => remoteRoomScope(primaryScope())).toThrow(/pinned to one server/)
    expect(() => remoteRoomScope(viewOnlyScope(scopeForHost(B)))).toThrow(/view-only/)
  })

  it('refuses an unlisted write before any request; a listed write goes to that server with its login', async () => {
    const room = remoteRoomScope(scopeForHost(B))
    const calls: string[] = []
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      calls.push(String(input))
      return new Response(JSON.stringify({ success: true }), { status: 200 })
    })
    try {
      await expect(daemonCliPost(room, 'projects/delete', { id: 'p' })).rejects.toBeInstanceOf(RoomWriteRefusedError)
      await expect(daemonCliPost(room, 'fs/open-finder', { target: '/x' })).rejects.toBeInstanceOf(RoomWriteRefusedError)
      expect(calls).toEqual([])
      await daemonCliPost(room, 'chat/rename', { sessionId: 's', name: 'n' })
      expect(calls.length).toBe(1)
      const url = new URL(calls[0])
      expect(url.port).toBe(String(B.port))
      expect(url.pathname).toBe('/cli/chat/rename')
      expect(url.searchParams.get('token')).toBe('tok-b')
    } finally {
      fetchSpy.mockRestore()
    }
  })

  it('a remote room reaches the permission card routes on its own server (note, Turn off again)', async () => {
    const room = remoteRoomScope(scopeForHost(B))
    const calls: string[] = []
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      calls.push(String(input))
      return new Response(JSON.stringify({ ok: true }), { status: 200 })
    })
    try {
      expect(scopeMayWrite(room, 'thread/permission-note')).toBe(true)
      expect(scopeMayWrite(room, 'thread/permission-undo')).toBe(true)
      await daemonCliPost(room, 'thread/permission-note', { addr: 'billing', id: 'c1', text: 'for payroll' })
      await daemonCliPost(room, 'thread/permission-undo', { addr: 'billing', id: 'c1' })
      expect(calls.map((c) => new URL(c).pathname)).toEqual(['/cli/thread/permission-note', '/cli/thread/permission-undo'])
      for (const c of calls) {
        const url = new URL(c)
        expect(url.port).toBe(String(B.port))
        expect(url.searchParams.get('token')).toBe('tok-b')
      }
    } finally {
      fetchSpy.mockRestore()
    }
  })

  // 0.46.6 (client papercut 12): a confirm card's Allow in a Home remote room
  // was refused before any request (vault/confirm/start not on the list),
  // so B never saw the confirm or the answer and the hold stayed pending.
  it('a remote room runs a confirm card’s Allow on its own server: confirm start, finish, then the answer', async () => {
    const room = remoteRoomScope(scopeForHost(B))
    const calls: string[] = []
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      calls.push(String(input))
      const path = new URL(String(input)).pathname
      const body =
        path === '/cli/vault/confirm/start'
          ? { methods: ['connect-password'], expiresIn: 60 }
          : path === '/cli/vault/confirm/finish'
            ? { token: 'ct-1', expiresIn: 60 }
            : { ok: true }
      return new Response(JSON.stringify(body), { status: 200 })
    })
    try {
      const secret = { action: 'app-approve', secretId: 'w_a8d98a90be27' }
      await daemonCliPost(room, 'vault/confirm/start', secret)
      const t = await daemonCliPost<{ token: string }>(room, 'vault/confirm/finish', {
        ...secret,
        method: 'connect-password',
        password: 'pw',
      })
      await daemonCliPost(room, 'thread/answer', { addr: 'agent-acme', id: 'c1', answer: 'Allow', confirmToken: t.token })
      expect(calls.map((c) => new URL(c).pathname)).toEqual([
        '/cli/vault/confirm/start',
        '/cli/vault/confirm/finish',
        '/cli/thread/answer',
      ])
      for (const c of calls) {
        const url = new URL(c)
        expect(url.port).toBe(String(B.port))
        expect(url.searchParams.get('token')).toBe('tok-b')
      }
    } finally {
      fetchSpy.mockRestore()
    }
  })

  // prd-accept-cards-from-home-v1 §3.1: a secret handoff card's Accept in a
  // Home remote room goes to B with B's login (it was refused before any
  // request); the Settings allow-list editor stays refused.
  it('a remote room sends a handoff card’s decide to its own server; the accept-from editor stays refused', async () => {
    const room = remoteRoomScope(scopeForHost(B))
    const calls: { url: string; body: string }[] = []
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      calls.push({ url: String(input), body: String(init?.body ?? '') })
      return new Response(JSON.stringify({ ok: true, delivery: { status: 'landed' } }), { status: 200 })
    })
    try {
      expect(scopeMayWrite(room, 'vault/incoming/decide')).toBe(true)
      await daemonCliPost(room, 'vault/incoming/decide', { id: 'hd_1', action: 'accept', always: true })
      expect(calls.length).toBe(1)
      const url = new URL(calls[0].url)
      expect(url.port).toBe(String(B.port))
      expect(url.pathname).toBe('/cli/vault/incoming/decide')
      expect(url.searchParams.get('token')).toBe('tok-b')
      expect(url.searchParams.has('origin')).toBe(false)
      expect(JSON.parse(calls[0].body)).toEqual({ id: 'hd_1', action: 'accept', always: true })
      expect(scopeMayWrite(room, 'vault/accept-from')).toBe(false)
      await expect(daemonCliPost(room, 'vault/accept-from', { sender: 'sales' })).rejects.toBeInstanceOf(RoomWriteRefusedError)
      expect(calls.length).toBe(1)
    } finally {
      fetchSpy.mockRestore()
    }
  })

  // An any-file doc tab (a .dxf or .obj with versions) in a Home remote
  // room: Restore was refused before any request ("docs/restore is not
  // something a room sends"), and so were the lock and approve / decline.
  it('a remote room restores a version, decides a change and takes the lock of an any-file doc on its own server', async () => {
    const room = remoteRoomScope(scopeForHost(B))
    const calls: { url: string; method: string; body: string }[] = []
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      calls.push({ url: String(input), method: String(init?.method ?? 'GET'), body: String(init?.body ?? '') })
      const path = new URL(String(input)).pathname
      const body =
        path === '/cli/docs/versions'
          ? { ok: true, versions: [] }
          : path === '/cli/docs/restore'
            ? { ok: true, restored: 2, result: { changed: true, written: true } }
            : path === '/cli/docs/approve'
              ? { ok: true, restoreTo: 3, later: [] }
              : { ok: true }
      return new Response(JSON.stringify(body), { status: 200 })
    })
    const file = '/srv/acme/drawings/plan.dxf'
    try {
      expect(await fetchTier0Versions(room, file)).toEqual([])
      expect(await postTier0Restore(room, file, 2)).toEqual({ changed: true, written: true })
      expect(await postTier0Decision(room, file, 4, 'declined')).toEqual({ restoreTo: 3, later: [] })
      await postTier0Lease(room, file, 'acquire')
      await postTier0Lease(room, file, 'renew')
      await postTier0Lease(room, file, 'release')
      expect(calls.map((c) => [c.method, new URL(c.url).pathname])).toEqual([
        ['GET', '/cli/docs/versions'],
        ['POST', '/cli/docs/restore'],
        ['POST', '/cli/docs/approve'],
        ['POST', '/cli/docs/lease'],
        ['POST', '/cli/docs/lease'],
        ['POST', '/cli/docs/lease'],
      ])
      for (const c of calls) {
        const url = new URL(c.url)
        expect(url.port).toBe(String(B.port))
        expect(url.searchParams.get('token')).toBe('tok-b')
      }
      expect(JSON.parse(calls[1].body)).toEqual({ path: file, version: 2 })
      expect(JSON.parse(calls[2].body)).toEqual({ path: file, change: 4, state: 'declined' })
    } finally {
      fetchSpy.mockRestore()
    }
  })

  it('every docs/* write the renderer sends is on the room list', () => {
    const sent = new Set<string>()
    const walk = (dir: string): void => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const f = join(dir, e.name)
        if (e.isDirectory()) walk(f)
        else if (/\.tsx?$/.test(e.name) && !/\.test\.tsx?$/.test(e.name)) {
          for (const m of readFileSync(f, 'utf8').matchAll(/daemonCliPost\w*(?:<[^>]*>)?\(\s*[\w.()]+,\s*'(docs\/[^']+)'/g)) sent.add(m[1])
        }
      }
    }
    walk(RENDERER)
    // The scan finds the any-file panel's writes (the regex still matches).
    expect([...sent]).toEqual(expect.arrayContaining(['docs/approve', 'docs/lease', 'docs/restore']))
    for (const route of sent) expect([route, ROOM_WRITE_ROUTES.has(route)]).toEqual([route, true])
  })

  it('assertScopeMayWrite / scopeMayWrite: room list for a usable room, keep-alive only for view-only, open elsewhere', () => {
    const base = scopeForHost(B)
    const usable = remoteRoomScope(base)
    const viewOnly = viewOnlyScope(base)
    expect(scopeMayWrite(usable, 'heartbeat/launch')).toBe(true)
    expect(scopeMayWrite(usable, 'projects/delete')).toBe(false)
    expect(() => assertScopeMayWrite(usable, 'presets/reset')).toThrow(RoomWriteRefusedError)
    expect(scopeMayWrite(viewOnly, 'heartbeat/launch')).toBe(false)
    expect(() => assertScopeMayWrite(viewOnly, 'heartbeat/launch')).toThrow(ViewOnlyWriteError)
    expect(scopeMayWrite(viewOnly, 'projects/activate')).toBe(true)
    expect(scopeMayWrite(base, 'projects/delete')).toBe(true)
    expect(scopeMayWrite(primaryScope(), 'projects/delete')).toBe(true)
  })

  it('writes that skip daemonCliPost are held to the same list (raw spawn, raw close, GET-shaped verbs)', () => {
    const read = (f: string): string => readFileSync(join(RENDERER, f), 'utf8')
    expect(read('kessel-term/TerminalPane.tsx')).toMatch(/scopeMayWrite\(room\.scope, 'sessions\/v2\/spawn'\)/)
    expect(read('stores/tabs.ts')).toMatch(/assertScopeMayPost\(scope, 'sessions\/v2\/close'\)/)
    expect(read('lib/heartbeat-launch.ts')).toMatch(/assertScopeMayWrite\(room\.scope, 'heartbeat\/launch'\)/)
    expect(read('components/HeartbeatsPanel/HeartbeatEntry.tsx')).toMatch(/scopeMayWrite\(room\.scope, 'heartbeat\/enable'\)/)
  })
})

describe('a remote room runs none of this computer’s commands (MS57/MS67)', () => {
  function pinned(scopeRef: 'local' | ConnectHost) {
    const projects = createStore<{ projects: ProjectWithWorkspaces[] }>(() => ({ projects: [] }))
    return createPinnedRoom({
      scope: scopeForHost(scopeRef),
      workspace: { projectId: 'p', workspaceId: 'w', path: '/srv/p' },
      projects: projects as RoomProjectsStore,
      activateProject: () => {},
    })
  }

  it('a usable room on another server: every local-only action is off', async () => {
    const room = pinned(B)
    try {
      expect(room.readOnly).toBe(false)
      expect(room.scope.remoteRoom).toBe(true)
      expect(mayRunLocalActions(room)).toBe(false)
      for (const name of Object.keys(LOCAL_ONLY_ACTIONS)) expect([name, roomMayRun(room, name)]).toEqual([name, false])
    } finally {
      await room.dispose()
    }
  })

  it('a room on this computer (window on another server) keeps them', async () => {
    const room = pinned('local')
    try {
      expect(mayRunLocalActions(room)).toBe(true)
      expect(roomMayRun(room, 'projects_open_in_finder')).toBe(true)
    } finally {
      await room.dispose()
    }
  })
})
