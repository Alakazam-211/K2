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
import { resetFirstRunForTests } from '@/stores/first-run'
import { resetLlmAccountsForTests } from '@/stores/llm-accounts'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

function tool(name: string, display: string, over: Record<string, unknown> = {}): Record<string, unknown> {
  return { tool: name, display, supported: true, subscription: name !== 'gemini', apiKeys: true, accounts: [], ...over }
}
const LIST = { canChangeDefault: true, tools: [tool('claude', 'Claude'), tool('codex', 'Codex'), tool('grok', 'Grok'), tool('gemini', 'Gemini')] }

let list: () => Promise<unknown>
const onClose = vi.fn()

beforeEach(() => {
  resetLlmAccountsForTests()
  resetFirstRunForTests()
  onClose.mockClear()
  h.daemonCliPost.mockReset()
  h.daemonCliGet.mockReset()
  list = async () => LIST
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'llm/accounts/list') return list()
    if (route === 'first-run/status') return { enabled: true, hidden: false, finished: false, offer: null, rows: [] }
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
