// @vitest-environment jsdom
//
// The confirm step shows the daemon's own words for what it approves
// (`confirmText`), before the password: for turning an agent's switches on
// (0.46.20), which agent and which switches, as the Touch ID text says.

import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliPost: vi.fn() }))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return { daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)) }
})

import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { ConfirmStep } from './DataSourceConfirm'
import { primaryScope } from '@/kessel/server-scope'

afterEach(() => {
  cleanup()
  h.daemonCliPost.mockReset()
})

function draw(): void {
  render(
    <ConfirmStep
      scope={primaryScope()}
      action="agent-access-on"
      secretId="w1:batch:agents_hire,compute"
      label="an agent's permissions"
      onToken={() => {}}
      onCancel={() => {}}
    />,
  )
}

describe('ConfirmStep: what the confirm approves', () => {
  it('shows the daemon’s words before the password', async () => {
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'vault/confirm/start') {
        return { methods: ['connect-password'], confirmText: 'turn on "Let this agent hire agents", "Let this agent use compute nodes" for ops', login: 'rosson' }
      }
      throw new Error(`unexpected ${route}`)
    })
    draw()
    await waitFor(() => expect(screen.getByTestId('sources-confirm-password')).toBeTruthy())
    expect(screen.getByTestId('sources-confirm-approves').textContent).toBe(
      'You approve: turn on "Let this agent hire agents", "Let this agent use compute nodes" for ops',
    )
    expect(h.daemonCliPost).toHaveBeenCalledWith('vault/confirm/start', { action: 'agent-access-on', secretId: 'w1:batch:agents_hire,compute' })
  })

  it('without words from the daemon, it shows none', async () => {
    h.daemonCliPost.mockImplementation(async () => ({ methods: ['vault-password'], confirmText: null }))
    draw()
    await waitFor(() => expect(screen.getByTestId('sources-confirm-password')).toBeTruthy())
    expect(screen.queryByTestId('sources-confirm-approves')).toBeNull()
  })
})
