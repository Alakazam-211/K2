// The servers the Profile page links to, one "Your profile on <server>"
// row each: this computer's own (on the desktop), then the saved servers
// in the server picker's order. Saved servers come from this computer's
// address book (the connect-host store).
//
// A saved server whose id or host key is `local` is left out: it would
// read as this computer's own server (its row key, its owner key), and it
// can't be told apart from it here.

import type { ActiveHost, ConnectHost } from '@/stores/connect-host'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { openableHosts } from '@/lib/voice-chat-only'
import { LOCAL_HOME_HOST, homeHostKey } from '@/lib/host-key'

/** A saved entry that would pass for this computer's own server. */
function looksLocal(h: ConnectHost): boolean {
  return h.id === LOCAL_HOME_HOST || homeHostKey(h) === LOCAL_HOME_HOST
}

export interface ProfileServerRow {
  /** `local`, or the saved host's id. */
  key: string
  name: string
  /** The window's own server: its profile opens here. */
  own: boolean
}

export function profileServerRows(
  hosts: readonly ConnectHost[],
  activeHost: ActiveHost,
  webClient: boolean,
): ProfileServerRow[] {
  const rows: ProfileServerRow[] = []
  if (!webClient) rows.push({ key: 'local', name: LOCAL_SCOPE_LABEL, own: activeHost === 'local' })
  const saved = openableHosts(hosts.filter((h) => !looksLocal(h))).sort(
    (a, b) =>
      a.label.localeCompare(b.label, undefined, { sensitivity: 'base', numeric: true }) ||
      a.hostname.localeCompare(b.hostname, undefined, { sensitivity: 'base', numeric: true }),
  )
  for (const h of saved) rows.push({ key: h.id, name: h.label, own: activeHost !== 'local' && activeHost.id === h.id })
  return rows
}
