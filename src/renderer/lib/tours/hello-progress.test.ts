// "Say hello to your agent", look by look: the person's message, the
// agent's answer, and why none came. Nothing is read from what a post says.

import { describe, expect, it } from 'vitest'
import type { OverlayDoc, OverlayThreadItem, ThreadTurn } from '@/components/SessionView/overlayThread'
import {
  HELLO_LATE_MS,
  HELLO_PICK_UP,
  HELLO_QUIET_MS,
  HELLO_START,
  helloLate,
  helloNext,
  helloWriteAgain,
  isHelloAnswer,
  type HelloLook,
  type HelloState,
} from './hello-progress'

const T0 = 1_800_000_000_000

function item(seq: number, doc: Partial<OverlayDoc>): OverlayThreadItem {
  return { collection: 'thread', seq, id: `d${seq}`, doc: { id: `d${seq}`, kind: 'text', from: '', created_at: T0 / 1000, body: 'x', ...doc } }
}
const me = (seq: number, doc: Partial<OverlayDoc> = {}): OverlayThreadItem => item(seq, { via: 'compose', author: { kind: 'owner', login: 'owner' }, mine: true, ...doc })
const agent = (seq: number, doc: Partial<OverlayDoc> = {}): OverlayThreadItem => item(seq, { author: { kind: 'agent', login: 'lead' }, ...doc })
const notice = (seq: number, kind: string, code: string): OverlayThreadItem =>
  item(seq, { author: { kind: 'system', login: 'k2' }, systemNotice: { kind, code } })
const ended = (reason: string, turnId = 'd2'): ThreadTurn => ({
  turnId, state: 'idle', phase: 'working', startedAt: T0, phaseSince: T0, line: null, subagents: 0, subagentsDone: 0, background: 0,
  tally: { read: 0, search: 0, cmd: 0, edit: 0 }, waitingOn: null, end: { reason, detail: null, at: T0 + 500 }, rev: 2, skewMs: 0,
})

function look(items: OverlayThreadItem[] | null, over: Partial<HelloLook> & { turn?: ThreadTurn; read?: boolean } = {}): HelloLook {
  const { turn = null, read = true, ...rest } = over
  return {
    now: T0,
    tool: 'ready',
    session: 'working',
    thread: items ? { agentId: 'p1', items, turn, read, mine: (it) => it.doc.mine === true } : null,
    ...rest,
  }
}

const run = (s: HelloState, ...looks: HelloLook[]): HelloState => looks.reduce(helloNext, s)
/** An older exchange is there; the person writes message 2. */
const OLD = [me(1)]
const sent = (): HelloState => run(HELLO_START, look(OLD), look([...OLD, me(2)]))

describe('the message', () => {
  it('moves on only for a message sent after the step opened, once the server has it', () => {
    let s = run(HELLO_START, look(null), look([], { read: false }), look(OLD))
    expect(s).toMatchObject({ at: 'write', before: 1, sent: null })
    const pending = { ...me(2), pending: { state: 'sending' } as unknown as OverlayThreadItem['pending'] }
    s = run(s, look([...OLD, pending]), look([...OLD, agent(3)]), look([...OLD, item(4, { author: { kind: 'user', login: 'sam' } })]))
    expect(s).toMatchObject({ at: 'write', sent: null, answered: false })
    s = run(s, look([...OLD, me(5)]))
    expect(s).toMatchObject({ at: 'wait', sent: { id: 'd5', seq: 5 } })
  })

  it('this window’s own copy of the Thread, before the server answers, counts for nothing', () => {
    const s = run(HELLO_START, look([me(1)], { read: false }), look([me(1), me(2)], { read: true }))
    expect(s).toMatchObject({ at: 'write', before: 2 })
  })

  it('Back asks for another message; the one sent doesn’t count again', () => {
    const s = helloWriteAgain(sent())
    expect(run(s, look([...OLD, me(2)]))).toMatchObject({ at: 'write' })
    expect(run(s, look([...OLD, me(2), me(3)]))).toMatchObject({ at: 'wait', sent: { seq: 3 } })
  })
})

describe('the answer', () => {
  it('before the minute, and after it', () => {
    expect(run(sent(), look([...OLD, me(2), agent(3)]))).toMatchObject({ at: 'wait', answered: true })
    const late = run(sent(), look([...OLD, me(2)], { now: T0 + HELLO_LATE_MS }))
    expect(helloLate(late, T0 + HELLO_LATE_MS - 1)).toBe(false)
    expect(helloLate(late, T0 + HELLO_LATE_MS)).toBe(true)
    expect(late).toMatchObject({ at: 'wait', answered: false, problem: null })
    expect(run(late, look([...OLD, me(2), agent(3)], { now: T0 + 3 * HELLO_LATE_MS })).answered).toBe(true)
  })

  it('is a post of the agent’s: not one from before, a notice, a permission card or a changed-files card', () => {
    expect(isHelloAnswer(agent(3))).toBe(true)
    expect(isHelloAnswer(item(3, { via: 'thread' }))).toBe(true)
    for (const no of [
      notice(3, 'info', 'job.added'),
      agent(3, { kind: 'changes' }),
      agent(3, { kind: 'choice', via: 'permission' }),
      agent(3, { kind: 'choice', choice: { status: 'answered' } as never }),
      agent(3, { deleted: true }),
      me(3),
    ])
      expect(isHelloAnswer(no)).toBe(false)
    expect(run(HELLO_START, look([agent(1)]), look([agent(1), me(2)])).answered).toBe(false)
  })
})

describe('why no answer is coming', () => {
  it('its AI tool isn’t signed in: back to writing, at once or late', () => {
    for (const now of [T0 + 100, T0 + HELLO_LATE_MS * 2]) {
      const s = run(sent(), look([...OLD, me(2)], { now, tool: 'signed_out' }))
      expect(s).toMatchObject({ at: 'write', problem: 'sign_in', answered: false })
    }
  })

  it('signed in again: asks for the message, and the new one is waited on', () => {
    let s = run(sent(), look([...OLD, me(2)], { tool: 'signed_out' }), look([...OLD, me(2)], { tool: 'ready' }))
    expect(s).toMatchObject({ at: 'write', problem: null })
    s = run(s, look([...OLD, me(2), me(3)]))
    expect(s).toMatchObject({ at: 'wait', sent: { seq: 3 }, problem: null })
  })

  it.each([
    ['the message wasn’t taken', notice(3, 'delivery', 'delivery.not_taken.never_read_in')],
    ['the tool stopped at start', notice(3, 'info', 'agent.stopped_at_start')],
    ['the plan is used up, no other login', notice(3, 'action', 'llm.out_of_usage.no_login')],
    ['the plan is used up, a person must switch', notice(3, 'action', 'llm.out_of_usage.switch_available')],
  ])('a notice in the Thread says why: %s', (_what, n) => {
    for (const now of [T0 + 100, T0 + HELLO_LATE_MS * 2])
      expect(run(sent(), look([...OLD, me(2), n], { now }))).toMatchObject({ at: 'write', problem: 'said' })
  })

  it('a notice from before the message, or one that says it goes on, is no problem', () => {
    const before = [...OLD, notice(2, 'delivery', 'delivery.not_taken.never_read_in')]
    expect(run(HELLO_START, look(before), look([...before, me(3)]))).toMatchObject({ at: 'wait', problem: null })
    expect(run(sent(), look([...OLD, me(2), notice(3, 'info', 'llm.out_of_usage.switched')]))).toMatchObject({ at: 'wait', problem: null })
  })

  it.each(['failed', 'session_gone', 'delivery_failed'])('the turn on the message ended: %s', (reason) => {
    expect(run(sent(), look([...OLD, me(2)], { turn: ended(reason) }))).toMatchObject({ at: 'write', problem: 'silent' })
  })

  it.each(['done', 'interrupted', 'stale'])('the turn ended %s and no answer came with it', (reason) => {
    const at = (ms: number, over = {}): HelloLook => look([...OLD, me(2)], { now: T0 + ms, turn: ended(reason), session: 'quiet', ...over })
    const s = run(sent(), at(1000), at(1000 + HELLO_QUIET_MS - 1))
    expect(s.problem).toBeNull()
    expect(run(s, at(1000 + HELLO_QUIET_MS))).toMatchObject({ at: 'write', problem: 'silent' })
    // Still at work (a new turn of its own): not over.
    expect(run(s, at(1000 + HELLO_QUIET_MS, { session: 'working' }))).toMatchObject({ at: 'wait', problem: null })
  })

  it('a turn on an earlier message, or one a newer message took over, says nothing about this one', () => {
    const old = { ...ended('failed', 'd1'), startedAt: T0 - 60_000 }
    expect(run(sent(), look([...OLD, me(2)], { turn: old })).problem).toBeNull()
    expect(run(sent(), look([...OLD, me(2)], { turn: ended('superseded') })).problem).toBeNull()
  })

  it('the session went away after it had started; or never came in the first minute', () => {
    const at = (ms: number, session: HelloLook['session']): HelloLook => look([...OLD, me(2)], { now: T0 + ms, session })
    const gone = run(sent(), at(1000, 'working'), at(2000, 'none'))
    expect(gone.problem).toBeNull()
    expect(run(gone, at(2000 + HELLO_QUIET_MS, 'none'))).toMatchObject({ at: 'write', problem: 'silent' })

    const fresh = run(HELLO_START, { ...look(OLD), session: 'none' }, { ...look([...OLD, me(2)]), session: 'none' })
    expect(run(fresh, at(HELLO_LATE_MS - 1, 'none')).problem).toBeNull()
    expect(run(fresh, at(HELLO_LATE_MS, 'none'))).toMatchObject({ at: 'write', problem: 'silent' })
    // It started after all.
    expect(run(fresh, at(30_000, 'working'), at(HELLO_LATE_MS, 'working')).problem).toBeNull()
    // A server that doesn't say: no guess.
    expect(run(sent(), at(HELLO_LATE_MS * 5, 'unknown')).problem).toBeNull()
  })

  it('an answer after the error wins, whichever the error was', () => {
    for (const bad of [look([...OLD, me(2)], { tool: 'signed_out' }), look([...OLD, me(2)], { turn: ended('failed') })]) {
      const s = run(sent(), bad)
      expect(s.at).toBe('write')
      const after = run(s, look([...OLD, me(2), agent(3)], { tool: bad.tool, now: T0 + HELLO_LATE_MS * 3 }))
      expect(after).toMatchObject({ at: 'wait', answered: true, problem: null })
    }
  })

  it('signed out explains a failed turn better: it takes over', () => {
    const s = run(sent(), look([...OLD, me(2)], { turn: ended('failed') }), look([...OLD, me(2)], { turn: ended('failed'), tool: 'signed_out' }))
    expect(s).toMatchObject({ at: 'write', problem: 'sign_in' })
  })

  it('a notice that follows the failed turn says more than silence: it takes over, never back', () => {
    const n = notice(3, 'info', 'agent.stopped_at_start')
    const s = run(sent(), look([...OLD, me(2)], { turn: ended('session_gone') }))
    expect(s.problem).toBe('silent')
    const told = run(s, look([...OLD, me(2), n], { turn: ended('session_gone') }))
    expect(told.problem).toBe('said')
    expect(run(told, look([...OLD, me(2)], { turn: ended('session_gone') })).problem).toBe('said')
  })

  it('an old notice stays an old one after the next message', () => {
    const n = notice(3, 'delivery', 'delivery.not_taken.never_read_in')
    const s = run(sent(), look([...OLD, me(2), n]), look([...OLD, me(2), n, me(4)]))
    expect(s).toMatchObject({ at: 'wait', problem: null, sent: { seq: 4 } })
    expect(run(s, look([...OLD, me(2), n, me(4), agent(5)])).answered).toBe(true)
  })
})

describe('waiting for the person', () => {
  const live = { ...ended('done'), end: null, phase: 'waiting' as const, state: 'needs-you' as const, waitingOn: 'permission' as const }
  const card = (status: string): OverlayThreadItem => agent(3, { kind: 'choice', choice: { status } as never })
  const at = (ms: number, items: OverlayThreadItem[], over: Partial<HelloLook> & { turn?: ThreadTurn } = {}): HelloLook => look([...OLD, me(2), ...items], { now: T0 + ms, ...over })

  it('its prompt is in the terminal: the session waits on them, or its turn does', () => {
    expect(run(sent(), at(100, [], { session: 'waiting' }))).toMatchObject({ at: 'wait', waiting: 'terminal', problem: null })
    expect(run(sent(), at(100, [], { session: 'unknown', turn: live }))).toMatchObject({ at: 'wait', waiting: 'terminal' })
    // Not for a turn on an earlier message.
    expect(run(sent(), at(100, [], { session: 'unknown', turn: { ...live, turnId: 'd1', startedAt: T0 - 60_000 } })).waiting).toBeNull()
  })

  it('its question shows in the conversation: an unanswered card, whatever the session says', () => {
    expect(run(sent(), at(100, [card('pending')], { session: 'waiting' }))).toMatchObject({ waiting: 'conversation' })
    expect(run(sent(), at(100, [card('pending')], { session: 'quiet' }))).toMatchObject({ waiting: 'conversation', answered: false })
    expect(run(sent(), at(100, [card('answered')]))).toMatchObject({ waiting: null, answered: false })
  })

  it('stays through the minute and a turn that ends on the question; goes on when they answered', () => {
    const asked = [card('pending')]
    const end = { turn: ended('done'), session: 'quiet' as const }
    let s = run(sent(), at(100, asked, end), at(HELLO_LATE_MS * 3, asked, end))
    expect(s).toMatchObject({ at: 'wait', waiting: 'conversation', problem: null })
    // Answered: the old turn's end isn't news, while the agent wakes up.
    const t = HELLO_LATE_MS * 3
    s = run(s, at(t + 1000, [card('answered')], end), at(t + 30_000, [card('answered')], end))
    expect(s).toMatchObject({ at: 'wait', waiting: null, problem: null })
    expect(run(s, at(t + 31_000, [card('answered'), agent(4)], end))).toMatchObject({ answered: true, waiting: null })
  })

  it('an answer or an error wins over it', () => {
    expect(run(sent(), at(100, [agent(3)], { session: 'waiting' }))).toMatchObject({ answered: true, waiting: null })
    const s = run(sent(), at(100, [], { session: 'waiting' }))
    expect(run(s, at(200, [], { session: 'waiting', tool: 'signed_out' }))).toMatchObject({ at: 'write', problem: 'sign_in' })
    expect(run(s, at(200, [notice(3, 'delivery', 'delivery.not_taken.never_read_in')], { session: 'waiting' }))).toMatchObject({ at: 'write', problem: 'said' })
    expect(run(s, at(200, [], { session: 'none' }), at(200 + HELLO_QUIET_MS, [], { session: 'none' }))).toMatchObject({ at: 'write', problem: 'silent' })
  })
})

describe('picked up at the waiting step', () => {
  it('waits on the last message already sent, answered or not', () => {
    expect(run(HELLO_PICK_UP, look(null))).toMatchObject({ at: 'wait', sent: null })
    expect(run(HELLO_PICK_UP, look([me(1), agent(2)]))).toMatchObject({ at: 'wait', answered: true })
    expect(run(HELLO_PICK_UP, look([agent(1), me(2)]))).toMatchObject({ at: 'wait', answered: false, sent: { seq: 2 } })
  })

  it('with no message there, asks for one', () => {
    expect(run(HELLO_PICK_UP, look([agent(1)]))).toMatchObject({ at: 'write', answered: false })
  })
})
