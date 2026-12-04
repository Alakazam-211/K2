// A Thread card's answer step that a Home room can't send to its server
// (0.47.0). A room sends only `ROOM_WRITE_ROUTES` (kessel/room-writes.ts);
// a card step whose route isn't on it (the PIN card's `publish/visibility`,
// the GitHub access card's `compute/git-access/setup`) says so plainly, with
// a way forward: "Answer this on B" and Open B, the same switch a room's
// "Open B's server" makes. Never a raw refusal.

import type { JSX } from 'react'
import { scopeMayWrite, type ServerScope } from '@/kessel/server-scope'
import { CARD_MUTED, CardButton } from './cardControls'

/** Can't this card step go from `scope` (a remote or view-only room) to `route`? */
export function cardStepBlocked(scope: ServerScope | null | undefined, route: string): boolean {
  return !!scope && !scopeMayWrite(scope, route)
}

/** The server's name as the card says it. */
export function cardServerName(scope: ServerScope): string {
  return scope.label || scope.hostKey
}

/** Switch this window to the room's server (loaded on click, so the card
 *  never pulls the host pool into its module graph). */
function openServer(hostKey: string): void {
  void import('@/components/Home/room/RoomFailure').then(({ roomFailureActions }) => roomFailureActions(hostKey).openServer())
}

export function CardAnswerOnServer({ scope }: { scope: ServerScope }): JSX.Element {
  const name = cardServerName(scope)
  return (
    <div data-testid="card-answer-on-server" className="flex flex-col gap-1">
      <div className="text-[10px]" style={{ color: CARD_MUTED }}>
        Answer this on {name}. A Home room doesn’t send this step there.
      </div>
      <div className="flex flex-wrap gap-1.5">
        <CardButton label={`Open ${name}`} testId="card-answer-on-server-open" onClick={() => openServer(scope.hostKey)} />
      </div>
    </div>
  )
}
