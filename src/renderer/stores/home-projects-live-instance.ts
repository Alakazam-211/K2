// Home → Projects across servers: the window's one engine
// (`home-projects-live.ts`) wired to the real servers. Every read goes
// through THAT server's scope as a Home project scope
// (`homeProjectScope(scopeForHost(hostKey))`), so each server only ever
// gets its own sign-in, and a write is held to HOME_PROJECT_WRITES.

import { useEffect, useMemo } from 'react'
import { useStore } from 'zustand'
import { homeProjectScope, scopeForHost, windowHostKeyNow, LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import { daemonCliGet } from '@/lib/daemon-cli'
import { serverIdForHost } from '@/lib/server-ids'
import { fetchProjectGroups } from '@/components/Projects/projects-api'
import { parseUnreadEntry } from '@/stores/unread'
import { onProjectGroupsChanged } from '@/stores/session-events'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'
import { parseAddedProjectAddress, useHomeProjectsStore } from '@/stores/home-projects'
import type { ProjectCounts } from '@/lib/home-projects-view'
import { HOME_TICKETS_LIVE_SOCKETS, HOME_TICKETS_POLL_MS } from '@/lib/home-tickets'
import { useHomeServerStore } from '@/components/Settings/ProfilePanel/home-server'
import { connectedTicketServers, homeServerKeyNow, prepareHomeServer } from './home-tickets-instance'
import type { ProjectServerPrep } from './home-projects-live'
import { NOT_SAVED_TITLE, plainLabel } from '@/lib/home-projects-view'
import { createHomeProjectsLive, type HomeProjectsLive, type HomeProjectsLiveState } from './home-projects-live'
import { hostPool } from '@/lib/host-pool-instance'

/** A server's name on Home: "This computer", else its saved label or host. */
export function homeServerLabel(hostKey: string): string {
  if (hostKey === LOCAL_HOME_HOST) return LOCAL_SCOPE_LABEL
  const saved = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  return saved ? saved.label || saved.hostname : hostKey
}

/** Projects' check before any request to a server. Exported for tests. */
export async function prepareProjectServer(hostKey: string): Promise<ProjectServerPrep | null> {
  const prep = await prepareHomeServer(hostKey, {
    keyOnly: 'Sign in with your login to see your projects there',
    signIn: 'Sign in to see its projects.',
    noAccess: 'Your login there can’t see projects.',
  })
  // An added project's server that isn't saved here (the list came from
  // another device) was never removed: it can be added.
  if (prep?.state === 'removed') return { state: 'not-saved', detail: NOT_SAVED_TITLE }
  return prep
}

/** The scope every Home Projects request to `hostKey` uses. */
export function homeProjectScopeFor(hostKey: string): ReturnType<typeof homeProjectScope> {
  return homeProjectScope(scopeForHost(hostKey))
}

/** A server's chat counts per project, from its `thread/unread`. */
export async function fetchProjectCounts(hostKey: string): Promise<Record<string, ProjectCounts> | null> {
  const scope = homeProjectScopeFor(hostKey)
  if (!scope.serverSupports('thread-read-v1')) return null
  const raw = await daemonCliGet<{ byConversation?: unknown }>(scope, 'thread/unread')
  const rows = Array.isArray(raw?.byConversation) ? raw.byConversation : []
  const out: Record<string, ProjectCounts> = {}
  for (const row of rows) {
    const e = parseUnreadEntry(row)
    if (e && e.kind === 'project') out[e.id] = { unread: e.unread, waiting: e.waiting, muted: e.muted }
  }
  return out
}

/** Your home server's host key (Profile → Home Server, kept on this
 *  device): the stored choice while it is a server you can open, else this
 *  computer's own (desktop) or the window's server (web). Home → Projects'
 *  top section is this server's projects, whichever server the window is
 *  on, so Home doesn't change when you switch servers. */
export function homeProjectsServerKey(
  choice: string | null = useHomeServerStore.getState().choice,
): string {
  return homeServerKeyNow(choice)
}

/** The home server's key, re-read when the choice, the saved servers or
 *  the window's server change. */
export function useHomeProjectsServer(): string {
  const choice = useHomeServerStore((s) => s.choice)
  const hostsSig = useConnectHostStore((s) => `${activeHostKey(s.activeHost)}|${s.hosts.map((h) => h.id).join(',')}`)
  return useMemo(() => homeProjectsServerKey(choice), [choice, hostsSig])
}

/** Are two host keys the same server (same key, or the same server id)? */
export function sameServer(a: string, b: string): boolean {
  if (a === b) return true
  const ia = serverIdForHost(a)
  return ia !== null && ia === serverIdForHost(b)
}

/** Is an added project's server your home server? Its projects are in the
 *  top section already, so it is left out of Added. */
export function onHomeServer(hostKey: string, homeKey: string = homeProjectsServerKey()): boolean {
  return sameServer(hostKey, homeKey)
}

/** The servers the Add picker offers: every server you can open except
 *  your home server, once each (two addresses of one server are one). */
export function pickerServers(): { hostKey: string; label: string }[] {
  const own = homeProjectsServerKey()
  const ownId = serverIdForHost(own)
  const seen = new Set<string>()
  const out: { hostKey: string; label: string }[] = []
  for (const s of connectedTicketServers()) {
    if (s.hostKey === own) continue
    const id = serverIdForHost(s.hostKey)
    if (id !== null && (id === ownId || seen.has(id))) continue
    if (id !== null) seen.add(id)
    out.push(s)
  }
  return out
}

let live: HomeProjectsLive | null = null

/** The one Home Projects engine of this window. */
export function homeProjectsLive(): HomeProjectsLive {
  if (live) return live
  live = createHomeProjectsLive({
    label: homeServerLabel,
    prepare: prepareProjectServer,
    fetchGroups: (hostKey) => fetchProjectGroups(homeProjectScopeFor(hostKey)),
    fetchCounts: (hostKey) => fetchProjectCounts(hostKey),
    now: () => Date.now(),
  })
  return live
}

/** The host keys Home → Projects reads, once each: the home server when
 *  the window isn't on it (the top section), then the Added list's. */
export function addedProjectHosts(): string[] {
  const out: string[] = []
  const home = homeProjectsServerKey()
  if (!sameServer(home, windowHostKeyNow())) out.push(home)
  for (const p of useHomeProjectsStore.getState().projects) {
    const parsed = parseAddedProjectAddress(p.address)
    if (parsed && !out.includes(parsed.hostKey)) out.push(parsed.hostKey)
  }
  return out
}

/** Which saved entry, login and token-or-not answers for each server Home
 *  Projects reads (never a token): a change means read again (a sign-in,
 *  a sign-out, an edited or removed entry). */
export function projectServersSignature(): string {
  const hosts = useConnectHostStore.getState().hosts
  return addedProjectHosts()
    .map((k) => {
      const saved = k === LOCAL_HOME_HOST ? null : savedHostForKey(hosts, k)
      return saved ? `${k}|${saved.id}|${saved.username ?? ''}|${saved.token ? 1 : 0}` : `${k}|-`
    })
    .join('\n')
}

/** While `on` (Home → Projects on screen): read every server an added
 *  project lives on, again every 30 s and when one of them says its
 *  projects changed (only servers that answer get a socket, ten at most). */
export function useHomeProjectsLive(on: boolean): void {
  const hostsSig = useHomeProjectsStore((s) =>
    [...new Set(s.projects.map((p) => parseAddedProjectAddress(p.address)?.hostKey ?? ''))].filter(Boolean).join('\n'),
  )
  const liveSig = useStore(homeProjectsLive().store, (s: HomeProjectsLiveState) =>
    Object.values(s.servers)
      .filter((r) => r.state === 'live')
      .map((r) => r.hostKey)
      .sort()
      .join('\n'),
  )
  const homeKey = useHomeProjectsServer()
  // Saved servers edited, signed in or out (in any window): read again.
  const savedSig = useConnectHostStore(() => projectServersSignature())
  useEffect(() => {
    if (!on) return
    const engine = homeProjectsLive()
    void engine.refresh(addedProjectHosts())
    const poll = setInterval(() => void engine.refresh(addedProjectHosts()), HOME_TICKETS_POLL_MS)
    // A server's login coming good (a sign-in, a revive) reads it at once.
    const offAuth = hostPool.onAuth((hostKey, auth) => {
      if (auth === 'ok' && addedProjectHosts().includes(hostKey)) void engine.refresh([hostKey])
    })
    return () => {
      clearInterval(poll)
      offAuth()
    }
  }, [on, hostsSig, homeKey, savedSig])
  useEffect(() => {
    if (!on || !liveSig) return
    const engine = homeProjectsLive()
    const wanted = new Set([...hostsSig.split('\n'), homeKey])
    const hosts = liveSig
      .split('\n')
      .filter((h) => wanted.has(h))
      .slice(0, HOME_TICKETS_LIVE_SOCKETS)
    const timers = new Map<string, ReturnType<typeof setTimeout>>()
    const offs = hosts.map((h) =>
      onProjectGroupsChanged(scopeForHost(h), () => {
        const t = timers.get(h)
        if (t) clearTimeout(t)
        timers.set(
          h,
          setTimeout(() => {
            timers.delete(h)
            void engine.refresh([h])
          }, 300),
        )
      }),
    )
    return () => {
      for (const off of offs) off()
      for (const t of timers.values()) clearTimeout(t)
    }
  }, [on, liveSig, hostsSig, homeKey])
}

/** The project Home → Projects has open from another server (an added one,
 *  or your home server's while the window is elsewhere): its server and
 *  name, for the bar's centre title. Null when none is open. */
export function useOpenHomeProjectTitle(): { hostKey: string; server: string; name: string } | null {
  const selected = useStore(homeProjectsLive().store, (s) => s.selected)
  const servers = useStore(homeProjectsLive().store, (s) => s.servers)
  const saved = useHomeProjectsStore((s) => s.projects)
  // A rename of the saved server shows at once.
  const hosts = useConnectHostStore((s) => s.hosts)
  return useMemo(() => {
    if (!selected) return null
    const parsed = parseAddedProjectAddress(selected)
    if (!parsed) return null
    const group = servers[parsed.hostKey]?.groups?.find((g) => g.id === parsed.groupId)
    const item = saved.find((p) => p.address === selected)
    const name = plainLabel(group?.name ?? item?.label ?? '') || parsed.groupId
    return { hostKey: parsed.hostKey, server: homeServerLabel(parsed.hostKey), name }
    // hosts: the label reads the saved list.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected, servers, saved, hosts])
}

/** The added project open in this window, or null. */
export function useSelectedAddedProject(): string | null {
  return useStore(homeProjectsLive().store, (s) => s.selected)
}
