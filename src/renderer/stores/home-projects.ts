// Projects added to Home from other servers (prd-home-cross-server-
// projects-tickets-v1 §5.2, D2; slices H2 and H4).
//
// The person's own list: which projects on their other servers show under
// "Added" in Home → Projects, and in what order. It is canonical per person
// (not per device, not per server): it syncs through Homes sync on the home
// server as `project` items (0349, `lib/homes-sync`), like Home rows. This
// device keeps its working copy in localStorage `k2.homeProjects.v1` (shared
// by every window) and renders from it, so an offline home server never
// blocks the list.
//
// An item is an address and a label only: `<group id>::<hostKey>` here
// (`<group id>::<serverId>` on the wire) and the project's name when it was
// added (an offline fallback; the live name comes from its server). Never a
// token. Removing one only deletes this item: the project on its server is
// untouched. Which project is open is per-window view state, not here.

import { create } from 'zustand'
import { parseAddedProjectAddress } from '@/lib/added-project-address'

export const HOME_PROJECTS_STORAGE_KEY = 'k2.homeProjects.v1'

export interface AddedProject {
  /** `<group id>::<hostKey>` (local form). */
  address: string
  /** The project's name when it was added. */
  label: string
}

interface HomeProjectsDoc {
  version: 1
  projects: AddedProject[]
}

export { addedProjectAddress, parseAddedProjectAddress, projectServerFits } from '@/lib/added-project-address'

function storage(): Pick<Storage, 'getItem' | 'setItem'> | null {
  try {
    return globalThis.localStorage ?? null
  } catch {
    return null
  }
}

function valid(p: unknown): p is AddedProject {
  if (!p || typeof p !== 'object') return false
  const o = p as Record<string, unknown>
  return typeof o.address === 'string' && parseAddedProjectAddress(o.address) !== null && typeof o.label === 'string'
}

/** Parse a stored doc; an unreadable one is an empty list (see
 *  `readHomeProjectsDoc` for telling the two apart). */
export function parseHomeProjects(raw: string | null): AddedProject[] {
  return readHomeProjectsDoc(raw).projects
}

/** A stored doc read: `ok` is false when one is there and can't be read
 *  (bad JSON, another version), so sync leaves the person's synced list
 *  alone instead of deleting it everywhere. No doc at all is ok (empty). */
export function readHomeProjectsDoc(raw: string | null): { ok: boolean; projects: AddedProject[] } {
  if (raw === null) return { ok: true, projects: [] }
  try {
    const v = JSON.parse(raw) as Partial<HomeProjectsDoc>
    if (v?.version !== 1 || !Array.isArray(v.projects)) return { ok: false, projects: [] }
    const seen = new Set<string>()
    const out: AddedProject[] = []
    for (const p of v.projects) {
      if (!valid(p) || seen.has(p.address)) continue
      seen.add(p.address)
      out.push({ address: p.address, label: p.label })
    }
    return { ok: true, projects: out }
  } catch {
    return { ok: false, projects: [] }
  }
}

function read(): { ok: boolean; projects: AddedProject[] } {
  try {
    return readHomeProjectsDoc(storage()?.getItem(HOME_PROJECTS_STORAGE_KEY) ?? null)
  } catch {
    return { ok: false, projects: [] }
  }
}

function write(projects: AddedProject[]): void {
  try {
    storage()?.setItem(HOME_PROJECTS_STORAGE_KEY, JSON.stringify({ version: 1, projects } satisfies HomeProjectsDoc))
  } catch (err) {
    console.warn('[home-projects] write failed:', err)
  }
}

export interface HomeProjectsState {
  projects: AddedProject[]
  /** False while this device's stored list is there but unreadable: sync
   *  then leaves the synced list alone (never tombstones it). A local edit
   *  writes a fresh list and makes it true. */
  storageOk: boolean
  /** Add at the end of the list (an address already there is skipped).
   *  Returns the addresses added. */
  add(list: readonly AddedProject[]): string[]
  /** "Remove from Home": only this item goes. */
  remove(address: string): boolean
  /** Move one up (-1) or down (+1). False at an end or when it's gone. */
  move(address: string, delta: -1 | 1): boolean
  /** Put the list in this order (`addresses` must be exactly the list). */
  reorder(addresses: readonly string[]): boolean
  /** The project's server calls it something else now: keep that name as
   *  the saved label (it syncs on the next Homes push). False when it's
   *  gone or already that. */
  relabel(address: string, label: string): boolean
  /** Homes sync wrote the person's list (never re-queued as an edit). */
  applySynced(list: readonly AddedProject[]): void
}

export const useHomeProjectsStore = create<HomeProjectsState>((set, get) => {
  const commit = (projects: AddedProject[]): void => {
    write(projects)
    set({ projects, storageOk: true })
  }
  const first = read()
  return {
    projects: first.projects,
    storageOk: first.ok,
    add(list) {
      const cur = get().projects
      const have = new Set(cur.map((p) => p.address))
      const added: AddedProject[] = []
      for (const p of list) {
        if (!valid(p) || have.has(p.address)) continue
        have.add(p.address)
        added.push({ address: p.address, label: p.label.trim() || p.address })
      }
      if (added.length > 0) commit([...cur, ...added])
      return added.map((p) => p.address)
    },
    remove(address) {
      const cur = get().projects
      if (!cur.some((p) => p.address === address)) return false
      commit(cur.filter((p) => p.address !== address))
      return true
    },
    move(address, delta) {
      const cur = get().projects
      const at = cur.findIndex((p) => p.address === address)
      const to = at + delta
      if (at < 0 || to < 0 || to >= cur.length) return false
      const next = [...cur]
      const [p] = next.splice(at, 1)
      next.splice(to, 0, p)
      commit(next)
      return true
    },
    reorder(addresses) {
      const cur = get().projects
      if (addresses.length !== cur.length) return false
      const by = new Map(cur.map((p) => [p.address, p]))
      const next: AddedProject[] = []
      for (const a of addresses) {
        const p = by.get(a)
        if (!p) return false
        by.delete(a)
        next.push(p)
      }
      commit(next)
      return true
    },
    relabel(address, label) {
      const name = label.trim()
      const cur = get().projects
      const at = cur.findIndex((p) => p.address === address)
      if (at < 0 || !name || cur[at].label === name) return false
      const next = [...cur]
      next[at] = { address, label: name }
      commit(next)
      return true
    },
    applySynced(list) {
      const next = list.filter(valid).map((p) => ({ address: p.address, label: p.label }))
      if (JSON.stringify(next) === JSON.stringify(get().projects)) return
      commit(next)
    },
  }
})

// Other windows: the shared list changed.
if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  window.addEventListener('storage', (e) => {
    if (e.key !== HOME_PROJECTS_STORAGE_KEY) return
    const doc = readHomeProjectsDoc(e.newValue)
    const cur = useHomeProjectsStore.getState()
    if (doc.ok !== cur.storageOk || JSON.stringify(doc.projects) !== JSON.stringify(cur.projects)) {
      useHomeProjectsStore.setState({ projects: doc.projects, storageOk: doc.ok })
    }
  })
}
