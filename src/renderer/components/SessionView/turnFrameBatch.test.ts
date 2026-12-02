import { describe, expect, it } from 'vitest'
import { coerceThreadTurn, type ThreadTurn } from './overlayThread'
import { createTurnFrameBatch, sameShownTurn, type FrameScheduler } from './turnFrameBatch'

/** A frame clock the test turns by hand. */
function manualFrames(): FrameScheduler & { tick(): void; pending(): number } {
  let next = 1
  const queue = new Map<number, () => void>()
  return {
    request(cb) {
      const id = next++
      queue.set(id, cb)
      return id
    },
    cancel(id) {
      queue.delete(id)
    },
    tick() {
      const run = [...queue.values()]
      queue.clear()
      for (const cb of run) cb()
    },
    pending: () => queue.size,
  }
}

function turn(rev: number, over: Record<string, unknown> = {}, receivedAt = 1_000): ThreadTurn {
  const t = coerceThreadTurn(
    { turnId: 't1', state: 'working', phase: 'tool', line: `step ${rev}`, startedAt: 500, serverNow: 1_000, rev, tally: {}, end: null, ...over },
    receivedAt,
  )
  if (!t) throw new Error('fixture is not a turn')
  return t
}

describe('turnFrameBatch', () => {
  it('ten updates in one frame apply one turn, the newest', () => {
    const frames = manualFrames()
    const commits: (ThreadTurn | null)[] = []
    const batch = createTurnFrameBatch((t) => commits.push(t), frames)
    for (let rev = 1; rev <= 10; rev++) batch.update(() => turn(rev))
    expect(commits).toHaveLength(0)
    expect(frames.pending()).toBe(1)
    frames.tick()
    expect(commits.map((t) => t?.rev)).toEqual([10])
  })

  it('each update folds on the one before (the rev rule still holds)', () => {
    const frames = manualFrames()
    const commits: (ThreadTurn | null)[] = []
    const batch = createTurnFrameBatch((t) => commits.push(t), frames)
    batch.update(() => turn(5))
    // An older frame of the same turn never wins over a newer one.
    batch.update((prev) => (prev && prev.rev > 3 ? prev : turn(3)))
    frames.tick()
    expect(commits.map((t) => t?.rev)).toEqual([5])
  })

  it('a turn that shows nothing new never lands', () => {
    const frames = manualFrames()
    const commits: (ThreadTurn | null)[] = []
    const batch = createTurnFrameBatch((t) => commits.push(t), frames)
    batch.update(() => turn(2))
    frames.tick()
    // The same frame read again later: only its clock differs.
    batch.update(() => turn(2, { serverNow: 1_400 }, 1_390))
    frames.tick()
    expect(commits).toHaveLength(1)
    // Null on null (no turn, asked again) lands nothing either.
    const empty = createTurnFrameBatch((t) => commits.push(t), frames)
    empty.now(() => null)
    expect(commits).toHaveLength(1)
  })

  it('now() applies at once with what was pending, and the pending frame is dropped', () => {
    const frames = manualFrames()
    const commits: (ThreadTurn | null)[] = []
    const batch = createTurnFrameBatch((t) => commits.push(t), frames)
    batch.update(() => turn(4))
    batch.now(() => null)
    // Null over the null shown: nothing lands, and turn 4 never will.
    expect(commits).toEqual([])
    expect(frames.pending()).toBe(0)
    // A reset to a turn lands at once.
    batch.update(() => turn(6))
    batch.now((prev) => (prev ? { ...prev, phase: 'thinking', line: null } : prev))
    expect(commits.map((t) => t?.phase)).toEqual(['thinking'])
    expect(frames.pending()).toBe(0)
    frames.tick()
    expect(commits).toHaveLength(1)
  })

  it('cancel() drops the pending frame: nothing lands after a room switch', () => {
    const frames = manualFrames()
    const commits: (ThreadTurn | null)[] = []
    const batch = createTurnFrameBatch((t) => commits.push(t), frames)
    batch.update(() => turn(7))
    batch.cancel()
    frames.tick()
    expect(commits).toHaveLength(0)
  })

  it('sameShownTurn sees every shown field', () => {
    const a = turn(1)
    expect(sameShownTurn(a, { ...a, skewMs: a.skewMs + 5, serverNow: 9_999 })).toBe(true)
    expect(sameShownTurn(a, { ...a, line: 'other' })).toBe(false)
    expect(sameShownTurn(a, { ...a, rev: 2 })).toBe(false)
    expect(sameShownTurn(a, { ...a, tally: { ...a.tally, read: 1 } })).toBe(false)
    expect(sameShownTurn(a, { ...a, end: { reason: 'reply', detail: null, at: 1 } })).toBe(false)
    expect(sameShownTurn(a, { ...a, children: [{ kind: 'shell', state: 'running', label: null, since: 1 }] })).toBe(false)
    expect(sameShownTurn(a, null)).toBe(false)
  })
})
