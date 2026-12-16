// @vitest-environment jsdom
// The Agent drawer tab (0.46.0): profile image, color,
// agent name + handle, permission switches — live, through the same
// controls and routes as Settings → Workspaces → Agent. Editable in the
// window's own room; read-only for a room on another server; switches
// follow the route floors for the viewer's role.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'

type Json = Record<string, unknown>
type Call = { host: string; route: string; body: Json }

const cli = vi.hoisted(() => ({
  names: {} as Record<string, string>,
  handles: {} as Record<string, string>,
  gets: [] as Call[],
  posts: [] as Call[],
}))
const identity = vi.hoisted(() => ({ handlers: [] as Array<{ host: string; fn: (e: unknown) => void }> }))
const role = vi.hoisted(() => ({ value: 'owner' as 'owner' | 'admin' | 'member' | null }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

vi.mock('@/lib/daemon-cli', async (orig) => {
  const real = await orig<typeof import('@/lib/daemon-cli')>()
  const answer = (route: string, host: string): unknown => {
    if (route === 'workspace/agent-display-name') return { display_name: cli.names[host] }
    if (route === 'workspace/handle') return { handle: cli.handles[host] }
    if (route === 'workspace/set-handle') return { handle: 'corvina-prime' }
    return { ok: true }
  }
  return {
    ...real,
    daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string, body: Json = {}) => {
      cli.gets.push({ host: scope.hostKey, route, body })
      // The admin-agent row's read (only where the scope lists admin-agents-v1).
      if (route === 'admin-agent/list') return { ok: true, agents: [{ workspace: 'p1', direct: [] }] }
      if (route !== 'workspace/agent-display-name' && route !== 'workspace/handle') {
        throw new Error(`unexpected GET ${route}`)
      }
      return answer(route, scope.hostKey)
    }),
    daemonCliPost: vi.fn(async (scope: { hostKey: string }, route: string, body: Json = {}) => {
      cli.posts.push({ host: scope.hostKey, route, body })
      return answer(route, scope.hostKey)
    }),
    daemonCliPostQuery: vi.fn(async (scope: { hostKey: string }, route: string, body: Json = {}) => {
      cli.posts.push({ host: scope.hostKey, route, body })
      return answer(route, scope.hostKey)
    }),
  }
})

vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onAgentIdentityChanged: (scope: { hostKey: string }, fn: (e: unknown) => void) => {
    const entry = { host: scope.hostKey, fn }
    identity.handlers.push(entry)
    return () => {
      identity.handlers = identity.handlers.filter((h) => h !== entry)
    }
  },
}))

vi.mock('@/components/Presence/PresenceKickButton', () => ({
  fetchViewerRole: vi.fn(async () => role.value),
}))

vi.mock('@/hooks/useTunnelUrls', () => ({
  useTunnelUrls: () => ({ status: { running: true, public_url: 'https://rosita.k2.dev' } }),
}))

import AgentPanel from './AgentPanel'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { fakeScope } from '@/test-utils/fake-scope'
import type { RoomProjectsStore } from '@/stores/room'
import { DRAWER_SECTION_LABEL } from '@/components/WorkspacePanel/drawer-section'

const PRIMARY_HOST = primaryScope().hostKey

function project(over: Partial<ProjectWithWorkspaces> = {}): ProjectWithWorkspaces {
  return {
    id: 'p1',
    name: 'corvina',
    path: '/ws/corvina',
    color: '#3b82f6',
    iconUrl: null,
    handle: 'corvina',
    workspaces: [],
    agentsCanManageAgents: 0,
    agentsCanHireAgents: 0,
    agentsCanManageVault: 0,
    agentsCanUseCompute: 0,
    agentsCanOperateCompute: 0,
    agentsCanManageProjects: 1,
    agentsCanManageSkin: 0,
    agentsCanCreateConnections: 0,
    allowRemoteInstruct: 0,
    dnsManageEnabled: 0,
    mailManageEnabled: 0,
    dbAgentAccess: 'off',
    ...over,
  } as ProjectWithWorkspaces
}

const fetchProjects = vi.fn(async () => {})

function renderPrimary(p: ProjectWithWorkspaces = project()): void {
  useProjectsStore.setState({ projects: [p], fetchProjects })
  const room = testRoom({
    tabs: {},
    isPrimary: true,
    projects: useProjectsStore as unknown as RoomProjectsStore,
    activeProjectId: p.id,
  })
  renderInRoom(room, <AgentPanel />)
}

function sw(id: string): HTMLButtonElement {
  const el = document.querySelector(`[data-settings-id="${id}"]`)
  if (!(el instanceof HTMLButtonElement)) throw new Error(`no switch ${id}`)
  return el
}

const ADMIN_SWITCHES = [
  'projects.allow-remote-instruct',
  'projects.dns-manage-enabled',
  'projects.mail-manage-enabled',
  // db_agent_access: the daemon refuses a Member (workspace_routes
  // AGENT_SWITCH_FIELDS), so the drawer locks it at Admin too.
  'projects.db-agent-create',
  'projects.agents-can-manage-agents',
  'projects.agents-can-hire-agents',
  'projects.agents-can-manage-vault',
  'projects.agents-can-use-compute',
  'projects.agents-can-manage-projects',
  'projects.agents-can-create-connections',
]
const ALL_SWITCHES = [
  ...ADMIN_SWITCHES,
  'projects.agents-can-manage-skin',
  'projects.agents-can-operate-compute',
]

beforeEach(() => {
  cli.names = { [PRIMARY_HOST]: 'Corvina', 'b.k2.dev': 'Bixby Bot' }
  cli.handles = { [PRIMARY_HOST]: 'corvina', 'b.k2.dev': 'bixby' }
  cli.gets = []
  cli.posts = []
  identity.handlers = []
  role.value = 'owner'
  fetchProjects.mockClear()
})

afterEach(() => {
  cleanup()
})

describe('Agent tab: a local agent (the window’s room)', () => {
  it('shows the four sections in Rosita’s order, filled from the daemon', async () => {
    renderPrimary()
    const sections = Array.from(document.querySelectorAll('section')).map((s) => s.getAttribute('aria-label'))
    expect(sections).toEqual(['Profile image', 'Color', 'Agent name and handle', 'Permissions'])

    await waitFor(() => expect((screen.getByLabelText('Agent Name') as HTMLInputElement).value).toBe('Corvina'))
    await waitFor(() => expect((screen.getByLabelText('Agent handle') as HTMLInputElement).value).toBe('corvina'))
    expect(screen.getByText('corvina::rosita.k2.dev')).toBeTruthy()
    expect(screen.getByTestId('agent-picture-tile')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Detect' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Upload' })).toBeTruthy()
    expect(screen.queryByTestId('agent-panel-readonly-note')).toBeNull()

    await waitFor(() => expect(document.querySelector('[data-settings-id="projects.agents-can-operate-compute"]')).not.toBeNull())
    for (const id of ALL_SWITCHES) {
      expect([id, sw(id).disabled]).toEqual([id, false])
    }
    // Compact rows: the long Settings descriptions are hidden in the drawer.
    expect(screen.getByText('Let this agent manage its sidecars')).toBeTruthy()
    expect(screen.getByText('Let this agent hire agents')).toBeTruthy()
    const desc = screen.getByText(/It can open and stop sidecars, its helper agents/)
    expect(desc.className).toContain('hidden')
  })

  it('reads name and handle from the room’s server', async () => {
    renderPrimary()
    await waitFor(() => expect(cli.gets.map((g) => g.route)).toContain('workspace/handle'))
    expect(cli.gets.every((g) => g.host === PRIMARY_HOST)).toBe(true)
    // The admin-agent row's list read is server-wide; the identity reads name the agent.
    const identityGets = cli.gets.filter((g) => g.route.startsWith('workspace/'))
    expect(identityGets.every((g) => g.body.project === '/ws/corvina')).toBe(true)
  })

  it('a rename saves through workspace/set-agent-display-name', async () => {
    renderPrimary()
    const input = screen.getByLabelText('Agent Name') as HTMLInputElement
    await waitFor(() => expect(input.value).toBe('Corvina'))
    fireEvent.change(input, { target: { value: 'Corvina Prime' } })
    fireEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'workspace/set-agent-display-name',
        body: { project: '/ws/corvina', name: 'Corvina Prime' },
      }),
    )
  })

  it('an invalid name shows the shared validation copy and sends nothing', async () => {
    renderPrimary()
    const input = screen.getByLabelText('Agent Name') as HTMLInputElement
    await waitFor(() => expect(input.value).toBe('Corvina'))
    fireEvent.change(input, { target: { value: 'a/b' } })
    fireEvent.click(screen.getByRole('button', { name: 'Save' }))
    expect(screen.getByText("Display name must not contain '/'.")).toBeTruthy()
    expect(cli.posts).toEqual([])
  })

  it('a handle change asks first, then saves through workspace/set-handle', async () => {
    const confirm = vi.fn(async (_opts: unknown) => true)
    useConfirmDialogStore.setState({ confirm })
    renderPrimary()
    const input = screen.getByLabelText('Agent handle') as HTMLInputElement
    await waitFor(() => expect(input.value).toBe('corvina'))
    fireEvent.change(input, { target: { value: 'corvina-prime' } })
    fireEvent.click(screen.getByRole('button', { name: 'Change…' }))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'workspace/set-handle',
        body: { project: '/ws/corvina', handle: 'corvina-prime' },
      }),
    )
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(confirm.mock.calls[0][0]).toMatchObject({ title: 'Change agent handle?', confirmLabel: 'Change agent handle' })
  })

  it('a cancelled handle change sends nothing', async () => {
    useConfirmDialogStore.setState({ confirm: vi.fn(async () => false) })
    renderPrimary()
    const input = screen.getByLabelText('Agent handle') as HTMLInputElement
    await waitFor(() => expect(input.value).toBe('corvina'))
    fireEvent.change(input, { target: { value: 'other' } })
    fireEvent.click(screen.getByRole('button', { name: 'Change…' }))
    await act(async () => {})
    expect(cli.posts.filter((p) => p.route === 'workspace/set-handle')).toEqual([])
  })

  it('a color swatch paints at once and saves through projects/update', async () => {
    renderPrimary()
    fireEvent.click(screen.getByRole('button', { name: 'Color #ef4444' }))
    expect(useProjectsStore.getState().projects[0].color).toBe('#ef4444')
    await waitFor(() =>
      expect(cli.posts).toContainEqual({ host: PRIMARY_HOST, route: 'projects/update', body: { id: 'p1', color: '#ef4444' } }),
    )
  })

  // The drawer's picture and swatches were plain squares.
  // They take the house shapes: the picture is an avatar (a circle in Glass,
  // Terminal's surface cut sized to the tile, as ProjectAvatar), the swatches
  // are the Settings swatch (a pill in Glass, Terminal's chip cut), with the
  // selected check and the shared focus ring instead of a square ring.
  it('the picture and swatches use the house avatar and swatch shapes', () => {
    renderPrimary(project({ iconUrl: 'data:image/png;base64,AAAA' }))
    const tile = screen.getByTestId('agent-picture-tile')
    expect(tile.hasAttribute('data-k2-avatar')).toBe(true)
    expect(tile.getAttribute('data-k2-chamfer')).toBe('surface')
    expect(tile.style.getPropertyValue('--k2-ch-cut')).toBe('5px')
    expect(tile.style.getPropertyValue('--k2-ch-bw')).toBe('2px')

    const swatches = screen.getAllByRole('button', { name: /^Color #/ })
    expect(swatches).toHaveLength(8)
    for (const s of swatches) {
      expect(s.getAttribute('data-k2-chamfer')).toBe('chip')
      expect(s.className).toContain('rounded-[var(--radius-pill)]')
      expect(s.className).toContain('k2-focus')
      expect(s.className).not.toMatch(/\bring-/)
    }
    const picked = screen.getByRole('button', { name: 'Color #3b82f6' })
    expect(picked.getAttribute('aria-pressed')).toBe('true')
    expect(picked.querySelector('svg')).not.toBeNull()
    const other = screen.getByRole('button', { name: 'Color #ef4444' })
    expect(other.getAttribute('aria-pressed')).toBe('false')
    expect(other.querySelector('svg')).toBeNull()
  })

  // The hex field is the Settings card's field (one element for both): the
  // shared <Input> with its height, focus ring and cut, the same invalid mark
  // and line; only the width is the drawer's.
  it('the hex field is the shared field, and a bad value is marked like the Settings card', () => {
    renderPrimary()
    const field = screen.getByLabelText('Custom color (hex or rgb)') as HTMLInputElement
    expect(field.getAttribute('data-k2-chamfer')).toBe('control')
    expect(field.className).toContain('k2-focus')
    expect(field.className).toContain('type-control')
    expect(field.className).toContain('rounded-[var(--radius-field)]')
    expect(field.className).toContain('w-[7.5rem]')
    expect(field.className).not.toContain('font-mono')
    expect(field.className).not.toContain('text-[11px]')
    expect(field.hasAttribute('aria-invalid')).toBe(false)

    field.focus()
    fireEvent.change(field, { target: { value: 'not a color' } })
    fireEvent.keyDown(field, { key: 'Enter' })
    expect(field.getAttribute('aria-invalid')).toBe('true')
    expect(field.className).toContain('!border-[var(--color-status-error-soft)]')
    expect(screen.getByRole('alert').textContent).toBe('Enter a hex color or an rgb() value.')
    // The line appears without remounting the field, so focus stays.
    expect(screen.getByLabelText('Custom color (hex or rgb)')).toBe(field)
    expect(document.activeElement).toBe(field)
    expect(cli.posts.filter((p) => p.route === 'projects/update')).toEqual([])

    fireEvent.change(field, { target: { value: 'rgb(239, 68, 68)' } })
    expect(field.hasAttribute('aria-invalid')).toBe(false)
    expect(screen.queryByRole('alert')).toBeNull()
    fireEvent.keyDown(field, { key: 'Enter' })
    expect(useProjectsStore.getState().projects[0].color).toBe('#ef4444')
    expect(field.value).toBe('')
  })

  it('a letter tile has no edge, so the cut draws no diagonal', () => {
    renderPrimary()
    const tile = screen.getByTestId('agent-picture-tile')
    expect(tile.hasAttribute('data-k2-avatar')).toBe(true)
    expect(tile.style.getPropertyValue('--k2-ch-bw')).toBe('0px')
  })

  it('Remove clears the picture through projects/clear-icon', async () => {
    renderPrimary(project({ iconUrl: 'data:image/png;base64,AAAA' }))
    fireEvent.click(screen.getByRole('button', { name: 'Remove' }))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({ host: PRIMARY_HOST, route: 'projects/clear-icon', body: { projectId: 'p1' } }),
    )
    await waitFor(() => expect(fetchProjects).toHaveBeenCalledTimes(1))
  })

  it('Detect asks the daemon for the picture through projects/detect-icon', async () => {
    renderPrimary()
    fireEvent.click(screen.getByRole('button', { name: 'Detect' }))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({ host: PRIMARY_HOST, route: 'projects/detect-icon', body: { projectId: 'p1' } }),
    )
  })

  it('a permission switch flips at once and writes its route', async () => {
    renderPrimary()
    fireEvent.click(sw('projects.agents-can-manage-agents'))
    expect(useProjectsStore.getState().projects[0].agentsCanManageAgents).toBe(1)
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'agent-access/set',
        body: { workspace: '/ws/corvina', toggle: 'agents_manage', value: true },
      }),
    )
    // Hiring is its own switch (0.46.12): the sidecars one left it off.
    expect(useProjectsStore.getState().projects[0].agentsCanHireAgents).toBe(0)
    expect(sw('projects.agents-can-hire-agents').getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw('projects.agents-can-hire-agents'))
    expect(useProjectsStore.getState().projects[0].agentsCanHireAgents).toBe(1)
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'agent-access/set',
        body: { workspace: '/ws/corvina', toggle: 'agents_hire', value: true },
      }),
    )
    fireEvent.click(sw('projects.mail-manage-enabled'))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'mail-manage',
        body: { project: '/ws/corvina', enable: 1 },
      }),
    )
    // "Build and run Apps" (switch 1, prd-agent-app-permissions-v1): the
    // owner turns it on through the one writer.
    await waitFor(() => expect(sw('projects.agents-can-manage-skin').disabled).toBe(false))
    fireEvent.click(sw('projects.agents-can-manage-skin'))
    await waitFor(() =>
      expect(cli.posts).toContainEqual({
        host: PRIMARY_HOST,
        route: 'agent-access/set',
        body: { workspace: '/ws/corvina', toggle: 'apps_build', value: true },
      }),
    )
  })

  it('a rename from another client repaints the name (unsaved edits stay)', async () => {
    renderPrimary()
    const input = screen.getByLabelText('Agent Name') as HTMLInputElement
    await waitFor(() => expect(input.value).toBe('Corvina'))
    const hs = identity.handlers.filter((h) => h.host === PRIMARY_HOST)
    expect(hs.length).toBeGreaterThan(0)
    act(() => {
      for (const h of hs) {
        h.fn({ projectId: 'p1', workspacePath: '/ws/corvina', name: 'corvina', displayName: 'Corvina II', handle: 'corvina', fields: ['displayName'] })
      }
    })
    expect(input.value).toBe('Corvina II')
  })
})

describe('Agent tab: the admin-agent switch', () => {
  // Settings' row (AgentAdminAgentToggle), compact, at the top of
  // Permissions, carrying the workspace tour's anchor.
  function renderWithAdminAgents(over: Partial<ServerScope> = {}): void {
    const p = project()
    useProjectsStore.setState({ projects: [p], fetchProjects })
    const base = primaryScope()
    const scope = Object.assign(Object.create(base) as ServerScope, {
      serverSupports: (f: string) => f === 'admin-agents-v1' || base.serverSupports(f as never),
      ...over,
    })
    const room = testRoom({
      tabs: {},
      isPrimary: true,
      projects: useProjectsStore as unknown as RoomProjectsStore,
      activeProjectId: p.id,
      scope,
    })
    renderInRoom(room, <AgentPanel />)
  }

  it('is the first permission row, with the tour anchor, while the server lists admin-agents-v1', async () => {
    renderWithAdminAgents()
    const row = await waitFor(() => {
      const el = document.querySelector('[data-tour="agent-panel-admin-agent"]')
      if (!el) throw new Error('no admin-agent row')
      return el
    })
    const perms = document.querySelector('[data-tour="agent-panel-permissions"]')!
    expect(perms.contains(row)).toBe(true)
    const first = perms.querySelector('[data-settings-id]')
    expect(first?.getAttribute('data-settings-id')).toBe('projects.admin-agent')
    await waitFor(() => expect(row.querySelector('[role="switch"]')?.getAttribute('aria-checked')).toBe('true'))
    // The drawer's own words (Settings calls the row by its name).
    expect(row.querySelector('[role="switch"]')?.getAttribute('aria-label')).toBe('Let this agent manage other agents’ permissions')
  })

  it('is not drawn where the server does not list it', async () => {
    renderWithAdminAgents({ serverSupports: (f: string) => f !== 'admin-agents-v1' && primaryScope().serverSupports(f as never) })
    await waitFor(() => expect(document.querySelector('[data-settings-id="projects.agents-can-operate-compute"]')).not.toBeNull())
    expect(document.querySelector('[data-tour="agent-panel-admin-agent"]')).toBeNull()
  })
})

describe('Agent tab: roles follow the route floors', () => {
  it('a Member sees Admin and Owner switches read-only, and can still change identity', async () => {
    role.value = 'member'
    renderPrimary()
    await waitFor(() => expect(sw('projects.agents-can-manage-agents').disabled).toBe(true))
    for (const id of ADMIN_SWITCHES) expect([id, sw(id).disabled]).toEqual([id, true])
    expect(sw('projects.agents-can-manage-skin').disabled).toBe(true)
    // Operate compute nodes is hidden from a Member (as in Settings).
    expect(document.querySelector('[data-settings-id="projects.agents-can-operate-compute"]')).toBeNull()

    fireEvent.click(sw('projects.agents-can-manage-agents'))
    await act(async () => {})
    expect(cli.posts.filter((p) => p.route === 'agent-access/set')).toEqual([])

    await waitFor(() => expect((screen.getByLabelText('Agent Name') as HTMLInputElement).disabled).toBe(false))
  })

  it('an Admin may flip Admin switches but not the Owner-only Apps switch', async () => {
    role.value = 'admin'
    renderPrimary()
    await waitFor(() => expect(sw('projects.agents-can-manage-skin').disabled).toBe(true))
    for (const id of ADMIN_SWITCHES) expect([id, sw(id).disabled]).toEqual([id, false])
  })
})

describe('Agent tab: the drawer look (the Files drawer is the bar)', () => {
  it('section titles take the Files header type; labels are 10px and say Name and Agent handle', async () => {
    renderPrimary()
    for (const title of ['Profile image', 'Color', 'Permissions']) {
      const section = document.querySelector(`section[aria-label="${title}"]`) as HTMLElement
      const el = within(section).getAllByText(title).find((e) => e.classList.contains('mb-2'))
      if (!el) throw new Error(`no title for ${title}`)
      for (const cls of DRAWER_SECTION_LABEL.split(' ')) expect([title, cls, el.classList.contains(cls)]).toEqual([title, cls, true])
    }
    expect(DRAWER_SECTION_LABEL.split(' ')).toContain('font-semibold')
    const name = screen.getByText('Name', { selector: 'label' })
    const handle = screen.getByText('Agent handle', { selector: 'label' })
    for (const el of [name, handle]) {
      expect(el.className).toContain('text-[10px]')
      expect(el.className).not.toContain('text-[9px]')
    }
    expect(screen.queryByText('Agent Name')).toBeNull()
    // The field keeps its full name for assistive tech.
    await waitFor(() => expect((screen.getByLabelText('Agent Name') as HTMLInputElement).value).toBe('Corvina'))
  })

  it('More in Settings draws the shared keyboard focus ring', () => {
    renderPrimary()
    const more = screen.getByRole('button', { name: 'More in Settings' })
    expect(more.classList.contains('k2-focus')).toBe(true)
  })

  it('the empty state is 11px, like the Files drawer', () => {
    useProjectsStore.setState({ projects: [], fetchProjects })
    const room = testRoom({
      tabs: {},
      isPrimary: true,
      projects: useProjectsStore as unknown as RoomProjectsStore,
      activeProjectId: null,
    })
    renderInRoom(room, <AgentPanel />)
    expect(screen.getByText('No agent selected').className).toContain('text-[11px]')
  })
})

describe('Agent tab: a room on another server', () => {
  function renderRemote(): void {
    const scope = fakeScope('b.k2.dev')
    const room = testRoom({
      tabs: {},
      isPrimary: false,
      scope,
      localCommands: false,
      projects: [project({ id: 'rp1', name: 'bixby', path: '/home/k2/ai/bixby', handle: 'bixby', color: '#22c55e', agentsCanManageAgents: 1 })],
      activeProjectId: 'rp1',
    })
    renderInRoom(room, <AgentPanel />)
  }

  it('shows the agent read-only, read from that server, and writes nothing', async () => {
    renderRemote()
    expect(screen.getByTestId('agent-panel-readonly-note').textContent).toContain('b.k2.dev')
    await waitFor(() => expect(screen.getByTestId('agent-name-readonly').textContent).toBe('Bixby Bot'))
    expect(screen.getByTestId('agent-handle-readonly').textContent).toBe('bixby')
    // The read-only labels match the editable ones: 10px, "Name" and "Agent handle".
    for (const label of ['Name', 'Agent handle']) {
      expect(screen.getByText(label, { selector: 'div' }).className).toContain('text-[10px]')
    }
    expect(screen.queryByText('Agent Name')).toBeNull()
    expect(cli.gets.every((g) => g.host === 'b.k2.dev')).toBe(true)
    expect(screen.queryByLabelText('Agent Name')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Upload' })).toBeNull()
    expect(screen.getByText('#22c55e')).toBeTruthy()
    const chip = screen.getByTestId('agent-color-chip')
    expect(chip.getAttribute('data-k2-chamfer')).toBe('chip')
    expect(chip.className).toContain('rounded-[var(--radius-pill)]')
    expect(screen.getByTestId('agent-picture-tile').hasAttribute('data-k2-avatar')).toBe(true)

    const manage = sw('projects.agents-can-manage-agents')
    expect(manage.disabled).toBe(true)
    expect(manage.getAttribute('aria-checked')).toBe('true')
    for (const id of ADMIN_SWITCHES) expect([id, sw(id).disabled]).toEqual([id, true])
    fireEvent.click(manage)
    await act(async () => {})
    expect(cli.posts).toEqual([])
  })

  it('follows a rename on that server live', async () => {
    renderRemote()
    await waitFor(() => expect(screen.getByTestId('agent-name-readonly').textContent).toBe('Bixby Bot'))
    act(() => {
      for (const h of identity.handlers.filter((x) => x.host === 'b.k2.dev')) {
        h.fn({ projectId: 'rp1', workspacePath: '/home/k2/ai/bixby', name: 'bixby', displayName: 'Bixby', handle: 'bixby2', fields: ['displayName', 'handle'] })
      }
    })
    expect(screen.getByTestId('agent-name-readonly').textContent).toBe('Bixby')
    expect(screen.getByTestId('agent-handle-readonly').textContent).toBe('bixby2')
  })
})
