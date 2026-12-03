// @vitest-environment jsdom
// Home → Projects: an added project opened from Home (H5; K2 Design's spec
// §3). It is read on ITS server through that server's Home project scope,
// its chat posts there, "Manage on <server>" switches the window, and each
// state (removed, offline, sign in, no access) shows its card. A rename on
// its server rewrites the saved label.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import React from 'react'
import type { ProjectGroup, ProjectGroupShow } from './projects-api'
import type { ProjectServerPrep } from '@/stores/home-projects-live'

const h = vi.hoisted(() => ({
  pre: {} as Record<string, ProjectServerPrep | null>,
  groups: [] as ProjectGroup[],
  shows: [] as Array<{ hostKey: string; homeView: string | null; group: string }>,
  chat: [] as Array<{ hostKey: string; serverLabel: string | undefined; groupId: string }>,
  manage: vi.fn(),
  signIn: vi.fn(),
  lists: 0,
  roomOpen: vi.fn(async () => ({})),
  switchWindow: vi.fn(() => 'switching' as const),
  boot: null as null | { version: string | null; view: string },
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/components/Home/room/RoomFailure', () => ({
  roomFailureActions: (hostKey: string) => ({ signIn: () => h.signIn(hostKey), retry: vi.fn(), openServer: vi.fn() }),
}))
vi.mock('./HomeProjectsNav', () => ({ manageOnServer: (k: string) => h.manage(k) }))
vi.mock('@/stores/home-rooms', () => ({ homeRooms: { open: h.roomOpen, showPrimary: vi.fn() } }))
vi.mock('@/lib/home-switch', () => ({
  switchWindowToRow: h.switchWindow,
  toastOldServerOnce: vi.fn(),
  switchTargetForHost: vi.fn(),
}))
vi.mock('@/lib/host-pool-instance', () => ({
  hostPool: { entry: () => (h.boot ? { boot: h.boot } : undefined), check: vi.fn(async () => null) },
}))
vi.mock('./ProjectChatPanel', () => ({
  default: ({ show, scope, serverLabel }: { show: ProjectGroupShow; scope: { hostKey: string }; serverLabel?: string }) => {
    h.chat.push({ hostKey: scope.hostKey, serverLabel, groupId: show.id })
    return <div data-testid="chat" />
  },
}))
vi.mock('./projects-api', async (orig) => ({
  ...(await orig<typeof import('./projects-api')>()),
  fetchProjectGroupShow: async (scope: { hostKey: string; homeView?: string }, group: string): Promise<ProjectGroupShow> => {
    h.shows.push({ hostKey: scope.hostKey, homeView: scope.homeView ?? null, group })
    const g = h.groups.find((x) => x.id === group) as ProjectGroup
    return {
      ...g,
      members: [
        { workspaceId: 'w1', name: 'Mosaic', path: '/w1', agentName: 'Mosaic', createdAt: 1, sessionAlive: true },
        { workspaceId: 'w2', name: 'Atlas', path: '/w2', agentName: 'Atlas', createdAt: 1, sessionAlive: false },
      ],
      dashboards: [],
      pocWorkspaceId: 'w1',
    }
  },
}))
vi.mock('@/stores/home-projects-live-instance', async (orig) => {
  const real = await orig<typeof import('@/stores/home-projects-live-instance')>()
  const { createHomeProjectsLive } = await import('@/stores/home-projects-live')
  const engine = createHomeProjectsLive({
    label: () => 'studio',
    prepare: async (k) => h.pre[k] ?? null,
    fetchGroups: async () => {
      h.lists += 1
      return h.groups
    },
    fetchCounts: async () => null,
    now: () => h.lists,
  })
  return {
    ...real,
    homeProjectsLive: () => engine,
    homeProjectScopeFor: (hostKey: string) => ({ hostKey, homeView: 'projects', isWindowHost: () => false }),
  }
})

import { AddedProjectView } from './AddedProjectView'
import { useHomeProjectsStore } from '@/stores/home-projects'
import { useHomeServerStore } from '@/components/Settings/ProfilePanel/home-server'
import { homeProjectsLive } from '@/stores/home-projects-live-instance'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore } from '@/stores/connect-host'
import { useRemoteRoomsPreviewStore } from '@/lib/remote-rooms-preview'
import { useToastStore } from '@/stores/toast'

const HOST = 'studio.example'
const ADDR = `g1::${HOST}`

function group(id: string, name: string): ProjectGroup {
  return { id, name, pocWorkspaceId: 'w1', pinned: false, color: null, sortOrder: 0, createdAt: 1, updatedAt: 1, memberCount: 2 }
}

beforeEach(async () => {
  h.pre = {}
  h.groups = [group('g1', 'Launch film')]
  h.shows = []
  h.chat = []
  h.manage.mockReset()
  h.signIn.mockReset()
  h.roomOpen.mockClear()
  h.switchWindow.mockClear()
  h.boot = null
  useRemoteRoomsPreviewStore.setState({ enabled: true })
  useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
  usePageViewStore.setState({ page: 'projects' })
  useHomeProjectsStore.setState({ projects: [{ address: ADDR, label: 'Launch film' }] })
  homeProjectsLive().select(ADDR)
})

afterEach(() => {
  cleanup()
})

async function mountRead(): Promise<void> {
  await act(async () => {
    await homeProjectsLive().refresh([HOST])
  })
  render(<AddedProjectView address={ADDR} />)
}

describe('an added project, opened from Home', () => {
  it('live: read on its own server’s Home project scope; agents, point of contact, the chat on that server', async () => {
    await mountRead()
    await screen.findByText('Mosaic')
    expect(h.shows).toEqual([{ hostKey: HOST, homeView: 'projects', group: 'g1' }])
    expect(screen.getByText('Atlas')).toBeTruthy()
    expect(screen.getByText('2 agents · Point of contact: Mosaic')).toBeTruthy()
    expect(h.chat.at(-1)).toEqual({ hostKey: HOST, serverLabel: 'studio', groupId: 'g1' })
  })

  it('no settings or admin controls; "Manage on <server>" switches the window there', async () => {
    await mountRead()
    await screen.findByText('Mosaic')
    expect(screen.queryByRole('button', { name: /Project settings|New dashboard|Layout/ })).toBeNull()
    const manage = screen.getByRole('button', { name: 'Manage on studio. The window switches to studio' })
    expect(manage.getAttribute('title')).toBe('Open this project on studio: the window switches there')
    fireEvent.click(manage)
    expect(h.manage).toHaveBeenCalledWith(HOST)
  })

  it('renamed on its server: its name shows and the saved label follows', async () => {
    h.groups = [group('g1', 'Launch')]
    await mountRead()
    await screen.findByText('Mosaic')
    expect(screen.getByRole('heading', { name: 'Launch' })).toBeTruthy()
    await waitFor(() => expect(useHomeProjectsStore.getState().projects).toEqual([{ address: ADDR, label: 'Launch' }]))
  })

  it('removed on its server: its card, and Remove from Home takes only your item off', async () => {
    h.groups = [group('g9', 'Other')]
    await mountRead()
    expect(screen.getByText('This project was removed from studio')).toBeTruthy()
    expect(screen.getByText('Last seen on studio')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /Manage on/ })).toBeNull()
    expect(h.shows).toEqual([])
    fireEvent.click(screen.getByRole('button', { name: 'Remove from Home' }))
    expect(useHomeProjectsStore.getState().projects).toEqual([])
    expect(homeProjectsLive().store.getState().selected).toBeNull()
  })

  it('its server isn’t saved on this computer: says so and offers to add it; never Remove as the way out', async () => {
    h.pre = { [HOST]: { state: 'not-saved', detail: 'Not saved on this computer' } }
    const { useSettingsStore } = await import('@/stores/settings')
    const { useAddServerFocusStore } = await import('@/stores/add-server-focus')
    const open = vi.spyOn(useSettingsStore.getState(), 'openSettings')
    const focus = vi.spyOn(useAddServerFocusStore.getState(), 'requestAddServerFocus')
    await mountRead()
    expect(screen.getByText('studio isn’t saved on this computer')).toBeTruthy()
    expect(screen.queryByText(/removed/)).toBeNull()
    expect(screen.queryByRole('button', { name: 'Remove from Home' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Add studio and sign in' }))
    expect(open).toHaveBeenCalledWith('connections')
    expect(focus).toHaveBeenCalledTimes(1)
    expect(h.shows).toEqual([])
    expect(h.chat).toEqual([])
    open.mockRestore()
    focus.mockRestore()
  })

  it('the chat closes and opens again: its × folds it, the bar’s Chat brings it back (this computer’s choice)', async () => {
    const { useProjectGroupsStore } = await import('@/stores/project-groups')
    useProjectGroupsStore.setState({ chatCollapsed: true })
    await mountRead()
    await screen.findByText('Mosaic')
    expect(screen.queryByTestId('chat')).toBeNull()
    const chat = screen.getByRole('button', { name: /^Chat/ })
    fireEvent.click(chat)
    expect(useProjectGroupsStore.getState().chatCollapsed).toBe(false)
    expect(await screen.findByTestId('chat')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /^Chat/ })).toBeNull()
    act(() => useProjectGroupsStore.getState().setChatCollapsed(true))
    expect(screen.queryByTestId('chat')).toBeNull()
    useProjectGroupsStore.setState({ chatCollapsed: false })
  })

  it('sign in: that server’s own sign-in; nothing read from it', async () => {
    h.pre = { [HOST]: { state: 'sign-in', detail: 'Sign in to see its projects.' } }
    await mountRead()
    expect(screen.getByText('Sign in to studio to open this project.')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Sign in to studio' }))
    expect(h.signIn).toHaveBeenCalledWith(HOST)
    expect(h.shows).toEqual([])
    expect(h.chat).toEqual([])
  })

  it('no access: says so, and offers Remove from Home', async () => {
    h.pre = { [HOST]: { state: 'no-access', detail: 'below Member' } }
    await mountRead()
    expect(screen.getByText('Your login on studio can’t open this project.')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Remove from Home' })).toBeTruthy()
  })

  it('offline: its card with Retry, which reads that server again', async () => {
    h.pre = { [HOST]: { state: 'offline', detail: 'no answer' } }
    await mountRead()
    expect(screen.getByText('studio is offline. Retrying…')).toBeTruthy()
    expect(screen.getByText('studio is offline')).toBeTruthy()
    h.pre = {}
    const before = h.lists
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    })
    await waitFor(() => expect(h.lists).toBeGreaterThan(before))
    await screen.findByText('Mosaic')
  })

  it('taken off Home elsewhere: nothing stays open', async () => {
    await mountRead()
    await screen.findByText('Mosaic')
    act(() => {
      useHomeProjectsStore.setState({ projects: [] })
    })
    expect(homeProjectsLive().store.getState().selected).toBeNull()
  })

  it('Open in Chats: the agent’s room on Home, on its own server; the window never switches', async () => {
    await mountRead()
    await screen.findByText('Mosaic')
    fireEvent.click(screen.getByRole('button', { name: 'Open Mosaic in Chats, on Home' }))
    expect(usePageViewStore.getState().page).toBe('home')
    expect(h.roomOpen).toHaveBeenCalledTimes(1)
    const [row, hostKey] = h.roomOpen.mock.calls[0] as unknown as [{ address: string; workspaceId: string }, string]
    expect(hostKey).toBe(HOST)
    expect(row).toMatchObject({ address: `mosaic::${HOST}`, workspaceId: 'w1' })
    expect(h.switchWindow).not.toHaveBeenCalled()
    expect(useConnectHostStore.getState().activeHost).toBe('local')
  })

  it('Open in Chats on a server too old for rooms: says why, never switches the window', async () => {
    h.boot = { version: '0.1.0', view: 'full' }
    await mountRead()
    await screen.findByText('Mosaic')
    fireEvent.click(screen.getByRole('button', { name: 'Open Atlas in Chats, on Home' }))
    expect(h.roomOpen).not.toHaveBeenCalled()
    expect(h.switchWindow).not.toHaveBeenCalled()
    expect(useToastStore.getState().toasts.at(-1)?.message).toBe('Update studio to open its agents on Home.')
    expect(usePageViewStore.getState().page).toBe('projects')
  })

  it('one of your home server’s projects (not a Homes item): opens, with nothing to remove or relabel', async () => {
    useHomeProjectsStore.setState({ projects: [] })
    useHomeServerStore.setState({ choice: HOST })
    useConnectHostStore.setState({
      activeHost: 'local',
      hosts: [{ id: 's', label: 'studio', hostname: HOST, port: 443, secure: true, token: 't', username: 'zoe', remember: false, lastConnectedAt: null }],
    } as never)
    h.groups = [group('g1', 'Launch')]
    homeProjectsLive().select(ADDR)
    await mountRead()
    await screen.findByText('Mosaic')
    expect(screen.getByRole('heading', { name: 'Launch' })).toBeTruthy()
    expect(homeProjectsLive().store.getState().selected).toBe(ADDR)
    expect(useHomeProjectsStore.getState().projects).toEqual([])
    useHomeServerStore.setState({ choice: null })
  })
})
