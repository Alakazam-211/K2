// What an agent's pinned Thread shows right now, for the tour that waits for
// an answer in it (`hello.ts`). The Thread's own pane writes it, from the
// list and the turn it draws (ThreadOverlayPane), so the tour reads what the
// person sees and asks the server nothing. Only while tours are on.

import type { OverlayThreadItem, ThreadTurn } from '@/components/SessionView/overlayThread'

export interface WatchedThread {
  /** The agent: its workspace id. */
  agentId: string
  /** The server's rows, oldest first (a send still on its way isn't one). */
  items: readonly OverlayThreadItem[]
  /** The agent's turn on this Thread, live or just ended. */
  turn: ThreadTurn | null
  /** The server has answered: the rows are not only this window's copy. */
  read: boolean
  /** Is this row the person's own message? */
  mine: (item: OverlayThreadItem) => boolean
}

let shown: WatchedThread | null = null

/** The pane shows this. The answer forgets it again, unless another pane
 *  took its place. */
export function noteWatchedThread(next: WatchedThread): () => void {
  shown = next
  return () => {
    if (shown === next) shown = null
  }
}

/** The Thread on screen for `agentId`, or null when it isn't shown. */
export function watchedThread(agentId: string | null): WatchedThread | null {
  return shown && shown.agentId === agentId ? shown : null
}
