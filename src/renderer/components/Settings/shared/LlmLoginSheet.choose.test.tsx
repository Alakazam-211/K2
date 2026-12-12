// @vitest-environment jsdom
//
// Signing in to an AI tool from setup or from Kessel: every tool side by
// side and none picked, whatever the list of providers is doing (slow,
// failing, recovering, read again under the person's hand).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
  changed: null as null | (() => void),
}))

const closeSettings = vi.hoisted(() => vi.fn())
vi.mock('@/stores/settings', () => {
  const state = { closeSettings, defaultAgent: 'claude' }
  const useSettingsStore = (sel: (s: typeof state) => unknown) => sel(state)
  useSettingsStore.getState = () => state
  return { useSettingsStore }
})
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: async () => {} }))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})
vi.mock('@/stores/session-events', () => {
  const off = () => () => {}
  return {
    onFirstRunChanged: off,
    onLlmAccountsChanged: (_scope: unknown, fn: () => void) => {
      h.changed = fn
      return () => {}
    },
    onSubscriptionUsageChanged: off,
    onProjectsChanged: off,
    onTunnelStatusChanged: off,
    onTunnelIdentityChanged: off,
    onPairCodeChanged: off,
    onAppHello: off,
  }
})

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { CHOOSE_TOOL_COPY, LlmLoginSheet, PROVIDERS_FAILED } from './LlmLoginSheet'
import { primaryScope } from '@/kessel/server-scope'
import { resetFirstRunForTests, useFirstRunStore } from '@/stores/first-run'
import { resetLlmAccountsForTests } from '@/stores/llm-accounts'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

function tool(name: string, display: string, over: Record<string, unknown> = {}): Record<string, unknown> {
  return { tool: name, display, supported: true, subscription: name !== 'gemini', apiKeys: true, accounts: [], ...over }
}
const LIST = { canChangeDefault: true, tools: [tool('claude', 'Claude'), tool('codex', 'Codex'), tool('grok', 'Grok'), tool('gemini', 'Gemini')] }

let signInRow = 'todo'
const status = (): Record<string, unknown> => ({
  enabled: true,
  hidden: false,
  finished: false,
  offer: null,
  rows: [
    { id: 'llm_sign_in', state: signInRow, opens: 'llm_sign_in' },
    { id: 'agent_reports', state: 'todo', opens: 'agent_reports' },
  ],
})

let list: () => Promise<unknown>
const onClose = vi.fn()

beforeEach(() => {
  resetLlmAccountsForTests()
  resetFirstRunForTests()
  onClose.mockClear()
  h.daemonCliPost.mockReset()
  h.daemonCliGet.mockReset()
  list = async () => LIST
  signInRow = 'todo'
  closeSettings.mockClear()
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'llm/accounts/list') return list()
    if (route === 'first-run/status') return status()
    throw new Error(`unexpected GET ${route}`)
  })
})
afterEach(cleanup)

async function settled(): Promise<void> {
  await act(async () => {
    await new Promise((done) => setTimeout(done, 0))
  })
}
const radios = (): HTMLInputElement[] => screen.queryAllByRole('radio') as HTMLInputElement[]
const pickTool = (name: string): void => {
  fireEvent.click(screen.getByTestId(`llm-provider-${name}`).querySelector('input')!)
}

async function open(from: 'setup' | 'kessel' = 'setup'): Promise<void> {
  render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'choose', from }} onClose={onClose} />)
  await settled()
}

describe('the choice of tools', () => {
  it.each(['setup', 'kessel'] as const)('from %s: its own title, every tool, none picked', async (from) => {
    await open(from)
    expect(screen.getByRole('dialog', { name: CHOOSE_TOOL_COPY.title })).toBeTruthy()
    expect(screen.getByText(CHOOSE_TOOL_COPY.intro)).toBeTruthy()
    for (const t of ['claude', 'codex', 'grok', 'gemini']) expect(screen.getByTestId(`llm-provider-${t}`)).toBeTruthy()
    expect(radios().some((r) => r.checked)).toBe(false)
  })

  it('a server that lists one tool: still the person’s choice', async () => {
    list = async () => ({ ...LIST, tools: [tool('claude', 'Claude')] })
    await open()
    expect(radios()).toHaveLength(1)
    expect(radios()[0].checked).toBe(false)
    expect(screen.queryByTestId('llm-login-label')).toBeNull()
  })

  it('a slow list: Loading, with nothing picked and nothing to start, then the choice', async () => {
    let give: () => void = () => {}
    const held = new Promise<void>((done) => (give = done))
    list = async () => {
      await held
      return LIST
    }
    await open()
    expect(screen.getByTestId('llm-list-loading')).toBeTruthy()
    expect(screen.queryByTestId('llm-login-start')).toBeNull()
    give()
    await settled()
    expect(radios().length).toBeGreaterThanOrEqual(4)
    expect(radios().some((r) => r.checked)).toBe(false)
  })

  it('a list that fails says so with Try again, then offers the choice once it answers', async () => {
    let down = true
    list = async () => {
      if (down) throw new Error('the token list is locked')
      return LIST
    }
    await open()
    expect(screen.getByText(PROVIDERS_FAILED.what)).toBeTruthy()
    expect(screen.getByTestId('llm-login-sheet').textContent).toContain('the token list is locked')
    fireEvent.click(screen.getByTestId('llm-list-retry'))
    await settled()
    expect(screen.getByText(PROVIDERS_FAILED.what)).toBeTruthy()
    down = false
    fireEvent.click(screen.getByTestId('llm-list-retry'))
    await settled()
    expect(radios().length).toBeGreaterThanOrEqual(4)
    expect(radios().some((r) => r.checked)).toBe(false)
  })

  it('a tool picked while the list is read again stays picked, with the name typed; a failed read keeps the form', async () => {
    await open()
    pickTool('grok')
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    act(() => h.changed?.())
    await settled()
    list = async () => {
      throw new Error('gone')
    }
    act(() => h.changed?.())
    await settled()
    expect((screen.getByTestId('llm-provider-grok').querySelector('input') as HTMLInputElement).checked).toBe(true)
    expect((screen.getByTestId('llm-login-label') as HTMLInputElement).value).toBe('work')
  })

  it('opened on a named tool before the list is here (a notice): Loading, then that tool', async () => {
    let give: () => void = () => {}
    const held = new Promise<void>((done) => (give = done))
    list = async () => {
      await held
      return LIST
    }
    render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'new', tool: 'codex' }} onClose={onClose} />)
    await settled()
    expect(screen.getByTestId('llm-list-loading')).toBeTruthy()
    expect(screen.queryByTestId('llm-no-providers')).toBeNull()
    give()
    await settled()
    expect((screen.getByTestId('llm-provider-codex').querySelector('input') as HTMLInputElement).checked).toBe(true)
  })
})

describe('Do this later', () => {
  async function openFromSetup(): Promise<void> {
    await useFirstRunStore.getState().load()
    await open('setup')
  }

  it('skips setup’s step for this person, closes, and goes back to the list', async () => {
    h.daemonCliPost.mockImplementation(async (route: string, body: { row?: string }) => {
      if (route !== 'first-run/skip') throw new Error(`unexpected POST ${route}`)
      signInRow = 'skipped'
      expect(body).toEqual({ row: 'llm_sign_in' })
      return status()
    })
    await openFromSetup()
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-do-later'))
    })
    await settled()
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(closeSettings).toHaveBeenCalledTimes(1)
    expect(useFirstRunStore.getState().entries[primaryScope().id]?.doc?.rows[0].state).toBe('skipped')
  })

  it('a refusal stays on the sheet and says so; nothing is closed', async () => {
    h.daemonCliPost.mockRejectedValue(new Error('the setup list is busy'))
    await openFromSetup()
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-do-later'))
    })
    await settled()
    expect(screen.getByText(CHOOSE_TOOL_COPY.laterFailed.what)).toBeTruthy()
    expect(onClose).not.toHaveBeenCalled()
    expect(closeSettings).not.toHaveBeenCalled()
    expect((screen.getByTestId('llm-do-later') as HTMLButtonElement).disabled).toBe(false)
  })

  it('Cancel and the × only close: nothing is skipped', async () => {
    await openFromSetup()
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    fireEvent.click(screen.getByTestId('dialog-close'))
    expect(onClose).toHaveBeenCalledTimes(2)
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    expect(closeSettings).not.toHaveBeenCalled()
  })

  it('is there while the list is slow or failing too', async () => {
    list = async () => {
      throw new Error('down')
    }
    await openFromSetup()
    expect(screen.getByText(PROVIDERS_FAILED.what)).toBeTruthy()
    expect(screen.getByTestId('llm-do-later')).toBeTruthy()
  })

  it('isn’t offered from Kessel, on a step already done, or on the token page', async () => {
    await useFirstRunStore.getState().load()
    await open('kessel')
    expect(screen.queryByTestId('llm-do-later')).toBeNull()
    cleanup()
    signInRow = 'done'
    await openFromSetup()
    expect(screen.queryByTestId('llm-do-later')).toBeNull()
    cleanup()
    signInRow = 'todo'
    await useFirstRunStore.getState().load()
    render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'new' }} onClose={onClose} />)
    await settled()
    expect(screen.queryByTestId('llm-do-later')).toBeNull()
    expect(screen.getByRole('dialog', { name: 'Add a token' })).toBeTruthy()
  })
})
