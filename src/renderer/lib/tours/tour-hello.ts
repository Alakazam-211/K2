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
//     When no answer can come it says why and waits, still on step 3, for
//     the next message. Words that send the person to the terminal show
//     only once the terminal is on screen: in Thread view the chat shows
//     Split for that moment, and the person's own view comes back after.
//  Steps 2 and 3 ring the Thread in whichever view the chat is in (Split
//  or Thread view); the tour never changes the view but for that moment.
//
// Finished at the answer, or at Done after a minute without one; never
// before a message was sent, and never by an error.

import type { Tour, TourStep } from './types'
import { TOUR_HELLO_COPY as C } from './copy'
import { spotNow } from './live'
import { HELLO_PICK_UP, HELLO_START, helloLate, helloNext, helloWriteAgain, type HelloProblem, type HelloState } from './hello-progress'
import { watchedThread } from './thread-watch'
import type { SessionViewTab } from '@/components/SessionView/sessionViewTab'

const PROBLEM: Record<HelloProblem, (name: string) => string> = { sign_in: C.signedOut, said: C.failed, silent: C.silent }

/** The agent's terminal, beside its Thread. When the words send the person
 *  there it's inside the ring too, so they can answer in it. */
const TERMINAL = '[data-tour="session-split-terminal"]'

/** In the Thread the tour rings, what its callout leaves in view: the
 *  newest message and the message box. */
function threadFree(): Element[] {
  const thread = document.querySelector('[data-tour="session-split-thread"]')
  if (!thread) return []
  const messages = thread.querySelectorAll('[data-zen-message]')
  const box = thread.querySelector('[data-zen-compose]')
  return [messages[messages.length - 1], box].filter((x): x is Element => x !== null && x !== undefined)
}

type AgentFile = typeof import('./hello-agent')

export function tourHello(): Tour {
  // Loaded by `prepare`, before anything here is drawn.
  let a: AgentFile | null = null
  let agent: ReturnType<AgentFile['helloAgent']> = null
  let s: HelloState = HELLO_START
  let onRow = true
  /** The view the person had, while the tour shows Split for the terminal. */
  let theirView: SessionViewTab | null = null

  const name = (): string => agent?.name ?? C.someAgent
  const openAgent = (): void => {
    if (agent && !watchedThread(agent.id)) a?.openHelloAgent(agent.id)
  }
  /** The words send the person to the terminal. */
  const sendsToTerminal = (): boolean => !s.answered && (s.problem === 'silent' || (s.problem === null && s.waiting === 'terminal'))
  /** Show the terminal for those words, and give the person their view back
   *  when the words move on (or the tour ends) and the view is still ours. */
  const keepTerminal = (want: boolean): void => {
    if (!a || !agent) return
    if (want && theirView === null && !a.terminalShown()) {
      theirView = (a.chatView() as SessionViewTab | null) ?? 'thread'
      a.showChatView(agent.id, 'split')
    } else if (!want && theirView !== null) {
      if (a.chatView() === 'split') a.showChatView(agent.id, theirView)
      theirView = null
    }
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
      copy: C.write,
      keepFree: threadFree,
      advance: { until: () => s.at === 'wait' },
      enter: () => {
        onRow = false
        s = helloWriteAgain(s)
        openAgent()
      },
      required: true,
      wait: HELLO_OPEN_WAIT_MS,
    },
    {
      // What became of the message. After an error it stays here, waiting
      // for the next message, and goes on from "working" when it's sent.
      id: 'answer',
      num: 2,
      target: 'session-split-thread',
      copy: () => {
        if (s.answered) return C.answered(name())
        if (s.problem) return PROBLEM[s.problem](name())
        if (s.at === 'write') return C.write
        if (s.waiting) return C.needsYou(name(), s.waiting)
        return helloLate(s, Date.now()) ? C.late(name()) : C.working(name())
      },
      advance: 'next',
      keepFree: threadFree,
      primary: () => s.answered || (s.at === 'wait' && !s.waiting && helloLate(s, Date.now())),
      also: () => (sendsToTerminal() ? TERMINAL : null),
      action: () => (s.problem === 'sign_in' && !s.answered ? { label: C.signIn, run: () => a?.openAiToolStep(agent) } : null),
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
      theirView = null
      const off = a?.watchHelloLogins() ?? (() => {})
      return () => {
        off()
        keepTerminal(false)
      }
    },
    look: () => {
      if (!a) return
      // The row that's ringed is the one the words name.
      if (onRow) agent = a.ringedAgent() ?? agent
      if (!agent || onRow) return
      s = helloNext(s, { now: Date.now(), thread: watchedThread(agent.id), tool: a.helloTool(agent), session: a.helloSession(agent.id) })
      keepTerminal(sendsToTerminal())
    },
    // In Settings (Sign in), and while the terminal those words point to
    // isn't on screen yet: nothing drawn.
    away: () => spotNow() === 'settings' || (sendsToTerminal() && a !== null && !a.terminalShown()),
    done: () => s.answered,
    stayWhenDone: true,
    doneCounts: () => s.at === 'wait' && s.sent !== null,
  }
}

/** A first open starts the agent's session: its Thread can take a while. */
export const HELLO_OPEN_WAIT_MS = 20_000
