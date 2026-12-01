// Replies from K2's team (contract-feedback-replies-v1, 0.46.19): how many
// this person hasn't read on the window's server, for the top-bar button's
// badge and the dialog's Your feedback tab. Per-window view state only: the
// daemon owns the replies, who may read them and the read marks, and fetches
// them from K2 itself (headless too).
//
// The window's first read carries `open=1`, so the server asks K2 for new
// replies soon ("on app open"); every `product_feedback_status` event (a row
// changed, or a reply came for it) reads the count again.

import { useEffect } from 'react'
import { create } from 'zustand'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { PRODUCT_FEEDBACK_REPLIES_FEATURE, fetchReplies } from '@/lib/product-feedback'
import { onProductFeedbackStatus } from '@/stores/session-events'

interface FeedbackRepliesStore {
  unread: number
  setUnread: (n: number) => void
}

export const useFeedbackRepliesStore = create<FeedbackRepliesStore>((set) => ({
  unread: 0,
  setUnread: (n) => set({ unread: Number.isFinite(n) && n > 0 ? Math.floor(n) : 0 }),
}))

let opened = false

/** Tests: the next read is the window's first again. */
export function resetRepliesBadgeForTests(): void {
  opened = false
  useFeedbackRepliesStore.setState({ unread: 0 })
}

/** Read the unread count from `scope`'s server. A server without replies
 *  has none; a failed read leaves the badge as it was. */
export async function refreshRepliesBadge(scope: ServerScope): Promise<void> {
  if (!scope.serverSupports(PRODUCT_FEEDBACK_REPLIES_FEATURE)) {
    useFeedbackRepliesStore.getState().setUnread(0)
    return
  }
  const open = !opened
  opened = true
  try {
    const r = await fetchReplies(scope, { open })
    useFeedbackRepliesStore.getState().setUnread(r.unread)
  } catch {
    // Offline or refused: the badge keeps what it last knew.
  }
}

/** The badge's count, kept fresh while the caller is mounted. */
export function useRepliesBadge(): number {
  const unread = useFeedbackRepliesStore((s) => s.unread)
  useEffect(() => {
    let scope: ServerScope
    try {
      scope = primaryScope()
      if (!scope.serverSupports(PRODUCT_FEEDBACK_REPLIES_FEATURE)) return
    } catch {
      // A window kind without a server scope: no badge.
      return
    }
    void refreshRepliesBadge(scope)
    return onProductFeedbackStatus(scope, () => {
      void refreshRepliesBadge(scope)
    })
  }, [])
  return unread
}
