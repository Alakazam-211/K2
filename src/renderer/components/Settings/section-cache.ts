// The last data a Settings section loaded, for this window and server. A
// section revisited paints it at once and refreshes behind it, so only the
// first visit shows its loading card. When the window switches to another
// server it is all dropped; nothing here outlives the window.

import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

const cache = new Map<string, unknown>()
/** The server the entries belong to. */
let cacheHost: string | null = null

/** The map for the window's server: a server switch since the last use clears it. */
function forHost(): Map<string, unknown> {
  const host = activeHostKey(useConnectHostStore.getState().activeHost)
  if (host !== cacheHost) {
    cache.clear()
    cacheHost = host
  }
  return cache
}

/** `part`: the section id, or `<section>.<what>` for a section with several reads. */
export function readSectionCache<T>(part: string): T | undefined {
  return forHost().get(part) as T | undefined
}

export function writeSectionCache<T>(part: string, value: T): void {
  forHost().set(part, value)
}

export function hasSectionCache(part: string): boolean {
  return forHost().has(part)
}

export function clearSectionCache(): void {
  cache.clear()
  cacheHost = null
}
