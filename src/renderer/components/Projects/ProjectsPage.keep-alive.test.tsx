// @vitest-environment jsdom
//
// The Projects page under Settings: opening and closing Settings over it
// hides the page (display:none, so nothing in it takes focus) and parks
// its terminals (PageLiveContext false), but never unmounts it: the
// dashboard is the same one when Settings closes. Never mounted before its
// first visit.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import React, { useContext, useEffect } from 'react'

const h = vi.hoisted(() => ({ dashMounts: 0, live: [] as boolean[] }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/components/TopBar/TopBarUtilities', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div>{children}</div>,
}))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => null }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <>{children}</>,
}))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))
// The dashboard, counting its mounts and recording the page-live flag its
// terminals would read.
vi.mock('./ProjectDashboard', async () => {
  const { PageLiveContext } = await vi.importActual<typeof import('@/contexts/TabVisibilityContext')>(
    '@/contexts/TabVisibilityContext',
  )
  return {
    default: function DashStub() {
      const live = useContext(PageLiveContext)
      h.live.push(live)
      useEffect(() => {
        h.dashMounts++
      }, [])
      return <div data-testid="dashboard-stub" data-live={String(live)} />
    },
  }
})
vi.mock('./DashboardPresetsMenu', () => ({ default: () => null }))
vi.mock('@/components/Feedback/ProjectFeedbackTab', () => ({ ProjectFeedbackTab: () => null }))
const api = vi.hoisted(() => ({ list: vi.fn(), show: vi.fn() }))
vi.mock('./projects-api', async () => {
  const actual = await vi.importActual<typeof import('./projects-api')>('./projects-api')
  return {
    ...actual,
    fetchProjectGroups: api.list,
    fetchProjectGroupShow: api.show,
    fetchProjectGroupMessages: vi.fn(async () => ({ messages: [], truncated: false })),
  }
})

import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import ProjectsPage from './ProjectsPage'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { useSettingsStore } from '@/stores/settings'
import { useUnreadStore } from '@/stores/unread'
import type { ProjectGroup, ProjectGroupShow } from './projects-api'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

const realFetchGroups = useProjectGroupsStore.getState().fetchGroups
const GROUP: ProjectGroup = {
  id: 'g1',
  name: 'Launch',
  pocWorkspaceId: null,
  pinned: false,
  color: null,
  sortOrder: 0,
  createdAt: 1,
  updatedAt: 1,
  memberCount: 0,
  memberWorkspaceIds: [],
}
const MAIN = { id: 'd1', groupId: 'g1', name: 'Main', layoutJson: '{"version":1,"panes":[]}', revision: 1, position: 0, createdAt: 1, updatedAt: 1 }
const SHOW: ProjectGroupShow = { ...GROUP, members: [], dashboards: [MAIN] }

beforeEach(() => {
  h.dashMounts = 0
  h.live = []
  api.list.mockReset()
  api.show.mockReset()
  api.list.mockResolvedValue([GROUP])
  api.show.mockResolvedValue(SHOW)
  usePageViewStore.setState({ page: 'agents' })
  useSettingsStore.setState({ settingsOpen: false })
  useProjectGroupsStore.setState({
    groups: null,
    groupsError: null,
    selectedGroupId: null,
    chatCollapsed: true,
    navCollapsed: false,
    fetchGroups: realFetchGroups,
  })
  useUnreadStore.setState({ byKey: {}, total: 0, waitingTotal: 0, loaded: true })
})

afterEach(() => {
  cleanup()
  useSettingsStore.setState({ settingsOpen: false })
})

const setSettings = (settingsOpen: boolean): void => act(() => useSettingsStore.setState({ settingsOpen }))
const dash = (): HTMLElement => screen.getByTestId('dashboard-stub')
const page = (): HTMLElement => dash().closest('.fixed') as HTMLElement

describe('the kept Projects page under Settings', () => {
  it('is not mounted before its first visit', () => {
    const { container } = render(<ProjectsPage />)
    expect(container.innerHTML).toBe('')
    expect(api.list).not.toHaveBeenCalled()
  })

  it('Settings open and close: hidden and parked meanwhile, the same dashboard after', async () => {
    render(<ProjectsPage />)
    act(() => usePageViewStore.setState({ page: 'projects' }))
    await waitFor(() => expect(dash()).toBeTruthy())
    expect(dash().getAttribute('data-live')).toBe('true')
    setSettings(true)
    expect(page().style.display).toBe('none')
    expect(page().getAttribute('aria-hidden')).toBe('true')
    // Terminals under Settings park (no grids, no drawing).
    expect(dash().getAttribute('data-live')).toBe('false')
    setSettings(false)
    expect(page().style.display).toBe('')
    expect(dash().getAttribute('data-live')).toBe('true')
    expect(h.dashMounts).toBe(1)
  })
})
