// @vitest-environment jsdom
//
// An added project's chat, opened from Home (H5, T11): every read, post and
// mark read goes to the project's own server through its Home project scope,
// never the window's; the box says which server; muting (this server's
// setting) isn't offered; "you" is your login there.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
vi.mock('@/lib/host-pool-instance', () => ({
  hostPool: { entry: () => ({ role: 'member' }), check: vi.fn(async () => null) },
}))
const cli = vi.hoisted(() => ({
  calls: [] as Array<{ host: string; view: string | null; method: string; path: string; body?: unknown }>,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (scope: { hostKey: string; homeView?: string }, path: string) => {
    cli.calls.push({ host: scope.hostKey, view: scope.homeView ?? null, method: 'GET', path })
    if (path === 'project-group/messages') {
      return {
        ok: true,
        truncated: false,
        messages: [
          { id: 'm1', groupId: 'g1', author: 'zoe', body: 'from me there', createdAt: 1_700_000_000, seq: 1, authorKind: 'person' },
          { id: 'm2', groupId: 'g1', author: 'Ada', body: 'from the agent', createdAt: 1_700_000_001, seq: 2, authorKind: 'agent' },
        ],
      }
    }
    return {}
  }),
  daemonCliPost: vi.fn(async (scope: { hostKey: string; homeView?: string }, path: string, body?: unknown) => {
    cli.calls.push({ host: scope.hostKey, view: scope.homeView ?? null, method: 'POST', path, body })
    if (path === 'project-group/msg') {
      return {
        id: 'm3',
        groupId: 'g1',
        author: 'zoe',
        body: 'hello',
        createdAt: 1_700_000_002,
        seq: 3,
        delivered: true,
        deliveryReason: null,
        deliveredSessionId: null,
      }
    }
    return {}
  }),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))
const links = vi.hoisted(() => ({
  openRoom: undefined as undefined | (() => Promise<unknown>),
  roomOpen: [] as Array<{ address: string; workspaceId: string; hostKey: string }>,
}))
// What the chat hands its file links: where a click opens a file.
vi.mock('@/components/common/WorkspaceFileLinks', () => ({
  WorkspaceFileLinks: ({ openRoom, children }: { openRoom?: () => Promise<unknown>; children: unknown }) => {
    links.openRoom = openRoom
    return children
  },
}))
vi.mock('@/stores/home-rooms', () => ({
  homeRooms: {
    open: vi.fn(async (row: { address: string; workspaceId: string }, hostKey: string) => {
      links.roomOpen.push({ address: row.address, workspaceId: row.workspaceId, hostKey })
      return { room: 'studio-room' }
    }),
  },
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import ProjectChatPanel from './ProjectChatPanel'
import type { ProjectGroupShow } from './projects-api'
import { homeProjectScope, noteServerVersion, scopeForHost, setOwnerKeyProbe, __resetServerScopesForTests } from '@/kessel/server-scope'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

const STUDIO: ConnectHost = {
  id: 's',
  label: 'studio',
  hostname: '127.0.0.1',
  port: 59_971,
  secure: false,
  token: 'studio-session',
  username: 'zoe',
  remember: false,
  lastConnectedAt: null,
}

const SHOW = {
  id: 'g1',
  name: 'Launch',
  pocWorkspaceId: 'poc-ws',
  pinned: false,
  color: null,
  sortOrder: 0,
  createdAt: 1,
  updatedAt: 1,
  memberCount: 1,
  memberWorkspaceIds: ['poc-ws'],
  members: [{ workspaceId: 'poc-ws', name: 'ada-ws', path: '/ws/ada', agentName: 'Ada', createdAt: 1 }],
  dashboards: [],
} as unknown as ProjectGroupShow

let hasFocus: { mockRestore(): void }

beforeEach(() => {
  // The pool confirmed this login (whoami said owner: false with this token).
  setOwnerKeyProbe(() => false)
  // The window is looked at (marking read waits for that).
  hasFocus = vi.spyOn(document, 'hasFocus').mockImplementation(() => true)
  __resetServerScopesForTests()
  cli.calls = []
  useConnectHostStore.setState({ hosts: [STUDIO], activeHost: 'local' } as never)
  noteServerVersion(scopeForHost(STUDIO).hostKey, '0.47.0', ['thread-read-v1'])
  usePageViewStore.setState({ page: 'projects' })
  // The window's own Projects selection is something else entirely.
  useProjectGroupsStore.setState({ selectedGroupId: 'local-g', chatCollapsed: false })
})

afterEach(() => {
  cleanup()
  hasFocus.mockRestore()
})

describe('an added project’s chat (another server)', () => {

  it('reads, posts and marks read on that server only, through its Home project scope', async () => {
    const scope = homeProjectScope(scopeForHost(STUDIO))
    render(<ProjectChatPanel show={SHOW} scope={scope} serverLabel="studio" shown />)
    await screen.findByText('from the agent')
    // The box names the project (it fits); the server is in the hint line.
    const box = screen.getByPlaceholderText('Message Launch…') as HTMLTextAreaElement
    expect(document.querySelector('[data-project-chat-poc]')?.textContent).toBe('On studio · Point of contact: Ada')
    // Read on studio.
    await waitFor(() => expect(cli.calls.some((c) => c.method === 'POST' && c.path === 'project-group/read')).toBe(true))
    await act(async () => {
      fireEvent.change(box, { target: { value: 'hello' } })
      fireEvent.keyDown(box, { key: 'Enter' })
    })
    await waitFor(() => expect(cli.calls.some((c) => c.path === 'project-group/msg')).toBe(true))
    const studio = scopeForHost(STUDIO).hostKey
    // The window's own server is asked only for its own notify prefs (the
    // window's "you" rule, loaded by the hook either way); nothing of the
    // project goes there.
    expect(cli.calls.filter((c) => c.host !== studio).map((c) => `${c.method} ${c.path}`)).toEqual(['GET notify/prefs'])
    for (const c of cli.calls.filter((x) => x.host === studio)) {
      expect(c.host).toBe(studio)
      expect(c.view).toBe('projects')
    }
    expect(cli.calls.find((c) => c.path === 'project-group/msg')?.body).toMatchObject({ group: 'g1', body: 'hello' })
    expect(cli.calls.find((c) => c.path === 'project-group/read')?.body).toMatchObject({ group: 'g1', seq: 2 })
  })

  it('no mute (this server’s setting); “you” is the login there', async () => {
    render(<ProjectChatPanel show={SHOW} scope={homeProjectScope(scopeForHost(STUDIO))} serverLabel="studio" shown />)
    await screen.findByText('from me there')
    expect(screen.queryByRole('button', { name: /Mute/i })).toBeNull()
    const mine = screen.getByText('from me there').closest('[data-mine]')
    const theirs = screen.getByText('from the agent').closest('[data-mine]')
    expect(mine).not.toBeNull()
    expect(theirs).toBeNull()
  })
})

// Last: it marks g1 read on studio too (read state is per seq).
describe('file links in an added project’s chat', () => {
  it('a file link opens in its Point of Contact’s room on that server, never the window’s', async () => {
    const { useRemoteRoomsPreviewStore } = await import('@/lib/remote-rooms-preview')
    useRemoteRoomsPreviewStore.setState({ enabled: true })
    links.openRoom = undefined
    links.roomOpen = []
    const scope = homeProjectScope(scopeForHost(STUDIO))
    render(<ProjectChatPanel show={SHOW} scope={scope} serverLabel="studio" shown />)
    await screen.findByText('from the agent')
    expect(links.openRoom).toBeTypeOf('function')
    const openRoom = links.openRoom as undefined | (() => Promise<unknown>)
    await expect(openRoom?.()).resolves.toBe('studio-room')
    const studio = scopeForHost(STUDIO).hostKey
    expect(links.roomOpen).toEqual([{ address: `ada-ws::${studio}`, workspaceId: 'poc-ws', hostKey: studio }])
    expect(useConnectHostStore.getState().activeHost).toBe('local')
  })
})
