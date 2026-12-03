// Home Tickets — the app's engine over the real stores (see
// `stores/home-tickets.ts` for what it does). Kept apart so the engine's
// tests inject every dependency.

import { useEffect } from 'react'
import { useStore } from 'zustand'
import { homeTicketScope, reportedSupports, scopeForHost, windowHostKeyNow, LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { useHomeServerStore } from '@/components/Settings/ProfilePanel/home-server'
import { LOCAL_HOME_HOST, homeHostKey, savedHostForKey } from '@/lib/host-key'
import { openableHosts } from '@/lib/voice-chat-only'
import { isWebClient } from '@/lib/is-web'
import { homeLoginUnconfirmed } from '@/lib/host-pool'
import { hostPool } from '@/lib/host-pool-instance'
import { roleAllowsRoom } from '@/lib/host-pool'
import { serverIdForHost } from '@/lib/server-ids'
import type { ReportedFeatureKey } from '@/lib/reported-features'
import { onFeedbackChanged } from '@/stores/session-events'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { fetchMyTickets, fetchWaitingCount } from '@/components/Feedback/feedback-api'
import { homeTicketsBadge, type HomeTicketsBadge } from '@/lib/home-tickets'
import { createHomeTicketsEngine, type HomeTicketsEngine, type HomeTicketsHold, type HomeTicketsServerRef } from './home-tickets'

/** A saved entry that would pass for this computer's own server (its id or
 *  host key is `local`): left out, as Server Profiles does, since it can't
 *  be told apart from this computer here. */
function looksLocal(h: ConnectHost): boolean {
  return h.id === LOCAL_HOME_HOST || homeHostKey(h) === LOCAL_HOME_HOST
}

/** This computer, then every saved server you can open (not Voice & Chat
 *  only), in the switcher's order. */
export function connectedTicketServers(): HomeTicketsServerRef[] {
  const out: HomeTicketsServerRef[] = []
  if (!isWebClient()) out.push({ hostKey: LOCAL_HOME_HOST, label: LOCAL_SCOPE_LABEL })
  for (const h of openableHosts(useConnectHostStore.getState().hosts.filter((x) => !looksLocal(x)))) {
    const key = homeHostKey(h)
    if (!out.some((r) => r.hostKey === key)) out.push({ hostKey: key, label: h.label || h.hostname })
  }
  return out
}

/** Why Home can't read a server right now (null from the check = go ahead). */
export interface HomeServerPrep {
  state: 'removed' | 'sign-in' | 'offline' | 'checking' | 'no-access' | 'update-needed'
  detail: string
}

/** The words a Home page uses for a server it can't read. */
export interface HomeServerWords {
  /** A remote saved with only its key (no login). */
  keyOnly: string
  /** Signed out, or the sign-in was refused. */
  signIn: string
  /** The login there is below Member. */
  noAccess: string
  /** The feature the page needs there, and what to say when it's missing. */
  feature?: { key: ReportedFeatureKey; missing: string }
}

/** Before any request to a server for a Home page (Tickets, Projects): its
 *  reach, sign-in, role and features. A remote held by its raw key only
 *  (no username: the token is that server's owner key) gets NO request,
 *  not even the pool's check, whether or not it is the window's own
 *  server: Home asks for a sign-in with a login. */
export async function prepareHomeServer(hostKey: string, words: HomeServerWords): Promise<HomeServerPrep | null> {
  if (hostKey === LOCAL_HOME_HOST) {
    // Its instance id, for "the same server by another address".
    await hostPool.check(LOCAL_HOME_HOST, { bootOnly: true })
    return null
  }
  const saved = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  if (!saved) return { state: 'removed', detail: 'This server was removed from this computer.' }
  if (!saved.username || !saved.username.trim()) return { state: 'sign-in', detail: words.keyOnly }
  if (!saved.token && !saved.remember) return { state: 'sign-in', detail: 'No saved sign-in for this server.' }
  const entry = await hostPool.check(hostKey)
  if (entry.reach === 'offline') return { state: 'offline', detail: 'The server didn’t answer.' }
  if (entry.auth === 'signing-in') return { state: 'checking', detail: 'Signing in…' }
  if (entry.auth !== 'ok') return { state: 'sign-in', detail: entry.authNote ?? words.signIn }
  // Only a token that server's whoami confirmed as a login (`owner:
  // false`, read with the token held now) is used. The owner key (a
  // username typed in later with the key still saved), an unknown answer,
  // or one read with another token is still not a login.
  const held = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)?.token ?? ''
  if (homeLoginUnconfirmed(entry, held)) {
    return { state: 'sign-in', detail: entry.ownerKey === true ? words.keyOnly : words.signIn }
  }
  if (!roleAllowsRoom(entry.role)) return { state: 'no-access', detail: words.noAccess }
  if (words.feature && !reportedSupports(hostKey, words.feature.key)) {
    return entry.boot?.view === 'public'
      ? { state: 'sign-in', detail: words.signIn }
      : { state: 'update-needed', detail: words.feature.missing }
  }
  return null
}

/** Tickets' check before any request to a server. Exported for tests. */
export async function prepareTicketServer(hostKey: string): Promise<HomeServerPrep | null> {
  return prepareHomeServer(hostKey, {
    keyOnly: 'Sign in with your login to see your tickets there',
    signIn: 'Sign in to see your tickets there.',
    noAccess: 'Your login there can’t see tickets.',
    feature: { key: 'tickets-list-all', missing: 'This server’s version can’t list tickets across servers.' },
  })
}

/** Which servers Home reads, and which saved entry and login answers for
 *  each (never a token, only whether one is held). */
export function ticketServersSignature(): string {
  const hosts = useConnectHostStore.getState().hosts
  return connectedTicketServers()
    .map((r) => {
      const saved = r.hostKey === LOCAL_HOME_HOST ? null : savedHostForKey(hosts, r.hostKey)
      return saved ? `${r.hostKey}|${saved.id}|${saved.username ?? ''}|${saved.token ? 1 : 0}` : r.hostKey
    })
    .join('\n')
}

let engine: HomeTicketsEngine | null = null

/** The one Home Tickets engine of this window. */
export function homeTicketsEngine(): HomeTicketsEngine {
  if (engine) return engine
  engine = createHomeTicketsEngine({
    servers: connectedTicketServers,
    prepare: prepareTicketServer,
    identity: (hostKey) => ({
      serverId: serverIdForHost(hostKey),
      instanceId: hostPool.entry(hostKey)?.boot?.instanceId ?? null,
    }),
    scopeFor: (hostKey) => homeTicketScope(scopeForHost(hostKey)),
    fetchMine: (scope, opts) => fetchMyTickets(scope, opts),
    fetchCount: async (scope, signal) =>
      scope.serverSupports('tickets-badge-me') ? fetchWaitingCount({ me: true, signal }, scope) : null,
    subscribe: (hostKey, fn) => onFeedbackChanged(scopeForHost(hostKey), () => fn()),
    now: () => Date.now(),
    setInterval: (fn, ms) => setInterval(fn, ms),
    clearInterval: (h) => clearInterval(h as ReturnType<typeof setInterval>),
  })
  // A saved server added, removed or re-keyed, or which saved entry (and
  // login) answers for an address changed (two entries at one address, one
  // removed): read the list again, so a removed one's rows and its socket
  // drop at once.
  let lastKeys = ticketServersSignature()
  useConnectHostStore.subscribe(() => {
    const keys = ticketServersSignature()
    if (keys === lastKeys) return
    lastKeys = keys
    const e = engine
    if (e && e.store.getState().order.length > 0) void e.refresh()
  })
  return engine
}

/** Hold the engine while `on` (the page, or the Home bar's badge). */
export function useHomeTicketsHold(kind: HomeTicketsHold, on: boolean): void {
  useEffect(() => {
    if (!on) return
    return homeTicketsEngine().acquire(kind)
  }, [kind, on])
}

/** Your home server's host key (Profile → Home Server, kept on this
 *  device): the stored choice while it is a server you can open, else this
 *  computer's own (desktop) or the window's server (web). */
export function homeServerKeyNow(choice: string | null = useHomeServerStore.getState().choice): string {
  const servers = connectedTicketServers()
  if (choice && servers.some((s) => s.hostKey === choice)) return choice
  if (!isWebClient() && servers.some((s) => s.hostKey === LOCAL_HOME_HOST)) return LOCAL_HOME_HOST
  return windowHostKeyNow()
}

/** The Home bar's Tickets badge: every server's own count, summed; the
 *  tooltip's first server line is your home server's. */
export function useHomeTicketsBadge(on: boolean): HomeTicketsBadge {
  useHomeTicketsHold('badge', on)
  const servers = useStore(homeTicketsEngine().store, (s) => s.servers)
  const order = useStore(homeTicketsEngine().store, (s) => s.order)
  const choice = useHomeServerStore((s) => s.choice)
  return homeTicketsBadge(servers, order, Date.now(), homeServerKeyNow(choice))
}
