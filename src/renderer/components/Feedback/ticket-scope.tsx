// Which server an open ticket lives on (prd-home-cross-server-projects-
// tickets-v1 H3).
//
// The Tickets page, a ticket's window and Zen's Tickets view show the
// window's own server: no provider, and every call keeps today's
// `primaryScope()` path exactly (the calls below pass no scope at all).
// Home Tickets lists tickets from every connected server; it wraps each
// card and the open ticket in `TicketScopeProvider` with that ticket's
// server's Home scope (`homeTicketScope(scopeForHost(…))`), so a reply, a
// status change or a reassign goes to the ticket's OWN server, with your
// sign-in there, and only through the Home ticket allowlist
// (`kessel/home-writes.ts`).

import { createContext, useContext, useMemo, type ReactNode } from 'react'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import {
  assignFeedback,
  commentFeedback,
  fetchFeedbackBrief,
  fetchFeedbackShow,
  resolveFeedback,
  type FeedbackBrief,
  type FeedbackCommentResult,
  type FeedbackShow,
} from './feedback-api'

const TicketScopeContext = createContext<ServerScope | null>(null)
/** The ticket's server's name and reach, for Home's cues (the tag in the
 *  report header, "Answer <agent> on <server>…"). */
export interface TicketServerCue {
  label: string
  reach: 'ok' | 'wait' | 'off'
}
const TicketServerCueContext = createContext<TicketServerCue | null>(null)

/** Hand a ticket's server down to the ticket's card or detail. */
export function TicketScopeProvider({
  scope,
  cue = null,
  children,
}: {
  scope: ServerScope
  cue?: TicketServerCue | null
  children: ReactNode
}): React.JSX.Element {
  return (
    <TicketScopeContext.Provider value={scope}>
      <TicketServerCueContext.Provider value={cue}>{children}</TicketServerCueContext.Provider>
    </TicketScopeContext.Provider>
  )
}

/** Home's cue for a ticket on another server, or null. */
export function useTicketServerCue(): TicketServerCue | null {
  return useContext(TicketServerCueContext)
}

/** The ticket's own server: the provider's (Home), else the window's. */
export function useTicketScope(): ServerScope {
  return useContext(TicketScopeContext) ?? primaryScope()
}

/** True inside a Home view of a ticket on a server that isn't driven as the
 *  window's own (a provider is present). Such a ticket has no agent
 *  terminal and no "Open in window" (both are the window's server's). */
export function useTicketIsElsewhere(): boolean {
  return useContext(TicketScopeContext) !== null
}

type ResolveStatus = Parameters<typeof resolveFeedback>[1]

/** The ticket routes, bound to one server. */
export interface TicketCalls {
  show(id: string): Promise<FeedbackShow>
  brief(id: string): Promise<FeedbackBrief | null>
  comment(id: string, body: string, opts?: Parameters<typeof commentFeedback>[2]): Promise<FeedbackCommentResult>
  resolve(id: string, status: ResolveStatus, answer?: string): Promise<void>
  assign(id: string, usernames: string[]): ReturnType<typeof assignFeedback>
}

/** The ticket routes for `scope`. `null` = the window's server: the calls
 *  are today's, made exactly as before (no scope argument). */
export function ticketCalls(scope: ServerScope | null): TicketCalls {
  if (!scope) {
    return {
      show: (id) => fetchFeedbackShow(id),
      brief: (id) => fetchFeedbackBrief(id),
      comment: (id, body, opts) => (opts === undefined ? commentFeedback(id, body) : commentFeedback(id, body, opts)),
      resolve: (id, status, answer) => (answer === undefined ? resolveFeedback(id, status) : resolveFeedback(id, status, answer)),
      assign: (id, usernames) => assignFeedback(id, usernames),
    }
  }
  return {
    show: (id) => fetchFeedbackShow(id, scope),
    brief: (id) => fetchFeedbackBrief(id, scope),
    comment: (id, body, opts) => commentFeedback(id, body, opts ?? {}, scope),
    resolve: (id, status, answer) => resolveFeedback(id, status, answer, scope),
    assign: (id, usernames) => assignFeedback(id, usernames, scope),
  }
}

/** The ticket routes for this component's ticket. */
export function useTicketCalls(): TicketCalls {
  const scope = useContext(TicketScopeContext)
  return useMemo(() => ticketCalls(scope), [scope])
}
