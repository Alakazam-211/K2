// thread-reasons-v1 (0.47.5): why a Thread couldn't be read, or a person's
// message wasn't posted, in the app's own words. The server answers a key
// from a fixed list (`error.reason`, crates/k2-daemon/src/overlay_routes/
// thread_reason.rs); an older server's refusal is placed by its HTTP status,
// and no answer at all is `offline`. Never the server's raw text.
//
// The words say what happened and what the person can do. Each key has one
// line for a read and one for a post. "Conversation", not "Thread": these
// are the first errors a new person may meet.

import { httpDetailsOf, httpStatusOf } from '@/lib/daemon-http-error'
import { PRODUCT_NAME } from '@/lib/brand'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'

export const THREAD_REASONS = [
  'not_found',
  'not_allowed',
  'read_only',
  'busy',
  'server_problem',
  'files',
  'not_accepted',
  'offline',
  'starting',
] as const
export type ThreadReason = (typeof THREAD_REASONS)[number]

function isReason(v: unknown): v is ThreadReason {
  return typeof v === 'string' && (THREAD_REASONS as readonly string[]).includes(v)
}

/** The server's key, else one placed by the HTTP status (an older server),
 *  else `offline` (no answer at all). */
export function threadReasonOf(err: unknown): ThreadReason {
  const given = httpDetailsOf(err)?.reason
  if (isReason(given)) return given
  const status = httpStatusOf(err)
  if (status === null) return 'offline'
  if (status === 404 || status === 410) return 'not_found'
  if (status === 401 || status === 403) return 'not_allowed'
  if (status === 429 || status === 503) return 'busy'
  if (status === 413) return 'files'
  if (status >= 500) return 'server_problem'
  return 'not_accepted'
}

/** The server's own key, or null (an older server, or no answer). */
export function threadReasonGiven(err: unknown): ThreadReason | null {
  const given = httpDetailsOf(err)?.reason
  return isReason(given) ? given : null
}

/** The heading over a Thread that couldn't be read. */
export const THREAD_READ_FAILED = 'This conversation couldn’t be loaded.'

/** Why a read failed (after the heading; Try again sits under it). */
export const THREAD_READ_WORDS: Record<ThreadReason, string> = {
  not_found: 'It isn’t on this server, or it has moved.',
  not_allowed: 'This sign-in can’t open it. Sign in again, or ask an Owner or Admin for access.',
  read_only: 'The server didn’t send it.',
  busy: 'The server is busy. Try again in a moment.',
  server_problem: 'Something went wrong on the server while reading it.',
  files: 'The server didn’t send it.',
  not_accepted: 'The server didn’t send it.',
  offline: 'The server can’t be reached right now.',
  starting: 'Its AI tool hasn’t finished starting. Look in the terminal: it may be asking you something.',
}

/** Why a person's message wasn't posted. The message stays in the
 *  conversation as "Not sent", with Retry. */
export const THREAD_POST_WORDS: Record<ThreadReason, string> = {
  not_found: 'Not sent: this conversation isn’t on this server any more.',
  not_allowed: 'Not sent: this sign-in can’t send messages here.',
  read_only: 'Not sent: this conversation can only be read.',
  busy: 'Not sent yet: the server is busy.',
  server_problem: 'Not sent: something went wrong on the server while saving it.',
  files: 'Not sent: a file with it wasn’t accepted. Remove the file, then send again.',
  not_accepted: 'Not sent: the server didn’t accept it.',
  offline: 'Not sent yet: the server can’t be reached.',
  starting: 'Not sent yet: its AI tool is still starting.',
}

/** The message box's hint while the Thread can't be read (a draft stays). */
export const THREAD_BOX_UNREADABLE = 'You can send once the conversation loads.'

/** The label of the read failure's button. */
export const THREAD_TRY_AGAIN = 'Try again'

/** What shows while a Thread loads (after THREAD_LOADING_DELAY_MS). */
export const THREAD_LOADING = 'Loading the conversation…'

/** How long a read may take before its loading state shows: a fast read
 *  never flashes it. */
export const THREAD_LOADING_DELAY_MS = 400

/** `starting` (the agent's chat runs, its AI tool hasn't named the
 *  conversation yet): the Thread keeps loading and reads again every
 *  THREAD_STARTING_RETRY_MS, for up to THREAD_STARTING_WAIT_MS; then the
 *  failure with Try again. */
export const THREAD_STARTING_RETRY_MS = 3_000
export const THREAD_STARTING_WAIT_MS = 90_000

// ── The lead agent's empty Thread, before its first message ─────────────

/** What the lead agent is for, by the name it has now (it may have been
 *  renamed); the template's name when the view has none. */
export function leadEmptyWhat(name: string): string {
  const who = name.trim() || LEAD_AGENT_NAME
  return `${who} runs ${PRODUCT_NAME} for you: its setup, its settings and your agents.`
}

/** [`leadEmptyWhat`] under the template's name. */
export const LEAD_EMPTY_WHAT = leadEmptyWhat(LEAD_AGENT_NAME)

/** Only while its hello is really on the way. */
export const LEAD_EMPTY_HELLO = 'It says hello here in a moment. You can also write first.'

/** Messages to try: pressing one puts it in the box, unsent. Each is
 *  something the lead agent does. */
export const LEAD_EMPTY_EXAMPLES = [
  'What can you do for me?',
  'Help me set up an agent for my website.',
  'Which settings should I check first?',
] as const

// ── The lead agent's empty conversation: what the read says ─────────────

/** The read's first page of the lead agent's Thread (`lead: true`) says
 *  whether its hello is still on the way. Null: not the lead's Thread, or a
 *  server that doesn't say (then nothing about it shows). */
export interface ThreadLead {
  helloPending: boolean
}

export function threadLeadOf(raw: unknown): ThreadLead | null {
  if (!raw || typeof raw !== 'object') return null
  const r = raw as { lead?: unknown; helloPending?: unknown }
  if (r.lead !== true) return null
  return { helloPending: r.helloPending === true }
}

/** The event a message box takes to put `text` in itself, unsent
 *  (TerminalComposeBar). Its detail: `{ text }`. */
export const COMPOSE_FILL_EVENT = 'k2:compose-fill'

/** Put `text` in the message box of the Thread `from` is in; never sends.
 *  True when a box took it. */
export function fillThreadCompose(from: Element, text: string): boolean {
  const root = from.closest('[data-testid="agent-session-thread"]') ?? from.ownerDocument
  const bar = root.querySelector('[data-compose-bar]')
  if (!bar) return false
  return !bar.dispatchEvent(new CustomEvent(COMPOSE_FILL_EVENT, { detail: { text }, cancelable: true }))
}
