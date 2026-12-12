// The header's Sessions slot (right group, last): the Sessions button while
// the Chat tab's pane is minimized or has no room. Primary's header names its
// workspace; a sidecar's draws it only while the Chat tab shows it (the swap).

import { useOptionalRoom } from '@/components/Room/RoomContext'
import { useSessionsSwap } from './sessionsSwap'
import { SessionsButton } from './SessionsButton'
import { dockKey, useSessionsDockStore } from '@/stores/sessions-dock'

/** A pure render until the dock asks for the button: one boolean read, no
 *  effects, refs or listeners in the header (the button mounts only then). */
export function SessionsHeaderSlot({ floating, projectId }: { floating: boolean; projectId?: string | null }): React.JSX.Element | null {
  const room = useOptionalRoom()
  const swap = useSessionsSwap()
  const pid = projectId ?? swap?.projectId ?? null
  const key = room && pid ? dockKey(room.scope.id, pid) : null
  const wanted = useSessionsDockStore((s) => (key ? s.byKey[key]?.mode === 'icon' : false))
  if (!key || !wanted) return null
  return <SessionsButton floating={floating} dock={key} />
}
