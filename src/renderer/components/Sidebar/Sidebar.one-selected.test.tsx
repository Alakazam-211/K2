// @vitest-environment jsdom
//
// The Agents nav lights one row: the one whose view the main area shows.
// A Grok Bot chat (or a Home chat) covers the active workspace's room while
// the workspace stays active behind it; the agent row stayed lit beside the
// Grok Bot's own row, two rows selected at once (0.47.5). The real Agents
// nav is rendered; its row leaves are stubbed as in
// nav-selected-dividers.test.tsx.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/lib/context-menu', () => ({ showContextMenu: vi.fn(async () => null) }))
vi.mock('@/stores/activity', () => ({
  useActivity: () => 'idle',
  workspaceDisplay: () => 'idle',
  projectHasUnseen: () => false,
}))
vi.mock('@/components/AgentStatus/useAgentStatus', () => ({
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('@/hooks/useGit', () => ({ useGitInfo: () => ({ data: undefined }) }))
vi.mock('./ProjectAvatar', () => ({ default: () => <span /> }))
vi.mock('@/components/Presence/PresenceWorkspaceAvatars', () => ({ default: () => null }))
vi.mock('./NavProjectTags', () => ({ NavProjectTags: () => null }))
vi.mock('./ActiveBar', () => ({ default: () => null }))
vi.mock('./ResizeHandle', () => ({ default: () => null }))
vi.mock('./WorktreeDialog', () => ({ default: () => null }))
vi.mock('@/components/GrokBots/GrokBotRows', () => ({ GrokBotSidebarSection: () => null }))
vi.mock('@/stores/grokbots', async () => {
  const { create } = await import('zustand')
  const useGrokBotsStore = create<{ open: { hostKey: string; agentId: string } | null }>(() => ({ open: null }))
  return { useGrokBotsStore, closeGrokChat: () => useGrokBotsStore.setState({ open: null }) }
})
vi.mock('@/stores/home-chat', async () => {
  const { create } = await import('zustand')
  const useHomeChatStore = create<{ open: { kind: string; hostKey: string; ext: string; address: string } | null }>(() => ({ open: null }))
  return { useHomeChatStore, closeHomeChat: () => useHomeChatStore.setState({ open: null }) }
})

vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  const useProjectsStore = create<{
    projects: unknown[]
    activeProjectId: string | null
    activeWorkspaceId: string | null
    setActiveWorkspace: (projectId: string, workspaceId: string) => void
    reorderProjects: () => Promise<void>
    fetchProjects: () => Promise<void>
  }>((set) => ({
    projects: [],
    activeProjectId: null,
    activeWorkspaceId: null,
    setActiveWorkspace: (projectId, workspaceId) => set({ activeProjectId: projectId, activeWorkspaceId: workspaceId }),
    reorderProjects: async () => undefined,
    fetchProjects: async () => undefined,
  }))
  return { useProjectsStore }
})

vi.mock('@/stores/focus-groups', async () => {
  const { create } = await import('zustand')
  const useFocusGroupsStore = create(() => ({
    focusGroups: [],
    activeFocusGroupId: null,
    focusGroupsEnabled: false,
    setActiveFocusGroup: () => undefined,
  }))
  return { useFocusGroupsStore }
})

import Sidebar from './Sidebar'
import { useProjectsStore } from '@/stores/projects'
import { useGrokBotsStore } from '@/stores/grokbots'
import { useHomeChatStore } from '@/stores/home-chat'

type StoreProject = ReturnType<typeof useProjectsStore.getState>['projects'][number]

function proj(id: string): StoreProject {
  return {
    id,
    name: `Agent ${id}`,
    path: `/w/${id}`,
    color: '#61afef',
    pinned: 0,
    focusGroupId: null,
    iconUrl: null,
    handle: id,
    workspaces: [{ id: `ws-${id}`, type: 'main', navVisible: 0 }],
  } as unknown as StoreProject
}

/** The names of the rows painted selected (aria-current). */
function selected(): string[] {
  return Array.from(document.querySelectorAll('[data-agent-row][aria-current="true"]')).map(
    (el) => (el.textContent ?? '').match(/Agent \w+/)?.[0] ?? '?',
  )
}

function row(name: string): HTMLElement {
  const el = Array.from(document.querySelectorAll<HTMLElement>('[data-agent-row]')).find((r) => r.textContent?.includes(name))
  if (!el) throw new Error(`no row for ${name}`)
  return el
}

beforeEach(() => {
  localStorage.clear()
  useGrokBotsStore.setState({ open: null })
  useHomeChatStore.setState({ open: null })
  useProjectsStore.setState({ projects: ['a', 'b'].map(proj), activeProjectId: 'a', activeWorkspaceId: 'ws-a' })
})
afterEach(() => cleanup())

describe('Agents nav: one selected row', () => {
  it('a Grok Bot chat picked after an agent: the agent row is no longer selected', () => {
    render(<Sidebar />)
    expect(selected()).toEqual(['Agent a'])
    act(() => useGrokBotsStore.setState({ open: { hostKey: 'local', agentId: 'bot-1' } }))
    // The workspace stays active behind the chat; its row must not light.
    expect(useProjectsStore.getState().activeProjectId).toBe('a')
    expect(selected()).toEqual([])
  })

  it('an agent picked after a Grok Bot chat: only that agent is selected', () => {
    render(<Sidebar />)
    act(() => useGrokBotsStore.setState({ open: { hostKey: 'local', agentId: 'bot-1' } }))
    fireEvent.click(row('Agent b'))
    expect(useGrokBotsStore.getState().open).toBeNull()
    expect(selected()).toEqual(['Agent b'])
  })

  it('a Home chat on screen covers the agent row the same way', () => {
    render(<Sidebar />)
    act(() => useHomeChatStore.setState({ open: { kind: 'person', hostKey: 'local', ext: 'k2:owner', address: 'k2:owner::local' } }))
    expect(selected()).toEqual([])
    fireEvent.click(row('Agent a'))
    expect(selected()).toEqual(['Agent a'])
  })
})
