/**
 * K5's first launch after the switch from K2 (handover PRD §8; checklist
 * C8): the saved server list from K5's import record.
 *
 * The record's servers come from K2's proven bundle header: each one's id
 * and the exact origin its sign-in was handed over for. A sign-in stays in
 * the keychain under that id, and this entry's address IS that origin, so
 * the sign-in only ever goes there (M4). Labels and usernames came from
 * K2's own saved list when K5 could read it (display and the sign-in name
 * only).
 *
 * - No aliases (v2.2): an entry for `label.k2.dev` is never treated as
 *   `label.k5.dev`.
 * - `serverId` joins entries for display only ({@link displayGroups}); it
 *   never moves, copies or shares a sign-in, and only ids from secure
 *   hosts' full `/boot-status` views ever reach the record.
 * - An entry already saved under the same id is left as it is.
 */
import type { ConnectHost } from '../stores/connect-host'

/** One server in K5's import record (`servers.list`). */
export interface ImportedServer {
  hostId: string
  label: string
  origin: string
  serverId?: string
  signedIn: boolean
  hasPassword: boolean
  username?: string
}

/** `https://host:443` → its parts; `null` for anything that isn't a plain origin. */
export function parseOrigin(origin: string): { hostname: string; port: number; secure: boolean } | null {
  const m = /^(https?):\/\/(\[[0-9a-fA-F:.]+\]|[^/?#@\s:[\]]+):(\d{1,5})$/.exec(origin)
  if (!m) return null
  const port = Number(m[3])
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null
  const host = m[2].startsWith('[') ? m[2].slice(1, -1) : m[2]
  return { hostname: host, port, secure: m[1] === 'https' }
}

/** The entries to add: one per imported server whose id isn't saved yet. */
export function hostsFromImport(servers: ImportedServer[], existing: Pick<ConnectHost, 'id'>[]): ConnectHost[] {
  const have = new Set(existing.map((h) => h.id))
  const out: ConnectHost[] = []
  for (const s of servers) {
    if (!s.hostId || have.has(s.hostId)) continue
    const o = parseOrigin(s.origin)
    if (!o) continue
    have.add(s.hostId)
    out.push({
      id: s.hostId,
      label: s.label || o.hostname,
      hostname: o.hostname,
      ...(s.username ? { username: s.username } : {}),
      port: o.port,
      secure: o.secure,
      // Never in storage: the keychain holds the sign-in under this id.
      token: '',
      remember: s.hasPassword,
      lastConnectedAt: null,
    })
  }
  return out
}

/** Host ids that show as one server (equal `serverId`), for display only. */
export function displayGroups(servers: Pick<ImportedServer, 'hostId' | 'serverId'>[]): string[][] {
  const byId = new Map<string, string[]>()
  const out: string[][] = []
  for (const s of servers) {
    if (!s.serverId) {
      out.push([s.hostId])
      continue
    }
    const g = byId.get(s.serverId)
    if (g) g.push(s.hostId)
    else {
      const ng = [s.hostId]
      byId.set(s.serverId, ng)
      out.push(ng)
    }
  }
  return out
}
