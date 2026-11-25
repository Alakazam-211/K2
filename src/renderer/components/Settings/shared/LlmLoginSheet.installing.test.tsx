// @vitest-environment jsdom
//
// The Add a token sheet while the daemon installs a missing CLI before its
// sign-in: it draws "Installing <tool>…" with the usual progress row and no
// sign-in buttons yet, then the sign-in as usual, or the failure with the
// installer's own words. The daemon decides; the sheet only draws. Store
// calls are mocked; fail loud.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, act } from '@testing-library/react'

const h = vi.hoisted(() => ({
  addLogin: vi.fn(),
  loginStatus: vi.fn(),
}))

vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: () => {
    throw new Error('unexpected openUrl')
  },
}))
vi.mock('@/stores/llm-accounts', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/stores/llm-accounts')>()
  return {
    ...real,
    addLogin: (...a: unknown[]) => h.addLogin(...a),
    loginAgain: () => {
      throw new Error('unexpected loginAgain')
    },
    loginStatus: (...a: unknown[]) => h.loginStatus(...a),
    cancelLogin: () => {
      throw new Error('unexpected cancelLogin')
    },
    sendLoginInput: () => {
      throw new Error('unexpected sendLoginInput')
    },
    switchLogin: () => {
      throw new Error('unexpected switchLogin')
    },
    addApiKey: () => {
      throw new Error('unexpected addApiKey')
    },
  }
})

import { LlmLoginSheet } from './LlmLoginSheet'
import { primaryScope } from '@/kessel/server-scope'
import { PRODUCT_NAME } from '@/lib/brand'
import { parseAccountsDoc, resetLlmAccountsForTests, useLlmAccountsStore } from '@/stores/llm-accounts'

function login(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    loginId: 'login_1',
    accountId: 'acc_new',
    tool: 'claude',
    label: 'team',
    mode: 'other_device',
    method: 'temp_home',
    state: 'installing',
    url: null,
    urlHost: null,
    code: null,
    error: null,
    screen: [],
    startedAt: 1,
    done: false,
    banner: null,
    offerMakeActive: false,
    ...over,
  }
}

function seedDoc(): void {
  const doc = parseAccountsDoc({
    tools: [
      {
        tool: 'claude',
        display: 'Claude',
        supported: true,
        subscription: true,
        apiKeys: true,
        installed: false,
        install: true,
        accounts: [],
        pins: [],
      },
    ],
  })
  useLlmAccountsStore.setState({ entries: { [primaryScope().id]: { doc, error: null } } })
}

async function start(): Promise<void> {
  render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'add', tool: 'claude', toolLabel: 'Claude' }} onClose={() => {}} />)
  fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'team' } })
  fireEvent.click(screen.getByTestId('llm-login-start'))
  await screen.findByTestId('llm-login-state')
}

async function poll(): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1600)
  })
}

beforeEach(() => {
  h.addLogin.mockReset()
  h.loginStatus.mockReset()
  resetLlmAccountsForTests()
  vi.useFakeTimers({ shouldAdvanceTime: true })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('LlmLoginSheet while the CLI installs', () => {
  it('parses installed and install from the list, additive', () => {
    seedDoc()
    const t = useLlmAccountsStore.getState().entries[primaryScope().id]?.doc?.tools[0]
    expect(t?.installed).toBe(false)
    expect(t?.install).toBe(true)
    const old = parseAccountsDoc({ tools: [{ tool: 'claude', display: 'Claude', supported: true }] }).tools[0]
    expect(old?.installed).toBeNull()
    expect(old?.install).toBe(false)
  })

  it('draws "Installing Claude…" with no sign-in buttons, then the sign-in once it starts', async () => {
    seedDoc()
    h.addLogin.mockImplementation(async () => ({ account: { id: 'acc_new' }, login: login() }))
    h.loginStatus.mockImplementation(async () => login())
    await start()
    expect(screen.getByTestId('llm-login-state').textContent).toBe('Installing Claude…')
    expect(screen.getByTestId('llm-login-installing').textContent).toContain(`${PRODUCT_NAME} is installing it`)
    expect(screen.queryByRole('button', { name: /sign-in page/ })).toBeNull()
    expect(screen.queryByTestId('dialog-error')).toBeNull()
    expect(screen.getByRole('button', { name: 'Cancel sign-in' })).toBeTruthy()

    h.loginStatus.mockImplementation(async () =>
      login({ state: 'waiting_for_browser', url: 'https://claude.ai/oauth/authorize?state=s1', urlHost: 'claude.ai' }),
    )
    await poll()
    expect(screen.queryByTestId('llm-login-installing')).toBeNull()
    expect(screen.getByTestId('llm-login-state').textContent).not.toContain('Installing')
    expect(screen.getByRole('button', { name: 'Open sign-in page' })).toBeTruthy()
  })

  it('a failed install shows the installer’s own words', async () => {
    seedDoc()
    h.addLogin.mockImplementation(async () => ({ account: { id: 'acc_new' }, login: login() }))
    h.loginStatus.mockImplementation(async () => login())
    await start()
    const words = `${PRODUCT_NAME} could not install Claude: installer exited 6: curl: (6) Could not resolve host`
    h.loginStatus.mockImplementation(async () => login({ state: 'failed', done: true, error: words }))
    await poll()
    expect(screen.queryByTestId('llm-login-installing')).toBeNull()
    const note = screen.getByTestId('dialog-error').textContent ?? ''
    expect(note).toContain('Could not resolve host')
    expect(note).toContain('could not install Claude')
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy()
  })
})
