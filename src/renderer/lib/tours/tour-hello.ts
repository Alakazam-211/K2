// Guided tour `tour_hello` (Say hello to your agent): write to your agent
// and get its first answer.
//
//  0. It puts the window on Agents by itself (`prepare`), so there is no
//     step about getting there. With no AI tool connected it opens that
//     step instead and doesn't start.
//  1. The agent's row: the lead agent's, else the first one's.
//  2. Its Thread: moves on when the person's message is really there.
//  3. The answer. The words follow what happens (`hello-progress.ts`): it's
//     working, it answered, it needs the person first, it's taking longer.
//     When no answer can come the
//     tour says so, back on step 2, where the person writes again.
//
// Finished at the answer, or at Done after a minute without one; never
// before a message was sent, and never by an error.

import type { Tour, TourStep } from './types'
import { TOUR_HELLO_COPY as C } from './copy'
import { spotNow } from './live'
import { HELLO_PICK_UP, HELLO_START, helloLate, helloNext, helloWriteAgain, type HelloProblem, type HelloState } from './hello-progress'
import { watchedThread } from './thread-watch'

const PROBLEM: Record<HelloProblem, (name: string) => string> = { sign_in: C.signedOut, said: C.failed, silent: C.silent }

/** The agent's terminal, beside its Thread. When the words send the person
 *  there it's inside the ring too, so they can answer in it. */
const TERMINAL = '[data-tour="session-split-terminal"]'

type AgentFile = typeof import('./hello-agent')

export function tourHello(): Tour {
  // Loaded by `prepare`, before anything here is drawn.
  let a: AgentFile | null = null
  let agent: ReturnType<AgentFile['helloAgent']> = null
  let s: HelloState = HELLO_START
  let onRow = true

  const name = (): string => agent?.name ?? C.someAgent
  const openAgent = (): void => {
    if (agent && !watchedThread(agent.id)) a?.openHelloAgent(agent.id)
  }

  const steps: TourStep[] = [
    {
      id: 'agent',
      num: 0,
      target: 'sidebar-agent',
      copy: () => C.agent(name(), agent?.lead === true),
      advance: 'click',
      opensPage: true,
      enter: () => {
        onRow = true
      },
    },
    {
      id: 'write',
      num: 1,
      target: 'session-split-thread',
      copy: () => (s.problem ? PROBLEM[s.problem](name()) : C.write),
      advance: { until: () => s.at === 'wait' },
      also: () => (s.problem === 'silent' ? TERMINAL : null),
      action: () => (s.problem === 'sign_in' ? { label: C.signIn, run: () => a?.openAiToolStep(agent) } : null),
      enter: () => {
        onRow = false
        s = helloWriteAgain(s)
        openAgent()
      },
      required: true,
      wait: HELLO_OPEN_WAIT_MS,
    },
    {
      id: 'answer',
      num: 2,
      target: 'session-split-thread',
      copy: () => {
        if (s.answered) return C.answered(name())
        if (s.waiting) return C.needsYou(name(), s.waiting)
        return helloLate(s, Date.now()) ? C.late(name()) : C.working(name())
      },
      advance: 'next',
      primary: () => s.answered || (!s.waiting && helloLate(s, Date.now())),
      also: () => (s.waiting === 'terminal' ? TERMINAL : null),
      backWhen: () => s.at === 'write',
      enter: () => {
        onRow = false
        openAgent()
      },
      required: true,
      wait: HELLO_OPEN_WAIT_MS,
    },
  ]

  return {
    id: 'tour_hello',
    steps,
    prepare: async () => {
      a = await import('./hello-agent')
      await a.readHelloLogins()
      agent = a.helloAgent()
      if (!agent || a.helloTool(agent) === 'signed_out') {
        a.openAiToolStep(agent)
        return false
      }
      a.goToAgents()
      return true
    },
    run: (from) => {
      s = from.id === 'answer' ? HELLO_PICK_UP : HELLO_START
      return a?.watchHelloLogins() ?? (() => {})
    },
    look: () => {
      if (!a) return
      // The row that's ringed is the one the words name.
      if (onRow) agent = a.ringedAgent() ?? agent
      if (!agent || onRow) return
      s = helloNext(s, { now: Date.now(), thread: watchedThread(agent.id), tool: a.helloTool(agent), session: a.helloSession(agent.id) })
    },
    away: () => spotNow() === 'settings',
    done: () => s.answered,
    stayWhenDone: true,
    doneCounts: () => s.at === 'wait' && s.sent !== null,
  }
}

/** A first open starts the agent's session: its Thread can take a while. */
export const HELLO_OPEN_WAIT_MS = 20_000
