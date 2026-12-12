// @vitest-environment jsdom
// A Claude sign-in close to its end could put its warning over "Create your
// admin user" (an older server moved to a new computer, say). It waits
// behind the account form, as What's new does.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

const ENDS = 1_900_000_000
const d = vi.hoisted(() => ({ prompt: {} as Record<string, unknown> }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'owner/account-prompt') return d.prompt
    if (route === 'llm/accounts/warnings')
      return { owner: true, warnings: [{ accountId: 'acc_a', tool: 'claude', label: 'work', step: '7d', endsAt: ENDS, epoch: ENDS }] }
    return {}
  }),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/stores/session-events', async (orig) => ({ ...(await orig<Record<string, unknown>>()), onLlmAccountsChanged: () => () => {} }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: async () => {} }))
vi.mock('@/lib/window-chrome', async (orig) => ({ ...(await orig<object>()), getWindowLabel: () => 'main' }))

import { LlmSignInWarning } from './LlmSignInWarning'

const pass = (ms: number): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(ms)))
const warning = (): boolean => screen.queryByTestId('llm-sign-in-warning') !== null

describe('the Claude sign-in warning on a server with no admin user', () => {
  beforeEach(() => vi.useFakeTimers())
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
  })

  it('waits while the admin user is needed, then opens', async () => {
    d.prompt = { show: true, mode: 'create', candidates: [] }
    render(<LlmSignInWarning />)
    await pass(9000)
    expect(warning()).toBe(false)
    d.prompt = { show: false, reason: 'linked' }
    await pass(2500)
    expect(warning()).toBe(true)
  })

  it('opens at once where no admin user is asked for', async () => {
    for (const prompt of [{ show: false, reason: 'linked' }, {}]) {
      d.prompt = prompt
      const view = render(<LlmSignInWarning />)
      await pass(100)
      expect(warning(), JSON.stringify(prompt)).toBe(true)
      view.unmount()
    }
  })
})
