// Home → Projects across servers (H4/H5): each server's projects and chat
// counts, read with THAT server's own sign-in, for the Added rows, the Add
// picker and an added project opened from Home. The engine takes its
// requests as deps (`home-projects-live-instance.ts` wires the real ones),
// so the tests drive it without a daemon.
//
// Per server: the check first (`prepare`: reach, sign-in, role; a server
// saved with only its key is never asked), then `project-group/list` and
// `thread/unread` under one deadline. A server that doesn't answer keeps
// its last list (its rows keep their names, dimmed); one that says sign in
// or no access shows that word. A newer read of the same server wins (a
// generation per server). Which added project is open is this window's
// view state (`selected`), never synced.

import { createStore, type StoreApi } from 'zustand/vanilla'
import type { ProjectGroup } from '@/components/Projects/projects-api'
import type { ProjectCounts, ProjectServerRead } from '@/lib/home-projects-view'
import { HOME_TICKETS_CONCURRENCY, HOME_TICKETS_DEADLINE_MS, classifyTicketsError, runLimited, withDeadline } from '@/lib/home-tickets'
import type { HomeServerPrep } from './home-tickets-instance'

/** Why Home Projects won't read a server (no request was made). */
export interface ProjectServerPrep {
  state: HomeServerPrep['state'] | 'not-saved'
  detail: string
}

export interface HomeProjectsLiveState {
  servers: Record<string, ProjectServerRead>
  /** The added project open in this window (its address), or null. */
  selected: string | null
}

export interface HomeProjectsLiveDeps {
  label(hostKey: string): string
  /** Null = go ahead and read; else why not (no request was made). */
  prepare(hostKey: string): Promise<ProjectServerPrep | null>
  fetchGroups(hostKey: string, signal: AbortSignal): Promise<ProjectGroup[]>
  /** Per project id; null when that server has no read state. */
  fetchCounts(hostKey: string, signal: AbortSignal): Promise<Record<string, ProjectCounts> | null>
  now(): number
  deadlineMs?: number
}

export interface HomeProjectsLive {
  store: StoreApi<HomeProjectsLiveState>
  /** Read these servers again (at most six at a time). */
  refresh(hostKeys: readonly string[]): Promise<void>
  select(address: string | null): void
}

export function createHomeProjectsLive(deps: HomeProjectsLiveDeps): HomeProjectsLive {
  const store = createStore<HomeProjectsLiveState>(() => ({ servers: {}, selected: null }))
  const gen = new Map<string, number>()
  const deadline = deps.deadlineMs ?? HOME_TICKETS_DEADLINE_MS

  const put = (hostKey: string, g: number, patch: Partial<ProjectServerRead>): void => {
    if (gen.get(hostKey) !== g) return
    store.setState((s) => {
      const prev = s.servers[hostKey]
      const base: ProjectServerRead = prev ?? {
        hostKey,
        label: deps.label(hostKey),
        state: 'checking',
        detail: null,
        groups: null,
        counts: {},
        fetchedAt: null,
      }
      return { servers: { ...s.servers, [hostKey]: { ...base, label: deps.label(hostKey), ...patch } } }
    })
  }

  const readOne = async (hostKey: string): Promise<void> => {
    const g = (gen.get(hostKey) ?? 0) + 1
    gen.set(hostKey, g)
    if (!store.getState().servers[hostKey]) put(hostKey, g, { state: 'checking' })
    const prep = await deps.prepare(hostKey)
    if (prep) {
      // Only a server that didn't answer keeps its last list; signed out,
      // no access or removed shows nothing from it.
      const keep = prep.state === 'offline' || prep.state === 'checking'
      put(hostKey, g, {
        state: prep.state,
        detail: prep.detail,
        ...(keep ? {} : { groups: null, counts: {} }),
      })
      return
    }
    try {
      const { groups, counts } = await withDeadline(deadline, 'project-group/list', async (signal) => {
        const groups = await deps.fetchGroups(hostKey, signal)
        // The counts are extra: a server that lists but can't count still lists.
        let counts: Record<string, ProjectCounts> | null = null
        try {
          counts = await deps.fetchCounts(hostKey, signal)
        } catch (err) {
          console.warn(`[home-projects] counts on ${hostKey} failed:`, err)
        }
        return { groups, counts }
      })
      put(hostKey, g, { state: 'live', detail: null, groups, counts: counts ?? {}, fetchedAt: deps.now() })
    } catch (err) {
      const { state, detail } = classifyTicketsError(err)
      const kept: ProjectServerRead['state'] = state === 'same-as' ? 'offline' : state
      const keep = kept === 'offline'
      put(hostKey, g, { state: kept, detail, ...(keep ? {} : { groups: null, counts: {} }) })
    }
  }

  return {
    store,
    async refresh(hostKeys) {
      const unique = [...new Set(hostKeys)]
      await runLimited(unique, HOME_TICKETS_CONCURRENCY, readOne)
    },
    select(address) {
      if (store.getState().selected === address) return
      store.setState({ selected: address })
    },
  }
}
