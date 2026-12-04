// Workspace Knowledge Base / brain map — full-page overlay
// (prd-workspace-kb-brain-map-and-publish §7.2).
//
// Pattern mirrors FeedbackPage / ProjectsPage: fixed-inset overlay with
// its own top bar (PageTabs + ServerSwitcher). Opened from the top bar's
// Wiki tab (the wiki of the workspace on screen, `lib/wiki-open.ts`), the
// drawer's View Wiki, or the nav menus. The header's workspace picker
// switches the wiki shown; its first row, "All of K2", is the server-wide
// `k2` map (every wiki on this server). The top bar's Wiki tab opens on it. Esc goes back to Home, then a second Esc closes and returns
// to the page it was opened from (W6).
//
// Three views (prd-wiki-3d-view-v1 §3.1, §12), switched in the header and
// kept per window: Wiki (the standard reading view: note list + note +
// "Linked from"), 2D graph, and 3D graph. Selection, search, the picker and
// every filter are WikiPage state, so they carry across all three.

import React, { Suspense, useCallback, useEffect, useMemo, useState } from 'react'
import { KeptPageScope, useKeptPage } from '@/contexts/KeptPageContext'
import remarkGfm from 'remark-gfm'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectsStore } from '@/stores/projects'
import { primaryRoom } from '@/stores/room'
import { useToastStore } from '@/stores/toast'
import ServerSwitcher from '@/components/TopBar/ServerSwitcher'
import PageTabs from '@/components/TopBar/PageTabs'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import { topBarLeftClusterMinWidth, TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import K2MarkButton from '@/components/TopBar/K2MarkButton'
import TopBarUtilities from '@/components/TopBar/TopBarUtilities'
import { Surface } from '@/components/ui'
import Markdown from '@/components/Markdown/Markdown'
import WikiGraph from './WikiGraph'
import WikiNoteList from './WikiNoteList'
import { WikiViewToggle } from './WikiViewToggle'
import { countWikiGraphNodes, localCenterIdFor, type WikiGraphOpts } from './wiki-graph-data'
import { wikiBacklinks } from './wiki-standard'
import type { WikiView } from '@/lib/wiki-view-pref'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import {
  fallbackToastCopy,
  NO_WEBGL2_TITLE,
  probeWiki3d,
  tooManyFor3d,
  type Wiki3dFallbackReason,
} from './wiki-3d-guard'
import type { WikiFocusRequest, WikiGraph3DProps } from './WikiGraph3D'
import { FocusGroupFilterDropdown } from './FocusGroupFilterDropdown'
import { WikiWorkspacePicker, WIKI_ALL_WORKSPACES, type WikiPickerWorkspace } from './WikiWorkspacePicker'
import {
  WorkspaceFilterDropdown,
  type FilterableWorkspace,
} from '@/components/Feedback/WorkspaceFilterDropdown'
import {
  fetchWikiIndex,
  fetchWikiNote,
  fetchWikiServeStatus,
  preprocessWikilinks,
  resolveWikiTarget,
  absoluteWikiNotePath,
  seedWiki,
  setWikiServe,
  setWikiPublicChat,
  wikiIndexFingerprint,
  WIKI_HOSTING_UI_ENABLED,
  countVisibleWikiArticles,
  findWikiHomeNode,
  type WikiIndex,
  type WikiNote,
  type WikiServeStatus,
} from './wiki-api'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { useTip } from '@/lib/tip'

/** The 3D chunk failed to load (F5), as opposed to the 3D view crashing (F6). */
class Wiki3dLoadError extends Error {}

/**
 * The lazy 3D renderer (react-force-graph-3d + three). React.lazy caches a
 * rejected import, so a failed load swaps in a fresh lazy for the next try.
 */
function makeLazyWikiGraph3D(): React.LazyExoticComponent<React.ComponentType<WikiGraph3DProps>> {
  return React.lazy(() =>
    import('./WikiGraph3D').catch((e: unknown) => {
      throw new Wiki3dLoadError(e instanceof Error ? e.message : String(e))
    }),
  )
}
let LazyWikiGraph3D = makeLazyWikiGraph3D()

/** Catches the 3D view's crash or load failure and hands it to WikiPage. */
class Wiki3DErrorBoundary extends React.Component<
  { onError: (reason: Extract<Wiki3dFallbackReason, 'loadFailed' | 'crashed'>) => void; children: React.ReactNode },
  { failed: boolean }
> {
  state = { failed: false }
  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true }
  }
  componentDidCatch(error: unknown): void {
    if (error instanceof Wiki3dLoadError) {
      LazyWikiGraph3D = makeLazyWikiGraph3D()
      this.props.onError('loadFailed')
    } else {
      this.props.onError('crashed')
    }
  }
  render(): React.ReactNode {
    return this.state.failed ? null : this.props.children
  }
}

const TOPBAR_HEIGHT = TOPBAR_HEIGHT_CSS
/** Quiet poll for new notes — only applies state when structure changes. */
const POLL_MS = 3_000

export default function WikiPage(): React.JSX.Element | null {
  const tip = useTip()
  const page = usePageViewStore((s) => s.page)
  const wikiProjectPath = usePageViewStore((s) => s.wikiProjectPath)
  const closeWiki = usePageViewStore((s) => s.closeWiki)
  const openWiki = usePageViewStore((s) => s.openWiki)
  const wikiOpenAll = usePageViewStore((s) => s.wikiOpenAll)
  const view = usePageViewStore((s) => s.wikiView)
  const setWikiView = usePageViewStore((s) => s.setWikiView)
  const reducedMotion = useReducedMotion()
  /** Bumped by a wikilink / Linked from click so the 3D view flies there. */
  const [focusRequest, setFocusRequest] = useState<WikiFocusRequest | null>(null)
  /** Bumped on every 3D pick: re-probe and give the 3D view a fresh error boundary. */
  const [try3d, setTry3d] = useState(0)
  const isOpen = page === 'wiki'
  // Kept after the first visit (KeptPageContext): hidden, not unmounted, so
  // the graph, the note and the search are as you left them. `live` is
  // false while another page, Settings or Zen is up: no polls then.
  const kept = useKeptPage(isOpen)
  const live = kept.live
  const projects = useProjectsStore((s) => s.projects)

  // The workspace on screen. Leaving the page clears the store's path; the
  // kept page holds the last one so nothing under it changes while hidden.
  const [heldPath, setHeldPath] = useState<string | null>(wikiProjectPath)
  const projectPath = isOpen ? wikiProjectPath : heldPath

  // The scope an open starts on: All of K2 from the top bar's Wiki tab,
  // the workspace for deep links. Set during render on the closed → open
  // transition so the first fetch already uses it. An open onto what the
  // kept page already shows keeps it all; anything else starts fresh. The
  // view (Wiki/2D/3D) is never touched by an open or a workspace change.
  const [openSeen, setOpenSeen] = useState(false)
  const [visited, setVisited] = useState(false)

  const [index, setIndex] = useState<WikiIndex | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [loading, setLoading] = useState(false)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [note, setNote] = useState<WikiNote | null>(null)
  const [noteError, setNoteError] = useState<string | null>(null)
  const [noteLoading, setNoteLoading] = useState(false)
  const [search, setSearch] = useState('')
  /** k2 = fleet map (all workspace brains); global/local = this workspace only. */
  const [mode, setMode] = useState<'k2' | 'local' | 'global'>('global')
  /** K2 sub-tab: Projects (V1) vs Focus Groups map. */
  const [k2Lens, setK2Lens] = useState<'projects' | 'groups'>('projects')
  /** K2 Groups lens: `all` | `ungrouped` | focus group id. */
  const [focusGroupFilter, setFocusGroupFilter] = useState<string>('all')
  /** K2 Projects lens: same values as Feedback WorkspaceFilterDropdown. */
  const [projectFilter, setProjectFilter] = useState<string>('all')
  const [serve, setServe] = useState<WikiServeStatus | null>(null)
  const [serveBusy, setServeBusy] = useState(false)
  const [chatBusy, setChatBusy] = useState(false)
  const [seedBusy, setSeedBusy] = useState(false)
  /** Collapse the right-hand note reader so the graph can use full width. */
  const [readerCollapsed, setReaderCollapsed] = useState(false)
  if (isOpen && !openSeen) {
    setOpenSeen(true)
    setVisited(true)
    const sameTarget = visited && (wikiOpenAll ? mode === 'k2' : mode !== 'k2' && heldPath === wikiProjectPath)
    if (!sameTarget) {
      setIndex(null)
      setLoadError(null)
      setSelectedId(null)
      setNote(null)
      setNoteError(null)
      setSearch('')
      setMode(wikiOpenAll ? 'k2' : 'global')
      setK2Lens('projects')
      setFocusGroupFilter('all')
      setProjectFilter('all')
      setServe(null)
      setReaderCollapsed(false)
    }
  } else if (!isOpen && openSeen) {
    setOpenSeen(false)
  }
  if (isOpen && heldPath !== wikiProjectPath) setHeldPath(wikiProjectPath)
  /** Last applied graph structure — skip setState when poll finds no change. */
  const indexFpRef = React.useRef<string>('')
  /**
   * When true, next matching index should select Home (enter Global, or
   * empty selection after a mode/workspace reload).
   */
  const preferHomeRef = React.useRef(true)
  /** The scope (mode + workspace) the shown index belongs to. */
  const loadedScopeRef = React.useRef<string | null>(null)

  const loadIndex = useCallback(async (quiet = false): Promise<void> => {
    // Fleet (k2) map does not require a project; workspace maps do.
    if (mode !== 'k2' && !projectPath) return
    if (!quiet) setLoading(true)
    try {
      const data =
        mode === 'k2'
          ? await fetchWikiIndex(projectPath ?? '', { scope: 'k2' })
          : await fetchWikiIndex(projectPath!)
      const fp = wikiIndexFingerprint(data)
      // Only push a new index object when nodes/links/titles actually change.
      // Full replace every poll restarts force-graph and "re-stabilizes".
      if (fp !== indexFpRef.current) {
        indexFpRef.current = fp
        setIndex(data)
      }
      setLoadError(null)
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e)
      // Empty / missing wiki is an empty state, not a hard failure.
      if (/not found|no wiki|does not exist|404/i.test(msg)) {
        const empty: WikiIndex = {
          workspacePath: projectPath ?? '',
          generatedAt: new Date().toISOString(),
          nodes: [],
          links: [],
          noteCount: 0,
          scope: mode === 'k2' ? 'k2' : 'workspace',
        }
        const fp = wikiIndexFingerprint(empty)
        if (fp !== indexFpRef.current) {
          indexFpRef.current = fp
          setIndex(empty)
        }
        setLoadError(null)
      } else {
        setLoadError(msg)
      }
    } finally {
      if (!quiet) setLoading(false)
    }
  }, [projectPath, mode])

  const loadServe = useCallback(async (): Promise<void> => {
    if (!projectPath) return
    try {
      const st = await fetchWikiServeStatus(projectPath)
      setServe(st)
    } catch {
      setServe({ enabled: false })
    }
  }, [projectPath])

  // Fetch index + serve status while live. A new scope (mode or workspace)
  // starts over; coming back to the same scope only re-reads it quietly
  // (the fingerprint keeps the graph still when nothing changed). The poll
  // runs only while the page is live.
  useEffect(() => {
    if (!live) return
    if (mode !== 'k2' && !projectPath) return
    const scope = mode === 'k2' ? 'k2' : `${mode}|${projectPath}`
    if (loadedScopeRef.current !== scope || index === null) {
      loadedScopeRef.current = scope
      // Clear fingerprint so mode switch always applies the new graph.
      indexFpRef.current = ''
      // Global always resurfaces Home; other modes only auto-pick when empty.
      preferHomeRef.current = mode === 'global' || mode === 'k2'
      setSelectedId(null)
      setNote(null)
      void loadIndex()
    } else {
      void loadIndex(true)
    }
    if (projectPath) void loadServe()
    const id = window.setInterval(() => {
      void loadIndex(true)
    }, POLL_MS)
    return () => window.clearInterval(id)
  }, [live, projectPath, mode, loadIndex, loadServe]) // eslint-disable-line react-hooks/exhaustive-deps

  // Load selected note body — only when selection changes (not on index
  // poll, and not on coming back to the kept page: the soft refresh below
  // re-reads it quietly then).
  useEffect(() => {
    if (!kept.mounted || !selectedId) {
      return
    }
    const node = index?.nodes.find((n) => n.id === selectedId)
    if (node && !node.exists) {
      setNote(null)
      setNoteError('This note does not exist yet.')
      setNoteLoading(false)
      return
    }
    const noteProject =
      node?.workspacePath || note?.workspacePath || projectPath
    let cancelled = false
    setNoteLoading(true)
    setNoteError(null)
    fetchWikiNote(noteProject, selectedId)
      .then((n) => {
        if (cancelled) return
        setNote(n)
        setNoteError(null)
      })
      .catch((e) => {
        if (cancelled) return
        setNote(null)
        setNoteError(e instanceof Error ? e.message : String(e))
      })
      .finally(() => {
        if (!cancelled) setNoteLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [kept.mounted, projectPath, selectedId]) // eslint-disable-line react-hooks/exhaustive-deps

  // Soft-refresh open note body when its file appears/changes (no full-page thrash).
  useEffect(() => {
    if (!live || !selectedId || !index) return
    const node = index.nodes.find((n) => n.id === selectedId)
    if (!node?.exists) return
    const noteProject = node.workspacePath || projectPath
    let cancelled = false
    fetchWikiNote(noteProject, selectedId)
      .then((n) => {
        if (cancelled) return
        setNote((prev) => {
          if (prev && prev.id === n.id && prev.body === n.body && prev.title === n.title) {
            return prev
          }
          return n
        })
      })
      .catch(() => {
        /* keep showing previous body */
      })
    return () => {
      cancelled = true
    }
  }, [live, projectPath, selectedId, index])

  // Auto-select Home (Global always; otherwise when nothing / stale selection).
  useEffect(() => {
    if (!live || !index || index.nodes.length === 0) return

    // Wait for index that matches mode — avoid pinning fleet Home while
    // switching K2 → Global before the workspace index arrives.
    const indexIsFleet = index.scope === 'k2'
    if (mode === 'k2' && !indexIsFleet) return
    if (mode !== 'k2' && indexIsFleet) return

    const home = findWikiHomeNode(index.nodes)
    if (!home) return

    const selectionMissing =
      selectedId != null && !index.nodes.some((n) => n.id === selectedId)

    if (preferHomeRef.current || selectedId == null || selectionMissing) {
      preferHomeRef.current = false
      if (selectedId !== home.id) setSelectedId(home.id)
    }
  }, [live, index, selectedId, mode])

  // Esc → back to Home; on Home (or nothing selected) → close (W6). Clearing
  // the selection used to be step one, but the auto-select above re-picks
  // Home at once, so Esc never closed a wiki that had notes. An Esc a menu
  // already claimed (the top bar's Usage menu) is left be.
  useEffect(() => {
    if (!live) return
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape' || e.defaultPrevented) return
      e.preventDefault()
      const home = index && index.nodes.length > 0 ? findWikiHomeNode(index.nodes) : null
      if (selectedId !== null && home && selectedId !== home.id) {
        setSelectedId(home.id)
        return
      }
      closeWiki()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [live, selectedId, closeWiki, index])

  const selectByTarget = useCallback(
    (target: string): void => {
      if (!index) return
      const resolved = resolveWikiTarget(index, target)
      if (resolved) {
        setSelectedId(resolved.id)
        setFocusRequest((f) => ({ id: resolved.id, seq: (f?.seq ?? 0) + 1 }))
        return
      }
      // Unresolved — select or invent a missing node id if present in links.
      const missing = index.nodes.find(
        (n) => !n.exists && (n.title === target || n.id === target),
      )
      if (missing) {
        setSelectedId(missing.id)
        setFocusRequest((f) => ({ id: missing.id, seq: (f?.seq ?? 0) + 1 }))
        return
      }
      useToastStore.getState().addToast(`Note not found: ${target}`, 'error')
    },
    [index],
  )

  /** A pick in the note list (Wiki view). */
  const selectFromList = useCallback((id: string): void => {
    setSelectedId(id)
  }, [])

  /** A "Linked from" click in the reader: same as a wikilink click. */
  const selectFromReader = useCallback((id: string): void => {
    setSelectedId(id)
    setFocusRequest((f) => ({ id, seq: (f?.seq ?? 0) + 1 }))
  }, [])

  const onSeed = async (): Promise<void> => {
    if (!projectPath || seedBusy) return
    setSeedBusy(true)
    try {
      await seedWiki(projectPath)
      await loadIndex()
      useToastStore.getState().addToast('Wiki seeded (Home.md + _Index.md)', 'success')
    } catch (e) {
      useToastStore
        .getState()
        .addToast(`Seed failed: ${e instanceof Error ? e.message : String(e)}`, 'error')
    } finally {
      setSeedBusy(false)
    }
  }

  const onToggleServe = async (): Promise<void> => {
    if (!projectPath || serveBusy) return
    const next = !(serve?.enabled)
    setServeBusy(true)
    try {
      const st = await setWikiServe(projectPath, next)
      setServe(st)
      if (next && st.url) {
        useToastStore.getState().addToast(`Serving wiki at ${st.url}`, 'success')
      } else if (!next) {
        useToastStore.getState().addToast('Wiki local server stopped', 'success')
      }
    } catch (e) {
      useToastStore
        .getState()
        .addToast(`Serve toggle failed: ${e instanceof Error ? e.message : String(e)}`, 'error')
    } finally {
      setServeBusy(false)
    }
  }

  const onTogglePublicChat = async (): Promise<void> => {
    if (!projectPath || chatBusy) return
    const next = !(serve?.publicChatEnabled)
    setChatBusy(true)
    try {
      const st = await setWikiPublicChat(projectPath, next)
      setServe(st)
      if (next) {
        if (st.publicChatReady) {
          useToastStore
            .getState()
            .addToast(
              'Public chat on — visitors with the wiki URL can ask this workspace agent',
              'success',
            )
        } else {
          useToastStore
            .getState()
            .addToast(
              st.publicChatError
                ? `Public chat enabled but not ready: ${st.publicChatError}`
                : 'Public chat enabled but not ready — check API is on',
              'error',
            )
        }
      } else {
        useToastStore.getState().addToast('Public chat off', 'success')
      }
    } catch (e) {
      useToastStore
        .getState()
        .addToast(
          `Public chat toggle failed: ${e instanceof Error ? e.message : String(e)}`,
          'error',
        )
    } finally {
      setChatBusy(false)
    }
  }

  const onOpenInEditor = (): void => {
    if (!note) {
      useToastStore.getState().addToast('No file path for this note', 'error')
      return
    }
    const path = absoluteWikiNotePath(note, projectPath)
    if (!path) {
      useToastStore.getState().addToast('No file path for this note', 'error')
      return
    }
    closeWiki()
    // Next tick so overlay unmounts before tab focus shifts.
    window.setTimeout(() => {
      // The wiki is the window's server's: its notes open in the primary
      // room, never in a room on another server (MS4).
      primaryRoom().tabs.getState().openFileAsTab(path)
    }, 0)
  }

  const renderedBody = useMemo(() => {
    if (!note?.body) return ''
    return preprocessWikilinks(note.body)
  }, [note?.body])

  const selectedNode = useMemo(
    () => (selectedId && index ? index.nodes.find((n) => n.id === selectedId) ?? null : null),
    [index, selectedId],
  )

  /** "Linked from": notes whose wikilinks point at the open note. */
  const backlinks = useMemo(
    () => (selectedId && index ? wikiBacklinks(index, selectedId) : []),
    [index, selectedId],
  )

  /** Same visible-set inputs for the note list and both graphs. */
  const localCenterId = localCenterIdFor(mode, selectedId)
  const graphOpts = useMemo(
    (): WikiGraphOpts => ({ mode, k2Lens, focusGroupFilter, projectFilter, search, localCenterId }),
    [mode, k2Lens, focusGroupFilter, projectFilter, search, localCenterId],
  )

  // ── 3D guard (§3.8): no WebGL 2 / software GL / too many nodes → 2D. ──
  // Probed on the first open (no three import; a throwaway context,
  // released), and again on every 3D pick.
  const probe = useMemo(() => (kept.mounted ? probeWiki3d() : null), [kept.mounted, try3d])
  const nodeCount = useMemo(
    () => (index && view === '3d' ? countWikiGraphNodes(index, graphOpts) : 0),
    [index, view, graphOpts],
  )
  const block: Wiki3dFallbackReason | null =
    view === '3d' && probe ? (probe.blockReason ?? (tooManyFor3d(nodeCount) ? 'tooMany' : null)) : null

  const fallbackTo2d = useCallback(
    (reason: Wiki3dFallbackReason, count?: number): void => {
      setWikiView('2d')
      useToastStore.getState().addToast(fallbackToastCopy(reason, count), 'info', 6000)
    },
    [setWikiView],
  )
  useEffect(() => {
    if (isOpen && block) fallbackTo2d(block, nodeCount)
  }, [isOpen, block, nodeCount, fallbackTo2d])

  const onPickView = (next: WikiView): void => {
    if (next === '3d') setTry3d((n) => n + 1)
    setWikiView(next)
  }

  /** Live article count for toolbar tag — follows search + K2/Global/Local + filters. */
  const articleCount = useMemo(() => {
    if (!index) return null
    return countVisibleWikiArticles(index, {
      search,
      mode,
      selectedId,
      focusGroupFilter,
      k2Lens,
      projectFilter,
    })
  }, [index, search, mode, selectedId, focusGroupFilter, k2Lens, projectFilter])

  const fleetGroups = index?.groups ?? []
  const showFocusGroupFilter = mode === 'k2' && k2Lens === 'groups' && fleetGroups.length > 0
  const showProjectFilter = mode === 'k2' && k2Lens === 'projects'

  /** Same shape Feedback's WorkspaceFilterDropdown expects. */
  const filterableWorkspaces = useMemo((): FilterableWorkspace[] => {
    return projects.map((p) => ({
      id: p.id,
      name: p.name,
      path: p.path,
      color: p.color,
      iconUrl: p.iconUrl ?? null,
      focusGroupId: p.focusGroupId ?? null,
    }))
  }, [projects])

  /** The header picker's rows: this window's server's workspaces. */
  const pickerWorkspaces = useMemo((): WikiPickerWorkspace[] => {
    return projects.map((p) => ({
      id: p.id,
      name: p.name,
      path: p.path,
      color: p.color,
      iconUrl: p.iconUrl ?? null,
      focusGroupId: p.focusGroupId ?? null,
      worktreePaths: (p.workspaces ?? []).flatMap((w) => (w.worktreePath ? [w.worktreePath] : [])),
    }))
  }, [projects])

  /** Picker: All workspaces = the server-wide map; a workspace = its wiki
   *  (Global, or Local when that lens is on). The room is not touched. */
  const onPickWorkspace = (value: string): void => {
    if (value === WIKI_ALL_WORKSPACES) {
      setMode('k2')
      return
    }
    if (mode === 'k2') setMode('global')
    if (value !== projectPath) openWiki(value)
  }

  const allWorkspaces = mode === 'k2'

  const isEmpty = index !== null && index.noteCount === 0 && index.nodes.filter((n) => n.exists).length === 0

  /** Wiki view with notes: list | reader. Otherwise the graph layout. */
  const showList = view === 'wiki' && index !== null && !isEmpty && !loadError
  /** Wiki view with nothing to list gives the whole body to the empty state. */
  const hideReader = view === 'wiki' ? !showList : readerCollapsed

  if (!kept.mounted) return null

  return (
    <KeptPageScope live={live}>
    <div
      className="fixed inset-[var(--inset-window)] z-50 flex flex-col bg-[var(--color-bg)]"
      style={kept.visible ? undefined : { display: 'none' }}
      aria-hidden={!kept.visible}
    >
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
          <WikiWorkspacePicker
            workspaces={pickerWorkspaces}
            value={allWorkspaces ? WIKI_ALL_WORKSPACES : projectPath}
            onChange={onPickWorkspace}
          />
          <WikiViewToggle
            value={view}
            onChange={onPickView}
            disabled3dTitle={probe?.blockReason === 'noWebGL2' ? NO_WEBGL2_TITLE : null}
          />
        </div>

        <DesktopChromeRight>
          <TopBarUtilities>
            <button
              type="button"
              onClick={closeWiki}
              className="no-drag flex h-6 w-6 items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-white/[0.06] transition-colors cursor-pointer"
              aria-label="Close (Esc)"
              title={tip('Close (Esc)')}
            >
              <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5">
                <line x1="2" y1="2" x2="10" y2="10" />
                <line x1="10" y1="2" x2="2" y2="10" />
              </svg>
            </button>
          </TopBarUtilities>
        </DesktopChromeRight>
      </Surface>

      {/* Toolbar */}
      <div className="flex items-center gap-2 px-3 py-2 border-b border-[var(--color-border)] flex-shrink-0 flex-wrap">
        <div className="relative w-96 flex-shrink-0">
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search notes, tags, aliases…"
            className="w-full px-2.5 py-1.5 pr-7 text-[11px] bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)] border border-[var(--color-border)] outline-none focus:border-[var(--color-accent)] placeholder:text-[var(--color-text-muted)]"
          />
          {search && (
            <button
              type="button"
              onClick={() => setSearch('')}
              aria-label="Clear search"
              className="absolute right-1.5 top-1/2 -translate-y-1/2 flex items-center justify-center w-4 h-4 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer"
            >
              <svg width="9" height="9" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5">
                <line x1="2" y1="2" x2="10" y2="10" />
                <line x1="10" y1="2" x2="2" y2="10" />
              </svg>
            </button>
          )}
        </div>

        {articleCount !== null && (
          <div
            className="flex items-center gap-1.5 text-[10px] text-[var(--color-text-muted)] select-none"
            title={tip('Notes matching the current scope and search')}
          >
            <span>Articles</span>
            <span className="inline-flex items-center justify-center min-w-[1.25rem] px-1.5 py-0.5 text-[10px] font-medium tabular-nums border border-[var(--color-border)] bg-white/[0.06] text-[var(--color-text-secondary)]">
              {articleCount}
            </span>
          </div>
        )}

        {!allWorkspaces && (
          <div className="flex items-center gap-0.5 border border-[var(--color-border)]">
            <button
              type="button"
              onClick={() => setMode('global')}
              className={`px-2 py-1 text-[10px] font-medium transition-colors cursor-pointer ${
                mode === 'global'
                  ? 'bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
                  : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
              }`}
              title={tip('Full knowledge graph for this workspace')}
            >
              Global
            </button>
            <button
              type="button"
              onClick={() => setMode('local')}
              className={`px-2 py-1 text-[10px] font-medium transition-colors cursor-pointer ${
                mode === 'local'
                  ? 'bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
                  : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
              }`}
              title={tip('Neighborhood of the selected note')}
            >
              Local
            </button>
          </div>
        )}

        {mode === 'k2' && (
          <div className="flex items-center gap-0.5 border border-[var(--color-border)] flex-shrink-0">
            {([
              { id: 'projects' as const, label: 'Projects', title: 'Project hubs → workspace brains' },
              { id: 'groups' as const, label: 'Groups', title: 'Focus group hubs → workspace brains' },
            ]).map((tab) => (
              <button
                key={tab.id}
                type="button"
                onClick={() => setK2Lens(tab.id)}
                title={tip(tab.title)}
                className={`px-2 py-1 text-[10px] font-medium transition-colors cursor-pointer ${
                  k2Lens === tab.id
                    ? 'bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
                    : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
                }`}
              >
                {tab.label}
              </button>
            ))}
          </div>
        )}


        {showProjectFilter && (
          <div className="flex items-center gap-1.5 text-[10px] text-[var(--color-text-muted)] flex-shrink-0">
            <span className="flex-shrink-0">Filter</span>
            <WorkspaceFilterDropdown
              projects={filterableWorkspaces}
              value={projectFilter}
              onChange={setProjectFilter}
            />
          </div>
        )}

        {showFocusGroupFilter && (
          <div className="flex items-center gap-1.5 text-[10px] text-[var(--color-text-muted)] flex-shrink-0">
            <span className="flex-shrink-0">Focus Group</span>
            <FocusGroupFilterDropdown
              groups={fleetGroups}
              value={focusGroupFilter}
              onChange={setFocusGroupFilter}
            />
          </div>
        )}

        <div className="flex-1" />

        <button
          type="button"
          disabled={seedBusy || !projectPath || allWorkspaces}
          onClick={() => void onSeed()}
          className="px-2 py-1 text-[10px] font-medium border border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:border-[var(--color-text-muted)] transition-colors cursor-pointer disabled:opacity-50"
          title={tip('Create Home.md and _Index.md under .k2/wiki/')}
        >
          {seedBusy ? 'Seeding…' : 'Seed wiki'}
        </button>

        {/* W0 (0.46.0): hosting hidden until it is rebuilt on the runtime. */}
        {WIKI_HOSTING_UI_ENABLED && (
        <>
        <button
          type="button"
          disabled={serveBusy || !projectPath || allWorkspaces}
          onClick={() => void onToggleServe()}
          className={`px-2 py-1 text-[10px] font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
            serve?.enabled
              ? 'border-[var(--color-status-ok-soft)] text-[var(--color-status-ok-soft)] bg-[color-mix(in_srgb,var(--color-status-ok-soft)_10%,transparent)]'
              : 'border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
          }`}
          title={tip(serve?.enabled ? `Stop local server (${serve.url ?? 'on'})` : 'Serve read-only site on localhost')}
        >
          {serveBusy ? '…' : serve?.enabled ? 'Serve: ON' : 'Serve: OFF'}
        </button>

        <button
          type="button"
          disabled={chatBusy || !projectPath || allWorkspaces}
          onClick={() => void onTogglePublicChat()}
          className={`px-2 py-1 text-[10px] font-medium border transition-colors cursor-pointer disabled:opacity-50 ${
            serve?.publicChatEnabled
              ? serve.publicChatReady
                ? 'border-[var(--color-status-ok-soft)] text-[var(--color-status-ok-soft)] bg-[color-mix(in_srgb,var(--color-status-ok-soft)_10%,transparent)]'
                : 'border-[var(--color-status-warn-soft,var(--color-border))] text-[var(--color-status-warn-soft,var(--color-text-secondary))] bg-[color-mix(in_srgb,var(--color-status-warn-soft,var(--color-border))_10%,transparent)]'
              : 'border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
          }`}
          title={
            tip(serve?.publicChatEnabled
              ? serve.publicChatReady
                ? 'Public chat on — visitors with the wiki URL can ask this workspace agent. Click to disable.'
                : `Public chat enabled but not ready: ${serve.publicChatError ?? 'check API is on'}`
              : 'Allow public chat: visitors with the served/published wiki URL can ask this workspace agent (default off)')
          }
        >
          {chatBusy
            ? '…'
            : serve?.publicChatEnabled
              ? serve.publicChatReady
                ? 'Public chat: ON'
                : 'Public chat: …'
              : 'Public chat: OFF'}
        </button>

        {serve?.enabled && serve.url && (
          <a
            href={serve.url}
            target="_blank"
            rel="noreferrer"
            className="text-[10px] text-[var(--color-accent)] hover:underline truncate max-w-[180px]"
            title={tip(serve.url)}
          >
            {serve.url}
          </a>
        )}
        </>
        )}

        {view !== 'wiki' && (
        <button
          type="button"
          onClick={() => setReaderCollapsed((c) => !c)}
          className={`px-2 py-1 text-[10px] font-medium border transition-colors cursor-pointer flex items-center gap-1 ${
            readerCollapsed
              ? 'border-[var(--color-accent)] bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
              : 'border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:border-[var(--color-text-muted)]'
          }`}
          title={tip(readerCollapsed ? 'Show article viewer' : 'Collapse article viewer')}
        >
          <svg
            width="10"
            height="10"
            viewBox="0 0 12 12"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            className={`flex-shrink-0 transition-transform ${readerCollapsed ? '' : 'rotate-180'}`}
          >
            <path d="M4 2 L8 6 L4 10" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          {readerCollapsed ? 'Show article' : 'Hide article'}
        </button>
        )}
      </div>

      {/* Body: graph | reader, or (Wiki view) note list | reader */}
      <div
        data-wiki-body={view}
        className={`flex-1 min-h-0 grid ${
          showList
            ? 'grid-cols-[minmax(180px,280px)_minmax(0,1fr)] grid-rows-[minmax(0,1fr)]'
            : hideReader
              ? 'grid-cols-1 grid-rows-[minmax(0,1fr)]'
              : 'grid-cols-1 grid-rows-[minmax(0,1fr)_minmax(0,1fr)] lg:grid-cols-[minmax(0,1.2fr)_minmax(280px,0.9fr)] lg:grid-rows-[minmax(0,1fr)]'
        }`}
      >
        <div
          className={`relative min-h-0 min-w-0 bg-[var(--color-bg)] ${
            showList
              ? 'border-r border-[var(--color-border)]'
              : hideReader
                ? ''
                : 'border-b lg:border-b-0 lg:border-r border-[var(--color-border)]'
          }`}
        >
          {!projectPath && !allWorkspaces && (
            <div className="absolute inset-0 flex items-center justify-center">
              <p className="text-sm text-[var(--color-text-muted)]">No workspace selected.</p>
            </div>
          )}
          {(projectPath || allWorkspaces) && loading && !index && (
            <div className="absolute inset-0 flex items-center justify-center">
              <p className="text-sm text-[var(--color-text-muted)]">Loading knowledge base…</p>
            </div>
          )}
          {loadError && (
            <div className="absolute inset-0 flex items-center justify-center px-6">
              <p className="text-[11px] text-[var(--color-status-error-soft)] text-center">
                Failed to load wiki: {loadError}
              </p>
            </div>
          )}
          {index && isEmpty && !loadError && allWorkspaces && (
            <div className="absolute inset-0 flex items-center justify-center px-6">
              <p className="text-sm text-[var(--color-text-muted)]">No workspace wikis on this server yet.</p>
            </div>
          )}
          {index && isEmpty && !loadError && !allWorkspaces && (
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 px-6">
              <p className="text-sm text-[var(--color-text-primary)]">No knowledge base yet</p>
              <p className="text-[11px] text-[var(--color-text-muted)] text-center max-w-sm">
                Notes live in <code className="text-[var(--color-text-secondary)]">.k2/wiki/</code> as
                Markdown with <code className="text-[var(--color-text-secondary)]">[[wikilinks]]</code>.
                Seed a Home + Index, or drop notes there.
              </p>
              <button
                type="button"
                disabled={seedBusy}
                onClick={() => void onSeed()}
                className="px-3 py-1.5 text-[11px] font-medium bg-[var(--color-accent)] text-[var(--color-on-accent)] hover:opacity-90 transition-opacity cursor-pointer disabled:opacity-50"
              >
                {seedBusy ? 'Seeding…' : 'Seed wiki'}
              </button>
            </div>
          )}
          {showList && index && (
            <WikiNoteList index={index} opts={graphOpts} selectedId={selectedId} onSelect={selectFromList} />
          )}
          {index && !isEmpty && !loadError && view === '3d' && !block && (
            <Wiki3DErrorBoundary key={try3d} onError={(reason) => fallbackTo2d(reason)}>
              <Suspense
                fallback={
                  <div className="absolute inset-0 flex items-center justify-center" data-wiki-3d-loading>
                    <p className="text-sm text-[var(--color-text-muted)]">Loading 3D view…</p>
                  </div>
                }
              >
                <LazyWikiGraph3D
                  index={index}
                  selectedId={selectedId}
                  search={search}
                  mode={mode}
                  k2Lens={k2Lens}
                  focusGroupFilter={focusGroupFilter}
                  projectFilter={projectFilter}
                  onSelect={(id) => {
                    setSelectedId(id)
                    if (id === null) {
                      setNote(null)
                      setNoteError(null)
                    }
                  }}
                  reducedMotion={reducedMotion}
                  focusRequest={focusRequest}
                  onFallback={(reason) => fallbackTo2d(reason)}
                />
              </Suspense>
            </Wiki3DErrorBoundary>
          )}
          {index && !isEmpty && !loadError && view === '2d' && (
            <WikiGraph
              index={index}
              selectedId={selectedId}
              search={search}
              mode={mode}
              k2Lens={k2Lens}
              focusGroupFilter={focusGroupFilter}
              projectFilter={projectFilter}
              onSelect={(id) => {
                setSelectedId(id)
                if (id === null) {
                  setNote(null)
                  setNoteError(null)
                }
              }}
            />
          )}
        </div>

        {/* Reader */}
        {!hideReader && (
        <div className="flex flex-col min-h-0 min-w-0 bg-[var(--color-bg-surface)]">
          {!selectedId && (
            <div className="flex-1 flex items-center justify-center px-6">
              <p className="text-[11px] text-[var(--color-text-muted)] text-center border border-dashed border-[var(--color-border)] px-6 py-8 w-full max-w-sm">
                {view === 'wiki' ? 'Select a note to read it here.' : 'Select a note on the graph to read it here.'}
              </p>
            </div>
          )}
          {selectedId && (
            <>
              <div className="flex items-start gap-2 px-4 py-3 border-b border-[var(--color-border)] flex-shrink-0">
                <div className="flex-1 min-w-0">
                  <h2 className="text-sm font-medium text-[var(--color-text-primary)] truncate">
                    {note?.title ?? selectedNode?.title ?? selectedId}
                  </h2>
                  {(selectedNode?.workspaceName || note?.workspacePath) && (
                    <p className="text-[10px] text-[var(--color-text-muted)] truncate mt-0.5">
                      {selectedNode?.workspaceName ?? 'Workspace'}
                    </p>
                  )}
                  {((note?.tags?.length ?? 0) > 0 || (selectedNode?.tags?.length ?? 0) > 0) && (
                    <div className="flex flex-wrap gap-1 mt-1.5">
                      {(note?.tags ?? selectedNode?.tags ?? []).map((t) => (
                        <span
                          key={t}
                          className="px-1.5 py-0.5 text-[9px] uppercase tracking-wide bg-white/[0.06] text-[var(--color-text-muted)]"
                        >
                          {t}
                        </span>
                      ))}
                    </div>
                  )}
                </div>
                <button
                  type="button"
                  onClick={onOpenInEditor}
                  disabled={!note || !absoluteWikiNotePath(note, projectPath)}
                  className="flex-shrink-0 px-2 py-1 text-[10px] font-medium border border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:border-[var(--color-text-muted)] transition-colors cursor-pointer disabled:opacity-40"
                  title={tip('Open note file in the editor')}
                >
                  Open in editor
                </button>
              </div>
              <div className="flex-1 overflow-auto p-4 min-h-0">
                {noteLoading && (
                  <p className="text-[11px] text-[var(--color-text-muted)]">Loading…</p>
                )}
                {!noteLoading && noteError && (
                  <p className="text-[11px] text-[var(--color-text-muted)] italic">{noteError}</p>
                )}
                {!noteLoading && !noteError && note && (
                  <div className="markdown-content">
                    <Markdown
                      remarkPlugins={[remarkGfm]}
                      components={{
                        a: ({ href, children, ...props }) => {
                          if (href?.startsWith('wiki://')) {
                            const target = decodeURIComponent(href.slice('wiki://'.length))
                            return (
                              <a
                                href={href}
                                className="text-[var(--color-accent)] underline decoration-[var(--color-accent)]/40 hover:decoration-[var(--color-accent)] cursor-pointer"
                                onClick={(e) => {
                                  e.preventDefault()
                                  selectByTarget(target)
                                }}
                              >
                                {children}
                              </a>
                            )
                          }
                          return (
                            <a href={href} {...props}>
                              {children}
                            </a>
                          )
                        },
                      }}
                    >
                      {renderedBody || '*Empty note*'}
                    </Markdown>
                  </div>
                )}
                {backlinks.length > 0 && (
                  <section
                    aria-label="Linked from"
                    data-wiki-backlinks
                    className="mt-6 pt-3 border-t border-[var(--color-border)]"
                  >
                    <h3 className="text-[10px] uppercase tracking-wide text-[var(--color-text-muted)] mb-1.5">
                      Linked from
                      <span className="ml-1 tabular-nums opacity-70">{backlinks.length}</span>
                    </h3>
                    <ul className="flex flex-col gap-0.5">
                      {backlinks.map((b) => (
                        <li key={b.id}>
                          <button
                            type="button"
                            data-wiki-backlink={b.id}
                            onClick={() => selectFromReader(b.id)}
                            className="text-left text-[11px] text-[var(--color-accent)] hover:underline cursor-pointer"
                          >
                            {b.title || b.id}
                            {allWorkspaces && b.workspaceName && b.workspaceId !== selectedNode?.workspaceId && (
                              <span className="ml-1.5 text-[var(--color-text-muted)]">· {b.workspaceName}</span>
                            )}
                          </button>
                        </li>
                      ))}
                    </ul>
                  </section>
                )}
              </div>
            </>
          )}
        </div>
        )}
      </div>
      <div
        data-toast-host="wiki"
        className="pointer-events-none overflow-hidden"
        style={{ position: 'absolute', top: TOPBAR_HEIGHT, right: 0, bottom: 0, left: 0, zIndex: 40 }}
      />
    </div>
    </KeptPageScope>
  )
}
