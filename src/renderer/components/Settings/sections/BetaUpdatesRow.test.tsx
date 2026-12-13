// @vitest-environment jsdom
// "Get beta updates" (Settings → General → Advanced):
//   - its state is GET daemon/update/channel (`beta`), never a guess;
//   - the owner or an admin flips it with POST settings/update {betaUpdates};
//     the row then reads the channel again, and the version row's tag follows;
//   - an rc build's default says so; a Member sees it read-only;
//   - a server without the route (404), a refused read (403) or a brand with
//     no beta channel (`available: false`): nothing;
//   - a refused write says so and leaves the switch as the server has it.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

type Channel = { channel: string; beta: boolean; set: boolean; default: boolean; available: boolean; appliesHere?: boolean }
const off: Channel = { channel: 'stable', beta: false, set: false, default: false, available: true }

const cli = vi.hoisted(() => ({
  channel: null as unknown as Channel,
  channelError: null as unknown,
  role: 'owner',
  posts: [] as { route: string; body: Record<string, unknown> }[],
  answer: null as ((body: Record<string, unknown>) => unknown) | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route === 'auth/whoami') return { role: cli.role, owner: cli.role === 'owner' }
    if (route === 'daemon/update/channel') {
      if (cli.channelError) throw cli.channelError
      return cli.channel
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

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import {
  BETA_UPDATES_HINT,
  BETA_UPDATES_LABEL,
  BETA_UPDATES_MANIFEST,
  BETA_UPDATES_PACKAGE_NOTE,
  BETA_UPDATES_RC_DEFAULT,
  BetaChannelTag,
  BetaUpdatesRow,
} from './BetaUpdatesRow'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = {} as ServerScope

function toggle(): HTMLElement {
  return screen.getByRole('switch', { name: BETA_UPDATES_LABEL })
}

afterEach(() => {
  cleanup()
  cli.channel = { ...off }
  cli.channelError = null
  cli.role = 'owner'
  cli.posts = []
  cli.answer = null
})
cli.channel = { ...off }

describe('Get beta updates', () => {
  it('reads the server: off, with the plain description', async () => {
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText('Get test releases before everyone else. They may have rough edges.')).toBeTruthy()
    expect(BETA_UPDATES_HINT).toBe('Get test releases before everyone else. They may have rough edges.')
    expect(screen.queryByTestId('beta-updates-rc-default')).toBeNull()
    expect(cli.posts).toEqual([])
  })

  it('the owner turns it on: one write, then the server is read again', async () => {
    cli.answer = (body) => {
      cli.channel = { channel: 'beta', beta: true, set: true, default: false, available: true }
      return { betaUpdates: body.betaUpdates }
    }
    const heard = vi.fn()
    window.addEventListener('k2:update-channel', heard)
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    await act(async () => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([{ route: 'settings/update', body: { betaUpdates: true } }])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    expect(heard).toHaveBeenCalledTimes(1)
    window.removeEventListener('k2:update-channel', heard)
  })

  it('an admin may turn it off', async () => {
    cli.role = 'admin'
    cli.channel = { channel: 'beta', beta: true, set: true, default: false, available: true }
    cli.answer = (body) => {
      cli.channel = { ...off, set: true }
      return { betaUpdates: body.betaUpdates }
    }
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    await act(async () => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([{ route: 'settings/update', body: { betaUpdates: false } }])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('false'))
  })

  it('a test release says it is on by default', async () => {
    cli.channel = { channel: 'beta', beta: true, set: false, default: true, available: true }
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('beta-updates-rc-default').textContent).toBe(BETA_UPDATES_RC_DEFAULT))
    expect(toggle().getAttribute('aria-checked')).toBe('true')
  })

  it('a Member sees it read-only and sends nothing', async () => {
    cli.role = 'member'
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(screen.getByText('Only the owner or an admin of this server can change this.')).toBeTruthy())
    expect(toggle().hasAttribute('disabled') || toggle().getAttribute('aria-disabled') === 'true').toBe(true)
    act(() => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([])
  })

  it('a refused write says why and keeps the server value', async () => {
    cli.answer = () => {
      throw new DaemonHttpError('raw', 403, null, null, { error: 'updating "betaUpdates" requires the Owner or Admin role' })
    }
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    await act(async () => void fireEvent.click(toggle()))
    await waitFor(() => expect(screen.getByText(/requires the Owner or Admin role/)).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('false')
  })

  it('a package install: off, disabled, and says its updates come from the package manager', async () => {
    cli.channel = { ...off, appliesHere: false } as Channel
    render(<BetaUpdatesRow scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('beta-updates-package').textContent).toBe(BETA_UPDATES_PACKAGE_NOTE))
    expect(BETA_UPDATES_PACKAGE_NOTE).toContain('package manager')
    expect(toggle().getAttribute('aria-checked')).toBe('false')
    expect(toggle().hasAttribute('disabled') || toggle().getAttribute('aria-disabled') === 'true').toBe(true)
    act(() => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([])
    expect(screen.queryByText('Only the owner or an admin of this server can change this.')).toBeNull()
  })

  for (const [what, set] of [
    ['an older server (404)', () => (cli.channelError = new DaemonHttpError('raw', 404, null, null, null))],
    ['a refused read (403)', () => (cli.channelError = new DaemonHttpError('raw', 403, null, null, null))],
    ['a brand with no beta channel', () => (cli.channel = { ...off, available: false })],
  ] as const) {
    it(`shows nothing for ${what}`, async () => {
      set()
      const { container } = render(<BetaUpdatesRow scope={scope} />)
      await act(async () => undefined)
      await act(async () => undefined)
      expect(container.innerHTML).toBe('')
    })
  }

  it('is in the settings search under General → Advanced', () => {
    expect(BETA_UPDATES_MANIFEST).toEqual([
      expect.objectContaining({ id: 'general.beta-updates', section: 'general', group: 'Advanced', label: 'Get beta updates' }),
    ])
  })
})

describe('the version row tag', () => {
  it('says Beta updates only while the channel is beta, and follows a flip', async () => {
    render(<BetaChannelTag scope={scope} />)
    await act(async () => undefined)
    expect(screen.queryByTestId('beta-channel-tag')).toBeNull()
    cli.channel = { channel: 'beta', beta: true, set: true, default: false, available: true }
    await act(async () => void window.dispatchEvent(new Event('k2:update-channel')))
    await waitFor(() => expect(screen.getByTestId('beta-channel-tag').textContent).toBe('Beta updates'))
  })
})
