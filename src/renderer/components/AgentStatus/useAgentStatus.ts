// The one selector over the daemon's activity rollup (plan-agent-status-
// unify-v1 §3.4). Daemon-first: every input but "not viewed" (RL11, per
// client by design) comes from the daemon. On a daemon before 0.46.0 (no
// D1 `live` / `busy` on its rollups) live falls back to the renderer's
// `liveSessionCwds` (primary server only) and working to `counts.working`.
//
// The activity view changes up to 10 times a second per working session,
// anywhere on the server. Each selector here returns plain values (or the
// rollup object, which the store keeps while it says the same), so a row
// redraws only when what it shows changes.

import { useMemo } from 'react'
import { useShallow } from 'zustand/react/shallow'
import type { ServerScope } from '@/kessel/server-scope'
import {
  daemonReportsLive,
  projectUnseenOutcome,
  useActivity,
  workspaceRollup,
  workspaceRowWith,
  type ActivityRow,
  type ScopeActivity,
} from '@/stores/activity'
import { projectHasLiveSession, useActiveAgentsStore } from '@/stores/active-agents'
import { agentStatus, type AgentStatusView } from '@/lib/agent-status'
import { perfCount } from '@/lib/perf/perf-count'
import type { ActivityDisplay } from '@/stores/session-events'

export interface AgentStatusRef {
  projectId?: string | null
  path?: string | null
  /** `projects/list` `heartbeatEnabled` (any enabled heartbeat). */
  heartbeatEnabled?: number | boolean | null
}

type TooltipRow = Pick<ActivityRow, 'display' | 'reason' | 'evidenceAt' | 'staleSince'>

/** The rows the tooltips name, as plain values: the status row (waiting,
 *  else monitoring, else no update) and the working row. Evidence times
 *  matter only to "no update in Nm", so other rows leave them null. */
interface TooltipFields {
  titleDisplay: ActivityDisplay | null
  titleReason: string
  titleEvidenceAt: number | null
  titleStaleSince: number | null
  workingReason: string | null
}

function tooltipFields(s: ScopeActivity, ref: { projectId: string | null; path: string | null }): TooltipFields {
  const r = workspaceRollup(s, ref)
  const rowWith = (d: ActivityDisplay): ActivityRow | null => (r && r.counts?.[d] > 0 ? workspaceRowWith(s, ref, d) : null)
  const title = rowWith('waiting') ?? rowWith('monitoring') ?? rowWith('unverifiable')
  const stale = title?.display === 'unverifiable'
  return {
    titleDisplay: title?.display ?? null,
    titleReason: title?.reason ?? '',
    titleEvidenceAt: stale && title ? title.evidenceAt : null,
    titleStaleSince: stale && title ? title.staleSince : null,
    workingReason: rowWith('working')?.reason ?? null,
  }
}

/** A workspace's status view on `scope`'s server. */
export function useAgentStatus(
  scope: Pick<ServerScope, 'id' | 'isPrimary' | 'serverSupports'>,
  ref: AgentStatusRef,
): AgentStatusView {
  perfCount('agentstatus.render')
  const projectId = ref.projectId ?? null
  const path = ref.path ?? null
  const rollup = useActivity(scope, (s) => workspaceRollup(s, { projectId, path }))
  const unseen = useActivity(scope, (s) => (projectId ? projectUnseenOutcome(s, projectId) : null))
  // The daemon reports `live` (D1): its feature key once its snapshot is in
  // (a workspace with no rollup then holds no PTY: reaped), or a rollup that
  // carries the field. Otherwise a missing `live` is unknown.
  const daemonLive = useActivity(
    scope,
    (s) => (s.supported && scope.serverSupports('activity-live-busy')) || daemonReportsLive(s),
  )
  const tips = useActivity(scope, useShallow((s: ScopeActivity) => tooltipFields(s, { projectId, path })))
  // Older daemon only: the renderer's live-session set (primary server).
  const liveFallback = useActiveAgentsStore((s) =>
    !daemonLive && scope.isPrimary && path ? projectHasLiveSession(s.liveSessionCwds, path) : null,
  )
  const heartbeat = !!ref.heartbeatEnabled
  const { titleDisplay, titleReason, titleEvidenceAt, titleStaleSince, workingReason } = tips
  return useMemo(() => {
    const titleRow: TooltipRow | null = titleDisplay
      ? { display: titleDisplay, reason: titleReason, evidenceAt: titleEvidenceAt, staleSince: titleStaleSince }
      : null
    const workingRow: TooltipRow | null =
      workingReason !== null ? { display: 'working', reason: workingReason, evidenceAt: null, staleSince: null } : null
    return agentStatus({ rollup, unseen, heartbeatEnabled: heartbeat, liveFallback, daemonLive, titleRow, workingRow })
  }, [rollup, unseen, heartbeat, liveFallback, daemonLive, titleDisplay, titleReason, titleEvidenceAt, titleStaleSince, workingReason])
}
