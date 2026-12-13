// @vitest-environment jsdom
//
// The Kessel sheet: step 1 starts from the daemon's kesselDefaults (editable), step
// 2 lists the signed-in claude, codex and grok tools (the only one chosen, one
// of several left to the person) with Use another tool, an Admin creator is told Kessel asks an Owner, Create Kessel posts and then
// opens Kessel's Chat tab in Split (terminal and Thread), and a refusal is shown plainly.
// Each step is a form (Enter moves on), a server with no tool signed in
// offers Sign in, and Kessel already there says so and opens it. The sheet
// opens centred, and with focus groups on step 1 picks Kessel's focus group.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
  openFirstAgent: vi.fn(async (_id: string, _view?: string) => true),
  openWorkspaceChat: vi.fn(async (_id: string) => true),
  defaultAgent: 'codex',
}))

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
    onLlmAccountsChanged: off,
    onSubscriptionUsageChanged: off,
    onProjectsChanged: off,
    onTunnelStatusChanged: off,
    onTunnelIdentityChanged: off,
    onPairCodeChanged: off,
    onAppHello: off,
  }
})
// The focus groups the sheet reads (the real store pulls in the projects
// store and its daemon wiring): a plain store the tests set.
vi.mock('@/stores/focus-groups', async () => {
  const { create } = await import('zustand')
  return {
    useFocusGroupsStore: create(() => ({
      focusGroupsEnabled: false,
      focusGroups: [] as Array<{ id: string; name: string; color: string | null; tabOrder: number; createdAt: number }>,
      activeFocusGroupId: null as string | null,
    })),
  }
})
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: async () => {} }))
vi.mock('@/lib/open-workspace-thread', () => ({
  openFirstAgent: (id: string, view: string) => h.openFirstAgent(id, view),
  openWorkspaceChat: (id: string) => h.openWorkspaceChat(id),
}))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { defaultAgent: string }) => unknown) => sel({ defaultAgent: h.defaultAgent }),
}))
vi.mock('@/stores/presets', () => ({
  usePresetsStore: (sel: (s: { presets: unknown[] }) => unknown) => sel({ presets: [] }),
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { CHOOSE_TOOL_COPY } from '@/components/Settings/shared/LlmLoginSheet'
import { kesselFirstView } from '@/lib/ai-tools'
import KesselSheet, {
  KESSEL_CREATE_FAILED,
  createFailedNext,
  KESSEL_MADE_ELSEWHERE,
  KESSEL_BUSY_TEXT,
  KESSEL_CLOSE_HELD,
  KESSEL_TRY_AGAIN,
  KESSEL_EXISTS_TITLE,
  KESSEL_EXISTS_INTRO,
  KESSEL_NO_TOOL_TEXT,
  KESSEL_TOOLS_FAILED,
  KESSEL_SHEET_COPY,
  KESSEL_STEP_INTRO,
  KESSEL_ADMIN_AGENT_COPY,
  isOwnerCreator,
  kesselAdminLineBlocked,
  KESSEL_BYPASS,
  onlyKesselTool,
  defaultKesselFocusGroup,
  focusGroupOptions,
  isAdminCreator,
  kesselFolderFor,
  nameProblem,
  signedInKesselTools,
} from './KesselSheet'
import { KESSEL_ADMIN_AGENT_PASSWORD_REASON, resetFirstRunForTests } from '@/stores/first-run'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { setPresenceHost, type PresenceAsk } from '@/lib/presence-confirm'
import { noteServerVersion, __resetServerScopesForTests } from '@/kessel/server-scope'
import { resetLlmAccountsForTests, parseAccountsDoc } from '@/stores/llm-accounts'
import { useKesselSheetStore } from '@/stores/kessel-sheet'
import { resetAgentTemplatesForTests, useAgentTemplatesStore } from '@/stores/agent-templates'
import { useFocusGroupsStore, type FocusGroup } from '@/stores/focus-groups'
import { useToastStore } from '@/stores/toast'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const DEFAULTS = { name: 'Kessel', handle: 'kessel', path: '/home/r/k2-agents/kessel' }

function status(over: Record<string, unknown> = {}): Record<string, unknown> {
  return { enabled: true, hidden: false, finished: false, offer: 'meet_kessel', kessel: null, kesselDefaults: DEFAULTS, rows: [], ...over }
}

function tool(name: string, display: string, accounts: Array<Record<string, unknown>>): Record<string, unknown> {
  return { tool: name, display, supported: true, subscription: name !== 'gemini', apiKeys: true, accounts }
}

const ACCOUNTS = {
  tools: [
    tool('claude', 'Claude', [{ id: 'a1', state: 'signed_in', kind: 'subscription' }]),
    tool('codex', 'Codex', [{ id: 'a2', state: 'needs_login' }, { id: 'a3', state: 'unknown', kind: 'api_key' }]),
    tool('grok', 'Grok', [{ id: 'a4', state: 'needs_login', kind: 'subscription' }]),
    tool('gemini', 'Gemini', [{ id: 'a5', state: 'signed_in', kind: 'api_key' }]),
  ],
}

let who: Record<string, unknown> = { owner: true, role: 'owner' }
/** Set by `holdWho`: the whoami answer waits for the test. */
let heldWho: Promise<Record<string, unknown>> | null = null
let accountsBody: Record<string, unknown> = ACCOUNTS
let statusBody: Record<string, unknown> = status()

beforeEach(() => {
  resetFirstRunForTests()
  resetLlmAccountsForTests()
  resetAgentTemplatesForTests()
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  h.openFirstAgent.mockClear()
  h.openWorkspaceChat.mockClear()
  h.defaultAgent = 'codex'
  who = { owner: true, role: 'owner' }
  heldWho = null
  statusBody = status()
  accountsBody = ACCOUNTS
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'first-run/status') return statusBody
    if (route === 'llm/accounts/list') return accountsBody
    if (route === 'auth/whoami') return heldWho ?? who
    throw new Error(`unexpected GET ${route}`)
  })
  // A server without Kessel's setup line, unless a test says otherwise.
  noteServerVersion('local', '0.47.0', [])
  useKesselSheetStore.setState({ isOpen: true })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, focusGroups: [], activeFocusGroupId: null })
})

afterEach(() => {
  cleanup()
  useKesselSheetStore.setState({ isOpen: false })
  setPresenceHost(null)
  __resetServerScopesForTests()
})

/** Let every answer already given reach the sheet. The daemon is a mock that
 *  answers at once, so one turn of the event loop runs all that follows; no
 *  clock to beat on a busy machine, as `waitFor`'s one second is. */
async function settled(): Promise<void> {
  await act(async () => {
    await new Promise((done) => setTimeout(done, 0))
  })
}

async function openSheet(): Promise<void> {
  render(<KesselSheet />)
  await settled()
  expect(screen.getByTestId('kessel-name')).toBeTruthy()
}

/** On to step 2, with `pick` chosen (null: nothing touched there). */
async function toStep2(pick: string | null = 'codex'): Promise<void> {
  fireEvent.click(screen.getByTestId('kessel-next'))
  await settled()
  expect(screen.getByTestId('kessel-create')).toBeTruthy()
  const radio = pick ? screen.queryByTestId(`kessel-tool-${pick}`) : null
  if (radio) fireEvent.click(radio)
}

/** Hold the daemon's "who is this" answer; the result gives it and lets the
 *  sheet draw it. */
function holdWho(answer: Record<string, unknown>): () => Promise<void> {
  let give: (v: Record<string, unknown>) => void = () => {}
  heldWho = new Promise((resolve) => {
    give = resolve
  })
  return async () => {
    give(answer)
    await settled()
  }
}

describe('KesselSheet', () => {
  it('draws nothing while closed', () => {
    useKesselSheetStore.setState({ isOpen: false })
    const { container } = render(<KesselSheet />)
    expect(container.innerHTML).toBe('')
  })

  it('step 1 is filled from kesselDefaults and editable; the folder follows the handle', async () => {
    await openSheet()
    expect(screen.getByText(KESSEL_SHEET_COPY.step1)).toBeTruthy()
    expect((screen.getByTestId('kessel-name') as HTMLInputElement).value).toBe('Kessel')
    expect((screen.getByTestId('kessel-handle') as HTMLInputElement).value).toBe('kessel')
    expect(screen.getByTestId('kessel-folder').textContent).toBe('/home/r/k2-agents/kessel')
    fireEvent.change(screen.getByTestId('kessel-handle'), { target: { value: 'kay' } })
    expect(screen.getByTestId('kessel-folder').textContent).toBe('/home/r/k2-agents/kay')
    fireEvent.change(screen.getByTestId('kessel-handle'), { target: { value: 'a/b' } })
    expect(screen.getByTestId('kessel-handle-problem')).toBeTruthy()
    expect((screen.getByTestId('kessel-next') as HTMLButtonElement).disabled).toBe(true)
  })

  it('step 2 lists only signed-in claude, codex and grok; with several, none is chosen and nothing can be made until one is', async () => {
    await openSheet()
    await toStep2(null)
    expect(screen.getByText(KESSEL_SHEET_COPY.step2)).toBeTruthy()
    expect(screen.getByTestId('kessel-tool-claude')).toBeTruthy()
    expect(screen.getByTestId('kessel-tool-codex')).toBeTruthy()
    expect(screen.queryByTestId('kessel-tool-grok')).toBeNull()
    expect(screen.queryByTestId('kessel-tool-gemini')).toBeNull()
    expect((screen.getByTestId('kessel-tool-codex') as HTMLInputElement).checked).toBe(false)
    expect((screen.getByTestId('kessel-tool-claude') as HTMLInputElement).checked).toBe(false)
    // The server default keeps its tag; Claude's question waits for Claude.
    expect(screen.getByTestId('kessel-tools').querySelector('[data-kessel-tool=codex]')?.textContent).toContain('Server default')
    expect(screen.queryByTestId('kessel-bypass')).toBeNull()
    expect((screen.getByTestId('kessel-create') as HTMLButtonElement).disabled).toBe(true)
    fireEvent.submit(screen.getByTestId('kessel-create').closest('form')!)
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    fireEvent.click(screen.getByTestId('kessel-tool-codex'))
    expect((screen.getByTestId('kessel-create') as HTMLButtonElement).disabled).toBe(false)
  })

  it('only one signed in: it is chosen', async () => {
    accountsBody = { tools: [tool('claude', 'Claude', [{ id: 'a1', state: 'signed_in', kind: 'subscription' }]), tool('codex', 'Codex', [])] }
    await openSheet()
    await toStep2(null)
    expect((screen.getByTestId('kessel-tool-claude') as HTMLInputElement).checked).toBe(true)
  })

  it('Use another tool: Claude is signed in, Codex is wanted. The choice opens in this sheet’s place and comes back with both, neither chosen, and what was typed', async () => {
    const claude = tool('claude', 'Claude', [{ id: 'a1', state: 'signed_in', kind: 'subscription' }])
    accountsBody = { tools: [claude, tool('codex', 'Codex', [])] }
    await openSheet()
    fireEvent.change(screen.getByTestId('kessel-name'), { target: { value: 'Ada' } })
    await toStep2(null)
    fireEvent.click(screen.getByTestId('kessel-other-tool'))
    expect(screen.getByRole('dialog', { name: CHOOSE_TOOL_COPY.title })).toBeTruthy()
    expect(screen.queryByTestId('llm-do-later')).toBeNull()
    // Esc, with nothing signed in: back where the person was.
    fireEvent.keyDown(document, { key: 'Escape' })
    expect((screen.getByTestId('kessel-tool-claude') as HTMLInputElement).checked).toBe(true)
    fireEvent.click(screen.getByTestId('kessel-other-tool'))
    fireEvent.click(screen.getByTestId('llm-provider-codex').querySelector('input')!)
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'llm/accounts/add') {
        accountsBody = { tools: [claude, tool('codex', 'Codex', [{ id: 'a9', state: 'signed_in', kind: 'subscription' }])] }
        return { account: { id: 'a9' }, login: { loginId: 'l1', accountId: 'a9', tool: 'codex', label: 'work', state: 'signed_in', done: true, screen: [] } }
      }
      return { workspaceId: 'ws-kessel', name: 'Ada', path: '/home/r/k2-agents/kessel' }
    })
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-login-start'))
    })
    await settled()
    fireEvent.click(screen.getByRole('button', { name: 'Done' }))
    await settled()
    expect((screen.getByTestId('kessel-tool-claude') as HTMLInputElement).checked).toBe(false)
    expect((screen.getByTestId('kessel-tool-codex') as HTMLInputElement).checked).toBe(false)
    fireEvent.click(screen.getByTestId('kessel-tool-codex'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Ada', handle: 'kessel' })
  })

  it('an Owner or the owner token sees no Admin line', async () => {
    await openSheet()
    await toStep2()
    await act(async () => {})
    expect(screen.queryByTestId('kessel-admin-line')).toBeNull()
  })

  it('an Admin creator is told Kessel asks an Owner', async () => {
    const answerWho = holdWho({ owner: false, role: 'admin' })
    await openSheet()
    await toStep2()
    await answerWho()
    expect(screen.getByTestId('kessel-admin-line').textContent).toBe(KESSEL_SHEET_COPY.adminCreator)
  })

  it('Create Kessel posts the pick, closes and opens Kessel in Split', async () => {
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kay', path: '/home/r/k2-agents/kay' })
    await openSheet()
    fireEvent.change(screen.getByTestId('kessel-name'), { target: { value: 'Kay' } })
    fireEvent.change(screen.getByTestId('kessel-handle'), { target: { value: 'kay' } })
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    expect(screen.getByTestId('kessel-create').textContent).toBe(KESSEL_SHEET_COPY.create)
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'claude', name: 'Kay', handle: 'kay' })
    await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    expect(useKesselSheetStore.getState().isOpen).toBe(false)
  })

  it('a refusal is shown plainly and the sheet stays', async () => {
    h.daemonCliPost.mockRejectedValue(Object.assign(new Error('tool codex is not signed in'), { code: 'tool_not_signed_in' }))
    await openSheet()
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    const err = screen.getByTestId('kessel-error').textContent
    expect(err).toContain(KESSEL_CREATE_FAILED.what)
    expect(err).toContain(KESSEL_CREATE_FAILED.next)
    expect(err).toContain('The server said: tool codex is not signed in.')
    expect(screen.getByTestId('kessel-create').textContent).toBe(KESSEL_TRY_AGAIN)
    expect(useKesselSheetStore.getState().isOpen).toBe(true)
    expect(h.openFirstAgent).not.toHaveBeenCalled()
  })

  it('Kessel already made: says so and opens it', async () => {
    h.daemonCliPost.mockRejectedValue(Object.assign(new Error('409'), { code: 'kessel_exists' }))
    await openSheet()
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(screen.getByTestId('kessel-error').textContent).toBe(KESSEL_MADE_ELSEWHERE.line)
    // The status is read again, so the sheet can show the Kessel that's there.
    await waitFor(() => expect(h.daemonCliGet.mock.calls.filter((c) => c[0] === 'first-run/status').length).toBeGreaterThan(1))
    cleanup()
    resetFirstRunForTests()
    statusBody = status({ offer: null, kessel: { workspaceId: 'ws-kessel', name: 'Kessel', path: '/p' } })
    useKesselSheetStore.setState({ isOpen: true })
    render(<KesselSheet />)
    await waitFor(() => expect(screen.getByTestId('kessel-exists')).toBeTruthy())
    expect(screen.getByRole('heading').textContent).toBe(KESSEL_EXISTS_TITLE)
    expect(screen.queryByTestId('kessel-step')).toBeNull()
    fireEvent.click(screen.getByTestId('kessel-open'))
    expect(h.openWorkspaceChat).toHaveBeenCalledWith('ws-kessel')
    expect(h.openFirstAgent).not.toHaveBeenCalled()
  })

  it('Kessel made meanwhile: Create Kessel turns into the Kessel that is there', async () => {
    h.daemonCliPost.mockImplementation(async () => {
      statusBody = status({ offer: null, kessel: { workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' } })
      throw Object.assign(new Error('409'), { code: 'kessel_exists' })
    })
    await openSheet()
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    await waitFor(() => expect(screen.getByTestId('kessel-exists')).toBeTruthy())
    expect(screen.getByTestId('kessel-exists').textContent).toContain('/home/r/k2-agents/kessel')
    // Its own words, not the ones for opening the sheet later.
    expect(screen.getByRole('heading').textContent).toBe(KESSEL_MADE_ELSEWHERE.title)
    expect(screen.getByTestId('kessel-intro').textContent).toBe(KESSEL_MADE_ELSEWHERE.intro)
  })

  it('opens centred in the window, as the Settings dialogs do', async () => {
    await openSheet()
    const frame = screen.getByTestId('kessel-sheet').closest('[data-dialog-placement]')
    expect(frame?.getAttribute('data-dialog-placement')).toBe('center')
  })

  it('each step says which it is and what it is for, and names the dialog', async () => {
    await openSheet()
    expect(screen.getByTestId('kessel-step').textContent).toBe('Step 1 of 2')
    expect(screen.getByTestId('kessel-intro').textContent).toBe(KESSEL_STEP_INTRO.step1)
    expect(screen.getByRole('dialog', { name: KESSEL_SHEET_COPY.step1 })).toBeTruthy()
    await toStep2()
    expect(screen.getByTestId('kessel-step').textContent).toBe('Step 2 of 2')
    expect(screen.getByTestId('kessel-intro').textContent).toBe(KESSEL_STEP_INTRO.step2)
    expect(screen.getByRole('dialog', { name: KESSEL_SHEET_COPY.step2 })).toBeTruthy()
  })

  it('Enter moves on: step 1 goes to step 2, and on a tool it creates Kessel', async () => {
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    fireEvent.submit(screen.getByTestId('kessel-name').closest('form')!)
    await waitFor(() => expect(screen.getByTestId('kessel-create')).toBeTruthy())
    fireEvent.click(await screen.findByTestId('kessel-tool-codex'))
    await act(async () => {
      fireEvent.keyDown(screen.getByTestId('kessel-tool-codex'), { key: 'Enter' })
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Kessel', handle: 'kessel' })
  })

  it('a blank name says so and Next waits', async () => {
    await openSheet()
    fireEvent.change(screen.getByTestId('kessel-name'), { target: { value: '  ' } })
    expect(screen.getByTestId('kessel-name-problem').textContent).toBe(nameProblem(''))
    expect((screen.getByTestId('kessel-next') as HTMLButtonElement).disabled).toBe(true)
  })

  it('while Kessel is being made, Back, the tools and the × wait, and the × says why', async () => {
    h.daemonCliPost.mockImplementation(() => new Promise(() => {}))
    await openSheet()
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    const create = screen.getByTestId('kessel-create') as HTMLButtonElement
    expect(create.disabled).toBe(true)
    expect(create.textContent).toBe('Creating Kessel…')
    expect(screen.getByTestId('kessel-busy').textContent).toBe(KESSEL_BUSY_TEXT)
    expect((screen.getByTestId('kessel-back') as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByTestId('kessel-tool-claude') as HTMLInputElement).disabled).toBe(true)
    const close = screen.getByTestId('dialog-close') as HTMLButtonElement
    expect(close.disabled).toBe(true)
    expect(close.parentElement!.getAttribute('title')).toBe(KESSEL_CLOSE_HELD)
    expect(screen.getByTestId('kessel-sheet').getAttribute('aria-busy')).toBe('true')
    fireEvent.keyDown(document, { key: 'Escape' })
    expect(screen.getByTestId('kessel-sheet')).toBeTruthy()
  })

  it('no tool signed in: says so and Sign in goes to signing in', async () => {
    accountsBody = { tools: [tool('claude', 'Claude', [{ id: 'a1', state: 'needs_login', kind: 'subscription' }])] }
    await openSheet()
    await toStep2NoTool()
    expect(screen.getByTestId('kessel-no-tool').textContent).toBe(KESSEL_NO_TOOL_TEXT.kessel + KESSEL_NO_TOOL_TEXT.others)
    expect(screen.queryByTestId('kessel-create')).toBeNull()
    fireEvent.click(screen.getByTestId('kessel-sign-in'))
    const sheet = screen.getByRole('dialog', { name: CHOOSE_TOOL_COPY.title })
    expect(within(sheet).getAllByRole('radio').some((r) => (r as HTMLInputElement).checked)).toBe(false)
  })

  it('Sign in opens the choice in this sheet’s place and comes back to the step, with what was typed and the tool signed in', async () => {
    const none = [tool('claude', 'Claude', []), tool('codex', 'Codex', []), tool('grok', 'Grok', []), tool('gemini', 'Gemini', [])]
    accountsBody = { tools: none }
    await openSheet()
    fireEvent.change(screen.getByTestId('kessel-name'), { target: { value: 'Ada' } })
    fireEvent.change(screen.getByTestId('kessel-handle'), { target: { value: 'ada' } })
    await toStep2NoTool()
    // Closing with nothing signed in: the same step.
    fireEvent.click(screen.getByTestId('kessel-sign-in'))
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    expect(screen.getByTestId('kessel-no-tool')).toBeTruthy()
    // Codex, signed in with a subscription.
    fireEvent.click(screen.getByTestId('kessel-sign-in'))
    fireEvent.click(screen.getByTestId('llm-provider-codex').querySelector('input')!)
    fireEvent.change(screen.getByTestId('llm-login-label'), { target: { value: 'work' } })
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'llm/accounts/add') {
        accountsBody = { tools: none.map((t) => (t.tool === 'codex' ? tool('codex', 'Codex', [{ id: 'a9', state: 'signed_in', kind: 'subscription' }]) : t)) }
        return { account: { id: 'a9' }, login: { loginId: 'l1', accountId: 'a9', tool: 'codex', label: 'work', state: 'signed_in', done: true, screen: [] } }
      }
      return { workspaceId: 'ws-kessel', name: 'Ada', path: '/home/r/k2-agents/ada' }
    })
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-login-start'))
    })
    await settled()
    expect(h.daemonCliPost).toHaveBeenCalledWith('llm/accounts/add', { tool: 'codex', label: 'work', mode: 'this_computer' })
    // The Kessel offer would open the sheet the person is in.
    expect(screen.queryByTestId('kessel-offer')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Done' }))
    await settled()
    expect((screen.getByTestId('kessel-tool-codex') as HTMLInputElement).checked).toBe(true)
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Ada', handle: 'ada' })
  })
})

describe('KesselSheet: the signed-in tools can’t be read', () => {
  it('says so with the reason and Try again, never Loading for good; Try again recovers', async () => {
    let down = true
    const answer = h.daemonCliGet.getMockImplementation()!
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'llm/accounts/list' && down) throw new Error('the token list is locked')
      return answer(route)
    })
    await openSheet()
    fireEvent.click(screen.getByTestId('kessel-next'))
    await settled()
    expect(screen.queryByTestId('kessel-tools-loading')).toBeNull()
    const failed = screen.getByTestId('kessel-tools-failed')
    expect(failed.textContent).toContain(KESSEL_TOOLS_FAILED.what)
    expect(failed.textContent).toContain('the token list is locked')
    expect(screen.queryByTestId('kessel-create')).toBeNull()
    expect(screen.queryByTestId('kessel-bypass')).toBeNull()
    // Still down: the same words again, not a spinner.
    fireEvent.click(screen.getByTestId('kessel-tools-retry'))
    expect(screen.getByTestId('kessel-tools-loading')).toBeTruthy()
    await settled()
    expect(screen.getByTestId('kessel-tools-failed')).toBeTruthy()
    down = false
    fireEvent.click(screen.getByTestId('kessel-tools-retry'))
    await settled()
    expect(screen.queryByTestId('kessel-tools-failed')).toBeNull()
    expect(screen.getByTestId('kessel-tool-codex')).toBeTruthy()
    expect(screen.getByTestId('kessel-create')).toBeTruthy()
  })

  it('a slow list says Loading until it answers', async () => {
    const answer = h.daemonCliGet.getMockImplementation()!
    let give: () => void = () => {}
    const held = new Promise<void>((done) => (give = done))
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'llm/accounts/list') await held
      return answer(route)
    })
    await openSheet()
    fireEvent.click(screen.getByTestId('kessel-next'))
    await settled()
    expect(screen.getByTestId('kessel-tools-loading')).toBeTruthy()
    expect((screen.getByTestId('kessel-create') as HTMLButtonElement).disabled).toBe(true)
    give()
    await settled()
    expect(screen.getByTestId('kessel-tool-codex')).toBeTruthy()
  })
})

describe('KesselSheet: the first open of Kessel’s chat', () => {
  const created = async (pick: string, over: Record<string, unknown> = {}, accept = false): Promise<void> => {
    accountsBody = { tools: [tool('claude', 'Claude', [{ id: 'a1', state: 'signed_in', kind: 'subscription' }]), tool('codex', 'Codex', [{ id: 'a2', state: 'signed_in', kind: 'subscription' }]), tool('grok', 'Grok', [{ id: 'a4', state: 'signed_in', kind: 'subscription' }])] }
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/p', ...over })
    useToastStore.setState({ toasts: [] })
    await openSheet()
    await toStep2(pick)
    if (accept) fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
  }
  const lines = (): string[] => useToastStore.getState().toasts.map((t) => t.message)

  it.each(['codex', 'grok'])('%s: Thread view, nothing said of a terminal', async (pick) => {
    await created(pick)
    expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', 'thread')
    expect(lines()).toEqual([])
  })

  it('Claude, its bypass question not accepted: Split, and the line says to answer in the terminal', async () => {
    await created('claude')
    expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', 'split')
    expect(lines()).toEqual(['Answer what Claude asks in the terminal on the left. Your agent starts once you have.'])
  })

  it('Claude, accepted and recorded: still Split, as Claude may ask something of its own first, with no line', async () => {
    await created('claude', { bypassConsent: 'accepted' }, true)
    expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', 'split')
    expect(lines()).toEqual([])
  })

  it('the first-view rule', () => {
    expect(kesselFirstView('codex', null)).toEqual({ view: 'thread', asks: false })
    expect(kesselFirstView('grok', 'not_claude')).toEqual({ view: 'thread', asks: false })
    expect(kesselFirstView('claude', null)).toEqual({ view: 'split', asks: true })
    expect(kesselFirstView('claude', 'failed')).toEqual({ view: 'split', asks: true })
    expect(kesselFirstView('claude', 'accepted')).toEqual({ view: 'split', asks: false })
  })
})

describe('KesselSheet: a tool Kessel can’t run on', () => {
  it('a saved Gemini token isn’t one of Kessel’s tools, and Sign in leads to an agent on it: both sheets close', async () => {
    accountsBody = { tools: [tool('claude', 'Claude', []), tool('gemini', 'Gemini', [{ id: 'g1', state: 'signed_in', kind: 'api_key' }])] }
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'agents/ensure-cli') return { ok: true, installed: false }
      throw new Error(`unexpected POST ${route}`)
    })
    await openSheet()
    await toStep2NoTool()
    fireEvent.click(screen.getByTestId('kessel-sign-in'))
    fireEvent.click(screen.getByTestId('llm-provider-gemini').querySelector('input')!)
    await act(async () => {
      fireEvent.click(screen.getByTestId('llm-make-agent'))
    })
    expect(useKesselSheetStore.getState().isOpen).toBe(false)
    expect(useAgentTemplatesStore.getState()).toMatchObject({ createOpen: true, createTool: 'gemini' })
  })
})

/** An open Focus group list's option, by its value. */
async function pickOption(value: string): Promise<HTMLElement> {
  const menu = await screen.findByTestId('setting-dropdown-menu')
  const option = menu.querySelector<HTMLElement>(`[data-value="${value}"]`)
  if (!option) throw new Error(`no option ${value}`)
  return option
}

const GROUPS: FocusGroup[] = [
  { id: 'fg-ops', name: 'Ops', color: null, tabOrder: 0, createdAt: 1 },
  { id: 'fg-home', name: 'Home', color: null, tabOrder: 1, createdAt: 1 },
]

describe('KesselSheet focus group', () => {
  it('focus groups off: no picker, and Create Kessel sends no focusGroup', async () => {
    useFocusGroupsStore.setState({ focusGroupsEnabled: false, focusGroups: GROUPS, activeFocusGroupId: 'fg-ops' })
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    expect(screen.queryByTestId('kessel-focus-group')).toBeNull()
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Kessel', handle: 'kessel' })
  })

  it('focus groups on with no groups: no picker', async () => {
    useFocusGroupsStore.setState({ focusGroupsEnabled: true, focusGroups: [], activeFocusGroupId: null })
    await openSheet()
    expect(screen.queryByTestId('kessel-focus-group')).toBeNull()
  })

  it('focus groups on: the picker starts on the active group and Create Kessel posts it', async () => {
    useFocusGroupsStore.setState({ focusGroupsEnabled: true, focusGroups: GROUPS, activeFocusGroupId: 'fg-home' })
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    const picker = screen.getByTestId('kessel-focus-group')
    expect(picker.getAttribute('aria-label')).toBe('Focus group')
    expect(picker.textContent).toContain('Home')
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Kessel', handle: 'kessel', focusGroup: 'fg-home' })
  })

  it('a group picked in the sheet is the one posted; No group posts none', async () => {
    useFocusGroupsStore.setState({ focusGroupsEnabled: true, focusGroups: GROUPS, activeFocusGroupId: 'fg-home' })
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    fireEvent.click(screen.getByTestId('kessel-focus-group'))
    fireEvent.click(await pickOption('fg-ops'))
    expect(screen.getByTestId('kessel-focus-group').textContent).toContain('Ops')
    fireEvent.click(screen.getByTestId('kessel-focus-group'))
    fireEvent.click(await pickOption(''))
    expect(screen.getByTestId('kessel-focus-group').textContent).toContain('No group')
    await toStep2()
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Kessel', handle: 'kessel' })
  })
})

async function toStep2NoTool(): Promise<void> {
  fireEvent.click(screen.getByTestId('kessel-next'))
  await waitFor(() => expect(screen.getByTestId('kessel-sign-in')).toBeTruthy())
}

describe('KesselSheet bypass question (step 2, Claude only)', () => {
  const BODY =
    'Kessel runs Claude in a mode where it can run commands and change or delete files without asking you first. ' +
    'Claude asks you to accept this once. You can accept it here instead of in the terminal. ' +
    "This covers every Claude session in Kessel's workspace. " +
    'To have Claude ask again the next time one starts, go to Workspace settings → Agent.'

  it('shows for Claude only, in the plan’s words, with two equal answers and nothing focused', async () => {
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    await toStep2()
    expect(screen.queryByTestId('kessel-bypass')).toBeNull()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    const block = screen.getByTestId('kessel-bypass')
    expect(screen.getByTestId('kessel-bypass-heading').textContent).toBe('Let Kessel work without asking first')
    expect(KESSEL_BYPASS.heading).toBe('Let Kessel work without asking first')
    expect(screen.getByTestId('kessel-bypass-body').textContent).toBe(BODY)
    const accept = screen.getByTestId('kessel-bypass-accept') as HTMLButtonElement
    const notNow = screen.getByTestId('kessel-bypass-not-now') as HTMLButtonElement
    expect(accept.textContent).toBe('Accept for Kessel')
    expect(notNow.textContent).toBe('Not now')
    // Equal weight: the same button, the same look; neither is the default.
    expect(accept.className).toBe(notNow.className)
    expect(accept.getAttribute('aria-pressed')).toBe('false')
    expect(notNow.getAttribute('aria-pressed')).toBe('false')
    expect(accept.type).toBe('button')
    expect(notNow.type).toBe('button')
    expect(document.activeElement).not.toBe(accept)
    expect(document.activeElement).not.toBe(notNow)
    expect(accept.hasAttribute('autofocus')).toBe(false)
    expect(notNow.hasAttribute('autofocus')).toBe(false)
    expect(block.getAttribute('role')).toBe('group')
    // Another tool: gone again.
    fireEvent.click(screen.getByTestId('kessel-tool-codex'))
    expect(screen.queryByTestId('kessel-bypass')).toBeNull()
  })

  it('the chosen answer has a check mark and the status line says what it does; before a choice, neither', async () => {
    await openSheet()
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    const accept = screen.getByTestId('kessel-bypass-accept')
    const notNow = screen.getByTestId('kessel-bypass-not-now')
    // The line is there, empty, before any choice (so a change is announced).
    const line = screen.getByTestId('kessel-bypass-choice')
    const checks = (el: Element): Element[] => [...el.querySelectorAll('[data-k2-icon="check"]')]
    expect(line.getAttribute('role')).toBe('status')
    expect(line.textContent).toBe('')
    expect(checks(screen.getByTestId('kessel-bypass'))).toHaveLength(0)

    fireEvent.click(accept)
    expect(checks(accept)).toHaveLength(1)
    expect(checks(accept)[0].getAttribute('aria-hidden')).toBe('true')
    expect(checks(notNow)).toHaveLength(0)
    expect(accept.textContent).toBe('Accept for Kessel')
    expect(screen.getByTestId('kessel-bypass-choice')).toBe(line)
    expect(line.textContent).toBe("Claude won't ask. This is saved when you create Kessel.")

    fireEvent.click(notNow)
    expect(checks(notNow)).toHaveLength(1)
    expect(checks(accept)).toHaveLength(0)
    expect(line.textContent).toBe('Claude will ask in its terminal.')
    expect(accept.className).toBe(notNow.className)
  })

  it('Accept for Kessel rides the create call; Not now takes it back', async () => {
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    expect(screen.getByTestId('kessel-bypass-accept').getAttribute('aria-pressed')).toBe('true')
    fireEvent.click(screen.getByTestId('kessel-bypass-not-now'))
    expect(screen.getByTestId('kessel-bypass-accept').getAttribute('aria-pressed')).toBe('false')
    expect(screen.getByTestId('kessel-bypass-not-now').getAttribute('aria-pressed')).toBe('true')
    fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'claude', name: 'Kessel', handle: 'kessel', bypassConsent: true })
  })

  it('an accept the server could not record still makes Kessel, and a toast says where to accept again', async () => {
    useToastStore.setState({ toasts: [] })
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel', bypassConsent: 'failed' })
    await openSheet()
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    const line = "Your accept for Kessel didn't save. Claude asks in its terminal instead. You can accept again in Workspace settings → Agent."
    expect(KESSEL_BYPASS.failed('Claude')).toBe(line)
    const toasts = useToastStore.getState().toasts
    expect(toasts.map((t) => [t.message, t.type])).toEqual([[line, 'warning']])
    useToastStore.setState({ toasts: [] })
  })

  it('an accept that was recorded shows no toast', async () => {
    useToastStore.setState({ toasts: [] })
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel', bypassConsent: 'accepted' })
    await openSheet()
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    expect(useToastStore.getState().toasts.filter((t) => t.message.includes('accept'))).toEqual([])
  })

  it('an accept left on Claude is not sent for another tool', async () => {
    h.daemonCliPost.mockResolvedValue({ workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' })
    await openSheet()
    await toStep2()
    fireEvent.click(screen.getByTestId('kessel-tool-claude'))
    fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
    fireEvent.click(screen.getByTestId('kessel-tool-codex'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('kessel-create'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('first-run/kessel', { tool: 'codex', name: 'Kessel', handle: 'kessel' })
  })
})

describe('Kessel sheet helpers', () => {
  it('says Kessel, in the words K2 Design approved', () => {
    expect(KESSEL_STEP_INTRO.step1).toBe('Kessel is K2\u2019s own agent. It works in its own folder on this server.')
    expect(KESSEL_SHEET_COPY.step2).toBe('Choose Kessel\u2019s tool')
    expect(KESSEL_SHEET_COPY.create).toBe('Create Kessel')
    expect(KESSEL_MADE_ELSEWHERE.intro).toBe('This one wasn\u2019t made, since a server has one Kessel. Open it to talk with it in its Thread.')
    expect(KESSEL_EXISTS_TITLE).toBe('Kessel is already on this server')
    expect(KESSEL_EXISTS_INTRO).toBe('Open Kessel to talk with it in its Thread.')
    expect(KESSEL_BUSY_TEXT).toBe('Making Kessel\u2019s folder and starting it\u2026')
    expect(KESSEL_NO_TOOL_TEXT.kessel).toBe('None is signed in yet. Sign in to Claude, Codex or Grok to make Kessel.')
    expect(KESSEL_NO_TOOL_TEXT.others).toBe('Do you use Gemini or Antigravity? Press Sign in, choose yours and make another agent with it.')
    expect(KESSEL_CREATE_FAILED.what).toBe('K2 couldn\u2019t create Kessel.')
  })

  it('the focus-group picker is Workspace settings\u2019 options, starting on the active group', () => {
    expect(focusGroupOptions(GROUPS)).toEqual([
      { value: '', label: 'No group' },
      { value: 'fg-ops', label: 'Ops' },
      { value: 'fg-home', label: 'Home' },
    ])
    expect(defaultKesselFocusGroup(GROUPS, 'fg-home')).toBe('fg-home')
    expect(defaultKesselFocusGroup(GROUPS, 'fg-gone')).toBe('')
    expect(defaultKesselFocusGroup(GROUPS, null)).toBe('')
  })

  it('a folder K2 cannot write gets its own next step; anything else the general one', () => {
    expect(createFailedNext("couldn't make the folder /home/a/k2-agents/kessel: Permission denied")).toBe(KESSEL_CREATE_FAILED.permission)
    expect(createFailedNext('EACCES: open /x')).toBe(KESSEL_CREATE_FAILED.permission)
    expect(createFailedNext('tool codex is not signed in')).toBe(KESSEL_CREATE_FAILED.next)
  })

  it('signed-in tools follow the llm_sign_in rule', () => {
    expect(signedInKesselTools(parseAccountsDoc(ACCOUNTS)).map((t) => t.tool)).toEqual(['claude', 'codex'])
    expect(signedInKesselTools(null)).toEqual([])
  })

  it('the only tool is chosen; with none or several the person chooses', () => {
    const [claude, codex] = [{ tool: 'claude', display: 'Claude' }, { tool: 'codex', display: 'Codex' }]
    expect(onlyKesselTool([codex])).toBe('codex')
    expect(onlyKesselTool([claude, codex])).toBeNull()
    expect(onlyKesselTool([])).toBeNull()
  })

  it('an Admin creator is an Admin login, not an Owner or the owner token', () => {
    expect(isAdminCreator({ owner: false, role: 'admin' })).toBe(true)
    expect(isAdminCreator({ owner: true, role: 'owner' })).toBe(false)
    expect(isAdminCreator({ owner: true })).toBe(false)
    expect(isAdminCreator({ role: 'member' })).toBe(false)
    expect(isAdminCreator(null)).toBe(false)
  })

  it('the folder is the default folder parent plus the handle', () => {
    expect(kesselFolderFor(DEFAULTS, ' kay ')).toBe('/home/r/k2-agents/kay')
    expect(kesselFolderFor(null, 'kessel')).toBe('~/k2-agents/kessel')
  })

  // ── "Your other agents" (prd-k5-admin-agent-v3 C-16, copy approved 12-05) ──

  describe('the "Your other agents" line', () => {
    beforeEach(() => {
      noteServerVersion('local', '0.47.0', ['admin-agent-setup-v1'])
    })
    const MADE = { workspaceId: 'ws-kessel', name: 'Kessel', path: '/home/r/k2-agents/kessel' }
    const needsPassword = (): DaemonHttpError =>
      new DaemonHttpError('needs the owner', 403, 'vault_presence_required', { code: 'vault_presence_required' }, {
        ok: false,
        error: { code: 'vault_presence_required' },
        confirm: { action: 'admin-agents', secretId: 'setup:kessel' },
      })

    it('an Owner sees it ticked under its heading, with What this allows closed, in the approved words', async () => {
      await openSheet()
      await toStep2()
      const box = await screen.findByTestId('kessel-admin-agent')
      expect(box.textContent).toContain('Your other agents')
      expect(KESSEL_ADMIN_AGENT_COPY.line).toBe("Let Kessel manage your other agents' permissions. You can turn this off any time.")
      expect(box.textContent).toContain(KESSEL_ADMIN_AGENT_COPY.line)
      expect((screen.getByTestId('kessel-admin-agent-line') as HTMLInputElement).checked).toBe(true)
      const allows = screen.getByTestId('kessel-admin-agent-allows') as HTMLDetailsElement
      expect(allows.open).toBe(false)
      expect(allows.textContent).toContain('What this allows')
      expect(allows.textContent).toContain('It still asks before changing your Org Chart.')
      expect(KESSEL_ADMIN_AGENT_PASSWORD_REASON).toBe("Confirm with your password to let Kessel manage your other agents' permissions.")
    })

    it('with Claude, step 2 reads: the tools, the bypass tile, Your other agents, then Back and Create', async () => {
      await openSheet()
      await toStep2()
      fireEvent.click(screen.getByTestId('kessel-tool-claude'))
      await screen.findByTestId('kessel-admin-agent')
      const order = ['kessel-tools', 'kessel-bypass', 'kessel-admin-agent', 'kessel-back', 'kessel-create'].map((id) => screen.getByTestId(id))
      for (let i = 1; i < order.length; i++) {
        expect(order[i - 1].compareDocumentPosition(order[i]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
      }
    })

    it('ticked with Accept for Kessel: the create after the password carries both', async () => {
      setPresenceHost(async () => 'tok-2')
      h.daemonCliPost.mockRejectedValueOnce(needsPassword()).mockResolvedValueOnce(MADE)
      await openSheet()
      await toStep2()
      fireEvent.click(screen.getByTestId('kessel-tool-claude'))
      fireEvent.click(screen.getByTestId('kessel-bypass-accept'))
      await screen.findByTestId('kessel-admin-agent-line')
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost).toHaveBeenCalledTimes(2)
      expect(h.daemonCliPost.mock.calls[0][1]).toMatchObject({ adminAgent: true, bypassConsent: true })
      expect(h.daemonCliPost.mock.calls[1][1]).toMatchObject({ adminAgent: true, bypassConsent: true, adminAgentConfirmToken: 'tok-2' })
    })

    it('unticked, Create Kessel sends no adminAgent', async () => {
      h.daemonCliPost.mockResolvedValue(MADE)
      await openSheet()
      await toStep2()
      fireEvent.click(await screen.findByTestId('kessel-admin-agent-line'))
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
      expect(h.daemonCliPost.mock.calls[0][1]).not.toHaveProperty('adminAgent')
    })

    it('an Admin gets no tick box, only the line that an Owner can', async () => {
      const answerWho = holdWho({ owner: false, role: 'admin' })
      await openSheet()
      await toStep2()
      // Until the daemon says who this is, neither shows.
      expect(screen.queryByTestId('kessel-admin-agent-line')).toBeNull()
      expect(screen.queryByTestId('kessel-admin-agent-admin-line')).toBeNull()
      await answerWho()
      expect(screen.getByTestId('kessel-admin-agent-admin-line').textContent).toBe(
        "An Owner can let Kessel manage your other agents' permissions, in Kessel's Agent tab.",
      )
      expect(screen.queryByTestId('kessel-admin-agent-line')).toBeNull()
    })

    it('a server that does not take it shows no line and sends no adminAgent', async () => {
      noteServerVersion('local', '0.46.20', [])
      h.daemonCliPost.mockResolvedValue(MADE)
      await openSheet()
      await toStep2()
      await act(async () => {})
      expect(screen.queryByTestId('kessel-admin-agent')).toBeNull()
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost.mock.calls[0][1]).not.toHaveProperty('adminAgent')
    })

    it('ticked: the password is asked before anything is made, with the approved line, and sent with the create', async () => {
      const asks: PresenceAsk[] = []
      setPresenceHost(async (_scope, ask) => {
        asks.push(ask)
        return 'tok-1'
      })
      h.daemonCliPost.mockRejectedValueOnce(needsPassword()).mockResolvedValueOnce(MADE)
      await openSheet()
      await toStep2()
      await screen.findByTestId('kessel-admin-agent-line')
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(asks).toEqual([{ action: 'admin-agents', secretId: 'setup:kessel', reason: KESSEL_ADMIN_AGENT_PASSWORD_REASON }])
      expect(h.daemonCliPost).toHaveBeenCalledTimes(2)
      expect(h.daemonCliPost.mock.calls[1][1]).toMatchObject({ adminAgent: true, adminAgentConfirmToken: 'tok-1' })
      await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    })

    it('a cancelled password makes nothing and the sheet stays', async () => {
      setPresenceHost(async () => null)
      h.daemonCliPost.mockRejectedValueOnce(needsPassword())
      await openSheet()
      await toStep2()
      await screen.findByTestId('kessel-admin-agent-line')
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
      expect(screen.getByTestId('kessel-error').textContent).toContain('Nothing was made.')
      expect(useKesselSheetStore.getState().isOpen).toBe(true)
      expect(h.openFirstAgent).not.toHaveBeenCalled()
    })

    // 0.47.5: a fresh Linux server with no way to confirm it's the Owner
    // (no Touch ID, no sign-in of theirs with a password). Never a dead end.
    const noProof = (): DaemonHttpError =>
      new DaemonHttpError('no way yet', 409, 'vault_presence_required', { code: 'vault_presence_required', hint: 'no way to yet' }, {
        ok: false,
        error: { code: 'vault_presence_required', hint: 'no way to yet' },
        confirm: null,
      })

    it('the status says there is no way to confirm: the line shows unticked and off, says why, and Create makes Kessel without it', async () => {
      const asks: PresenceAsk[] = []
      setPresenceHost(async (_scope, ask) => {
        asks.push(ask)
        return 'tok-1'
      })
      statusBody = status({ kesselAdminConfirm: 'none' })
      h.daemonCliPost.mockResolvedValue(MADE)
      await openSheet()
      await toStep2()
      const line = (await screen.findByTestId('kessel-admin-agent-line')) as HTMLInputElement
      await waitFor(() => expect(line.checked).toBe(false))
      expect(line.disabled).toBe(true)
      expect(screen.getByTestId('kessel-admin-agent-no-proof').textContent).toBe(KESSEL_ADMIN_AGENT_COPY.noProof)
      expect(KESSEL_ADMIN_AGENT_COPY.noProof).toContain("Kessel's Agent tab")
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
      expect(h.daemonCliPost.mock.calls[0][1]).not.toHaveProperty('adminAgent')
      expect(asks).toEqual([])
      await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    })

    it('a 409 at Create (no way to confirm) asks nothing, unticks the line with why, and the next Create makes Kessel', async () => {
      const asks: PresenceAsk[] = []
      setPresenceHost(async (_scope, ask) => {
        asks.push(ask)
        return 'tok-1'
      })
      h.daemonCliPost.mockRejectedValueOnce(noProof()).mockResolvedValueOnce(MADE)
      await openSheet()
      await toStep2()
      const line = (await screen.findByTestId('kessel-admin-agent-line')) as HTMLInputElement
      expect(line.checked).toBe(true)
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(asks).toEqual([])
      expect(h.openFirstAgent).not.toHaveBeenCalled()
      expect(useKesselSheetStore.getState().isOpen).toBe(true)
      expect(screen.queryByTestId('kessel-error')).toBeNull()
      expect(line.checked).toBe(false)
      expect(line.disabled).toBe(true)
      expect(screen.getByTestId('kessel-admin-agent-no-proof').textContent).toBe(KESSEL_ADMIN_AGENT_COPY.noProof)
      expect((screen.getByTestId('kessel-create') as HTMLButtonElement).disabled).toBe(false)
      await act(async () => {
        fireEvent.click(screen.getByTestId('kessel-create'))
      })
      expect(h.daemonCliPost).toHaveBeenCalledTimes(2)
      expect(h.daemonCliPost.mock.calls[0][1]).toMatchObject({ adminAgent: true })
      expect(h.daemonCliPost.mock.calls[1][1]).not.toHaveProperty('adminAgent')
      await waitFor(() => expect(h.openFirstAgent).toHaveBeenCalledWith('ws-kessel', expect.any(String)))
    })

    it('the status says it can be confirmed (the owner account password on Linux): the line stays ticked and asks as before', async () => {
      statusBody = status({ kesselAdminConfirm: 'available' })
      await openSheet()
      await toStep2()
      const line = (await screen.findByTestId('kessel-admin-agent-line')) as HTMLInputElement
      expect(line.checked).toBe(true)
      expect(line.disabled).toBe(false)
      expect(screen.queryByTestId('kessel-admin-agent-no-proof')).toBeNull()
    })

    it('kesselAdminLineBlocked: the status none, or a refusal', () => {
      expect(kesselAdminLineBlocked('none', false)).toBe(true)
      expect(kesselAdminLineBlocked('available', true)).toBe(true)
      expect(kesselAdminLineBlocked('available', false)).toBe(false)
      expect(kesselAdminLineBlocked(undefined, false)).toBe(false)
    })

    it('isOwnerCreator: the owner token or an Owner login only', () => {
      expect(isOwnerCreator({ owner: true })).toBe(true)
      expect(isOwnerCreator({ owner: false, role: 'owner' })).toBe(true)
      expect(isOwnerCreator({ owner: false, role: 'admin' })).toBe(false)
      expect(isOwnerCreator(null)).toBe(false)
    })
  })
})
