// The agent "Say hello to your agent" is about, and whether its AI tool can
// answer: the lead agent, else the first in the Agents sidebar
// (`first-agent.ts`). Read from stores the app keeps anyway (the workspaces,
// the AI tools with their logins, the sessions' activity), on the window's
// server. Its own file, loaded when it's needed: the setup list and
// Settings list the tours without pulling in the workspace stores.

import { primaryScope } from '@/kessel/server-scope'
import { harnessLabel, harnessOfCommand } from '@/lib/pinned-harness'
import { matchAgentPreset } from '@/lib/agent-resolve'
import { openWorkspaceView } from '@/lib/open-workspace-thread'
import { activityStore, rowForAgentName } from '@/stores/activity'
import { useFirstRunStore } from '@/stores/first-run'
import {
  pinFor,
  serverDefaultAccount,
  useLlmAccountsStore,
  watchLlmAccounts,
  type LlmAccount,
  type LlmAccountsDoc,
} from '@/stores/llm-accounts'
import { requestLlmSignIn } from '@/stores/llm-sign-in-request'
import { usePageViewStore } from '@/stores/page-view'
import { requestSessionView } from '@/stores/session-view-request'
import type { SessionViewTab } from '@/components/SessionView/sessionViewTab'
import { usePresetsStore } from '@/stores/presets'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { leadAgentOf, tourAgentRowId } from './first-agent'
import type { HelloSession, HelloToolState } from './hello-progress'
import { pickTourTarget } from './pick-target'

export interface HelloAgent {
  id: string
  name: string
  /** It is the server's lead agent. */
  lead: boolean
}

function leadAgent(): ReturnType<typeof leadAgentOf> {
  return leadAgentOf(useFirstRunStore.getState().entries[primaryScope().id]?.doc)
}

function agentById(id: string | null): HelloAgent | null {
  if (!id) return null
  const lead = leadAgent()
  const p = useProjectsStore.getState().projects.find((x) => x.id === id)
  const name = (lead?.id === id ? lead.name : null) ?? p?.agentDisplayName ?? p?.name
  return name ? { id, name, lead: lead?.id === id } : null
}

/** The lead agent, else the first one, pinned agents first (the sidebar's
 *  order). Null when there is none. */
export function helloAgent(): HelloAgent | null {
  const projects = useProjectsStore.getState().projects
  const ids = [...projects.filter((p) => p.pinned), ...projects.filter((p) => !p.pinned)].map((p) => p.id)
  const lead = leadAgent()
  return agentById(tourAgentRowId(ids, lead?.id ?? null) ?? lead?.id ?? null)
}

/** The agent whose row the sidebar marks for the tour now. */
export function ringedAgent(): HelloAgent | null {
  const pick = pickTourTarget('sidebar-agent')
  return pick.kind === 'found' ? agentById(pick.element.getAttribute('data-project-id')) : null
}

/** The AI tool `agentId` runs on: its running session's, else its own
 *  choice, else the server's default. Null: not known. */
export function toolOfAgent(agentId: string): string | null {
  const row = rowForAgentName(activityStore(primaryScope()).getState(), agentId)
  const running = row?.harness ? harnessOfCommand(row.harness) : null
  if (running) return running
  const presets = usePresetsStore.getState().presets
  const own = useProjectsStore.getState().projects.find((p) => p.id === agentId)?.defaultAgent
  const value = own || useSettingsStore.getState().defaultAgent
  return harnessOfCommand(matchAgentPreset(presets, value)?.command ?? value)
}

function accountsDoc(): LlmAccountsDoc | null {
  return useLlmAccountsStore.getState().entries[primaryScope().id]?.doc ?? null
}

/** Can this login answer? */
export function loginState(a: Pick<LlmAccount, 'kind' | 'state' | 'access'>): HelloToolState {
  if (a.kind === 'api_key') return 'ready'
  if (a.access === 'signed_out' || a.state === 'needs_login' || a.state === 'not_set_up') return 'signed_out'
  return a.state === 'signed_in' ? 'ready' : 'unknown'
}

/** Whether `tool` has a login `agentId` can answer with: the one chosen for
 *  its workspace, else the server default. A tool the app keeps no logins
 *  for signs itself in: not known. */
export function toolState(doc: LlmAccountsDoc | null, tool: string | null, agentId: string): HelloToolState {
  const t = tool ? doc?.tools.find((x) => x.tool === tool) : undefined
  if (!doc || !t || !t.supported) return 'unknown'
  const pin = pinFor(doc, 'workspace', agentId, t.tool)
  const used = (pin && t.accounts.find((a) => a.id === pin.accountId)) ?? serverDefaultAccount(t)
  if (used) return loginState(used)
  return t.liveAccountId === null ? 'signed_out' : 'unknown'
}

/** Any AI tool with a login that can answer. */
export function anyToolReady(doc: LlmAccountsDoc | null): boolean {
  return doc?.tools.some((t) => t.accounts.some((a) => loginState(a) === 'ready')) === true
}

/** The state of the tool `agent` runs on; with no agent yet, whether any
 *  tool is connected. */
export function helloTool(agent: Pick<HelloAgent, 'id'> | null): HelloToolState {
  const doc = accountsDoc()
  if (agent) return toolState(doc, toolOfAgent(agent.id), agent.id)
  return doc ? (anyToolReady(doc) ? 'ready' : 'signed_out') : 'unknown'
}

/** `agentId`'s main session, from the activity the app already shows. */
export function helloSession(agentId: string): HelloSession {
  const view = activityStore(primaryScope()).getState()
  if (!view.supported) return 'unknown'
  const row = rowForAgentName(view, agentId)
  if (!row) return 'none'
  if (row.lead.state === 'waiting' || row.display === 'waiting') return 'waiting'
  return row.lead.state === 'idle' ? 'quiet' : 'working'
}

/** Open the AI-tool step, on the tool the agent runs on when it's one that
 *  signs in there; else every tool, none picked (as setup's row). */
export function openAiToolStep(agent: Pick<HelloAgent, 'id'> | null): void {
  const tool = agent ? toolOfAgent(agent.id) : null
  const t = tool ? accountsDoc()?.tools.find((x) => x.tool === tool && x.supported) : undefined
  requestLlmSignIn(t ? { tool: t.tool, toolLabel: t.display || harnessLabel(t.tool) } : { choose: true })
}

/** Put the window on Agents. */
export function goToAgents(): void {
  useSettingsStore.getState().closeSettings()
  if (usePageViewStore.getState().page !== 'agents') usePageViewStore.getState().setPage('agents')
}

/** Open the agent's chat in the view the person last chose for it. */
export function openHelloAgent(agentId: string): void {
  void openWorkspaceView(agentId, null)
}

/** The agent's terminal is on screen beside its Thread. */
export function terminalShown(): boolean {
  return pickTourTarget('session-split-terminal').kind === 'found'
}

/** The view its chat shows now (its view menu's own), or null. */
export { pinnedChatView as chatView } from './live'

/** Show its chat in `view`; the view is remembered for it as usual. */
export function showChatView(agentId: string, view: SessionViewTab): void {
  requestSessionView(agentId, view)
}

/** The logins, once. */
export function readHelloLogins(): Promise<void> {
  return useLlmAccountsStore.getState().load(primaryScope())
}

/** Keep the logins current while the tour or its row needs them (the
 *  server says when they change). */
export function watchHelloLogins(): () => void {
  return watchLlmAccounts(primaryScope())
}

/** `cb` on any change to what this file reads. */
export function onHelloChange(cb: () => void): () => void {
  const offs = [
    useProjectsStore.subscribe(cb),
    usePresetsStore.subscribe(cb),
    useLlmAccountsStore.subscribe(cb),
    useFirstRunStore.subscribe(cb),
  ]
  return () => offs.forEach((off) => off())
}
