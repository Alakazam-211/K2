// What the Chat tab's Sessions dock is showing, per server and workspace, so
// the session headers (Primary's lives outside the tab tree, in the pinned
// chat's retainer) can draw the Sessions button when the pane isn't floating,
// and the button can open the dock's tray. Window state only.

import { create } from 'zustand'

export interface DockEntry {
  /** The pane floats, or the header's Sessions button stands in for it. */
  mode: 'pane' | 'icon'
  count: number
  needsYou: number
  trayOpen: boolean
}

interface DockState {
  byKey: Record<string, DockEntry>
}

export const useSessionsDockStore = create<DockState>(() => ({ byKey: {} }))

export function dockKey(scopeId: string, projectId: string): string {
  return `${scopeId}|${projectId}`
}

/** Publish (or, with null, withdraw) the dock's state. Keeps the tray's
 *  open flag; a pane closes it. */
export function setDockEntry(key: string, next: Omit<DockEntry, 'trayOpen'> | null): void {
  useSessionsDockStore.setState((s) => {
    const cur = s.byKey[key]
    if (!next) {
      if (!cur) return s
      const { [key]: _gone, ...rest } = s.byKey
      return { byKey: rest }
    }
    const trayOpen = next.mode === 'icon' && (cur?.trayOpen ?? false)
    if (cur && cur.mode === next.mode && cur.count === next.count && cur.needsYou === next.needsYou && cur.trayOpen === trayOpen) return s
    return { byKey: { ...s.byKey, [key]: { ...next, trayOpen } } }
  })
}

export function setTrayOpen(key: string, open: boolean): void {
  useSessionsDockStore.setState((s) => {
    const cur = s.byKey[key]
    if (!cur || cur.trayOpen === open) return s
    return { byKey: { ...s.byKey, [key]: { ...cur, trayOpen: open } } }
  })
}

// The button each header draws, so the tray drops from the one on screen.
const anchors = new Map<string, Set<HTMLElement>>()

export function registerDockAnchor(key: string, el: HTMLElement): () => void {
  let set = anchors.get(key)
  if (!set) anchors.set(key, (set = new Set()))
  set.add(el)
  return () => {
    set.delete(el)
    if (set.size === 0) anchors.delete(key)
  }
}

/** The button on screen (a hidden header's measures 0 wide). */
export function dockAnchor(key: string): HTMLElement | null {
  for (const el of anchors.get(key) ?? []) if (el.getBoundingClientRect().width > 0) return el
  return null
}
