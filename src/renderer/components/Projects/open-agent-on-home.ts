// "Open in Chats" on an agent row of a project opened from Home (H5): the
// agent's room on Home, on ITS server, never switching the window.
//
//   - On the window's own server: Home's own room selects that agent (as a
//     Home row on this server does).
//   - On another server: its pinned room in Home's main area
//     (`homeRooms.open`), the window's server untouched. A server too old
//     for rooms, or with "Open other servers' agents in Home" off, says why
//     in a toast instead: it never falls back to switching the window.
//
// A file link in another server's chat (a project's, a ticket's) opens the
// same way: in that agent's room on its own server (`remoteFileRoom`), never
// in the window's room, whose files are another server's.

import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore } from '@/stores/connect-host'
import { useToastStore } from '@/stores/toast'
import { homeRooms } from '@/stores/home-rooms'
import { hostPool } from '@/lib/host-pool-instance'
import { homeRoomVerdict } from '@/lib/home-room-floor'
import { remoteRoomsPreviewEnabled } from '@/lib/remote-rooms-preview'
import { homeAddress, homeHostKey, savedHostForKey, workspaceHandle } from '@/lib/home-address'
import { openHomeRow } from '@/lib/home-open'
import type { HomeRow } from '@/stores/homes'
import type { Room } from '@/stores/room'
import type { ProjectGroupMemberInfo } from './projects-api'
import { memberDisplayName } from './ProjectAgentsSection'

/** The Home row for a project member on `hostKey`, or null when it has no
 *  handle to address. */
export function memberHomeRow(m: ProjectGroupMemberInfo, hostKey: string): HomeRow | null {
  const handle = workspaceHandle({ name: m.name ?? m.agentName ?? '' })
  if (!handle) return null
  return { address: homeAddress(handle, hostKey), workspaceId: m.workspaceId, label: memberDisplayName(m) }
}

export type OpenAgentResult = 'selected' | 'room' | 'refused' | 'not-found'

/** Why `row` can't get a room on Home on `hostKey` (a toast says so), or
 *  null when it can. Never switches the window. */
function roomRefused(row: HomeRow, hostKey: string, serverLabel: string): boolean {
  const verdict = homeRoomVerdict(hostPool.entry(hostKey)?.boot ?? null)
  if (remoteRoomsPreviewEnabled() && verdict !== 'switch') return false
  useToastStore
    .getState()
    .addToast(
      verdict === 'switch'
        ? `Update ${serverLabel} to open its agents on Home.`
        : `Turn on "Open other servers' agents in Home" to open ${row.label} here.`,
      'warning',
    )
  return true
}

export function openAgentOnHome(m: ProjectGroupMemberInfo, hostKey: string, serverLabel: string): OpenAgentResult {
  const row = memberHomeRow(m, hostKey)
  if (!row) return 'not-found'
  const windowKey = homeHostKey(useConnectHostStore.getState().activeHost)
  if (hostKey === windowKey) {
    usePageViewStore.getState().setPage('home')
    const r = openHomeRow(row)
    return r === 'selected' ? 'selected' : 'not-found'
  }
  if (roomRefused(row, hostKey, serverLabel)) return 'refused'
  usePageViewStore.getState().setPage('home')
  void homeRooms.open(row, hostKey)
  return 'room'
}

/** A saved server's name for the words, else its host key. */
function serverLabelFor(hostKey: string): string {
  const saved = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)
  return saved ? saved.label || saved.hostname : hostKey
}

type FileRoom = Pick<Room, 'scope' | 'tabs' | 'isPrimary'>

/** The room a file link in another server's chat opens in: that agent's
 *  room on Home, on its own server (Home shows it). Null when it can't be
 *  had (a toast says why); the window's own room is never the fallback. */
export async function remoteFileRoom(
  agent: { name: string | null | undefined; workspaceId: string; label?: string },
  hostKey: string,
): Promise<FileRoom | null> {
  const handle = workspaceHandle({ name: agent.name ?? '' })
  if (!handle) return null
  const row: HomeRow = { address: homeAddress(handle, hostKey), workspaceId: agent.workspaceId, label: agent.label ?? agent.name ?? handle }
  if (roomRefused(row, hostKey, serverLabelFor(hostKey))) return null
  usePageViewStore.getState().setPage('home')
  const entry = await homeRooms.open(row, hostKey)
  return entry.room
}
