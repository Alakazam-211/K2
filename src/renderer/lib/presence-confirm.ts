// Loosening one of an agent's switches takes the person present (0.46.20,
// the daemon's `agent_access::presence`): the daemon answers 403
// `vault_confirm_required` naming the action (`agent-access-on`) and what
// the confirm binds to (`secretId`). `daemonCliPost` / `daemonCliPostQuery`
// then ask for a confirm here and send the same write once more with
// `confirmToken`. Nothing else is retried. The confirm comes from the sheet
// the app registers (`setPresenceHost`, `PresenceConfirmHost`: Touch ID, the
// login password or the vault password, whichever that server offers);
// without one, Touch ID where the server offers it, else the password
// prompt registered here.

import { DaemonHttpError } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'

export const AGENT_ACCESS_CONFIRM_ACTION = 'agent-access-on'

/** What the daemon asked for. */
export interface PresenceAsk {
  action: string
  secretId: string
  /** The line the confirm sheet shows (else its own words for an agent's
   *  permissions). */
  reason?: string
}

/** The app's confirm sheet: a fresh one-use token for `ask` on `scope`, or
 *  null when the person cancels. */
export type PresenceHost = (scope: ServerScope, ask: PresenceAsk) => Promise<string | null>

let host: PresenceHost | null = null

export function setPresenceHost(h: PresenceHost | null): void {
  host = h
}

/** The registered confirm sheet, if the app mounted one. */
export function presenceHost(): PresenceHost | null {
  return host
}

/** A password prompt the app registers: the method it confirms with and
 *  the password, or null when the person cancels. */
export type PresencePasswordPrompt = (ask: PresenceAsk & { methods: string[] }) => Promise<{ method: string; password: string } | null>

let passwordPrompt: PresencePasswordPrompt | null = null

export function setPresencePasswordPrompt(p: PresencePasswordPrompt | null): void {
  passwordPrompt = p
}

/** The daemon's presence ask in a refusal, or null for any other error. */
export function presenceAskOf(err: unknown): PresenceAsk | null {
  if (!(err instanceof DaemonHttpError) || err.code !== 'vault_confirm_required') return null
  const d = err.details
  if (!d || d.action !== AGENT_ACCESS_CONFIRM_ACTION || typeof d.secretId !== 'string' || d.secretId === '') return null
  return { action: d.action, secretId: d.secretId }
}

type Post = <T>(route: string, body: unknown) => Promise<T>

/** A fresh one-use confirm token for `ask`, or null when none can be made
 *  here (no Touch ID and no password prompt, or the person cancelled). */
export async function presenceToken(post: Post, ask: PresenceAsk): Promise<string | null> {
  const start = await post<{ methods?: unknown }>('vault/confirm/start', { action: ask.action, secretId: ask.secretId })
  const methods = Array.isArray(start?.methods) ? start.methods.filter((m): m is string => typeof m === 'string') : []
  let finish: Record<string, unknown>
  if (methods.includes('local-auth')) {
    finish = { action: ask.action, secretId: ask.secretId, method: 'local-auth' }
  } else if (passwordPrompt && methods.length > 0) {
    const answer = await passwordPrompt({ ...ask, methods })
    if (!answer) return null
    finish = { action: ask.action, secretId: ask.secretId, method: answer.method, password: answer.password }
  } else {
    return null
  }
  const done = await post<{ token?: unknown }>('vault/confirm/finish', finish)
  return typeof done?.token === 'string' && done.token !== '' ? done.token : null
}

/** True when `body` already carries a confirm (never ask twice). */
export function hasConfirmToken(body: unknown): boolean {
  return typeof body === 'object' && body !== null && 'confirmToken' in body
}
