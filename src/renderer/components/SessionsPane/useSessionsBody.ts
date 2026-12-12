// TerminalArea's main column: which tab body is shown (`sessionsBodyOf`) and
// the swap the shown sidecar's header reads ("Back to Primary"). The choice
// is this computer's, per workspace (`sessions-in-thread-prefs`); it is a
// view choice only and never changes which session is the primary.

import { useEffect, useMemo } from 'react'
import type { Room } from '@/stores/room'
import type { Tab } from '@/stores/tabs-types'
import { sessionsBodyOf, sessionOfHiddenTab } from '@/lib/sessions-in-thread'
import { setSessionsViewing, useSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { useSessionRoster } from '@/stores/session-roster'
import { useHiddenSessions, useSessionsWorkspace } from '@/components/SessionsPane/useSessionsInThread'
import type { SessionsSwap } from '@/components/SessionsPane/sessionsSwap'

export function useSessionsBody(
  room: Pick<Room, 'scope'>,
  groupIndex: number,
  cwd: string,
  tabs: readonly Tab[],
  activeTabId: string | null,
): { bodyTabId: string | null; swappedTabId: string | null; swap: SessionsSwap | null } {
  const ws = useSessionsWorkspace(cwd)
  const main = groupIndex === 0 ? ws : null
  const hidden = useHiddenSessions(room, main)
  const projectId = main?.on ? main.projectId : null
  const viewing = useSessionsViewing(room.scope, projectId)
  const roster = useSessionRoster(room.scope, projectId)

  const body = useMemo(
    () => sessionsBodyOf({ tabs, activeTabId, hidden, viewing: projectId ? viewing : null }),
    [tabs, activeTabId, hidden, viewing, projectId],
  )

  // The session shown has ended (the server no longer lists it): back to
  // Primary, so it doesn't come back by surprise.
  useEffect(() => {
    if (!projectId || !viewing || !roster.loaded) return
    if (roster.rows.some((r) => r.agentName === viewing)) return
    setSessionsViewing(room.scope, projectId, null)
  }, [room.scope, projectId, viewing, roster])

  const swappedTab = body.swappedTabId ? tabs.find((t) => t.id === body.swappedTabId) : undefined
  const swappedAgent = swappedTab ? sessionOfHiddenTab(swappedTab, hidden)?.agentName ?? null : null
  const name = swappedAgent ? roster.rows.find((r) => r.agentName === swappedAgent)?.handle ?? swappedTab?.title ?? '' : ''
  const swap = useMemo<SessionsSwap | null>(
    () =>
      projectId && body.swappedTabId
        ? { back: () => setSessionsViewing(room.scope, projectId, null), name, projectId }
        : null,
    [room.scope, projectId, body.swappedTabId, name],
  )
  return { bodyTabId: body.bodyTabId, swappedTabId: body.swappedTabId, swap }
}
