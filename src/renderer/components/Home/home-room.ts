// Home on the Agents shell — which room is showing, and the hooks that keep
// Home rows current (prd-home-v1 H2 + §6, vs-live H11–H18).
//
// Home is the Agents page with the Home roster in the sidebar. The room in
// the main area is the window's ordinary active workspace
// (`projects.activeProjectId`) — no second selection is stored. Home shows
// that room only when the active workspace is a row of the selected Home
// on the connected server; otherwise it shows the Agents empty state.
//
// Nothing here resets on a server switch: the Homes live in `stores/homes`
// (never subscribed to `onActiveHostChange`) and the page stays `home`.
// Row status comes from the connection pool (Home M2, `lib/host-pool.ts`).
// It checks each row's server every 30 s (offline: 5 s, 15 s, then 30 s),
// only while Home is on screen and the window is visible
// (`HomeShellEffects` is mounted only then). The connected server gets the
// public `/boot-status` read only, for its `instanceId` (MS81).

import { useCallback, useEffect, useMemo, useSyncExternalStore } from 'react'
import { create, useStore } from 'zustand'
import { useHomesStore, selectedHome, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { usePageViewStore } from '@/stores/page-view'
import { isWebClient } from '@/lib/is-web'
import {
  LOCAL_HOME_HOST,
  activeHomeHostKey,
  findWorkspaceForRow,
  homeAddress,
  parseHomeAddress,
  savedHostForKey,
  workspaceHandle,
} from '@/lib/home-address'
import {
  HOME_POLL_MS,
  resolveRowStatus,
  roomRowActivity,
  type RoomRowActivity,
  type RowStatus,
} from '@/lib/home-status'
import type { Room } from '@/stores/room'
import { nextCheckDelayMs, sameServerPairs } from '@/lib/host-pool'
import { hostPool } from '@/lib/host-pool-instance'
import { useHomeRoomsStore } from '@/stores/home-rooms'
import { useZenShown } from '@/lib/zen/zen-view'
import { homeAvatarSync, useHomeAvatarSync } from '@/lib/home-avatars'
import { grokBotIdFromAddress, grokRowStatus } from '@/lib/grokbots'
import { useGrokBotsStore, type GrokHostState } from '@/stores/grokbots'
import { useHomeChatStore } from '@/stores/home-chat'
import { homeChatTarget } from '@/lib/home-chat/address'
import { useSelectTopHomeRowOnEnter } from './home-auto-select'
import { roomFactsOf, type RoomFacts } from '@/lib/home-agent-status'

/** True when Home is the page and the window's active workspace is a row
 *  of the selected Home on the connected server — the room is shown. */
export function useHomeRoomSelected(): boolean {
  const onHome = usePageViewStore((s) => s.page === 'home')
  const home = useHomesStore(selectedHome)
  const activeProjectId = useProjectsStore((s) => s.activeProjectId)
  const projects = useProjectsStore((s) => s.projects)
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  // Home M4: a remote room on screen hides the window's own room.
  const remoteShown = useHomeRoomsStore((s) => s.shown !== null)
  return useMemo(() => {
    if (!onHome || !activeProjectId || remoteShown) return false
    return home.rows.some((row) => {
      const p = parseHomeAddress(row.address)
      if (!p || p.host !== connectedKey) return false
      return findWorkspaceForRow(projects, row)?.id === activeProjectId
    })
  }, [onHome, home.rows, activeProjectId, projects, connectedKey, remoteShown])
}

/** Open state of Add to Home (the nav's +, the rail's +, the empty
 *  group's +), not component-local: the rail and the nav both open it, and
 *  Zen closes it. `opener` is the control that opened it (focus goes back
 *  there on close); `justAdded` is the row it added last, washed briefly in
 *  the list. */
export const useHomeAddPickerStore = create<{
  open: boolean
  opener: HTMLElement | null
  justAdded: string | null
  setOpen: (open: boolean, opener?: HTMLElement | null) => void
  setJustAdded: (address: string | null) => void
}>((set) => ({
  open: false,
  opener: null,
  justAdded: null,
  setOpen: (open, opener = null) => set(open ? { open, opener } : { open: false }),
  setJustAdded: (justAdded) => set({ justAdded }),
}))

/** Where a row lives, for the row's machine chip. `null` = the connected
 *  server (Agents shows no place for those either). */
export function rowPlace(hostKey: string, connectedKey: string, hosts: ReturnType<typeof useConnectHostStore.getState>['hosts']): string | null {
  if (hostKey === connectedKey) return null
  if (hostKey === LOCAL_HOME_HOST) return 'This computer'
  const saved = savedHostForKey(hosts, hostKey)
  return saved ? saved.label : hostKey || 'unknown server'
}

/** Row host keys of the selected Home, in row order, without repeats. */
function homeHostKeys(home: Home): string[] {
  const keys: string[] = []
  for (const r of home.rows) {
    const p = parseHomeAddress(r.address)
    if (p && !keys.includes(p.host)) keys.push(p.host)
  }
  return keys
}

/** MS81 / answer Q2(a): the label of an earlier row's server that answers
 *  with the same `instanceId` as `hostKey`, or null. */
function useSameServerAs(hostKey: string): string | null {
  const home = useHomesStore(selectedHome)
  const hosts = useConnectHostStore((s) => s.hosts)
  const entries = useStore(hostPool.store, (s) => s.entries)
  return useMemo(() => {
    const earlier = sameServerPairs(homeHostKeys(home), entries)[hostKey]
    if (!earlier) return null
    if (earlier === LOCAL_HOME_HOST) return 'This computer'
    const saved = savedHostForKey(hosts, earlier)
    return saved ? saved.label || saved.hostname : earlier
  }, [home, entries, hostKey, hosts])
}

/** Status of a row that does not paint as a live Agents row: a row on
 *  another server (live / starting / offline / sign in / no access), or a
 *  connected-server row whose workspace is gone or still loading. */
export function useRowStatus(row: HomeRow): { status: RowStatus; place: string | null; onConnected: boolean } {
  const parsed = parseHomeAddress(row.address)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const hosts = useConnectHostStore((s) => s.hosts)
  const connectionStatus = useConnectHostStore((s) => s.connectionStatus)
  const projects = useProjectsStore((s) => s.projects)
  const hostKey = parsed?.host ?? ''
  const entry = useStore(hostPool.store, (s) => s.entries[hostKey])
  const sameServerAs = useSameServerAs(hostKey)
  const room = useHomeRoomsStore((s) => s.entries[row.address]?.room ?? null)
  const roomActivity = useRoomRowActivity(room)
  const grok = useGrokBotsStore((s) => s.byHost[hostKey])
  return computeRowStatus(row, { activeHost, hosts, connectionStatus, projects, entry, sameServerAs, roomActivity, grok })
}

/** Home 0.43.2 (Z23): an open room's activity, live from its server's
 *  rows (no poll, prd-daemon-activity-and-thread-working-v1 S5); null when
 *  no room is open for the row. */
function useRoomRowActivity(room: Pick<Room, 'activityView' | 'cwd'> | null): RoomRowActivity | null {
  const subscribe = useCallback(
    (onChange: () => void) => (room ? room.activityView.subscribe(onChange) : () => {}),
    [room],
  )
  const read = useCallback(
    () => (room ? roomRowActivity(room.activityView.getState(), room.cwd()) : null),
    [room],
  )
  return useSyncExternalStore(subscribe, read, read)
}

/** An open room's facts for its row, live; null when no room is open. The
 *  snapshot is a string so React gets a stable value between changes. */
export function useRoomRowFacts(room: Pick<Room, 'activityView' | 'cwd'> | null): RoomFacts | null {
  const subscribe = useCallback(
    (onChange: () => void) => (room ? room.activityView.subscribe(onChange) : () => {}),
    [room],
  )
  const read = useCallback(
    () => (room ? JSON.stringify(roomFactsOf(room.activityView.getState(), room.cwd())) : ''),
    [room],
  )
  const key = useSyncExternalStore(subscribe, read, read)
  return useMemo(() => (key ? (JSON.parse(key) as RoomFacts) : null), [key])
}

export type RowStatusInputs = {
  activeHost: ReturnType<typeof useConnectHostStore.getState>['activeHost']
  hosts: ReturnType<typeof useConnectHostStore.getState>['hosts']
  connectionStatus: ReturnType<typeof useConnectHostStore.getState>['connectionStatus']
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  entry: Extract<Parameters<typeof resolveRowStatus>[0], { where: 'other' }>['entry']
  sameServerAs: string | null
  /** An open room's live activity for the row (Z23), or null. */
  roomActivity?: RoomRowActivity | null
  /** Local Grok Bots (0.45.7): what the row's server said about its Grok
   *  Bots (read from the store when absent). */
  grok?: GrokHostState
}

/** The status a row paints, from plain store values (shared by the row's
 *  hook and the Cmd+1–9 shortcut). */
export function computeRowStatus(
  row: HomeRow,
  { activeHost, hosts, connectionStatus, projects, entry, sameServerAs, roomActivity, grok }: RowStatusInputs,
): { status: RowStatus; place: string | null; onConnected: boolean } {
  const parsed = parseHomeAddress(row.address)
  const hostKey = parsed?.host ?? ''
  const connectedKey = activeHomeHostKey(activeHost)
  const onConnected = hostKey === connectedKey
  const place = rowPlace(hostKey, connectedKey, hosts)

  if (!parsed) return { status: { kind: 'not-found', label: 'Not found', people: [] }, place, onConnected }
  // Local Grok Bots (0.45.7): not a workspace — its status comes from the
  // server's Grok Bot list (the server's own offline / sign-in state wins).
  const grokId = grokBotIdFromAddress(row.address)
  if (grokId) {
    const snap = grok ?? useGrokBotsStore.getState().byHost[hostKey]
    if (onConnected) {
      const base: RowStatus | null =
        connectionStatus !== 'connected' ? { kind: 'checking', label: 'Checking…', people: [] } : null
      return { status: grokRowStatus(snap, grokId, base), place, onConnected }
    }
    const isLocalHost = hostKey === LOCAL_HOME_HOST
    const savedHost = isLocalHost ? null : savedHostForKey(hosts, hostKey)
    const base = resolveRowStatus({
      where: 'other',
      row,
      saved: isLocalHost ? !isWebClient() : savedHost !== null,
      hasLogin: isLocalHost ? true : (savedHost?.token.length ?? 0) > 0,
      entry,
      self: isLocalHost ? 'owner' : savedHost?.username || 'owner',
      sameServerAs,
      serverLabel: place ?? hostKey,
      roomActivity: null,
    })
    return { status: grokRowStatus(snap, grokId, base), place, onConnected }
  }
  if (onConnected) {
    if (connectionStatus !== 'connected') {
      return { status: { kind: 'checking', label: 'Checking…', people: [] }, place, onConnected }
    }
    const ws = findWorkspaceForRow(projects, row)
    return {
      status: ws
        ? { kind: 'idle', label: 'Idle', people: [] }
        : { kind: 'not-found', label: 'Not found', people: [] },
      place,
      onConnected,
    }
  }
  const isLocal = hostKey === LOCAL_HOME_HOST
  const saved = isLocal ? null : savedHostForKey(hosts, hostKey)
  return {
    status: resolveRowStatus({
      where: 'other',
      row,
      saved: isLocal ? !isWebClient() : saved !== null,
      hasLogin: isLocal ? true : (saved?.token.length ?? 0) > 0,
      entry,
      self: isLocal ? 'owner' : saved?.username || 'owner',
      sameServerAs,
      serverLabel: place ?? hostKey,
      roomActivity: roomActivity ?? null,
    }),
    place,
    onConnected,
  }
}

/** Would clicking this row open it right now? The row's own click rule
 *  (`OtherHomeRow`'s `canOpen`; a connected-server row always opens), read
 *  from the stores without a render — for the Cmd+1–9 shortcut on Home.
 *
 *  A person or channel row is not a workspace: its click opens the chat
 *  unless its server says it has no chat (`HomeChatHomeRow`). Read through
 *  the workspace rule it was "not found" on the connected server, so ⌘N
 *  skipped every person and channel (0.47.5). */
export function homeRowOpenableNow(row: HomeRow): boolean {
  const chat = homeChatTarget(row)
  if (chat) {
    const status = useHomeChatStore.getState().byHost[chat.hostKey]?.status
    return !(status !== null && status !== undefined && !status.on)
  }
  if (row.kind === 'person' || row.kind === 'channel') return false
  const parsed = parseHomeAddress(row.address)
  const hostKey = parsed?.host ?? ''
  const host = useConnectHostStore.getState()
  const { status, onConnected } = computeRowStatus(row, {
    activeHost: host.activeHost,
    hosts: host.hosts,
    connectionStatus: host.connectionStatus,
    projects: useProjectsStore.getState().projects,
    entry: hostPool.store.getState().entries[hostKey],
    sameServerAs: null,
  })
  if (onConnected && host.connectionStatus === 'connected' && status.kind === 'idle') return true
  if (grokBotIdFromAddress(row.address)) {
    if (isWebClient() && !onConnected) return false
    return status.kind !== 'not-found' && status.kind !== 'no-access' && status.kind !== 'checking'
  }
  if (isWebClient() && !onConnected) return false
  return status.kind !== 'not-found' && status.kind !== 'no-access'
}

/** The "same server as …" note for a row on the connected server (its
 *  status paints as the Agents row, so the note rides beside it). */
export function useConnectedRowNote(row: HomeRow): string | null {
  const parsed = parseHomeAddress(row.address)
  const label = useSameServerAs(parsed?.host ?? '')
  return label ? `Same server as ${label}` : null
}

// ── Polling (every row's server, through the pool) ───────────────────────

/** Every row's server, through the pool (also run by Zen's data host for
 *  the Homes a Garden shows, prd-zen-gardens-v1 G53). */
export function useHomeStatusPoll(home: Home): void {
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const hosts = useConnectHostStore((s) => s.hosts)
  const keys = useMemo(() => homeHostKeys(home).sort(), [home])
  const keysJoined = keys.join('\n')
  // A login landing (or dropping) for one of them re-checks right away.
  const loginsKey = hosts.map((h) => `${h.id}:${h.token.length > 0 ? 1 : 0}`).join('|')

  useEffect(() => {
    if (keys.length === 0) return
    let cancelled = false
    const timers = new Map<string, ReturnType<typeof setTimeout>>()
    const schedule = (key: string, ms: number): void => {
      const prev = timers.get(key)
      if (prev !== undefined) clearTimeout(prev)
      timers.set(key, setTimeout(() => void run(key), ms))
    }
    const run = async (key: string): Promise<void> => {
      if (cancelled) return
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
        schedule(key, HOME_POLL_MS)
        return
      }
      // This computer's daemon does not exist for the web client.
      if (key === LOCAL_HOME_HOST && isWebClient()) return
      // The connected server: readiness and instanceId only — its login,
      // presence and recovery are the window's own (ConnectionGate).
      const entry = await hostPool.check(key, { bootOnly: key === connectedKey })
      if (!cancelled) schedule(key, nextCheckDelayMs(entry))
    }
    for (const key of keys) void run(key)
    const onVisible = (): void => {
      if (document.visibilityState === 'visible') for (const key of keys) void run(key)
    }
    document.addEventListener('visibilitychange', onVisible)
    return () => {
      cancelled = true
      for (const t of timers.values()) clearTimeout(t)
      document.removeEventListener('visibilitychange', onVisible)
    }
    // keysJoined stands in for keys (stable string identity).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [keysJoined, connectedKey, loginsKey])
}

/** Rows on the connected server follow a workspace rename (handle moved:
 *  the stored id finds it) and pick up its current name. */
function useConnectedRowRepair(): void {
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const connectionStatus = useConnectHostStore((s) => s.connectionStatus)
  const projects = useProjectsStore((s) => s.projects)
  useEffect(() => {
    if (connectionStatus !== 'connected' || projects.length === 0) return
    useHomesStore.getState().repairRows((row) => {
      const p = parseHomeAddress(row.address)
      if (!p || p.host !== connectedKey) return null
      const ws = findWorkspaceForRow(projects, row)
      if (!ws) return null
      const handle = workspaceHandle(ws)
      if (!handle) return null
      return { address: homeAddress(handle, connectedKey), workspaceId: ws.id, label: ws.name }
    })
  }, [projects, connectedKey, connectionStatus])
}

/** Mounted by App only while Home is on screen (not under Settings), so
 *  the status loop runs only while someone can see it. Renders nothing. */
export function HomeShellEffects(): null {
  const home = useHomesStore(selectedHome)
  useHomeStatusPoll(home)
  useConnectedRowRepair()
  // Pictures for rows on other servers, from this computer's cache
  // (prd-home-picker-and-remote-avatars-v1 S4).
  useHomeAvatarSync()
  // Entering Home with nothing selected opens the top row, as a click would.
  useSelectTopHomeRowOnEnter()
  useEffect(() => () => useHomeAddPickerStore.getState().setOpen(false), [])
  // Opening the Add Agent picker is an explicit ask: re-check now the
  // selected Home's rows whose picture the cache calls missing.
  const pickerOpen = useHomeAddPickerStore((s) => s.open)
  useEffect(() => {
    if (!pickerOpen) return
    const rows = selectedHome(useHomesStore.getState()).rows
    void homeAvatarSync.recheck(rows.map((r) => r.address), 'user')
  }, [pickerOpen])
  // vs-live P31, prd-zen-gardens-v1 G6: Zen shown (the top-bar toggle,
  // the chord, the app menu) closes Home's Add Agent picker, so it never
  // waits under Zen and comes back when Zen exits.
  const zenShown = useZenShown()
  useEffect(() => {
    if (zenShown) useHomeAddPickerStore.getState().setOpen(false)
  }, [zenShown])
  return null
}
