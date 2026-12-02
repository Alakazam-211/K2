// Fast lookups over one server's activity rows, built once per update.
//
// Every working workspace's row on screen (Sidebar, Home, the Active bar)
// asks "which rows are this workspace's?" and "which row has this agent
// name?" on every activity update, and the tab strip asks the second for
// each tab. Scanning and copying all rows for each question made the cost
// grow with rows × rows on screen. The rows map is replaced (never changed
// in place) on each update, so one index per map, kept in a WeakMap, answers
// every question for that update.

import type { ActivityRow, ActivityWorkspace } from '@/stores/session-events'

interface RowsIndex {
  /** Rows by project id (rows that carry one). */
  byProject: Map<string, ActivityRow[]>
  /** Rows with no project id, by their workspace path. */
  byBarePath: Map<string, ActivityRow[]>
  /** The first row with each agent name. */
  byAgent: Map<string, ActivityRow>
}

const _indexes = new WeakMap<ReadonlyMap<string, ActivityRow>, RowsIndex>()

function push(map: Map<string, ActivityRow[]>, key: string, row: ActivityRow): void {
  const list = map.get(key)
  if (list) list.push(row)
  else map.set(key, [row])
}

function rowsIndex(rows: ReadonlyMap<string, ActivityRow>): RowsIndex {
  let idx = _indexes.get(rows)
  if (idx) return idx
  idx = { byProject: new Map(), byBarePath: new Map(), byAgent: new Map() }
  for (const row of rows.values()) {
    if (row.projectId) push(idx.byProject, row.projectId, row)
    else if (row.workspacePath) push(idx.byBarePath, row.workspacePath, row)
    if (!idx.byAgent.has(row.agentName)) idx.byAgent.set(row.agentName, row)
  }
  _indexes.set(rows, idx)
  return idx
}

const NO_ROWS: readonly ActivityRow[] = Object.freeze([])

/** A workspace's rows, by the rollup's own keys: its project's rows when
 *  any row carries the id, else the rows with no project at exactly its
 *  path. In the rows map's order. */
export function rowsOfWorkspace(
  rows: ReadonlyMap<string, ActivityRow>,
  ref: { projectId?: string | null; path?: string | null },
): readonly ActivityRow[] {
  const idx = rowsIndex(rows)
  const byId = ref.projectId ? idx.byProject.get(ref.projectId) : undefined
  if (byId) return byId
  return (ref.path ? idx.byBarePath.get(ref.path) : undefined) ?? NO_ROWS
}

/** The first row (in map order) whose v2 `agent_name` is `agentName`. */
export function rowWithAgentName(rows: ReadonlyMap<string, ActivityRow>, agentName: string): ActivityRow | null {
  return rowsIndex(rows).byAgent.get(agentName) ?? null
}

/** Two rollups say the same thing (so the old object can be kept, and
 *  nothing that reads it redraws). */
export function sameWorkspace(a: ActivityWorkspace, b: ActivityWorkspace): boolean {
  if (
    a.projectId !== b.projectId ||
    a.workspacePath !== b.workspacePath ||
    a.display !== b.display ||
    a.since !== b.since ||
    a.live !== b.live ||
    a.busy !== b.busy
  ) {
    return false
  }
  const ac = a.counts ?? {}
  const bc = b.counts ?? {}
  const keys = new Set([...Object.keys(ac), ...Object.keys(bc)])
  for (const k of keys) {
    if ((ac as Record<string, number>)[k] !== (bc as Record<string, number>)[k]) return false
  }
  return true
}
