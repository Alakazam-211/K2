// Where the workspace tour's anchors go. The view menu, the split columns
// and the Thread's Show Chatter also draw inside sidecars and Projects
// tiles; the tour rings only the pinned Chat's (AgentChatPane provides
// this: the agent's workspace id), so each id is on one element of the room
// the person is in.

import { createContext, useContext } from 'react'

/** The agent (its workspace id) whose pinned Chat this is, or null. */
export const TourAnchorScope = createContext<string | null>(null)

/** Inside the pinned Chat: put the tour's anchors on. */
export function useTourAnchors(): boolean {
  return useContext(TourAnchorScope) !== null
}

/** The agent whose pinned Chat this is, or null elsewhere. */
export function useTourChatAgent(): string | null {
  return useContext(TourAnchorScope)
}
