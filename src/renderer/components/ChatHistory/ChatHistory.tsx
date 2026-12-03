import { useState, useEffect, useMemo, useCallback, useRef } from 'react'
import { Button, Spinner } from '@/components/ui'
import { useToastStore } from '@/stores/toast'
import { onChatHistoryChanged } from '@/stores/session-events'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { asArray } from '@/lib/as-array'
import { useRoom, useRoomProjects, useRoomTabs } from '@/components/Room/RoomContext'
import { sessionsOf, usePinnedSizeStore } from '@/stores/pinned-size'
import {
  mapMsgResponseToStatus,
  type MsgResponse,
} from '@/components/Terminal/terminalCompose'
import {
  ContinueNewChatDialog,
  PROVIDER_CONFIG,
  continueSendError,
  type ContinueSpawnRequest,
} from './ContinueNewChatDialog'
import { useSettingsStore } from '@/stores/settings'
import { usePresetsStore } from '@/stores/presets'
import { resolveAgentCommand } from '@/lib/agent-resolve'
import { ProviderIcon } from '@/components/AgentIcon/ProviderIcon'
import { showContextMenu } from '@/lib/context-menu'
import { resolveChatHistoryHost } from './resolveHost'
import { ImportedThreadsSection } from './ImportedThreads'
import {
  collectStoreTabs,
  chatDisplayName,
  findChatSessionInTab,
  findPinnedChatTab,
  rememberChatCustomNames,
  restampListedChatTabs,
  restampSessionTabs,
} from '@/lib/chat-session-tab'
import { useStore } from 'zustand'
import { sessionIdsTargetedByHeartbeats } from '@/lib/heartbeat-delivery'
import type { ServerScope } from '@/kessel/server-scope'
import { sandboxChatLabels, type SandboxChat } from './sandboxChatLabels'
import { useTip } from '@/lib/tip'
import { chatResumeCommand, chatRowMenuItems, copyChatSessionPath, copyText } from './chatRowMenu'
import { ChatSectionHeader } from './ChatSectionHeader'
import { ChatFilterBar } from './ChatFilterBar'
import {
  CHAT_ROW,
  CHAT_ROW_HOVER,
  CHAT_ROW_META,
  CHAT_ROW_NAME,
  CHAT_ROW_SELECTED,
  CHAT_SECTION_NOTE,
  DATE_GROUP_ORDER,
  DateWithHeartbeat,
  classifyDate,
  moveRowFocus,
  type DateGroup,
} from './ChatRowParts'

// ── Types ────────────────────────────────────────────────────────────

interface ChatSession {
  sessionId: string
  project: string
  title: string
  timestamp: number // unix ms
  provider: string
  messageCount: number
  originBranch: string | null
  archived?: boolean
  archivedAt?: number
  customName?: string | null
}

interface ApiChat {
  sessionId: string
  agentName: string
  live: boolean
  lastSeenAt: number
  fromApi?: boolean
}

// ── CLI tool config ─────────────────────────────────────────────────

/// Get the preset args (e.g. --dangerously-skip-permissions) for a provider command.
/// Parses the user's agent preset to extract flags that should carry over to resumed sessions.
///
/// Strips any session-selection flag the preset may already carry (`--resume`,
/// `--continue`, `-c`, `-r`, `--session`) so it can't conflict with the
/// explicit `<resumeFlag> <sessionId>` we append. This matters most for Pi:
/// `--resume` opens an interactive picker, so leaving it in the preset would
/// shadow our `--session <uuid>` and trap the uuid as a chat message.
const SESSION_FLAGS_TO_STRIP = new Set(['--resume', '-r', '--continue', '-c', '--session', '--conversation'])

function getPresetArgsForProvider(provider: string): string[] {
  const config = PROVIDER_CONFIG[provider]
  if (!config) return []
  try {
    const presets = usePresetsStore.getState().presets
    const preset = presets.find((p) => p.command.split(/\s+/)[0] === config.command && p.enabled)
    if (preset) {
      // Parse the preset command to extract args after the command name
      const parts = preset.command.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) || []
      const cleaned = parts.map((p: string) => p.replace(/^["']|["']$/g, ''))
      return cleaned.slice(1).filter((a: string) => !SESSION_FLAGS_TO_STRIP.has(a))
    }
  } catch { /* preset store not available */ }
  return []
}

/** Same deadline TerminalPane uses for a spawn (`BOOT_DEADLINE_MS`). */
const PTY_WAIT_MS = 10_000

function readPinnedPty(scope: ServerScope, paneGroupId: string): string | undefined {
  const id = sessionsOf(usePinnedSizeStore.getState().sessions, scope)[paneGroupId]
  return id && id.length > 0 ? id : undefined
}

/** PTY id is the pinned-size map entry for the pane group `addTabToGroup` returns. */
function waitForPinnedPty(scope: ServerScope, paneGroupId: string): Promise<string> {
  const existing = readPinnedPty(scope, paneGroupId)
  if (existing) return Promise.resolve(existing)
  return new Promise((resolve, reject) => {
    let settled = false
    let timer: ReturnType<typeof setTimeout>
    const unsub = usePinnedSizeStore.subscribe(() => {
      const id = readPinnedPty(scope, paneGroupId)
      if (!id || settled) return
      settled = true
      clearTimeout(timer)
      unsub()
      resolve(id)
    })
    timer = setTimeout(() => {
      if (settled) return
      settled = true
      unsub()
      const late = readPinnedPty(scope, paneGroupId)
      if (late) resolve(late)
      else reject(new Error('The new tab has no live terminal session.'))
    }, PTY_WAIT_MS)
  })
}

// ── Icons ────────────────────────────────────────────────────────────
//
// Provider→icon mapping lives in the shared ProviderIcon module (also
// used by AgentChatPane's canonical-session dropdown) — see the import.

interface ChatStoragePaths {
  claudeHistoryFile: string | null
  claudeSessionsDirs: string[]
  cursorChatsDirs: string[]
  geminiChatsDirs: string[]
  piChatsDirs: string[]
  codexSessionsDirs: string[]
  codexHistoryFile: string | null
  grokSessionsDirs: string[]
  hermesStateDb: string | null
}

// ── Component ────────────────────────────────────────────────────────

interface ChatHistoryProps {
  /** Host workspace path supplied by the panel that mounts this view
   *  (LeftPanelContent / RightPanelContent → `rootPath`). Binds the panel
   *  to the workspace it lives in instead of the globally-active one.
   *  See issue #7 + `resolveChatHistoryHost`. Optional so any future
   *  caller that doesn't pass it falls back to the legacy global-pointer
   *  behavior rather than breaking. */
  projectPath?: string
}

export default function ChatHistory({ projectPath: hostProjectPath }: ChatHistoryProps = {}): React.JSX.Element {
  const tip = useTip()
  // Home M3 — chat history reads, resume and continue go to the room's
  // server and open tabs in the room's tabs store.
  const room = useRoom()
  const [sessions, setSessions] = useState<ChatSession[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [searchQuery, setSearchQuery] = useState('')
  const [selectedIndex, setSelectedIndex] = useState(-1)
  const [customNames, setCustomNames] = useState<Record<string, string>>({})
  const [pinnedKeys, setPinnedKeys] = useState<Set<string>>(new Set())
  const [renamingSession, setRenamingSession] = useState<ChatSession | null>(null)
  const [renameValue, setRenameValue] = useState('')
  // Sandboxed chats (API-triggered sandbox sessions) — the audit-resume list.
  const [sandboxSessions, setSandboxSessions] = useState<SandboxChat[]>([])
  const [apiSessions, setApiSessions] = useState<ApiChat[]>([])
  // Three top-level chat sections (replaces single "Chats" collapsible).
  const [showPinned, setShowPinned] = useState(true)
  const [showGeneral, setShowGeneral] = useState(true)
  const [showArchived, setShowArchived] = useState(true)
  const [showApi, setShowApi] = useState(false)
  const [showSandbox, setShowSandbox] = useState(true)
  const [reopening, setReopening] = useState<string | null>(null)
  const [continueSession, setContinueSession] = useState<ChatSession | null>(null)
  const renameInputRef = useRef<HTMLInputElement>(null)
  const searchInputRef = useRef<HTMLInputElement>(null)
  const selectedRowRef = useRef<HTMLButtonElement>(null)
  const pollIntervalRef = useRef<ReturnType<typeof setInterval> | null>(null)

  // MS3 — the host path resolves in THIS room's own project list.
  const projects = useRoomProjects((p) => p)
  const activeProjectId = useRoomTabs((s) => s.activeProjectId)
  const activeWorkspaceId = useRoomTabs((s) => s.activeWorkspaceId)

  // Resolve the HOST workspace this panel is mounted inside — bound to the
  // `projectPath` prop, NOT the global active pointers. This is the #7 fix:
  // opening history in workspace A must show A's chats even when B is
  // globally active. Falls back to the global pointers only when no host
  // path is supplied (defensive — every real mount passes one).
  const { workspace: activeWorkspace, projectPath } = useMemo(
    () => resolveChatHistoryHost(projects, hostProjectPath, activeProjectId, activeWorkspaceId),
    [projects, hostProjectPath, activeProjectId, activeWorkspaceId],
  )

  // Home M4 (MS14): the room's own heartbeat rows, on the room's server.
  const heartbeatEntries = useStore(room.heartbeats, (s) => s.active)
  const heartbeatLoadedFor = useStore(room.heartbeats, (s) => s.loadedFor)
  const refreshHeartbeats = useStore(room.heartbeats, (s) => s.refresh)
  const [pinnedWorkspaceSessionId, setPinnedWorkspaceSessionId] = useState<string | null>(null)

  useEffect(() => {
    if (!projectPath) return
    if (heartbeatLoadedFor !== projectPath) {
      void refreshHeartbeats(projectPath)
    }
  }, [projectPath, heartbeatLoadedFor, refreshHeartbeats])

  // The pinned Chat's conversation id is read for pinned heartbeats and
  // whenever this workspace has its Chat tab (that tab already resolved
  // the same route, so the read assigns nothing new). Clicking that
  // conversation in history focuses the Chat tab instead of opening a
  // second copy of it.
  const hasPinnedChatTab = useRoomTabs((s) => findPinnedChatTab(s.tabs, projectPath ?? '') != null)

  useEffect(() => {
    if (!projectPath) {
      setPinnedWorkspaceSessionId(null)
      return
    }
    const needsPinned =
      hasPinnedChatTab || heartbeatEntries.some((e) => e.row.useWorkspaceSession)
    if (!needsPinned) {
      setPinnedWorkspaceSessionId(null)
      return
    }
    let cancelled = false
    void daemonCliGet<{ resumeSession?: string; resumedExisting?: boolean }>(room.scope,
      'workspace/resume-chat-args',
      { project: projectPath },
    )
      .then((r) => {
        if (cancelled) return
        const sid = r?.resumedExisting && r.resumeSession?.trim() ? r.resumeSession.trim() : null
        setPinnedWorkspaceSessionId(sid)
      })
      .catch(() => {
        if (!cancelled) setPinnedWorkspaceSessionId(null)
      })
    return () => {
      cancelled = true
    }
  }, [projectPath, heartbeatEntries, hasPinnedChatTab])

  const heartbeatSessionIds = useMemo(
    () =>
      sessionIdsTargetedByHeartbeats(
        heartbeatEntries.map((e) => e.row),
        pinnedWorkspaceSessionId,
      ),
    [heartbeatEntries, pinnedWorkspaceSessionId],
  )

  const fetchSessions = useCallback(async (showLoading = false) => {
    if (!projectPath) {
      setSessions([])
      setApiSessions([])
      setLoading(false)
      return
    }

    if (showLoading) setLoading(true)
    setError(null)

    try {
      // asArray: an older or odd server can answer chat/list with an object
      // (error envelope, wrapped shape); the list memo spreads `sessions`.
      const result = asArray<ChatSession>(
        await daemonCliGet<unknown>(room.scope, 'chat/list', { project_path: projectPath }),
      )
      setSessions(result)
      // N5 — first hydrate (not the 30s poll): restamp extras from custom_name
      // once conversationId is already on the restored layout.
      if (showLoading) {
        const tabsStore = room.tabs.getState()
        restampListedChatTabs(room.scope, 
          collectStoreTabs(tabsStore),
          result,
          tabsStore.setTabTitle,
        )
      }
    } catch (e) {
      console.error('[chat-history]', e)
      setError(String(e))
      setSessions([])
    } finally {
      setLoading(false)
    }

    // Sandboxed chats (best-effort, independent of the normal-chat fetch): the
    // API-triggered sandbox sessions for this workspace. Empty on hosts with no
    // sandbox history — the section just doesn't render.
    try {
      const sb = await daemonCliGet<SandboxChat[]>(room.scope, 'sandbox/list', { project_path: projectPath })
      setSandboxSessions(Array.isArray(sb) ? sb : [])
    } catch {
      setSandboxSessions([])
    }
    try {
      const api = await daemonCliGet<ApiChat[]>(room.scope, 'host-sessions/list', { project: projectPath })
      setApiSessions(Array.isArray(api) ? api : [])
    } catch {
      setApiSessions([])
    }
  }, [projectPath])

  // Re-launch a sandbox chat INSIDE its sandbox (audit-resume). The daemon
  // re-mounts the session's persistent layer + `claude --resume`; the cell
  // surfaces as its orange tab via the app-level adoption.
  const handleApiClick = useCallback((session: ApiChat) => {
    if (!projectPath) return
    room.tabs.room.openApiHostSessionTab({
      kind: 'session_added',
      workspace_path: projectPath,
      pane_group_id: null,
      agent_name: session.agentName,
      command: null,
      args: [],
      session_id: session.sessionId,
      isV2: true,
      sandbox_backend: 'host',
      forceAdopt: true,
    })
  }, [projectPath])

  const handleSandboxClick = useCallback(async (session: SandboxChat) => {
    if (!projectPath || reopening) return
    setReopening(session.sessionId)
    try {
      await daemonCliPost(room.scope, 'sandbox/reopen', {
        project_path: projectPath,
        session_id: session.sessionId,
      })
    } catch (err) {
      console.error('[chat-history] sandbox reopen failed:', err)
    } finally {
      setReopening(null)
    }
  }, [projectPath, reopening])

  // Fetch custom names and pinned state
  const fetchCustomNames = useCallback(async () => {
    try {
      const names = await daemonCliGet<Record<string, string>>(room.scope, 'chat/custom-names')
      setCustomNames(names)
      rememberChatCustomNames(room.scope, names)
    } catch {
      // ignore
    }
    try {
      // NOTE: chat/pinned is global-scoped (not project-scoped). That's safe
      // ONLY because the session list itself is project-scoped via chat/list
      // above — a pin key (`provider:sessionId`) can only ever match a row
      // that's already in THIS host's list, so cross-project pins never
      // surface here. If chat/list ever stops being project-scoped, this
      // would need scoping too. (Issue #7 secondary note — left as-is.)
      const pinned = await daemonCliGet<string[]>(room.scope, 'chat/pinned')
      setPinnedKeys(new Set(pinned))
    } catch {
      // ignore
    }
  }, [])

  // Initial fetch
  useEffect(() => {
    fetchSessions(true)
    fetchCustomNames()
  }, [fetchSessions, fetchCustomNames])

  // 0.40.38 remote live-update — the host emits chat_history_changed on
  // session rename/pin/refresh; refetch immediately instead of waiting
  // for the 30s poll (which was the only path for REMOTE clients — the
  // legacy /events bus is loopback-only and never reached them).
  useEffect(() => {
    return onChatHistoryChanged(room.scope, () => {
      fetchSessions(false)
      fetchCustomNames()
      if (!projectPath) return
      void daemonCliGet<ChatSession[]>(room.scope, 'chat/list', { project_path: projectPath })
        .then((rows) => {
          const tabsStore = room.tabs.getState()
          const tabs = collectStoreTabs(tabsStore)
          for (const s of Array.isArray(rows) ? rows : []) {
            const key = `${s.provider || 'claude'}:${s.sessionId}`
            restampSessionTabs(
              tabs,
              s.sessionId,
              chatDisplayName({
                customName: s.customName ?? customNames[key],
                title: s.title,
              }),
              tabsStore.setTabTitle,
            )
          }
        })
        .catch(() => { /* list refetch already logged in fetchSessions */ })
    })
  }, [fetchSessions, fetchCustomNames, projectPath, customNames])

  // Poll every 30 seconds for new sessions
  useEffect(() => {
    pollIntervalRef.current = setInterval(() => {
      fetchSessions(false) // silent refresh, no loading indicator
    }, 30_000)

    return () => {
      if (pollIntervalRef.current) {
        clearInterval(pollIntervalRef.current)
      }
    }
  }, [fetchSessions])

  /** Split into top-level sections: Pinned | General (date buckets) | Archived. */
  const { pinnedSessions, generalByDate, archivedSessions, generalCount } = useMemo(() => {
    const q = searchQuery.toLowerCase().trim()
    const filtered = q
      ? sessions.filter((s) => {
          if (s.title.toLowerCase().includes(q)) return true
          const custom = s.customName?.toLowerCase()
          if (custom?.includes(q)) return true
          const overlay = customNames[`${s.provider}:${s.sessionId}`]?.toLowerCase()
          return !!overlay?.includes(q)
        })
      : sessions
    const sorted = [...filtered].sort((a, b) => b.timestamp - a.timestamp)

    const pinned: ChatSession[] = []
    const archived: ChatSession[] = []
    const byDate = new Map<DateGroup, ChatSession[]>()
    const apiIds = new Set(apiSessions.map((s) => s.sessionId))

    for (const session of sorted) {
      if (apiIds.has(session.sessionId)) continue
      if (session.archived) {
        archived.push(session)
        continue
      }
      const key = `${session.provider}:${session.sessionId}`
      if (pinnedKeys.has(key)) {
        pinned.push(session)
        continue
      }
      const g = classifyDate(session.timestamp)
      const existing = byDate.get(g)
      if (existing) existing.push(session)
      else byDate.set(g, [session])
    }

    let gCount = 0
    for (const items of byDate.values()) gCount += items.length

    return {
      pinnedSessions: pinned,
      generalByDate: byDate,
      archivedSessions: archived,
      generalCount: gCount,
    }
  }, [sessions, searchQuery, pinnedKeys, apiSessions, customNames])

  // Flat ordered list for keyboard nav: Pinned → General date groups → Archived
  const flatSessions = useMemo(() => {
    const result: ChatSession[] = [...pinnedSessions]
    for (const group of DATE_GROUP_ORDER) {
      const items = generalByDate.get(group)
      if (items) result.push(...items)
    }
    result.push(...archivedSessions)
    return result
  }, [pinnedSessions, generalByDate, archivedSessions])

  // Reset selection when search query changes
  useEffect(() => {
    setSelectedIndex(-1)
  }, [searchQuery])

  // Scroll selected row into view
  useEffect(() => {
    selectedRowRef.current?.scrollIntoView({ block: 'nearest' })
  }, [selectedIndex])

  const handleAgenticSearch = useCallback(async () => {
    if (!projectPath || !searchQuery.trim()) return

    const paths = await daemonCliGet<ChatStoragePaths>(room.scope, 'chat/storage-paths', { project_path: projectPath })
    // Resolve the default agent through the one seam (id-first,
    // legacy-token tolerant, first-enabled fallback).
    const resolved = resolveAgentCommand(
      usePresetsStore.getState().presets,
      useSettingsStore.getState().defaultAgent,
    )
    const agent = resolved?.command ?? 'claude'
    const baseArgs = resolved?.args ?? []

    // Build the search prompt with available paths
    const locationLines: string[] = []
    if (paths.claudeHistoryFile) locationLines.push(`- Claude session index: ${paths.claudeHistoryFile}`)
    for (const dir of paths.claudeSessionsDirs) locationLines.push(`- Claude sessions: ${dir}`)
    for (const dir of paths.cursorChatsDirs) locationLines.push(`- Cursor chats: ${dir}`)
    for (const dir of paths.geminiChatsDirs) locationLines.push(`- Gemini chats: ${dir}`)
    for (const dir of paths.piChatsDirs) locationLines.push(`- Pi chats: ${dir}`)
    if (paths.codexHistoryFile) locationLines.push(`- Codex prompt index: ${paths.codexHistoryFile}`)
    for (const dir of paths.codexSessionsDirs) locationLines.push(`- Codex sessions: ${dir}`)
    for (const dir of paths.grokSessionsDirs) locationLines.push(`- Grok sessions: ${dir}`)
    if (paths.hermesStateDb) locationLines.push(`- Hermes sessions DB (SQLite): ${paths.hermesStateDb}`)

    const prompt = [
      `Search through my conversation history for: "${searchQuery.trim()}"`,
      '',
      locationLines.length > 0
        ? `History locations:\n${locationLines.join('\n')}`
        : 'No conversation history files were found for this project.',
      '',
      'Read the relevant files and show which conversations match, with titles, dates, and relevant excerpts.',
    ].join('\n')

    const tabsStore = room.tabs.getState()
    const targetGroup = tabsStore.splitCount > 1 ? tabsStore.splitCount - 1 : 0

    // Claude uses -p for print mode; other agents get the prompt as a positional arg
    const args = agent === 'claude' ? [...baseArgs, '-p', prompt] : [...baseArgs, prompt]

    tabsStore.addTabToGroup(targetGroup, projectPath, {
      title: `Search: ${searchQuery.trim().slice(0, 30)}`,
      command: agent,
      args,
    })
  }, [projectPath, searchQuery])

  // The app's shared toasts (as the Files drawer's).
  const showToast = useCallback((msg: string, type: 'error' | 'info' | 'success' = 'info') => {
    useToastStore.getState().addToast(msg, type)
  }, [])

  const handleArchive = useCallback(async (session: ChatSession) => {
    try {
      await daemonCliPost(room.scope, 'chat/archive', {
        project_path: session.project || projectPath,
        provider: session.provider,
        session_id: session.sessionId,
      })
      await fetchSessions(false)
    } catch (err) {
      console.error('[chat-history] archive failed:', err)
      showToast(String(err), 'error')
    }
  }, [projectPath, fetchSessions, showToast])

  const handleRestore = useCallback(async (session: ChatSession) => {
    try {
      const res = await daemonCliPost<{ note?: string }>(room.scope, 'chat/restore', {
        project_path: session.project || projectPath,
        provider: session.provider,
        session_id: session.sessionId,
      })
      // TR6b: its name was taken while archived; it answers at its number.
      if (res && typeof res.note === 'string' && res.note) showToast(res.note)
      await fetchSessions(false)
    } catch (err) {
      console.error('[chat-history] restore failed:', err)
      showToast(String(err), 'error')
    }
  }, [projectPath, fetchSessions, showToast])

  // TR6c: old names stay reserved to their chat (a rename keeps every old
  // address working). This frees them for other chats.
  const handleReleaseNames = useCallback(async (session: ChatSession) => {
    try {
      const res = await daemonCliPost<{ released?: string[] }>(room.scope, 'chat/release-names', {
        provider: session.provider,
        session_id: session.sessionId,
        project_path: session.project || projectPath,
      })
      const released = Array.isArray(res?.released) ? res.released : []
      if (released.length > 0) showToast(`Freed old names: ${released.join(', ')}`, 'success')
      else showToast('This chat has no old names to free.')
    } catch (err) {
      console.error('[chat-history] release-names failed:', err)
      showToast(String(err), 'error')
    }
  }, [projectPath, showToast])

  const handleTogglePin = useCallback(async (session: ChatSession) => {
    const key = `${session.provider}:${session.sessionId}`
    const isPinned = pinnedKeys.has(key)
    try {
      await daemonCliPost(room.scope, 'chat/toggle-pin', {
        provider: session.provider,
        session_id: session.sessionId,
        pinned: !isPinned,
      })
      setPinnedKeys((prev) => {
        const next = new Set(prev)
        if (isPinned) next.delete(key)
        else next.add(key)
        return next
      })
    } catch (err) {
      console.error('[chat-history] Failed to toggle pin:', err)
    }
  }, [pinnedKeys])

  const closeContinue = useCallback(() => {
    setContinueSession(null)
  }, [])

  const openContinue = useCallback((session: ChatSession) => {
    setContinueSession(session)
  }, [])

  // The shared menu (as the Files drawer's): chatRowMenu.ts lists a row's
  // items; each runs the same action as before.
  const handleContextMenu = useCallback(async (session: ChatSession, e: React.MouseEvent) => {
    e.preventDefault()
    e.stopPropagation()
    const key = `${session.provider}:${session.sessionId}`
    const picked = await showContextMenu(chatRowMenuItems(session, pinnedKeys.has(key)))
    switch (picked) {
      case 'pin':
        return handleTogglePin(session)
      case 'rename':
        setRenamingSession(session)
        setRenameValue(chatDisplayName({
          customName: session.customName ?? customNames[key],
          title: session.title,
        }))
        setTimeout(() => renameInputRef.current?.focus(), 0)
        return
      case 'copy-path':
        return copyChatSessionPath(room.scope, session, projectPath)
      case 'copy-resume':
        return copyText(chatResumeCommand(session.provider, session.sessionId))
      case 'continue':
        return openContinue(session)
      case 'archive':
        return handleArchive(session)
      case 'release-names':
        return handleReleaseNames(session)
      case 'restore':
        return handleRestore(session)
    }
  }, [pinnedKeys, customNames, handleTogglePin, handleArchive, handleRestore, handleReleaseNames, projectPath, openContinue])

  const spawnHistoryContinue = useCallback(async (
    seed: ContinueSpawnRequest,
    stillOpen: () => boolean,
  ) => {
    const session = continueSession
    if (!session || !stillOpen()) return
    const cwd = projectPath || session.project
    if (!cwd) throw new Error('No workspace is open for this chat.')
    const config = PROVIDER_CONFIG[seed.targetProvider]
    if (!config) throw new Error(`Unknown tool: ${seed.targetProvider}`)
    const args = getPresetArgsForProvider(seed.targetProvider)
    const tabsStore = room.tabs.getState()
    const targetGroup = tabsStore.splitCount > 1 ? tabsStore.splitCount - 1 : 0
    const sourceLabel = PROVIDER_CONFIG[session.provider]?.label ?? session.provider
    const display = chatDisplayName({
      customName: session.customName ?? customNames[`${session.provider}:${session.sessionId}`],
      title: session.title,
    })
    const paneGroupId = tabsStore.addTabToGroup(targetGroup, cwd, {
      title: `${display} (from ${sourceLabel})`,
      command: config.command,
      args,
    })
    if (!stillOpen()) return
    const ptyId = await waitForPinnedPty(room.scope, paneGroupId)
    if (!stillOpen()) return
    const msg = await daemonCliPost<MsgResponse>(room.scope, 'terminal/send-message', {
      session_id: ptyId,
      text: seed.text,
    })
    if (!stillOpen()) return
    const status = mapMsgResponseToStatus(msg)
    if (status.kind !== 'delivered') {
      throw new Error(continueSendError(status))
    }
  }, [continueSession, projectPath, customNames])

  const handleRenameSubmit = useCallback(async () => {
    if (!renamingSession || !renameValue.trim()) {
      setRenamingSession(null)
      return
    }
    try {
      await daemonCliPost(room.scope, 'chat/rename', {
        provider: renamingSession.provider,
        session_id: renamingSession.sessionId,
        custom_name: renameValue.trim(),
        // TR4: place the rename in this workspace.
        ...(renamingSession.project || projectPath
          ? { project_path: renamingSession.project || projectPath }
          : {}),
      })
      const key = `${renamingSession.provider}:${renamingSession.sessionId}`
      const nextName = renameValue.trim()
      setCustomNames((prev) => ({ ...prev, [key]: nextName }))
      setSessions((prev) => prev.map((s) => (
        s.sessionId === renamingSession.sessionId && s.provider === renamingSession.provider
          ? { ...s, customName: nextName }
          : s
      )))
      const tabsStore = room.tabs.getState()
      restampSessionTabs(
        collectStoreTabs(tabsStore),
        renamingSession.sessionId,
        nextName,
        tabsStore.setTabTitle,
      )
    } catch (err) {
      console.error('[chat-history] Failed to rename:', err)
      showToast(err instanceof Error ? err.message : String(err), 'error')
    }
    setRenamingSession(null)
  }, [renamingSession, renameValue, showToast])

  const handleSessionClick = useCallback(
    (session: ChatSession) => {
      if (!projectPath) return
      if (session.archived) {
        showToast('Restore first.')
        return
      }

      const config = PROVIDER_CONFIG[session.provider]
      if (!config) return

      const tabsStore = room.tabs.getState()
      const key = `${session.provider}:${session.sessionId}`
      const displayTitle = chatDisplayName({
        customName: session.customName ?? customNames[key],
        title: session.title,
      })

      // Determine if we're resuming across worktree boundaries.
      // When the current workspace branch differs from the session's origin,
      // we fork the session (--fork-session) so the original stays clean and
      // the new worktree gets its own conversation branch.
      // Claude CLI --resume uses the new cwd for file operations, so the
      // worktree re-basing happens automatically via the terminal's cwd.
      //
      // originBranch is null for sessions created in the main repo (not a worktree).
      // worktreePath is null for the main workspace. We use worktreePath presence
      // (not branch name) to determine if we're actually in a worktree, since the
      // main workspace always has a branch name like "main" even though it's not
      // a worktree.
      const isCurrentlyInWorktree = activeWorkspace?.worktreePath != null
      const sessionFromWorktree = session.originBranch != null
      const isCrossWorktree =
        // Both in worktrees but different ones
        (sessionFromWorktree && isCurrentlyInWorktree && session.originBranch !== activeWorkspace?.branch)
        // One is a worktree, the other is main repo
        || (sessionFromWorktree !== isCurrentlyInWorktree)

      // The agent's own conversation lives in its pinned Chat tab. A
      // second `--resume` tab would run two harnesses on one transcript
      // (and the daemon refuses it), so focus Chat instead. The daemon's
      // id wins; the Chat pane's stamped id covers it before that read
      // lands. A cross-worktree fork is a new conversation and may open.
      if (!isCrossWorktree) {
        const pinnedChat = findPinnedChatTab(tabsStore.tabs, projectPath)
        const canonicalId = pinnedWorkspaceSessionId ?? pinnedChat?.sessionId ?? null
        if (canonicalId && canonicalId === session.sessionId) {
          if (pinnedChat) {
            tabsStore.setActiveTab(pinnedChat.tab.id)
          } else {
            showToast("This is the agent's own conversation. Open it from the agent's Chat tab.")
          }
          return
        }
      }

      // Build resume args. Two shapes depending on provider:
      //   - Flag-style (Claude/Cursor/Gemini/Pi): `<preset-args> <flag> <uuid>`.
      //   - Subcommand-style (Codex): `<preset-args> <subcommand> <uuid>`
      //     (`codex --yolo resume <id>`). Same Settings → LLMs flags as a
      //     fresh launch; global flags sit in front of the subcommand.
      let args: string[]
      if (config.resumeSubcommand) {
        const presetArgs = getPresetArgsForProvider(session.provider)
        args = [...presetArgs, config.resumeSubcommand, session.sessionId]
      } else if (config.resumeFlag) {
        const presetArgs = getPresetArgsForProvider(session.provider)
        args = [...presetArgs, config.resumeFlag, session.sessionId]
      } else {
        args = [session.sessionId]
      }
      if (isCrossWorktree && config.command === 'claude') {
        args.push('--fork-session')
      }

      const title = isCrossWorktree && session.originBranch
        ? `${displayTitle} (from ${session.originBranch})`
        : displayTitle

      // Re-surface dedup: if a tab is already this conversation
      // (`conversationId` first, then resume argv), focus it instead
      // of opening a duplicate. Post-restore extras have conversationId
      // and empty command/args — matching on argv alone duplicated.
      // Cross-worktree forks are exempt: --fork-session is a new branch.
      if (!isCrossWorktree) {
        const ids = new Set([session.sessionId])
        const groups: Array<{ tabs: typeof tabsStore.tabs, idx: number }> = [
          { tabs: tabsStore.tabs, idx: 0 },
          ...tabsStore.extraGroups.map((g, i) => ({ tabs: g.tabs, idx: i + 1 })),
        ]
        for (const { tabs, idx } of groups) {
          for (const tab of tabs) {
            const hit = findChatSessionInTab(tab, ids)
            if (!hit) continue
            tabsStore.setTabTitle(tab.id, title, { locked: true })
            if (idx === 0) {
              tabsStore.setActiveTab(tab.id)
            } else {
              tabsStore.setActiveTabInGroup(idx, tab.id)
            }
            return
          }
        }
      }

      // If split into columns, open in the rightmost group
      const targetGroup = tabsStore.splitCount > 1 ? tabsStore.splitCount - 1 : 0

      tabsStore.addTabToGroup(targetGroup, projectPath, {
        title,
        command: config.command,
        args,
        locked: true,
        // TR20: a fork is a new conversation; its id is adopted later. The
        // source id would share the source chat's Thread and Chats name.
        ...(isCrossWorktree && config.command === 'claude' ? {} : { conversationId: session.sessionId }),
      })
      const st = room.tabs.getState()
      restampSessionTabs(
        collectStoreTabs(st),
        session.sessionId,
        displayTitle,
        st.setTabTitle,
      )
    },
    [projectPath, customNames, activeWorkspace, showToast, pinnedWorkspaceSessionId]
  )

  const handleSearchKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (e.key === 'Escape') {
        setSearchQuery('')
        setSelectedIndex(-1)
      } else if (e.key === 'Enter' && e.metaKey) {
        e.preventDefault()
        handleAgenticSearch()
      } else if (e.key === 'Enter' && !e.metaKey && selectedIndex >= 0 && selectedIndex < flatSessions.length) {
        e.preventDefault()
        handleSessionClick(flatSessions[selectedIndex])
      } else if (e.key === 'ArrowDown') {
        e.preventDefault()
        setSelectedIndex((i) => Math.min(i + 1, flatSessions.length - 1))
      } else if (e.key === 'ArrowUp') {
        e.preventDefault()
        setSelectedIndex((i) => Math.max(i - 1, -1))
      }
    },
    [handleAgenticSearch, handleSessionClick, flatSessions, selectedIndex]
  )

  // Empty-state keys on the resolved host path (not `activeProject`): when
  // bound by `projectPath` we can have a valid host path before the matching
  // project row is loaded into the store. `fetchSessions` already no-ops on
  // an undefined path, so this only blanks the panel when there's genuinely
  // no workspace to show.
  if (!projectPath) {
    return (
      <div className="h-full flex items-center justify-center p-4">
        <p className="text-[11px] text-[var(--color-text-muted)]">No project selected</p>
      </div>
    )
  }

  return (
    <div className="h-full flex flex-col overflow-hidden relative">
      {/* Search and Refresh, where the Files drawer keeps its filter. */}
      <ChatFilterBar
        query={searchQuery}
        onQueryChange={setSearchQuery}
        onKeyDown={handleSearchKeyDown}
        inputRef={searchInputRef}
        onRefresh={() => fetchSessions(true)}
        onAgentSearch={handleAgenticSearch}
      />

      {/* Content */}
      <div className="flex-1 overflow-y-auto border-t border-[var(--color-border)]" onKeyDown={moveRowFocus} data-tour="chats-list">
        {loading ? (
          <div className="px-3 py-6 flex items-center justify-center gap-2 text-[11px] text-[var(--color-text-muted)]" role="status">
            <Spinner />
            Loading chats&hellip;
          </div>
        ) : error ? (
          <div className="px-3 py-6 flex flex-col items-center gap-2" role="alert">
            <p className="text-[11px] text-[var(--color-status-error-soft)]">Failed to load history</p>
            <Button variant="quiet" onClick={() => fetchSessions(true)}>Retry</Button>
          </div>
        ) : sessions.length === 0 && sandboxSessions.length === 0 ? (
          <div className="px-3 py-6 text-center">
            <p className="text-[11px] text-[var(--color-text-muted)]">No conversations yet</p>
          </div>
        ) : searchQuery.trim() && flatSessions.length === 0 ? (
          <div className="px-3 py-6 text-center">
            <p className="text-[11px] text-[var(--color-text-muted)]">No matching conversations</p>
          </div>
        ) : (
          <>
            {(() => {
              // Shared row renderer + flat index for search keyboard nav.
              let flatIndex = 0
              const renderSessionRow = (session: ChatSession): React.JSX.Element => {
                const idx = flatIndex++
                const isSelected = idx === selectedIndex
                return (
                  <button
                    key={`${session.provider}-${session.sessionId}`}
                    ref={isSelected ? selectedRowRef : undefined}
                    data-chat-row=""
                    data-k2-focus=""
                    className={`${CHAT_ROW} ${isSelected ? CHAT_ROW_SELECTED : CHAT_ROW_HOVER}`}
                    onClick={() => {
                      if (renamingSession?.sessionId === session.sessionId && renamingSession?.provider === session.provider) return
                      handleSessionClick(session)
                    }}
                    onContextMenu={(e) => handleContextMenu(session, e)}
                  >
                    <ProviderIcon provider={session.provider} />

                    <div className="flex-1 min-w-0 flex flex-col justify-center">
                      {renamingSession?.sessionId === session.sessionId && renamingSession?.provider === session.provider ? (
                        <input
                          ref={renameInputRef}
                          type="text"
                          value={renameValue}
                          onChange={(e) => setRenameValue(e.target.value)}
                          onKeyDown={(e) => {
                            e.stopPropagation()
                            if (e.key === 'Enter') { e.preventDefault(); handleRenameSubmit() }
                            if (e.key === 'Escape') { e.preventDefault(); setRenamingSession(null) }
                          }}
                          onKeyUp={(e) => e.stopPropagation()}
                          onKeyPress={(e) => e.stopPropagation()}
                          onBlur={handleRenameSubmit}
                          onClick={(e) => e.stopPropagation()}
                          onMouseDown={(e) => e.stopPropagation()}
                          aria-label="Chat name"
                          className="text-[13px] leading-tight bg-[var(--color-wash-1)] border border-[var(--color-accent)] text-[var(--color-text-primary)] px-1 py-0 outline-none w-full"
                          maxLength={100}
                        />
                      ) : (
                        <>
                          <span className={CHAT_ROW_NAME}>
                            {chatDisplayName({
                              customName: session.customName ?? customNames[`${session.provider}:${session.sessionId}`],
                              title: session.title,
                            })}
                          </span>
                          {session.messageCount > 0 && (
                            <span className={CHAT_ROW_META}>
                              {session.messageCount} message{session.messageCount !== 1 ? 's' : ''}
                            </span>
                          )}
                        </>
                      )}
                    </div>

                    <DateWithHeartbeat
                      timestamp={session.timestamp}
                      heartbeat={heartbeatSessionIds.has(session.sessionId)}
                    />
                  </button>
                )
              }

              const section = (
                label: string,
                open: boolean,
                onToggle: () => void,
                count: number,
                body: React.ReactNode,
              ): React.JSX.Element => (
                <div className="border-b border-[var(--color-border)]">
                  <ChatSectionHeader label={label} open={open} onToggle={onToggle} count={count} />
                  {open && <div className="pb-1">{body}</div>}
                </div>
              )

              return (
                <>
                  {section('Pinned', showPinned, () => setShowPinned((v) => !v), pinnedSessions.length,
                    pinnedSessions.length === 0
                      ? <p className={CHAT_SECTION_NOTE}>No pinned chats</p>
                      : pinnedSessions.map(renderSessionRow),
                  )}

                  {/* General: date buckets only. */}
                  {section('General', showGeneral, () => setShowGeneral((v) => !v), generalCount,
                    generalCount === 0
                      ? <p className={CHAT_SECTION_NOTE}>No chats</p>
                      : DATE_GROUP_ORDER.map((group) => {
                          const items = generalByDate.get(group)
                          if (!items || items.length === 0) return null
                          return (
                            <div key={group} className="mb-0.5">
                              <div className="px-3 pt-1">
                                <span className="text-[10px] font-semibold uppercase tracking-wider text-[var(--color-text-muted)]">
                                  {group}
                                </span>
                                <div className="mt-1 h-px bg-[var(--color-wash-1)]" />
                              </div>
                              {items.map(renderSessionRow)}
                            </div>
                          )
                        }),
                  )}

                  {/* Chats other apps started through the API (host sessions;
                      close is minimise). */}
                  {section('Started by other apps', showApi, () => setShowApi((v) => !v), apiSessions.length,
                    apiSessions.length === 0
                      ? <p className={CHAT_SECTION_NOTE}>No chats started by other apps</p>
                      : apiSessions.map((s) => (
                          <button
                            key={s.sessionId}
                            type="button"
                            onClick={() => handleApiClick(s)}
                            title={tip(s.live ? 'Open this chat' : 'Resume this chat')}
                            data-chat-row=""
                            data-k2-focus=""
                            className={`${CHAT_ROW} ${CHAT_ROW_HOVER}`}
                          >
                            <span
                              className={`w-1.5 h-1.5 rounded-[var(--radius-badge)] flex-shrink-0 ${
                                s.live
                                  ? 'bg-[var(--color-status-ok)]'
                                  : 'bg-[var(--color-text-muted)]'
                              }`}
                            />
                            <div className="flex-1 min-w-0 flex flex-col justify-center">
                              <span className={CHAT_ROW_NAME}>{s.agentName}</span>
                              <span className={CHAT_ROW_META}>
                                {s.live ? 'Live' : 'Idle'}
                              </span>
                            </div>
                            <DateWithHeartbeat
                              timestamp={s.lastSeenAt > 1e12 ? s.lastSeenAt : s.lastSeenAt * 1000}
                              heartbeat={heartbeatSessionIds.has(s.sessionId)}
                            />
                          </button>
                        )),
                  )}

                  {section('Archived', showArchived, () => setShowArchived((v) => !v), archivedSessions.length,
                    archivedSessions.length === 0
                      ? <p className={CHAT_SECTION_NOTE}>No archived chats</p>
                      : archivedSessions.map(renderSessionRow),
                  )}
                </>
              )
            })()}
          </>
        )}

        {/* ── Section: Imported Threads (arrived with a clone; daemon list) ── */}
        <ImportedThreadsSection projectPath={projectPath ?? null} />

        {/* ── Section: API-triggered cell sessions ("Sandboxed" only when the daemon says so) ── */}
        {sandboxSessions.length > 0 && (() => { const sbx = sandboxChatLabels(sandboxSessions); return (
          <div className="border-b border-[var(--color-border)]">
            <ChatSectionHeader
              label={sbx.header}
              open={showSandbox}
              onToggle={() => setShowSandbox((v) => !v)}
              count={sandboxSessions.length}
              labelClassName="text-[var(--color-status-warn-text)]"
            />
            {showSandbox && <div className="pb-1">{sandboxSessions.map((s) => (
              <button
                key={s.sessionId}
                onClick={() => handleSandboxClick(s)}
                disabled={reopening === s.sessionId || s.sandboxed === false || s.reopenable === false}
                title={tip(s.sandboxed === true ? 'Re-launch this chat inside its sandbox' : sbx.line(s))}
                data-chat-row=""
                data-k2-focus=""
                className={`${CHAT_ROW} ${CHAT_ROW_HOVER} disabled:opacity-50`}
              >
                <span className="w-1.5 h-1.5 rounded-[var(--radius-badge)] bg-[var(--color-status-warn-soft)] flex-shrink-0" />
                <div className="flex-1 min-w-0 flex flex-col justify-center">
                  <span className={CHAT_ROW_NAME}>{s.title}</span>
                  <span className={CHAT_ROW_META}>
                    {reopening === s.sessionId ? 'launching in sandbox…' : sbx.line(s)}
                  </span>
                </div>
                <DateWithHeartbeat
                  timestamp={s.timestamp}
                  heartbeat={heartbeatSessionIds.has(s.sessionId)}
                />
              </button>
            ))}</div>}
          </div>
        ) })()}
      </div>

      {continueSession && (
        <ContinueNewChatDialog
          source={{
            provider: continueSession.provider,
            sessionId: continueSession.sessionId,
            projectPath: continueSession.project || projectPath || '',
            displayName: chatDisplayName({
              customName: continueSession.customName ?? customNames[`${continueSession.provider}:${continueSession.sessionId}`],
              title: continueSession.title,
            }),
          }}
          onClose={closeContinue}
          onSpawn={spawnHistoryContinue}
        />
      )}

    </div>
  )
}
