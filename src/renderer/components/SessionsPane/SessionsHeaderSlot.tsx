// The header's Sessions slot (right group, last): the Sessions button when
// the pane is minimized or has no room. A host with no Sessions dock draws
// nothing here.

import { createContext, useContext, type ReactNode } from 'react'

/** What draws the button, from the Chat tab's Sessions dock (null: none). */
export const SessionsHeaderSlotContext = createContext<((floating: boolean) => ReactNode) | null>(null)

export function SessionsHeaderSlot({ floating }: { floating: boolean }): React.JSX.Element | null {
  const draw = useContext(SessionsHeaderSlotContext)
  return draw ? <>{draw(floating)}</> : null
}
