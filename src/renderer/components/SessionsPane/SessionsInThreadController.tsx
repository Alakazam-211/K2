// Sessions in the Thread, the main column's quiet half (renders nothing):
//
//   - while the workspace's switch is on, a hidden session's tab that becomes
//     active (a click in a split column's menu, a key, a notification, a focus
//     request, or the switch turning on under it) lands on the Chat tab
//     showing that session;
//   - a flip of the switch (this window's or another client's) says what
//     moved, with a link to the setting. Opening another workspace is not a
//     flip.

import { useEffect, useRef } from 'react'
import { useRoom } from '@/components/Room/RoomContext'
import { installHiddenTabRedirect, type HiddenSessions } from '@/lib/sessions-in-thread'
import { setSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { useToastStore } from '@/stores/toast'
import { useHiddenSessions, useSessionsWorkspace } from '@/components/SessionsPane/useSessionsInThread'
import { openSessionsInThreadSetting } from '@/components/SessionsPane/open-sessions-setting'

export const SESSIONS_ON_TOAST = "Agent sessions now list in the Chat tab's Sessions pane"
export const SESSIONS_OFF_TOAST = 'Agent sessions are back as tabs'

export function SessionsInThreadController({ cwd }: { cwd: string }): null {
  const room = useRoom()
  const ws = useSessionsWorkspace(cwd)
  const hidden = useHiddenSessions(room, ws)
  const hiddenRef = useRef<HiddenSessions>(hidden)
  hiddenRef.current = hidden
  const checkRef = useRef<(() => void) | null>(null)

  const projectId = ws?.projectId ?? null
  const on = ws?.on === true
  useEffect(() => {
    if (!on || !projectId) return
    const r = installHiddenTabRedirect(room.tabs, {
      hidden: () => hiddenRef.current,
      onView: (agentName) => setSessionsViewing(room.scope, projectId, agentName),
    })
    checkRef.current = r.check
    r.check()
    return () => {
      checkRef.current = null
      r.dispose()
    }
  }, [room, projectId, on])

  // The roster changed (a session started, or the first answer arrived)
  // while a now-hidden tab is the active one.
  useEffect(() => {
    checkRef.current?.()
  }, [hidden])

  const last = useRef<{ projectId: string | null; on: boolean | null }>({ projectId, on: ws ? on : null })
  useEffect(() => {
    const prev = last.current
    last.current = { projectId, on: ws ? on : null }
    if (!ws || !projectId || prev.projectId !== projectId || prev.on === null || prev.on === on) return
    useToastStore
      .getState()
      .addToast(
        on ? SESSIONS_ON_TOAST : SESSIONS_OFF_TOAST,
        'info',
        8000,
        room.scope.isPrimary ? { label: 'Settings', onClick: () => openSessionsInThreadSetting(projectId) } : undefined,
      )
  }, [room, ws, projectId, on])

  return null
}
