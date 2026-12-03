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

import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { useIsYouAuthor } from '@/components/Settings/sections/useNotifyPrefs'
import { fetchTicketWhoami } from './useTicketMe'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'
import {
  assignFeedback,
  commentFeedback,
  fetchFeedbackBrief,
  fetchFeedbackShow,
  resolveFeedback,
  type FeedbackBrief,
  type FeedbackCommentResult,
  type FeedbackShow,
  olderServerTicketMe,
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

/** Is this author "you"? On the window's server, today's rule (the owner
 *  and the logins linked to the owner). For a Home ticket, the names THAT
 *  ticket's server gives your sign-in there (its whoami's `ticketMe`), never
 *  the window's: the same name can be someone else on another server. While
 *  that server's whoami loads (or if it fails), no one is "you". */
export function useTicketIsYou(): (author: string) => boolean {
  const scope = useContext(TicketScopeContext)
  const windowIsYou = useIsYouAuthor()
  const [names, setNames] = useState<readonly string[] | null>(null)
  useEffect(() => {
    if (!scope) return
    let live = true
    setNames(null)
    fetchTicketWhoami(scope).then(
      (w) => {
        if (live) setNames(olderServerTicketMe(w))
      },
      (e: unknown) => {
        console.warn('[tickets] whoami on the ticket’s server failed; no one is "you" there', e)
        if (live) setNames([])
      },
    )
    return () => {
      live = false
    }
  }, [scope])
  const serverIsYou = useCallback(
    (author: string): boolean => (names ?? []).includes(author.trim().toLowerCase()),
    [names],
  )
  return scope ? serverIsYou : windowIsYou
}

/** The key a ticket's draft (text and files) is kept under: the ticket id on
 *  the window's server, `<hostKey>|<id>` for a Home ticket. */
export function useTicketDraftKey(ticketId: string): string {
  const scope = useContext(TicketScopeContext)
  return scope ? `${scope.hostKey}|${ticketId}` : ticketId
}

/** The ticket's own server: the provider's (Home), else the window's. */
export function useTicketScope(): ServerScope {
  return useContext(TicketScopeContext) ?? primaryScope()
}

/** True for a ticket (in a Home view) on a server other than the one this
 *  window is on. Such a ticket has no agent terminal, no Thread pane and no
 *  "Open in window" (all three are the window's server's). A ticket on the
 *  window's own server keeps them, though its requests still go through its
 *  pinned Home scope. Re-read when the window switches servers. */
export function useTicketIsElsewhere(): boolean {
  const scope = useContext(TicketScopeContext)
  // Subscribed so a server switch re-renders; the answer is the scope's.
  useConnectHostStore((s) => activeHostKey(s.activeHost))
  if (!scope) return false
  return !scope.isWindowHost()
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
