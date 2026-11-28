// Settings → Logs → Jobs (Beta; prd-heartbeat-when-v1 §15, K2 Design's
// jobs-beside-heartbeats as the owner placed it): every job on the window's
// server, grouped by workspace, with Pause all jobs for owners and admins,
// and the job runs' own Recent runs. A Member reads it all with no controls.
// The daemon decides what each viewer may do (`canManage`, `canPauseAll`);
// this page only draws it.

import React, { useEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { primaryScope } from '@/kessel/server-scope'
import { BetaTag, Button, OverflowMenu, Segmented, Toggle, Callout } from '@/components/ui'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { JOBS_UI_FEATURE, type Job, type JobRun } from '@/lib/jobs-api'
import { jobStatus, runNowBlocked, runSummary, runTimeLabel, whenLabel, whoLabel } from '@/lib/job-words'
import { ALL_WORKSPACES, anyJobRunning, jobsStoreFor, type JobsStore } from '@/stores/jobs'
import { useSettingsStore } from '@/stores/settings'
import { useProjectsStore } from '@/stores/projects'
import { JobGlyph, toneColor } from '@/components/Jobs/JobGlyph'
import { JobSheet, ScheduleWords } from '@/components/Jobs/JobSheet'
import { useNow } from '@/components/Jobs/useNow'
import type { SettingEntry } from '../searchManifest'
import { SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingsGroup, SettingsLoadState } from '../controls/SettingControls'

export const JOBS_MANIFEST: SettingEntry[] = [
  {
    id: 'jobs.list',
    section: 'jobs',
    label: 'Jobs',
    description: 'Every job on this server: pause or resume them, and see why one didn’t run',
    keywords: ['job', 'jobs', 'cron', 'schedule', 'script', 'pause all', 'runs', 'logs', 'secrets', 'vault'],
  },
]

export const JOBS_PAGE_HINT =
  'Jobs run a script on a schedule, without an agent. Here you see every job on this server, pause or resume them, and find out why one didn’t run.'

/** Steward + K2 Design (0.46.19): "Your jobs" group's hint, for everyone.
 *  K2 hides only the vault's values; a secret typed into a command line is
 *  shown as typed, to Members too. */
export const JOBS_SECRETS_HINT = 'Members can see every job’s command and logs, so keep secrets in the vault.'

const CONTENT_WIDTH = 'max-w-[52rem]'
/** Recent runs shows at most this many. */
const RUNS_SHOWN = 50

type RunTone = 'ok' | 'problem' | 'skip'

const DOT: Record<RunTone, string> = {
  ok: 'bg-[var(--color-status-ok)]',
  problem: 'bg-[var(--color-status-error)]',
  skip: 'bg-[var(--color-text-muted)]',
}

interface RecentRun {
  run: JobRun
  job: Job
}

export function JobsSection(): React.JSX.Element {
  const scope = primaryScope()
  const supported = scope.serverSupports(JOBS_UI_FEATURE)
  const store = useMemo(() => jobsStoreFor(scope, 'settings'), [scope])
  const list = useStore(store, (s) => s.list)
  const error = useStore(store, (s) => s.error)
  const loading = useStore(store, (s) => s.loading)
  const allBusy = useStore(store, (s) => s.allBusy)
  const allNote = useStore(store, (s) => s.allNote)
  const now = useNow(anyJobRunning(list))
  const [sheet, setSheet] = useState<{ job: Job; remove?: boolean; run?: string } | null>(null)
  // The sheet's Folder fact: the workspace's folder, when this window knows it.
  const sheetPath = useProjectsStore((st) => (sheet ? (st.projects.find((p) => p.id === sheet.job.workspaceId)?.path ?? null) : null))

  useEffect(() => {
    if (!supported) return
    void store.getState().refresh(ALL_WORKSPACES)
    return store.getState().follow(ALL_WORKSPACES)
  }, [supported, store])

  // The drawer's cog opens this page about one workspace: scroll to it once.
  const focusId = useSettingsStore((s) => s.initialProjectId)
  const groupEls = useRef<Record<string, HTMLDivElement | null>>({})
  const scrolledFor = useRef<string | null>(null)
  useEffect(() => {
    if (!focusId || !list || scrolledFor.current === focusId) return
    const el = groupEls.current[focusId]
    if (!el) return
    scrolledFor.current = focusId
    el.scrollIntoView?.({ block: 'start' })
  }, [focusId, list])

  const groups = useMemo(() => {
    const by = new Map<string, Job[]>()
    for (const j of list?.jobs ?? []) {
      const g = by.get(j.workspaceId) ?? []
      g.push(j)
      by.set(j.workspaceId, g)
    }
    return [...by.entries()]
      .map(([id, jobs]) => ({ id, label: jobs[0]?.workspace ?? id, jobs: [...jobs].sort((a, b) => a.name.localeCompare(b.name)) }))
      .sort((a, b) => a.label.toLowerCase().localeCompare(b.label.toLowerCase()))
  }, [list])

  const runs = useMemo<RecentRun[] | null | Error>(
    () => (list ? recentRuns(list.jobs) : error ? new Error(error) : null),
    [list, error],
  )

  const header = (
    <header className="flex-shrink-0 px-6 pt-6 pb-4 border-b border-[var(--color-border)]">
      <div className={`min-w-0 ${CONTENT_WIDTH}`}>
        <h2 className="type-title text-[var(--color-text-primary)] flex items-center gap-2">
          <span>Jobs</span>
          <BetaTag />
        </h2>
        <p className={SETTING_ROW_HINT}>{JOBS_PAGE_HINT}</p>
      </div>
    </header>
  )

  if (!supported) {
    return (
      <div data-settings-id="jobs" className="flex flex-col h-full min-h-0 overflow-hidden">
        {header}
        <div className="flex-1 min-h-0 overflow-y-auto px-6 pt-5 pb-8">
          <div className={CONTENT_WIDTH}>
            <SettingsLoadState kind="empty" title="This server can’t list its jobs here yet" testId="jobs-old-server">
              Update {PRODUCT_NAME} on the server, then try again.
            </SettingsLoadState>
          </div>
        </div>
      </div>
    )
  }

  const canManage = list?.canManage === true
  const canPauseAll = list?.canPauseAll === true
  const paused = list?.paused === true
  const pausedAt = list?.pausedAt ? Date.parse(list.pausedAt) : NaN

  const listState =
    list === null && error ? (
      <SettingsLoadState
        kind="error"
        title="Your jobs couldn’t load"
        detail={error}
        action={<Button onClick={() => void store.getState().refresh(ALL_WORKSPACES)}>Try again</Button>}
        testId="jobs-list-error"
      >
        {PRODUCT_NAME} couldn’t read the list of jobs on this server. They still run on their schedules. Try again in a moment.
      </SettingsLoadState>
    ) : list === null ? (
      <SettingsLoadState kind={loading || !error ? 'loading' : 'empty'} title="Loading your jobs…" testId="jobs-list-loading" />
    ) : list.jobs.length === 0 ? (
      <SettingsLoadState kind="empty" title="No jobs yet" testId="jobs-list-empty">
        A job runs a script on a schedule, without an agent. Agents add them with <code>{CLI_NAME} job add</code>; see{' '}
        <code>{CLI_NAME} study jobs</code>.
      </SettingsLoadState>
    ) : undefined

  // Members get no controls at all (K2 Design answer 4); a viewer who may
  // change jobs but not pause every one sees the button off, saying why.
  // While every job is paused the callout holds Resume all jobs, so the
  // header doesn't repeat it.
  const pauseAction =
    !canManage || paused || !list || list.jobs.length === 0 ? undefined : (
      <Button
        disabled={!canPauseAll || allBusy}
        title={canPauseAll ? undefined : 'Owners and admins can pause every job.'}
        onClick={() => void store.getState().setAllPaused(true)}
        data-testid="jobs-pause-all"
      >
        Pause all jobs
      </Button>
    )

  const listGroup = (
    <SettingsGroup card title="Your jobs" hint={JOBS_SECRETS_HINT} action={pauseAction} state={listState} testId="jobs-list">
      {paused && (
        <div className="px-4 py-3">
          <Callout tone="warn" data-jobs-paused="" className="space-y-1.5">
            <p>
              All jobs are paused, by {whoLabel(list?.pausedBy)}
              {Number.isNaN(pausedAt) ? '' : ` at ${whenLabel(pausedAt, now)}`}. None will run until an owner or admin resumes them.
            </p>
            {canPauseAll && (
              <Button disabled={allBusy} onClick={() => void store.getState().setAllPaused(false)}>
                Resume all jobs
              </Button>
            )}
          </Callout>
        </div>
      )}
      {allNote && (
        <p role="alert" className="px-4 py-2 type-hint text-[var(--color-status-error-soft)]">
          {allNote}
        </p>
      )}
      {groups.map((g) => (
        <div
          key={g.id}
          ref={(el) => {
            groupEls.current[g.id] = el
          }}
          data-jobs-workspace={g.id}
          className="scroll-my-6"
        >
          <div className="px-4 pt-3 pb-1 flex items-baseline gap-2">
            <span className="type-section uppercase tracking-wider text-[var(--color-text-muted)]">{g.label}</span>
            <span className="type-hint text-[var(--color-text-muted)]">
              {g.jobs.length} {g.jobs.length === 1 ? 'job' : 'jobs'}
            </span>
          </div>
          {g.jobs.map((job) => (
            <SettingsJobRow
              key={job.id}
              store={store}
              job={job}
              now={now}
              allPaused={paused}
              canManage={canManage}
              onOpen={(remove) => setSheet({ job, remove })}
            />
          ))}
        </div>
      ))}
    </SettingsGroup>
  )

  return (
    <div data-settings-id="jobs" className="flex flex-col h-full min-h-0 overflow-hidden">
      {header}
      <div className="flex-1 min-h-0 overflow-y-auto px-6 pt-5 pb-8">
        <div className={`${CONTENT_WIDTH} space-y-6`}>
          {listGroup}
          <RecentRuns runs={runs} now={now} onOpen={(r) => setSheet({ job: r.job, run: r.run.id })} />
        </div>
      </div>
      {sheet && (
        <JobSheet
          scope={scope}
          store={store}
          job={sheet.job}
          confirmRemove={sheet.remove === true}
          initialRun={sheet.run ?? null}
          workspacePath={sheetPath}
          onClose={() => setSheet(null)}
        />
      )}
    </div>
  )
}

function SettingsJobRow({
  store,
  job,
  now,
  allPaused,
  canManage,
  onOpen,
}: {
  store: JobsStore
  job: Job
  now: number
  allPaused: boolean
  canManage: boolean
  onOpen: (remove: boolean) => void
}): React.JSX.Element {
  const busy = useStore(store, (s) => !!s.busy[job.id])
  const note = useStore(store, (s) => s.notes[job.id] ?? null)
  const st = jobStatus(job, { allPaused, now })
  const running = st.tone === 'run'
  const stop = (e: React.SyntheticEvent): void => e.stopPropagation()
  return (
    <div
      role="button"
      tabIndex={0}
      data-job-row={job.name}
      data-k2-focus=""
      onClick={() => onOpen(false)}
      onKeyDown={(e) => {
        if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) {
          e.preventDefault()
          onOpen(false)
        }
      }}
      className={`relative px-4 py-3 cursor-pointer no-drag outline-none ${SETTING_LIST_ROW_HOVER}`}
    >
      <div className="flex items-start justify-between gap-6">
        <div className="min-w-0 flex-1">
          <p className="type-row truncate">
            <span className={`type-name ${job.enabled ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-muted)]'}`}>{job.name}</span>
          </p>
          <p className={SETTING_ROW_HINT}>
            <ScheduleWords job={job} />
          </p>
          <div className="type-hint mt-0.5 flex items-start gap-1.5 min-w-0" data-job-status={st.tone}>
            {running ? (
              <span aria-hidden="true" className="braille-spinner text-[11px] text-[var(--color-accent)] flex-shrink-0" />
            ) : st.glyph ? (
              <span className="flex-shrink-0 flex items-center h-[1lh]">
                <JobGlyph kind={st.glyph} size={13} />
              </span>
            ) : null}
            <span className="min-w-0">
              <span className={toneColor(st.tone)}>{st.lead}</span>
              {st.rest && <span className="text-[var(--color-text-muted)]"> · {st.rest}</span>}
            </span>
          </div>
          {note && (
            <p role="alert" data-job-note="" className="type-hint mt-1 text-[var(--color-status-error-soft)]">
              {note}
            </p>
          )}
        </div>
        {canManage && (
          <div className="flex items-center gap-2 flex-shrink-0" onClick={stop} onKeyDown={stop}>
            {running ? (
              <Button disabled={busy} onClick={() => void store.getState().stop(job)}>
                Stop
              </Button>
            ) : (
              <Button
                disabled={busy || allPaused || !job.enabled}
                title={runNowBlocked(job, allPaused)}
                onClick={() => void store.getState().runNow(job)}
              >
                Run now
              </Button>
            )}
            <OverflowMenu
              label={`More for ${job.name}`}
              items={[
                { id: 'logs', label: 'View logs', onSelect: () => onOpen(false) },
                { id: 'remove', label: 'Remove…', danger: true, onSelect: () => onOpen(true) },
              ]}
            />
            <Toggle
              size="sm"
              checked={job.enabled}
              disabled={busy}
              aria-label={`Run ${job.name} in ${job.workspace}`}
              title={job.enabled ? 'On: turn off to pause it' : 'Paused: turn on to resume it'}
              onChange={() => void store.getState().setEnabled(job, !job.enabled)}
            />
          </div>
        )}
      </div>
    </div>
  )
}

/** Every job's newest runs, newest first, from the list's own `runs`
 *  (`jobs/list?all=1&runs=20`: one request, re-read on `jobs_changed`). */
function recentRuns(jobs: Job[]): RecentRun[] {
  return jobs
    .flatMap((job) => (job.runs ?? []).map((run) => ({ run, job })))
    .sort((a, b) => Date.parse(b.run.startedAt) - Date.parse(a.run.startedAt))
    .slice(0, RUNS_SHOWN)
}

function RecentRuns({ runs, now, onOpen }: { runs: RecentRun[] | null | Error; now: number; onOpen: (r: RecentRun) => void }): React.JSX.Element {
  const [view, setView] = useState<'all' | 'problems'>('all')
  const list = Array.isArray(runs) ? runs : []
  const tone = (r: RecentRun): RunTone => runSummary(r.run, r.job).tone
  const problems = list.filter((r) => tone(r) === 'problem').length
  const shown = view === 'all' ? list : list.filter((r) => tone(r) === 'problem')
  const state =
    runs instanceof Error ? (
      <SettingsLoadState kind="error" title="Recent runs couldn’t load" detail={runs.message} testId="jobs-runs-error">
        {PRODUCT_NAME} couldn’t read the recent runs. Your jobs still run. Try again in a moment.
      </SettingsLoadState>
    ) : runs === null ? (
      <SettingsLoadState kind="loading" title="Loading recent runs…" testId="jobs-runs-loading" />
    ) : runs.length === 0 ? (
      <SettingsLoadState kind="empty" title="No runs yet" testId="jobs-runs-empty">
        Each time a job is due, what {PRODUCT_NAME} did shows here: ran, skipped or failed, and why.
      </SettingsLoadState>
    ) : undefined
  return (
    <SettingsGroup
      card
      title="Recent runs"
      hint={`What ${PRODUCT_NAME} did each time a job was due, newest first. Open a run to see why.`}
      action={
        list.length > 0 ? (
          <Segmented<'all' | 'problems'>
            aria-label="Show runs"
            value={view}
            onChange={setView}
            options={[
              { value: 'all', label: 'All' },
              { value: 'problems', label: problems > 0 ? `Problems (${problems})` : 'Problems' },
            ]}
          />
        ) : undefined
      }
      state={state}
      testId="jobs-runs"
    >
      {shown.length === 0 ? (
        <div className="px-4 py-6">
          <p className={SETTING_ROW_LABEL}>No problems</p>
          <p className={SETTING_ROW_HINT}>Every run in the last {list.length} ran or was skipped on purpose.</p>
        </div>
      ) : (
        <ul className="max-h-[32rem] overflow-y-auto divide-y divide-[var(--color-border)]" data-testid="jobs-runs-rows">
          {shown.map((r) => {
            const s = runSummary(r.run, r.job)
            return (
              <li key={r.run.id} data-job-run-row="" data-tone={s.tone}>
                <button
                  type="button"
                  data-k2-focus=""
                  onClick={() => onOpen(r)}
                  className={`group relative w-full grid grid-cols-[auto_minmax(0,1fr)_auto_auto] items-start gap-x-3 px-4 py-3 text-left no-drag cursor-pointer outline-none ${SETTING_LIST_ROW_HOVER}`}
                >
                  <span aria-hidden="true" className={`mt-1.5 inline-block h-2 w-2 flex-shrink-0 rounded-[var(--radius-status)] ${DOT[s.tone]}`} />
                  <span className="min-w-0">
                    <span className="block type-row text-[var(--color-text-primary)] truncate">
                      <span className="type-name">{r.job.name}</span>
                      <span className="text-[var(--color-text-secondary)]"> in {r.job.workspace}</span>
                    </span>
                    <span className={`block type-hint mt-0.5 ${s.tone === 'problem' ? 'text-[var(--color-status-error-soft)]' : 'text-[var(--color-text-secondary)]'}`}>
                      {s.text}
                    </span>
                  </span>
                  <span className="type-hint text-[var(--color-text-secondary)] tabular-nums whitespace-nowrap">
                    {runTimeLabel(r.run.slotAt ?? r.run.startedAt, now)}
                  </span>
                  <span aria-hidden="true" className="type-row text-[var(--color-text-muted)] group-hover:text-[var(--color-text-primary)]">
                    ›
                  </span>
                </button>
              </li>
            )
          })}
        </ul>
      )}
      <div className="px-4 py-2.5">
        <p className="type-hint text-[var(--color-text-secondary)]">
          {view === 'problems' ? `${shown.length} of the last ${list.length} runs` : `The last ${list.length} runs`}. Updates every few seconds.
        </p>
      </div>
    </SettingsGroup>
  )
}
