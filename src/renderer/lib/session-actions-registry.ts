// What a mounted session pane can do when asked from elsewhere in the window
// (the Sessions pane's row menu): its own restart, and for Primary its
// Heartbeats drawer. A pane registers while it is mounted; a request for a
// pane that isn't mounted here answers false.

export interface SessionPaneActions {
  refresh?: () => void
  openHeartbeats?: () => void
}

const panes = new Map<string, SessionPaneActions>()

const key = (scopeId: string, agentName: string): string => `${scopeId}|${agentName}`

/** Register a mounted pane's actions. Returns the unregister. */
export function registerSessionPaneActions(scopeId: string, agentName: string, actions: SessionPaneActions): () => void {
  const k = key(scopeId, agentName)
  panes.set(k, actions)
  return () => {
    if (panes.get(k) === actions) panes.delete(k)
  }
}

/** Ask a mounted pane to do `what`. False when none is mounted here or it
 *  can't. */
export function requestSessionPaneAction(scopeId: string, agentName: string, what: keyof SessionPaneActions): boolean {
  const fn = panes.get(key(scopeId, agentName))?.[what]
  if (!fn) return false
  fn()
  return true
}
