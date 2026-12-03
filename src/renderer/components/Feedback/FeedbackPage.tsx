// The Tickets page — the full-page agent→human ask queue
// (prd-agent-feedback-notifications §6 F2; 0.43.2 quick redesign).
//
// A fixed inset view over the app, opened from the top-bar Tickets tab
// (useFeedbackStore), with its own draggable top bar. It is a page tab like
// Projects: no close button, and Esc never navigates away (the board's Esc
// only clears an open ticket). Leave it with another tab. The list reads
// `/cli/feedback/list-all?all=1` (feedback-api) and stays live via the
// store's `revision` (bumped by the feedback:* listeners), read once per
// burst of events — no polling.
// After its first visit the page stays mounted, hidden while another page
// or Settings is up (KeptPageContext): the board, its search and the open
// ticket are where you left them, and the list refreshes on return.
//
// The board itself (narrow list + brief-first detail + chat rail) is the
// shared TicketBoard; this page adds the workspace/project filter (§6.6)
// beside the board's search. `TicketsPageBoard` is that board with its data
// and filter, without the page's top bar: Zen's Tickets view draws it too.

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useProjectsStore } from '@/stores/projects'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { useFeedbackStore } from '@/stores/feedback'
import ServerSwitcher from '@/components/TopBar/ServerSwitcher'
import PageTabs from '@/components/TopBar/PageTabs'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import { topBarLeftClusterMinWidth, TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import K2MarkButton from '@/components/TopBar/K2MarkButton'
import TopBarUtilities from '@/components/TopBar/TopBarUtilities'
import { Surface } from '@/components/ui'
import { fetchAllFeedback, isUnlinked, type FeedbackListRow } from './feedback-api'
import {
  parseProjectFilter,
  rowsForWorkspaceFilter,
  UNLINKED_FILTER_VALUE,
  WorkspaceFilterDropdown,
} from './WorkspaceFilterDropdown'
import { fetchProjectGroupShow } from '@/components/Projects/projects-api'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { primaryScope } from '@/kessel/server-scope'
import { TicketBoard } from './TicketBoard'
import { useCoalescedRefetch } from './useCoalescedRefetch'
import { keepUnchangedRows } from './ticket-row-reuse'
import { KeptPageScope, useKeptPage } from '@/contexts/KeptPageContext'
import { modeForSpot, useHomeServerNav, useNavModeStore } from '@/stores/nav-mode'
import { HomeTicketsView } from './HomeTicketsView'
import { useConnectHostStore } from '@/stores/connect-host'
import { openableHosts } from '@/lib/voice-chat-only'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'

// The card + its pieces moved to TicketCard.tsx; re-exported for callers.
export { FeedbackCard, SectionHeader, cardAssigneeNames } from './TicketCard'

const TOPBAR_HEIGHT = TOPBAR_HEIGHT_CSS

/** The Tickets page's board data: the list (live on the store's
 *  `revision`) and the workspace/project filter. Reads while `active`;
 *  the list and the filter survive `active` going false while the caller
 *  stays mounted (the page hidden and shown again), and the list is read
 *  again when it comes back. */
export interface TicketsPageData {
  rows: FeedbackListRow[] | null
  scoped: FeedbackListRow[] | null
  error: string | null
  revision: number
  onMutated(): void
  /** Load the list again after it failed. */
  retry(): Promise<void>
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  workspaceFilter: string
  setWorkspaceFilter(value: string): void
  hasUnlinked: boolean
}

export function useTicketsPageData(active: boolean): TicketsPageData {
  const isOpen = active
  const revision = useFeedbackStore((s) => s.revision)
  const projects = useProjectsStore((s) => s.projects)

  const [rows, setRows] = useState<FeedbackListRow[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  // Workspace filter — a workspace id, `project:<groupId>` (§6.6), or 'all'.
  const [workspaceFilter, setWorkspaceFilter] = useState<string>('all')
  const [projectMemberIds, setProjectMemberIds] = useState<Set<string> | null>(null)

  const loadList = useCallback(async (): Promise<void> => {
    try {
      const data = await fetchAllFeedback(
        useProjectsStore.getState().projects.map((p) => ({ id: p.id, name: p.name, path: p.path })),
      )
      setRows((prev) => keepUnchangedRows(prev, data))
      setError(null)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
      setRows((prev) => prev ?? [])
    }
  }, [])

  // Fetch while open: on open, and once per burst of feedback events
  // (revision). A projects change doesn't read the list again: rows carry
  // their workspace, and the board looks up the rest locally. Only an older
  // server, whose list is one read per workspace, reads again when the set
  // of workspaces changes.
  useCoalescedRefetch(isOpen, revision, () => void loadList())
  const fanOutKey = useProjectsStore((s) =>
    primaryScope().serverSupports('tickets-list-all') ? '' : s.projects.map((p) => `${p.id} ${p.path}`).join('\n'),
  )
  const lastFanOutKey = useRef(fanOutKey)
  useEffect(() => {
    if (fanOutKey === lastFanOutKey.current) return
    lastFanOutKey.current = fanOutKey
    // Hidden: showing the page reads the list anyway.
    if (isOpen) void loadList()
  }, [isOpen, fanOutKey, loadList])

  // Resolve the selected project filter's membership (§6.6), refreshed on
  // project-group events. A failed resolve logs and leaves the set null.
  const pgRevision = useProjectGroupsStore((s) => s.revision)
  const projectFilterId = parseProjectFilter(workspaceFilter)
  useEffect(() => {
    if (projectFilterId === null) {
      setProjectMemberIds(null)
      return
    }
    // Hidden: keep the last set, so the filtered list stays as it was.
    if (!isOpen) return
    let cancelled = false
    fetchProjectGroupShow(primaryScope(), projectFilterId)
      .then((show) => {
        if (cancelled) return
        setProjectMemberIds(new Set(show.members.map((m) => m.workspaceId)))
      })
      .catch((err) => {
        if (cancelled) return
        console.warn('[feedback] project-filter membership resolve failed:', err)
        setProjectMemberIds(null)
      })
    return () => {
      cancelled = true
    }
  }, [isOpen, projectFilterId, pgRevision])

  const scoped = useMemo(
    () => (rows ? rowsForWorkspaceFilter(rows, workspaceFilter, projectMemberIds) : null),
    [rows, workspaceFilter, projectMemberIds],
  )

  // "Workspace removed" is offered only while such rows exist; once the
  // last one is gone, an active unlinked filter falls back to All.
  const hasUnlinked = useMemo(() => (rows ?? []).some(isUnlinked), [rows])
  useEffect(() => {
    if (rows !== null && workspaceFilter === UNLINKED_FILTER_VALUE && !hasUnlinked) {
      setWorkspaceFilter('all')
    }
  }, [rows, workspaceFilter, hasUnlinked])

  const onMutated = useCallback((): void => {
    void loadList()
    void useFeedbackStore.getState().refreshWaitingCount()
  }, [loadList])

  return { rows, scoped, error, revision, onMutated, retry: loadList, projects, workspaceFilter, setWorkspaceFilter, hasUnlinked }
}

/** The board (list + filter + detail) over `useTicketsPageData`. */
export function TicketsPageBoardView({ data }: { data: TicketsPageData }): React.JSX.Element {
  return (
    <TicketBoard
      rows={data.scoped}
      allRows={data.rows}
      error={data.error}
      revision={data.revision}
      onMutated={data.onMutated}
      onRetry={data.retry}
      extraFilter={
        <WorkspaceFilterDropdown
          projects={data.projects}
          value={data.workspaceFilter}
          onChange={data.setWorkspaceFilter}
          showUnlinked={data.hasUnlinked}
        />
      }
    />
  )
}

/** The Tickets page's board without the page's top bar (Zen's Tickets view). */
export function TicketsPageBoard(): React.JSX.Element {
  return <TicketsPageBoardView data={useTicketsPageData(true)} />
}

/** Is the Tickets page Home's (across servers) right now? Only with the
 *  Home | Server bar on, more than one server (the bar has its toggle), and
 *  the window in Home mode. */
export function useHomeTicketsMode(): boolean {
  const homeServerNav = useHomeServerNav()
  const mode = useNavModeStore((s) => modeForSpot('feedback', s.mode))
  const oneServer = useConnectHostStore((s) => openableHosts(s.hosts).length === 0)
  return homeServerNav && !oneServer && mode === 'home'
}

export default function FeedbackPage(): React.JSX.Element | null {
  const isOpen = useFeedbackStore((s) => s.isOpen)
  const kept = useKeptPage(isOpen)
  // Home mode: your tickets on every server (HomeTicketsView); Server
  // mode: this server's full board, as today.
  const homeMode = useHomeTicketsMode()
  const data = useTicketsPageData(kept.live && !homeMode)
  if (!kept.mounted) return null

  return (
    <KeptPageScope live={kept.live}>
    <div
      className="fixed inset-[var(--inset-window)] z-50 flex flex-col bg-[var(--color-bg)]"
      style={kept.visible ? undefined : { display: 'none' }}
      aria-hidden={!kept.visible}
    >
      {/* Top bar — traffic-light spacer + wordmark, draggable. */}
      <Surface
        role2="surface" data-chrome="bar"
        bordered={false}
        className="flex items-center border-b border-[var(--color-border)] px-3 select-none flex-shrink-0"
        onMouseDown={titleBarDragOnMouseDown}
        onDoubleClick={titleBarOnDoubleClick}
        onContextMenu={titleBarOnContextMenu}
        style={{ height: TOPBAR_HEIGHT, minHeight: TOPBAR_HEIGHT }}
      >
        <div
          className="flex items-center flex-1 [&>*]:shrink-0"
          style={{ minWidth: topBarLeftClusterMinWidth(), gap: TRAFFIC_LIGHT_CLUSTER_GAP_PX }}
        >
          <DesktopChromeLeft />
          <K2MarkButton />
          <PageTabs />
          <ServerSwitcher />
        </div>

        <DesktopChromeRight>
          <TopBarUtilities />
        </DesktopChromeRight>
      </Surface>

      {homeMode ? <HomeTicketsView /> : <TicketsPageBoardView data={data} />}
      <div
        data-toast-host="feedback"
        className="pointer-events-none overflow-hidden"
        style={{ position: 'absolute', top: TOPBAR_HEIGHT, right: 0, bottom: 0, left: 0, zIndex: 40 }}
      />
    </div>
    </KeptPageScope>
  )
}
