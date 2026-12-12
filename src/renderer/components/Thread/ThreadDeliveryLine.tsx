// The status line of a message the agent hasn't got (threadDelivery,
// `thread-delivery-state-v1`), in the place of its receipt and time, and
// what can be done about it: "Show question" while it waits (the person is
// usually the one who can answer), Retry on your own "Not delivered".
import { useCallback, useState, type CSSProperties, type JSX } from 'react'
import { useSessionViewChrome } from '@/components/SessionView/sessionViewChrome'
import { postThreadCompose, type OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { scopeMayWrite } from '@/kessel/server-scope'
import { useTip } from '@/lib/tip'
import { parseThreadReply } from '@/lib/thread-reply'
import { useThreadAttachmentSource } from './ThreadImageObjects'
import { DELIVERY_LABEL, deliveryTip, resendOf, type ThreadDelivery } from './threadDelivery'

/** The line fades in as it arrives (about a second after the message). */
export const THREAD_DELIVERY_CSS = `
[data-thread-delivery] { animation: thread-delivery-in 160ms ease-out both; }
[data-thread-delivery-reason] { animation: thread-delivery-in 160ms ease-out both; }
[data-zen-message-still] :is([data-thread-delivery], [data-thread-delivery-reason]) { animation: none; }
@keyframes thread-delivery-in { from { opacity: 0; } to { opacity: 1; } }
@media (prefers-reduced-motion: reduce) { :is([data-thread-delivery], [data-thread-delivery-reason]) { animation: none; } }
[data-thread-line-action] { color: inherit; }
[data-thread-line-action]:hover:not(:disabled) { color: var(--zen-text); }
[data-thread-line-action]:focus-visible { outline: 2px solid var(--zen-focus-ring, var(--zen-accent)); outline-offset: 2px; border-radius: 2px; }
`

/** "Not delivered" and "Not sent": the theme's warning colour for small
 *  text. A Garden that sets none keeps the line's own. */
export const THREAD_UNDELIVERED_COLOR = 'var(--zen-warn-text, var(--zen-text-muted))'

/** A button in the status line (`data-thread-line-action`: its colour,
 *  hover and focus ring are THREAD_DELIVERY_CSS's). */
export const THREAD_LINE_ACTION: CSSProperties = {
  background: 'none',
  border: 'none',
  padding: 0,
  font: 'inherit',
  textDecoration: 'underline',
  cursor: 'pointer',
}

export function ThreadDeliveryLine({
  item,
  delivery,
  timeLabel,
  mine,
}: {
  item: OverlayThreadItem
  delivery: ThreadDelivery
  timeLabel: string
  mine: boolean
}): JSX.Element {
  const tip = useTip()
  return (
    <span data-thread-delivery={delivery.state} style={delivery.state === 'failed' ? { color: THREAD_UNDELIVERED_COLOR } : undefined}>
      <span data-thread-delivery-words="" title={tip(deliveryTip(delivery, timeLabel))}>
        {DELIVERY_LABEL[delivery.state]}
      </span>
      {delivery.state === 'held_at_prompt' && <ShowQuestion />}
      {delivery.state === 'failed' && mine && <RetryUndelivered item={item} />}
    </span>
  )
}

/** Why it ended there, on its own line under the status line (which stays
 *  where it is), in the quiet colour whatever the status line's. Two lines
 *  at most; the hover text has all of it. Text only: nothing in it is a
 *  link or formatting. */
export function ThreadDeliveryReason({ text, style }: { text: string; style: CSSProperties }): JSX.Element {
  const tip = useTip()
  return (
    <span data-thread-delivery-reason="" title={tip(text)} style={{ ...style, ...REASON }}>
      {text}
    </span>
  )
}
const REASON: CSSProperties = {
  display: '-webkit-box',
  WebkitBoxOrient: 'vertical',
  WebkitLineClamp: 2,
  overflow: 'hidden',
  overflowWrap: 'anywhere',
  minHeight: 0,
}

/** Puts this Thread's agent's terminal on screen, where the view has one
 *  (the same step as a K2 notice's "Open its terminal"). A view with no
 *  terminal of this agent draws no button. */
function ShowQuestion(): JSX.Element | null {
  const open = useSessionViewChrome()?.openTerminal
  if (!open) return null
  return (
    <>
      {' · '}
      <button type="button" style={THREAD_LINE_ACTION} data-thread-line-action="" data-thread-show-question="" onClick={open}>
        Show question
      </button>
    </>
  )
}

/** Posts the same message again, as a new one (this one stays as it is).
 *  Not drawn when part of it can't go again. */
function RetryUndelivered({ item }: { item: OverlayThreadItem }): JSX.Element | null {
  const source = useThreadAttachmentSource()
  const [state, setState] = useState<'idle' | 'busy' | 'done'>('idle')
  const [error, setError] = useState<string | null>(null)
  const post = resendOf(item.doc, parseThreadReply(item.doc.body ?? ''))
  const scope = source?.scope ?? null
  const addr = source?.addr ?? ''
  const run = useCallback(async () => {
    if (!scope || !addr || !post || state !== 'idle') return
    setState('busy')
    setError(null)
    const { text, ...rest } = post
    const r = await postThreadCompose(scope, addr, text, null, { ...rest, pending: true })
    // `kept`: it waits in the outbox as its own bubble.
    if (r.ok || r.kept) setState('done')
    else {
      setState('idle')
      setError(r.error)
    }
  }, [scope, addr, post, state])
  if (!post || !scope || !addr || !scopeMayWrite(scope, 'thread/post')) return null
  return (
    <>
      {' · '}
      {state === 'done' ? (
        <span data-thread-resent="">Sent again</span>
      ) : (
        <button type="button" style={THREAD_LINE_ACTION} data-thread-line-action="" data-thread-retry-undelivered="" disabled={state === 'busy'} onClick={() => void run()}>
          {state === 'busy' ? 'Sending…' : 'Retry'}
        </button>
      )}
      {error && (
        <span data-thread-retry-error="" role="alert">
          {' · '}
          {error}
        </span>
      )}
    </>
  )
}
