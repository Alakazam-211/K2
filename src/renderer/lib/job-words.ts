// The words for jobs (K2 Design, jobs-beside-heartbeats §2–§3): a job row's
// status line, a run's outcome word, its trigger and who did it. One place,
// so the drawer, the sheet and Settings → Logs → Jobs read the same. Times are
// 12-hour like the rest of the app ("3:45 PM"); spans are compact ("2m").
// The schedule words are the daemon's (`scheduleText`), never made here.

import { PRODUCT_NAME } from '@/lib/brand'
import { calendarLabel, clockLabel } from '@/lib/heartbeat-wait'
import type { Job, JobRun } from '@/lib/jobs-api'

/** How a line reads at a glance. `run` = the braille spinner. */
export type JobTone = 'ok' | 'fail' | 'muted' | 'run' | 'plain'
/** The status glyph beside a line (tick, triangle, dashed ring). */
export type JobGlyph = 'ok' | 'fail' | 'muted' | null

export interface JobStatus {
  tone: JobTone
  glyph: JobGlyph
  /** The words in the line's tone. */
  lead: string
  /** Muted words after " · " (the next run), or ''. */
  rest: string
}

function parse(iso: string | null | undefined): number | null {
  if (!iso) return null
  const t = Date.parse(iso)
  return Number.isNaN(t) ? null : t
}

/** "4s", "1m 12s", "10m", "2h 5m". At least 1s. */
export function durationLabel(ms: number): string {
  const secs = Math.max(1, Math.round(ms / 1000))
  if (secs < 60) return `${secs}s`
  const mins = Math.floor(secs / 60)
  if (mins < 60) {
    const s = secs % 60
    return s ? `${mins}m ${s}s` : `${mins}m`
  }
  const h = Math.floor(mins / 60)
  const m = mins % 60
  return m ? `${h}h ${m}m` : `${h}h`
}

/** A compact age: "30s", "2m", "1h", "3d". */
export function agoLabel(t: number, now: number): string {
  const secs = Math.max(1, Math.round((now - t) / 1000))
  if (secs < 60) return `${secs}s`
  const mins = Math.floor(secs / 60)
  if (mins < 60) return `${mins}m`
  const hours = Math.floor(mins / 60)
  if (hours < 24) return `${hours}h`
  return `${Math.floor(hours / 24)}d`
}

/** A time limit in the job's own words: 600 → "10m", 21600 → "6h". */
export function limitLabel(secs: number): string {
  if (secs % 3600 === 0) return `${secs / 3600}h`
  if (secs % 60 === 0) return `${secs / 60}m`
  return `${secs}s`
}

function sameDay(a: number, b: number): boolean {
  const x = new Date(a)
  const y = new Date(b)
  return x.getFullYear() === y.getFullYear() && x.getMonth() === y.getMonth() && x.getDate() === y.getDate()
}

/** A time inside a line ("Next …", "Skipped …", "paused … at …"): "3:45 PM"
 *  today; ahead, "tomorrow 9:00 AM" / "Mon 6:00 PM" / "Nov 2 9:40 AM"; on
 *  an earlier day, "Nov 26, 5:59 PM" (a weekday alone would read as the
 *  coming one). */
export function whenLabel(t: number, now: number): string {
  if (sameDay(t, now)) return clockLabel(t)
  if (t < now) return dateTimeLabel(t)
  return calendarLabel(t, now).replace(/^Tomorrow /, 'tomorrow ')
}

/** "Nov 2, 9:40 AM" (the sheet's Added by / Last changed, older runs). */
export function dateTimeLabel(t: number): string {
  const d = new Date(t)
  const month = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][d.getMonth()]
  return `${month} ${d.getDate()}, ${clockLabel(t)}`
}

/** A run's time in a list: "3:29 PM" today, else "Nov 24, 6:00 PM". */
export function runTimeLabel(iso: string | null | undefined, now: number): string {
  const t = parse(iso)
  if (t === null) return '–'
  return sameDay(t, now) ? clockLabel(t) : dateTimeLabel(t)
}

/** An actor stamp in people's words: `owner` → "Owner", `connect:sam` →
 *  "sam", `agent:…` → "the agent", `daemon` / `system:…` → the product. */
export function whoLabel(stamp: string | null | undefined): string {
  const s = (stamp ?? '').trim()
  if (!s) return 'someone'
  if (s === 'owner') return 'Owner'
  if (s === 'daemon' || s.startsWith('system:')) return PRODUCT_NAME
  if (s.startsWith('connect:')) return s.slice('connect:'.length) || 'someone'
  if (s.startsWith('agent:')) return 'the agent'
  if (s.startsWith('shell:')) return 'a terminal in the workspace'
  if (s.startsWith('guest:')) return s.slice('guest:'.length) || 'someone'
  return s
}

/** "Scheduled", "Caught up", "Run by Owner". */
export function triggerLabel(run: Pick<JobRun, 'trigger' | 'startedBy'>): string {
  if (run.trigger === 'manual') return `Run by ${whoLabel(run.startedBy)}`
  if (run.trigger === 'catchup') return 'Caught up'
  return 'Scheduled'
}

const SKIP_WHY: Record<string, string> = {
  skipped_overlap: 'the last run was still going',
  skipped_busy: 'too many jobs were running',
  skipped_missed: 'missed by more than 12 hours',
}

/** A run's outcome as one word and its glyph (the sheet's run list). */
export function outcomeWord(outcome: string): { word: string; glyph: JobGlyph } {
  switch (outcome) {
    case 'ok':
      return { word: 'Ran', glyph: 'ok' }
    case 'failed':
      return { word: 'Failed', glyph: 'fail' }
    case 'timeout':
      return { word: 'Stopped', glyph: 'fail' }
    case 'killed':
      return { word: 'Stopped', glyph: 'muted' }
    case 'interrupted':
      return { word: 'Interrupted', glyph: 'muted' }
    case 'spawn_failed':
      return { word: 'Couldn’t start', glyph: 'fail' }
    case 'running':
      return { word: 'Running', glyph: null }
    default:
      if (outcome.startsWith('skipped_')) return { word: 'Skipped', glyph: 'muted' }
      return { word: outcome.replace(/_/g, ' '), glyph: 'muted' }
  }
}

/** How long a run took ("4s"), or "–" when it didn't run (skipped, or it
 *  couldn't start) or is still going. */
export function tookLabel(run: JobRun): string {
  if (run.outcome.startsWith('skipped_') || run.outcome === 'running' || run.outcome === 'spawn_failed') return '–'
  const a = parse(run.startedAt)
  const b = parse(run.endedAt)
  if (a === null || b === null) return '–'
  return durationLabel(b - a)
}

/** The slot a run stands for: the skipped slot, else when it started. */
function slotTime(run: JobRun): number | null {
  return parse(run.slotAt) ?? parse(run.startedAt)
}

/**
 * A job row's status line (design §2, line 2): the last run, then the next.
 * `allPaused` = `k2 job pause --all` is on.
 */
export function jobStatus(job: Job, opts: { allPaused: boolean; now: number }): JobStatus {
  const { allPaused, now } = opts
  if (allPaused) return { tone: 'muted', glyph: null, lead: 'All jobs are paused', rest: '' }
  if (!job.enabled) return { tone: 'muted', glyph: null, lead: 'Paused', rest: '' }
  const next = parse(job.next)
  const nextText = next !== null ? `Next ${whenLabel(next, now)}` : ''
  const run = job.lastRun
  if (job.running || run?.outcome === 'running') {
    const started = parse(run?.startedAt)
    return { tone: 'run', glyph: null, lead: started !== null ? `Running for ${agoLabel(started, now)}` : 'Running', rest: '' }
  }
  if (!run) return { tone: 'plain', glyph: null, lead: 'Not run yet', rest: nextText }
  const at = parse(run.endedAt) ?? parse(run.startedAt) ?? now
  const ago = `${agoLabel(at, now)} ago`
  switch (run.outcome) {
    case 'ok': {
      const took = tookLabel(run)
      return { tone: 'ok', glyph: 'ok', lead: took === '–' ? `Ran ${ago}` : `Ran ${ago} in ${took}`, rest: nextText }
    }
    case 'failed':
      return {
        tone: 'fail',
        glyph: 'fail',
        lead: run.exitCode != null ? `Failed ${ago} (exit ${run.exitCode})` : `Failed ${ago}`,
        rest: nextText,
      }
    case 'timeout':
      return { tone: 'fail', glyph: 'fail', lead: `Stopped at its ${limitLabel(job.timeoutSecs)} limit, ${ago}`, rest: nextText }
    case 'killed':
      return {
        tone: 'muted',
        glyph: 'muted',
        lead: run.stoppedBy ? `Stopped by ${whoLabel(run.stoppedBy)} ${ago}` : `Stopped ${ago}`,
        rest: nextText,
      }
    case 'interrupted':
      return { tone: 'muted', glyph: 'muted', lead: `Interrupted when ${PRODUCT_NAME} restarted, ${ago}`, rest: nextText }
    case 'spawn_failed':
      return { tone: 'fail', glyph: 'fail', lead: `Couldn’t start: ${run.startError?.trim() || 'see its log'}`, rest: nextText }
  }
  if (run.outcome in SKIP_WHY) {
    const slot = slotTime(run)
    return {
      tone: 'muted',
      glyph: 'muted',
      lead: `Skipped ${slot !== null ? whenLabel(slot, now) : ''}: ${SKIP_WHY[run.outcome]}`.replace(' :', ':'),
      rest: '',
    }
  }
  return { tone: 'muted', glyph: 'muted', lead: outcomeWord(run.outcome).word, rest: nextText }
}

/** Settings → Recent runs: a run's one line ("Ran in 4s. Run by Owner.",
 *  "Failed (exit 1)", "Skipped: the last run was still going") and its tone. */
export function runSummary(run: JobRun, job: Pick<Job, 'timeoutSecs'>): { text: string; tone: 'ok' | 'problem' | 'skip' } {
  const by = run.trigger === 'manual' ? ` Run by ${whoLabel(run.startedBy)}.` : run.trigger === 'catchup' ? ' Caught up.' : ''
  switch (run.outcome) {
    case 'ok': {
      const took = tookLabel(run)
      const head = took === '–' ? 'Ran' : `Ran in ${took}`
      return { text: by ? `${head}.${by}` : head, tone: 'ok' }
    }
    case 'running':
      return { text: 'Running', tone: 'ok' }
    case 'failed':
      return { text: run.exitCode != null ? `Failed (exit ${run.exitCode})` : 'Failed', tone: 'problem' }
    case 'timeout':
      return { text: `Stopped at its ${limitLabel(job.timeoutSecs)} limit`, tone: 'problem' }
    case 'killed':
      return { text: run.stoppedBy ? `Stopped by ${whoLabel(run.stoppedBy)}` : 'Stopped', tone: 'skip' }
    case 'interrupted':
      return { text: `Interrupted when ${PRODUCT_NAME} restarted`, tone: 'skip' }
    case 'spawn_failed':
      return { text: `Couldn’t start: ${run.startError?.trim() || 'see its log'}`, tone: 'problem' }
  }
  if (run.outcome in SKIP_WHY) return { text: `Skipped: ${SKIP_WHY[run.outcome]}`, tone: 'skip' }
  return { text: outcomeWord(run.outcome).word, tone: 'skip' }
}

export const PAUSED_ALL_RUN_TIP = 'All jobs are paused, so this one can’t run now.'
export const PAUSED_ONE_RUN_TIP = 'This job is paused, so it can’t run now. Turn it on first.'

const PROPER_WORD = /^(Mon|Tue|Wed|Thu|Fri|Sat|Sun|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b/

/** The daemon's schedule words inside a line ("in web-app · every 15m"):
 *  the first word lowercased, except day and month names. A raw cron (it
 *  starts with a digit or `*`) and anything else stays as written. */
export function inlineSchedule(text: string): string {
  if (!/^[A-Z][a-z]/.test(text) || PROPER_WORD.test(text)) return text
  return text.charAt(0).toLowerCase() + text.slice(1)
}

/** Why Run now is off, or undefined when it isn't: every job paused, or this
 *  one (the daemon refuses to run a job that's off). */
export function runNowBlocked(job: Pick<Job, 'enabled'>, allPaused: boolean): string | undefined {
  if (allPaused) return PAUSED_ALL_RUN_TIP
  if (!job.enabled) return PAUSED_ONE_RUN_TIP
  return undefined
}

/** The sheet's Remove confirm: "…takes away its 2 secret grants…". */
export function removeConfirmText(name: string, grants: number): { before: string; name: string; after: string } {
  const what =
    grants === 0 ? 'It stops a run in progress.' : grants === 1 ? 'It stops a run in progress and takes away its secret grant.' : `It stops a run in progress and takes away its ${grants} secret grants.`
  return { before: 'Remove ', name, after: `? ${what} You can’t undo this.` }
}

/** A secret's delivery in words: "OVH_KEY in its environment". */
export function grantWords(delivery: string): string {
  return delivery === 'file' ? 'as a file' : 'in its environment'
}
