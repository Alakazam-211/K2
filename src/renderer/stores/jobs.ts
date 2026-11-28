import { create, type StoreApi, type UseBoundStore } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { onJobsChanged, type JobsChangedEvent } from '@/stores/session-events'
import {
  jobAction,
  jobErrorText,
  listAllJobs,
  listJobs,
  setAllJobsPaused,
  type Job,
  type JobsList,
} from '@/lib/jobs-api'

/**
 * Jobs store (prd-heartbeat-when-v1 S6; K2 Design's jobs-beside-heartbeats):
 * one server's jobs, for one view — a workspace's (the drawer's Jobs
 * section) or every workspace's (Settings → Logs → Jobs). The daemon owns
 * the jobs; this store holds its last answer, re-reads it on `jobs_changed`
 * (coalesced by the daemon) and flips a switch at once, putting it back if
 * the daemon refuses (optimistic). A pinned room on another server gets no
 * app-bus events in v1, so it re-reads on a timer instead: every 5 s while a
 * run is going, else every 30 s (K2 Design answer 1).
 */

/** What the store lists: one workspace (its id) or `*` for every one. */
export type JobsQuery = string

export const ALL_WORKSPACES: JobsQuery = '*'
/** The every-workspace view also reads each job's newest runs (Settings →
 *  Recent runs), in the same one request. */
export const ALL_WORKSPACES_RUNS = 20

/** Poll fallback, per K2 Design answer 1. */
export const POLL_RUNNING_MS = 5_000
export const POLL_IDLE_MS = 30_000
/** A burst of events coalesces into one read. */
const EVENT_DEBOUNCE_MS = 250

export interface JobsState {
  list: JobsList | null
  /** The query `list` answers, or null before the first read. */
  loadedFor: JobsQuery | null
  loading: boolean
  error: string | null
  /** A refused or failed change, by job id (shown inline on the row). */
  notes: Record<string, string>
  /** Jobs with a change in flight. */
  busy: Record<string, true>
  allBusy: boolean
  allNote: string | null

  refresh: (query: JobsQuery) => Promise<void>
  clear: () => void
  setEnabled: (job: Job, on: boolean) => Promise<void>
  runNow: (job: Job) => Promise<void>
  stop: (job: Job) => Promise<void>
  remove: (job: Job) => Promise<boolean>
  setAllPaused: (paused: boolean) => Promise<void>
  /** Start following `query` (events or the poll). Returns the stop. */
  follow: (query: JobsQuery, workspacePath?: string | null) => () => void
}

export type JobsStore = UseBoundStore<StoreApi<JobsState>>

/** Does the event concern the store's view? Both empty = every workspace. */
export function jobsEventMatches(e: JobsChangedEvent, query: JobsQuery, workspacePath?: string | null): boolean {
  if (query === ALL_WORKSPACES) return true
  if (!e.projectId && !e.workspacePath) return true
  if (e.projectId && e.projectId === query) return true
  return !!workspacePath && e.workspacePath === workspacePath
}

export function anyJobRunning(list: JobsList | null): boolean {
  return !!list && !list.paused && list.jobs.some((j) => j.running !== null || j.lastRun?.outcome === 'running')
}

export function createJobsStore(scope: ServerScope): JobsStore {
  let seq = 0
  const store: JobsStore = create<JobsState>((set, get) => {
    const note = (job: Job, text: string | null): void =>
      set((s) => {
        const notes = { ...s.notes }
        if (text) notes[job.id] = text
        else delete notes[job.id]
        return { notes }
      })
    const setBusy = (job: Job, on: boolean): void =>
      set((s) => {
        const busy = { ...s.busy }
        if (on) busy[job.id] = true
        else delete busy[job.id]
        return { busy }
      })
    const patch = (id: string, fn: (j: Job) => Job): void =>
      set((s) => (s.list ? { list: { ...s.list, jobs: s.list.jobs.map((j) => (j.id === id ? fn(j) : j)) } } : {}))
    const reread = (): void => {
      const q = get().loadedFor
      if (q) void get().refresh(q)
    }
    const act = async (job: Job, what: () => Promise<unknown>, failWords: string): Promise<boolean> => {
      if (get().busy[job.id]) return false
      setBusy(job, true)
      note(job, null)
      try {
        await what()
        return true
      } catch (err) {
        const why = jobErrorText(err)
        note(job, why || failWords)
        return false
      } finally {
        setBusy(job, false)
        reread()
      }
    }
    return {
      list: null,
      loadedFor: null,
      loading: false,
      error: null,
      notes: {},
      busy: {},
      allBusy: false,
      allNote: null,

      refresh: async (query) => {
        const mine = ++seq
        set((s) => ({ loading: true, ...(s.loadedFor !== query ? { list: null, error: null, notes: {} } : {}) }))
        try {
          const list = query === ALL_WORKSPACES ? await listAllJobs(scope, ALL_WORKSPACES_RUNS) : await listJobs(scope, query)
          if (mine !== seq) return
          set({ list, loadedFor: query, loading: false, error: null })
        } catch (err) {
          if (mine !== seq) return
          // A failed re-read keeps the rows on screen; the first read shows
          // the error.
          set((s) => ({ loading: false, loadedFor: query, error: jobErrorText(err) || 'couldn’t read the jobs', list: s.loadedFor === query ? s.list : null }))
        }
      },

      clear: () => {
        seq++
        set({ list: null, loadedFor: null, loading: false, error: null, notes: {}, busy: {}, allNote: null })
      },

      setEnabled: async (job, on) => {
        // Optimistic: the switch moves now; a refusal puts it back.
        patch(job.id, (j) => ({ ...j, enabled: on }))
        const ok = await act(job, () => jobAction(scope, on ? 'enable' : 'disable', job), on ? 'Couldn’t turn it on' : 'Couldn’t pause it')
        if (!ok) patch(job.id, (j) => ({ ...j, enabled: !on }))
      },

      runNow: async (job) => {
        await act(job, () => jobAction(scope, 'run', job), 'Couldn’t start it')
      },

      stop: async (job) => {
        await act(job, () => jobAction(scope, 'kill', job), 'Couldn’t stop it')
      },

      remove: async (job) => {
        const ok = await act(job, () => jobAction(scope, 'remove', job), 'Couldn’t remove it')
        if (ok) set((s) => (s.list ? { list: { ...s.list, jobs: s.list.jobs.filter((j) => j.id !== job.id) } } : {}))
        return ok
      },

      setAllPaused: async (paused) => {
        if (get().allBusy) return
        const before = get().list
        set((s) => ({ allBusy: true, allNote: null, list: s.list ? { ...s.list, paused } : s.list }))
        try {
          await setAllJobsPaused(scope, paused)
        } catch (err) {
          set({ allNote: jobErrorText(err) || (paused ? 'Couldn’t pause every job' : 'Couldn’t resume every job') })
          if (before) set((s) => (s.list ? { list: { ...s.list, paused: before.paused } } : {}))
        } finally {
          set({ allBusy: false })
          reread()
        }
      },

      follow: (query, workspacePath) => {
        let timer: ReturnType<typeof setTimeout> | null = null
        let poll: ReturnType<typeof setTimeout> | null = null
        let stopped = false
        const kick = (): void => {
          if (timer !== null) clearTimeout(timer)
          timer = setTimeout(() => {
            timer = null
            if (!stopped && get().loadedFor === query) void get().refresh(query)
          }, EVENT_DEBOUNCE_MS)
        }
        const off = onJobsChanged(scope, (e) => {
          if (jobsEventMatches(e, query, workspacePath)) kick()
        })
        // The window's server pushes `jobs_changed` on its app socket; a
        // pinned room's server doesn't in v1, so poll it.
        const pollNeeded = !scope.isPrimary
        const arm = (): void => {
          if (!pollNeeded || stopped) return
          poll = setTimeout(
            () => {
              poll = null
              if (stopped) return
              void get()
                .refresh(query)
                .finally(arm)
            },
            anyJobRunning(get().list) ? POLL_RUNNING_MS : POLL_IDLE_MS,
          )
        }
        arm()
        return () => {
          stopped = true
          off()
          if (timer !== null) clearTimeout(timer)
          if (poll !== null) clearTimeout(poll)
        }
      },
    }
  })
  return store
}

const _stores = new Map<string, JobsStore>()

/** The jobs store for `scope` and a view (`drawer` or `settings`). Each
 *  view keeps its own list; the same pair always gets the same store. */
export function jobsStoreFor(scope: ServerScope, view: 'drawer' | 'settings'): JobsStore {
  const key = `${scope.id}|${view}`
  let s = _stores.get(key)
  if (!s) {
    s = createJobsStore(scope)
    _stores.set(key, s)
  }
  return s
}

/** Tests: forget every cached store. */
export function resetJobsStoresForTests(): void {
  _stores.clear()
}
