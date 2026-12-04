// Where the workspace tour's anchors go. The view menu, the split columns
// and the Thread's Show Chatter also draw inside sidecars and Projects
// tiles; the tour rings only the pinned Chat's (AgentChatPane provides
// this), so each id is on one element of the room the person is in.

import { createContext, useContext } from 'react'

export const TourAnchorScope = createContext(false)

/** Inside the pinned Chat: put the tour's anchors on. */
export function useTourAnchors(): boolean {
  return useContext(TourAnchorScope)
}
