// @vitest-environment jsdom
// "Agents can use sudo without a password" (prd-agent-toolchains-v1 §2.7):
//   - its state is GET server-login/status (`nopasswd`);
//   - on-outside: "On (set outside K2)", read-only, with the file names;
//   - turning it on: the warning first, nothing sent until Turn on; then
//     {on: true, confirm: 'yes'}; when the server asks for the owner check,
//     the confirm step, and the same write with its token;
//   - off: {on: false}; a file the server didn't write: the "Still on" line;
//   - not the owner: read-only; 403, 404 or no root helper: nothing.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

const cli = vi.hoisted(() => ({
  status: { user: 'ubuntu', nopasswd: 'off', nopasswdOutside: [] as string[], helper: true } as Record<string, unknown>,
  statusError: null as unknown,
  role: 'owner',
  posts: [] as { route: string; body: Record<string, unknown> }[],
  answer: null as ((body: Record<string, unknown>) => unknown) | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route === 'auth/whoami') return { role: cli.role, owner: cli.role === 'owner' }
    if (route === 'server-login/status') {
      if (cli.statusError) throw cli.statusError
      return cli.status
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_s: unknown, route: string, body: Record<string, unknown>) => {
    cli.posts.push({ route, body })
    if (!cli.answer) throw new Error(`unexpected POST ${route}`)
    return cli.answer(body)
  }),
  isHostSwitchedError: () => false,
}))
const confirm = vi.hoisted(() => ({ props: null as null | { action: string; secretId: string; onToken: (t: string) => void } }))
vi.mock('./DataSourceConfirm', () => ({
  ConfirmStep: (p: { action: string; secretId: string; onToken: (t: string) => void }) => {
    confirm.props = p
    return <div data-testid="confirm-step" data-action={p.action} data-secret={p.secretId} />
  },
}))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { AgentsSudoNoPasswordRow, SUDO_NOPASSWD_LABEL, SUDO_NOPASSWD_WARNING, stillOnLine } from './AgentsSudoNoPasswordRow'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = {} as ServerScope

function mount(): void {
  render(<AgentsSudoNoPasswordRow scope={scope} />)
}

function toggle(): HTMLElement {
  return screen.getByRole('switch', { name: SUDO_NOPASSWD_LABEL })
}

afterEach(() => {
  cleanup()
  cli.status = { user: 'ubuntu', nopasswd: 'off', nopasswdOutside: [], helper: true }
  cli.statusError = null
  cli.role = 'owner'
  cli.posts = []
  cli.answer = null
  confirm.props = null
})

describe('Agents can use sudo without a password', () => {
  it('reads the server: off, with the description', async () => {
    mount()
    await waitFor(() => expect(toggle()).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText("Agents that aren't fenced can run any command as root, with no card.")).toBeTruthy()
    expect(cli.posts).toEqual([])
  })

  it('on-outside: read-only, names the files, no switch', async () => {
    cli.status = { user: 'ubuntu', nopasswd: 'on-outside', nopasswdOutside: ['/etc/sudoers.d/90-cloud-init-users'], helper: true }
    mount()
    await waitFor(() => expect(screen.getByTestId('sudo-nopasswd-outside').textContent).toBe(`On (set outside ${PRODUCT_NAME})`))
    expect(screen.queryByRole('switch')).toBeNull()
    expect(screen.getByTestId('sudo-nopasswd-files').textContent).toContain('/etc/sudoers.d/90-cloud-init-users')
  })

  it('turning it on shows the warning and sends nothing until Turn on', async () => {
    cli.answer = () => ({ user: 'ubuntu', nopasswd: 'on', nopasswdOutside: [], helper: true, ok: true })
    mount()
    await waitFor(() => expect(toggle()).toBeTruthy())
    act(() => void fireEvent.click(toggle()))
    expect(screen.getByTestId('sudo-nopasswd-warning').textContent).toBe(SUDO_NOPASSWD_WARNING)
    expect(SUDO_NOPASSWD_WARNING).toBe(
      `Agents will have full control of this server: they can change anything, read any file and turn off ${PRODUCT_NAME}'s protections. Fenced agents still have no root.`,
    )
    expect(cli.posts).toEqual([])
    await act(async () => void fireEvent.click(screen.getByTestId('sudo-nopasswd-yes')))
    expect(cli.posts).toEqual([{ route: 'server-login/agents-nopasswd', body: { on: true, confirm: 'yes' } }])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    expect(screen.queryByTestId('sudo-nopasswd-sheet')).toBeNull()
  })

  it('cancel sends nothing and leaves it off', async () => {
    mount()
    await waitFor(() => expect(toggle()).toBeTruthy())
    act(() => void fireEvent.click(toggle()))
    act(() => void fireEvent.click(screen.getByRole('button', { name: 'Cancel' })))
    expect(screen.queryByTestId('sudo-nopasswd-sheet')).toBeNull()
    expect(cli.posts).toEqual([])
    expect(toggle().getAttribute('aria-checked')).toBe('false')
  })

  it('the owner check when the server asks for it, then the same write with its token', async () => {
    cli.answer = (body) => {
      if (!('confirmToken' in body)) {
        throw new DaemonHttpError('raw', 409, 'vault_presence_required', null, {
          ok: false,
          code: 'vault_presence_required',
          message: 'confirm it is you',
          confirm: { action: 'agents-nopasswd', secretId: 'agents-nopasswd:on' },
        })
      }
      return { user: 'ubuntu', nopasswd: 'on', nopasswdOutside: [], helper: true, ok: true }
    }
    mount()
    await waitFor(() => expect(toggle()).toBeTruthy())
    act(() => void fireEvent.click(toggle()))
    await act(async () => void fireEvent.click(screen.getByTestId('sudo-nopasswd-yes')))
    const step = await screen.findByTestId('confirm-step')
    expect(step.getAttribute('data-action')).toBe('agents-nopasswd')
    expect(step.getAttribute('data-secret')).toBe('agents-nopasswd:on')
    await act(async () => confirm.props!.onToken('tok-1'))
    expect(cli.posts.map((p) => p.body)).toEqual([
      { on: true, confirm: 'yes' },
      { on: true, confirm: 'yes', confirmToken: 'tok-1' },
    ])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
  })

  it('another refusal says so and changes nothing', async () => {
    cli.answer = () => {
      throw new DaemonHttpError('raw', 502, 'nopasswd_failed', null, { ok: false, code: 'nopasswd_failed', message: "the root helper didn't change it" })
    }
    mount()
    await waitFor(() => expect(toggle()).toBeTruthy())
    act(() => void fireEvent.click(toggle()))
    await act(async () => void fireEvent.click(screen.getByTestId('sudo-nopasswd-yes')))
    expect(screen.getByRole('alert').textContent).toBe("Nothing changed: the root helper didn't change it")
    expect(screen.queryByTestId('confirm-step')).toBeNull()
  })

  it('off while another file still grants it: the Still on line', async () => {
    cli.status = { user: 'ubuntu', nopasswd: 'on', nopasswdOutside: ['/etc/sudoers.d/90-cloud-init-users'], helper: true }
    cli.answer = () => ({
      user: 'ubuntu',
      nopasswd: 'on-outside',
      nopasswdOutside: ['/etc/sudoers.d/90-cloud-init-users'],
      helper: true,
      ok: true,
      stillGrantedBy: ['/etc/sudoers.d/90-cloud-init-users'],
    })
    mount()
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    await act(async () => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([{ route: 'server-login/agents-nopasswd', body: { on: false } }])
    expect(screen.queryByTestId('sudo-nopasswd-sheet')).toBeNull()
    await waitFor(() =>
      expect(screen.getByTestId('sudo-nopasswd-still-on').textContent).toBe(
        `Still on: /etc/sudoers.d/90-cloud-init-users gives ubuntu sudo without a password. ${PRODUCT_NAME} didn't write it and won't change it; remove it yourself if you want sudo to ask for the password.`,
      ),
    )
    expect(screen.getByTestId('sudo-nopasswd-outside')).toBeTruthy()
  })

  it('not the owner: read-only', async () => {
    cli.role = 'admin'
    mount()
    await waitFor(() => expect(screen.getByText('Only the owner of this server can change this.')).toBeTruthy())
    expect((toggle() as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(toggle())
    expect(screen.queryByTestId('sudo-nopasswd-sheet')).toBeNull()
  })

  it('a login that may not read it, an older server, or no root helper: nothing', async () => {
    for (const setup of [
      () => (cli.statusError = new DaemonHttpError('no', 403, 'owner_only')),
      () => (cli.statusError = new DaemonHttpError('route not found', 404, null)),
      () => (cli.status = { user: 'me', nopasswd: 'off', nopasswdOutside: [], helper: false }),
    ]) {
      setup()
      const { container } = render(<AgentsSudoNoPasswordRow scope={scope} />)
      await act(async () => {
        await Promise.resolve()
      })
      expect(container.innerHTML).toBe('')
      cleanup()
      cli.statusError = null
    }
  })

  it('the Still on line names several files', () => {
    expect(stillOnLine(['/a', '/b'], 'ubuntu')).toBe(
      `Still on: /a and /b give ubuntu sudo without a password. ${PRODUCT_NAME} didn't write them and won't change them; remove them yourself if you want sudo to ask for the password.`,
    )
  })
})
