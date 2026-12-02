// Files drawer: listing helpers and the per-row view store.
//
// Rows used to get the whole cache, expanded set and selection as props, so
// every file batch, click or expand re-rendered every row. Now FileTree
// writes its view state into a small store after each render and each
// memoised row selects only its own slice: a change in one folder repaints
// that folder's rows, not the rest of the tree. Which rows exist (the
// visible tree, flattened) is worked out once per change in ./flatTree.

import { createContext, useContext, type RefObject } from 'react'
import { createStore, type StoreApi } from 'zustand/vanilla'
import { useStore } from 'zustand'
import { useShallow } from 'zustand/react/shallow'

export interface FileEntry {
  name: string
  path: string
  isDirectory: boolean
  size: number
  modifiedAt: number
}

/** Dirs before files, then locale-aware name order (Finder-ish). */
export function sortEntriesFoldersFirst(entries: FileEntry[]): FileEntry[] {
  // Copy via slice (not spread) so a non-iterable never throws the opaque
  // "Spread syntax requires ...iterable[Symbol.iterator]" WebKit/Bun error
  // in the Files panel. Callers should pass normalizeFsReadDir output.
  return entries.slice().sort((a, b) => {
    if (a.isDirectory !== b.isDirectory) return a.isDirectory ? -1 : 1
    return a.name.localeCompare(b.name, undefined, { sensitivity: 'base' })
  })
}

/** Same row as far as the tree paints it (size and mtime are not shown). */
function sameRow(a: FileEntry, b: FileEntry): boolean {
  return a.path === b.path && a.name === b.name && a.isDirectory === b.isDirectory
}

/**
 * A refreshed listing against the cached one. Returns `old` itself when no
 * row changed, so state is not set; otherwise the new list, keeping the old
 * entry objects for unchanged rows so their memoised rows skip.
 */
export function mergeListing(old: FileEntry[] | undefined, next: FileEntry[]): FileEntry[] {
  if (!old) return next
  if (old.length === next.length && old.every((e, i) => sameRow(e, next[i]))) return old
  const byPath = new Map(old.map((e) => [e.path, e]))
  return next.map((e) => {
    const prev = byPath.get(e.path)
    return prev && sameRow(prev, e) ? prev : e
  })
}

/** The cache with `dir`'s listing merged in, or `cache` itself when unchanged. */
export function withListing(
  cache: Map<string, FileEntry[]>,
  dir: string,
  entries: FileEntry[],
): Map<string, FileEntry[]> {
  const old = cache.get(dir)
  const merged = mergeListing(old, entries)
  return merged === old ? cache : new Map(cache).set(dir, merged)
}

/** Collect all visible paths in tree order for shift-click range selection. */
export function collectVisiblePaths(
  rootPath: string,
  cache: Map<string, FileEntry[]>,
  expandedDirs: Set<string>,
): string[] {
  const result: string[] = []
  const walk = (dirPath: string): void => {
    for (const entry of cache.get(dirPath) ?? []) {
      result.push(entry.path)
      if (entry.isDirectory && expandedDirs.has(entry.path)) walk(entry.path)
    }
  }
  walk(rootPath)
  return result
}

/** What rows read. FileTree writes a fresh one after every render. */
export interface TreeView {
  expandedDirs: Set<string>
  cutPaths: Set<string>
  dropTarget: string | null
  renamingPath: string | null
  panelClientWidth: number
  measureName: (text: string) => number
}

export interface TreeActions {
  onToggleDir: (path: string) => void
  onItemClick: (entry: FileEntry, e: React.MouseEvent) => void
  onContextMenu: (e: React.MouseEvent, entry: FileEntry) => void
  onDragOutStart: (entry: FileEntry, e: React.MouseEvent) => void
  onRenameConfirm: (oldPath: string, newName: string) => void
  onRenameCancel: () => void
  onNewEntryConfirm: (parentPath: string, name: string, isDirectory: boolean) => void
  onNewEntryCancel: () => void
}

interface TreeContextValue {
  view: StoreApi<TreeView>
  /** Stable: each call goes to FileTree's latest handler. */
  actions: TreeActions
}

export const TreeContext = createContext<TreeContextValue | null>(null)

export function createTreeContext(initial: TreeView, latest: RefObject<TreeActions>): TreeContextValue {
  const call = <K extends keyof TreeActions>(k: K) =>
    ((...args: unknown[]) => (latest.current[k] as (...a: unknown[]) => void)(...args)) as TreeActions[K]
  return {
    view: createStore<TreeView>(() => initial),
    actions: {
      onToggleDir: call('onToggleDir'),
      onItemClick: call('onItemClick'),
      onContextMenu: call('onContextMenu'),
      onDragOutStart: call('onDragOutStart'),
      onRenameConfirm: call('onRenameConfirm'),
      onRenameCancel: call('onRenameCancel'),
      onNewEntryConfirm: call('onNewEntryConfirm'),
      onNewEntryCancel: call('onNewEntryCancel'),
    },
  }
}

/** One row's slice of the view. Re-renders only when this slice changes. */
export function useTreeRow(path: string) {
  const ctx = useContext(TreeContext)
  if (!ctx) throw new Error('useTreeRow: no TreeContext above this row')
  const row = useStore(
    ctx.view,
    useShallow((v: TreeView) => ({
      isExpanded: v.expandedDirs.has(path),
      isDropTarget: v.dropTarget === path,
      isRenaming: v.renamingPath === path,
      isCut: v.cutPaths.has(path),
      panelClientWidth: v.panelClientWidth,
      measureName: v.measureName,
    })),
  )
  return { ...row, actions: ctx.actions }
}

/** The tree's stable handlers, for the list around the rows. */
export function useTreeActions(): TreeActions {
  const ctx = useContext(TreeContext)
  if (!ctx) throw new Error('useTreeActions: no TreeContext above the list')
  return ctx.actions
}
