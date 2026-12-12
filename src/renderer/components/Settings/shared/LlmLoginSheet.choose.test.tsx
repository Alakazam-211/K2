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
import { resetAgentTemplatesForTests, useAgentTemplatesStore } from '@/stores/agent-templates'
import { resetEnsureCliForTests } from '@/lib/ensure-cli'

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
  resetAgentTemplatesForTests()
  resetEnsureCliForTests()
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
    for (const t of ['claude', 'codex', 'grok', 'gemini', 'agy']) expect(screen.getByTestId(`llm-provider-${t}`)).toBeTruthy()
    expect(radios().some((r) => r.checked)).toBe(false)
  })

  it('a server that lists one tool: still the person’s choice', async () => {
    list = async () => ({ ...LIST, tools: [tool('claude', 'Claude')] })
    await open()
    expect(radios()).toHaveLength(2) // Claude, and Antigravity, which no server lists
    expect(radios().some((r) => r.checked)).toBe(false)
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

describe('tools Kessel can’t run on', () => {
  type Post = (route: string, body: Record<string, unknown>) => unknown
  const posts = (answer: Post): void => {
    h.daemonCliPost.mockImplementation(async (route: string, body: Record<string, unknown>) => answer(route, body))
  }
  const sent = (route: string): unknown[] => h.daemonCliPost.mock.calls.filter((c) => c[0] === route).map((c) => c[1])
  const label = (name: string): string => screen.getByTestId(`llm-provider-${name}`).querySelector('input')?.getAttribute('aria-label') ?? ''

  it('each says what the person can do; the tools Kessel runs on say nothing of it', async () => {
    await open()
    expect(label('gemini')).toBe('Gemini: API tokens only. Kessel can’t run on Gemini yet; your other agents can.')
    expect(label('agy')).toBe('Antigravity: Kessel can’t run on Antigravity yet; your other agents can.')
    for (const t of ['claude', 'codex', 'grok']) expect(label(t)).not.toContain('Kessel')
  })

  it('the token page stays as it was: no Antigravity, no word of Kessel', async () => {
    render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'new' }} onClose={onClose} />)
    await settled()
    expect(screen.queryByTestId('llm-provider-agy')).toBeNull()
    expect(label('gemini')).toBe('Gemini: API tokens only.')
  })

  it('Gemini: paste the token, it becomes the one agents use, then Make an agent with Gemini, chosen', async () => {
    posts((route) => {
      if (route === 'llm/accounts/add-key') return { account: { id: 'g1' } }
      if (route === 'llm/accounts/switch') return { ok: true }
      if (route === 'agents/ensure-cli') return { ok: true, installed: false }
      throw new Error(`unexpected POST ${route}`)
    })
    list = async () => ({ ...LIST, tools: LIST.tools.map((t) => ({ ...t, activeId: null })) })
    await open()
    pickTool('gemini')
    // Nothing to make an agent with yet: the token comes first.
    expect(screen.queryByTestId('llm-make-agent')).toBeNull()
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    fireEvent.change(screen.getByTestId('llm-key-input'), { target: { value: 'not-a-real-key-1234' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-key-add'))
    })
    await settled()
    expect(sent('llm/accounts/switch')).toEqual([{ id: 'g1' }])
    expect(screen.getByTestId('llm-key-use').textContent).toBe(CHOOSE_TOOL_COPY.inUse('Gemini'))
    expect(screen.queryByTestId('kessel-offer')).toBeNull()
    const make = screen.getByTestId('llm-make-agent')
    expect(make.textContent).toBe('Make an agent with Gemini')
    await act(async () => {
      fireEvent.click(make)
    })
    expect(sent('agents/ensure-cli')).toEqual([{ program: 'gemini' }])
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(useAgentTemplatesStore.getState()).toMatchObject({ createOpen: true, createTool: 'gemini' })
  })

  it('a default someone chose is never moved, and a Member’s token isn’t made the default', async () => {
    posts((route) => {
      if (route === 'llm/accounts/add-key') return { account: { id: 'g2' } }
      throw new Error(`unexpected POST ${route}`)
    })
    for (const doc of [
      { ...LIST, tools: LIST.tools.map((t) => (t.tool === 'gemini' ? { ...t, activeId: 'g1' } : t)) },
      { ...LIST, canChangeDefault: false },
    ]) {
      list = async () => doc
      resetLlmAccountsForTests()
      await open()
      pickTool('gemini')
      fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
      fireEvent.change(screen.getByTestId('llm-key-input'), { target: { value: 'not-a-real-key-1234' } })
      await act(async () => {
        fireEvent.click(screen.getByTestId('llm-key-add'))
      })
      await settled()
      expect(sent('llm/accounts/switch')).toEqual([])
      expect(screen.getByTestId('llm-key-use').textContent).toContain('make it the server default')
      cleanup()
    }
  })

  it('the token page’s Add never moves the default, as before', async () => {
    posts((route) => {
      if (route === 'llm/accounts/add-key') return { account: { id: 'g1' } }
      throw new Error(`unexpected POST ${route}`)
    })
    render(<LlmLoginSheet scope={primaryScope()} start={{ kind: 'new', tool: 'gemini' }} onClose={onClose} />)
    await settled()
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    fireEvent.change(screen.getByTestId('llm-key-input'), { target: { value: 'not-a-real-key-1234' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-key-add'))
    })
    expect(sent('llm/accounts/switch')).toEqual([])
    expect(screen.queryByTestId('llm-make-agent')).toBeNull()
  })

  it('a Gemini token saved before: an agent can be made without pasting another', async () => {
    list = async () => ({ ...LIST, tools: LIST.tools.map((t) => (t.tool === 'gemini' ? { ...t, activeId: 'g1', accounts: [{ id: 'g1', kind: 'api_key', state: 'signed_in' }] } : t)) })
    await open()
    pickTool('gemini')
    expect(screen.getByTestId('llm-already-saved').textContent).toContain(CHOOSE_TOOL_COPY.alreadySaved('Gemini'))
    expect(screen.getByTestId('llm-make-agent')).toBeTruthy()
  })

  it('Antigravity: no form and no sign-in to start; its button installs it when missing, then goes on', async () => {
    let installs = 0
    posts((route) => {
      if (route !== 'agents/ensure-cli') throw new Error(`unexpected POST ${route}`)
      installs += 1
      if (installs === 1) throw new Error('no network')
      return { ok: true, installed: true }
    })
    await open()
    pickTool('agy')
    expect(screen.queryByTestId('llm-login-label')).toBeNull()
    expect(screen.queryByTestId('llm-login-start')).toBeNull()
    expect(screen.getByTestId('llm-signs-in-itself').textContent).toBe(CHOOSE_TOOL_COPY.signsInItself('Antigravity'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-make-agent'))
    })
    // The install failed: said here, nothing closed, no agent sheet.
    expect(screen.getByText(CHOOSE_TOOL_COPY.installFailed('Antigravity').what)).toBeTruthy()
    expect(onClose).not.toHaveBeenCalled()
    expect(useAgentTemplatesStore.getState().createOpen).toBe(false)
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-make-agent'))
    })
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(useAgentTemplatesStore.getState()).toMatchObject({ createOpen: true, createTool: 'agy' })
  })

  it('a pasted Codex token never moves the server default, and setup goes on to Kessel', async () => {
    posts((route) => {
      if (route === 'llm/accounts/add-key') return { account: { id: 'c1' } }
      throw new Error(`unexpected POST ${route}`)
    })
    list = async () => ({ ...LIST, tools: LIST.tools.map((t) => ({ ...t, activeId: null })) })
    h.daemonCliGet.mockImplementation(async (route: string) => (route === 'llm/accounts/list' ? list() : { ...status(), offer: 'meet_kessel' }))
    await useFirstRunStore.getState().load()
    await open()
    pickTool('codex')
    fireEvent.click(screen.getByRole('radio', { name: 'Paste an API token' }))
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    fireEvent.change(screen.getByTestId('llm-key-input'), { target: { value: 'not-a-real-key-1234' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-key-add'))
    })
    await settled()
    expect(sent('llm/accounts/switch')).toEqual([])
    expect(screen.getByTestId('kessel-offer')).toBeTruthy()
  })
})

describe('Make an agent with Gemini, on a server with no Node.js', () => {
  it('says Gemini needs Node.js first and where to get it, and makes nothing', async () => {
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'agents/ensure-cli') throw new Error('installer exited 127: sh: 1: npm: not found')
      throw new Error(`unexpected POST ${route}`)
    })
    list = async () => ({ ...LIST, tools: LIST.tools.map((t) => (t.tool === 'gemini' ? { ...t, activeId: 'g1', accounts: [{ id: 'g1', kind: 'api_key', state: 'signed_in' }] } : t)) })
    await open()
    fireEvent.click(screen.getByTestId('llm-provider-gemini').querySelector('input')!)
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-make-agent'))
    })
    const note = screen.getByTestId('dialog-error').textContent
    expect(note).toBe('Gemini needs Node.js first.Install it from nodejs.org, then try again.')
    expect(onClose).not.toHaveBeenCalled()
    expect(useAgentTemplatesStore.getState().createOpen).toBe(false)
  })
})
