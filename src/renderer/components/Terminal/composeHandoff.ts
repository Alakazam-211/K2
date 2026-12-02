// The Thread's message box shows before its session is ready (the pinned
// Chat's ensure, a side chat's spawn). When the session comes up, the box
// can be drawn by a different tree (the pinned Chat's starting body gives
// way to its terminal pane), so the old box unmounts and a new one mounts.
// A box that had the caret leaves it here (in its layout cleanup); the new
// box with the same draft takes it in its layout effect, before paint: its
// text, caret and "/" command, so typing goes on without a pause.
//
// Usually the new box mounts in the same React commit. Under lag it can
// come a render or two later (the old box gone, "Loading…" between, the
// focus dropped to the page), so a handoff lives COMPOSE_HANDOFF_TTL_MS.
// The taker says whether it accepts a late one (`late`: not the same
// commit); the box takes a late one only while the focus is still nowhere
// and its words are the handoff's, so a box unmounted with the caret (a
// closed tab, a test's cleanup) never takes the focus from where the
// person has put it since.

import type { ComposeSlashCommand } from './terminalCompose'

export interface ComposeHandoff {
  text: string
  start: number
  end: number
  command: ComposeSlashCommand | null
}

/** How long a box rebuilt later still gets the old box's focus and caret. */
export const COMPOSE_HANDOFF_TTL_MS = 1500

interface Left {
  handoff: ComposeHandoff
  at: number
  /** Still the commit that left it (until the next microtask). */
  sameTurn: boolean
}

const handoffs = new Map<string, Left>()

export function leaveComposeHandoff(key: string, h: ComposeHandoff): void {
  if (!key) return
  const left: Left = { handoff: h, at: Date.now(), sameTurn: true }
  handoffs.set(key, left)
  queueMicrotask(() => {
    left.sameTurn = false
  })
  setTimeout(() => {
    if (handoffs.get(key) === left) handoffs.delete(key)
  }, COMPOSE_HANDOFF_TTL_MS)
}

/**
 * The handoff left for this draft (taken once), if it is still fresh and
 * `accept` (when given) takes it. One `accept` refuses stays for another box.
 */
export function takeComposeHandoff(
  key: string,
  accept?: (h: ComposeHandoff, late: boolean) => boolean,
): ComposeHandoff | null {
  if (!key) return null
  const left = handoffs.get(key)
  if (!left) return null
  if (Date.now() - left.at > COMPOSE_HANDOFF_TTL_MS) {
    handoffs.delete(key)
    return null
  }
  if (accept && !accept(left.handoff, !left.sameTurn)) return null
  handoffs.delete(key)
  return left.handoff
}
