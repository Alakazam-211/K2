// @vitest-environment jsdom
// The "<product> Admin Agent" row on an agent's Permissions (prd-k5-admin-agent-v3 §6.2):
//   - drawn only while the server's /boot-status lists admin-agents-v1;
//   - carries K5 Onboarding's tour anchor (data-tour="agent-panel-admin-agent");
//   - its state is whether GET admin-agent/list names this workspace;
//   - the Owner flips it with POST admin-agent/switch {workspace, mode};
//   - an Admin sees it read-only; a Member never sees it;
//   - the daemon's "needs this computer's own check" raises the app's confirm
//     sheet (a password where there's no Touch ID), then the same post goes
//     again with its token; Cancel changes nothing.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
const cli = vi.hoisted(() => ({
  listed: [] as string[],
  posts: [] as { route: string; body: unknown }[],
  needCheck: false,
  confirmed: 'tok-1' as string | null,
  asks: [] as unknown[],
  /** The daemon's "no way to confirm it's you here" answer to the setup step. */
  noProof: false,
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  return {
    daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
      if (route !== 'admin-agent/list') throw new Error(`unexpected GET ${route}`)
      return { ok: true, on: true, agents: cli.listed.map((workspace) => ({ workspace, direct: [] })) }
    }),
    daemonCliPost: vi.fn(async (_s: unknown, route: string, body: Record<string, unknown>) => {
      cli.posts.push({ route, body })
      if (cli.noProof) {
        const answer = { ok: false, error: { code: 'vault_presence_required', hint: 'no way to yet: make your own sign-in' }, confirm: null }
        throw new DaemonHttpError(answer.error.hint, 409, 'vault_presence_required', answer.error, answer)
      }
      if (cli.needCheck && !body.confirmToken) {
        const answer = { ok: false, error: { code: 'vault_presence_required', hint: 'check' }, confirm: { action: 'admin-agent', secretId: `${body.workspace}:on` } }
        throw new DaemonHttpError('check', 409, 'vault_presence_required', answer.error, answer)
      }
      return { ok: true }
    }),
    presenceConfirm: vi.fn(async (_s: unknown, ask: unknown) => {
      cli.asks.push(ask)
      return cli.confirmed
    }),
    isHostSwitchedError: () => false,
  }
})
const role = vi.hoisted(() => ({ current: 'owner' as string | null }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => role.current) }))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import {
  ADMIN_AGENTS_FEATURE,
  ADMIN_AGENT_DRAWER_LABEL,
  ADMIN_AGENT_HINT,
  ADMIN_AGENT_LABEL,
  ADMIN_AGENT_LOCKED_LINE,
  ADMIN_AGENT_SETUP_FEATURE,
  ADMIN_AGENT_TOUR,
  AgentAdminAgentToggle,
  adminAgentRights,
  adminAgentRowShown,
} from './AgentAdminAgentToggle'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore } from '@/stores/first-run'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const project = { id: 'ws-ada', name: 'Ada', path: '/ws/ada', handle: 'ada' } as unknown as ProjectWithWorkspaces

function scopeWith(features: string[]): ServerScope {
  return { serverSupports: (f: string) => features.includes(f) } as unknown as ServerScope
}

function mount(features: string[] = [ADMIN_AGENTS_FEATURE]): void {
  render(<AgentAdminAgentToggle project={project} scope={scopeWith(features)} />)
}

afterEach(() => {
  cleanup()
  cli.listed = []
  cli.posts = []
  cli.needCheck = false
  cli.confirmed = 'tok-1'
  cli.asks = []
  cli.noProof = false
  role.current = 'owner'
  resetFirstRunForTests()
  useFirstRunStore.setState({ entries: {} })
})

describe('the admin-agent row (per agent)', () => {
  it('is not drawn while the server does not list admin-agents-v1', () => {
    mount([])
    expect(screen.queryByRole('switch', { name: ADMIN_AGENT_LABEL })).toBeNull()
    expect(document.querySelector(`[data-tour="${ADMIN_AGENT_TOUR}"]`)).toBeNull()
  })

  it('is drawn with the tour anchor, the product name and its hint while listed', async () => {
    cli.listed = ['ws-ada']
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    expect(ADMIN_AGENT_LABEL).toBe(`${PRODUCT_NAME} Admin Agent`)
    expect(ADMIN_AGENT_TOUR).toBe('agent-panel-admin-agent')
    const row = document.querySelector(`[data-tour="${ADMIN_AGENT_TOUR}"]`)
    expect(row).not.toBeNull()
    expect(row?.contains(sw)).toBe(true)
    expect(screen.getByText(ADMIN_AGENT_HINT)).toBeTruthy()
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it('the Owner turns it on with admin-agent/switch', async () => {
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw)
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect(cli.posts).toEqual([{ route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'on' } }])
  })

  it("takes this computer's own check when the daemon asks for it, then posts once more with the token", async () => {
    cli.needCheck = true
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(sw)
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect(cli.asks).toEqual([{ action: 'admin-agent', secretId: 'ws-ada:on' }])
    expect(cli.posts.map((p) => p.body)).toEqual([
      { workspace: 'ws-ada', mode: 'on' },
      { workspace: 'ws-ada', mode: 'on', confirmToken: 'tok-1' },
    ])
  })

  it('cancelling the confirm sheet leaves the switch as it was, with no error', async () => {
    cli.needCheck = true
    cli.confirmed = null
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(sw)
    await waitFor(() => expect(cli.asks).toHaveLength(1))
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-error')).toBeNull()
    expect(cli.posts).toHaveLength(1)
  })

  it('an Admin sees it read-only; a Member never sees it', async () => {
    role.current = 'admin'
    cli.listed = ['ws-ada']
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect((sw as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(sw)
    expect(cli.posts).toEqual([])
    cleanup()
    role.current = 'member'
    mount()
    await waitFor(() => expect(screen.queryByRole('switch', { name: ADMIN_AGENT_LABEL })).toBeNull())
    expect(adminAgentRights('member')).toEqual({ show: false, canFlip: false })
    expect(adminAgentRights('admin')).toEqual({ show: true, canFlip: false })
    expect(adminAgentRights('owner')).toEqual({ show: true, canFlip: true })
  })
})

describe('the admin-agent row in the Agent drawer (compact)', () => {
  function mountCompact(rows = 1): void {
    render(
      <>
        {Array.from({ length: rows }, (_, i) => (
          <AgentAdminAgentToggle key={i} project={project} scope={scopeWith([ADMIN_AGENTS_FEATURE])} compact />
        ))}
      </>,
    )
  }
  const locked = (): HTMLElement | null => screen.queryByTestId('admin-agent-locked')

  it('says what the switch does, on the label and to a screen reader, with the hint hidden', async () => {
    mountCompact()
    const sw = await screen.findByRole('switch', { name: 'Let this agent manage other agents’ permissions' })
    expect(ADMIN_AGENT_DRAWER_LABEL).toBe('Let this agent manage other agents’ permissions')
    expect(sw.getAttribute('aria-label')).toBe(ADMIN_AGENT_DRAWER_LABEL)
    expect(screen.getByText(ADMIN_AGENT_DRAWER_LABEL)).toBeTruthy()
    expect(screen.queryByText(ADMIN_AGENT_LABEL)).toBeNull()
    expect(screen.getByText(ADMIN_AGENT_HINT).className).toBe('hidden')
  })

  it('an Admin reads who can change it, tied to the switch by an id of its own per row', async () => {
    role.current = 'admin'
    mountCompact(2)
    const lines = await screen.findAllByTestId('admin-agent-locked')
    expect(lines.map((l) => l.textContent)).toEqual(['Only an Owner can change this.', 'Only an Owner can change this.'])
    const ids = lines.map((l) => l.id)
    expect(new Set(ids).size).toBe(2)
    const switches = screen.getAllByRole('switch') as HTMLButtonElement[]
    expect(switches.map((sw) => sw.getAttribute('aria-describedby'))).toEqual(ids)
    await waitFor(() => expect(switches.map((sw) => sw.title)).toEqual(Array(2).fill('Only an Owner turns this on or off')))
    expect(switches.every((sw) => sw.disabled)).toBe(true)
  })

  it('an Owner gets no line, before the role is known or after', async () => {
    let answer: (r: 'owner') => void = () => undefined
    vi.mocked(fetchViewerRole).mockReturnValueOnce(new Promise((r) => { answer = r }))
    mountCompact()
    const sw = (await screen.findByRole('switch')) as HTMLButtonElement
    await act(async () => {})
    expect([locked(), sw.getAttribute('aria-describedby'), sw.disabled]).toEqual([null, null, true])
    await act(async () => answer('owner'))
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect([locked(), sw.getAttribute('aria-describedby')]).toEqual([null, null])
  })

  it('Settings keeps the product name and its hint, and no line for an Admin', async () => {
    role.current = 'admin'
    mount()
    const sw = await screen.findByRole('switch', { name: `${PRODUCT_NAME} Admin Agent` })
    await waitFor(() => expect(sw.title).toBe('Only an Owner turns this on or off'))
    expect(screen.getByText(ADMIN_AGENT_LABEL)).toBeTruthy()
    expect(screen.getByText(ADMIN_AGENT_HINT).className).not.toContain('hidden')
    expect([locked(), sw.getAttribute('aria-describedby')]).toEqual([null, null])
    expect(screen.queryByText(ADMIN_AGENT_DRAWER_LABEL)).toBeNull()
    expect(ADMIN_AGENT_LOCKED_LINE).toBe('Only an Owner can change this.')
  })
})

// 0.47.5: the server's Kessel while the server switch is off, on a server
// that takes Kessel's setup step: the row shows off, and an Owner turns it
// on with that step (a Kessel made without the sheet's line, because there
// was no way to confirm it's the Owner then).
describe('the setup row on the server\'s Kessel (server switch off)', () => {
  const SCOPE_ID = 'local'
  function seedKessel(id: string | null): void {
    const doc = parseFirstRunDoc({ enabled: true, rows: [], kesselSeat: { exists: id !== null, workspaceId: id, name: 'Kessel' } })
    useFirstRunStore.setState({ entries: { [SCOPE_ID]: { doc, error: null } } })
  }
  function mountSetup(features: string[] = [ADMIN_AGENT_SETUP_FEATURE]): void {
    const scope = { id: SCOPE_ID, serverSupports: (f: string) => features.includes(f) } as unknown as ServerScope
    render(<AgentAdminAgentToggle project={project} scope={scope} />)
  }

  it('is drawn only for the server\'s Kessel on a server that takes the step', () => {
    expect(adminAgentRowShown(true, false, 'ws-ada', null)).toBe(true)
    expect(adminAgentRowShown(false, true, 'ws-ada', 'ws-ada')).toBe(true)
    expect(adminAgentRowShown(false, true, 'ws-ada', 'ws-other')).toBe(false)
    expect(adminAgentRowShown(false, true, 'ws-ada', null)).toBe(false)
    expect(adminAgentRowShown(false, false, 'ws-ada', 'ws-ada')).toBe(false)
    seedKessel('ws-other')
    mountSetup()
    expect(screen.queryByTestId('admin-agent-setup-row')).toBeNull()
  })

  it('an Owner turns it on with the setup step, through the confirm when asked', async () => {
    seedKessel('ws-ada')
    cli.needCheck = true
    mountSetup()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    expect(sw.getAttribute('aria-checked')).toBe('false')
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts.map((p) => p.route)).toEqual(['admin-agent/setup', 'admin-agent/setup'])
    expect(cli.posts[1].body).toEqual({ confirmToken: 'tok-1' })
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it('with still no way to confirm, it says so in the daemon\'s words and stays off', async () => {
    seedKessel('ws-ada')
    cli.noProof = true
    mountSetup()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.asks).toEqual([])
    expect(screen.getByTestId('admin-agent-error').textContent).toContain('make your own sign-in')
    expect(sw.getAttribute('aria-checked')).toBe('false')
  })
})
