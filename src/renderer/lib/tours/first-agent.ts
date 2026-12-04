// The agent the workspace tour opens: the lead agent if its row is in the
// Agents sidebar, else the sidebar's first row. The sidebar marks that row
// with the tour's anchor (`data-tour="sidebar-agent"`) and the tour reads
// the lead agent's name for its copy (`live.ts`), both from here. Pure: the
// caller passes the window's server's status doc.

import type { FirstRunDoc } from '@/stores/first-run'

/** The lead agent on a status doc: its workspace id and name, or null. */
export function leadAgentOf(doc: FirstRunDoc | null | undefined): { id: string; name: string | null } | null {
  if (!doc) return null
  if (doc.kessel) return { id: doc.kessel.workspaceId, name: doc.kessel.name || null }
  const seat = doc.kesselSeat
  if (seat?.exists && seat.workspaceId) return { id: seat.workspaceId, name: seat.name }
  return null
}

/** The row the tour opens, among the sidebar's rows in order. */
export function tourAgentRowId(rowIds: readonly string[], leadId: string | null): string | null {
  if (leadId && rowIds.includes(leadId)) return leadId
  return rowIds[0] ?? null
}
