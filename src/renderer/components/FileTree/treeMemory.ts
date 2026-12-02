// What the Files drawer remembers per room for this session: the open
// folders and the listings it has loaded. Switching drawer tabs or rooms
// used to forget both, so coming back closed every folder and listed them
// all again.
//
// In memory only, for the last few rooms (a server and a root path each).
// While a room's drawer is closed, its server's file changes under that root
// are noted, so coming back refreshes just those folders (or everything, if
// too much changed) and asks for nothing when nothing changed.

import type { ServerScope } from '@/kessel/server-scope'
import { onFsChanged } from '@/stores/session-events'
import type { FileEntry } from './treeView'

const MAX_ROOMS = 8
/** More changes than this while away: refresh every kept folder instead. */
const MAX_MISSED = 2000

export interface KeptTree {
  cache: Map<string, FileEntry[]>
  expanded: Set<string>
  /** Folders opened only for the search (closed again when it clears). */
  searchAuto: Set<string>
  env?: FileEntry[]
  ai?: FileEntry[]
}

interface Entry extends KeptTree {
  holders: number
  missed: Set<string>
  overflow: boolean
  stop: (() => void) | null
}

// Map order is the recency order: oldest first.
const rooms = new Map<string, Entry>()

export function treeMemoryKey(hostKey: string, rootPath: string): string {
  return `${hostKey}\u0000${rootPath}`
}

/** The room's kept tree, if any (and marks it recently used). */
export function keptTree(key: string): KeptTree | undefined {
  const e = rooms.get(key)
  if (e) {
    rooms.delete(key)
    rooms.set(key, e)
  }
  return e
}

/** The room's entry, made if new, moved to most recent, the oldest dropped. */
function touch(key: string): Entry {
  let e = rooms.get(key)
  if (e) rooms.delete(key)
  else e = { cache: new Map(), expanded: new Set(), searchAuto: new Set(), holders: 0, missed: new Set(), overflow: false, stop: null }
  rooms.set(key, e)
  // Forget the least recently used rooms nobody is showing.
  for (const [k, old] of rooms) {
    if (rooms.size <= MAX_ROOMS) break
    if (old.holders > 0 || k === key) continue
    old.stop?.()
    rooms.delete(k)
  }
  return e
}

/** Remember part of a room's tree. */
export function keepTree(key: string, part: Partial<KeptTree>): void {
  Object.assign(touch(key), part)
}

/** A drawer shows this room: stop noting changes; returns what changed meanwhile. */
export function holdTree(key: string): { missed: string[]; overflow: boolean } {
  const e = touch(key)
  e.holders++
  e.stop?.()
  e.stop = null
  const out = { missed: Array.from(e.missed), overflow: e.overflow }
  e.missed.clear()
  e.overflow = false
  return out
}

/** The drawer closed: note this room's file changes until it shows again. */
export function releaseTree(key: string, scope: ServerScope, rootPath: string): void {
  const e = rooms.get(key)
  if (!e) return
  e.holders = Math.max(0, e.holders - 1)
  if (e.holders > 0 || e.stop) return
  const under = rootPath.endsWith('/') ? rootPath : `${rootPath}/`
  e.stop = onFsChanged(scope, (ev) => {
    if (e.overflow) return
    for (const p of ev.paths ?? []) {
      if (p !== rootPath && !p.startsWith(under)) continue
      e.missed.add(p)
      if (e.missed.size > MAX_MISSED) {
        e.missed.clear()
        e.overflow = true
        return
      }
    }
  })
}

/** Forget every room (tests). */
export function forgetFileTrees(): void {
  for (const e of rooms.values()) e.stop?.()
  rooms.clear()
}
