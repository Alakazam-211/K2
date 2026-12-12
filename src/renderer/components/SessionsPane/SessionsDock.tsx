// The Chat tab's Sessions layer (Sessions in the Thread): an absolute layer
// over the main column's body, only for column 0, only with the workspace's
// switch on and the Chat tab active. It holds the floating Sessions pane in
// the free margin right of the Thread's message column, which never moves
// for it: 12px under the header's button row, 12px from the right edge, as
// tall as its rows, stopping 12px above the message box.
//
// The layer itself never takes a click; only the pane does.

import { useCallback, useEffect, useRef, useState } from 'react'
import { useRoom } from '@/components/Room/RoomContext'
import { useSessionsWorkspace, type SessionsWorkspace } from './useSessionsInThread'
import { useSessionsModel } from './useSessionsModel'
import { useSessionsActions } from './useSessionsActions'
import { useDockMeasure } from './useDockMeasure'
import { SessionsPaneView } from './SessionsPane'
import { clearEndedSessions, refreshSessionRoster } from '@/stores/session-roster'
import { setSessionsPaneMinimized, useSessionsPaneMinimized, useSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { PANE_GAP, PANE_MAX_W } from '@/lib/sessions-dock-layout'

export function SessionsDock({
  cwd,
  chatActive,
  bodyTabId,
}: {
  cwd: string
  /** The Chat tab is the main column's active tab. */
  chatActive: boolean
  bodyTabId: string | null
}): React.JSX.Element | null {
  const ws = useSessionsWorkspace(cwd)
  // With the switch off nothing below runs: no roster, no activity reads.
  if (!ws?.on || !chatActive) return null
  return <SessionsDockLive ws={ws} bodyTabId={bodyTabId} />
}

function SessionsDockLive({ ws, bodyTabId }: { ws: SessionsWorkspace; bodyTabId: string | null }): React.JSX.Element | null {
  const room = useRoom()
  const on = true
  const projectId = ws.projectId
  const model = useSessionsModel(room, ws, on)
  const viewing = useSessionsViewing(room.scope, projectId)
  const minimized = useSessionsPaneMinimized(room.scope, projectId)
  const [menuFor, setMenuFor] = useState<string | null>(null)
  const actions = useSessionsActions(room, ws, setMenuFor)
  const hostRef = useRef<HTMLDivElement>(null)
  const showPane = on && !minimized
  const m = useDockMeasure(hostRef, bodyTabId, showPane)

  // The pane opened: a fresh list. It closed: forget the ended rows.
  useEffect(() => {
    if (!showPane || !projectId) return
    void refreshSessionRoster(room.scope, projectId)
    return () => clearEndedSessions(room.scope, projectId)
  }, [showPane, room.scope, projectId])

  const minimize = useCallback(() => {
    if (projectId) setSessionsPaneMinimized(room.scope, projectId, true)
  }, [room.scope, projectId])

  const shownAgent = viewing ?? model.primary?.agentName ?? null
  const top = (m?.headerBottom ?? 44) + PANE_GAP
  // It stops 12px above the message box; an empty Thread centres its box
  // mid-column, so there the pane may reach the column's foot instead.
  const floor = m ? (m.boxTop !== null && m.boxTop > m.height / 2 ? m.boxTop : m.height) : 0
  const maxHeight = m ? Math.max(120, floor - PANE_GAP - top) : undefined
  return (
    <div ref={hostRef} className="pointer-events-none absolute inset-0" style={{ zIndex: 5 }} data-sessions-dock="">
      {showPane ? (
        <aside
          aria-label="Sessions"
          data-sessions-pane=""
          data-material="frost"
          data-k2-chamfer="surface"
          className="pointer-events-auto"
          style={{ top, right: PANE_GAP, width: PANE_MAX_W, maxHeight }}
        >
          <SessionsPaneView
            model={model}
            shownAgent={shownAgent}
            workspaceName={ws.path.split('/').filter(Boolean).pop() ?? 'this workspace'}
            menuFor={menuFor}
            onPick={actions.pick}
            onMenu={(item) => void actions.menu(item)}
            onNew={() => void actions.newSession()}
            onMinimize={minimize}
          />
        </aside>
      ) : null}
    </div>
  )
}
