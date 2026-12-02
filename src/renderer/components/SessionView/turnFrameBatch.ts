// The Thread turn, at most once a frame. Activity frames can arrive several
// to a frame (a burst after a reconnect, a reset beside a frame); each one
// used to re-render the pane. Here they fold into one value that lands on
// the next animation frame, and a value that shows nothing new never lands.
//
// One batch per room run (the hook's socket effect): a new room starts a new
// batch, and `cancel` drops the old room's pending frame, so a stale turn can
// never land in the new room.

import { perfCount } from '@/lib/perf/perf-count'
import type { ThreadTurn } from './overlayThread'

type Turn = ThreadTurn | null
type Step = (prev: Turn) => Turn

export interface TurnFrameBatch {
  /** Fold one update into the turn the next frame applies. */
  update(step: Step): void
  /** Fold one update and apply now, with any pending one (a reset, a
   *  catch-up answer). */
  now(step: Step): void
  /** Drop the pending frame (the room changed or the view went away). */
  cancel(): void
}

export interface FrameScheduler {
  request(cb: () => void): number
  cancel(id: number): void
}

/** WebKit and browsers: the next animation frame. Without one (a test's
 *  node environment), a short timer. */
const defaultScheduler: FrameScheduler =
  typeof requestAnimationFrame === 'function'
    ? { request: (cb) => requestAnimationFrame(cb), cancel: (id) => cancelAnimationFrame(id) }
    : {
        request: (cb) => setTimeout(cb, 16) as unknown as number,
        cancel: (id) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
      }

function sameChildren(a: ThreadTurn['children'], b: ThreadTurn['children']): boolean {
  if (a === b) return true
  if (!a || !b || a.length !== b.length) return false
  return a.every((c, i) => {
    const d = b[i]
    return c.kind === d.kind && c.state === d.state && c.label === d.label && c.since === d.since
  })
}

/** Two turns show the same thing. Only the per-frame clock fields
 *  (`serverNow`, and the skew read from it) may differ: a frame repeated by
 *  a re-sync or a reset is the same turn. */
export function sameShownTurn(a: Turn, b: Turn): boolean {
  if (a === b) return true
  if (!a || !b) return false
  return (
    a.turnId === b.turnId &&
    a.rev === b.rev &&
    a.state === b.state &&
    a.phase === b.phase &&
    a.startedAt === b.startedAt &&
    a.messages === b.messages &&
    a.lastComposeAt === b.lastComposeAt &&
    a.phaseSince === b.phaseSince &&
    a.line === b.line &&
    a.subagents === b.subagents &&
    a.subagentsDone === b.subagentsDone &&
    a.background === b.background &&
    a.replied === b.replied &&
    a.schema === b.schema &&
    a.stepKind === b.stepKind &&
    a.openBecause === b.openBecause &&
    a.evidenceAt === b.evidenceAt &&
    a.waitingOn === b.waitingOn &&
    a.tally.read === b.tally.read &&
    a.tally.search === b.tally.search &&
    a.tally.cmd === b.tally.cmd &&
    a.tally.edit === b.tally.edit &&
    (a.childCounts === b.childCounts ||
      (!!a.childCounts &&
        !!b.childCounts &&
        a.childCounts.subagent === b.childCounts.subagent &&
        a.childCounts.shell === b.childCounts.shell &&
        a.childCounts.monitor === b.childCounts.monitor &&
        a.childCounts.task === b.childCounts.task)) &&
    (a.end === b.end ||
      (!!a.end && !!b.end && a.end.reason === b.end.reason && a.end.detail === b.end.detail && a.end.at === b.end.at)) &&
    sameChildren(a.children, b.children)
  )
}

/** `commit` gets each turn that lands (React's `setTurn`). The batch starts
 *  from `null`, the turn a room run starts with. */
export function createTurnFrameBatch(commit: (turn: Turn) => void, scheduler: FrameScheduler = defaultScheduler): TurnFrameBatch {
  let shown: Turn = null
  let latest: Turn = null
  let frame: number | null = null

  const apply = (): void => {
    if (sameShownTurn(shown, latest)) return
    shown = latest
    commit(latest)
    perfCount('thread.turn')
  }

  const drop = (): void => {
    if (frame === null) return
    scheduler.cancel(frame)
    frame = null
  }

  return {
    update(step) {
      latest = step(latest)
      if (frame !== null) return
      frame = scheduler.request(() => {
        frame = null
        apply()
      })
    },
    now(step) {
      latest = step(latest)
      drop()
      apply()
    },
    cancel: drop,
  }
}
