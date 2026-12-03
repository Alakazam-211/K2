import { useState, useEffect, useCallback, useMemo } from 'react'
import { invoke } from '@tauri-apps/api/core'
// Plan B — projects_update / workspaces_delete AND the daemon-data git
// reads/mutations (git_remove_worktree) are host-aware: route through
// the `/cli/*` HTTP layer (local OR remote). open_in_finder + the
// k2so_agents_*/inbox/workspace_relations host calls stay on Tauri
// invoke (host-only, out of scope).
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { useRoom, useRoomProjects, useRoomSupports, useRoomTabs } from '@/components/Room/RoomContext'
import { parseTrayList } from '@/components/AgentPane/inbox-browser'
import { usePageViewStore } from '@/stores/page-view'
import { openWikiOnRoomServer } from '@/lib/room-wiki-open'
import { isWebClient } from '@/lib/is-web'
import { showContextMenu } from '@/lib/context-menu'
import WorktreeDialog from '@/components/Sidebar/WorktreeDialog'
import { HeartbeatsPanel } from '@/components/HeartbeatsPanel/HeartbeatsPanel'
import { JobsPanel } from '@/components/JobsPanel/JobsPanel'
import { UrlsPortsSection } from './UrlsPortsSection'
import { AppsSection } from './AppsSection'
import { WorkspaceApiSection } from './WorkspaceApiSection'
import { ConnectedAgentsSection } from './ConnectedAgentsSection'
import { WorkspaceCompletionSoundBell } from './WorkspaceCompletionSoundToggle'
import { WorkspacePhonePushBell } from './WorkspacePhonePushToggle'
import { scopedKey } from '@/kessel/server-scope'
import { InboxIcon, WikiIcon } from '@/components/icons/K2Icons'
import { DRAWER_HEADER_GLYPH_PX } from './drawer-glyph'
import { DRAWER_SECTION_HEADER } from './drawer-section'
import { useTip } from '@/lib/tip'

// Phase 2.1c Item 2 — `WorkItem` interface removed. The badge fetch
// now uses `invoke<number>('k2_inbox_count', ...)` so the only
// renderer-side type that survived the migration is the count itself.

// ── Helpers ──────────────────────────────────────────────────────────────

// ── Component ────────────────────────────────────────────────────────────

export default function WorkspacePanel(): React.JSX.Element {
  const tip = useTip()
  // Home M3 — the drawer's room: its server, its tabs, its collapse keys.
  const room = useRoom()
  const [wsInboxCount, setWsInboxCount] = useState(0)
  const [showWorktreeDialog, setShowWorktreeDialog] = useState(false)

  // Use stable selectors — avoid creating new references on every store change
  // MS3: the room's shown project, from the room's own list (a pinned
  // room's project lives on its server).
  const activeProjectId = useRoomProjects(() => room.activeProjectId())
  const activeProject = useRoomProjects(useCallback((projects) => {
    const id = room.activeProjectId()
    return id ? projects.find((p) => p.id === id) ?? null : null
  }, [room]))
  const openAgentPane = useRoomTabs((s) => s.openAgentPane)
  // View Wiki: the Wiki page reads the window's server. A room on another
  // server switches the window there first (0.46.0, `lib/room-wiki-open.ts`),
  // so that server must have the wiki routes, and the web client (no
  // switcher) does not offer it.
  const roomHasWiki = useRoomSupports('wiki')
  const showWiki = room.isPrimary || (roomHasWiki && !isWebClient())

  // Worktrees section collapse state, persisted per-workspace.
  // Default OPEN — worktrees are the action surface for review work,
  // most users want them visible by default.
  const worktreesKey = activeProjectId
    ? scopedKey(room.scope, `worktrees.section-collapsed.${activeProjectId}`)
    : null
  const [worktreesOpen, setWorktreesOpen] = useState<boolean>(() => {
    if (!worktreesKey) return true
    return localStorage.getItem(worktreesKey) !== 'closed'
  })
  useEffect(() => {
    if (!worktreesKey) {
      setWorktreesOpen(true)
      return
    }
    setWorktreesOpen(localStorage.getItem(worktreesKey) !== 'closed')
  }, [worktreesKey])
  const toggleWorktrees = useCallback((): void => {
    setWorktreesOpen((cur) => {
      const next = !cur
      if (worktreesKey) localStorage.setItem(worktreesKey, next ? 'open' : 'closed')
      return next
    })
  }, [worktreesKey])

  // Heartbeat data is fetched + polled by HeartbeatsPanel via its own
  // store; we no longer duplicate that fetch here.
  const activeProjectPath = activeProject?.path
  useEffect(() => {
    if (!activeProjectId || !activeProjectPath) return
    let cancelled = false
    const load = async (): Promise<void> => {
      // Phase 2.1c Item 2 — workspace inbox primitive count endpoint
      // (replaces the legacy `k2so_agents_workspace_inbox_list` whose
      // full-payload fetch was wasted bandwidth for a sidebar badge).
      // MS67: `k2_inbox_count` counts THIS computer's inbox. In a room on
      // another server, count THAT server's workspace inbox (`inbox/list`,
      // the same read the room's Inbox tab makes).
      if (!room.localCommands) {
        try {
          const raw = await daemonCliGet<unknown>(room.scope, 'inbox/list', { project: activeProjectPath })
          if (!cancelled) setWsInboxCount(parseTrayList(raw).length)
        } catch {
          if (!cancelled) setWsInboxCount(0)
        }
        return
      }
      try {
        const count = await invoke<number>('k2_inbox_count', { projectPath: activeProjectPath })
        if (!cancelled) setWsInboxCount(count)
      } catch { if (!cancelled) setWsInboxCount(0) }
    }
    load()
    const interval = setInterval(load, 30000) // 30s, not 15s — reduce IPC chatter
    return () => { cancelled = true; clearInterval(interval) }
  }, [activeProjectId, activeProjectPath, room])

  const agentMode = activeProject?.agentMode || 'off'
  const workspaces = activeProject?.workspaces ?? []
  // Filter to only worktree workspaces (not the main workspace)
  const worktrees = useMemo(() =>
    workspaces.filter((ws) => ws.worktreePath && ws.type !== 'main'),
    [workspaces]
  )

  if (!activeProject) {
    return (
      <div className="h-full flex items-center justify-center p-4">
        <p className="text-[10px] text-[var(--color-text-muted)] text-center">
          No workspace selected
        </p>
      </div>
    )
  }

  return (
    <div className="h-full min-h-0 flex flex-col overflow-hidden">
      {/* ── Status ── The agent's name, handle, picture and color live on
          the Agent drawer tab (0.46.0). Here: View Wiki on the left, the
          phone push toggle and the completion bell on the right (Rosson
          2026-10-16). The block spans the drawer: View Wiki and View Inbox
          carry the drawer's one left inset (px-3) themselves, so their
          icons start at the section headers' chevrons and their hover bands
          reach the drawer's edge; the row's pr-3 keeps the bells where
          they were. */}
      <div className="flex-shrink-0 py-2 border-b border-[var(--color-border)]">
        <div className="flex items-center gap-1.5 pr-3" data-testid="workspace-panel-header">
          {/* Workspace knowledge base / brain map (prd-workspace-kb). The Wiki
              page reads the window's server (MS3: B's path means nothing on
              A), so in a room on another server the click switches the
              window to that server, then opens this workspace's Wiki. */}
          {showWiki && (
            <button
              type="button"
              className="flex items-center gap-1.5 px-3 py-1 hover:bg-[var(--color-bg-elevated)] transition-colors cursor-pointer no-drag"
              onClick={() => {
                if (room.isPrimary) usePageViewStore.getState().openWiki(activeProject.path)
                else openWikiOnRoomServer(room.scope.hostKey, activeProject)
              }}
              title={tip(room.isPrimary
                ? 'Open the workspace knowledge base graph'
                : `Switch this window to ${room.scope.label} and open the workspace knowledge base graph`)}
            >
              <WikiIcon size={DRAWER_HEADER_GLYPH_PX} className="text-[var(--color-accent)] flex-shrink-0" />
              <span className="text-[11px] text-[var(--color-text-primary)]">View Wiki</span>
            </button>
          )}
          <div className="ml-auto flex items-center gap-1" data-testid="workspace-panel-bell">
            <WorkspacePhonePushBell project={activeProject} />
            <WorkspaceCompletionSoundBell project={activeProject} />
          </div>
        </div>

        {/* Off mode inbox shortcut — navigation affordance when the
            workspace has undelegated inbox items. */}
        {agentMode === 'off' && wsInboxCount > 0 && (
          <div
            className="mt-2 flex items-center gap-1.5 px-3 py-1.5 hover:bg-[var(--color-bg-elevated)] transition-colors cursor-pointer"
            onClick={() => openAgentPane('__workspace__', activeProject.path)}
          >
            <InboxIcon size={DRAWER_HEADER_GLYPH_PX} className="text-[var(--color-accent)] flex-shrink-0" />
            <span className="text-[11px] text-[var(--color-text-primary)]">View Inbox</span>
          </div>
        )}
      </div>

      {showWorktreeDialog && (
        <WorktreeDialog
          projectId={activeProject.id}
          projectPath={activeProject.path}
          open={true}
          onClose={() => setShowWorktreeDialog(false)}
          room={room}
        />
      )}

      {/* One scrollbar for the whole drawer body. Heartbeats / Published /
          API used to sit above a worktrees-only overflow-y-auto, so when
          those sections grew the panel clipped with nothing to scroll. */}
      <div className="flex-1 min-h-0 overflow-y-auto">
      {/* ── Heartbeats ── HeartbeatsPanel renders its own full-width
          collapsible header (matching the Worktrees pattern below)
          and a content area, both with their own border-b dividers
          that span edge-to-edge. */}
      <HeartbeatsPanel />

      {/* ── Jobs ── its own section under Heartbeats (K2 Design's
          placement); hidden when the workspace has no jobs. */}
      <JobsPanel />

      {/* ── Connected Agents (present connections only) ── */}
      <ConnectedAgentsSection projectId={activeProject.id} />

      {/* ── Apps ── the Apps this agent maintains, above what it publishes */}
      <AppsSection projectId={activeProject.id} />

      {/* ── Published ── (collapsible; daemon-owned hosted services +
          leftover BYO nested URLs, live via publish_services_changed /
          tunnel_subdomains_changed) */}
      <UrlsPortsSection projectId={activeProject.id} />

      <WorkspaceApiSection project={activeProject} />

      {/* ── Worktrees ── (collapsible; chevron toggles, count badge
          and new-worktree button stay clickable via stopPropagation) */}
      <button
        onClick={toggleWorktrees}
        className={DRAWER_SECTION_HEADER}
        title={tip(worktreesOpen ? 'Collapse Worktrees' : 'Expand Worktrees')}
      >
        <span className="flex items-center gap-1.5 text-[11px] text-[var(--color-text-secondary)]">
          <svg
            className={`w-2 h-2 text-[var(--color-text-muted)] transition-transform ${worktreesOpen ? 'rotate-90' : ''}`}
            viewBox="0 0 8 8"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M2 1 L6 4 L2 7" />
          </svg>
          {/* Same branch-fork glyph used on each worktree row below
              (line ~466). Tinted blue (accent) here so the section
              header matches the Heartbeats EKG-pulse icon's visual
              weight. Items in the list keep the muted variant. */}
          <svg
            className="w-3 h-3 text-[var(--color-accent)] flex-shrink-0"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.3"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <circle cx="4" cy="4" r="1.5" />
            <circle cx="12" cy="4" r="1.5" />
            <circle cx="4" cy="12" r="1.5" />
            <path d="M4 5.5v5M4 8h6c1.1 0 2-.9 2-2v-.5" />
          </svg>
          Worktrees
          {worktrees.length > 0 && (
            <span className="text-[9px] tabular-nums font-medium px-1 py-0.5 bg-[var(--color-wash-1)] text-[var(--color-text-muted)]">
              {worktrees.length}
            </span>
          )}
        </span>
        <span
          onClick={(e) => {
            e.stopPropagation()
            setShowWorktreeDialog(true)
          }}
          className="w-5 h-5 flex items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-2)] transition-colors no-drag cursor-pointer"
          title={tip('New worktree')}
        >
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.5">
            <line x1="5" y1="1" x2="5" y2="9" />
            <line x1="1" y1="5" x2="9" y2="5" />
          </svg>
        </span>
      </button>

      {worktreesOpen && (
        worktrees.length === 0 ? (
          <div className="p-3">
            <p className="text-[10px] text-[var(--color-text-muted)]">
              No worktrees open. Click + to create one or let the manager delegate work.
            </p>
          </div>
        ) : (
          worktrees.map((ws) => {
            // Strip agent/<name>/ prefix from display name
            const displayName = ws.name?.replace(/^agent\/[^/]+\//, '') || ws.branch || 'worktree'
            // Check if this was created by our agent system
            const agentMatch = ws.name?.match(/^agent\/([^/]+)\//)
            const agentTemplate = agentMatch?.[1]

            return (
              <WorktreeRow
                key={ws.id}
                workspaceId={ws.id}
                projectId={activeProject.id}
                projectPath={activeProject.path}
                worktreePath={ws.worktreePath}
                displayName={displayName}
                branch={ws.branch}
                agentTemplate={agentTemplate}
              />
            )
          })
        )
      )}
      </div>
    </div>
  )
}

// ── WorktreeRow ──────────────────────────────────────────────────────────

function WorktreeRow({
  workspaceId,
  projectId,
  projectPath,
  worktreePath,
  displayName,
  branch,
  agentTemplate,
}: {
  workspaceId: string
  projectId: string
  projectPath: string
  worktreePath: string | null
  displayName: string
  branch: string | null
  agentTemplate?: string
}): React.JSX.Element {
  const room = useRoom()
  const openAgentPane = useRoomTabs((s) => s.openAgentPane)
  const tabTitle = displayName || branch || 'Worktree'

  const handleContextMenu = useCallback(async (e: React.MouseEvent) => {
    e.preventDefault()
    e.stopPropagation()

    const menuItems = [
      { id: 'open', label: 'Open' },
      ...(room.localCommands ? [{ id: 'open-finder', label: 'Show in Finder' }] : []),
      { id: 'separator-1', label: '', type: 'separator' },
      { id: 'close', label: 'Close Worktree' },
      { id: 'recycle', label: 'Recycle Worktree' },
    ]

    const clickedId = await showContextMenu(menuItems)

    if (clickedId === 'open') {
      openAgentPane(`__wt:${workspaceId}`, projectPath, tabTitle)
    } else if (clickedId === 'open-finder' && worktreePath) {
      await invoke('projects_open_in_finder', { path: worktreePath })
    } else if (clickedId === 'close') {
      // Remove from DB, keep files on disk
      await daemonCliPost(room.scope, 'workspaces/delete', { id: workspaceId })
      // Optimistic removal from the window's store — only for the window's
      // own room (a room on another server hears its projects_changed).
      if (room.isPrimary) {
        const state = useProjectsStore.getState()
        const updated = state.projects.map((p) => {
          if (p.id !== projectId) return p
          return { ...p, workspaces: p.workspaces.filter((ws) => ws.id !== workspaceId) }
        })
        useProjectsStore.setState({ projects: updated })
      }
    } else if (clickedId === 'recycle') {
      // Remove git worktree from disk + remove from DB
      try {
        if (worktreePath) {
          await daemonCliPost(room.scope, 'git/remove-worktree', {
            projectPath,
            worktreePath,
            workspaceId,
          })
        } else {
          await daemonCliPost(room.scope, 'workspaces/delete', { id: workspaceId })
        }
      } catch {
        // If git remove fails, just delete the record
        await daemonCliPost(room.scope, 'workspaces/delete', { id: workspaceId })
      }
      // Optimistic removal from the window's store — only for the window's
      // own room (a room on another server hears its projects_changed).
      if (room.isPrimary) {
        const state = useProjectsStore.getState()
        const updated = state.projects.map((p) => {
          if (p.id !== projectId) return p
          return { ...p, workspaces: p.workspaces.filter((ws) => ws.id !== workspaceId) }
        })
        useProjectsStore.setState({ projects: updated })
      }
    }
  }, [workspaceId, projectId, projectPath, worktreePath, openAgentPane, tabTitle, room])

  return (
    <div
      className="px-3 py-2 border-b border-[var(--color-border)] last:border-b-0 hover:bg-[var(--color-bg-elevated)] transition-colors cursor-pointer"
      onClick={() => openAgentPane(`__wt:${workspaceId}`, projectPath, tabTitle)}
      onContextMenu={handleContextMenu}
    >
      <div className="flex items-center gap-2">
        <svg className="w-3.5 h-3.5 text-[var(--color-text-muted)] flex-shrink-0 opacity-60" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
          <circle cx="4" cy="4" r="1.5" />
          <circle cx="12" cy="4" r="1.5" />
          <circle cx="4" cy="12" r="1.5" />
          <path d="M4 5.5v5M4 8h6c1.1 0 2-.9 2-2v-.5" />
        </svg>
        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-1.5">
            <span className="text-xs text-[var(--color-text-primary)] truncate">{displayName}</span>
            {agentTemplate && (
              <span className="text-[9px] font-medium text-[var(--color-text-muted)] bg-[var(--color-wash-1)] px-1 py-0.5 flex-shrink-0">
                {agentTemplate}
              </span>
            )}
          </div>
          {branch && (
            <div className="text-[10px] text-[var(--color-text-muted)] truncate">{branch}</div>
          )}
        </div>
      </div>
    </div>
  )
}
