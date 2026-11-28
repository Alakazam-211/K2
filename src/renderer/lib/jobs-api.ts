// `k2 job` from the app (prd-heartbeat-when-v1 S6, K2 Design's
// jobs-beside-heartbeats): the daemon's `/cli/jobs/*` routes, typed. The
// daemon owns every job, its schedule words (`scheduleText`) and who may
// change it (`canManage`, `canPauseAll`); this file only asks and types the
// answers. Reads go to any server that lists `jobs-ui-v1`; writes are POSTs
// with a JSON body (the routes 405 a GET).

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'

/** The capability a server lists in `/boot-status` when it has all of this. */
export const JOBS_UI_FEATURE = 'jobs-ui-v1' as const

export type JobOutcome =
  | 'running'
  | 'ok'
  | 'failed'
  | 'timeout'
  | 'killed'
  | 'interrupted'
  | 'spawn_failed'
  | 'skipped_overlap'
  | 'skipped_busy'
  | 'skipped_missed'

export interface JobRun {
  id: string
  startedAt: string
  endedAt: string | null
  outcome: JobOutcome | string
  /** schedule | catchup | manual */
  trigger: string
  exitCode: number | null
  bytes: number
  /** An actor stamp: `owner`, `connect:<user>`, `agent:<ws>/<sid>`, `daemon`. */
  startedBy: string
  /** Who ran `job kill` (killed runs), else null. */
  stoppedBy?: string | null
  /** The schedule slot a skipped row stands for (RFC 3339), else null. */
  slotAt?: string | null
  /** Why a `spawn_failed` run didn't start, else null. */
  startError?: string | null
  hasLog: boolean
}

export interface JobGrant {
  secret: string
  /** env | file */
  delivery: string
  envName?: string | null
  fileName?: string | null
}

export interface Job {
  id: string
  name: string
  workspaceId: string
  /** The workspace as people name it. */
  workspace: string
  // Raw: "every 15m" or "cron 0 18 * * 1" (tooltips, the sheet's facts).
  schedule: string
  /** The daemon's words: "Every 15m", "Weekdays 9 AM", or the raw cron. */
  scheduleText?: string
  /** The argv as one redacted line. */
  command: string
  argv: string[]
  cwd: string
  timeoutSecs: number
  enabled: boolean
  createdBy: string
  createdAt: string
  updatedBy: string
  updatedAt: string
  /** The live run's id, or null. */
  running: string | null
  /** The next slot (RFC 3339); null when off or every job is paused. */
  next: string | null
  lastRun: JobRun | null
  /** Show, and list with `runs=N`. */
  runs?: JobRun[]
  /** Show only. */
  grants?: JobGrant[]
  /** A wake-when heartbeat's check job only; plain jobs never carry it. */
  wakes?: { heartbeat: string; workspace: string }
}

export interface JobsList {
  jobs: Job[]
  paused: boolean
  pausedBy: string | null
  pausedAt: string | null
  canManage: boolean
  canPauseAll: boolean
}

export interface JobShow {
  job: Job
  canManage: boolean
  canPauseAll: boolean
}

export interface JobLog {
  job: string
  run: JobRun
  log: string
  /** This reply is only the tail of the log. */
  truncated: boolean
  /** The job wrote more than 1 MiB: only the first 1 MB was kept. */
  capped?: boolean
}

/** A reply the page can't read is an error, never an empty list. */
function listShape(raw: unknown): JobsList {
  const r = raw as Partial<JobsList> | null
  if (!r || typeof r !== 'object' || !Array.isArray(r.jobs)) throw new Error('the server sent a jobs list it couldn’t read')
  return {
    jobs: r.jobs,
    paused: r.paused === true,
    pausedBy: r.pausedBy ?? null,
    pausedAt: r.pausedAt ?? null,
    canManage: r.canManage === true,
    canPauseAll: r.canPauseAll === true,
  }
}

/** One workspace's jobs (its id or folder). */
export async function listJobs(scope: ServerScope, workspace: string): Promise<JobsList> {
  return listShape(await daemonCliGet<unknown>(scope, 'jobs/list', { workspace }))
}

/** Every workspace's jobs; with `runs` (1–20) each carries its newest runs. */
export async function listAllJobs(scope: ServerScope, runs?: number): Promise<JobsList> {
  return listShape(await daemonCliGet<unknown>(scope, 'jobs/list', runs ? { all: 1, runs } : { all: 1 }))
}

/** One job with its last `runs` runs (the sheet asks for 20) and grants. */
export async function showJob(scope: ServerScope, workspace: string, name: string, runs = 20): Promise<JobShow> {
  const raw = await daemonCliGet<JobShow>(scope, 'jobs/show', { workspace, name, runs })
  if (!raw || typeof raw !== 'object' || !raw.job) throw new Error('the server sent a job it couldn’t read')
  return { job: raw.job, canManage: raw.canManage === true, canPauseAll: raw.canPauseAll === true }
}

/** A run's redacted log. */
export async function jobLog(scope: ServerScope, workspace: string, name: string, run: string): Promise<JobLog> {
  return daemonCliGet<JobLog>(scope, 'jobs/logs', { workspace, name, run })
}

export type JobAction = 'run' | 'kill' | 'enable' | 'disable' | 'remove'

/** run / kill / enable / disable / remove one job. */
export async function jobAction<T = unknown>(scope: ServerScope, action: JobAction, job: Pick<Job, 'workspaceId' | 'name'>): Promise<T> {
  return daemonCliPost<T>(scope, `jobs/${action}`, { workspace: job.workspaceId, name: job.name })
}

/** Pause or resume every job on the server (owners and admins). */
export async function setAllJobsPaused(scope: ServerScope, paused: boolean): Promise<void> {
  await daemonCliPost(scope, paused ? 'jobs/pause' : 'jobs/resume', { all: true })
}

/** The server's own reason for a refused change, or ''. */
export function jobErrorText(err: unknown): string {
  const raw = err instanceof Error ? err.message : typeof err === 'string' ? err : ''
  return raw.trim().replace(/[.\s]+$/, '')
}
