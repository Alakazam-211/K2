// @vitest-environment jsdom
// Guided tours ring the drawers by `data-tour` ids. Each of the seven sits
// on exactly one element of its drawer: the four drawer tabs (on the tab
// itself), the Agent drawer and its Permissions section, and the Chats
// drawer's list of past chats.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/lib/daemon-cli', async (orig) => {
  const real = await orig<typeof import('@/lib/daemon-cli')>()
  const answer = async (_scope: unknown, route: string): Promise<unknown> => {
    if (route === 'workspace/agent-display-name') return { display_name: 'Alice' }
    if (route === 'workspace/handle') return { handle: 'alice' }
    if (route === 'chat/custom-names') return {}
    return []
  }
  return { ...real, daemonCliGet: vi.fn(answer), daemonCliPost: vi.fn(async () => ({})), daemonCliPostQuery: vi.fn(async () => ({})) }
})
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))
vi.mock('@/hooks/useTunnelUrls', () => ({ useTunnelUrls: () => ({ status: { running: false, public_url: null } }) }))

import TabbedPanel from './TabbedPanel'
import AgentPanel from '@/components/AgentPanel/AgentPanel'
import ChatHistory from '@/components/ChatHistory/ChatHistory'
import type { PanelTab } from '@/stores/panels'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import type { RoomProjectsStore } from '@/stores/room'
import { useHeartbeatSessionsStore } from '@/stores/heartbeat-sessions'

afterEach(() => cleanup())

function only(id: string): HTMLElement {
  const hits = document.querySelectorAll<HTMLElement>(`[data-tour="${id}"]`)
  expect([id, hits.length]).toEqual([id, 1])
  return hits[0]
}

function drawer(tabs: PanelTab[], side: 'left' | 'right'): void {
  render(
    <TabbedPanel
      tabs={tabs}
      activeTab={tabs[0]}
      onTabChange={() => {}}
      width={280}
      onWidthChange={() => {}}
      resizeSide={side === 'left' ? 'right' : 'left'}
    >
      <div />
    </TabbedPanel>,
  )
}

describe('drawer tour anchors', () => {
  it('each drawer tab carries drawer-tab-<key>, on the tab itself', () => {
    drawer(['files', 'workspace'], 'left')
    drawer(['history', 'agent'], 'right')
    const names: Record<string, string> = {
      'drawer-tab-files': 'Files',
      'drawer-tab-workspace': 'Workspace',
      'drawer-tab-history': 'Chats',
      'drawer-tab-agent': 'Agent',
    }
    for (const [id, label] of Object.entries(names)) {
      const el = only(id)
      expect(el).toBe(screen.getByRole('tab', { name: label }))
    }
  })

  it('the Agent drawer and its Permissions section', () => {
    const p = {
      id: 'p1', name: 'alice', path: '/ws/alice', color: '#3b82f6', iconUrl: null, handle: 'alice', workspaces: [],
      agentsCanManageAgents: 0, agentsCanHireAgents: 0, agentsCanManageVault: 0, agentsCanUseCompute: 0,
      agentsCanOperateCompute: 0, agentsCanManageProjects: 0, agentsCanManageSkin: 0, agentsCanCreateConnections: 0,
      allowRemoteInstruct: 0, dnsManageEnabled: 0, mailManageEnabled: 0, dbAgentAccess: 'off',
    } as unknown as ProjectWithWorkspaces
    useProjectsStore.setState({ projects: [p], fetchProjects: vi.fn(async () => {}) })
    renderInRoom(
      testRoom({ tabs: {}, isPrimary: true, projects: useProjectsStore as unknown as RoomProjectsStore, activeProjectId: p.id }),
      <AgentPanel />,
    )
    const root = only('agent-panel')
    expect(root).toBe(screen.getByTestId('agent-panel'))
    const perms = only('agent-panel-permissions')
    expect(root.contains(perms)).toBe(true)
    // The title and the switches are inside it.
    expect(perms.textContent).toContain('Permissions')
    expect(perms.querySelector('[data-settings-id]')).toBeTruthy()
  })

  it('the Chats drawer: the scrolling list, not the search or a row', () => {
    useHeartbeatSessionsStore.setState({ loadedFor: '/ws/alice', active: [], archived: [], loading: false, lastError: null })
    renderInPrimaryRoom(<ChatHistory projectPath="/ws/alice" />)
    const list = only('chats-list')
    expect(list.className).toContain('overflow-y-auto')
    expect(list.contains(screen.getByRole('textbox', { name: 'Search chats' }))).toBe(false)
    expect(list.closest('[data-chat-row]')).toBeNull()
  })
})
