// Home → Projects across servers: the window's one engine
// (`home-projects-live.ts`) wired to the real servers. Every read goes
// through THAT server's scope as a Home project scope
// (`homeProjectScope(scopeForHost(hostKey))`), so each server only ever
// gets its own sign-in, and a write is held to HOME_PROJECT_WRITES.

import { useEffect } from 'react'
import { useStore } from 'zustand'
import { homeProjectScope, scopeForHost, windowHostKeyNow, LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import { daemonCliGet } from '@/lib/daemon-cli'
import { serverIdForHost } from '@/lib/server-ids'
import { fetchProjectGroups } from '@/components/Projects/projects-api'
import { parseUnreadEntry } from '@/stores/unread'
import { onProjectGroupsChanged } from '@/stores/session-events'
import { useConnectHostStore } from '@/stores/connect-host'
import { parseAddedProjectAddress, useHomeProjectsStore } from '@/stores/home-projects'
import type { ProjectCounts } from '@/lib/home-projects-view'
import { HOME_TICKETS_LIVE_SOCKETS, HOME_TICKETS_POLL_MS } from '@/lib/home-tickets'
import { connectedTicketServers, prepareHomeServer, type HomeServerPrep } from './home-tickets-instance'
import { createHomeProjectsLive, type HomeProjectsLive, type HomeProjectsLiveState } from './home-projects-live'

/** A server's name on Home: "This computer", else its saved label or host. */
export function homeServerLabel(hostKey: string): string {
  if (hostKey === LOCAL_HOME_HOST) return LOCAL_SCOPE_LABEL
  const saved = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  return saved ? saved.label || saved.hostname : hostKey
}

/** Projects' check before any request to a server. Exported for tests. */
export async function prepareProjectServer(hostKey: string): Promise<HomeServerPrep | null> {
  return prepareHomeServer(hostKey, {
    keyOnly: 'Sign in with your login to see your projects there',
    signIn: 'Sign in to see its projects.',
    noAccess: 'Your login there can’t see projects.',
  })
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

/** The servers the Add picker offers: every server you can open except
 *  the one this window is on, once each (two addresses of one server are
 *  one). */
export function pickerServers(): { hostKey: string; label: string }[] {
  const own = windowHostKeyNow()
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

/** The host keys the Added list needs, once each, in list order. */
export function addedProjectHosts(): string[] {
  const out: string[] = []
  for (const p of useHomeProjectsStore.getState().projects) {
    const parsed = parseAddedProjectAddress(p.address)
    if (parsed && !out.includes(parsed.hostKey)) out.push(parsed.hostKey)
  }
  return out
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
  useEffect(() => {
    if (!on) return
    const engine = homeProjectsLive()
    void engine.refresh(addedProjectHosts())
    const poll = setInterval(() => void engine.refresh(addedProjectHosts()), HOME_TICKETS_POLL_MS)
    return () => clearInterval(poll)
  }, [on, hostsSig])
  useEffect(() => {
    if (!on || !liveSig) return
    const engine = homeProjectsLive()
    const wanted = new Set(hostsSig.split('\n'))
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
  }, [on, liveSig, hostsSig])
}

/** The added project open in this window, or null. */
export function useSelectedAddedProject(): string | null {
  return useStore(homeProjectsLive().store, (s) => s.selected)
}
