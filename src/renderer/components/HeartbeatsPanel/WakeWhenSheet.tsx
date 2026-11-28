// A wake-when heartbeat's sheet (K2 Design, jobs-beside-heartbeats §4 and
// mock 4b): the heartbeat's name and schedule, then its Check block — the
// check's command, Every, Time limit, Cooldown, Secrets, Last result, its
// runs and the selected run's redacted log — with **Try the check** for
// those who may run jobs (`canManage` from the check job's own show reply:
// owners and admins). A try runs the check now and never wakes the agent.
// Members read the whole block with no Try button and the footer's controls
// left out.

import React, { useCallback, useEffect, useState } from 'react'
import { AccessSheet } from '@/components/Settings/sections/AccessDialogs'
import { Button } from '@/components/ui'
import { JobGlyph } from '@/components/Jobs/JobGlyph'
import { useNow } from '@/components/Jobs/useNow'
import { useSheetFocus } from '@/components/Jobs/useSheetFocus'
import { scopeMayWrite, type ServerScope } from '@/kessel/server-scope'
import { grantWords, limitLabel, runTimeLabel } from '@/lib/job-words'
import { jobErrorText, jobLog, type Job, type JobLog } from '@/lib/jobs-api'
import {
  CHECKING_NOW,
  checkRunTookLabel,
  checkRunWords,
  everyLabel,
  lastResultWords,
  showCheckJob,
  tryCheck,
  tryResultWords,
  type CheckReply,
  type HeartbeatWhen,
} from '@/lib/heartbeat-when'

/** Check runs the sheet asks for (as the job sheet). */
export const CHECK_RUNS = 20
/** The runs are read again this often while the sheet is open (and at once
 *  when the row's last check or live run changes). The sheet stays off the
 *  app event bus so Settings → Heartbeats keeps its light imports. */
export const CHECK_RUNS_POLL_MS = 15_000

const RUN_COLS = 'grid-cols-[9rem_4.5rem_3.5rem_minmax(0,1fr)]'
const RUN_COLS_DATED = 'grid-cols-[9rem_8.5rem_3.5rem_minmax(0,1fr)]'
const LOG_BOX =
  'max-h-72 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed px-3 py-2 border border-[var(--color-border)] rounded-[var(--radius-box)] bg-[var(--color-bg-inset)] text-[var(--color-text-primary)]'

export function WakeWhenSheet({
  scope,
  name,
  workspaceId,
  workspacePath,
  workspaceLabel,
  when,
  initialRun = null,
  footer,
  onClose,
}: {
  scope: ServerScope
  /** The heartbeat's name. */
  name: string
  /** The heartbeat's workspace id (the check job's workspace). */
  workspaceId: string
  /** Its folder (Try the check names the workspace by it). */
  workspacePath: string
  /** The workspace as people name it, for the intro line. */
  workspaceLabel: string
  when: HeartbeatWhen
  /** Open on this check run's log ("View log"). */
  initialRun?: string | null
  /** The heartbeat's own controls (On, Edit instructions, Launch): shown to
   *  those who may change it, never to a Member. */
  footer?: React.ReactNode
  onClose: () => void
}): React.JSX.Element {
  const [job, setJob] = useState<Job | null>(null)
  const [canManage, setCanManage] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selected, setSelected] = useState<string | null>(initialRun)
  const [log, setLog] = useState<JobLog | null>(null)
  const [logError, setLogError] = useState<string | null>(null)
  const [trying, setTrying] = useState(false)
  const [tried, setTried] = useState<CheckReply | null>(null)
  const [tryError, setTryError] = useState<string | null>(null)
  useSheetFocus('heartbeat-when-sheet')

  const load = useCallback(async () => {
    try {
      const r = await showCheckJob(scope, workspaceId, when.job, CHECK_RUNS)
      setJob(r.job)
      setCanManage(r.canManage)
      setError(null)
    } catch (err) {
      setError(jobErrorText(err) || 'couldn’t read the check')
    }
  }, [scope, workspaceId, when.job])

  const lastRunId = when.lastCheck?.runId ?? null
  useEffect(() => {
    void load()
  }, [load, lastRunId, when.running])
  useEffect(() => {
    const id = setInterval(() => void load(), CHECK_RUNS_POLL_MS)
    return () => clearInterval(id)
  }, [load])

  const runs = job?.runs ?? []
  const running = when.running !== null || runs[0]?.outcome === 'running'
  const now = useNow(running)
  const runCols = runs.some((r) => runTimeLabel(r.startedAt, now).includes(',')) ? RUN_COLS_DATED : RUN_COLS
  const selectedRun = runs.find((r) => r.id === selected) ?? runs.find((r) => r.hasLog) ?? null

  useEffect(() => {
    if (!selectedRun) {
      setLog(null)
      return
    }
    let gone = false
    setLogError(null)
    jobLog(scope, workspaceId, when.job, selectedRun.id)
      .then((l) => {
        if (!gone) setLog(l)
      })
      .catch((err) => {
        if (!gone) setLogError(jobErrorText(err) || 'couldn’t read the log')
      })
    return () => {
      gone = true
    }
  }, [scope, workspaceId, when.job, selectedRun?.id, selectedRun?.outcome])

  const mayTry = canManage && scopeMayWrite(scope, 'heartbeat/check')
  const onTry = async (): Promise<void> => {
    if (trying) return
    setTrying(true)
    setTried(null)
    setTryError(null)
    try {
      const r = await tryCheck(scope, workspacePath, name)
      setTried(r)
      if (r.runId) setSelected(r.runId)
    } catch (err) {
      setTryError(jobErrorText(err) || 'the check couldn’t run')
    } finally {
      setTrying(false)
      void load()
    }
  }
  const words = tried ? tryResultWords(tried) : null
  const grants = when.grants ?? []

  return (
    <AccessSheet
      testId="heartbeat-when-sheet"
      onClose={onClose}
      busy={trying}
      title={name}
      titleClassName="font-mono"
      intro={
        <>
          in {workspaceLabel} · {when.scheduleText}
        </>
      }
      footer={canManage && footer ? <div className="flex-1 flex items-center justify-end gap-2">{footer}</div> : undefined}
    >
      <div data-heartbeat-check="">
        <div className="flex items-center justify-between gap-3 mb-2">
          <span className="type-row text-[var(--color-text-primary)]">
            Check <span className="type-hint text-[var(--color-text-muted)] font-mono">&nbsp;{when.job}</span>
          </span>
          {mayTry && (
            <Button disabled={trying} onClick={() => void onTry()} data-testid="heartbeat-try-check">
              Try the check
            </Button>
          )}
        </div>
        {tryError && (
          <p role="alert" data-heartbeat-try-error="" className="type-hint text-[var(--color-status-error-soft)] mb-2">
            {tryError}
          </p>
        )}
        {words && tried && (
          <div
            data-k2-chamfer="surface"
            data-heartbeat-try={tried.result}
            className="mb-2 px-3 py-2 space-y-2 border border-[var(--color-border)] rounded-[var(--radius-box)]"
          >
            <p className="type-hint text-[var(--color-text-primary)] flex items-start gap-1.5">
              {words.tone !== 'muted' && (
                <span className="flex-shrink-0 flex items-center h-[1lh]">
                  <JobGlyph kind={words.tone === 'ok' ? 'ok' : 'fail'} size={13} />
                </span>
              )}
              <span>
                {words.text}
                {words.seeLog && (
                  <>
                    {' '}
                    <button
                      type="button"
                      data-k2-focus=""
                      className="relative underline underline-offset-2 text-[var(--color-accent-text)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer outline-none"
                      onClick={() => setSelected(tried.runId)}
                    >
                      See its log.
                    </button>
                  </>
                )}
              </span>
            </p>
            {words.showFound && tried.found && (
              <pre data-k2-chamfer="surface" data-heartbeat-try-found="" className={LOG_BOX}>
                {tried.found}
              </pre>
            )}
          </div>
        )}
        <dl className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-4 gap-y-1 type-row" data-heartbeat-check-facts="">
          <dt className="text-[var(--color-text-secondary)]">Runs</dt>
          <dd className="font-mono text-[var(--color-text-primary)] break-all">{when.command}</dd>
          <dt className="text-[var(--color-text-secondary)]">Every</dt>
          <dd className="text-[var(--color-text-primary)]">{everyLabel(when)}</dd>
          <dt className="text-[var(--color-text-secondary)]">Time limit</dt>
          <dd className="text-[var(--color-text-primary)]">{limitLabel(when.timeoutSecs)}</dd>
          <dt className="text-[var(--color-text-secondary)]">Cooldown</dt>
          <dd className="text-[var(--color-text-primary)]">{when.cooldownSecs > 0 ? limitLabel(when.cooldownSecs) : 'None'}</dd>
          <dt className="text-[var(--color-text-secondary)]">Secrets</dt>
          <dd className="text-[var(--color-text-primary)]" data-heartbeat-check-secrets="">
            {grants.length === 0
              ? 'None'
              : grants.map((g, i) => (
                  <React.Fragment key={`${g.secret}-${i}`}>
                    {i > 0 && ' · '}
                    <span className="font-mono">{g.secret}</span> {grantWords(g.delivery)}
                  </React.Fragment>
                ))}
          </dd>
          <dt className="text-[var(--color-text-secondary)]">Last result</dt>
          <dd className="text-[var(--color-text-primary)]" data-heartbeat-check-last="">
            {running ? CHECKING_NOW : lastResultWords(when, now)}
          </dd>
        </dl>
      </div>

      {error && !job && (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
          The check’s runs couldn’t load. The server said: {error}.
        </p>
      )}

      <div>
        <span className="block type-row text-[var(--color-text-primary)] mb-1.5">Check runs</span>
        {runs.length === 0 ? (
          <p className="type-hint text-[var(--color-text-secondary)]" data-heartbeat-check-runs-empty="">
            {job ? 'Not checked yet.' : error ? '' : 'Loading…'}
          </p>
        ) : (
          <div
            data-k2-chamfer="surface"
            className="border border-[var(--color-border)] rounded-[var(--radius-box)] divide-y divide-[var(--color-border)] overflow-hidden"
            data-heartbeat-check-runs=""
          >
            {runs.map((r) => {
              const w = checkRunWords(r, when.timeoutSecs)
              const color = w.glyph === 'ok' ? 'text-[var(--color-status-ok-soft)]' : w.glyph === 'fail' ? 'text-[var(--color-status-error-soft)]' : 'text-[var(--color-text-secondary)]'
              const sel = selectedRun?.id === r.id
              return (
                <button
                  key={r.id}
                  type="button"
                  onClick={() => setSelected(r.id)}
                  aria-expanded={sel}
                  disabled={!r.hasLog}
                  data-check-run={r.id}
                  data-selected={sel || undefined}
                  data-k2-focus=""
                  className={`relative w-full grid ${runCols} items-center gap-x-3 px-3 py-1.5 text-left type-hint no-drag ${
                    r.hasLog ? 'cursor-pointer hover:bg-[var(--color-row-hover)]' : 'cursor-default'
                  } ${sel ? 'bg-[var(--color-wash-2)]' : ''} outline-none`}
                >
                  <span className="flex items-center gap-1.5 min-w-0">
                    {w.glyph ? <JobGlyph kind={w.glyph} size={13} /> : <span aria-hidden="true" className="braille-spinner text-[11px] text-[var(--color-accent)]" />}
                    <span className={`truncate ${color}`}>{w.word}</span>
                  </span>
                  <span className="text-[var(--color-text-primary)] tabular-nums truncate">{runTimeLabel(r.startedAt, now)}</span>
                  <span className="text-[var(--color-text-secondary)] tabular-nums">{checkRunTookLabel(r)}</span>
                  <span className="text-[var(--color-text-secondary)] truncate">{w.exit}</span>
                </button>
              )
            })}
          </div>
        )}
      </div>

      {selectedRun && (
        <div data-heartbeat-check-log="">
          <span className="block type-row text-[var(--color-text-primary)] mb-1.5">Log of the {runTimeLabel(selectedRun.startedAt, now)} check</span>
          {logError ? (
            <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
              The log couldn’t load. The server said: {logError}.
            </p>
          ) : (
            <pre data-k2-chamfer="surface" className={LOG_BOX}>
              {log ? log.log || '(It wrote nothing.)' : 'Loading…'}
            </pre>
          )}
          <p className="type-hint text-[var(--color-text-muted)] mt-1.5">
            Secrets are hidden as [k2v:NAME].{log?.capped ? ' Only the first 1 MB was kept.' : ''}
            {log?.truncated ? ' This shows the end of it.' : ''}
          </p>
        </div>
      )}
    </AccessSheet>
  )
}
