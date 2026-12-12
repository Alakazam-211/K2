// thread-reasons-v1 (0.47.5): why a Thread couldn't be read, or a person's
// message wasn't posted, in the app's own words. The server answers a key
// from a fixed list (`error.reason`, crates/k2-daemon/src/overlay_routes/
// thread_reason.rs); an older server's refusal is placed by its HTTP status,
// and no answer at all is `offline`. Never the server's raw text.
//
// The words are placeholders until K5 Onboarding writes them: each key has
// one line for a read and one for a post.

import { httpDetailsOf, httpStatusOf } from '@/lib/daemon-http-error'

export const THREAD_REASONS = [
  'not_found',
  'not_allowed',
  'read_only',
  'busy',
  'server_problem',
  'files',
  'not_accepted',
  'offline',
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
export const THREAD_READ_FAILED = 'This Thread couldn’t be loaded.'

/** Why a read failed. */
export const THREAD_READ_WORDS: Record<ThreadReason, string> = {
  not_found: 'It isn’t on this server any more.',
  not_allowed: 'You don’t have access to it on this server.',
  read_only: 'It can be read here, but the server didn’t send it.',
  busy: 'The server is busy right now.',
  server_problem: 'The server had a problem reading it.',
  files: 'The server didn’t send it.',
  not_accepted: 'The server didn’t send it.',
  offline: 'The server can’t be reached right now.',
}

/** Why a person's message wasn't posted. */
export const THREAD_POST_WORDS: Record<ThreadReason, string> = {
  not_found: 'Not sent: this Thread isn’t on this server any more.',
  not_allowed: 'Not sent: you can’t send messages in this Thread.',
  read_only: 'Not sent: this Thread can be read, but it takes no messages.',
  busy: 'Not sent yet: the server is busy.',
  server_problem: 'Not sent: the server had a problem saving it.',
  files: 'Not sent: a file with it wasn’t accepted.',
  not_accepted: 'Not sent: the server didn’t accept it.',
  offline: 'Not sent yet: the server can’t be reached.',
}

/** The message box's hint while the Thread can't be read. */
export const THREAD_BOX_UNREADABLE = 'You can send once the Thread loads.'

/** The label of the read failure's button. */
export const THREAD_TRY_AGAIN = 'Try again'

/** What shows while a Thread loads (after THREAD_LOADING_DELAY_MS). */
export const THREAD_LOADING = 'Loading the Thread…'

/** How long a read may take before its loading state shows: a fast read
 *  never flashes it. */
export const THREAD_LOADING_DELAY_MS = 400
