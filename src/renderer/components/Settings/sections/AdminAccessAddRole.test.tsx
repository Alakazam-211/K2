// @vitest-environment jsdom
// Add a person as an Admin or Owner (0.46.20, the Steward's all-or-nothing
// ruling): the role rides the add itself, so the login is made at its role
// in one write after every check. A refused Owner add (the server's own
// user check said no) leaves nobody behind and sends nothing after it. A
// server from before 0.46.20 refuses the role in the add; then the dialog
// falls back to that server's two steps (the add, then the role).
import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'

type Json = Record<string, unknown>

const cli = vi.hoisted(() => ({
  users: [] as Json[],
  fetches: [] as Array<{ path: string; method: string; body: Json | undefined }>,
  /** How users/add answers a role: today's server, a refused user check, or a server from before 0.46.20. */
  server: 'today' as 'today' | 'refused' | 'older',
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main', listen: async () => () => undefined }),
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'owner/accounts') return { ok: true, accounts: [], aliases: [] }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string) => {
    throw new Error(`unexpected POST ${route}`)
  }),
}))

vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 1, token: 'tok' })),
  getLocalDaemonWs: vi.fn(async () => ({ port: 1, token: 'tok' })),
  daemonHttpBase: () => 'http://daemon.test',
  invalidateDaemonWs: vi.fn(),
}))

vi.mock('./useNotifyPrefs', async (orig) => ({
  ...(await orig<typeof import('./useNotifyPrefs')>()),
  threadPushAvailable: () => true,
}))

import { K2ConnectSection } from './K2ConnectSection'

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

const REFUSED_CHECK = 'the person at this computer said no'
const OLDER = 'users/add creates a member or a voice_chat login; set the owner role with /cli/users/set-role'

beforeEach(() => {
  cli.users = [{ username: 'zoe', disabled: false, role: 'owner', displayName: 'zoe', mustChangePassword: false }]
  cli.fetches = []
  cli.server = 'today'
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET'
      const path = new URL(url).pathname
      const body = init?.body ? (JSON.parse(String(init.body)) as Json) : undefined
      cli.fetches.push({ path, method, body })
      if (path === '/cli/auth/whoami') return json({ owner: true, role: 'owner' })
      if (path === '/cli/users' && method === 'GET') return json({ users: cli.users })
      if (path === '/cli/users/policy') return json({ minLength: 8 })
      if (path === '/cli/users/add' && method === 'POST') {
        if (!body) throw new Error('users/add without a body')
        const role = typeof body.role === 'string' ? body.role : 'member'
        if (role === 'owner' && cli.server === 'refused') {
          return json({ error: { code: 'confirm_failed', hint: REFUSED_CHECK }, confirm: { action: 'owner-login', secretId: `role:${String(body.username)}` } }, 403)
        }
        if ((role === 'owner' || role === 'admin') && cli.server === 'older') return json({ error: OLDER }, 400)
        cli.users.push({ username: body.username, disabled: false, role, mustChangePassword: false })
        return json({ success: true, mustChangePassword: false, role })
      }
      if (path === '/cli/users/set-role' && method === 'POST') {
        const row = cli.users.find((u) => u.username === body?.username)
        if (!row) throw new Error(`no user ${String(body?.username)}`)
        row.role = body?.role
        return json({ success: true })
      }
      throw new Error(`unexpected fetch ${method} ${path}`)
    }),
  )
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

/** Open Add a person, pick `role`, type a username and a password, add. */
async function addAs(username: string, role: 'admin' | 'owner'): Promise<HTMLElement> {
  await screen.findByTestId('person-row-zoe')
  act(() => void fireEvent.click(screen.getByRole('button', { name: 'Add person' })))
  const dialog = screen.getByTestId('add-person-dialog')
  const radio = within(dialog).getByTestId(`role-choice-${role}`).querySelector('input')
  if (!radio) throw new Error(`no ${role} choice`)
  act(() => void fireEvent.click(radio))
  act(() => void fireEvent.change(within(dialog).getByLabelText('Username'), { target: { value: username } }))
  act(() => void fireEvent.click(within(dialog).getByRole('radio', { name: 'Type one' })))
  act(() => void fireEvent.change(within(dialog).getByLabelText('Password'), { target: { value: 'pass-1234' } }))
  act(() => void fireEvent.click(within(dialog).getByRole('button', { name: 'Add person' })))
  return dialog
}

const posts = (): string[] => cli.fetches.filter((f) => f.method === 'POST').map((f) => f.path)

describe('Add a person as an Admin or Owner', () => {
  it('an Owner rides the add: one POST with the role, no set-role after', async () => {
    render(<K2ConnectSection panel="people" />)
    await addAs('olive', 'owner')
    await screen.findByTestId('person-added-dialog')
    expect(posts()).toEqual(['/cli/users/add'])
    expect(cli.fetches.find((f) => f.path === '/cli/users/add')?.body).toEqual({
      username: 'olive',
      password: 'pass-1234',
      mustChangePassword: true,
      role: 'owner',
    })
  })

  it('a refused Owner add says so, adds nobody and sends nothing after it', async () => {
    cli.server = 'refused'
    render(<K2ConnectSection panel="people" />)
    const dialog = await addAs('drillowner', 'owner')
    await within(dialog).findByText(new RegExp(REFUSED_CHECK))
    expect(dialog.textContent).toContain('Nothing was added.')
    expect(screen.queryByTestId('person-added-dialog')).toBeNull()
    // Only the add (the transport sends a 403 once more, for stale
    // credentials; each is refused whole): never a Member add, never set-role.
    expect(posts().length).toBeGreaterThan(0)
    expect(posts().every((p) => p === '/cli/users/add')).toBe(true)
    expect(cli.fetches.filter((f) => f.path === '/cli/users/add').every((f) => f.body?.role === 'owner')).toBe(true)
    expect(cli.users.map((u) => u.username)).toEqual(['zoe'])
  })

  it('a server from before 0.46.20: the add as a Member, then the role', async () => {
    cli.server = 'older'
    render(<K2ConnectSection panel="people" />)
    await addAs('ada', 'admin')
    await screen.findByTestId('person-added-dialog')
    expect(posts()).toEqual(['/cli/users/add', '/cli/users/add', '/cli/users/set-role'])
    expect(cli.fetches.filter((f) => f.path === '/cli/users/add')[1]?.body).not.toHaveProperty('role')
    expect(cli.users.find((u) => u.username === 'ada')?.role).toBe('admin')
  })
})
