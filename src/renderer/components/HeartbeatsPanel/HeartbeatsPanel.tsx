import { useEffect, useMemo, useState } from 'react'
import { useStore } from 'zustand'
import { useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { useSettingsStore } from '@/stores/settings'
import type { HeartbeatEntry } from '@/stores/heartbeat-sessions'
import { IconAutonomous } from '@/components/icons/IconAutonomous'
import { HeartbeatEntryRow } from './HeartbeatEntry'
import { RemindersList } from './RemindersList'
import { SectionManageCog } from '@/components/WorkspacePanel/SectionManageCog'
import { DRAWER_SECTION_HEADER } from '@/components/WorkspacePanel/drawer-section'
import { scopedKey } from '@/kessel/server-scope'
import { useTip } from '@/lib/tip'

/**
 * Heartbeats section — workspace-scoped audit surface for scheduled
 * heartbeat chat sessions. Mounted inside `WorkspacePanel` for the
 * active workspace. Always visible (workspace types are retiring).
 *
 * Sections:
 *   - Live      : PTY currently running (braille spinner indicator)
 *   - Resumable : has a saved session_id, no live PTY (filled dot)
 *   - Scheduled : configured but never fired (hollow dot)
 *   - Archived  : collapsed by default, persisted per-workspace
 *
 * Header carries the same EKG pulse as the Active-bar autonomous
 * badge (`IconAutonomous`) and a settings cog that
 * opens Settings → Heartbeats for full CRUD. Empty / off-mode state
 * shows guidance text rather than disappearing entirely so the
 * section never looks broken.
 */
export function HeartbeatsPanel(): React.JSX.Element {
  const tip = useTip()
  // Home M4 (MS14): the room's project, from its own list, and the room's
  // own heartbeat store on its server.
  const room = useRoom()
  const heartbeats = room.heartbeats
  const projects = useRoomProjects((p) => p)
  const activeProjectId = useRoomProjects(() => room.activeProjectId())
  const project = useMemo(
    () => projects.find((p) => p.id === activeProjectId) ?? null,
    [projects, activeProjectId],
  )
  const projectPath = project?.path ?? null

  const active = useStore(heartbeats, (s) => s.active)
  const archived = useStore(heartbeats, (s) => s.archived)
  const loadedFor = useStore(heartbeats, (s) => s.loadedFor)
  const lastError = useStore(heartbeats, (s) => s.lastError)
  const refresh = useStore(heartbeats, (s) => s.refresh)
  const clear = useStore(heartbeats, (s) => s.clear)

  // Initial snapshot on workspace switch. Liveness then comes from the
  // daemon's `heartbeat_state_changed` broadcast (push-primary, #677.1);
  // against an older/remote daemon that doesn't emit it we keep the 5s
  // poll fallback so the live-dot still converges.
  useEffect(() => {
    if (!projectPath) {
      clear()
      heartbeats.unsubscribeLive()
      return
    }
    refresh(projectPath)
    if (room.scope.serverSupports('daemon-broadcasts')) {
      heartbeats.subscribeLive(projectPath)
      return () => heartbeats.unsubscribeLive()
    }
    const t = setInterval(() => refresh(projectPath), 5000)
    return () => clearInterval(t)
  }, [projectPath, refresh, clear, heartbeats, room])

  // Per-workspace localStorage key for the Archived section's collapse
  // state. Strictly tied to project.id (not path or undefined) so the
  // user's "I always collapse archived for project X" preference
  // survives workspace switches.
  const archivedKey = project
    ? scopedKey(room.scope, `heartbeats.archive-collapsed.${project.id}`)
    : null
  const [archivedOpen, setArchivedOpen] = useState<boolean>(() => {
    if (!archivedKey) return false
    return localStorage.getItem(archivedKey) === 'open'
  })
  // Reset to the new workspace's persisted value on switch.
  useEffect(() => {
    if (!archivedKey) {
      setArchivedOpen(false)
      return
    }
    setArchivedOpen(localStorage.getItem(archivedKey) === 'open')
  }, [archivedKey])

  // Whole-section collapse state, persisted per-workspace. Default
  // OPEN — most users expect to see their heartbeats at a glance.
  const sectionKey = project
    ? scopedKey(room.scope, `heartbeats.section-collapsed.${project.id}`)
    : null
  const [sectionOpen, setSectionOpen] = useState<boolean>(() => {
    if (!sectionKey) return true
    return localStorage.getItem(sectionKey) !== 'closed'
  })
  useEffect(() => {
    if (!sectionKey) {
      setSectionOpen(true)
      return
    }
    setSectionOpen(localStorage.getItem(sectionKey) !== 'closed')
  }, [sectionKey])

  if (!project) {
    return <></>
  }

  // Within each section (Resumable / Scheduled / Live), pin disabled
  // rows to the bottom — they don't fire on their own, so they're
  // visually de-prioritized. Stable sort preserves the store's
  // alphabetical order within each enabled / disabled group, and the
  // section grouping still reflects the heartbeat's actual state
  // (resumable stays resumable, just sorted last).
  // Defensive: store should always hold arrays, but a remote/host glitch
  // must never take down the whole SPA on spread during render.
  const sortedActive = (Array.isArray(active) ? active.slice() : []).sort(
    (a, b) => Number(b.row.enabled) - Number(a.row.enabled),
  )
  const live = sortedActive.filter((e) => e.state === 'live')
  const resumable = sortedActive.filter((e) => e.state === 'resumable')
  const scheduled = sortedActive.filter((e) => e.state === 'scheduled')
  const showingForLoadedProject = loadedFor === projectPath

  const toggleArchived = (): void => {
    const next = !archivedOpen
    setArchivedOpen(next)
    if (archivedKey) localStorage.setItem(archivedKey, next ? 'open' : 'closed')
  }

  const toggleSection = (): void => {
    const next = !sectionOpen
    setSectionOpen(next)
    if (sectionKey) localStorage.setItem(sectionKey, next ? 'open' : 'closed')
  }

  return (
    <div>
      {/* Header — full-width clickable collapse/expand bar. Same
          structural pattern as the Worktrees button below in
          WorkspacePanel: px-3 py-2, edge-to-edge bottom border so
          the divider runs the full width of the workspace panel. */}
      <button
        onClick={toggleSection}
        className={DRAWER_SECTION_HEADER}
        title={tip(sectionOpen ? 'Collapse Heartbeats' : 'Expand Heartbeats')}
      >
        <span className="flex items-center gap-1.5 text-[11px] text-[var(--color-text-secondary)]">
          <svg
            className={`w-2 h-2 text-[var(--color-text-muted)] transition-transform ${sectionOpen ? 'rotate-90' : ''}`}
            viewBox="0 0 8 8"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M2 1 L6 4 L2 7" />
          </svg>
          <IconAutonomous className="w-3 h-3 text-[var(--color-accent)]" />
          Heartbeats
          {/* Count badge — active (non-archived) only, matching the
              Worktrees count next to the Worktrees header below.
              Archived rows already live in their own collapsed
              section inside the panel; counting them here would
              inflate the visible "you have N heartbeats" cue. */}
          {active.length > 0 && (
            <span className="text-[9px] tabular-nums font-medium px-1 py-0.5 bg-[var(--color-wash-1)] text-[var(--color-text-muted)]">
              {active.length}
            </span>
          )}
        </span>
        {/* Workspace settings open about the WINDOW's server: not from a
            Home room on another server (plan decision 6: that server's
            own window manages them). */}
        {room.isPrimary && <SectionManageCog
          title="Manage heartbeats"
          onClick={() => {
            // Workspace settings → Heartbeats tab (`schedule`), not the
            // default Agent tab and not the global Heartbeats section.
            useSettingsStore.getState().openSettings('projects', project.id, 'schedule')
          }}
        />}
      </button>

      {sectionOpen && (
        <div className="px-3 py-2 border-b border-[var(--color-border)]">
      {!showingForLoadedProject ? (
        <div className="px-1 py-1 text-[10px] text-[var(--color-text-muted)]">Loading…</div>
      ) : lastError ? (
        // Surface the error rather than silently showing an empty state —
        // a broken Tauri command would otherwise render as "no heartbeats yet".
        <div className="px-1 py-1 text-[10px] text-[var(--color-status-error-soft)] leading-relaxed">
          Failed to load: {lastError}
        </div>
      ) : active.length === 0 && archived.length === 0 ? (
        <div className="px-1 py-1 text-[10px] text-[var(--color-text-muted)] leading-relaxed">
          No heartbeats yet.
        </div>
      ) : (
        <div className="space-y-1">
          {projectPath && <RemindersList scope={room.scope} projectPath={projectPath} manage={false} refreshKey={active} />}
          {/* Active sections — render in display priority order so live work
              sits at the top of the panel where it's most visible. */}
          {live.length > 0 && (
            <Section title="Live" entries={live} projectPath={projectPath ?? ''} />
          )}
          {resumable.length > 0 && (
            <Section title="Resumable" entries={resumable} projectPath={projectPath ?? ''} />
          )}
          {scheduled.length > 0 && (
            <Section title="Scheduled" entries={scheduled} projectPath={projectPath ?? ''} />
          )}
          {/* Archived section — collapsed by default, stays on disk for
              auditability of retired heartbeats. */}
          {archived.length > 0 && (
            <div>
              <button
                onClick={toggleArchived}
                className="w-full flex items-center gap-1.5 px-1 py-1 text-[9px] uppercase tracking-wider text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] cursor-pointer no-drag"
                title={tip(archivedOpen ? 'Collapse Archived' : 'Expand Archived')}
              >
                <svg
                  className={`w-2 h-2 transition-transform ${archivedOpen ? 'rotate-90' : ''}`}
                  viewBox="0 0 8 8"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <path d="M2 1 L6 4 L2 7" />
                </svg>
                <span>Archived ({archived.length})</span>
              </button>
              {archivedOpen && (
                <div className="space-y-0.5">
                  {archived.map((entry) => (
                    <HeartbeatEntryRow key={entry.row.id} entry={entry} projectPath={projectPath ?? ''} />
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      )}
        </div>
      )}
    </div>
  )
}

function Section({
  title,
  entries,
  projectPath,
}: {
  title: string
  entries: HeartbeatEntry[]
  projectPath: string
}): React.JSX.Element {
  return (
    <div>
      <div className="px-1 py-0.5 text-[9px] uppercase tracking-wider text-[var(--color-text-muted)]">
        {title}
      </div>
      <div className="space-y-0.5">
        {entries.map((entry) => (
          <HeartbeatEntryRow key={entry.row.id} entry={entry} projectPath={projectPath} />
        ))}
      </div>
    </div>
  )
}
