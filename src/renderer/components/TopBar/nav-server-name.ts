// The server a right-cluster tool acts on, by name, for its tooltip.
//
// Today a tool names a server only while it follows a focused remote Home
// room. The Home | Server bar (switch off by default) always names it: the
// followed room's server in Home, else the window's (Server mode's) server.

import { useConnectHostStore } from '@/stores/connect-host'
import { useHomeServerNav } from '@/stores/nav-mode'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'

/** `roomLabel`: the followed room's server, or null for the window's. */
export function useNavServerName(roomLabel: string | null): string | null {
  const nav = useHomeServerNav()
  const windowLabel = useConnectHostStore((s) => (s.activeHost === 'local' ? LOCAL_SCOPE_LABEL : s.activeHost.label))
  return roomLabel ?? (nav ? windowLabel : null)
}
