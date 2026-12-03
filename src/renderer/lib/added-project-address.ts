// The address of a project added to Home (prd-home-cross-server-projects-
// tickets-v1 §5.2): `<group id>::<host key>` here, `<group id>::<server id>`
// on the wire. Pure, so Homes sync's engine and the store share one parser.

import { canonicalHostKey } from '@/lib/host-key'
import { isServerId } from '@/lib/server-ids'

/** `<group id>::<hostKey>` for a project on a server. */
export function addedProjectAddress(groupId: string, hostKey: string): string {
  return `${groupId}::${hostKey}`
}

/** Is the server half of a project address one this app can use: a
 *  server id, or a spelling `canonicalHostKey` parses (never a URL with a
 *  login, a path or a query)? */
export function projectServerFits(server: string): boolean {
  if (isServerId(server)) return true
  try {
    canonicalHostKey(server)
    return true
  } catch {
    return false
  }
}

/** The group id and host key of an added project's address, or null when
 *  either half isn't one (such an item is dropped, never parsed later). */
export function parseAddedProjectAddress(address: string): { groupId: string; hostKey: string } | null {
  const at = address.indexOf('::')
  if (at <= 0 || at + 2 >= address.length) return null
  const hostKey = address.slice(at + 2)
  if (!projectServerFits(hostKey)) return null
  return { groupId: address.slice(0, at), hostKey }
}
