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
import type { HomeServerPrep } from '@/stores/home-tickets-instance'

const h = vi.hoisted(() => ({
  pre: {} as Record<string, HomeServerPrep | null>,
  groups: [] as ProjectGroup[],
  shows: [] as Array<{ hostKey: string; homeView: string | null; group: string }>,
  chat: [] as Array<{ hostKey: string; serverLabel: string | undefined; groupId: string }>,
  manage: vi.fn(),
  signIn: vi.fn(),
  lists: 0,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/components/Home/room/RoomFailure', () => ({
  roomFailureActions: (hostKey: string) => ({ signIn: () => h.signIn(hostKey), retry: vi.fn(), openServer: vi.fn() }),
}))
vi.mock('./HomeProjectsNav', () => ({ manageOnServer: (k: string) => h.manage(k) }))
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
vi.mock('@/stores/home-projects-live-instance', async () => {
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
    homeProjectsLive: () => engine,
    homeProjectScopeFor: (hostKey: string) => ({ hostKey, homeView: 'projects', isWindowHost: () => false }),
  }
})

import { AddedProjectView } from './AddedProjectView'
import { useHomeProjectsStore } from '@/stores/home-projects'
import { homeProjectsLive } from '@/stores/home-projects-live-instance'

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
})
