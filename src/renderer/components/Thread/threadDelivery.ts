// A person's message that isn't in the agent's terminal yet, or never got
// there (daemon feature `thread-delivery-state-v1`, 0.47.5): its doc carries
// `delivery: {state, since, reason?}` (since: unix MILLISECONDS), gone once
// the message is typed in. Design: waiting-messages-0476/DESIGN.md.
//
//   - held_at_prompt: the agent has a permission prompt or a question open
//     on its screen; the message goes in when that is answered.
//   - held_in_turn: the agent's pane holds it until its turn ends (sent
//     from 0.47.7 on). Its line waits about two seconds (`turnWaitLeftMs`),
//     so a quick turn doesn't flash it.
//   - in_inbox, failed: final. Sending again posts a new message. Only these
//     carry `reason`, one plain sentence, drawn as text whatever it holds.
//
// "Waiting to send…" (threadOutbox) is something else: the server can't be
// reached. Both wordings stay.

import type { OverlayDoc, ThreadPostAttachment } from '@/components/SessionView/overlayThread'

export const THREAD_DELIVERY_FEATURE = 'thread-delivery-state-v1'

export type ThreadDeliveryState = 'held_at_prompt' | 'held_in_turn' | 'in_inbox' | 'failed'

export interface ThreadDelivery {
  state: ThreadDeliveryState
  /** Unix ms the state began; null when the server didn't say. */
  since: number | null
  /** Why, on a final state, when the server says. */
  reason?: string
}

/** The longest reason drawn. */
export const DELIVERY_REASON_MAX_CHARS = 200

/** The status line's words. */
export const DELIVERY_LABEL: Record<ThreadDeliveryState, string> = {
  held_at_prompt: 'Waiting: the agent has a question open',
  held_in_turn: 'Waiting: the agent is still working',
  in_inbox: 'In the agent’s inbox',
  failed: 'Not delivered',
}

/** A doc's `delivery`. Null when there is nothing to say: no field, a state
 *  this build doesn't know, or a deleted message. */
export function deliveryOf(doc: Pick<OverlayDoc, 'delivery' | 'deleted'>): ThreadDelivery | null {
  const raw = doc.delivery
  if (doc.deleted === true || !raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const { state, since, reason } = raw as { state?: unknown; since?: unknown; reason?: unknown }
  if (typeof state !== 'string' || !Object.hasOwn(DELIVERY_LABEL, state)) return null
  const out: ThreadDelivery = { state: state as ThreadDeliveryState, since: typeof since === 'number' && Number.isFinite(since) ? since : null }
  if (!isWaiting(out) && typeof reason === 'string') {
    const chars = Array.from(reason.replace(/\s+/g, ' ').trim())
    const words = chars.length > DELIVERY_REASON_MAX_CHARS ? `${chars.slice(0, DELIVERY_REASON_MAX_CHARS - 1).join('').trimEnd()}…` : chars.join('')
    if (words) out.reason = words
  }
  return out
}

/** It can still reach the agent. */
export function isWaiting(d: ThreadDelivery): boolean {
  return d.state === 'held_at_prompt' || d.state === 'held_in_turn'
}

/** The same line? (What a memoized row compares by.) */
export function sameDelivery(a: ThreadDelivery | null | undefined, b: ThreadDelivery | null | undefined): boolean {
  return a === b || (!!a && !!b && a.state === b.state && a.since === b.since && a.reason === b.reason)
}

/** How long a `held_in_turn` line waits before it shows. */
export const TURN_WAIT_MS = 2000

/** How long until a message's line may show (0: now). `held_in_turn` waits
 *  until this app has had the state for two seconds or `since` is that long
 *  ago, whichever comes first: a Thread just opened shows it at once, and a
 *  server whose clock is off can't hide it longer. Every other state shows
 *  at once. */
export function turnWaitLeftMs(d: ThreadDelivery, receivedAt: number, now: number): number {
  if (d.state !== 'held_in_turn') return 0
  const left = receivedAt + TURN_WAIT_MS - now
  return Math.max(0, d.since === null ? left : Math.min(left, d.since + TURN_WAIT_MS - now))
}

/** A drawn row, as the lines need it. */
export interface DeliveryRow {
  id: string
  /** The same for every message of one sender. */
  from: string
  delivery: ThreadDelivery | null
}

/** Which rows draw their line. Messages of one person in a row share it
 *  under the last of them, with its words: all that wait (for an answer or
 *  for the turn to end), or all in the inbox for the same reason. "Not
 *  delivered" always stands under its own message. */
export function deliveryLines(rows: readonly DeliveryRow[]): Map<string, ThreadDelivery> {
  const out = new Map<string, ThreadDelivery>()
  rows.forEach((r, i) => {
    if (!r.delivery) return
    const next = rows[i + 1]
    if (!next?.delivery || next.from !== r.from || !shareLine(r.delivery, next.delivery)) out.set(r.id, r.delivery)
  })
  return out
}

function shareLine(a: ThreadDelivery, b: ThreadDelivery): boolean {
  if (isWaiting(a)) return isWaiting(b)
  return a.state === 'in_inbox' && b.state === 'in_inbox' && a.reason === b.reason
}

/** The line and its reason, as a screen reader says them. */
export function deliverySpoken(d: ThreadDelivery): string {
  return d.reason ? `${DELIVERY_LABEL[d.state]}. ${d.reason}` : DELIVERY_LABEL[d.state]
}

/** The line's hover text: the message's time, and since when it waits. */
export function deliveryTip(d: ThreadDelivery, timeLabel: string, clock: (ms: number) => string = clockTime): string {
  return isWaiting(d) && d.since !== null ? `${timeLabel} · Waiting since ${clock(d.since)}` : timeLabel
}

function clockTime(ms: number): string {
  return new Date(ms).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
}

/** A message this window can send again whole. */
export interface ResendPost {
  text: string
  attachments?: ThreadPostAttachment[]
  reply?: { replyTo: number; replyQuote?: string; shown: string }
  linkPreview?: 'auto'
}

/** What vault values read as in a stored message: the person's own words
 *  are not all here. */
const REDACTED = '[k2v:'

/** The post that sends `doc`'s message again, or null when part of it can't
 *  go again: a file that is gone or no plain file, a widget's or Design's
 *  post, a widget's line, words the server replaced. */
export function resendOf(doc: OverlayDoc, reply: { seq: number; rest: string } | null): ResendPost | null {
  const body = doc.body ?? ''
  const files = doc.attachments ?? []
  if (doc.kind !== 'text' || doc.deleted === true || (!body.trim() && files.length === 0)) return null
  if (doc.widget || doc.design || doc.context || doc.imported != null || body.includes(REDACTED)) return null
  const attachments: ThreadPostAttachment[] = []
  for (const f of files) {
    if (f.kind !== 'file' || !f.path || f.state === 'gone' || f.state === 'hidden') return null
    attachments.push({ path: f.path, ...(f.line !== undefined ? { line: f.line } : {}), ...(f.lineEnd !== undefined ? { lineEnd: f.lineEnd } : {}) })
  }
  const out: ResendPost = { text: body }
  if (attachments.length > 0) out.attachments = attachments
  const to = doc.replyTo as { seq?: unknown; part?: unknown; quote?: unknown } | null | undefined
  if (to) {
    // The server writes the reply's header itself: it gets the words alone.
    if (typeof to.seq !== 'number' || !reply || reply.seq !== to.seq) return null
    out.text = reply.rest
    out.reply = { replyTo: to.seq, shown: body, ...(to.part === true && typeof to.quote === 'string' ? { replyQuote: to.quote } : {}) }
  }
  if (doc.linkPreview) out.linkPreview = 'auto'
  return out
}
