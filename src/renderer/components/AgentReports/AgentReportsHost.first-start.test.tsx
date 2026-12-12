// @vitest-environment jsdom
// On a server already in use (its setup list done) that still has no admin
// user, the agent-reports offer opened by itself over "Create your admin
// user". It waits behind the account form, as What's new does.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

const d = vi.hoisted(() => ({ prompt: {} as Record<string, unknown> }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'owner/account-prompt') return d.prompt
    if (route === 'first-run/status')
      return { enabled: false, hidden: false, finished: true, rows: [], offers: ['agent_reports'], kesselFirstRun: false, kesselSeat: { exists: false } }
    if (route === 'product-feedback/settings') return { enabled: true, agents: false, agentsAsked: false, attachParts: [], canEdit: true, canSend: true }
    return {}
  }),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/stores/session-events', () => {
  const none = () => () => {}
  return { onFirstRunChanged: none, onLlmAccountsChanged: none, onProjectsChanged: none, onTunnelStatusChanged: none, onTunnelIdentityChanged: none, onPairCodeChanged: none, onAppHello: none }
})
vi.mock('@/lib/window-chrome', async (orig) => ({ ...(await orig<object>()), getWindowLabel: () => 'main' }))

import { primaryScope } from '@/kessel/server-scope'
import { resetFirstRunForTests } from '@/stores/first-run'
import { useAgentReportsCardStore } from '@/stores/agent-reports-card'
import { AgentReportsHost } from './AgentReportsHost'

const pass = (ms: number): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(ms)))
const offer = (): boolean => screen.queryByTestId('agent-reports-card-offer') !== null

describe('the agent-reports offer on a server with no admin user', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    resetFirstRunForTests()
    useAgentReportsCardStore.setState({ openAs: null })
    vi.spyOn(primaryScope(), 'serverSupports').mockReturnValue(true)
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
    vi.restoreAllMocks()
  })

  it('waits while the admin user is needed, then opens', async () => {
    d.prompt = { show: true, mode: 'create', candidates: [] }
    render(<AgentReportsHost />)
    await pass(9000)
    expect(offer()).toBe(false)
    d.prompt = { show: false, reason: 'linked' }
    await pass(2500)
    expect(offer()).toBe(true)
  })

  it('opens at once where no admin user is asked for', async () => {
    d.prompt = {}
    render(<AgentReportsHost />)
    await pass(100)
    expect(offer()).toBe(true)
  })

  it('opened from the setup row, it does not wait', async () => {
    d.prompt = { show: true, mode: 'create', candidates: [] }
    render(<AgentReportsHost />)
    await pass(100)
    act(() => useAgentReportsCardStore.getState().open('row'))
    await pass(100)
    expect(screen.queryByTestId('agent-reports-card-row')).not.toBeNull()
  })
})
