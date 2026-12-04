import { useEffect, useMemo, useState } from 'react'
import { useStore } from 'zustand'
import { useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { useSettingsStore } from '@/stores/settings'
import { ClockIcon } from '@/components/icons/K2Icons'
import { SectionManageCog } from '@/components/WorkspacePanel/SectionManageCog'
import { DRAWER_SECTION_HEADER } from '@/components/WorkspacePanel/drawer-section'
import { scopedKey } from '@/kessel/server-scope'
import { Callout, OverflowMenu, Toggle } from '@/components/ui'
import { JOBS_UI_FEATURE, type Job } from '@/lib/jobs-api'
import { jobStatus, runNowBlocked, whenLabel, whoLabel } from '@/lib/job-words'
import { anyJobRunning, jobsStoreFor, type JobsStore } from '@/stores/jobs'
import { JobGlyph, toneColor } from '@/components/Jobs/JobGlyph'
import { JobSheet, ScheduleWords } from '@/components/Jobs/JobSheet'
import { useNow } from '@/components/Jobs/useNow'
import { useTip } from '@/lib/tip'

/**
 * The drawer's Jobs section (K2 Design, jobs-beside-heartbeats, as placed
 * by the owner): its own collapsible section under Heartbeats, with the clock,
 * a count and a cog that opens Settings → Logs → Jobs. Hidden when the
 * workspace has no jobs (and on a server without `jobs-ui-v1`). Collapsed
 * state is kept per workspace, as Heartbeats does. A Member sees the rows
 * and opens the sheet, with no switch, Run now, ⋯ or Resume all.
 */
export function JobsPanel(): React.JSX.Element | null {
  const tip = useTip()
  const room = useRoom()
  const projects = useRoomProjects((p) => p)
  const activeProjectId = useRoomProjects(() => room.activeProjectId())
  const project = useMemo(() => projects.find((p) => p.id === activeProjectId) ?? null, [projects, activeProjectId])
  const supported = room.scope.serverSupports(JOBS_UI_FEATURE)
  const store = useMemo(() => jobsStoreFor(room.scope, 'drawer'), [room.scope])

  const list = useStore(store, (s) => s.list)
  const loadedFor = useStore(store, (s) => s.loadedFor)

  const projectId = project?.id ?? null
  const projectPath = project?.path ?? null
  useEffect(() => {
    if (!supported || !projectId) {
      store.getState().clear()
      return
    }
    void store.getState().refresh(projectId)
    return store.getState().follow(projectId, projectPath)
  }, [supported, projectId, projectPath, store])

  const sectionKey = project ? scopedKey(room.scope, `jobs.section-collapsed.${project.id}`) : null
  const [open, setOpen] = useState<boolean>(() => !sectionKey || localStorage.getItem(sectionKey) !== 'closed')
  useEffect(() => {
    setOpen(!sectionKey || localStorage.getItem(sectionKey) !== 'closed')
  }, [sectionKey])

  if (!supported || !project || loadedFor !== project.id || !list || list.jobs.length === 0) return null

  const toggle = (): void => {
    const next = !open
    setOpen(next)
    if (sectionKey) localStorage.setItem(sectionKey, next ? 'open' : 'closed')
  }

  return (
    <div data-section="jobs">
      <button onClick={toggle} className={DRAWER_SECTION_HEADER} title={tip(open ? 'Collapse Jobs' : 'Expand Jobs')} aria-expanded={open}>
        <span className="flex items-center gap-1.5 text-[11px] text-[var(--color-text-secondary)]">
          <svg
            className={`w-2 h-2 text-[var(--color-text-muted)] transition-transform ${open ? 'rotate-90' : ''}`}
            viewBox="0 0 8 8"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M2 1 L6 4 L2 7" />
          </svg>
          <span className="text-[var(--color-accent)] flex items-center">
            <ClockIcon size={12} />
          </span>
          Jobs
          <span className="text-[9px] tabular-nums font-medium px-1 py-0.5 bg-[var(--color-wash-1)] text-[var(--color-text-muted)]" data-jobs-count="">
            {list.jobs.length}
          </span>
        </span>
        {/* Settings is about the window's server: no cog in a room on
            another server (as Heartbeats). */}
        {room.isPrimary && (
          <SectionManageCog title="Manage jobs" onClick={() => useSettingsStore.getState().openSettings('jobs', project.id)} />
        )}
      </button>
      {open && <JobsBody store={store} jobs={list.jobs} workspacePath={project.path} />}
    </div>
  )
}

function JobsBody({ store, jobs, workspacePath }: { store: JobsStore; jobs: Job[]; workspacePath: string }): React.JSX.Element {
  const room = useRoom()
  const list = useStore(store, (s) => s.list)
  const allBusy = useStore(store, (s) => s.allBusy)
  const allNote = useStore(store, (s) => s.allNote)
  const now = useNow(anyJobRunning(list))
  const [sheetFor, setSheetFor] = useState<{ job: Job; remove: boolean } | null>(null)
  const paused = list?.paused === true
  const canManage = list?.canManage === true
  const pausedAt = list?.pausedAt ? Date.parse(list.pausedAt) : null

  return (
    <div className="px-3 py-2 border-b border-[var(--color-border)] space-y-1">
      {paused && (
        <Callout tone="warn" data-jobs-paused="" className="space-y-1.5">
          <p>
            All jobs are paused, by {whoLabel(list?.pausedBy)}
            {pausedAt !== null && !Number.isNaN(pausedAt) ? ` at ${whenLabel(pausedAt, now)}` : ''}. None will run until an owner or admin resumes them.
          </p>
          {list?.canPauseAll && (
            <button
              type="button"
              disabled={allBusy}
              onClick={() => void store.getState().setAllPaused(false)}
              className="k2-focus px-3 py-0.5 text-[11px] border border-[var(--color-control-edge)] bg-[var(--color-bg-elevated)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] rounded-[var(--radius-field)] [box-shadow:var(--ring-field)] no-drag cursor-pointer disabled:opacity-50"
              data-k2-chamfer="control"
            >
              Resume all jobs
            </button>
          )}
          {allNote && <p role="alert">{allNote}</p>}
        </Callout>
      )}
      <div className="space-y-0.5">
        {jobs.map((job) => (
          <JobRow key={job.id} store={store} job={job} now={now} allPaused={paused} canManage={canManage} onOpen={(remove) => setSheetFor({ job, remove })} />
        ))}
      </div>
      {sheetFor && (
        <JobSheet
          scope={room.scope}
          store={store}
          job={sheetFor.job}
          confirmRemove={sheetFor.remove}
          workspacePath={workspacePath}
          onClose={() => setSheetFor(null)}
        />
      )}
    </div>
  )
}

// The drawer's small buttons (the heartbeat rows' size). k2-focus and the
// control chamfer (set on each button) give them the app's keyboard ring and
// Terminal's cut corners, as the Settings buttons have.
const XS_BUTTON =
  'k2-focus px-2 h-[18px] text-[9px] font-medium border border-[var(--color-control-edge)] bg-[var(--color-bg-elevated)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] rounded-[var(--radius-field)] [box-shadow:var(--ring-field)] no-drag cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed flex-shrink-0'

export function JobRow({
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
  /** Open the job's sheet (`remove`: with Remove's confirm showing). */
  onOpen: (remove: boolean) => void
}): React.JSX.Element {
  const tip = useTip()
  const busy = useStore(store, (s) => !!s.busy[job.id])
  const note = useStore(store, (s) => s.notes[job.id] ?? null)
  const st = jobStatus(job, { allPaused, now })
  const running = !allPaused && st.tone === 'run'
  const stop = (e: React.SyntheticEvent): void => e.stopPropagation()
  return (
    <div
      role="button"
      tabIndex={0}
      onClick={() => onOpen(false)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault()
          onOpen(false)
        }
      }}
      data-job-row={job.name}
      data-k2-focus=""
      className="relative w-full px-1 py-1 flex flex-col text-left hover:bg-[var(--color-wash-1)] cursor-pointer no-drag transition-colors outline-none"
    >
      {/* The name and its schedule share a line while they fit; a narrow
          drawer puts the schedule under the name rather than cutting it. */}
      <div className="flex flex-wrap items-baseline gap-x-2 min-w-0">
        {running && <span aria-hidden="true" className="braille-spinner text-[10px] text-[var(--color-accent)] flex-shrink-0" />}
        <span className={`text-[11px] font-mono break-all ${job.enabled ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-muted)]'}`}>{job.name}</span>
        <ScheduleWords job={job} className="text-[9px] text-[var(--color-text-muted)]" />
      </div>
      {/* The status wraps: at 260px "Skipped 3:30 PM: the last run was
          still going" is two lines, never an ellipsis. */}
      <div className="flex items-start gap-1 pt-0.5 text-[9px] min-w-0" data-job-status={st.tone}>
        {st.glyph && (
          <span className="flex-shrink-0 flex items-center h-[1lh]">
            <JobGlyph kind={st.glyph} />
          </span>
        )}
        <span className="min-w-0">
          <span className={toneColor(st.tone)}>{st.lead}</span>
          {st.rest && <span className="text-[var(--color-text-muted)]"> · {st.rest}</span>}
        </span>
      </div>
      {note && (
        <span role="alert" data-job-note="" className="text-[9px] text-[var(--color-status-error-soft)] pt-0.5">
          {note}
        </span>
      )}
      {canManage && (
        <div className="flex items-center justify-between gap-2 pt-1" onClick={stop} onKeyDown={stop}>
          <Toggle
            size="sm"
            checked={job.enabled}
            disabled={busy}
            aria-label={`Run ${job.name}`}
            title={job.enabled ? 'On: turn off to pause it' : 'Paused: turn on to resume it'}
            onChange={() => void store.getState().setEnabled(job, !job.enabled)}
          />
          <div className="flex items-center gap-1.5">
            {running ? (
              <button type="button" className={XS_BUTTON} data-k2-chamfer="control" disabled={busy} onClick={() => void store.getState().stop(job)}>
                Stop
              </button>
            ) : (
              <button
                type="button"
                className={XS_BUTTON}
                data-k2-chamfer="control"
                disabled={busy || allPaused || !job.enabled}
                title={tip(runNowBlocked(job, allPaused))}
                onClick={() => void store.getState().runNow(job)}
              >
                Run now
              </button>
            )}
            <OverflowMenu
              label={`More for ${job.name}`}
              renderTrigger={(t) => (
                <button type="button" {...t} className={XS_BUTTON} data-k2-chamfer="control" aria-label={`More for ${job.name}`} title={tip('More')}>
                  <svg width="12" height="12" viewBox="0 0 14 14" fill="currentColor" aria-hidden="true">
                    <circle cx="3" cy="7" r="1.2" />
                    <circle cx="7" cy="7" r="1.2" />
                    <circle cx="11" cy="7" r="1.2" />
                  </svg>
                </button>
              )}
              items={[
                { id: 'logs', label: 'View logs', onSelect: () => onOpen(false) },
                { id: 'remove', label: 'Remove…', danger: true, onSelect: () => onOpen(true) },
              ]}
            />
          </div>
        </div>
      )}
    </div>
  )
}
