// Files drawer: the visible tree as one flat list of rows.
//
// The tree used to render itself folder by folder, and while searching each
// folder walked its whole loaded subtree again on every render. Now the
// search matches are worked out once per listing change (searchMatchDirs)
// and the rows once per change (flattenTree), so the list can draw only the
// rows on screen (./TreeRows).

import type { FileEntry } from './treeView'

export type FlatRow =
  | { t: 'entry'; key: string; entry: FileEntry; depth: number }
  /** "Loading..." under a folder (root: the workspace) with nothing to show yet. */
  | { t: 'loading'; key: string; depth: number; root: boolean }
  /** The name box for a new file or folder in `parent`. */
  | { t: 'new'; key: string; parent: string; depth: number; isDirectory: boolean }
  /** "Empty" (or "No matches" while searching) under an open folder. */
  | { t: 'empty'; key: string; depth: number; root: boolean; search: boolean }

/**
 * Folders whose loaded subtree holds a name matching `query` (only folders
 * already in the cache count; hidden entries don't when they're hidden).
 * One pass over the cache, each folder once.
 */
export function searchMatchDirs(
  cache: Map<string, FileEntry[]>,
  query: string,
  showHiddenFiles: boolean,
): Set<string> {
  const q = query.toLowerCase()
  const seen = new Map<string, boolean>()
  const has = (dir: string): boolean => {
    const known = seen.get(dir)
    if (known !== undefined) return known
    seen.set(dir, false)
    let hit = false
    for (const e of cache.get(dir) ?? []) {
      if (!showHiddenFiles && e.name.startsWith('.')) continue
      if (e.name.toLowerCase().includes(q) || (e.isDirectory && has(e.path))) {
        hit = true
        break
      }
    }
    seen.set(dir, hit)
    return hit
  }
  const out = new Set<string>()
  for (const dir of cache.keys()) if (has(dir)) out.add(dir)
  return out
}

/** A folder's visible children: hidden files, then the search filter. */
export function filterTreeEntries(
  list: FileEntry[] | undefined,
  searchQuery: string,
  matchDirs: Set<string> | null,
  expandedDirs: Set<string>,
  showHiddenFiles: boolean,
): FileEntry[] | null {
  if (!list) return null
  if (!showHiddenFiles) list = list.filter((e) => !e.name.startsWith('.'))
  if (!searchQuery || !matchDirs) return list
  const q = searchQuery.toLowerCase()
  return list.filter((e) => {
    if (e.name.toLowerCase().includes(q)) return true
    if (!e.isDirectory) return false
    return expandedDirs.has(e.path) || matchDirs.has(e.path)
  })
}

export interface FlattenInput {
  rootPath: string
  cache: Map<string, FileEntry[]>
  expandedDirs: Set<string>
  loadingDirs: Set<string>
  errorDirs: Map<string, string>
  searchQuery: string
  /** searchMatchDirs for the query, or null when not searching. */
  matchDirs: Set<string> | null
  showHiddenFiles: boolean
  newEntry: { parentPath: string; isDirectory: boolean } | null
}

/** The rows the tree shows, top to bottom (the same rows it always drew). */
export function flattenTree(a: FlattenInput): FlatRow[] {
  const out: FlatRow[] = []
  const kids = (dir: string): FileEntry[] | null =>
    filterTreeEntries(a.cache.get(dir), a.searchQuery, a.matchDirs, a.expandedDirs, a.showHiddenFiles)
  const walk = (list: FileEntry[], depth: number): void => {
    for (const entry of list) {
      out.push({ t: 'entry', key: entry.path, entry, depth })
      if (entry.isDirectory && a.expandedDirs.has(entry.path)) folder(entry.path, depth + 1)
    }
  }
  // An open folder's rows; `depth` is its children's.
  const folder = (dir: string, depth: number): void => {
    const list = kids(dir)
    const loading = a.loadingDirs.has(dir)
    const showNew = a.newEntry?.parentPath === dir
    // Loading shows only with nothing to paint yet: never a row above
    // existing children (that was the bounce).
    if (loading && !list) out.push({ t: 'loading', key: `loading:${dir}`, depth, root: false })
    if (showNew) out.push({ t: 'new', key: `new:${dir}`, parent: dir, depth, isDirectory: a.newEntry!.isDirectory })
    if (list) walk(list, depth)
    // Per-folder load errors show in the panel's floating box, not inline.
    if (list && list.length === 0 && !loading && !a.errorDirs.has(dir) && !showNew) {
      out.push({ t: 'empty', key: `empty:${dir}`, depth, root: false, search: !!a.searchQuery })
    }
  }

  const root = a.rootPath
  const list = kids(root)
  if (a.loadingDirs.has(root) && !list) out.push({ t: 'loading', key: `loading:${root}`, depth: 0, root: true })
  if (a.newEntry?.parentPath === root) {
    out.push({ t: 'new', key: `new:${root}`, parent: root, depth: 0, isDirectory: a.newEntry.isDirectory })
  }
  if (list) walk(list, 0)
  if (list && list.length === 0 && !a.newEntry && !a.loadingDirs.has(root) && !a.errorDirs.has(root)) {
    out.push({ t: 'empty', key: `empty:${root}`, depth: 0, root: true, search: !!a.searchQuery })
  }
  return out
}
