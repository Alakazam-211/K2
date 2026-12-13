// @vitest-environment jsdom
//
// Who "Say hello to your agent" is about, and whether its AI tool can
// answer: whichever tool it runs on, by the login it would use.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ signIn: [] as unknown[], opened: [] as unknown[] }))
vi.mock('@/stores/llm-sign-in-request', () => ({ requestLlmSignIn: (r?: unknown) => h.signIn.push(r ?? null) }))
vi.mock('@/lib/open-workspace-thread', () => ({ openWorkspaceView: async (...a: unknown[]) => (h.opened.push(a), true) }))

import { primaryScope } from '@/kessel/server-scope'
import { __resetActivityForTests, __seedActivityForTests } from '@/stores/activity'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore } from '@/stores/first-run'
import { parseAccountsDoc, resetLlmAccountsForTests, useLlmAccountsStore } from '@/stores/llm-accounts'
import { usePageViewStore } from '@/stores/page-view'
import { usePresetsStore } from '@/stores/presets'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { anyToolReady, goToAgents, helloAgent, helloSession, helloTool, openAiToolStep, openHelloAgent, ringedAgent, toolOfAgent, toolState } from './hello-agent'

const projects = (...list: object[]): void => useProjectsStore.setState({ projects: list as never })
const preset = (id: string, command: string): object => ({ id, command, label: id, enabled: 1 })
const account = (id: string, over: object = {}): object => ({ id, kind: 'subscription', state: 'signed_in', access: 'fine', ...over })
const tool = (name: string, accounts: object[], over: object = {}): object => ({
  tool: name, display: name.toUpperCase(), supported: true, activeId: (accounts[0] as { id?: string })?.id ?? null, liveAccountId: null, pins: [], accounts, ...over,
})
const doc = (...tools: object[]) => parseAccountsDoc({ tools })
const keep = (d: ReturnType<typeof doc>): void => useLlmAccountsStore.setState({ entries: { [primaryScope().id]: { doc: d, error: null } } })
const lead = (over: object): void =>
  useFirstRunStore.setState({ entries: { [primaryScope().id]: { doc: parseFirstRunDoc(over), error: null } } })

beforeEach(() => {
  h.signIn.length = 0
  h.opened.length = 0
  usePresetsStore.setState({ presets: [preset('a', 'claude --x'), preset('b', 'codex'), preset('c', 'cursor-agent')] as never })
  useSettingsStore.setState({ defaultAgent: 'a' } as never)
})
afterEach(() => {
  projects()
  resetLlmAccountsForTests()
  resetFirstRunForTests()
  __resetActivityForTests()
  document.body.innerHTML = ''
})

describe('the agent', () => {
  it('is the lead agent, else the first one, pinned ones first', () => {
    expect(helloAgent()).toBeNull()
    projects({ id: 'p1', name: 'one', pinned: 0 }, { id: 'p2', name: 'two', agentDisplayName: 'Two', pinned: 1 })
    expect(helloAgent()).toEqual({ id: 'p2', name: 'Two', lead: false })
    lead({ kessel: { workspaceId: 'p1', name: 'Iris' } })
    expect(helloAgent()).toEqual({ id: 'p1', name: 'Iris', lead: true })
  })

  it('the one the sidebar rings is the one whose row it is', () => {
    projects({ id: 'p1', name: 'one' }, { id: 'p2', name: 'two' })
    expect(ringedAgent()).toBeNull()
    document.body.innerHTML = '<div data-tour="sidebar-agent" data-project-id="p2"></div>'
    expect(ringedAgent()).toEqual({ id: 'p2', name: 'two', lead: false })
  })
})

describe('its AI tool', () => {
  it('is its running session’s, else its own choice, else the server’s default', () => {
    projects({ id: 'p1', name: 'one' }, { id: 'p2', name: 'two', defaultAgent: 'b' }, { id: 'p3', name: 'three', defaultAgent: 'codex' })
    expect([toolOfAgent('p1'), toolOfAgent('p2'), toolOfAgent('p3')]).toEqual(['claude', 'codex', 'codex'])
  })

  it.each(['claude', 'codex', 'grok', 'gemini'])('%s: ready with a login that works, signed out without', (name) => {
    expect(toolState(doc(tool(name, [account('1')])), name, 'p1')).toBe('ready')
    expect(toolState(doc(tool(name, [account('1', { kind: 'api_key', state: 'unknown', access: null })])), name, 'p1')).toBe('ready')
    expect(toolState(doc(tool(name, [account('1', { access: 'expired' })])), name, 'p1')).toBe('ready')
    expect(toolState(doc(tool(name, [account('1', { state: 'needs_login' })])), name, 'p1')).toBe('signed_out')
    expect(toolState(doc(tool(name, [account('1', { access: 'signed_out' })])), name, 'p1')).toBe('signed_out')
    expect(toolState(doc(tool(name, [])), name, 'p1')).toBe('signed_out')
    expect(toolState(doc(tool(name, [account('1', { state: 'signing_in' })])), name, 'p1')).toBe('unknown')
  })

  it('goes by the login chosen for that agent’s workspace, not the default', () => {
    const d = doc(tool('codex', [account('1'), account('2', { state: 'needs_login' })], { pins: [{ scopeKind: 'workspace', scopeId: 'p1', tool: 'codex', accountId: '2', label: '' }] }))
    expect(toolState(d, 'codex', 'p1')).toBe('signed_out')
    expect(toolState(d, 'codex', 'p2')).toBe('ready')
  })

  it('another tool being signed in doesn’t help it; one the app keeps no logins for isn’t judged', () => {
    const d = doc(tool('claude', [account('1')]), tool('codex', []))
    expect(toolState(d, 'codex', 'p1')).toBe('signed_out')
    expect(toolState(d, 'cursor', 'p1')).toBe('unknown')
    expect(toolState(d, null, 'p1')).toBe('unknown')
    expect(toolState(null, 'claude', 'p1')).toBe('unknown')
  })

  it('with no agent yet: whether any tool is connected', () => {
    expect(helloTool(null)).toBe('unknown')
    keep(doc(tool('claude', []), tool('gemini', [account('9', { kind: 'api_key' })])))
    expect(helloTool(null)).toBe('ready')
    keep(doc(tool('claude', [])))
    expect(anyToolReady(doc(tool('claude', [])))).toBe(false)
    expect(helloTool(null)).toBe('signed_out')
  })

  it('Sign in opens on the agent’s own tool, or offers every tool', () => {
    projects({ id: 'p1', name: 'one', defaultAgent: 'b' }, { id: 'p2', name: 'two', defaultAgent: 'c' })
    keep(doc(tool('codex', [])))
    openAiToolStep({ id: 'p1' })
    openAiToolStep({ id: 'p2' })
    openAiToolStep(null)
    expect(h.signIn).toEqual([{ tool: 'codex', toolLabel: 'CODEX' }, { choose: true }, { choose: true }])
  })
})

describe('its session', () => {
  const row = (state: string): object => ({
    sessionId: 's1', agentName: 'p1', projectId: 'p1', workspacePath: '/w', harness: 'codex', display: state === 'idle' ? 'idle' : 'working',
    lead: { state, outcome: 'none', since: 1, promptId: null }, children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: null, evidenceAt: null, evidenceSource: null, reason: '', staleSince: null, confirmed: true, rev: 1,
  })
  it('reads the activity the app shows, or doesn’t know', () => {
    expect(helloSession('p1')).toBe('unknown')
    __seedActivityForTests(primaryScope(), { supported: true, rows: [row('working')] } as never)
    expect(helloSession('p1')).toBe('working')
    expect(toolOfAgent('p1')).toBe('codex')
    expect(helloSession('p2')).toBe('none')
    __seedActivityForTests(primaryScope(), { supported: true, rows: [row('waiting')] } as never)
    expect(helloSession('p1')).toBe('waiting')
    __seedActivityForTests(primaryScope(), { supported: true, rows: [row('idle')] } as never)
    expect(helloSession('p1')).toBe('quiet')
  })
})

describe('getting there', () => {
  it('closes Settings and opens Agents; opens the agent in the view the person last chose', () => {
    usePageViewStore.setState({ page: 'home' } as never)
    useSettingsStore.setState({ settingsOpen: true } as never)
    goToAgents()
    expect(usePageViewStore.getState().page).toBe('agents')
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    openHelloAgent('p1')
    expect(h.opened).toEqual([['p1', null]])
  })
})
