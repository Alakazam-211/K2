// @vitest-environment jsdom
// An agent's root on its settings (prd-agent-toolchains-v1): read-only, from
// GET sudo/whoami?workspace=<id>; "No root: fenced" when its fence is on;
// nothing on 403, 404 or a server with no root helper and no fence.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

const cli = vi.hoisted(() => ({
  answer: {} as unknown,
  error: null as unknown,
  gets: [] as { route: string; params: unknown }[],
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string, params: unknown) => {
    cli.gets.push({ route, params })
    if (cli.error) throw cli.error
    return cli.answer
  }),
  daemonCliPost: vi.fn(async () => {
    throw new Error('this row never writes')
  }),
  isHostSwitchedError: () => false,
}))

import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import { AgentRootRow, NO_ROOT_FENCED } from './AgentRootRow'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = {} as ServerScope

afterEach(() => {
  cleanup()
  cli.answer = {}
  cli.error = null
  cli.gets = []
})

describe("an agent's root", () => {
  it('fenced: "No root: fenced", read-only, asked for that workspace', async () => {
    cli.answer = { fenced: true, root: 'none', isolationMode: 'fence', helper: true, workspace: 'ws-ada' }
    render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('agent-root-tag').textContent).toBe(NO_ROOT_FENCED))
    expect(NO_ROOT_FENCED).toBe('No root: fenced')
    expect(cli.gets).toEqual([{ route: 'sudo/whoami', params: { workspace: 'ws-ada' } }])
    expect(screen.queryByRole('switch')).toBeNull()
  })

  it('fenced even where the server has no root helper', async () => {
    cli.answer = { fenced: true, root: 'none', isolationMode: 'jail', helper: false }
    render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('agent-root-tag').textContent).toBe(NO_ROOT_FENCED))
  })

  it('not fenced: installs, or full root with the owner switch', async () => {
    cli.answer = { fenced: false, root: 'installs+cards', isolationMode: 'off', helper: true }
    render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('agent-root-tag').textContent).toBe('Installs'))
    cleanup()
    cli.answer = { fenced: false, root: 'passthrough', isolationMode: 'off', helper: true }
    render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('agent-root-tag').textContent).toBe('Full root'))
  })

  it('nothing on 403, 404, or no root helper and no fence', async () => {
    for (const setup of [
      () => (cli.error = new DaemonHttpError('no', 403, 'forbidden')),
      () => (cli.error = new DaemonHttpError('no', 404, 'no_workspace')),
      () => (cli.answer = { fenced: false, root: 'none', isolationMode: 'off', helper: false }),
    ]) {
      setup()
      const { container } = render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
      await act(async () => {
        await Promise.resolve()
      })
      expect(container.innerHTML).toBe('')
      cleanup()
      cli.error = null
    }
  })

  it('another failure says so', async () => {
    cli.error = new DaemonHttpError('daemon down', 500, null)
    render(<AgentRootRow workspaceId="ws-ada" scope={scope} />)
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe("Couldn't read this agent's root: daemon down"))
  })
})
