// Accept a tool's bypass-permissions question for one agent (plan 4b v6).
// Claude asks once, in its terminal, before it runs in bypass-permissions
// mode. A person may accept it here instead: the Kessel sheet's step 2, and
// Workspace settings → Agent. The daemon owns the record and the spawn
// (`/cli/agent-access/bypass-consent`); the renderer only asks and draws.
//
// The words are the plan's (purpose only, as plain as Claude's own menu).
// `{tool}` is the tool's display name and `{agent}` the agent's name.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'

/** The one tool this applies to. */
export const BYPASS_CONSENT_TOOL = 'claude'

export const BYPASS_CONSENT_ROUTES = {
  state: 'agent-access/bypass-consent',
  accept: 'agent-access/bypass-consent/accept',
  askAgain: 'agent-access/bypass-consent/ask-again',
} as const

/** The heading. */
export function bypassConsentHeading(agent: string): string {
  return `Let ${agent} work without asking first`
}

/** What both bodies say before any accept: what the mode does, and what an
 *  accept covers. */
function bypassConsentShared(tool: string, agent: string): string {
  return (
    `${agent} runs ${tool} in a mode where it can run commands and change or delete files without asking you first. ` +
    `${tool} asks you to accept this once. You can accept it here instead of in the terminal. ` +
    `This covers every ${tool} session in ${agent}'s workspace.`
  )
}

/** The sheet's body: it ends with where to take the accept back. */
export function bypassConsentSheetBody(tool: string, agent: string): string {
  return `${bypassConsentShared(tool, agent)} To have ${tool} ask again the next time one starts, go to Workspace settings → Agent.`
}

/** The Settings row's body: the same, said by someone already there. */
export function bypassConsentRowBody(tool: string, agent: string): string {
  return `${bypassConsentShared(tool, agent)} You can have ${tool} ask again here at any time.`
}

/** The sheet's line under the two answers: what the chosen one does. */
export function bypassConsentChoiceLine(answer: 'accept' | 'not-now', tool: string, agent: string): string {
  return answer === 'accept'
    ? `${tool} won't ask. This is saved when you create ${agent}.`
    : `${tool} will ask in its terminal.`
}

/** The two answers (equal weight; neither is focused first). */
export function bypassConsentAcceptLabel(agent: string): string {
  return `Accept for ${agent}`
}
export const BYPASS_CONSENT_NOT_NOW = 'Not now'

/** After the agent is made: the accept asked for on the sheet wasn't
 *  recorded, so the tool asks in its terminal; where to accept again. */
export function bypassConsentFailedLine(tool: string, agent: string): string {
  return `Your accept for ${agent} didn't save. ${tool} asks in its terminal instead. You can accept again in Workspace settings → Agent.`
}

/** Workspace settings → Agent: the row's title and line in its two states. */
export function bypassConsentRowLabel(tool: string, accepted: boolean): string {
  return accepted ? `${tool} starts in bypass-permissions mode without asking` : `${tool} asks before running in bypass-permissions mode`
}
/** When and who; a record without a name says only when. */
export function bypassConsentAcceptedLine(at: number | null, by: string | null): string {
  const when = at ? `Accepted on ${dateOf(at)}` : 'Accepted'
  const who = by?.trim()
  return who ? `${when} by ${who}` : when
}
export const BYPASS_CONSENT_ASKS_LINE = 'It asks once, in its terminal.'
export const BYPASS_CONSENT_ASK_AGAIN = 'Ask again'
export const BYPASS_CONSENT_ACCEPT = 'Accept'

/** A date as the person's locale writes it (no time). */
function dateOf(at: number): string {
  return new Date(at * 1000).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
}

/** The daemon's answer. */
export interface BypassConsentState {
  workspace: string
  handle: string
  /** The tool the accept is for (`claude`). */
  tool: string
  /** The tool the workspace's agent runs, when known. */
  agentTool: string | null
  /** The agent runs that tool: the row is shown. */
  applies: boolean
  accepted: boolean
  by: string | null
  /** Unix seconds. */
  at: number | null
  /** This person may accept or ask again (the daemon's own check). */
  canDecide: boolean
}

/** A daemon answer with this shape, else null (an older daemon). */
export function parseBypassConsentState(v: unknown): BypassConsentState | null {
  if (!v || typeof v !== 'object') return null
  const s = v as Record<string, unknown>
  if (typeof s.accepted !== 'boolean' || typeof s.workspace !== 'string') return null
  return {
    workspace: s.workspace,
    handle: typeof s.handle === 'string' ? s.handle : '',
    tool: typeof s.tool === 'string' ? s.tool : BYPASS_CONSENT_TOOL,
    agentTool: typeof s.agentTool === 'string' ? s.agentTool : null,
    applies: s.applies === true,
    accepted: s.accepted,
    by: typeof s.by === 'string' ? s.by : null,
    at: typeof s.at === 'number' ? s.at : null,
    canDecide: s.canDecide === true,
  }
}

export async function readBypassConsent(scope: ServerScope, workspace: string): Promise<BypassConsentState | null> {
  return parseBypassConsentState(await daemonCliGet<unknown>(scope, BYPASS_CONSENT_ROUTES.state, { workspace }))
}

export async function acceptBypassConsent(scope: ServerScope, workspace: string): Promise<BypassConsentState | null> {
  return parseBypassConsentState(await daemonCliPost<unknown>(scope, BYPASS_CONSENT_ROUTES.accept, { workspace }))
}

export async function askBypassConsentAgain(scope: ServerScope, workspace: string): Promise<BypassConsentState | null> {
  return parseBypassConsentState(await daemonCliPost<unknown>(scope, BYPASS_CONSENT_ROUTES.askAgain, { workspace }))
}
