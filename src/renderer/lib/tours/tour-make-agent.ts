// Guided tour `tour_make_agent` (Make an agent), for everyone at Member and
// up (the hire route is Member's; the Add menu has no role rule; the daemon
// says whether the tour is offered).
//
//  1. Getting to Agents, as the workspace tour does (left out when there).
//  2. The Agents sidebar's Add: moves on when its menu opens.
//  3. "Create an agent" in that menu. Its sheet is the person's: nothing of
//     the tour is drawn over it.
//
// Finished when an agent has been made: the app's own list of agents gains
// one that wasn't there when the tour reached step 3, however long it takes,
// while the tour is on that step. When the sheet closes the list is read
// once more (the sheet makes the agent before it closes); still no new
// agent, the tour stops there, partway.
//
// Number 0 was a step on Home, until 0.47.5 (`TourStep.num`).

import type { Tour, TourStep } from './types'
import { TOUR_MAKE_AGENT_COPY as C } from './copy'
import { agentList, createAgentSheetOpen, shown, type AgentList } from './live'
import { toAgentsSteps } from './tour-workspace'

const ADD_MENU = '[data-overflow-menu]'

export function tourMakeAgent(): Tour {
  let list: AgentList | null = null
  /** The agents there when the tour reached Create an agent; null before. */
  let before: ReadonlySet<string> | null = null
  let made = false
  /** The list is being read again after the sheet closed. */
  let checking = false
  let sheetWasOpen = false

  const look = (): void => {
    if (!list || !before || made) return
    for (const id of list.ids()) if (!before.has(id)) made = true
  }
  const atCreate = (): void => {
    made = false
    before = null
    void (list ? Promise.resolve(list) : agentList()).then((l) => {
      list = l
      before ??= l.ids()
    })
  }

  const steps: TourStep[] = [
    ...toAgentsSteps(C, { toServer: 1, toAgents: 2 }),
    { id: 'add', num: 3, target: 'sidebar-add', copy: C.add, advance: { until: () => shown(ADD_MENU) }, enter: () => (before = null) },
    {
      id: 'create',
      num: 4,
      target: 'sidebar-add-create',
      copy: C.create,
      advance: { until: createAgentSheetOpen },
      primary: () => false,
      enter: atCreate,
    },
  ]
  return {
    id: 'tour_make_agent',
    steps,
    run: () => {
      let off = (): void => {}
      let live = true
      void agentList().then((l) => {
        if (!live) return
        list = l
        off = l.onChange(look)
      })
      return () => {
        live = false
        off()
      }
    },
    look: () => {
      const open = createAgentSheetOpen()
      if (sheetWasOpen && !open && list && before && !made) {
        checking = true
        void list.refresh().finally(() => {
          look()
          checking = false
        })
      }
      sheetWasOpen = open
      look()
    },
    away: () => createAgentSheetOpen() || checking,
    stopAfterAway: true,
    done: () => made,
  }
}
