// @vitest-environment jsdom
// The "<product> Admin Agent" row on an agent's Permissions (prd-k5-admin-agent-v3 §6.2):
//   - drawn only while the server's /boot-status lists admin-agents-v1;
//   - carries K5 Onboarding's tour anchor (data-tour="agent-panel-admin-agent");
//   - its state is whether GET admin-agent/list names this workspace;
//   - the Owner flips it with POST admin-agent/switch {workspace, mode};
//   - an Admin sees it read-only; a Member never sees it;
//   - the daemon's "needs this computer's own check" goes through the vault
//     confirm and the same post again with its token.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
const cli = vi.hoisted(() => ({
  listed: [] as string[],
  posts: [] as { route: string; body: unknown }[],
  needCheck: false,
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
      if (route === 'vault/confirm/start') return { methods: ['local-auth'] }
      if (route === 'vault/confirm/finish') return { token: 'tok-1' }
      if (cli.needCheck && !body.confirmToken) {
        const answer = { ok: false, error: { code: 'vault_presence_required', hint: 'check' }, confirm: { action: 'admin-agent', secretId: `${body.workspace}:on` } }
        throw new DaemonHttpError('check', 409, 'vault_presence_required', answer.error, answer)
      }
      return { ok: true }
    }),
    isHostSwitchedError: () => false,
  }
})
const role = vi.hoisted(() => ({ current: 'owner' as string | null }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => role.current) }))

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ADMIN_AGENTS_FEATURE, ADMIN_AGENT_HINT, ADMIN_AGENT_LABEL, ADMIN_AGENT_TOUR, AgentAdminAgentToggle, adminAgentRights } from './AgentAdminAgentToggle'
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
  role.current = 'owner'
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
    expect(cli.posts.map((p) => p.route)).toEqual(['admin-agent/switch', 'vault/confirm/start', 'vault/confirm/finish', 'admin-agent/switch'])
    expect(cli.posts[1].body).toEqual({ action: 'admin-agent', secretId: 'ws-ada:on' })
    expect(cli.posts[3].body).toEqual({ workspace: 'ws-ada', mode: 'on', confirmToken: 'tok-1' })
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
