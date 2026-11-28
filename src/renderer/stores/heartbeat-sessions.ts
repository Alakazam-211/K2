import { create, type StoreApi, type UseBoundStore } from 'zustand'
import { invoke } from '@tauri-apps/api/core'
import { terminalListRunning } from '@/lib/terminal-daemon'
import { daemonCliGet, RecoveringError } from '@/lib/daemon-cli'
import { asArray } from '@/lib/as-array'
import { isBuiltinAgentType } from '@/lib/agent-type'
import {
  subscribeToWorkspaceTabEvents,
  type HeartbeatRosterChangedEvent,
  type HeartbeatStateChangedEvent,
  type UnsubscribeFn,
} from '@/stores/session-events'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { nextDueRefetchDelay } from '@/lib/heartbeat-wait'

/**
 * Heartbeat sessions store — drives the sidebar Heartbeats panel.
 *
 * Joins three sources for the active workspace:
 *   1. agent_heartbeats rows (active + archived) — via Tauri commands
 *   2. running-agents telemetry — to derive the live indicator
 *   3. CLI session-id history — to know if a row is "Resumable"
 *
 * The panel polls; transitions are not WebSocket-driven yet — see
 * `.k2so/prds/heartbeats-sidebar-audit.md` Phase 2.4 for the lazy
 * subscription rationale (silent autonomous heartbeats avoid the
 * full grid WS bandwidth cost).
 */

export type HeartbeatSessionState = 'live' | 'resumable' | 'scheduled' | 'archived'

export interface HeartbeatRow {
  id: string
  projectId: string
  name: string
  frequency: string
  specJson: string
  /** The daemon's schedule words ("Daily 9 AM", "Every 5m", the raw cron),
   *  one describer in k2-core for every client. Older servers omit it. */
  scheduleText?: string
  wakeupPath: string
  enabled: boolean
  lastFired: string | null
  lastSessionId: string | null
  /** True when delivery is the workspace pinned chat (not lastSessionId). */
  useWorkspaceSession?: boolean
  sessionProvider?: string | null
  archivedAt: string | null
  createdAt: number
  /** Daemon-side terminal id of the live PTY currently attached to
   *  this heartbeat, or null when no PTY is alive. Stamped at spawn
   *  time inside smart_launch; cleared on PTY exit (child-exit
   *  observer) or on lazy cleanup when openHeartbeatTab observes the
   *  PTY no longer exists. The TabBar uses this to detect "this open
   *  tab is the live heartbeat session" without depending on
   *  per-tab stamped metadata. See migration 0036 +
   *  `.k2/prds/heartbeat-active-session-tracking.md`. */
  activeTerminalId?: string | null
  /** S5 — the daemon's reason this row is not firing, rendered through
   *  `lib/heartbeat-wait.ts`. Older daemons omit these. */
  waitReason?: string | null
  waitDetail?: string | null
  disabledReason?: string | null
  scheduleError?: string | null
  /** Heartbeat S3/S4 (HB24) — UTC RFC3339 of the next fire the daemon
   *  expects (a past value = due or overdue), and when `waitReason` last
   *  changed (`no_ticks`: the last scheduler tick). Servers without
   *  `heartbeat-next-fire` omit them. The drawer renders them; it never
   *  computes a schedule (HB1). */
  nextFireAt?: string | null
  waitSince?: string | null
}

export interface HeartbeatEntry {
  /** The DB row. */
  row: HeartbeatRow
  /** Derived display state. */
  state: HeartbeatSessionState
  /** Live PTY terminal id when state === 'live'; null otherwise.
   *  Display-only. The row click does not read it. */
  liveTerminalId: string | null
}

export interface HeartbeatSessionsState {
  /** Active (non-archived) heartbeats for the currently-loaded project. */
  active: HeartbeatEntry[]
  /** Archived heartbeats — rendered in the sidebar's collapsed
   *  Archived section. */
  archived: HeartbeatEntry[]
  /** projectPath the cached lists belong to; null when never loaded. */
  loadedFor: string | null
  /** True while a refresh is in-flight (suppresses overlapping polls). */
  loading: boolean
  /** Last error from the refresh path. The panel surfaces this directly
   *  instead of silently rendering an empty list. */
  lastError: string | null

  refresh: (projectPath: string) => Promise<void>
  /** Clear cached state (call when no workspace is active). */
  clear: () => void
  /** 0.39.39 (#677.1) — apply a daemon `heartbeat_state_changed` broadcast.
   *  Flips the matching row's live flag without a poll. The event only
   *  carries `live` (no terminal id), so live=true sets state 'live' (and
   *  preserves any known liveTerminalId); live=false re-derives the
   *  idle state (resumable/scheduled) from the row. Matches on
   *  (projectId, heartbeat name). No-op when the row isn't loaded. */
  applyHeartbeatLive: (projectId: string, agent: string, live: boolean) => void
  /** Heartbeat-drawer live-update fix — apply a daemon
   *  `heartbeat_roster_changed` broadcast (a CRUD mutation from ANY
   *  source: CLI, Settings, another window). The event carries no row
   *  data by design, so this re-fetches the loaded list via `refresh()`
   *  (trailing-debounced 250ms — a CLI batch emits one event per
   *  mutation and should coalesce into a single re-fetch). No-op when no
   *  workspace is loaded or when the loaded rows prove a different
   *  project. */
  applyRosterChanged: (projectId: string) => void
}

/** Idle (non-live) display state for a heartbeat row: resumable when it
 *  has a prior CLI session id, else scheduled. Archived rows are handled
 *  by the caller (they never go live). */
function idleStateForRow(row: HeartbeatRow): HeartbeatSessionState {
  if (row.lastSessionId && row.lastSessionId.length > 0) return 'resumable'
  return 'scheduled'
}

interface RunningAgentInfo {
  terminalId: string
  cwd: string
  command: string | null
}

/** Heartbeat-drawer live-update fix — trailing debounce for roster
 *  refreshes. The store has no existing coalescing pattern, so this local
 *  timer is the mechanism: a burst of CRUD mutations (a CLI script emits
 *  one `heartbeat_roster_changed` per call) collapses into a single list
 *  re-fetch, 250ms after the last event — long enough to swallow a burst,
 *  short enough to still feel live. */
const ROSTER_REFRESH_DEBOUNCE_MS = 250

/**
 * Map a heartbeat row to its display state by joining against running PTY
 * telemetry. The match is approximate — heartbeat-spawned PTYs use a
 * `wake-<agent>-<uuid>` terminal id and don't carry the heartbeat name on
 * the wire today, so we fall back to "any PTY for this agent in this
 * project" as a liveness proxy. Will tighten when the daemon learns to
 * tag PTYs with their owning heartbeat row in P3.x.
 */
function deriveState(
  row: HeartbeatRow,
  agentName: string | null,
  projectPath: string,
  running: RunningAgentInfo[],
): { state: HeartbeatSessionState; liveTerminalId: string | null } {
  if (row.archivedAt) {
    return { state: 'archived', liveTerminalId: null }
  }
  // Liveness proxy: any wake-* PTY whose cwd matches the project root.
  // Tighten in P3.x once heartbeat→PTY linking is explicit.
  const live = agentName
    ? running.find(
        (r) =>
          r.terminalId.startsWith(`wake-${agentName}-`) &&
          r.cwd.startsWith(projectPath),
      )
    : null
  if (live) {
    return { state: 'live', liveTerminalId: live.terminalId }
  }
  if (row.lastSessionId && row.lastSessionId.length > 0) {
    return { state: 'resumable', liveTerminalId: null }
  }
  return { state: 'scheduled', liveTerminalId: null }
}

/**
 * Display state for a heartbeat row loaded from a REMOTE daemon
 * (0.40.48 — the sidebar previously ALWAYS read the LOCAL machine, see
 * `refresh`). Remote rows don't get the local wake-PTY liveness proxy
 * (`terminalListRunning` lists THIS Mac's PTYs, not the host's); instead
 * we trust the row's own `activeTerminalId` — the daemon stamps it at
 * spawn and clears it on PTY exit (migration 0036), so it IS the
 * daemon-authoritative "a live PTY is attached" signal. Older remote
 * daemons that predate the column simply omit it → rows derive to
 * resumable/scheduled, never falsely live.
 */
function deriveRemoteState(
  row: HeartbeatRow,
): { state: HeartbeatSessionState; liveTerminalId: string | null } {
  if (row.archivedAt) {
    return { state: 'archived', liveTerminalId: null }
  }
  if (row.activeTerminalId) {
    return { state: 'live', liveTerminalId: row.activeTerminalId }
  }
  return { state: idleStateForRow(row), liveTerminalId: null }
}

/**
 * Pick the workspace's primary agent. Same resolution the
 * WorkspacePanel header uses so the live-state liveness check
 * keys on the right agent. Without this, a `custom` workspace
 * that also keeps a `k2so-agent` template alongside its custom
 * agent would resolve to the alphabetically-first dir
 * (`k2so-agent`) and miss the actual primary's wake- PTYs.
 */
export async function resolvePrimaryAgent(projectPath: string): Promise<string | null> {
  try {
    const list = await invoke<Array<{ name: string; isManager?: boolean; agentType?: string }>>(
      'k2_agents_list',
      { projectPath },
    )
    if (list.length === 0) return null
    // Read agentMode from the projects store (no IPC needed; already
    // synced). Fall back to alphabetical first only when the store
    // doesn't have the project — defensive, shouldn't happen in normal
    // flows since refresh is only called for active workspaces.
    const { useProjectsStore } = await import('@/stores/projects')
    const project = useProjectsStore.getState().projects.find((p) => p.path === projectPath)
    const agentMode = project?.agentMode ?? 'off'
    if (agentMode === 'manager' || agentMode === 'coordinator' || agentMode === 'pod') {
      return (
        list.find((a) => a.isManager || a.agentType === 'manager' || a.agentType === 'coordinator')?.name
        ?? list[0].name
      )
    }
    if (agentMode === 'custom') {
      return list.find((a) => a.agentType === 'custom')?.name ?? list[0].name
    }
    if (agentMode === 'agent') {
      // Stage A dual-read: `k2` and legacy `k2so` are the same builtin type.
      return list.find((a) => isBuiltinAgentType(a.agentType))?.name ?? list[0].name
    }
    return list[0].name
  } catch {
    return null
  }
}

/** One room's heartbeat rows (Home M4, MS14 "heartbeat-sessions: per
 *  room"). The primary room's instance is `useHeartbeatSessionsStore`; a
 *  pinned room builds its own on its scope, so B's rows never come from A
 *  and two rooms never thrash one `loadedFor`. */
export interface HeartbeatSessionsBinding {
  scope: ServerScope
  /** May it run this computer's commands (`k2_agents_list`) to enrich
   *  liveness? Only for this computer's daemon. */
  localCommands: boolean
}

export type HeartbeatSessionsStore = UseBoundStore<StoreApi<HeartbeatSessionsState>> & {
  /** (Re)subscribe the live-dot stream to `projectPath` (null tears it
   *  down). */
  subscribeLive(projectPath: string | null): void
  unsubscribeLive(): void
}

export function createHeartbeatSessionsStore(binding: HeartbeatSessionsBinding): HeartbeatSessionsStore {
  const { scope } = binding
  let rosterRefreshTimer: ReturnType<typeof setTimeout> | null = null
  // Heartbeat S4 (HB29): one-shot refetch when the earliest row's
  // `nextFireAt + 120 s` passes, so a row that went overdue (or whose
  // server stopped ticking — `no_ticks` is read-time, no event) picks up
  // the daemon's reason. Not a poll: a deadline already behind us never
  // re-arms. Per room (this closure), never module state.
  let dueRefetchTimer: ReturnType<typeof setTimeout> | null = null
  const disarmDueRefetch = (): void => {
    if (dueRefetchTimer !== null) clearTimeout(dueRefetchTimer)
    dueRefetchTimer = null
  }
  const armDueRefetch = (): void => {
    disarmDueRefetch()
    if (!scope.serverSupports('heartbeat-next-fire')) return
    const { active, loadedFor } = store.getState()
    if (!loadedFor) return
    const delay = nextDueRefetchDelay(active.map((e) => e.row), Date.now())
    if (delay === null) return
    const fire = (): void => {
      dueRefetchTimer = null
      const state = store.getState()
      if (!state.loadedFor) return
      if (state.loading) {
        dueRefetchTimer = setTimeout(fire, ROSTER_REFRESH_DEBOUNCE_MS)
        return
      }
      void state.refresh(state.loadedFor)
    }
    dueRefetchTimer = setTimeout(fire, delay)
  }
  const store = create<HeartbeatSessionsState>((set, get) => ({
  active: [],
  archived: [],
  loadedFor: null,
  loading: false,
  lastError: null,

  refresh: async (projectPath: string): Promise<void> => {
    if (get().loading) return
    set({ loading: true, lastError: null })

    try {
      // Roster always comes from the ACTIVE host's daemon via
      // `/cli/heartbeat/*` (host-aware daemonCliGet) — same path the CLI
      // and remote panel use. Pre-0.40.65 the LOCAL host still went through
      // Tauri `k2_heartbeat_list` → in-process k2_core DB. That process
      // can open a *different* file than the long-running daemon (Stage A
      // dual-read prefers `k2.db` when present; a stray empty `k2.db` made
      // the drawer report "Project not found" while the sidebar — which
      // already used the daemon — listed the workspace fine).
      //
      // Local still enriches liveness with in-app PTY telemetry when
      // available; remote trusts daemon-stamped `activeTerminalId`.
      const isRemote = scope.isRemote || !binding.localCommands
      // Remote hosts must never land a non-array in the store — panel
      // render does `[...active].sort` and would black-screen the SPA.
      const activeRows = asArray<HeartbeatRow>(
        await daemonCliGet(scope, 'heartbeat/list', { project: projectPath }),
      )
      const archivedRows = asArray<HeartbeatRow>(
        await daemonCliGet(scope, 'heartbeat/list-archived', {
          project: projectPath,
        }),
      )

      let active: HeartbeatEntry[]
      if (isRemote) {
        active = activeRows.map((row) => ({
          row,
          ...deriveRemoteState(row),
        }))
      } else {
        const [running, agentName] = await Promise.all([
          terminalListRunning(scope).catch((): RunningAgentInfo[] => []),
          resolvePrimaryAgent(projectPath),
        ])
        const runningList = asArray<RunningAgentInfo>(running)
        active = activeRows.map((row) => ({
          row,
          ...deriveState(row, agentName, projectPath, runningList),
        }))
      }
      const archived: HeartbeatEntry[] = archivedRows.map((row) => ({
        row,
        state: 'archived' as const,
        liveTerminalId: null,
      }))

      set({ active, archived, loadedFor: projectPath, loading: false })
      armDueRefetch()
    } catch (err) {
      // A recovering remote host is not an error state for THIS panel —
      // cliFetch failed fast by design (0.40.48 storm killer). Keep
      // whatever is on screen; the next roster event / refresh after
      // recovery re-fetches. Surfacing it as lastError would flash scary
      // red text during every brief reconnect.
      if (err instanceof RecoveringError) {
        set({ loading: false })
        return
      }
      const msg = String(err)
      console.error('[heartbeat-sessions] refresh failed:', msg)
      // 0.40.48: record WHICH project this (failed) load was for. Leaving
      // `loadedFor` stale meant HeartbeatsPanel's `showingForLoadedProject`
      // gate never opened after a failure — the panel sat on "Loading…"
      // forever and `lastError`'s branch was unreachable (the error was
      // silently masked). With `loadedFor` set, the panel renders the
      // error state instead. Rows from a previously-shown project are
      // cleared so an error can never sit above another workspace's
      // heartbeats; same-project rows are kept (a transient re-refresh
      // failure shouldn't wipe good data).
      set((state) => ({
        loading: false,
        lastError: msg,
        loadedFor: projectPath,
        active: state.loadedFor === projectPath ? state.active : [],
        archived: state.loadedFor === projectPath ? state.archived : [],
      }))
    }
  },

  clear: () => {
    disarmDueRefetch()
    set({ active: [], archived: [], loadedFor: null, lastError: null })
  },

  applyHeartbeatLive: (projectId: string, agent: string, live: boolean): void => {
    set((state) => {
      let changed = false
      const active = state.active.map((entry) => {
        const row = entry.row
        if (row.projectId !== projectId || row.name !== agent) return entry
        if (row.archivedAt) return entry // archived rows never go live
        const nextState: HeartbeatSessionState = live ? 'live' : idleStateForRow(row)
        // live=true keeps any known liveTerminalId (the event omits it, so
        // we don't have a fresher one); live=false clears it.
        const nextTerminalId = live ? entry.liveTerminalId : null
        if (entry.state === nextState && entry.liveTerminalId === nextTerminalId) return entry
        changed = true
        return { ...entry, state: nextState, liveTerminalId: nextTerminalId }
      })
      return changed ? { active } : {}
    })
  },

  applyRosterChanged: (projectId: string): void => {
    const { loadedFor, active, archived } = get()
    if (!loadedFor) return
    // The tab-events socket is already filtered to the subscribed
    // workspace path, so projectId is a secondary guard: skip only when
    // the loaded rows PROVE the event belongs to a different project. An
    // empty list can't prove anything — and the first-ever add is exactly
    // the case this event exists for — so it falls through to the refresh.
    const knownProjectId =
      active[0]?.row.projectId ?? archived[0]?.row.projectId ?? null
    if (projectId && knownProjectId && knownProjectId !== projectId) return

    const fire = (): void => {
      rosterRefreshTimer = null
      const state = get()
      // Re-read at fire time — a workspace switch/close mid-debounce
      // must refresh the CURRENT workspace (or nothing at all).
      if (!state.loadedFor) return
      if (state.loading) {
        // refresh() silently drops overlapping calls; re-arm so the
        // nudge isn't lost behind an in-flight refresh (`loading` always
        // clears — both the success and error paths reset it).
        rosterRefreshTimer = setTimeout(fire, ROSTER_REFRESH_DEBOUNCE_MS)
        return
      }
      void state.refresh(state.loadedFor)
    }
    if (rosterRefreshTimer !== null) clearTimeout(rosterRefreshTimer)
    rosterRefreshTimer = setTimeout(fire, ROSTER_REFRESH_DEBOUNCE_MS)
  },
}))

  let hbEventsUnsub: UnsubscribeFn | null = null
  let hbSubscribedPath: string | null = null

  const unsubscribeLive = (): void => {
    if (hbEventsUnsub) {
      hbEventsUnsub()
      hbEventsUnsub = null
    }
    hbSubscribedPath = null
  }

  const subscribeLive = (projectPath: string | null): void => {
    if (!scope.serverSupports('daemon-broadcasts')) {
      // Unsupported daemon — drop any stale subscription and rely on the
      // refresh-time derivation fallback.
      unsubscribeLive()
      return
    }
    if (projectPath === hbSubscribedPath) return
    if (hbEventsUnsub) {
      hbEventsUnsub()
      hbEventsUnsub = null
    }
    hbSubscribedPath = projectPath
    if (!projectPath) return
    hbEventsUnsub = subscribeToWorkspaceTabEvents(scope, projectPath, {
      onHeartbeatStateChanged: (e: HeartbeatStateChangedEvent) => {
        // `project` is the project id. The event has no session id;
        // this only flips the live dot (settings refetches the list).
        store.getState().applyHeartbeatLive(e.project, e.agent, e.live)
      },
      onHeartbeatRosterChanged: (e: HeartbeatRosterChangedEvent) => {
        // CRUD nudge (add/remove/archive/…) from any mutation source —
        // re-fetch the roster. Debounced inside the store.
        store.getState().applyRosterChanged(e.projectId)
      },
      // Re-snapshot on (re)connect to backfill liveness missed during a drop.
      onHello: () => {
        const loadedFor = store.getState().loadedFor
        if (loadedFor) void store.getState().refresh(loadedFor)
      },
    })
  }

  return Object.assign(store, { subscribeLive, unsubscribeLive })
}

// 0.39.39 (#677.1) — push-primary heartbeat live-dot. The per-renderer
// derive-vs-`terminal/list-running` join (`deriveState`) only reflects
// liveness at refresh time and never updates a headless/remote-driven
// wake. Against a daemon that emits the Wave B broadcasts we subscribe to
// `heartbeat_state_changed` and flip the row's live flag directly; the
// `refresh()` derivation remains the initial snapshot + the fallback when
// the daemon doesn't support the broadcast. The subscription is keyed on
// the loaded workspace path and swapped when the workspace changes.

/** The primary room's heartbeat rows (the window's server). */
export const useHeartbeatSessionsStore: HeartbeatSessionsStore = createHeartbeatSessionsStore({
  scope: primaryScope(),
  localCommands: true,
})

/** Primary room: (re)subscribe the live-dot stream to `projectPath`. */
export function subscribeHeartbeatLive(projectPath: string | null): void {
  useHeartbeatSessionsStore.subscribeLive(projectPath)
}

/** Primary room: tear down the live-dot subscription. Idempotent. */
export function unsubscribeHeartbeatLive(): void {
  useHeartbeatSessionsStore.unsubscribeLive()
}
