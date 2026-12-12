// Where a person is in "Say hello to your agent": about to write, waiting
// for the answer, answered, or told why no answer is coming. Pure: one look
// at what the app already knows in, the next state out (`hello.ts` looks).
//
// What counts, after the person's own message (by its place in the Thread):
//  - answered: a post of the agent's. Never its text: not a line of the
//    app's own (a delivery notice), nor a permission or changed-files card.
//  - its AI tool isn't signed in: the login the agent runs on says so (the
//    AI tools list, `hello-agent.ts`).
//  - something else went wrong, from what the Thread and the session say:
//      a notice that the message wasn't taken, that the tool stopped at
//      start, or that its plan is used up with no login to go on with;
//      the agent's turn on the message ended as failed, gone or not
//      delivered, or ended in any way and no answer came with it;
//      the agent's session ended, or a minute on there still is none.
// An answer wins over any of them, whenever it comes; they win over
// "working on it", before the minute and after.

import type { OverlayThreadItem, ThreadTurn } from '@/components/SessionView/overlayThread'
import { parseSystemNotice } from '@/components/Thread/systemNotice'
import { isAgentThreadPost, isSystemThreadAuthor } from '@/lib/thread-viewer'
import type { WatchedThread } from './thread-watch'

/** After this long without an answer the tour says it's still working, and
 *  can be closed. */
export const HELLO_LATE_MS = 60_000
/** A turn that ended, or a session that went, this long ago and still no
 *  answer: none is coming. (The answer and the end can cross on the way.) */
export const HELLO_QUIET_MS = 4_000

export type HelloProblem = 'sign_in' | 'other'
/** The agent's AI tool, as far as the app knows. */
export type HelloToolState = 'ready' | 'signed_out' | 'unknown'
/** The agent's main session: running (and whether it works now), not
 *  there, or the server doesn't say. */
export type HelloSession = 'working' | 'quiet' | 'none' | 'unknown'

export interface HelloLook {
  now: number
  thread: WatchedThread | null
  tool: HelloToolState
  session: HelloSession
}

export interface HelloState {
  /** `write`: a message is waited for. `wait`: one was sent. */
  at: 'write' | 'wait'
  /** The newest of the person's messages that isn't the one waited for
   *  (they were there already); null until the server's list is read. */
  before: number | null
  /** Their message, and when this window first saw it. */
  sent: { id: string; seq: number; createdMs: number; seenMs: number } | null
  answered: boolean
  problem: HelloProblem | null
  /** The session was seen running since the message. */
  ran: boolean
  /** Since when the turn has ended, or there is no session, unanswered. */
  quietSince: number | null
  /** Picked up at the waiting step: the newest message already there is
   *  the one waited on. */
  pickUp: boolean
}

export const HELLO_START: HelloState = {
  at: 'write',
  before: null,
  sent: null,
  answered: false,
  problem: null,
  ran: false,
  quietSince: null,
  pickUp: false,
}

/** Resumed at the waiting step: wait on the last message already sent. */
export const HELLO_PICK_UP: HelloState = { ...HELLO_START, at: 'wait', pickUp: true }

const confirmed = (it: OverlayThreadItem): boolean => !it.pending && it.seq > 0

/** A post of the agent's that answers: not the app's own line, not a card
 *  it draws about the agent's work. */
export function isHelloAnswer(it: OverlayThreadItem): boolean {
  const doc = it.doc
  if (!confirmed(it) || doc.deleted === true || !isAgentThreadPost(doc) || isSystemThreadAuthor(doc.author)) return false
  if (doc.kind === 'changes' || doc.kind === 'approval' || doc.notice || doc.systemNotice) return false
  return doc.via !== 'permission' && !doc.choice?.permission
}

/** The app's notices that say no answer is coming. */
const FAILED_CODES: ReadonlySet<string> = new Set(['agent.stopped_at_start', 'llm.out_of_usage.no_login', 'llm.out_of_usage.switch_available'])

function isFailureNotice(it: OverlayThreadItem): boolean {
  const n = parseSystemNotice(it)
  return n !== null && (n.kind === 'delivery' || FAILED_CODES.has(n.code))
}

const FAILED_ENDS: ReadonlySet<string> = new Set(['failed', 'session_gone', 'delivery_failed'])
/** A turn's clock and a message's can differ by rounding. */
const TURN_SLACK_MS = 2_000

/** The turn is the agent's on this message (or one after it). */
function turnIsFor(turn: ThreadTurn, sent: NonNullable<HelloState['sent']>): boolean {
  return turn.turnId === sent.id || Math.max(turn.startedAt, turn.lastComposeAt ?? 0) >= sent.createdMs - TURN_SLACK_MS
}

const toMs = (t: number | undefined, or: number): number => (t === undefined ? or : t > 1e12 ? t : t * 1000)

/** One look. Returns `s` itself when nothing changed. */
export function helloNext(s: HelloState, look: HelloLook): HelloState {
  const { thread, now } = look
  let next = s
  const put = (patch: Partial<HelloState>): void => {
    next = { ...next, ...patch }
  }
  if (thread?.read) {
    const mine = thread.items.filter((it) => confirmed(it) && it.doc.deleted !== true && thread.mine(it))
    const newest = mine[mine.length - 1]
    if (next.pickUp) {
      put({ pickUp: false, before: newest?.seq ?? 0 })
      if (newest) put({ sent: { id: newest.id, seq: newest.seq, createdMs: toMs(newest.doc.created_at, now), seenMs: now } })
      else put({ at: 'write' })
    } else if (next.before === null) {
      put({ before: newest?.seq ?? 0 })
    } else if (next.at === 'write') {
      const fresh = mine.find((it) => it.seq > (next.before ?? 0))
      if (fresh) {
        put({
          at: 'wait',
          before: fresh.seq,
          sent: { id: fresh.id, seq: fresh.seq, createdMs: toMs(fresh.doc.created_at, now), seenMs: now },
          answered: false,
          problem: null,
          ran: false,
          quietSince: null,
        })
      }
    }
  }
  const sent = next.sent
  if (!sent || next.answered) return next
  if (thread?.read && thread.items.some((it) => it.seq > sent.seq && isHelloAnswer(it))) {
    // Told why none came, and then it did.
    put({ answered: true, quietSince: null, ...(next.problem ? { at: 'wait', problem: null } : {}) })
    return next
  }
  if (look.session === 'working' || look.session === 'quiet') {
    if (!next.ran) put({ ran: true })
  }

  let problem: HelloProblem | null = null
  if (look.tool === 'signed_out') problem = 'sign_in'
  else if (thread?.read && thread.items.some((it) => it.seq > sent.seq && isFailureNotice(it))) problem = 'other'
  else {
    const turn = thread?.turn ?? null
    const end = turn && turnIsFor(turn, sent) && turn.end && turn.end.reason !== 'superseded' ? turn.end : null
    if (end && FAILED_ENDS.has(end.reason)) problem = 'other'
    else {
      const stopped = end !== null && look.session !== 'working'
      if (!stopped && look.session !== 'none') {
        if (next.quietSince !== null) put({ quietSince: null })
      } else {
        if (next.quietSince === null) put({ quietSince: now })
        // No session before the first minute: it may still be starting.
        const sure = stopped || next.ran || now - sent.seenMs >= HELLO_LATE_MS
        if (sure && now - (next.quietSince ?? now) >= HELLO_QUIET_MS) problem = 'other'
      }
    }
  }
  if (problem && (next.at === 'wait' || next.problem === 'other') && next.problem !== problem) {
    put({ at: 'write', problem })
  } else if (next.problem === 'sign_in' && look.tool === 'ready') {
    // Signed in since: the step asks for the message again, in its own words.
    put({ problem: null })
  }
  return next
}

/** The person went back to the writing step: wait for a new message. */
export function helloWriteAgain(s: HelloState): HelloState {
  return s.at === 'write' ? s : { ...s, at: 'write', problem: null }
}

export function helloLate(s: HelloState, now: number): boolean {
  return s.sent !== null && now - s.sent.seenMs >= HELLO_LATE_MS
}
