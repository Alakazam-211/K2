// @vitest-environment jsdom
// Home → Projects nav (H4; K2 Design's spec §2.1, §2.3): this server's
// projects under its name, then "Added" (your projects from other servers,
// each with its server's tag and counts, or Removed, or dimmed when its
// server didn't answer), reorder by keys with an announcement, the row's
// menu, and the "Add from another server" foot. Labels are plain text.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import React from 'react'
import type { ProjectGroup } from './projects-api'
import type { HomeServerPrep } from '@/stores/home-tickets-instance'

const h = vi.hoisted(() => ({
  menu: null as string | null,
  menuItems: [] as string[],
  openServer: vi.fn(),
  pre: {} as Record<string, HomeServerPrep | null>,
  lists: {} as Record<string, ProjectGroup[]>,
  homeMode: true,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/context-menu', () => ({
  showContextMenu: vi.fn(async (items: Array<{ id: string; label: string }>) => {
    h.menuItems = items.map((i) => i.label).filter(Boolean)
    return h.menu
  }),
}))
vi.mock('@/components/Home/room/RoomFailure', () => ({
  roomFailureActions: (hostKey: string) => ({ signIn: vi.fn(), retry: vi.fn(), openServer: () => h.openServer(hostKey) }),
}))
vi.mock('@/lib/home-page-mode', () => ({ useHomePageMode: () => h.homeMode }))
vi.mock('./AddProjectsPicker', () => ({
  AddProjectsPicker: ({ onClose }: { onClose: () => void }) => (
    <div role="dialog" aria-label="picker stub">
      <button type="button" onClick={onClose}>
        close stub
      </button>
    </div>
  ),
}))
vi.mock('@/stores/home-projects-live-instance', async (orig) => {
  const real = await orig<typeof import('@/stores/home-projects-live-instance')>()
  const { createHomeProjectsLive } = await import('@/stores/home-projects-live')
  const engine = createHomeProjectsLive({
    label: (k) => k.split('.')[0],
    prepare: async (k) => h.pre[k] ?? null,
    fetchGroups: async (k) => h.lists[k] ?? [],
    fetchCounts: async (k): Promise<Record<string, { unread: number; waiting: number; muted: boolean }>> =>
      k === 'studio.example' ? { g1: { unread: 4, waiting: 2, muted: false } } : {},
    now: () => 1,
  })
  return {
    ...real,
    homeProjectsLive: () => engine,
    homeServerLabel: (k: string) => (k === 'local' ? 'This computer' : k.split('.')[0]),
  }
})

import { HomeAddedSection } from './HomeProjectsNav'
import ProjectNav, { ProjectNavRail } from './ProjectNav'
import type { ConnectHost } from '@/stores/connect-host'
import { useHomeProjectsStore } from '@/stores/home-projects'
import { homeProjectsLive } from '@/stores/home-projects-live-instance'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { useConnectHostStore } from '@/stores/connect-host'
import { useToastStore } from '@/stores/toast'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
// jsdom has no CSS.escape (every browser the app runs in does).
if (typeof globalThis.CSS === 'undefined' || typeof globalThis.CSS.escape !== 'function') {
  ;(globalThis as { CSS?: unknown }).CSS = { escape: (v: string) => v.replace(/["\\]/g, '\\$&') }
}
if (typeof globalThis.requestAnimationFrame !== 'function') {
  globalThis.requestAnimationFrame = (cb: FrameRequestCallback): number => setTimeout(() => cb(0), 0) as unknown as number
}

function group(id: string, name: string, memberCount = 3): ProjectGroup {
  return { id, name, pocWorkspaceId: null, pinned: false, color: null, sortOrder: 0, createdAt: 1, updatedAt: 1, memberCount }
}

beforeEach(async () => {
  h.menu = null
  h.menuItems = []
  h.openServer.mockReset()
  h.homeMode = true
  h.pre = { 'lab.example': { state: 'offline', detail: 'no answer' } }
  h.lists = { 'studio.example': [group('g1', 'Launch film')], 'ops.example': [] }
  useHomeProjectsStore.setState({
    projects: [
      { address: 'g1::studio.example', label: 'Launch film' },
      { address: 'g2::lab.example', label: 'Lab notes' },
      { address: 'g3::ops.example', label: 'Gone' },
    ],
  })
  homeProjectsLive().select(null)
  await act(async () => {
    await homeProjectsLive().refresh(['studio.example', 'lab.example', 'ops.example'])
  })
})

afterEach(() => {
  cleanup()
})

const row = (address: string): HTMLElement => document.querySelector(`[data-added-project="${address}"]`) as HTMLElement

describe('the Added section', () => {
  it('each row: its server’s tag; counts while its server answers; Removed; dimmed and no counts when offline', () => {
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    expect(screen.getByRole('region', { name: 'Added' }).querySelector('h3')?.textContent).toBe('Added · drag to reorder')
    const live = row('g1::studio.example')
    expect(live.getAttribute('data-added-state')).toBe('live')
    expect(live.querySelector('[data-home-server-tag]')?.textContent).toContain('studio')
    expect(live.textContent).toContain('4')
    const offline = row('g2::lab.example')
    expect(offline.getAttribute('data-added-state')).toBe('offline')
    expect(offline.textContent).toContain('Lab notes')
    expect(offline.querySelector('[data-unread-badge]')).toBeNull()
    expect(offline.querySelector('[data-home-server-tag]')?.getAttribute('data-server-state')).toBe('offline')
    const gone = row('g3::ops.example')
    expect(gone.getAttribute('data-added-state')).toBe('removed')
    expect(gone.querySelector('[data-added-removed]')?.textContent).toBe('Removed')
  })

  it('a label is plain text: markup shows as words, direction overrides are dropped', () => {
    useHomeProjectsStore.setState({ projects: [{ address: 'g2::lab.example', label: '<img src=x onerror=alert(1)>‮evil' }] })
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    const r = row('g2::lab.example')
    expect(r.querySelector('img')).toBeNull()
    expect(r.textContent).toContain('<img src=x onerror=alert(1)>evil')
    expect(r.textContent).not.toContain('‮')
  })

  it('⌥↓ moves a row and says so in the live region; the order is your Homes order', async () => {
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    fireEvent.keyDown(row('g1::studio.example'), { key: 'ArrowDown', altKey: true })
    expect(useHomeProjectsStore.getState().projects.map((p) => p.address)).toEqual([
      'g2::lab.example',
      'g1::studio.example',
      'g3::ops.example',
    ])
    expect(document.querySelector('[data-home-added-live]')?.textContent).toBe('Launch film moved to 2 of 3')
    // Focus stays on the moved row.
    await waitFor(() => expect(document.activeElement).toBe(row('g1::studio.example')))
    // Without ⌥, arrows do nothing here.
    fireEvent.keyDown(row('g1::studio.example'), { key: 'ArrowDown' })
    expect(useHomeProjectsStore.getState().projects[1].address).toBe('g1::studio.example')
  })

  it('the menu: Open, Move up/down, Manage on <server> ↗, Remove from Home', async () => {
    const onOpen = vi.fn()
    render(<HomeAddedSection selected={null} onOpen={onOpen} />)
    h.menu = 'manage'
    await act(async () => {
      fireEvent.contextMenu(row('g1::studio.example'))
    })
    expect(h.menuItems).toEqual(['Open', 'Move up (⌥↑)', 'Move down (⌥↓)', 'Manage on studio ↗', 'Remove from Home'])
    expect(h.openServer).toHaveBeenCalledWith('studio.example')
    h.menu = 'open'
    await act(async () => {
      fireEvent.contextMenu(row('g1::studio.example'))
    })
    expect(onOpen).toHaveBeenCalled()
    h.menu = 'remove'
    await act(async () => {
      fireEvent.contextMenu(row('g1::studio.example'))
    })
    expect(useHomeProjectsStore.getState().projects.map((p) => p.address)).toEqual(['g2::lab.example', 'g3::ops.example'])
    expect(useToastStore.getState().toasts.at(-1)?.message).toBe('Removed Launch film from your Home.')
  })

  it('a project on your home server (this computer) is never also in Added; moves keep it in its place', async () => {
    useHomeProjectsStore.setState({
      projects: [
        { address: 'g1::studio.example', label: 'Launch film' },
        { address: 'g7::local', label: 'Here already' },
        { address: 'g2::lab.example', label: 'Lab notes' },
        { address: 'g3::ops.example', label: 'Gone' },
      ],
    })
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    expect(row('g7::local')).toBeNull()
    expect(document.querySelectorAll('[data-added-project]')).toHaveLength(3)
    fireEvent.keyDown(row('g1::studio.example'), { key: 'ArrowDown', altKey: true })
    expect(useHomeProjectsStore.getState().projects.map((p) => p.address)).toEqual([
      'g2::lab.example',
      'g7::local',
      'g1::studio.example',
      'g3::ops.example',
    ])
    expect(document.querySelector('[data-home-added-live]')?.textContent).toBe('Launch film moved to 2 of 3')
  })

  it('a row’s tooltip words are also its name (with its counts)', () => {
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    const live = row('g1::studio.example')
    expect(live.getAttribute('title')).toBe('Launch film · 3 agents · on studio')
    expect(live.getAttribute('aria-label')).toBe('Launch film · 3 agents · on studio, 2 waiting, 4 unread')
    expect(row('g3::ops.example').getAttribute('aria-label')).toBe('Gone · removed from ops')
  })

  it('a server by an IPv6 address: its row reads that server (the host half by the one parser)', async () => {
    const v6 = '[fd00::1]:7443'
    h.lists[v6] = [group('g4', 'On v6')]
    useHomeProjectsStore.setState({ projects: [{ address: `g4::${v6}`, label: 'Old name' }] })
    await act(async () => {
      await homeProjectsLive().refresh([v6])
    })
    render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    expect(row(`g4::${v6}`).textContent).toContain('On v6')
    expect(row(`g4::${v6}`).getAttribute('data-added-state')).toBe('live')
  })

  it('nothing added: no section', () => {
    useHomeProjectsStore.setState({ projects: [] })
    const { container } = render(<HomeAddedSection selected={null} onOpen={() => undefined} />)
    expect(container.querySelector('[data-home-added]')).toBeNull()
  })
})

describe('the Projects nav in Home mode', () => {
  beforeEach(() => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] } as never)
    useProjectGroupsStore.setState({ groups: [group('h1', 'Here')], selectedGroupId: 'h1' })
  })

  it('Home: this computer’s rows show counts, as Added rows do; Server mode keeps the dot', async () => {
    const { useUnreadStore } = await import('@/stores/unread')
    useUnreadStore.setState({
      byKey: {
        'project:h1': { kind: 'project', id: 'h1', projectId: null, lastReadSeq: 1, lastSeq: 4, unread: 3, waiting: 1, muted: false, mutedUntil: null },
      },
      total: 3,
      waitingTotal: 1,
      loaded: true,
    } as never)
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    const own = document.querySelector('[data-home-window-projects]') as HTMLElement
    expect(own.querySelector('[data-unread-count]')?.textContent).toBe('3')
    expect(own.querySelector('[data-unread-waiting]')?.textContent).toBe('1')
    cleanup()
    h.homeMode = false
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    expect(document.querySelector('[data-unread-count]')?.textContent).toBe('')
    h.homeMode = true
    useUnreadStore.setState({ byKey: {}, total: 0, waitingTotal: 0 } as never)
  })

  it('this server’s projects under its name, then Added, then the Add foot', () => {
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    const own = document.querySelector('[data-home-window-projects]') as HTMLElement
    expect(own.getAttribute('aria-label')).toBe('This computer')
    expect(own.textContent).toContain('Here')
    expect(document.querySelector('[data-home-added]')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Add from another server' }).getAttribute('aria-haspopup')).toBe('dialog')
  })

  it('opening an added project unselects this server’s; picking one of this server’s closes the added one', () => {
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    fireEvent.click(row('g1::studio.example'))
    expect(homeProjectsLive().store.getState().selected).toBe('g1::studio.example')
    expect(row('g1::studio.example').getAttribute('aria-current')).toBe('true')
    expect(screen.getByText('Here').closest('[aria-current="true"]')).toBeNull()
    fireEvent.click(screen.getByText('Here'))
    expect(homeProjectsLive().store.getState().selected).toBeNull()
  })

  it('the foot opens the picker; closing it gives focus back to the foot', async () => {
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    const foot = screen.getByRole('button', { name: 'Add from another server' })
    fireEvent.click(foot)
    fireEvent.click(screen.getByRole('button', { name: 'close stub' }))
    expect(screen.queryByRole('dialog', { name: 'picker stub' })).toBeNull()
    await waitFor(() => expect(document.activeElement).toBe(foot))
  })

  it('the window on another server: the top section is still your home server’s projects, under its name', async () => {
    const studio: ConnectHost = {
      id: 's',
      label: 'studio',
      hostname: 'studio.example',
      port: 443,
      secure: true,
      token: 'studio-session',
      username: 'zoe',
      remember: false,
      lastConnectedAt: null,
    }
    useConnectHostStore.setState({ activeHost: studio, hosts: [studio] } as never)
    h.lists.local = [group('l1', 'Home one')]
    await act(async () => {
      await homeProjectsLive().refresh(['local'])
    })
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    const top = document.querySelector('[data-home-window-projects]') as HTMLElement
    expect(top.getAttribute('aria-label')).toBe('This computer')
    expect(top.textContent).toContain('Home one')
    // The window's own list (on studio) isn't Home's top section.
    expect(screen.queryByText('Here')).toBeNull()
    // New project would create on the window's server, not home: not offered.
    expect(document.querySelector('[data-new-project]')).toBeNull()
    fireEvent.click(document.querySelector('[data-home-server-project="l1::local"]') as HTMLElement)
    expect(homeProjectsLive().store.getState().selected).toBe('l1::local')
  })

  it('the collapsed rail: Added rows as icons, a dot for unread or waiting, the server in the tooltip', () => {
    render(<ProjectNavRail show={null} canAddAgents onChanged={() => undefined} />)
    const icons = [...document.querySelectorAll('[data-added-rail]')]
    expect(icons.map((i) => i.getAttribute('data-added-rail'))).toEqual(['g1::studio.example', 'g2::lab.example', 'g3::ops.example'])
    const live = icons[0] as HTMLElement
    expect(live.getAttribute('title')).toBe('Launch film · 3 agents · on studio')
    // A dot (no number) for waiting and for unread.
    expect(live.querySelector('[data-unread-badge] [data-unread-waiting]')?.textContent).toBe('')
    // Its server didn't answer: no dot.
    expect(icons[1].querySelector('[data-unread-badge]')).toBeNull()
    fireEvent.click(live)
    expect(homeProjectsLive().store.getState().selected).toBe('g1::studio.example')
    // This server's own projects are still there, above.
    expect(document.querySelector('[data-added-rail-group]')).not.toBeNull()
  })

  it('Server mode: no Added section and no foot', () => {
    h.homeMode = false
    render(<ProjectNav show={null} dashboard={null} canAddAgents onChanged={() => undefined} />)
    expect(document.querySelector('[data-home-added]')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Add from another server' })).toBeNull()
    cleanup()
    render(<ProjectNavRail show={null} canAddAgents onChanged={() => undefined} />)
    expect(document.querySelector('[data-added-rail]')).toBeNull()
  })
})
