import { useHeartbeatSessionsStore } from '@/stores/heartbeat-sessions'
import type { TabsRoomDeps } from './tabs-state'

/** Project path → id (+ primary workspace) for host-session tab routing.
 *  Ledger sales pilot: api- SessionAdded must park under the event's
 *  workspace, not the focused strip. Lazy ref avoids projects↔tabs cycle. */
export type ProjectPathEntry = {
  id: string
  path: string
  /** First workspace id by tabOrder (layout key `${projectId}:${workspaceId}`). */
  primaryWorkspaceId: string | null
  /** When true, do not auto-adopt API host-session / sandbox tabs. */
  hideApiSessions?: boolean
  /** The workspace's "Show the Design tab" setting
   *  (`projects.design_mode_enabled`, once "Design mode"). Missing (an older
   *  daemon) → on. */
  designMode?: boolean
  /** The workspace's "Show the Mobile tab" setting
   *  (`projects.mobile_tab_enabled`, 0250): null / missing = auto (shown
   *  while the server can run a phone), true = on, false = off. */
  mobileTab?: boolean | null
  /** The workspace's "Sessions in the Thread" setting
   *  (`projects.sessions_in_thread`, 0356). Missing (an older daemon) → off. */
  sessionsInThread?: boolean
}
function normalizeFsPath(p: string): string {
  if (!p) return ''
  const t = p.replace(/\/+$/, '')
  return t.length === 0 ? '/' : t
}
/** Resolve a project in `list` whose path equals (or is a parent of) `cwd`.
 *  `list` is always ONE room's own project list (MS3): a path is only an
 *  identity inside the server it came from. */
function findProjectForPathIn(list: ProjectPathEntry[], cwd: string): ProjectPathEntry | null {
  const n = normalizeFsPath(cwd)
  if (!n || n === '/') return null
  // Prefer exact path match; then longest registered path that is a parent
  // of cwd (host-session cwd is the workspace root for F1 host cells).
  let best: ProjectPathEntry | null = null
  for (const p of list) {
    const pp = normalizeFsPath(p.path)
    if (!pp) continue
    if (pp === n) return p
    if (n.startsWith(pp + '/')) {
      if (!best || normalizeFsPath(best.path).length < pp.length) best = p
    }
  }
  return best
}

// Primary-room deps: the stores around tabs register their getters here
// (projects.ts / presets.ts import tabs.ts, so they cannot be imported back).
// Unregistered (a vitest unit that never imports projects.ts) they read as
// "nothing": no project list, no foreground, a no-op activate, the global
// default agent, no presets.
const primaryDeps: TabsRoomDeps = {
  projectsPathIndex: () => [],
  activeProjectId: () => null,
  activateProject: () => {},
  projectDefaultAgent: () => undefined,
  presets: () => null,
  heartbeatEntries: () => useHeartbeatSessionsStore.getState().active,
}

/** presets.ts registers its store (presets → tabs → presets cycle). */
export function registerPresetsStore(getter: () => { presets: any[] }): void {
  primaryDeps.presets = getter
}

/** #657 — projects.ts registers the window's `activeProjectId` reader. */
export function registerActiveProjectIdGetter(getter: () => string | null): void {
  primaryDeps.activeProjectId = getter
}

/** Host-session tab routing (Ledger sales pilot): projects.ts registers the
 *  window server's project list so api- SessionAdded parks under the
 *  event's workspace, not the focused strip. */
export function registerProjectsPathIndex(getter: () => ProjectPathEntry[]): void {
  primaryDeps.projectsPathIndex = getter
}

/** #672 — projects.ts registers the canonical open/attach ⇒ activate
 *  gesture (PRD §4.3.1). The chat-surfacing chokepoint
 *  (`subscribeForActiveWorkspace`) calls it so EVERY path that surfaces a
 *  workspace chat is an activation — the safety property daemon-side
 *  Active-only reaping leans on. */
export function registerActivateProject(fn: (projectId: string) => void): void {
  primaryDeps.activateProject = fn
}

/** Agent-degeneralization S1 — projects.ts registers a project's
 *  per-workspace default agent reader. */
export function registerProjectDefaultAgentGetter(
  getter: (projectId: string) => string | undefined,
): void {
  primaryDeps.projectDefaultAgent = getter
}

// ── Unsaved-changes leave guard (save/discard/cancel on workspace switch) ──
//
// When the user switches AWAY from a workspace that has dirty file tabs, the
// projects store consults this guard. The guard (a UI promise that shows the
// "Unsaved changes" modal) is registered at the top level via
// `registerLeaveGuard`, mirroring the `registerActivateProject` indirection so
// the store can call UI code without importing React. If no guard is
// registered (e.g. startup, before the modal host mounts) the default is
// 'save' so the switch is NEVER blocked.
export type LeaveChoice = 'save' | 'discard' | 'cancel'
let _leaveGuardRef: ((leavingProjectId: string) => Promise<LeaveChoice>) | null = null
export function registerLeaveGuard(
  fn: (leavingProjectId: string) => Promise<LeaveChoice>,
): void {
  _leaveGuardRef = fn
}
export async function runLeaveGuard(leavingProjectId: string): Promise<LeaveChoice> {
  if (!_leaveGuardRef) return 'save'
  try {
    return await _leaveGuardRef(leavingProjectId)
  } catch {
    // A guard failure must never strand the user — fail safe to 'save'.
    return 'save'
  }
}

export { normalizeFsPath, findProjectForPathIn, primaryDeps }
