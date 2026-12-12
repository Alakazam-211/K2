// React: the Sessions pane's rows for one workspace in this room (roster +
// activity + unread, `lib/sessions-model.ts`). Keeps the roster attached to
// the socket while `enabled`; never mounted while the workspace's "Sessions in
// the Thread" switch is off.

import { useEffect, useMemo, useState } from 'react'
import { useStore } from 'zustand'
import type { Room } from '@/stores/room'
import { attachSessionRoster, useSessionRoster } from '@/stores/session-roster'
import { useUnreadStore, unreadKey, type UnreadEntry } from '@/stores/unread'
import { buildSessionsModel, type SessionsModel } from '@/lib/sessions-model'

/** Ages ("Idle 12m") move on with the clock, once a minute. */
const TICK_MS = 60_000

export function useSessionsModel(
  room: Pick<Room, 'scope' | 'activityView'>,
  ws: { projectId: string; path: string } | null,
  enabled: boolean,
): SessionsModel {
  const projectId = ws?.projectId ?? null
  const path = ws?.path ?? null
  useEffect(() => {
    if (!enabled || !projectId || path === null) return
    return attachSessionRoster(room.scope, { projectId, path })
  }, [enabled, room.scope, projectId, path])

  const roster = useSessionRoster(room.scope, enabled ? projectId : null)
  const rows = useStore(room.activityView, (s) => s.rows)
  const unseenDone = useStore(room.activityView, (s) => s.unseenDone)
  // Unread is the window's own server's only (a Home room on another server
  // shows no dots, as everywhere else).
  const onWindowServer = room.scope.isWindowHost()
  const byKey = useUnreadStore((s) => s.byKey)

  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!enabled) return
    const t = setInterval(() => setNow(Date.now()), TICK_MS)
    return () => clearInterval(t)
  }, [enabled])

  return useMemo(
    () =>
      buildSessionsModel({
        rows: roster.rows,
        ended: roster.ended,
        sidecars: roster.sidecars,
        activity: { rows, unseenDone },
        unread: (cid): UnreadEntry | null => (onWindowServer ? byKey[unreadKey('thread', cid)] ?? null : null),
        nowMs: now,
      }),
    [roster, rows, unseenDone, onWindowServer, byKey, now],
  )
}
