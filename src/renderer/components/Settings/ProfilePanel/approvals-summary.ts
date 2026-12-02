// Profile panel → Across your servers → App Approvals: how many held App
// requests wait on each server you own or admin. Read only: approving and
// denying stay in each server's own Settings.
//
// No reads of its own. The servers are App Approvals' own list
// (`currentApprovalServers`: the window's server, then each other saved
// server signed in as owner or admin), and the counts are the badge store's
// (`stores/app-approvals.ts`): the window's server's push, and each server's
// last answer. The window's server is listed only once it has said this
// login approves there.

import { useMemo } from 'react'
import { useStore } from 'zustand'
import { hostPool } from '@/lib/host-pool-instance'
import { useConnectHostStore } from '@/stores/connect-host'
import { currentApprovalServers, useAppApprovalsStore } from '@/stores/app-approvals'
import type { ApprovalServer } from '@/lib/app-approvals-servers'

export interface ApprovalSummaryRow {
  hostKey: string
  label: string
  /** The window's own server: its row opens its Settings here. */
  isWindow: boolean
  /** Waiting now; null until the server has answered once. */
  waiting: number | null
}

export function approvalSummaryRows(
  servers: readonly ApprovalServer[],
  byServer: Readonly<Record<string, { pending: number; canApprove: boolean }>>,
  windowPending: number,
): ApprovalSummaryRow[] {
  return servers
    .filter((s) => !s.isWindow || byServer[s.hostKey]?.canApprove === true)
    .map((s) => ({
      hostKey: s.hostKey,
      label: s.label,
      isWindow: s.isWindow,
      waiting: s.isWindow ? windowPending : (byServer[s.hostKey]?.pending ?? null),
    }))
}

export function approvalSummaryTotal(rows: readonly ApprovalSummaryRow[]): number {
  return rows.reduce((n, r) => n + (r.waiting ?? 0), 0)
}

/** The rows, kept current with the pool, the window's server and the
 *  store. */
export function useApprovalSummary(): ApprovalSummaryRow[] {
  const activeHost = useConnectHostStore((s) => s.activeHost)
  // A string, so the pool's routine checks don't re-render the rows.
  const serversKey = useStore(hostPool.store, () =>
    currentApprovalServers()
      .map((s) => s.hostKey)
      .join('\n'),
  )
  const byServer = useAppApprovalsStore((s) => s.byServer)
  const windowPending = useAppApprovalsStore((s) => s.windowPending)
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const servers = useMemo(() => currentApprovalServers(), [serversKey, activeHost])
  return useMemo(() => approvalSummaryRows(servers, byServer, windowPending), [servers, byServer, windowPending])
}

/** The nav badge: everything waiting across the rows. */
export function useApprovalSummaryBadge(): number {
  return approvalSummaryTotal(useApprovalSummary())
}
