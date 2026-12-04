import { lazy, Suspense } from 'react'
import { FeedbackIcon, TOP_BAR_ICON_ACTIVE_CLASS, TOP_BAR_ICON_REST_CLASS } from '@/components/icons/K2Icons'
import { useSendFeedbackStore } from '@/stores/send-feedback'
import { useRepliesBadge } from '@/stores/feedback-replies'
import { SEND_FEEDBACK_LABEL } from '@/lib/product-feedback'
import { useTip } from '@/lib/tip'

// The dialog loads on first open, not with the top bar.
const SendFeedbackDialog = lazy(() => import('./SendFeedbackDialog'))

const noDrag = {
  WebkitAppRegion: 'no-drag',
} as React.CSSProperties

/** Top-bar Send feedback to K2 (prd-k2-product-feedback-v1 PF3): right of
 *  Help in the shared right cluster, Help's size and classes, Lucide
 *  `message-square` squared. Opens the dialog on the window's server. The
 *  menus (PF4) open the same dialog, so Zen has it too: it is mounted once
 *  per window by `SendFeedbackHost` (App.tsx), never by a bar.
 *
 *  Replies from K2's team (contract-feedback-replies-v1): a badge counts the
 *  ones this person hasn't read, and a press then opens Your feedback. */
export default function SendFeedbackButton(): React.JSX.Element {
  const tip = useTip()
  const open = useSendFeedbackStore((s) => s.open)
  const openDialog = useSendFeedbackStore((s) => s.openDialog)
  const unread = useRepliesBadge()
  const label =
    unread > 0 ? `${SEND_FEEDBACK_LABEL} (${unread} new ${unread === 1 ? 'reply' : 'replies'})` : SEND_FEEDBACK_LABEL
  return (
    <button
      type="button"
      data-testid="send-feedback-button"
      onClick={() => openDialog(unread > 0 ? { tab: 'sent' } : undefined)}
      aria-pressed={open}
      aria-haspopup="dialog"
      className={`relative flex h-6 w-6 items-center justify-center ${open ? TOP_BAR_ICON_ACTIVE_CLASS : TOP_BAR_ICON_REST_CLASS} transition-colors no-drag`}
      style={noDrag}
      title={tip(label)}
      aria-label={label}
    >
      <FeedbackIcon />
      {unread > 0 ? (
        <span
          data-testid="send-feedback-badge"
          aria-hidden="true"
          className="absolute -top-0.5 -right-0.5 min-w-[14px] h-[14px] flex items-center justify-center text-[8px] font-bold text-[var(--color-on-accent)] rounded-[var(--radius-badge)] px-0.5 bg-[var(--color-accent)]"
        >
          {unread > 9 ? '9+' : unread}
        </span>
      ) : null}
    </button>
  )
}

/** The dialog, once per window, wherever the store opens it from (the
 *  button, the macOS app menu, the in-window Menu). */
export function SendFeedbackHost(): React.JSX.Element | null {
  const open = useSendFeedbackStore((s) => s.open)
  if (!open) return null
  return (
    <Suspense fallback={null}>
      <SendFeedbackDialog />
    </Suspense>
  )
}
