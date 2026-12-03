// The window's own server, pinned for the profile pages: the window's scope
// as it is when the server list is built, which never follows the window to
// another server.
//
// The window's scope (`primaryScope`) finds its server and login again on
// every request, so a sync that started on A would send its later writes to
// B, with B's login, if the window switched to B in between. The pinned scope
// keeps A: once the window is on another connection, every request on it is
// refused (an error named `HostSwitchedError`, as the request layer's own)
// before any server or login is looked up, and it never reaches B. Its
// `connectionKey` is the window's live one, so a caller (and the request
// layer's own guard) can see the switch too.

import type { ServerScope } from '@/kessel/server-scope'

/** A request on the pinned scope after the window left its server. Named
 *  like the request layer's error, so callers that match it by name (most
 *  do: tests mock the request layer) treat both alike. */
export class WindowSwitchedError extends Error {
  constructor(startedKey: string, currentKey: string) {
    super(`host switched (${startedKey} → ${currentKey}): not sent`)
    this.name = 'HostSwitchedError'
  }
}

/** The request layer's or the pin's host-switched error. */
export function isHostSwitched(e: unknown): boolean {
  return e instanceof Error && e.name === 'HostSwitchedError'
}

let last: { base: ServerScope; key: string; scope: ServerScope } | null = null

/** `base` (the window's scope) pinned to the connection it is on now. The
 *  same object comes back while that connection lasts, so a page's readers
 *  don't read again each time the list is rebuilt. */
export function pinWindowScope(base: ServerScope): ServerScope {
  const key = base.connectionKey
  if (last && last.base === base && last.key === key) return last.scope
  const scope = makePin(base, key)
  last = { base, key, scope }
  return scope
}

function makePin(base: ServerScope, startedKey: string): ServerScope {
  const hostKey = base.hostKey
  const isRemote = base.isRemote
  const label = base.label
  const moved = (): boolean => base.connectionKey !== startedKey
  const check = (): void => {
    if (moved()) throw new WindowSwitchedError(startedKey, base.connectionKey)
  }
  return {
    id: base.id,
    isPrimary: false,
    hostKey,
    get connectionKey(): string {
      return base.connectionKey
    },
    isRemote,
    label,
    connectHost: () => (moved() ? null : base.connectHost()),
    isWindowHost: () => !moved() && base.isWindowHost(),
    async creds() {
      check()
      const creds = await base.creds()
      check()
      return creds
    },
    async httpBase() {
      check()
      const url = await base.httpBase()
      check()
      return url
    },
    async wsBase() {
      check()
      const url = await base.wsBase()
      check()
      return url
    },
    serverSupports: (feature) => !moved() && base.serverSupports(feature),
  }
}

/** Tests: forget the pin. */
export function __resetWindowPinForTests(): void {
  last = null
}
