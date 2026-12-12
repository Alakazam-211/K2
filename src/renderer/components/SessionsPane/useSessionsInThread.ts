// React hooks for Sessions in the Thread's tab side (the rules are in
// `lib/sessions-in-thread.ts`). They read the room's own project list for
// the workspace's switch and keep its roster attached while the switch is on;
// with it off they return what they were given, unchanged.

import { useCallback, useEffect, useMemo } from 'react'
import { useStore } from 'zustand'
import { createStore } from 'zustand/vanilla'
import { useOptionalRoom, useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { sessionsInThreadOn } from '@/lib/sessions-in-thread-flag'
import {
  NO_HIDDEN,
  hiddenSessionsOf,
  hiddenTerminalsOf,
  storeReorderIndexes,
  stripTabs,
  type HiddenSessions,
} from '@/lib/sessions-in-thread'
import { attachSessionRoster, useSessionRoster } from '@/stores/session-roster'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { Room } from '@/stores/room'
import type { Tab } from '@/stores/tabs-types'
import type { StatusTerminal } from '@/components/TabBar/TabStatus'

/** The workspace a tab bar or column shows, and its switch. */
export interface SessionsWorkspace {
  projectId: string
  path: string
  on: boolean
}

function projectForCwd(projects: readonly ProjectWithWorkspaces[], cwd: string): ProjectWithWorkspaces | undefined {
  return projects.find((p) => p.path === cwd || p.workspaces?.some((w) => w.worktreePath === cwd))
}

/** One string, so the selector's answer is stable between renders. */
function sig(p: ProjectWithWorkspaces | undefined): string {
  return p ? `${p.id}\n${p.path}\n${sessionsInThreadOn(p) ? 1 : 0}` : ''
}

function unsig(s: string): SessionsWorkspace | null {
  if (!s) return null
  const [projectId, path, on] = s.split('\n')
  return { projectId, path, on: on === '1' }
}

/** The room's workspace for `cwd` (null before projects load). */
export function useSessionsWorkspace(cwd: string): SessionsWorkspace | null {
  const s = useRoomProjects((projects) => sig(projectForCwd(projects, cwd)))
  return useMemo(() => unsig(s), [s])
}

/** The sessions whose tabs leave the strip (NO_HIDDEN with the switch off).
 *  Keeps the workspace's roster attached while the switch is on. */
export function useHiddenSessions(room: Pick<Room, 'scope'>, ws: SessionsWorkspace | null): HiddenSessions {
  const on = ws?.on === true
  const projectId = ws?.projectId ?? null
  const path = ws?.path ?? null
  useEffect(() => {
    if (!on || !projectId || path === null) return
    return attachSessionRoster(room.scope, { projectId, path })
  }, [on, room.scope, projectId, path])
  const roster = useSessionRoster(room.scope, on ? projectId : null)
  return useMemo(() => (on ? hiddenSessionsOf(roster.rows) : NO_HIDDEN), [on, roster.rows])
}

/** TabBar: the main strip's tabs without the hidden sessions. Split
 *  columns are left as the person arranged them. */
export function useSessionsStrip(tabs: readonly Tab[], groupIndex: number, cwd: string): readonly Tab[] {
  const room = useRoom()
  const ws = useSessionsWorkspace(cwd)
  const hidden = useHiddenSessions(room, groupIndex === 0 ? ws : null)
  return useMemo(() => (groupIndex === 0 ? stripTabs(tabs, hidden) : tabs), [tabs, hidden, groupIndex])
}

type Reorder = (fromIndex: number, toIndex: number, groupIndex?: number) => void

/** TabBar: a drag in the filtered strip, applied to the same tab in the
 *  store's full list (unchanged when nothing is hidden). */
export function useStripReorder(reorder: Reorder, strip: readonly Tab[]): Reorder {
  const room = useRoom()
  return useCallback(
    (from: number, to: number, groupIndex = 0) => {
      const s = room.tabs.getState()
      const full = groupIndex === 0 ? s.tabs : s.extraGroups[groupIndex - 1]?.tabs
      if (!full || groupIndex !== 0) {
        reorder(from, to, groupIndex)
        return
      }
      const mapped = storeReorderIndexes(full, strip, from, to)
      if (mapped) reorder(mapped[0], mapped[1], groupIndex)
    },
    [room, reorder, strip],
  )
}

const NO_TERMINALS: readonly StatusTerminal[] = []
const NO_PROJECTS = createStore<{ projects: ProjectWithWorkspaces[] }>(() => ({ projects: [] }))
const NO_TABS_STORE = createStore<{ tabs: Tab[] }>(() => ({ tabs: [] }))

/** LiveTabStatus (the pinned Chat tab only): the hidden sessions' terminals,
 *  so the Chat tab's dot sums every session. Empty elsewhere, outside a room
 *  and with the switch off. */
export function useHiddenSessionTerminals(chatProjectId: string | null | undefined): readonly StatusTerminal[] {
  const room = useOptionalRoom()
  const s = useStore(room?.projects ?? NO_PROJECTS, (st) =>
    chatProjectId ? sig(st.projects.find((p) => p.id === chatProjectId)) : '',
  )
  const ws = useMemo(() => unsig(s), [s])
  const hidden = useHiddenSessions(room ?? { scope: NULL_SCOPE }, room ? ws : null)
  const tabs = useStore((room?.tabs ?? NO_TABS_STORE) as typeof NO_TABS_STORE, (st) => st.tabs)
  return useMemo(() => {
    if (hidden === NO_HIDDEN) return NO_TERMINALS
    const out = hiddenTerminalsOf(tabs, hidden)
    return out.length === 0 ? NO_TERMINALS : out
  }, [tabs, hidden])
}

/** Never used for a request: `useHiddenSessions` with a null workspace
 *  attaches nothing. */
const NULL_SCOPE = { id: 'none' } as Room['scope']
