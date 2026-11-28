// Wake-when heartbeats in the app (prd-heartbeat-when-v1; K2 Design's
// jobs-beside-heartbeats §4 and "From the PRD"): a heartbeat with no clock
// whose check (a job named `<name>.when`) runs on a schedule, and which
// wakes the agent only when the check finds something. The daemon puts a
// `when` object on each such heartbeat row; this file types it and turns its
// facts into the design's words. Times are 12-hour like the Jobs words
// ("3:45 PM"); the schedule words are the daemon's (`scheduleText`).

import { daemonCliGet, daemonCliPostQuery } from '@/lib/daemon-cli'
import { PRODUCT_NAME } from '@/lib/brand'
import { agoLabel, limitLabel, tookLabel, whenLabel } from '@/lib/job-words'
import type { JobRun, JobShow } from '@/lib/jobs-api'
import type { ServerScope } from '@/kessel/server-scope'

/** The heartbeat frequency of a wake-when row. */
export const WHEN_FREQUENCY = 'when' as const

export type CheckResult = 'found' | 'nothing' | 'failed'

export interface WhenLastCheck {
  at: string
  result: CheckResult | string | null
  exitCode: number | null
  durationMs: number | null
  runId: string | null
}

export type HeldWhy = 'cooldown' | 'budget' | 'instructions' | 'heartbeat_busy'

export interface WhenHeld {
  since: string | null
  bytes: number
  why: HeldWhy | string
  /** RFC 3339, or null (busy, no instructions). */
  until: string | null
}

export interface HeartbeatWhen {
  command: string
  /** shell | file */
  kind: string
  /** The check job's name, `<heartbeat>.when`. */
  job: string
  jobId: string
  /** Raw: "every 5m" or "cron …". */
  schedule: string
  /** The daemon's words: "Checks every 5m". */
  scheduleText: string
  timeoutSecs: number
  cwd: string
  cooldownSecs: number
  failAfter: number
  nextCheckAt: string | null
  /** The live check run's id, or null. */
  running: string | null
  lastCheck: WhenLastCheck | null
  lastFoundAt: string | null
  lastWokeAt: string | null
  cooldownUntil: string | null
  held: WhenHeld | null
  /** The current streak of failed checks. */
  failures: number
  failingSince: string | null
  allJobsPaused: boolean
  grants: Array<{ secret: string; delivery: string }>
  stateFile: string
  /** The daemon's own English line (a fallback for words this client lacks). */
  status: string
}

/** The daemon's `when` when the pair's job is gone. */
export interface HeartbeatWhenMissing {
  missing: true
}

/** A row's `when`, or null for a heartbeat on a clock. */
export function whenOf(row: { frequency?: string; when?: unknown } | null | undefined): HeartbeatWhen | HeartbeatWhenMissing | null {
  if (!row || row.frequency !== WHEN_FREQUENCY) return null
  const w = row.when as Partial<HeartbeatWhen> & { missing?: boolean } | null | undefined
  if (!w || typeof w !== 'object') return null
  if (w.missing === true) return { missing: true }
  if (typeof w.command !== 'string' || typeof w.job !== 'string') return null
  return w as HeartbeatWhen
}

export function isMissing(w: HeartbeatWhen | HeartbeatWhenMissing | null): w is HeartbeatWhenMissing {
  return !!w && (w as HeartbeatWhenMissing).missing === true
}

/** The check job's name for a heartbeat. */
export function checkJobName(heartbeat: string): string {
  return `${heartbeat}.when`
}

/** How a wake-when status line reads. `warn` = the amber triangle. */
export type WhenTone = 'ok' | 'warn' | 'muted' | 'plain'

export interface WhenStatus {
  tone: WhenTone
  /** The words in the line's tone. */
  lead: string
  /** Muted words after " · " (the next check), or ''. */
  rest: string
  /** The line ends with "View log" (a failed check): open this run's log. */
  viewLog: boolean
  /** The line names "Edit its instructions" (held: no instructions). */
  editInstructions: boolean
  /** The check is running now: the line leads with the live spinner. */
  checking: boolean
}

/** A running check's words, on the status line and the sheet's Last result. */
export const CHECKING_NOW = 'Checking now…'

function parse(iso: string | null | undefined): number | null {
  if (!iso) return null
  const t = Date.parse(iso)
  return Number.isNaN(t) ? null : t
}

/** "exit 2", or "stopped at its 1m limit" for a check with no exit code. */
export function failureWhy(w: Pick<HeartbeatWhen, 'lastCheck' | 'timeoutSecs'>): string {
  const exit = w.lastCheck?.exitCode
  return exit != null ? `exit ${exit}` : `stopped at its ${limitLabel(w.timeoutSecs)} limit`
}

/** The daemon's own status line as a sentence (a fallback). */
function sentence(text: string): string {
  const t = text.trim().replace(/[.\s]+$/, '')
  return t ? `${t.charAt(0).toUpperCase()}${t.slice(1)}.` : ''
}

const line = (tone: WhenTone, lead: string, rest = '', extra: Partial<WhenStatus> = {}): WhenStatus => ({
  tone,
  lead,
  rest,
  viewLog: false,
  editInstructions: false,
  checking: false,
  ...extra,
})

/**
 * A wake-when heartbeat's status line (design §4 and "From the PRD"), from
 * the daemon's facts, in the order the daemon decides its own `status`
 * (every job paused, failing past `failAfter`, a held find, a failed check,
 * a find that woke the agent, then the last check), except that a check
 * running now says so first, after every job paused. A pair whose job is
 * gone (`missing`) never gets here: its row says so itself.
 */
export function wakeWhenStatus(w: HeartbeatWhen, now: number): WhenStatus {
  const at = (iso: string | null | undefined): string | null => {
    const t = parse(iso)
    return t === null ? null : whenLabel(t, now)
  }
  const next = at(w.nextCheckAt)
  const nextText = next ? `Next check ${next}` : ''

  if (w.allJobsPaused) return line('muted', 'All jobs are paused, so the check isn’t running.')

  // While the check runs, the line says so; the result words come back
  // when the run ends.
  if (w.running) return line('muted', CHECKING_NOW, '', { checking: true })

  if (w.failAfter > 0 && w.failures >= w.failAfter) {
    return line('warn', `The check failed ${w.failures} times in a row (${failureWhy(w)}), so the agent was told.`, '', { viewLog: true })
  }

  if (w.held) {
    const found = at(w.lastFoundAt) ?? at(w.held.since)
    const until = at(w.held.until) ?? (w.held.why === 'cooldown' ? at(w.cooldownUntil) : null)
    const head = found ? `Found something at ${found}` : 'Found something'
    switch (w.held.why) {
      case 'cooldown':
        if (until) return line('muted', `${head}. It goes to the agent at ${until}, with anything else found by then.`)
        break
      case 'budget':
        if (until) return line('muted', `${head}. The agent has been woken often this hour, so it goes at ${until}.`)
        break
      case 'instructions':
        return line('warn', `${head}, but this heartbeat has no instructions, so it’s waiting.`, '', { editInstructions: true })
      case 'heartbeat_busy':
        return line('muted', `${head}. It goes to the agent when it finishes the last wake.`)
    }
    return line('muted', sentence(w.status) || `${head}.`)
  }

  const last = w.lastCheck
  if (last?.result === 'failed') {
    const when = at(last.at)
    return line('warn', when ? `The check failed at ${when} (${failureWhy(w)})` : `The check failed (${failureWhy(w)})`, '', { viewLog: true })
  }

  const found = parse(w.lastFoundAt)
  const woke = parse(w.lastWokeAt)
  if (last?.result === 'found' && found !== null && woke !== null && woke >= found) {
    return line('ok', `Found something at ${whenLabel(found, now)} and woke the agent`)
  }

  const checked = parse(last?.at)
  if (checked !== null) return line('plain', `Checked ${agoLabel(checked, now)} ago: nothing new`, nextText)
  return line('plain', 'Not checked yet', nextText)
}

/** A check's run time as the daemon words it: "0.4s", "12s", "1m 5s". */
export function checkTookLabel(ms: number): string {
  if (ms < 10_000) return `${(Math.max(0, ms) / 1000).toFixed(1)}s`
  if (ms < 60_000) return `${Math.floor(ms / 1000)}s`
  return `${Math.floor(ms / 60_000)}m ${Math.floor((ms % 60_000) / 1000)}s`
}

/** A check run's time in the sheet's runs list: tenths under 10s ("0.4s",
 *  "1.6s"), as the Last result and Try the check word it; longer runs read
 *  as a job's ("12s", "1m"). */
export function checkRunTookLabel(run: JobRun): string {
  const a = parse(run.startedAt)
  const b = parse(run.endedAt)
  if (a !== null && b !== null && b - a < 10_000 && tookLabel(run) !== '–') return checkTookLabel(b - a)
  return tookLabel(run)
}

/** "Every" in the sheet's facts: "5m" for `every 5m`, else the words. */
export function everyLabel(w: Pick<HeartbeatWhen, 'schedule' | 'scheduleText'>): string {
  if (w.schedule.startsWith('every ')) return w.schedule.slice('every '.length)
  if (w.schedule.startsWith('cron ')) return w.schedule.slice('cron '.length)
  return w.scheduleText
}

/** The sheet's Last result: "Nothing new (exit 1, 0.4s) at 3:29 PM". */
export function lastResultWords(w: Pick<HeartbeatWhen, 'lastCheck' | 'timeoutSecs'>, now: number): string {
  const c = w.lastCheck
  const t = parse(c?.at)
  if (!c || t === null) return 'None yet'
  const took = c.durationMs != null ? `, ${checkTookLabel(c.durationMs)}` : ''
  const why = c.result === 'failed' ? failureWhy(w) : c.exitCode != null ? `exit ${c.exitCode}` : 'no exit code'
  const what = c.result === 'found' ? 'Found something' : c.result === 'failed' ? 'Failed' : 'Nothing new'
  return `${what} (${why}${took}) at ${whenLabel(t, now)}`
}

/** One check run in the sheet's list: the word, its glyph and the exit
 *  column. A check's exit 1 is "nothing new", not a failure; exit 0 with
 *  output is a find. */
export function checkRunWords(run: JobRun, timeoutSecs: number): { word: string; glyph: 'ok' | 'fail' | 'muted' | null; exit: string } {
  const exit = run.exitCode != null ? `exit ${run.exitCode}` : ''
  switch (run.outcome) {
    case 'running':
      return { word: 'Checking', glyph: null, exit: '' }
    case 'ok':
      return run.bytes > 0 ? { word: 'Found something', glyph: 'ok', exit } : { word: 'Nothing new', glyph: 'muted', exit }
    case 'failed':
      if (run.exitCode === 1) return { word: 'Nothing new', glyph: 'muted', exit }
      return { word: 'Failed', glyph: 'fail', exit }
    case 'timeout':
      return { word: 'Failed', glyph: 'fail', exit: `stopped at its ${limitLabel(timeoutSecs)} limit` }
    case 'spawn_failed':
      return { word: 'Couldn’t start', glyph: 'fail', exit: run.startError?.trim() ?? '' }
    case 'killed':
      return { word: 'Stopped', glyph: 'muted', exit }
    case 'interrupted':
      return { word: 'Interrupted', glyph: 'muted', exit }
    default:
      return { word: run.outcome.startsWith('skipped_') ? 'Skipped' : run.outcome.replace(/_/g, ' '), glyph: 'muted', exit }
  }
}

/** `POST /cli/heartbeat/check`'s reply. */
export interface CheckReply {
  ok: boolean
  name: string
  job: string
  runId: string
  dryRun: boolean
  result: CheckResult | 'interrupted' | string
  exitCode: number | null
  durationMs: number
  bytes: number | null
  found: string | null
  failure: string | null
  text: string[]
}

/** Try the check's result line, and whether it shows `found` and a log link. */
export function tryResultWords(r: CheckReply): { tone: 'ok' | 'muted' | 'warn'; text: string; showFound: boolean; seeLog: boolean } {
  const took = checkTookLabel(r.durationMs ?? 0)
  switch (r.result) {
    case 'found': {
      const n = (r.found ?? '').replace(/\n+$/, '').split('\n').length
      return {
        tone: 'ok',
        text: `It found something (${n} ${n === 1 ? 'line' : 'lines'}, ${took}). This was a try, so the agent wasn’t woken.`,
        showFound: true,
        seeLog: false,
      }
    }
    case 'nothing':
      return { tone: 'muted', text: `Nothing new (exit ${r.exitCode ?? 1}, ${took})`, showFound: false, seeLog: false }
    case 'failed': {
      const why = r.failure ?? (r.exitCode != null ? `exit ${r.exitCode}` : 'no exit code')
      return { tone: 'warn', text: `The check failed (${why}).`, showFound: false, seeLog: true }
    }
    default:
      return { tone: 'muted', text: `The check was interrupted when ${PRODUCT_NAME} restarted.`, showFound: false, seeLog: false }
  }
}

/** The check job with its last `runs` runs (`checks=1`: a paired check). */
export async function showCheckJob(scope: ServerScope, workspace: string, job: string, runs = 20): Promise<JobShow> {
  const raw = await daemonCliGet<JobShow>(scope, 'jobs/show', { workspace, name: job, checks: 1, runs })
  if (!raw || typeof raw !== 'object' || !raw.job) throw new Error('the server sent a check it couldn’t read')
  return { job: raw.job, canManage: raw.canManage === true, canPauseAll: raw.canPauseAll === true }
}

/** Try the check: it runs now and never wakes anyone (`dryRun=1`). */
export async function tryCheck(scope: ServerScope, project: string, name: string): Promise<CheckReply> {
  return daemonCliPostQuery<CheckReply>(scope, 'heartbeat/check', { project, name, dryRun: 1 })
}
