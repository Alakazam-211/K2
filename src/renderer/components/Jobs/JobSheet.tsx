// The job sheet (K2 Design, jobs-beside-heartbeats §3): one job's facts, its
// last 20 runs and the selected run's redacted log, with Run now / Stop, the
// Pause switch and Remove… (an in-place confirm). Opened from the drawer's
// Jobs section and from Settings → Logs → Jobs. A Member (`canManage` false)
// reads the same facts, runs and logs with no controls at all.

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { AccessSheet } from '@/components/Settings/sections/AccessDialogs'
import { Button, Toggle } from '@/components/ui'
import type { ServerScope } from '@/kessel/server-scope'
import { jobErrorText, jobLog, showJob, type Job, type JobLog, type JobRun } from '@/lib/jobs-api'
import {
  dateTimeLabel,
  grantWords,
  inlineSchedule,
  limitLabel,
  outcomeWord,
  removeConfirmText,
  runNowBlocked,
  runTimeLabel,
  tookLabel,
  triggerLabel,
  whoLabel,
} from '@/lib/job-words'
import { onJobsChanged } from '@/stores/session-events'
import type { JobsStore } from '@/stores/jobs'
import { JobGlyph } from './JobGlyph'
import { useNow } from './useNow'
import { useSheetFocus } from './useSheetFocus'
import { useTip } from '@/lib/tip'

/** Runs the sheet asks for (K2 Design: up to 20). */
export const SHEET_RUNS = 20

export { PAUSED_ALL_RUN_TIP } from '@/lib/job-words'

function parse(iso: string | null | undefined): number | null {
  if (!iso) return null
  const t = Date.parse(iso)
  return Number.isNaN(t) ? null : t
}

/** The raw cron behind a cron schedule ("cron 0 18 * * 1" → "0 18 * * 1"). */
export function rawCron(schedule: string): string | null {
  return schedule.startsWith('cron ') ? schedule.slice('cron '.length) : null
}

/** The schedule as the daemon words it; a raw cron reads in mono. `inline`:
 *  inside a line ("in web-app · every 15m"), so the first word is lowercase. */
export function ScheduleWords({
  job,
  className,
  inline = false,
}: {
  job: Pick<Job, 'schedule' | 'scheduleText'>
  className?: string
  inline?: boolean
}): React.JSX.Element {
  const tip = useTip()
  const cron = rawCron(job.schedule)
  const text = job.scheduleText ?? job.schedule
  const raw = cron !== null && text === cron
  return (
    <span className={`${raw ? 'font-mono ' : ''}${className ?? ''}`} title={tip(cron ?? undefined)} data-job-schedule="">
      {inline ? inlineSchedule(text) : text}
    </span>
  )
}

// The run list's columns: outcome, when, took, trigger, exit. When any run is
// from another day its time reads "Nov 23, 6:00 PM", so that column widens
// for every row (each row is its own grid, so they must agree).
const RUN_COLS = 'grid-cols-[7rem_4.5rem_3.5rem_minmax(0,1fr)_3.5rem]'
const RUN_COLS_DATED = 'grid-cols-[7rem_8.5rem_3.5rem_minmax(0,1fr)_3.5rem]'

function RunRow({ run, selected, onSelect, now, cols }: { run: JobRun; selected: boolean; onSelect: () => void; now: number; cols: string }): React.JSX.Element {
  const o = outcomeWord(run.outcome)
  const color = o.glyph === 'ok' ? 'text-[var(--color-status-ok-soft)]' : o.glyph === 'fail' ? 'text-[var(--color-status-error-soft)]' : 'text-[var(--color-text-muted)]'
  return (
    <button
      type="button"
      onClick={onSelect}
      aria-expanded={selected}
      disabled={!run.hasLog}
      data-job-run={run.id}
      data-selected={selected || undefined}
      data-k2-focus=""
      className={`relative w-full grid ${cols} items-center gap-x-3 px-3 py-1.5 text-left type-hint no-drag ${
        run.hasLog ? 'cursor-pointer hover:bg-[var(--color-row-hover)]' : 'cursor-default'
      } ${selected ? 'bg-[var(--color-wash-2)]' : ''} outline-none`}
    >
      <span className="flex items-center gap-1.5 min-w-0">
        {o.glyph ? <JobGlyph kind={o.glyph} size={13} /> : <span aria-hidden="true" className="braille-spinner text-[11px] text-[var(--color-accent)]" />}
        <span className={`truncate ${color}`}>{o.word}</span>
      </span>
      <span className="text-[var(--color-text-primary)] tabular-nums truncate">{runTimeLabel(run.slotAt ?? run.startedAt, now)}</span>
      <span className="text-[var(--color-text-secondary)] tabular-nums">{tookLabel(run)}</span>
      <span className="text-[var(--color-text-secondary)] truncate">{triggerLabel(run)}</span>
      <span className="text-[var(--color-text-secondary)] tabular-nums text-right">{run.exitCode != null && run.exitCode !== 0 ? `exit ${run.exitCode}` : ''}</span>
    </button>
  )
}

export function JobSheet({
  scope,
  store,
  job: initial,
  workspacePath,
  confirmRemove = false,
  initialRun = null,
  onClose,
}: {
  scope: ServerScope
  /** The list this sheet was opened from: changes go through it, so the
   *  row moves at once too. */
  store: JobsStore
  job: Job
  /** The workspace's folder, when the opener knows it (the Folder fact). */
  workspacePath?: string | null
  /** Open with Remove's confirm showing (the row's ⋯ → Remove…). */
  confirmRemove?: boolean
  /** Open with this run's log showing (Settings → Recent runs). */
  initialRun?: string | null
  onClose: () => void
}): React.JSX.Element {
  const list = useStore(store, (s) => s.list)
  const busy = useStore(store, (s) => !!s.busy[initial.id])
  const rowNote = useStore(store, (s) => s.notes[initial.id] ?? null)
  const canManage = list?.canManage === true
  const allPaused = list?.paused === true
  const listed = list?.jobs.find((j) => j.id === initial.id) ?? null

  const [shown, setShown] = useState<Job | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [selected, setSelected] = useState<string | null>(initialRun)
  const [log, setLog] = useState<JobLog | null>(null)
  const [logError, setLogError] = useState<string | null>(null)
  const [confirming, setConfirming] = useState(confirmRemove)
  // Remove… swaps the footer for its confirm: focus goes to Cancel (the safe
  // choice), and back to Remove… when the confirm closes, so the keyboard
  // never drops to the page behind.
  const cancelRef = useRef<HTMLButtonElement | null>(null)
  const removeRef = useRef<HTMLButtonElement | null>(null)
  const confirmed = useRef(confirming)
  useEffect(() => {
    if (confirming) cancelRef.current?.focus({ preventScroll: true })
    else if (confirmed.current) removeRef.current?.focus({ preventScroll: true })
    confirmed.current = confirming
  }, [confirming])
  useSheetFocus('job-sheet')

  const load = useCallback(async () => {
    try {
      const r = await showJob(scope, initial.workspaceId, initial.name, SHEET_RUNS)
      setShown(r.job)
      setError(null)
    } catch (err) {
      setError(jobErrorText(err) || 'couldn’t read this job')
    }
  }, [scope, initial.workspaceId, initial.name])

  useEffect(() => {
    void load()
    return onJobsChanged(scope, (e) => {
      if ((!e.projectId && !e.workspacePath) || e.projectId === initial.workspaceId) void load()
    })
  }, [load, scope, initial.workspaceId])

  // The list's copy is fresher for the switch (optimistic), the sheet's for
  // runs and grants.
  const job: Job = useMemo(() => ({ ...(shown ?? initial), ...(listed ? { enabled: listed.enabled, running: listed.running } : {}) }), [shown, initial, listed])
  const runs = shown?.runs ?? []
  const grants = shown?.grants ?? []
  const running = job.running !== null || runs[0]?.outcome === 'running'
  const now = useNow(running)
  const runCols = runs.some((r) => runTimeLabel(r.slotAt ?? r.startedAt, now).includes(',')) ? RUN_COLS_DATED : RUN_COLS

  // The newest run with a log is open until one is picked.
  const selectedRun = runs.find((r) => r.id === selected) ?? runs.find((r) => r.hasLog) ?? null
  useEffect(() => {
    if (!selectedRun) {
      setLog(null)
      return
    }
    let gone = false
    setLogError(null)
    jobLog(scope, job.workspaceId, job.name, selectedRun.id)
      .then((l) => {
        if (!gone) setLog(l)
      })
      .catch((err) => {
        if (!gone) setLogError(jobErrorText(err) || 'couldn’t read the log')
      })
    return () => {
      gone = true
    }
  }, [scope, job.workspaceId, job.name, selectedRun?.id, selectedRun?.outcome])

  const cron = rawCron(job.schedule)
  const text = job.scheduleText ?? job.schedule
  const created = parse(job.createdAt)
  const updated = parse(job.updatedAt)
  const folder = workspacePath ? `${workspacePath}${job.cwd ? `/${job.cwd}` : ''}` : job.cwd || null

  const confirm = removeConfirmText(job.name, grants.length)

  const footer = !canManage ? undefined : confirming ? (
    <div className="flex-1 flex items-center justify-between gap-4" data-job-remove-confirm="">
      <p className="type-hint text-[var(--color-text-primary)] leading-relaxed">
        {confirm.before}
        <span className="font-mono">{confirm.name}</span>
        {confirm.after}
      </p>
      <div className="flex items-center gap-2 flex-shrink-0">
        <Button ref={cancelRef} variant="ghost" size="md" onClick={() => setConfirming(false)} disabled={busy}>
          Cancel
        </Button>
        <Button
          variant="danger"
          size="md"
          disabled={busy}
          onClick={() => {
            void store
              .getState()
              .remove(job)
              .then((ok) => {
                if (ok) onClose()
                else setConfirming(false)
              })
          }}
        >
          Remove job
        </Button>
      </div>
    </div>
  ) : (
    <div className="flex-1 flex items-center justify-between gap-4">
      <Button ref={removeRef} variant="danger-quiet" size="md" onClick={() => setConfirming(true)} disabled={busy}>
        Remove…
      </Button>
      <div className="flex items-center gap-2">
        <span className="type-hint text-[var(--color-text-secondary)]">{job.enabled ? 'On' : 'Paused'}</span>
        <Toggle
          size="sm"
          checked={job.enabled}
          disabled={busy}
          aria-label={`Run ${job.name}`}
          onChange={() => void store.getState().setEnabled(job, !job.enabled)}
        />
        {running ? (
          <Button size="md" disabled={busy} onClick={() => void store.getState().stop(job).then(load)}>
            Stop
          </Button>
        ) : (
          <Button
            size="md"
            disabled={busy || allPaused || !job.enabled}
            title={runNowBlocked(job, allPaused)}
            onClick={() => void store.getState().runNow(job).then(load)}
          >
            Run now
          </Button>
        )}
      </div>
    </div>
  )

  return (
    <AccessSheet
      testId="job-sheet"
      onClose={onClose}
      busy={busy}
      title={job.name}
      titleClassName="font-mono"
      intro={
        <>
          in {job.workspace} · <ScheduleWords job={job} inline />
        </>
      }
      footer={footer}
    >
      {error && !shown && (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
          This job couldn’t load. The server said: {error}.
        </p>
      )}
      {rowNote && (
        <p role="alert" data-job-note="" className="type-hint text-[var(--color-status-error-soft)]">
          {rowNote}
        </p>
      )}
      <dl className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-4 gap-y-1 type-row" data-job-facts="">
        <dt className="text-[var(--color-text-secondary)]">Runs</dt>
        <dd className="font-mono text-[var(--color-text-primary)] break-all">{job.command}</dd>
        <dt className="text-[var(--color-text-secondary)]">Schedule</dt>
        <dd className="text-[var(--color-text-primary)]">
          <ScheduleWords job={job} />
          {cron !== null && text !== cron && (
            <span className="text-[var(--color-text-muted)]">
              {'  ·  '}
              <span className="font-mono">{cron}</span>
            </span>
          )}
        </dd>
        <dt className="text-[var(--color-text-secondary)]">Folder</dt>
        <dd className="text-[var(--color-text-primary)]">{folder ? <span className="font-mono break-all">{folder}</span> : 'The workspace’s folder'}</dd>
        <dt className="text-[var(--color-text-secondary)]">Time limit</dt>
        <dd className="text-[var(--color-text-primary)]">{limitLabel(job.timeoutSecs)}</dd>
        <dt className="text-[var(--color-text-secondary)]">Secrets</dt>
        <dd className="text-[var(--color-text-primary)]" data-job-secrets="">
          {grants.length === 0
            ? 'None'
            : grants.map((g, i) => (
                <React.Fragment key={`${g.secret}-${i}`}>
                  {i > 0 && ' · '}
                  <span className="font-mono">{g.secret}</span> {grantWords(g.delivery)}
                </React.Fragment>
              ))}
        </dd>
        <dt className="text-[var(--color-text-secondary)]">Added by</dt>
        <dd className="text-[var(--color-text-primary)]">
          {whoLabel(job.createdBy)}
          {created !== null ? `, ${dateTimeLabel(created)}` : ''}
        </dd>
        <dt className="text-[var(--color-text-secondary)]">Last changed</dt>
        <dd className="text-[var(--color-text-primary)]">
          {whoLabel(job.updatedBy || job.createdBy)}
          {updated !== null ? `, ${dateTimeLabel(updated)}` : ''}
        </dd>
      </dl>

      <div>
        <span className="block type-row text-[var(--color-text-primary)] mb-1.5">Recent runs</span>
        {runs.length === 0 ? (
          <p className="type-hint text-[var(--color-text-secondary)]" data-job-runs-empty="">
            {shown ? 'Not run yet.' : 'Loading…'}
          </p>
        ) : (
          <div data-k2-chamfer="surface" className="border border-[var(--color-border)] rounded-[var(--radius-box)] divide-y divide-[var(--color-border)] overflow-hidden" data-job-runs="">
            {runs.map((r) => (
              <RunRow key={r.id} run={r} now={now} cols={runCols} selected={selectedRun?.id === r.id} onSelect={() => setSelected(r.id)} />
            ))}
          </div>
        )}
      </div>

      {selectedRun && (
        <div data-job-log="">
          <span className="block type-row text-[var(--color-text-primary)] mb-1.5">Log of the {runTimeLabel(selectedRun.startedAt, now)} run</span>
          {logError ? (
            <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
              The log couldn’t load. The server said: {logError}.
            </p>
          ) : (
            <pre
              data-k2-chamfer="surface"
              className="max-h-72 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed px-3 py-2 border border-[var(--color-border)] rounded-[var(--radius-box)] bg-[var(--color-bg-inset)] text-[var(--color-text-primary)]"
            >
              {log ? log.log || '(It wrote nothing.)' : 'Loading…'}
            </pre>
          )}
          <p className="type-hint text-[var(--color-text-muted)] mt-1.5" data-job-log-note="">
            Secrets are hidden as [k2v:NAME].{log?.capped ? ' Only the first 1 MB was kept.' : ''}
            {log?.truncated ? ' This shows the end of it.' : ''}
          </p>
        </div>
      )}
    </AccessSheet>
  )
}
