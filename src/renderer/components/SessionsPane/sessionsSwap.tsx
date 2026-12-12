// The session the Chat tab shows in place of Primary: its body is told so
// through this context (set only on that one body, only while it is shown
// through the Chat tab). Its header reads it for "Back to Primary".

import { createContext, useContext } from 'react'

export interface SessionsSwap {
  /** Show Primary again (a view choice only). */
  back: () => void
  /** The session shown (its row's name). */
  name: string
  /** Its workspace (for the header's Sessions button). */
  projectId?: string
}

export const SessionsSwapContext = createContext<SessionsSwap | null>(null)

/** The swap this body is shown through, or null (its own tab, or Primary). */
export function useSessionsSwap(): SessionsSwap | null {
  return useContext(SessionsSwapContext)
}
